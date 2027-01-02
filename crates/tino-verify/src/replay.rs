//! Replay del flujo de control (RFC 0006, sec. 3): re-deriva las
//! hipotesis del sitio recorriendo el AST como lo hizo el chequeador,
//! sin ejecutar nada ni demostrar nada. Espejo de las funciones `_v_*`
//! de `reference/tino_verifier.py`, que a su vez espejan al productor.
//!
//! Solo se usan el lexer/parser/tipos de la biblioteca compartida:
//! jamas el chequeador ni el demostrador de contratos.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use tino_syntax::parser::{Item, Kind, Lit, Node, Param, TargetStep};
use tino_syntax::types::{choose_size, interval, resolve, subset3, Trit, Ty};
use crate::arith::*;
use crate::cert::{arith_ok, entry_grounded, rowkey, Entry, Row, RowKey};

pub type Env = BTreeMap<String, Ty>;

/// Firma minima de una funcion definida por el usuario.
pub struct FuncInfo<'a> {
    pub name: String,
    pub params: &'a [Param],
    pub ret: &'a Option<Ty>,
    pub requires: &'a [Node],
    pub ensures: &'a [Node],
    pub body: &'a [Node],
}

/// Contexto del verificador sobre una fuente (espejo de la clase _V).
pub struct V<'a> {
    pub ctx: CtxV,
    pub funcs: HashMap<String, FuncInfo<'a>>,
    pub bounds: RefCell<HashMap<String, Iv>>,
    pub aux: HashMap<(usize, usize), Vec<Entry>>,
}

/// Estado de flujo (espejo de _v_new_cs).
#[derive(Clone)]
pub struct CsV {
    pub atoms: BTreeMap<String, Iv>,
    pub counter: i64,
    pub forms: BTreeMap<String, Form>,
    pub viv: BTreeMap<String, Iv>,
    pub decl_iv: BTreeMap<String, Iv>,
    pub fin: BTreeMap<String, Option<FinSet>>,
    pub decl_fin: BTreeMap<String, Option<FinSet>>,
    pub cons: Vec<(Form, String)>,
    pub len_entry: BTreeMap<String, Iv>,
    pub entry_atoms: BTreeMap<String, String>,
    pub atom_param: BTreeMap<String, String>,
    pub entry_fin: BTreeMap<String, Option<FinSet>>,
    pub len_atoms: BTreeMap<String, String>,
    pub lens: BTreeMap<String, Iv>,
    pub opaque_of: BTreeMap<String, (String, i64)>,
    pub opaque_ver: BTreeMap<String, i64>,
}

impl CsV {
    pub fn new() -> CsV {
        CsV {
            atoms: BTreeMap::new(),
            counter: 0,
            forms: BTreeMap::new(),
            viv: BTreeMap::new(),
            decl_iv: BTreeMap::new(),
            fin: BTreeMap::new(),
            decl_fin: BTreeMap::new(),
            cons: Vec::new(),
            len_entry: BTreeMap::new(),
            entry_atoms: BTreeMap::new(),
            atom_param: BTreeMap::new(),
            entry_fin: BTreeMap::new(),
            len_atoms: BTreeMap::new(),
            lens: BTreeMap::new(),
            opaque_of: BTreeMap::new(),
            opaque_ver: BTreeMap::new(),
        }
    }

    /// Atomo opaco fresco (espejo de _v_opaque).
    pub fn opaque(&mut self, iv: Iv, varname: Option<&str>) -> Form {
        let at = format!("o{}", self.counter);
        self.counter += 1;
        self.atoms.insert(at.clone(), iv);
        if let Some(vn) = varname {
            let ver = self.opaque_ver.get(vn).copied().unwrap_or(0);
            self.opaque_ver.insert(vn.to_string(), ver + 1);
            self.opaque_of.insert(at.clone(), (vn.to_string(), ver));
        }
        let mut c = BTreeMap::new();
        c.insert(at, 1);
        Form { c, k: 0, e: (Some(0), Some(0)) }
    }

    /// Intervalo de una forma (espejo de cp_form_interval).
    pub fn form_interval(&self, f: &Form) -> Iv {
        let mut acc: Iv = (Some(f.k), Some(f.k));
        for (at, c) in &f.c {
            let mut iv = self.atoms.get(at).copied().unwrap_or((None, None));
            if let Some(pn) = self.atom_param.get(at) {
                if let Some(v) = self.viv.get(pn) {
                    iv = *v;
                }
            }
            acc = iv_add(acc, iv_mul((Some(*c), Some(*c)), iv));
        }
        iv_add(acc, f.e)
    }

    /// Intervalo de longitud (espejo de _v_len_interval).
    pub fn len_interval(&self, node: &Node) -> Iv {
        match &node.kind {
            Kind::List { elems } => {
                let n = elems.len() as i128;
                (Some(n), Some(n))
            }
            Kind::Map { pairs } => {
                let n = pairs.len() as i128;
                (Some(n), Some(n))
            }
            Kind::Lit(Lit::Text(s)) => {
                let n = s.chars().count() as i128;
                (Some(n), Some(n))
            }
            Kind::Var(nm) => {
                if let Some(v) = self.lens.get(nm) {
                    return *v;
                }
                if let Some(v) = self.len_entry.get(nm) {
                    return *v;
                }
                (Some(0), None)
            }
            Kind::Old(nm) => {
                if let Some(v) = self.len_entry.get(nm) {
                    return *v;
                }
                (Some(0), None)
            }
            _ => (Some(0), None),
        }
    }
}

/// Mapa de contrato en un sitio (espejo del dict cmap).
pub struct CmapV {
    pub params_f: HashMap<String, Form>,
    pub params_fin: HashMap<String, Option<FinSet>>,
    pub params_bf: HashMap<String, Option<Form>>,
    pub old_f: HashMap<String, Form>,
    pub old_fin: HashMap<String, Option<FinSet>>,
    pub result_f: Option<Form>,
    pub result_fin: Option<FinSet>,
    pub len_iv: HashMap<String, Iv>,
    pub len_form: HashMap<String, Form>,
    pub result_len: Iv,
    pub cons: Vec<(Form, String)>,
}

impl CmapV {
    fn blank() -> CmapV {
        CmapV {
            params_f: HashMap::new(),
            params_fin: HashMap::new(),
            params_bf: HashMap::new(),
            old_f: HashMap::new(),
            old_fin: HashMap::new(),
            result_f: None,
            result_fin: None,
            len_iv: HashMap::new(),
            len_form: HashMap::new(),
            result_len: (Some(0), None),
            cons: Vec::new(),
        }
    }
}

// ------------------------------------------------------------ control del replay

pub struct FoundData {
    pub cs: CsV,
    pub env: Env,
}

pub enum Ctl {
    Found(Box<FoundData>),
    BadPath,
}

pub type VRes<T> = Result<T, Ctl>;

pub fn nid(n: &Node) -> usize {
    n as *const Node as usize
}

/// Hijos directos de un nodo (mismo orden que el recorrido del productor).
pub fn for_each_child<'a>(node: &'a Node, f: &mut dyn FnMut(&'a Node)) {
    match &node.kind {
        Kind::Bin { a, b, .. } => {
            f(a);
            f(b);
        }
        Kind::Un { a } | Kind::Neg { a } => f(a),
        Kind::In { a, .. } => f(a),
        Kind::Index { a, idx } => {
            f(a);
            f(idx);
        }
        Kind::Field { a, .. } => f(a),
        Kind::Ctor { args, .. } => {
            for arg in args {
                f(&arg.v);
            }
        }
        Kind::List { elems } => {
            for e in elems {
                f(e);
            }
        }
        Kind::Map { pairs } => {
            for (k2, v2) in pairs {
                f(k2);
                f(v2);
            }
        }
        Kind::Call { f: callee, args } => {
            f(callee);
            for a in args {
                f(a);
            }
        }
        Kind::VarDecl { init, .. } => f(init),
        Kind::Assign { path, init, .. } => {
            for step in path {
                if let TargetStep::Index { idx, .. } = step {
                    f(idx);
                }
            }
            f(init);
        }
        Kind::ExprStmt { e } => f(e),
        Kind::If { cond, then, els, .. } => {
            f(cond);
            for s in then {
                f(s);
            }
            if let Some(es) = els {
                for s in es {
                    f(s);
                }
            }
        }
        Kind::Each { seq, body, .. } => {
            f(seq);
            for s in body {
                f(s);
            }
        }
        Kind::While { cond, body } => {
            f(cond);
            for s in body {
                f(s);
            }
        }
        Kind::Loop { body } => {
            for s in body {
                f(s);
            }
        }
        Kind::Cases { scrut, arms, other } => {
            f(scrut);
            for arm in arms {
                f(&arm.pat);
                for s in &arm.body {
                    f(s);
                }
            }
            if let Some(o) = other {
                for s in o {
                    f(s);
                }
            }
        }
        Kind::Return { e } => f(e),
        Kind::Fnlit { body, .. } => {
            for s in body {
                f(s);
            }
        }
        _ => {}
    }
}

pub fn contains_ptr(node: &Node, target: usize) -> bool {
    if nid(node) == target {
        return true;
    }
    let mut found = false;
    for_each_child(node, &mut |c| {
        if contains_ptr(c, target) {
            found = true;
        }
    });
    found
}

pub fn block_contains(stmts: &[Node], target: usize) -> bool {
    stmts.iter().any(|s| contains_ptr(s, target))
}

pub fn node_mentions(node: &Node, name: &str) -> bool {
    match &node.kind {
        Kind::Var(nm) => nm == name,
        _ => {
            let mut found = false;
            for_each_child(node, &mut |c| {
                if node_mentions(c, name) {
                    found = true;
                }
            });
            found
        }
    }
}

/// Variables asignadas en un cuerpo (espejo de cp_assigned_vars).
pub fn assigned_vars(stmts: &[Node]) -> Vec<String> {
    fn walk(node: &Node, out: &mut BTreeSet<String>) {
        match &node.kind {
            Kind::Fnlit { .. } => return,
            Kind::Assign { name, .. } => {
                out.insert(name.clone());
            }
            Kind::Call { args, .. } => {
                for a in args {
                    if a.change_arg.get() {
                        if let Kind::Var(nm) = &a.kind {
                            out.insert(nm.clone());
                        }
                    }
                }
            }
            _ => {}
        }
        for_each_child(node, &mut |c| walk(c, out));
    }
    let mut set = BTreeSet::new();
    for s in stmts {
        walk(s, &mut set);
    }
    set.into_iter().collect()
}

/// ¿El bloque siempre retorna? (espejo de returns_always del espec).
pub fn returns_always(stmts: &[Node]) -> bool {
    if stmts.is_empty() {
        return false;
    }
    let last = &stmts[stmts.len() - 1];
    match &last.kind {
        Kind::Return { .. } => true,
        Kind::If { then, els: Some(es), .. } => {
            returns_always(then) && returns_always(es)
        }
        Kind::Loop { body } => returns_always(body),
        Kind::Cases { arms, other: Some(o), .. } => {
            returns_always(o) && arms.iter().all(|a| returns_always(&a.body))
        }
        _ => false,
    }
}

// ------------------------------------------------------------ tipos ligeros

fn sat_i64(x: i128) -> i64 {
    if x < i64::MIN as i128 {
        i64::MIN
    } else if x > i64::MAX as i128 {
        i64::MAX
    } else {
        x as i64
    }
}

/// Inferencia ligera de tipos para el replay (espejo de _typeof).
pub fn typeof_(node: &Node, env: &Env, v: &V) -> Ty {
    let aliases = &v.ctx.aliases;
    match &node.kind {
        Kind::Lit(l) => match l {
            Lit::Bool(_) => Ty::Base("Bool".into()),
            Lit::Int(x) => Ty::Range { lo: *x, hi: *x, closed: true },
            Lit::Float(_) => Ty::Base("Real".into()),
            Lit::Text(_) => Ty::Base("Text".into()),
            Lit::Bytes(_) => Ty::Base("Bytes".into()),
            Lit::None_ => Ty::None_,
        },
        Kind::Var(nm) | Kind::Old(nm) => {
            env.get(nm).cloned().unwrap_or(Ty::Any)
        }
        Kind::Neg { a } => {
            let ta = resolve(&typeof_(a, env, v), aliases);
            match &ta {
                Ty::Range { lo, hi, closed } => Ty::Range {
                    lo: hi.saturating_neg(),
                    hi: lo.saturating_neg(),
                    closed: *closed,
                },
                _ => {
                    if is_intish(&ta, aliases) {
                        Ty::Base("Int".into())
                    } else {
                        Ty::Any
                    }
                }
            }
        }
        Kind::Field { a, name } => {
            if name == "len" {
                return Ty::Range { lo: i64::MIN, hi: i64::MAX, closed: true };
            }
            let to = resolve(&typeof_(a, env, v), aliases);
            if let Ty::Struct(fields) = &to {
                for (f, ft) in fields {
                    if f == name {
                        return ft.clone();
                    }
                }
            }
            Ty::Any
        }
        Kind::Index { a, .. } => {
            let to = resolve(&typeof_(a, env, v), aliases);
            match &to {
                Ty::List(e, ..) => (**e).clone(),
                Ty::Map(_, val, ..) => (**val).clone(),
                _ => Ty::Any,
            }
        }
        Kind::Call { f, .. } => {
            if let Kind::Var(nm) = &f.kind {
                if let Some(fd) = v.funcs.get(nm) {
                    return fd.ret.clone().unwrap_or(Ty::None_);
                }
                if nm == "print" {
                    return Ty::None_;
                }
                if !env.contains_key(nm.as_str())
                    && matches!(
                        nm.as_str(),
                        "channel" | "send" | "recv" | "shared" | "permit"
                            | "reclaim" | "get" | "set" | "push" | "read"
                            | "save" | "text"
                    )
                {
                    let cargs: Vec<&Node> = match &node.kind {
                        Kind::Call { args, .. } => {
                            args.iter().collect::<Vec<_>>()
                        }
                        _ => Vec::new(),
                    };
                    let terr = |env: &Env, n: &Node| {
                        resolve(&typeof_(n, env, v), aliases)
                    };
                    return match nm.as_str() {
                        "channel" => {
                            Ty::Chan(Box::new(Ty::Any), 0, 0)
                        }
                        "send" | "set" => Ty::None_,
                        "recv" if !cargs.is_empty() => {
                            let r = terr(env, cargs[0]);
                            if let Ty::Chan(e, ..) = r {
                                *e
                            } else {
                                Ty::Any
                            }
                        }
                        "shared" if !cargs.is_empty() => Ty::Shared(
                            Box::new(typeof_(cargs[0], env, v)),
                         0, 0),
                        "permit" if !cargs.is_empty() => {
                            let r = terr(env, cargs[0]);
                            if let Ty::Shared(e, ..) = r {
                                Ty::Permit(e, 0, 0)
                            } else {
                                Ty::Any
                            }
                        }
                        "reclaim" if !cargs.is_empty() => {
                            let r = terr(env, cargs[0]);
                            if let Ty::Permit(e, ..) = r {
                                Ty::Shared(e, 0, 0)
                            } else {
                                Ty::Any
                            }
                        }
                        "get" if !cargs.is_empty() => {
                            let r = terr(env, cargs[0]);
                            if let Ty::Shared(e, ..) | Ty::Permit(e, ..) = r {
                                *e
                            } else {
                                Ty::Any
                            }
                        }
                        "push" if !cargs.is_empty() => {
                            let r = terr(env, cargs[0]);
                            let mut elem = match r {
                                Ty::List(e, ..) => *e,
                                _ => Ty::Any,
                            };
                            if cargs.len() > 1 {
                                let t1 = typeof_(cargs[1], env, v);
                                if !matches!(
                                    subset3(&t1, &elem, aliases),
                                    Trit::Yes
                                ) {
                                    elem = Ty::union(elem, t1);
                                }
                            }
                            Ty::List(Box::new(elem), 0, 0)
                        }
                        "read" => Ty::Base("Bytes".into()),
                        "save" => Ty::None_,
                        "text" => Ty::Base("Text".into()),
                        _ => Ty::Any,
                    };
                }
            }
            Ty::Any
        }
        Kind::Fnlit { params, ret, .. } => Ty::Func(
            params.iter().map(|p| p.ty.clone()).collect(),
            Box::new(ret.clone().unwrap_or(Ty::None_)),
        ),
        Kind::If { then, els, .. } => {
            let tt = typeof_block(then, env, v);
            let te = match els {
                Some(es) => typeof_block(es, env, v),
                None => Ty::None_,
            };
            Ty::union(tt, te)
        }
        Kind::List { elems } => {
            if elems.is_empty() {
                return Ty::List(Box::new(Ty::Any), 0, 0);
            }
            let mut u: Option<Ty> = None;
            for e in elems {
                let t = typeof_(e, env, v);
                u = Some(match u {
                    None => t,
                    Some(prev) => Ty::union(prev, t),
                });
            }
            Ty::List(Box::new(u.unwrap()), 0, 0)
        }
        Kind::Bin { op, a, b } => {
            if matches!(op.as_str(), "and" | "or" | "==" | "<>" | "<" | "<=" | ">" | ">=") {
                return Ty::Base("Bool".into());
            }
            let ta = typeof_(a, env, v);
            let tb = typeof_(b, env, v);
            let ra = resolve(&ta, aliases);
            let rb = resolve(&tb, aliases);
            if op == "+"
                && matches!(&ra, Ty::Base(x) if x == "Text")
                && matches!(&rb, Ty::Base(x) if x == "Text")
            {
                return Ty::Base("Text".into());
            }
            if is_intish(&ta, aliases) && is_intish(&tb, aliases) {
                let ia = interval(&ta, aliases);
                let ib = interval(&tb, aliases);
                if let (Some(x), Some(y)) = (ia, ib) {
                    if let Some((l, h)) = int_op_bounds(
                        op,
                        (x.0 as i128, x.1 as i128),
                        (y.0 as i128, y.1 as i128),
                    ) {
                        return Ty::Range {
                            lo: sat_i64(l),
                            hi: sat_i64(h),
                            closed: true,
                        };
                    }
                }
                let sa = choose_size(&ta, aliases);
                let sb = choose_size(&tb, aliases);
                let bits = sa.0.max(sb.0) as u32;
                if sa.4 && sb.4 {
                    return Ty::Range {
                        lo: 0,
                        hi: sat_i64((1i128 << bits) - 1),
                        closed: true,
                    };
                }
                return Ty::Range {
                    lo: sat_i64(-(1i128 << (bits - 1))),
                    hi: sat_i64((1i128 << (bits - 1)) - 1),
                    closed: true,
                };
            }
            Ty::Any
        }
        Kind::Un { .. } => Ty::Base("Bool".into()),
        _ => Ty::Any,
    }
}

pub fn typeof_block(stmts: &[Node], env: &Env, v: &V) -> Ty {
    let mut env2: Env = env.clone();
    let mut last = Ty::None_;
    for st in stmts {
        match &st.kind {
            Kind::VarDecl { name, init, .. } | Kind::Assign { name, init, .. } => {
                let t = typeof_(init, &env2, v);
                env2.insert(name.clone(), t);
            }
            Kind::ExprStmt { e } => {
                last = typeof_(e, &env2, v);
            }
            Kind::Return { e } => {
                last = typeof_(e, &env2, v);
            }
            _ => {}
        }
    }
    last
}

// ------------------------------------------------------------ formas en el cuerpo

/// Cotas de resultado de una funcion desde sus `ensures` (espejo de
/// cp_solve_result_bounds): solo traduccion de clausulas, sin FM.
pub fn result_bounds(v: &V, name: &str) -> Iv {
    if let Some(iv) = v.bounds.borrow().get(name) {
        return *iv;
    }
    let iv = {
        let fd = match v.funcs.get(name) {
            Some(fd) => fd,
            None => return (None, None),
        };
        solve_result_bounds(fd, v)
    };
    v.bounds.borrow_mut().insert(name.to_string(), iv);
    iv
}

fn solve_result_bounds(fd: &FuncInfo, v: &V) -> Iv {
    let ret_t = fd.ret.clone().unwrap_or(Ty::None_);
    let iv = interval_type(Some(&ret_t), &v.ctx);
    if fd.ensures.is_empty() {
        return iv;
    }
    let mut mini = CsV::new();
    let (params_f, _) = entry_maps(fd.params, &mut mini, v);
    mini.atoms.insert("R".to_string(), iv);
    let mut c = BTreeMap::new();
    c.insert("R".to_string(), 1);
    let mut cmap = CmapV::blank();
    cmap.params_f = params_f.clone();
    cmap.old_f = params_f;
    cmap.result_f = Some(Form { c, k: 0, e: (Some(0), Some(0)) });
    cmap.len_iv = mini
        .len_entry
        .iter()
        .map(|(k2, v2)| (k2.clone(), *v2))
        .collect();
    cmap.result_len = (Some(0), None);
    let (mut lo, mut hi) = iv;
    for clause in fd.ensures {
        for at in flatten_atoms(clause, true) {
            match at {
                EAtom::In { expr, ty, pol } => {
                    if pol {
                        if let Kind::Var(nm) = &expr.kind {
                            if nm == "result" {
                                if let Ty::Range { lo: rlo, hi: rhi, closed } =
                                    resolve(ty, &v.ctx.aliases)
                                {
                                    let hiv = if closed {
                                        rhi as i128
                                    } else {
                                        rhi as i128 - 1
                                    };
                                    let l2 = rlo as i128;
                                    lo = Some(match lo {
                                        None => l2,
                                        Some(x) => x.max(l2),
                                    });
                                    hi = Some(match hi {
                                        None => hiv,
                                        Some(x) => x.min(hiv),
                                    });
                                }
                            }
                        }
                    }
                }
                EAtom::Cmp { op, l, r } => {
                    if op == "<>" {
                        continue;
                    }
                    let fa = contract_form(l, &cmap, &mut mini, v);
                    let fb = contract_form(r, &cmap, &mut mini, v);
                    let d = match fsub(&fa, &fb) {
                        Some(d) => d,
                        None => continue,
                    };
                    if d.c.keys().any(|a| a != "R") {
                        continue;
                    }
                    let mut les: Vec<Form> = Vec::new();
                    match op.as_str() {
                        "<=" | "==" => les.push(d.clone()),
                        "<" => les.push(form_plus(&d, 1)),
                        _ => {}
                    }
                    match op.as_str() {
                        ">=" | "==" => match fscale(&d, -1) {
                            Some(f) => les.push(f),
                            None => {}
                        },
                        ">" => match fscale(&d, -1) {
                            Some(f) => les.push(form_plus(&f, 1)),
                            None => {}
                        },
                        _ => {}
                    }
                    for e in les {
                        let cf = e.c.get("R").copied().unwrap_or(0);
                        let elo = e.e.0;
                        if cf == 0 || elo.is_none() {
                            continue;
                        }
                        // thr = (-k - elo) / cf como fraccion con denominador > 0
                        let (num, den) = if cf > 0 {
                            (-e.k - elo.unwrap(), cf)
                        } else {
                            (e.k + elo.unwrap(), -cf)
                        };
                        if cf > 0 {
                            let b = num.div_euclid(den);
                            hi = Some(match hi {
                                None => b,
                                Some(x) => x.min(b),
                            });
                        } else {
                            let b = -((-num).div_euclid(den));
                            lo = Some(match lo {
                                None => b,
                                Some(x) => x.max(b),
                            });
                        }
                    }
                }
            }
        }
    }
    (satb(lo), satb(hi))
}

/// Intervalo de una expresion en el cuerpo (espejo de _v_interval_eval).
pub fn interval_eval(node: &Node, cs: &CsV, env: &Env, v: &V) -> Iv {
    match &node.kind {
        Kind::Lit(Lit::Int(x)) => {
            let s = satb(Some(*x as i128));
            (s, s)
        }
        Kind::Lit(_) => (None, None),
        Kind::Var(nm) => match cs.viv.get(nm) {
            Some(iv) => *iv,
            None => interval_type(Some(&typeof_(node, env, v)), &v.ctx),
        },
        Kind::Neg { a } => iv_neg(interval_eval(a, cs, env, v)),
        Kind::Field { a, name } if name == "len" => cs.len_interval(a),
        Kind::Bin { op, a, b } => {
            let ia = interval_eval(a, cs, env, v);
            let ib = interval_eval(b, cs, env, v);
            match op.as_str() {
                "+" => iv_add(ia, ib),
                "-" => iv_sub(ia, ib),
                "*" => iv_mul(ia, ib),
                "/" | "%" => iv_divmod(op, ia, ib),
                _ => interval_type(Some(&typeof_(node, env, v)), &v.ctx),
            }
        }
        Kind::Call { f, .. } => {
            let mut iv = interval_type(Some(&typeof_(node, env, v)), &v.ctx);
            if let Kind::Var(nm) = &f.kind {
                if v.funcs.contains_key(nm) {
                    iv = iv_inter(iv, result_bounds(v, nm));
                }
            }
            iv
        }
        _ => interval_type(Some(&typeof_(node, env, v)), &v.ctx),
    }
}

fn int_form_r(node: &Node, cs: &mut CsV, env: &Env, v: &V) -> Option<Form> {
    match &node.kind {
        Kind::Lit(Lit::Int(x)) => fconst(*x as i128),
        Kind::Lit(_) => Some(cs.opaque(interval_eval(node, cs, env, v), None)),
        Kind::Var(nm) => {
            if let Some(f) = cs.forms.get(nm) {
                return Some(f.clone());
            }
            let iv = match cs.viv.get(nm) {
                Some(x) => *x,
                None => interval_type(Some(&typeof_(node, env, v)), &v.ctx),
            };
            Some(cs.opaque(iv, Some(nm)))
        }
        Kind::Neg { a } => {
            let f = int_form_r(a, cs, env, v)?;
            fscale(&f, -1)
        }
        Kind::Bin { op, a, b } if op == "+" || op == "-" || op == "*" => {
            let lf = int_form_r(a, cs, env, v)?;
            let rf = int_form_r(b, cs, env, v)?;
            match op.as_str() {
                "+" => fadd(&lf, &rf),
                "-" => fsub(&lf, &rf),
                _ => {
                    if lf.c.is_empty() {
                        fscale(&rf, lf.k)
                    } else if rf.c.is_empty() {
                        fscale(&lf, rf.k)
                    } else {
                        Some(cs.opaque(interval_eval(node, cs, env, v), None))
                    }
                }
            }
        }
        _ => Some(cs.opaque(interval_eval(node, cs, env, v), None)),
    }
}

/// Forma entera (espejo de _v_int_form: con respaldo opaco libre).
pub fn int_form(node: &Node, cs: &mut CsV, env: &Env, v: &V) -> Form {
    match int_form_r(node, cs, env, v) {
        Some(f) => f,
        None => cs.opaque(interval_eval(node, cs, env, v), None),
    }
}

// ------------------------------------------------------------ formas de contrato

fn contract_len(obj: &Node, cmap: &CmapV) -> Iv {
    match &obj.kind {
        Kind::Var(nm) => {
            if nm == "result" {
                return cmap.result_len;
            }
            cmap.len_iv.get(nm).copied().unwrap_or((Some(0), None))
        }
        Kind::Old(nm) => cmap.len_iv.get(nm).copied().unwrap_or((Some(0), None)),
        _ => (Some(0), None),
    }
}

fn contract_form_r(node: &Node, cmap: &CmapV, cs: &mut CsV, v: &V) -> Option<Form> {
    match &node.kind {
        Kind::Lit(Lit::Int(x)) => fconst(*x as i128),
        Kind::Lit(_) => Some(cs.opaque((None, None), None)),
        Kind::Var(nm) => {
            if nm == "result" {
                return match &cmap.result_f {
                    Some(f) => Some(f.clone()),
                    None => Some(cs.opaque((None, None), None)),
                };
            }
            match cmap.params_f.get(nm) {
                Some(f) => Some(f.clone()),
                None => Some(cs.opaque((None, None), None)),
            }
        }
        Kind::Old(nm) => match cmap.old_f.get(nm) {
            Some(f) => Some(f.clone()),
            None => Some(cs.opaque((None, None), None)),
        },
        Kind::Neg { a } => {
            let f = contract_form_r(a, cmap, cs, v)?;
            fscale(&f, -1)
        }
        Kind::Field { a, name } if name == "len" => {
            let nm = match &a.kind {
                Kind::Var(n2) if n2 != "result" => Some(n2.clone()),
                Kind::Old(n2) => Some(n2.clone()),
                _ => None,
            };
            if let Some(nm) = nm {
                if let Some(f) = cmap.len_form.get(&nm) {
                    return Some(f.clone());
                }
            }
            Some(cs.opaque(contract_len(a, cmap), None))
        }
        Kind::Bin { op, a, b } if op == "+" || op == "-" || op == "*" => {
            let lf = contract_form_r(a, cmap, cs, v)?;
            let rf = contract_form_r(b, cmap, cs, v)?;
            match op.as_str() {
                "+" => fadd(&lf, &rf),
                "-" => fsub(&lf, &rf),
                _ => {
                    if lf.c.is_empty() {
                        fscale(&rf, lf.k)
                    } else if rf.c.is_empty() {
                        fscale(&lf, rf.k)
                    } else {
                        let ia = cs.form_interval(&lf);
                        let ib = cs.form_interval(&rf);
                        Some(cs.opaque(iv_mul(ia, ib), None))
                    }
                }
            }
        }
        _ => Some(cs.opaque((None, None), None)),
    }
}

/// Forma de una expresion de contrato (espejo de _v_contract_form).
pub fn contract_form(node: &Node, cmap: &CmapV, cs: &mut CsV, v: &V) -> Form {
    match contract_form_r(node, cmap, cs, v) {
        Some(f) => f,
        None => cs.opaque((None, None), None),
    }
}

/// Forma 0/1 de una expresion booleana de contrato (espejo de _v_bool_form).
pub fn bool_form(node: &Node, cmap: &CmapV, cs: &mut CsV, v: &V) -> Option<Form> {
    match &node.kind {
        Kind::Lit(l) => match l {
            Lit::Bool(true) => fconst(1),
            Lit::Bool(false) => fconst(0),
            Lit::Int(x) => fconst(*x as i128),
            _ => None,
        },
        Kind::Var(nm) => {
            if nm == "result" {
                if let Some(f) = &cmap.result_f {
                    return Some(f.clone());
                }
                let mut c = BTreeMap::new();
                c.insert("result".to_string(), 1);
                return Some(Form { c, k: 0, e: (Some(0), Some(0)) });
            }
            if let Some(f) = cmap.params_f.get(nm) {
                return Some(f.clone());
            }
            if let Some(Some(f)) = cmap.params_bf.get(nm).map(|o| o.clone()) {
                return Some(f);
            }
            let mut c = BTreeMap::new();
            c.insert(format!("b:{nm}"), 1);
            Some(Form { c, k: 0, e: (Some(0), Some(0)) })
        }
        Kind::Old(nm) => {
            if let Some(f) = cmap.old_f.get(nm) {
                return Some(f.clone());
            }
            let mut c = BTreeMap::new();
            c.insert(format!("b:old:{nm}"), 1);
            Some(Form { c, k: 0, e: (Some(0), Some(0)) })
        }
        Kind::Un { a } => {
            let f = bool_form(a, cmap, cs, v)?;
            fsub(&fconst(1)?, &f)
        }
        Kind::Neg { a } => {
            let f = bool_form(a, cmap, cs, v)?;
            fscale(&f, -1)
        }
        _ => Some(contract_form(node, cmap, cs, v)),
    }
}

/// Forma 0/1 de un argumento Bool en una llamada (espejo de _v_bool_expr_form).
pub fn bool_expr_form(arg: &Node, cs: &mut CsV, env: &Env, v: &V) -> Option<Form> {
    match &arg.kind {
        Kind::Lit(l) => match l {
            Lit::Bool(true) => fconst(1),
            Lit::Bool(false) => fconst(0),
            Lit::Int(x) => fconst(*x as i128),
            _ => None,
        },
        Kind::Var(nm) => {
            if let Some(f) = cs.forms.get(nm) {
                return Some(f.clone());
            }
            let mut c = BTreeMap::new();
            c.insert(format!("b:{nm}"), 1);
            Some(Form { c, k: 0, e: (Some(0), Some(0)) })
        }
        Kind::Un { a } => {
            let f = bool_expr_form(a, cs, env, v)?;
            fsub(&fconst(1)?, &f)
        }
        Kind::Neg { a } => {
            let f = bool_expr_form(a, cs, env, v)?;
            fscale(&f, -1)
        }
        _ => Some(int_form(arg, cs, env, v)),
    }
}

// ------------------------------------------------------------ conjuntos finitos del cuerpo

/// Conjunto de valores posibles (espejo de _v_finset_body).
pub fn finset_body(node: &Node, cs: &mut CsV, env: &Env, v: &V) -> Option<FinSet> {
    match &node.kind {
        Kind::Lit(l) => Some(vec![FinVal::from_lit(l)]),
        Kind::Var(nm) => match cs.fin.get(nm) {
            Some(x) => x.clone(),
            None => finset_type(Some(&typeof_(node, env, v)), &v.ctx),
        },
        Kind::Un { a } => {
            let s = finset_body(a, cs, env, v)?;
            let mut out: FinSet = Vec::new();
            for x in &s {
                if let FinVal::Bool(b) = x {
                    out.push(FinVal::Bool(!*b));
                }
            }
            Some(out)
        }
        Kind::Bin { op, a, b } if op == "and" || op == "or" => {
            let sa = finset_body(a, cs, env, v)?;
            let sb = finset_body(b, cs, env, v)?;
            let mut out: FinSet = Vec::new();
            for x in &sa {
                for y in &sb {
                    if let (FinVal::Bool(p), FinVal::Bool(q)) = (x, y) {
                        let r = if op == "and" { *p && *q } else { *p || *q };
                        let val = FinVal::Bool(r);
                        if !out.iter().any(|z| z.py_eq(&val)) {
                            out.push(val);
                        }
                    }
                }
            }
            Some(out)
        }
        Kind::Bin { op, .. } if matches!(op.as_str(), "<" | "<=" | ">" | ">=" | "==" | "<>") => {
            match bool_body(node, cs, env, v) {
                Some(true) => Some(vec![FinVal::Bool(true)]),
                Some(false) => Some(vec![FinVal::Bool(false)]),
                None => Some(vec![FinVal::Bool(true), FinVal::Bool(false)]),
            }
        }
        Kind::In { .. } => match bool_body(node, cs, env, v) {
            Some(true) => Some(vec![FinVal::Bool(true)]),
            Some(false) => Some(vec![FinVal::Bool(false)]),
            None => Some(vec![FinVal::Bool(true), FinVal::Bool(false)]),
        },
        _ => finset_type(Some(&typeof_(node, env, v)), &v.ctx),
    }
}

/// Trit de una expresion del cuerpo (espejo de _v_bool_body).
pub fn bool_body(node: &Node, cs: &mut CsV, env: &Env, v: &V) -> Option<bool> {
    match &node.kind {
        Kind::Lit(Lit::Bool(b)) => Some(*b),
        Kind::Lit(_) => None,
        Kind::Var(nm) => {
            let s = match cs.fin.get(nm) {
                Some(x) => x.clone(),
                None => finset_type(Some(&typeof_(node, env, v)), &v.ctx),
            };
            trit_of_set(s.as_ref())
        }
        Kind::Un { a } => flip3(bool_body(a, cs, env, v)),
        Kind::Bin { op, a, b } if op == "and" => {
            let x = bool_body(a, cs, env, v);
            let y = bool_body(b, cs, env, v);
            and3(x, y)
        }
        Kind::Bin { op, a, b } if op == "or" => {
            let x = bool_body(a, cs, env, v);
            let y = bool_body(b, cs, env, v);
            or3(x, y)
        }
        Kind::Bin { op, a, b } if is_cmp_op(op) => {
            let ca = cat(Some(&typeof_(a, env, v)), &v.ctx);
            let cb = cat(Some(&typeof_(b, env, v)), &v.ctx);
            if ca == "int" && cb == "int" {
                let fa = int_form(a, cs, env, v);
                let fb = int_form(b, cs, env, v);
                return finproof_cmp(&fa, &fb, op, node, cs, env, v, None);
            }
            if op == "==" || op == "<>" {
                let sa = finset_body(a, cs, env, v)?;
                let sb = finset_body(b, cs, env, v)?;
                let r = finset_eq_trit(&sa, &sb, op);
                return r;
            }
            None
        }
        Kind::In { a, ty } => {
            let rt = resolve(ty, &v.ctx.aliases);
            let (lo, hi) = match &rt {
                Ty::Range { lo, hi, closed } => {
                    (*lo as i128, if *closed { *hi as i128 } else { *hi as i128 - 1 })
                }
                _ => return None,
            };
            let f = int_form(a, cs, env, v);
            let flo = fconst(lo)?;
            let fhi = fconst(hi)?;
            let t1 = finproof_cmp(&f, &flo, ">=", node, cs, env, v, Some(0));
            let t2 = finproof_cmp(&f, &fhi, "<=", node, cs, env, v, Some(1));
            and3(t1, t2)
        }
        _ => trit_of_set(finset_type(Some(&typeof_(node, env, v)), &v.ctx).as_ref()),
    }
}

// ------------------------------------------------------------ refinamiento de estado

/// Refina viv con los atomos de unas expresiones (espejo de _v_refine_viv).
pub fn refine_viv(cs: &mut CsV, exprs: &[(Node, bool)], env: &Env, v: &V) {
    let mut atoms: Vec<EAtom> = Vec::new();
    for (e, pol) in exprs {
        atoms.extend(flatten_atoms(e, *pol));
    }
    if atoms.is_empty() {
        return;
    }
    for _ in 0..(cs.viv.len() + 2) {
        let mut changed = false;
        for at in &atoms {
            match at {
                EAtom::In { expr, ty, pol } => {
                    if !*pol {
                        continue;
                    }
                    let nm = match &expr.kind {
                        Kind::Var(nm) => nm.clone(),
                        _ => continue,
                    };
                    if !cs.viv.contains_key(&nm) {
                        continue;
                    }
                    if let Ty::Range { lo, hi, closed } =
                        resolve(ty, &v.ctx.aliases)
                    {
                        let hiv = if closed { hi as i128 } else { hi as i128 - 1 };
                        let new = iv_inter(
                            cs.viv[&nm],
                            (satb(Some(lo as i128)), satb(Some(hiv))),
                        );
                        if new != cs.viv[&nm] {
                            cs.viv.insert(nm, new);
                            changed = true;
                        }
                    }
                }
                EAtom::Cmp { op, l, r } => {
                    for (side, other, rev) in [(l, r, false), (r, l, true)] {
                        let nm = match &side.kind {
                            Kind::Var(x) => x.clone(),
                            _ => continue,
                        };
                        if !cs.viv.contains_key(&nm) || node_mentions(other, &nm) {
                            continue;
                        }
                        let oiv = interval_eval(other, cs, env, v);
                        let eff = if rev { flip_op(op) } else { op.clone() };
                        if eff == "<>" {
                            continue;
                        }
                        let new = iv_tighten(cs.viv[&nm], &eff, oiv);
                        if new != cs.viv[&nm] {
                            cs.viv.insert(nm, new);
                            changed = true;
                        }
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }
}

enum ConjItem<'a> {
    VarBool(&'a Node, bool),
    Eq(&'a Node, &'a Node, bool),
}

/// Coyunturas Bool de un predicado (espejo de _cp_bool_conjuncts).
fn bool_conjuncts<'a>(node: &'a Node, pol: bool, out: &mut Vec<ConjItem<'a>>) {
    match &node.kind {
        Kind::Bin { op, a, b } if op == "and" && pol => {
            bool_conjuncts(a, true, out);
            bool_conjuncts(b, true, out);
        }
        Kind::Bin { op, a, b } if op == "or" && !pol => {
            bool_conjuncts(a, false, out);
            bool_conjuncts(b, false, out);
        }
        Kind::Un { a } => bool_conjuncts(a, !pol, out),
        Kind::Var(_) => out.push(ConjItem::VarBool(node, pol)),
        Kind::Bin { op, a, b } if op == "==" || op == "<>" => {
            let eff = (op == "==") == pol;
            out.push(ConjItem::Eq(a, b, eff));
        }
        _ => {}
    }
}

/// Refina fin con coyunturas (espejo de _v_refine_fin_from).
pub fn refine_fin_from(cs: &mut CsV, expr: &Node, pol: bool, env: &Env, v: &V) {
    let mut items: Vec<ConjItem> = Vec::new();
    bool_conjuncts(expr, pol, &mut items);
    if items.is_empty() {
        return;
    }
    for _ in 0..2 {
        let mut changed = false;
        for item in &items {
            match item {
                ConjItem::VarBool(node, want_true) => {
                    let nm = match &node.kind {
                        Kind::Var(n) => n.clone(),
                        _ => continue,
                    };
                    let cur = match cs.fin.get(&nm) {
                        Some(Some(s)) => s.clone(),
                        _ => continue,
                    };
                    let want = vec![FinVal::Bool(*want_true)];
                    let new = fs_inter(&cur, &want);
                    if !fs_eq(&new, &cur) {
                        cs.fin.insert(nm, Some(new));
                        changed = true;
                    }
                }
                ConjItem::Eq(a, b, eff) => {
                    for (side, other) in [(a, b), (b, a)] {
                        let nm = match &side.kind {
                            Kind::Var(n) => n.clone(),
                            _ => continue,
                        };
                        let cur = match cs.fin.get(&nm) {
                            Some(Some(s)) => s.clone(),
                            _ => continue,
                        };
                        let ofs = match finset_body(other, cs, env, v) {
                            Some(s) => s,
                            None => continue,
                        };
                        let new = if *eff {
                            fs_inter(&cur, &ofs)
                        } else {
                            fs_diff(&cur, &ofs)
                        };
                        if !fs_eq(&new, &cur) {
                            cs.fin.insert(nm, Some(new));
                            changed = true;
                        }
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }
}

/// Actualiza el estado tras una declaracion/asignacion (espejo de _v_set_var).
#[allow(clippy::too_many_arguments)]
pub fn set_var(
    cs: &mut CsV,
    name: &str,
    expr: &Node,
    expr_ty: &Ty,
    declared_ty: Option<&Ty>,
    subset_yes: bool,
    env: &Env,
    v: &V,
) {
    let cat_v = cat(Some(expr_ty), &v.ctx);
    let dcat = declared_ty.map(|t| cat(Some(t), &v.ctx));
    let dcat_is = |x: &str| dcat.as_deref() == Some(x);
    if cat_v == "int" || dcat_is("int") {
        let decl_iv = if let Some(dt) = declared_ty {
            interval_type(Some(dt), &v.ctx)
        } else if let Some(iv) = cs.decl_iv.get(name) {
            *iv
        } else {
            interval_type(Some(&widen(expr_ty, &v.ctx.aliases)), &v.ctx)
        };
        let f = int_form(expr, cs, env, v);
        let fi = cs.form_interval(&f);
        let viv = iv_inter(fi, decl_iv);
        let stored = if subset_yes {
            f
        } else {
            cs.opaque(viv, Some(name))
        };
        cs.forms.insert(name.to_string(), stored);
        cs.viv.insert(name.to_string(), viv);
        cs.decl_iv.insert(name.to_string(), decl_iv);
        cs.fin.remove(name);
        cs.decl_fin.remove(name);
    } else if FINCATS.contains(&cat_v.as_str())
        || dcat.as_deref().map(|d| FINCATS.contains(&d)).unwrap_or(false)
    {
        let mut fs = finset_body(expr, cs, env, v);
        let dfs = if let Some(dt) = declared_ty {
            finset_type(Some(dt), &v.ctx)
        } else if let Some(d) = cs.decl_fin.get(name) {
            d.clone()
        } else {
            finset_type(Some(&widen(expr_ty, &v.ctx.aliases)), &v.ctx)
        };
        if let (Some(f0), Some(d0)) = (&fs, &dfs) {
            fs = Some(fs_inter(f0, d0));
        }
        cs.fin.insert(name.to_string(), fs);
        cs.decl_fin.insert(name.to_string(), dfs);
        cs.forms.remove(name);
        cs.viv.remove(name);
        cs.decl_iv.remove(name);
    } else if cat_v == "list"
        || cat_v == "map"
        || cat_v == "text"
        || dcat_is("list")
        || dcat_is("map")
        || dcat_is("text")
    {
        let li = cs.len_interval(expr);
        cs.lens.insert(name.to_string(), li);
        cs.forms.remove(name);
        cs.viv.remove(name);
        cs.decl_iv.remove(name);
        cs.fin.remove(name);
        cs.decl_fin.remove(name);
    } else {
        cs.forms.remove(name);
        cs.viv.remove(name);
        cs.decl_iv.remove(name);
        cs.fin.remove(name);
        cs.decl_fin.remove(name);
        cs.lens.remove(name);
    }
}

/// Restaura el valor de entrada (espejo de _v_reset_var).
pub fn reset_var(cs: &mut CsV, name: &str) {
    if let Some(iv) = cs.decl_iv.get(name).copied() {
        let f = cs.opaque(iv, Some(name));
        cs.forms.insert(name.to_string(), f);
        cs.viv.insert(name.to_string(), iv);
    }
    if let Some(d) = cs.decl_fin.get(name).cloned() {
        cs.fin.insert(name.to_string(), d);
    }
    if cs.lens.contains_key(name) {
        cs.lens.insert(name.to_string(), (Some(0), None));
    }
}

/// Siembra la variable de un bucle (espejo de _v_set_loop_var).
pub fn set_loop_var(cs: &mut CsV, name: &str, elem_ty: &Ty, v: &V) {
    let c = cat(Some(elem_ty), &v.ctx);
    if c == "int" {
        let iv = interval_type(Some(elem_ty), &v.ctx);
        let f = cs.opaque(iv, Some(name));
        cs.forms.insert(name.to_string(), f);
        cs.viv.insert(name.to_string(), iv);
        cs.decl_iv.insert(name.to_string(), iv);
    } else if FINCATS.contains(&c.as_str()) {
        let fs = finset_type(Some(elem_ty), &v.ctx);
        cs.fin.insert(name.to_string(), fs.clone());
        cs.decl_fin.insert(name.to_string(), fs);
    } else if c == "list" || c == "map" || c == "text" {
        cs.lens.insert(name.to_string(), (Some(0), None));
    }
}

/// Fusiona estados al salir de un flujo (espejo de _v_merge_many).
pub fn merge_many(states: Vec<CsV>, pre: &CsV) -> CsV {
    let mut res = pre.clone();
    for s in &states {
        for (at, iv) in &s.atoms {
            res.atoms.insert(at.clone(), *iv);
        }
        res.counter = res.counter.max(s.counter);
        for (k2, v2) in &s.opaque_of {
            res.opaque_of.insert(k2.clone(), v2.clone());
        }
        for (vn, vc) in &s.opaque_ver {
            let e = res.opaque_ver.entry(vn.clone()).or_insert(0);
            *e = (*e).max(*vc);
        }
    }
    for nm in pre.forms.keys().cloned().collect::<Vec<_>>() {
        let fl: Vec<Option<Form>> =
            states.iter().map(|s| s.forms.get(&nm).cloned()).collect();
        let vl: Vec<Option<Iv>> = states
            .iter()
            .map(|s| s.viv.get(&nm).copied().or(pre.viv.get(&nm).copied()))
            .collect();
        let all_same = !fl.is_empty()
            && fl.iter().all(|f| f.is_some())
            && fl.windows(2).all(|w| w[0] == w[1]);
        if all_same {
            res.forms.insert(nm.clone(), fl[0].clone().unwrap());
            res.viv.insert(nm.clone(), vl[0].unwrap_or((None, None)));
        } else {
            let mut hull: Option<Iv> = None;
            for v2 in vl.iter().flatten() {
                hull = Some(match hull {
                    None => *v2,
                    Some(h) => iv_hull(h, *v2),
                });
            }
            let hull = hull.unwrap_or_else(|| {
                pre.viv.get(&nm).copied().unwrap_or((None, None))
            });
            let f = res.opaque(hull, Some(&nm));
            res.forms.insert(nm.clone(), f);
            res.viv.insert(nm.clone(), hull);
        }
    }
    if states.len() == 1 {
        res.cons = states[0].cons.clone();
    }
    for nm in pre.fin.keys().cloned().collect::<Vec<_>>() {
        let vals: Vec<Option<FinSet>> = states
            .iter()
            .map(|s| match s.fin.get(&nm) {
                Some(x) => x.clone(),
                None => pre.fin.get(&nm).cloned().unwrap_or(None),
            })
            .collect();
        if vals.iter().any(|x| x.is_none()) {
            res.fin.insert(nm, None);
        } else {
            let mut u: FinSet = Vec::new();
            for x in vals.iter().flatten() {
                u = fs_union(&u, x);
            }
            res.fin.insert(nm, Some(u));
        }
    }
    for nm in pre.lens.keys().cloned().collect::<Vec<_>>() {
        let mut hull: Option<Iv> = None;
        for s in &states {
            let v2 = s
                .lens
                .get(&nm)
                .copied()
                .unwrap_or(pre.lens[&nm]);
            hull = Some(match hull {
                None => v2,
                Some(h) => iv_hull(h, v2),
            });
        }
        if let Some(h) = hull {
            res.lens.insert(nm, h);
        }
    }
    res
}

/// Aplica una decision de rama (espejo de _v_apply_branch, sin path;
/// el path se deriva aparte con _Decs).
pub fn apply_branch(cs: &mut CsV, cond: &Node, pol: bool, env: &Env, v: &V) {
    let origin = format!(
        "branch:{}:{}",
        cond.line,
        if pol { "T" } else { "F" }
    );
    let add: Vec<Form> = {
        let mut ff = |e: &Node| Some(int_form(e, cs, env, v));
        extract_cons(cond, &mut ff, pol)
    };
    cs.cons
        .extend(add.into_iter().map(|f| (f, origin.clone())));
    refine_viv(cs, &[(cond.clone(), pol)], env, v);
    refine_fin_from(cs, cond, pol, env, v);
}

/// Mapas de entrada de una funcion (espejo de _v_entry_maps).
pub fn entry_maps(
    params: &[Param],
    cs: &mut CsV,
    v: &V,
) -> (HashMap<String, Form>, HashMap<String, Option<FinSet>>) {
    let mut params_f: HashMap<String, Form> = HashMap::new();
    let mut params_fin: HashMap<String, Option<FinSet>> = HashMap::new();
    for prm in params {
        let nm = &prm.name;
        let c = cat(Some(&prm.ty), &v.ctx);
        if c == "int" {
            let at = format!("p:{nm}");
            let iv = interval_type(Some(&prm.ty), &v.ctx);
            cs.atoms.insert(at.clone(), iv);
            cs.entry_atoms.insert(nm.clone(), at.clone());
            cs.atom_param.insert(at.clone(), nm.clone());
            let mut cc = BTreeMap::new();
            cc.insert(at, 1);
            let f = Form { c: cc, k: 0, e: (Some(0), Some(0)) };
            cs.forms.insert(nm.clone(), f.clone());
            cs.viv.insert(nm.clone(), iv);
            cs.decl_iv.insert(nm.clone(), iv);
            params_f.insert(nm.clone(), f);
        } else if FINCATS.contains(&c.as_str()) {
            let fs = finset_type(Some(&prm.ty), &v.ctx);
            cs.fin.insert(nm.clone(), fs.clone());
            cs.decl_fin.insert(nm.clone(), fs.clone());
            cs.entry_fin.insert(nm.clone(), fs.clone());
            params_fin.insert(nm.clone(), fs);
        } else if c == "list" || c == "map" || c == "text" {
            cs.len_entry.insert(nm.clone(), (Some(0), None));
            cs.lens.insert(nm.clone(), (Some(0), None));
            let at = format!("len:{nm}");
            cs.atoms.insert(at.clone(), (Some(0), None));
            cs.len_atoms.insert(nm.clone(), at);
        }
    }
    (params_f, params_fin)
}

fn len_form_map(cs: &CsV) -> HashMap<String, Form> {
    cs.len_atoms
        .iter()
        .map(|(nm, at)| {
            let mut c = BTreeMap::new();
            c.insert(at.clone(), 1);
            (nm.clone(), Form { c, k: 0, e: (Some(0), Some(0)) })
        })
        .collect()
}

/// Estado inicial de una funcion (espejo de _v_init_fundef_cs).
pub fn init_fundef_cs(fd: &FuncInfo, v: &V) -> CsV {
    let mut cs = CsV::new();
    let (params_f, params_fin) = entry_maps(fd.params, &mut cs, v);
    let mut cmap = CmapV::blank();
    cmap.params_f = params_f.clone();
    cmap.params_fin = params_fin.clone();
    cmap.old_f = params_f;
    cmap.old_fin = params_fin;
    cmap.len_iv = cs
        .len_entry
        .iter()
        .map(|(k2, v2)| (k2.clone(), *v2))
        .collect();
    cmap.len_form = len_form_map(&cs);
    cmap.result_len = (Some(0), None);
    let mut cons: Vec<(Form, String)> = Vec::new();
    for cl in fd.requires {
        let got: Vec<Form> = {
            let mut ff = |e: &Node| Some(contract_form(e, &cmap, &mut cs, v));
            extract_cons(cl, &mut ff, true)
        };
        let origin = format!("clause:{}", fd.name);
        cons.extend(got.into_iter().map(|f| (f, origin.clone())));
    }
    cs.cons = cons;
    let mut env: Env = BTreeMap::new();
    for p in fd.params {
        env.insert(p.name.clone(), p.ty.clone());
    }
    let exprs: Vec<(Node, bool)> =
        fd.requires.iter().cloned().map(|c| (c, true)).collect();
    refine_viv(&mut cs, &exprs, &env, v);
    for cl in fd.requires {
        refine_fin_from(&mut cs, cl, true, &env, v);
    }
    for nm in cs.entry_fin.keys().cloned().collect::<Vec<_>>() {
        if let Some(x) = cs.fin.get(&nm).cloned() {
            cs.entry_fin.insert(nm, x);
        }
    }
    cs
}

/// Estado inicial de un literal de funcion (espejo de _v_init_fnlit_cs).
pub fn init_fnlit_cs(e: &Node, outer_cs: &CsV, outer_env: &Env, v: &V) -> CsV {
    let params = match &e.kind {
        Kind::Fnlit { params, .. } => params,
        _ => return CsV::new(),
    };
    let mut cs = CsV::new();
    entry_maps(params, &mut cs, v);
    let pnames: HashSet<String> = params.iter().map(|p| p.name.clone()).collect();
    for nm in outer_env.keys() {
        if pnames.contains(nm) {
            continue;
        }
        if let Some(f0) = outer_cs.forms.get(nm) {
            let iv = outer_cs
                .viv
                .get(nm)
                .copied()
                .unwrap_or_else(|| outer_cs.form_interval(f0));
            let f = cs.opaque(iv, Some(nm));
            cs.forms.insert(nm.clone(), f);
            cs.viv.insert(nm.clone(), iv);
            let d = outer_cs.decl_iv.get(nm).copied().unwrap_or(iv);
            cs.decl_iv.insert(nm.clone(), d);
        } else if outer_cs.fin.contains_key(nm) {
            let fv = outer_cs.fin.get(nm).cloned().unwrap_or(None);
            cs.fin.insert(nm.clone(), fv);
            let dv = outer_cs.decl_fin.get(nm).cloned().unwrap_or(None);
            cs.decl_fin.insert(nm.clone(), dv);
        }
        if let Some(le) = outer_cs.len_entry.get(nm) {
            cs.len_entry.insert(nm.clone(), *le);
            let at = format!("len:{nm}");
            cs.atoms.insert(at.clone(), *le);
            cs.len_atoms.insert(nm.clone(), at);
        }
        if let Some(l) = outer_cs.lens.get(nm) {
            cs.lens.insert(nm.clone(), *l);
        }
    }
    cs
}

// ------------------------------------------------------------ filas de emision

fn gcd128(a: i128, b: i128) -> i128 {
    let (mut x, mut y) = (a.unsigned_abs(), b.unsigned_abs());
    while y != 0 {
        let t = x % y;
        x = y;
        y = t;
    }
    x as i128
}

/// Canonizacion entera de una fila (espejo de _v_canon sobre enteros).
pub fn canon(coeffs: &BTreeMap<String, i128>, rhs: i128) -> (BTreeMap<String, i128>, i128) {
    let mut ints: BTreeMap<String, i128> =
        coeffs.iter().filter(|(_, c)| **c != 0).map(|(a, c)| (a.clone(), *c)).collect();
    let mut ri = rhs;
    let mut g: i128 = 0;
    for (_, c) in ints.iter() {
        g = gcd128(g, *c);
    }
    g = gcd128(g, ri);
    if g > 1 {
        for c in ints.values_mut() {
            *c /= g;
        }
        ri /= g;
    }
    (ints, ri)
}

/// Conjunto finito asociado a un atomo (espejo de _v_finset_of).
pub fn finset_of(
    at: &str,
    cs: &CsV,
    fin_extra: &HashMap<String, Option<FinSet>>,
) -> Option<FinSet> {
    if let Some(Some(fs)) = fin_extra.get(at) {
        return Some(fs.clone());
    }
    if let Some(rest) = at.strip_prefix("b:") {
        if let Some(nm) = rest.strip_prefix("old:") {
            return cs.entry_fin.get(nm).cloned().flatten();
        }
        return cs.fin.get(rest).cloned().flatten();
    }
    if let Some(nm) = at.strip_prefix("p:") {
        return cs.entry_fin.get(nm).cloned().flatten();
    }
    if let Some((vn, _)) = cs.opaque_of.get(at) {
        return cs.fin.get(vn).cloned().flatten();
    }
    cs.fin.get(at).cloned().flatten()
}

struct Renamer<'a> {
    eps_ids: &'a HashSet<String>,
    cs: &'a CsV,
    eps_map: HashMap<String, usize>,
    op_map: HashMap<String, usize>,
}

impl<'a> Renamer<'a> {
    fn rename(&mut self, at: &str) -> String {
        if self.eps_ids.contains(at) {
            let n = self.eps_map.len();
            return format!("e{}", *self.eps_map.entry(at.to_string()).or_insert(n));
        }
        if let Some((vn, ver)) = self.cs.opaque_of.get(at) {
            return format!("{vn}${ver}");
        }
        if at.starts_with('o') && at.len() > 1 && at[1..].chars().all(|c| c.is_ascii_digit()) {
            let n = self.op_map.len();
            return format!("o${}", *self.op_map.entry(at.to_string()).or_insert(n));
        }
        if let Some(rest) = at.strip_prefix("p:") {
            return format!("old:{rest}");
        }
        if let Some(rest) = at.strip_prefix("b:") {
            return rest.to_string();
        }
        at.to_string()
    }
    fn ren_row(&mut self, row: &Row) -> Row {
        let mut out: BTreeMap<String, i128> = BTreeMap::new();
        for (a, c) in &row.0 {
            let na = self.rename(a);
            out.insert(na, *c);
        }
        (out, row.1)
    }
}

/// (meta canonica, conjunto {(origen, rowkey)}) del sistema de emision
/// (espejo de _v_entry_rows).
pub fn entry_rows(
    goal_form: &Form,
    cons: &[(Form, String)],
    cs: &CsV,
    fin_extra: &HashMap<String, Option<FinSet>>,
) -> (Row, HashSet<(String, RowKey)>) {
    let mut err: Vec<(String, Option<i128>, Option<i128>)> = Vec::new();
    let form_row = |f: &Form, err: &mut Vec<(String, Option<i128>, Option<i128>)>| -> Row {
        let mut coeffs = f.c.clone();
        if f.e != (Some(0), Some(0)) {
            let eid = format!("e{}", err.len());
            err.push((eid.clone(), f.e.0, f.e.1));
            *coeffs.entry(eid).or_insert(0) += 1;
        }
        (coeffs, -f.k)
    };
    let hyp_forms: Vec<(String, Row)> = cons
        .iter()
        .map(|(f, o)| (o.clone(), form_row(f, &mut err)))
        .collect();
    let grow = form_row(goal_form, &mut err);
    let mut vars_set: BTreeSet<String> = BTreeSet::new();
    vars_set.extend(grow.0.keys().cloned());
    for (_, (c, _)) in &hyp_forms {
        vars_set.extend(c.keys().cloned());
    }
    let eps_ids: HashSet<String> = err.iter().map(|(e, _, _)| e.clone()).collect();
    let mut rows: Vec<(String, BTreeMap<String, i128>, i128)> = hyp_forms
        .into_iter()
        .map(|(o, (c, r))| (o, c, r))
        .collect();
    for at in &vars_set {
        if eps_ids.contains(at) {
            continue;
        }
        let iv = cs.atoms.get(at).copied().unwrap_or((None, None));
        if let Some(hi) = iv.1 {
            let mut c = BTreeMap::new();
            c.insert(at.clone(), 1);
            rows.push((format!("interval:{at}"), c, hi));
        }
        if let Some(lo) = iv.0 {
            let mut c = BTreeMap::new();
            c.insert(at.clone(), -1);
            rows.push((format!("interval:{at}"), c, -lo));
        }
    }
    for at in &vars_set {
        if eps_ids.contains(at) {
            continue;
        }
        let fs = match finset_of(at, cs, fin_extra) {
            Some(fs) if !fs.is_empty() => fs,
            _ => continue,
        };
        let mut vals: Vec<i128> = Vec::new();
        let mut ok = true;
        for val in &fs {
            match val {
                FinVal::Bool(b) => vals.push(if *b { 1 } else { 0 }),
                FinVal::Int(x) => vals.push(*x),
                _ => {
                    ok = false;
                    break;
                }
            }
        }
        if !ok || vals.is_empty() {
            continue;
        }
        let mx = *vals.iter().max().unwrap();
        let mn = *vals.iter().min().unwrap();
        let mut c = BTreeMap::new();
        c.insert(at.clone(), 1);
        rows.push((format!("fin:{at}"), c, mx));
        let mut c = BTreeMap::new();
        c.insert(at.clone(), -1);
        rows.push((format!("fin:{at}"), c, -mn));
    }
    for (eid, elo, ehi) in &err {
        if let Some(hi) = ehi {
            let mut c = BTreeMap::new();
            c.insert(eid.clone(), 1);
            rows.push((format!("eps:{eid}"), c, *hi));
        }
        if let Some(lo) = elo {
            let mut c = BTreeMap::new();
            c.insert(eid.clone(), -1);
            rows.push((format!("eps:{eid}"), c, -lo));
        }
    }
    let mut seen: HashSet<RowKey> = HashSet::new();
    let mut hyp_rows: Vec<(String, Row)> = Vec::new();
    for (origin, c, r) in rows {
        let (cc, rr) = canon(&c, r);
        let key = rowkey(&(cc.clone(), rr));
        if !seen.insert(key) {
            continue;
        }
        hyp_rows.push((origin, (cc, rr)));
    }
    let goal_row = canon(&grow.0, grow.1);
    let mut ren = Renamer {
        eps_ids: &eps_ids,
        cs,
        eps_map: HashMap::new(),
        op_map: HashMap::new(),
    };
    let goal_r = ren.ren_row(&goal_row);
    let mut hyp_set: HashSet<(String, RowKey)> = HashSet::new();
    for (origin, row) in &hyp_rows {
        let mut o2 = origin.clone();
        for pre in ["interval:", "fin:", "eps:"] {
            if let Some(rest) = o2.strip_prefix(pre) {
                let nr = ren.rename(rest);
                o2 = format!("{pre}{nr}");
                break;
            }
        }
        let rr = ren.ren_row(row);
        hyp_set.insert((o2, rowkey(&rr)));
    }
    (goal_r, hyp_set)
}

/// Formas meta de una comparacion (espejo de _v_cmp_goals).
pub fn cmp_goals(fa: &Form, fb: &Form, op: &str) -> (Vec<Form>, Vec<Form>) {
    let d = match fsub(fa, fb) {
        Some(d) => d,
        None => return (Vec::new(), Vec::new()),
    };
    let neg = |x: &Form| -> Option<Form> {
        fscale(x, -1).map(|y| form_plus(&y, 1))
    };
    let nd = fscale(&d, -1);
    match op {
        "<=" => match neg(&d) {
            Some(g) => (vec![g], vec![d]),
            None => (Vec::new(), Vec::new()),
        },
        "<" => {
            let d1 = form_plus(&d, 1);
            match neg(&d1) {
                Some(g) => (vec![g], vec![d1]),
                None => (Vec::new(), Vec::new()),
            }
        }
        ">=" => match nd {
            Some(nd2) => match neg(&nd2) {
                Some(g) => (vec![g], vec![nd2]),
                None => (Vec::new(), Vec::new()),
            },
            None => (Vec::new(), Vec::new()),
        },
        ">" => match nd {
            Some(nd2) => {
                let e1 = form_plus(&nd2, 1);
                match neg(&e1) {
                    Some(g) => (vec![g], vec![e1]),
                    None => (Vec::new(), Vec::new()),
                }
            }
            None => (Vec::new(), Vec::new()),
        },
        "==" => match (neg(&d), nd) {
            (Some(g1), Some(nd2)) => match neg(&nd2) {
                Some(g2) => (vec![g1, g2], vec![d, nd2]),
                None => (Vec::new(), Vec::new()),
            },
            _ => (Vec::new(), Vec::new()),
        },
        "<>" => match (neg(&d), nd) {
            (Some(g1), Some(nd2)) => match neg(&nd2) {
                Some(g2) => (vec![d, nd2], vec![g1, g2]),
                None => (Vec::new(), Vec::new()),
            },
            _ => (Vec::new(), Vec::new()),
        },
        _ => (Vec::new(), Vec::new()),
    }
}

/// Trit consumiendo entradas finproof (espejo de _v_finproof_cmp).
pub fn finproof_cmp(
    fa: &Form,
    fb: &Form,
    op: &str,
    node: &Node,
    cs: &CsV,
    _env: &Env,
    v: &V,
    half: Option<usize>,
) -> Option<bool> {
    let cands = match v.aux.get(&(node.line, node.col)) {
        Some(c) if !c.is_empty() => c,
        _ => return None,
    };
    let (true_goals, false_goals) = cmp_goals(fa, fb, op);
    let empty: HashMap<String, Option<FinSet>> = HashMap::new();
    let mut wants: Vec<(Form, bool)> = Vec::new();
    match half {
        Some(_) => {
            if let Some(g) = true_goals.first() {
                wants.push((g.clone(), true));
            }
            if let Some(g) = false_goals.first() {
                wants.push((g.clone(), false));
            }
        }
        None => {
            for g in &true_goals {
                wants.push((g.clone(), true));
            }
            for g in &false_goals {
                wants.push((g.clone(), false));
            }
        }
    }
    for (goal_form, want) in &wants {
        let (exp_goal, exp_hyps) = entry_rows(goal_form, &cs.cons, cs, &empty);
        let ek = rowkey(&exp_goal);
        for e in cands {
            if rowkey(&e.goal) == ek
                && entry_grounded(e, &exp_hyps).is_none()
                && arith_ok(e)
            {
                return Some(*want);
            }
        }
    }
    None
}

// ------------------------------------------------------------ evaluacion de clausulas

/// ¿Alguna meta tiene entrada fundamentada y valida? (espejo de _v_dir_value).
pub fn dir_value(
    by_goal: &HashMap<RowKey, Vec<Entry>>,
    goal_forms: &[Form],
    cons: &[(Form, String)],
    cs: &CsV,
    fe: &HashMap<String, Option<FinSet>>,
) -> bool {
    for g in goal_forms {
        let (exp_goal, exp_hyps) = entry_rows(g, cons, cs, fe);
        if let Some(cands) = by_goal.get(&rowkey(&exp_goal)) {
            for e in cands {
                if entry_grounded(e, &exp_hyps).is_none() && arith_ok(e) {
                    return true;
                }
            }
        }
    }
    false
}

fn fe_for(fa: &Option<Form>, fb: &Option<Form>, cmap: &CmapV) -> HashMap<String, Option<FinSet>> {
    let mut fe: HashMap<String, Option<FinSet>> = HashMap::new();
    if let (Some(a), Some(b)) = (fa, fb) {
        for at in a.c.keys().chain(b.c.keys()) {
            if at == "result" {
                fe.insert("result".to_string(), cmap.result_fin.clone());
            }
        }
    }
    fe
}

/// Hojas de una clausula como (fa, fb, op, fin_extra) (espejo de _v_leaf_goals).
pub fn leaf_goals(
    node: &Node,
    cmap: &CmapV,
    cs: &mut CsV,
    v: &V,
    env_c: &Env,
    out: &mut Vec<(Option<Form>, Option<Form>, String, HashMap<String, Option<FinSet>>)>,
) {
    match &node.kind {
        Kind::Bin { op, a, b } if op == "and" || op == "or" => {
            leaf_goals(a, cmap, cs, v, env_c, out);
            leaf_goals(b, cmap, cs, v, env_c, out);
        }
        Kind::Un { a } => leaf_goals(a, cmap, cs, v, env_c, out),
        Kind::Bin { op, a, b } if is_cmp_op(op) => {
            let ca = cat(Some(&typeof_(a, env_c, v)), &v.ctx);
            let cb = cat(Some(&typeof_(b, env_c, v)), &v.ctx);
            let (fa, fb) = if ca == "int" && cb == "int" {
                (
                    Some(contract_form(a, cmap, cs, v)),
                    Some(contract_form(b, cmap, cs, v)),
                )
            } else {
                (bool_form(a, cmap, cs, v), bool_form(b, cmap, cs, v))
            };
            let fe = fe_for(&fa, &fb, cmap);
            out.push((fa, fb, op.clone(), fe));
        }
        Kind::In { a, ty } => {
            if let Ty::Range { lo, hi, closed } = resolve(ty, &v.ctx.aliases) {
                let f = contract_form(a, cmap, cs, v);
                let mut fe: HashMap<String, Option<FinSet>> = HashMap::new();
                if f.c.contains_key("result") {
                    fe.insert("result".to_string(), cmap.result_fin.clone());
                }
                let hiv = if closed { hi as i128 } else { hi as i128 - 1 };
                if let (Some(flo), Some(fhi)) =
                    (fconst(lo as i128), fconst(hiv))
                {
                    out.push((Some(f.clone()), Some(flo), ">=".to_string(), fe.clone()));
                    out.push((Some(f), Some(fhi), "<=".to_string(), fe));
                }
            }
        }
        Kind::Var(_) | Kind::Old(_) => {
            let fa = bool_form(node, cmap, cs, v);
            let mut fe: HashMap<String, Option<FinSet>> = HashMap::new();
            if let Some(f) = &fa {
                if f.c.contains_key("result") {
                    fe.insert("result".to_string(), cmap.result_fin.clone());
                }
            }
            out.push((fa, fconst(1), "==".to_string(), fe));
        }
        _ => {}
    }
}

/// Mapa rowkey(meta) -> (meta, hipotesis esperadas) (espejo de _v_collect_goals).
pub fn collect_goals(
    clauses: &[Node],
    cmap: &CmapV,
    cs: &mut CsV,
    v: &V,
    env_c: &Env,
) -> HashMap<RowKey, (Row, HashSet<(String, RowKey)>)> {
    let mut needed: HashMap<RowKey, (Row, HashSet<(String, RowKey)>)> = HashMap::new();
    let mut leaves = Vec::new();
    for cl in clauses {
        leaf_goals(cl, cmap, cs, v, env_c, &mut leaves);
    }
    for (fa, fb, op, fe) in &leaves {
        if let (Some(fa2), Some(fb2)) = (fa, fb) {
            let (tg, fg) = cmp_goals(fa2, fb2, op);
            for g in tg.iter().chain(fg.iter()) {
                let (exp_goal, exp_hyps) =
                    entry_rows(g, &cmap.cons, cs, fe);
                needed.insert(rowkey(&exp_goal), (exp_goal, exp_hyps));
            }
        }
    }
    needed
}

/// Conjunto finito de una expresion de contrato (espejo de _v_contract_finset).
pub fn contract_finset(
    node: &Node,
    cmap: &CmapV,
    cs: &mut CsV,
    v: &V,
    by_goal: &HashMap<RowKey, Vec<Entry>>,
    env_c: &Env,
) -> Option<FinSet> {
    match &node.kind {
        Kind::Lit(l) => Some(vec![FinVal::from_lit(l)]),
        Kind::Var(nm) => {
            if nm == "result" {
                return cmap.result_fin.clone();
            }
            if let Some(x) = cmap.params_fin.get(nm) {
                return x.clone();
            }
            let r = resolve(&typeof_(node, env_c, v), &v.ctx.aliases);
            match &r {
                Ty::Name(n, _, _) => Some(vec![FinVal::Atom(n.clone())]),
                _ => None,
            }
        }
        Kind::Old(nm) => cmap.old_fin.get(nm).cloned().flatten(),
        Kind::Bin { .. } | Kind::Un { .. } | Kind::In { .. } => {
            match leaf_value(node, cmap, cs, v, by_goal, env_c) {
                Some(true) => Some(vec![FinVal::Bool(true)]),
                Some(false) => Some(vec![FinVal::Bool(false)]),
                None => Some(vec![FinVal::Bool(true), FinVal::Bool(false)]),
            }
        }
        _ => None,
    }
}

/// Trit de una comparacion contra el certificado (espejo de _v_cmp_leaf_value).
#[allow(clippy::too_many_arguments)]
pub fn cmp_leaf_value(
    fa: &Option<Form>,
    fb: &Option<Form>,
    op: &str,
    cons: &[(Form, String)],
    cs: &CsV,
    fe: &HashMap<String, Option<FinSet>>,
    by_goal: &HashMap<RowKey, Vec<Entry>>,
) -> Option<bool> {
    let (fa, fb) = match (fa, fb) {
        (Some(a), Some(b)) => (a, b),
        _ => return None,
    };
    let d = fsub(fa, fb)?;
    let nd = fscale(&d, -1)?;
    let neg = |x: &Form| -> Option<Form> { fscale(x, -1).map(|y| form_plus(&y, 1)) };
    let dtrue = |x: &Form| -> bool {
        match neg(x) {
            Some(g) => dir_value(by_goal, &[g], cons, cs, fe),
            None => false,
        }
    };
    let dfalse = |x: &Form| -> bool { dir_value(by_goal, &[x.clone()], cons, cs, fe) };
    match op {
        "<=" => {
            if dtrue(&d) {
                Some(true)
            } else if dfalse(&d) {
                Some(false)
            } else {
                None
            }
        }
        "<" => {
            let d1 = form_plus(&d, 1);
            if dtrue(&d1) {
                Some(true)
            } else if dfalse(&d1) {
                Some(false)
            } else {
                None
            }
        }
        ">=" => {
            if dtrue(&nd) {
                Some(true)
            } else if dfalse(&nd) {
                Some(false)
            } else {
                None
            }
        }
        ">" => {
            let e1 = form_plus(&nd, 1);
            if dtrue(&e1) {
                Some(true)
            } else if dfalse(&e1) {
                Some(false)
            } else {
                None
            }
        }
        "==" => {
            if dtrue(&d) && dtrue(&nd) {
                Some(true)
            } else if dfalse(&d) || dfalse(&nd) {
                Some(false)
            } else {
                None
            }
        }
        "<>" => {
            if dfalse(&d) || dfalse(&nd) {
                Some(true)
            } else if dtrue(&d) && dtrue(&nd) {
                Some(false)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Trit de una hoja de contrato (espejo de _v_leaf_value).
pub fn leaf_value(
    node: &Node,
    cmap: &CmapV,
    cs: &mut CsV,
    v: &V,
    by_goal: &HashMap<RowKey, Vec<Entry>>,
    env_c: &Env,
) -> Option<bool> {
    match &node.kind {
        Kind::Lit(Lit::Bool(b)) => Some(*b),
        Kind::Lit(_) => None,
        Kind::Un { a } => flip3(leaf_value(a, cmap, cs, v, by_goal, env_c)),
        Kind::Bin { op, a, b } if op == "and" => {
            let x = leaf_value(a, cmap, cs, v, by_goal, env_c);
            let y = leaf_value(b, cmap, cs, v, by_goal, env_c);
            and3(x, y)
        }
        Kind::Bin { op, a, b } if op == "or" => {
            let x = leaf_value(a, cmap, cs, v, by_goal, env_c);
            let y = leaf_value(b, cmap, cs, v, by_goal, env_c);
            or3(x, y)
        }
        Kind::In { a, ty } => {
            let (lo, hi) = match resolve(ty, &v.ctx.aliases) {
                Ty::Range { lo, hi, closed } => {
                    (lo as i128, if closed { hi as i128 } else { hi as i128 - 1 })
                }
                _ => return None,
            };
            let f = contract_form(a, cmap, cs, v);
            let mut fe: HashMap<String, Option<FinSet>> = HashMap::new();
            if f.c.contains_key("result") {
                fe.insert("result".to_string(), cmap.result_fin.clone());
            }
            let flo = fconst(lo)?;
            let fhi = fconst(hi)?;
            let t1 = cmp_leaf_value(
                &Some(f.clone()),
                &Some(flo),
                ">=",
                &cmap.cons,
                cs,
                &fe,
                by_goal,
            );
            let t2 = cmp_leaf_value(
                &Some(f),
                &Some(fhi),
                "<=",
                &cmap.cons,
                cs,
                &fe,
                by_goal,
            );
            and3(t1, t2)
        }
        Kind::Bin { op, a, b } if is_cmp_op(op) => {
            let ca = cat(Some(&typeof_(a, env_c, v)), &v.ctx);
            let cb = cat(Some(&typeof_(b, env_c, v)), &v.ctx);
            let (fa, fb): (Option<Form>, Option<Form>);
            if ca == "int" && cb == "int" {
                fa = Some(contract_form(a, cmap, cs, v));
                fb = Some(contract_form(b, cmap, cs, v));
            } else if op == "==" || op == "<>" {
                let sa = contract_finset(a, cmap, cs, v, by_goal, env_c);
                let sb = contract_finset(b, cmap, cs, v, by_goal, env_c);
                if let (Some(sa2), Some(sb2)) = (sa, sb) {
                    if let Some(r) = finset_eq_trit(&sa2, &sb2, op) {
                        return Some(r);
                    }
                }
                fa = bool_form(a, cmap, cs, v);
                fb = bool_form(b, cmap, cs, v);
            } else {
                return None;
            }
            let fe = fe_for(&fa, &fb, cmap);
            cmp_leaf_value(
                &fa, &fb, op, &cmap.cons, cs, &fe, by_goal,
            )
        }
        Kind::Var(_) | Kind::Old(_) => {
            let s = contract_finset(node, cmap, cs, v, by_goal, env_c);
            if let Some(t) = trit_of_set(s.as_ref()) {
                return Some(t);
            }
            let fa = bool_form(node, cmap, cs, v);
            let mut fe: HashMap<String, Option<FinSet>> = HashMap::new();
            if let Some(f) = &fa {
                if f.c.contains_key("result") {
                    fe.insert("result".to_string(), cmap.result_fin.clone());
                }
            }
            cmp_leaf_value(
                &fa,
                &fconst(1),
                "==",
                &cmap.cons,
                cs,
                &fe,
                by_goal,
            )
        }
        _ => {
            let s = contract_finset(node, cmap, cs, v, by_goal, env_c);
            trit_of_set(s.as_ref())
        }
    }
}

/// Trit de una lista de clausulas (espejo de _v_clauses_value).
pub fn clauses_value(
    clauses: &[Node],
    cmap: &CmapV,
    cs: &mut CsV,
    v: &V,
    by_goal: &HashMap<RowKey, Vec<Entry>>,
    env_c: &Env,
) -> Option<bool> {
    let mut status = Some(true);
    for cl in clauses {
        let t = leaf_value(cl, cmap, cs, v, by_goal, env_c);
        if t == Some(false) {
            return Some(false);
        }
        if t.is_none() {
            status = None;
        }
    }
    status
}

// ------------------------------------------------------------ sitios

/// Un sitio de obligacion (espejo de _enumerate_sites).
pub struct Site<'a> {
    pub kind: String,
    pub name: String,
    pub line: usize,
    pub col: usize,
    pub ctx: String,
    pub node: Option<&'a Node>,
    pub fd: &'a FuncInfo<'a>,
}

impl<'a> Site<'a> {
    pub fn key(&self) -> (String, String, usize, usize) {
        (self.kind.clone(), self.name.clone(), self.line, self.col)
    }
}

/// Enumera los sitios (espejo de _enumerate_sites).
pub fn enumerate_sites<'a>(
    items: &'a [Item],
    funcs: &'a HashMap<String, FuncInfo<'a>>,
) -> HashMap<(String, String, usize, usize), Site<'a>> {
    fn visit<'a>(
        node: &'a Node,
        ctx: &str,
        in_fnlit: i32,
        sites: &mut HashMap<(String, String, usize, usize), Site<'a>>,
        funcs: &'a HashMap<String, FuncInfo<'a>>,
    ) {
        match &node.kind {
            Kind::Fnlit { body, .. } => {
                for st in body {
                    visit(st, ctx, in_fnlit + 1, sites, funcs);
                }
                return;
            }
            Kind::Spawn { e } => {
                if let Kind::Call { f, args } = &e.kind {
                    if let Kind::Var(nm) = &f.kind {
                        if let Some(fd) = funcs.get(nm) {
                            if !fd.requires.is_empty() {
                                let key = (
                                    "spawn".to_string(),
                                    nm.clone(),
                                    f.line,
                                    f.col,
                                );
                                sites.insert(
                                    key.clone(),
                                    Site {
                                        kind: key.0.clone(),
                                        name: key.1.clone(),
                                        line: key.2,
                                        col: key.3,
                                        ctx: ctx.to_string(),
                                        node: Some(e),
                                        fd,
                                    },
                                );
                            }
                        }
                    }
                    visit(f, ctx, in_fnlit, sites, funcs);
                    for a in args {
                        visit(a, ctx, in_fnlit, sites, funcs);
                    }
                } else {
                    visit(e, ctx, in_fnlit, sites, funcs);
                }
                return;
            }
            Kind::Call { f, .. } => {
                if let Kind::Var(nm) = &f.kind {
                    if let Some(fd) = funcs.get(nm) {
                        if !fd.requires.is_empty() {
                            let key = (
                                "call".to_string(),
                                nm.clone(),
                                f.line,
                                f.col,
                            );
                            sites.insert(
                                key.clone(),
                                Site {
                                    kind: key.0.clone(),
                                    name: key.1.clone(),
                                    line: key.2,
                                    col: key.3,
                                    ctx: ctx.to_string(),
                                    node: Some(node),
                                    fd,
                                },
                            );
                        }
                    }
                }
            }
            Kind::Return { .. } => {
                if in_fnlit == 0 {
                    if let Some(fd) = funcs.get(ctx) {
                        if !fd.ensures.is_empty() {
                            let key = (
                                "return".to_string(),
                                ctx.to_string(),
                                node.line,
                                node.col,
                            );
                            sites.insert(
                                key.clone(),
                                Site {
                                    kind: key.0.clone(),
                                    name: key.1.clone(),
                                    line: key.2,
                                    col: key.3,
                                    ctx: ctx.to_string(),
                                    node: Some(node),
                                    fd,
                                },
                            );
                        }
                    }
                }
            }
            _ => {}
        }
        let mut kids: Vec<&Node> = Vec::new();
        for_each_child(node, &mut |c| kids.push(c));
        for c in kids {
            visit(c, ctx, in_fnlit, sites, funcs);
        }
    }

    let mut sites: HashMap<(String, String, usize, usize), Site> =
        HashMap::new();
    for it in items {
        match it {
            Item::Fundef {
                name,
                body,
                requires,
                ensures,
                line,
                col,
                ..
            } => {
                let _ = requires;
                for st in body {
                    visit(st, name, 0, &mut sites, funcs);
                }
                if let Some(fd) = funcs.get(name) {
                    if !ensures.is_empty() && !returns_always(body) {
                        let key =
                            ("return".to_string(), name.clone(), *line, *col);
                        sites.insert(
                            key.clone(),
                            Site {
                                kind: key.0.clone(),
                                name: key.1.clone(),
                                line: key.2,
                                col: key.3,
                                ctx: name.clone(),
                                node: None,
                                fd,
                            },
                        );
                    }
                }
            }
            Item::Expr(n) => visit(n, "top", 0, &mut sites, funcs),
            Item::Decl { .. } => {}
            Item::Use { .. } => {}
            Item::ExternDecl { .. } => {}
        }
    }
    sites
}

/// Resultado implicito de una funcion (espejo de _v_implicit_result).
pub fn implicit_result(
    fd: &FuncInfo,
    cs: &mut CsV,
    env: &Env,
    v: &V,
) -> (Option<Form>, Option<FinSet>, Iv) {
    let ret_t = fd.ret.clone().unwrap_or(Ty::None_);
    if let Some(last) = fd.body.last() {
        if let Kind::ExprStmt { e } = &last.kind {
            if let Kind::Lit(Lit::None_) = &e.kind {
                return (None, Some(vec![FinVal::NoneVal]), (Some(0), None));
            }
            let f = int_form(e, cs, env, v);
            let fs = finset_body(e, cs, env, v);
            let li = cs.len_interval(e);
            return (Some(f), fs, li);
        }
    }
    let f = cs.opaque(interval_type(Some(&ret_t), &v.ctx), None);
    (Some(f), None, (Some(0), None))
}

/// Construye el cmap de un sitio (espejo de _v_build_cmap).
pub fn build_cmap<'a>(
    site: &Site<'a>,
    cs: &mut CsV,
    env: &Env,
    v: &V,
) -> (CmapV, &'a [Node]) {
    let fd = site.fd;
    let mut cmap = CmapV::blank();
    if site.kind == "call" || site.kind == "spawn" {
        let callnode = site.node.expect("sitio call sin nido");
        let args = match &callnode.kind {
            Kind::Call { args, .. } => args,
            _ => unreachable!(),
        };
        for (prm, arg) in fd.params.iter().zip(args.iter()) {
            let nm = &prm.name;
            if cat(Some(&prm.ty), &v.ctx) == "int" {
                let f = int_form(arg, cs, env, v);
                cmap.params_f.insert(nm.clone(), f);
            }
            let fs = finset_body(arg, cs, env, v);
            cmap.params_fin.insert(nm.clone(), fs);
            let li = cs.len_interval(arg);
            cmap.len_iv.insert(nm.clone(), li);
            let bf = bool_expr_form(arg, cs, env, v);
            cmap.params_bf.insert(nm.clone(), bf);
        }
        cmap.cons = cs.cons.clone();
        cmap.result_len = (Some(0), None);
        return (cmap, fd.requires);
    }
    // return explicito o implicito
    let (rf, rfin, rlen) = match site.node {
        None => implicit_result(fd, cs, env, v),
        Some(node) => {
            let e = match &node.kind {
                Kind::Return { e } => e,
                _ => unreachable!(),
            };
            if let Kind::Lit(Lit::None_) = &e.kind {
                (None, Some(vec![FinVal::NoneVal]), (Some(0), None))
            } else {
                let f = int_form(e, cs, env, v);
                let fs = finset_body(e, cs, env, v);
                let li = cs.len_interval(e);
                (Some(f), fs, li)
            }
        }
    };
    let mut old_f: HashMap<String, Form> = HashMap::new();
    for (nm, at) in &cs.entry_atoms {
        let mut c = BTreeMap::new();
        c.insert(at.clone(), 1);
        old_f.insert(
            nm.clone(),
            Form { c, k: 0, e: (Some(0), Some(0)) },
        );
    }
    let mut params_fin: HashMap<String, Option<FinSet>> =
        cs.entry_fin.iter().map(|(k2, v2)| (k2.clone(), v2.clone())).collect();
    for (k2, v2) in &cs.fin {
        params_fin.insert(k2.clone(), v2.clone());
    }
    cmap.params_f = cs.forms.iter().map(|(k2, v2)| (k2.clone(), v2.clone())).collect();
    cmap.params_fin = params_fin;
    cmap.old_f = old_f;
    cmap.old_fin = cs
        .entry_fin
        .iter()
        .map(|(k2, v2)| (k2.clone(), v2.clone()))
        .collect();
    cmap.result_f = rf;
    cmap.result_fin = rfin;
    cmap.len_iv = cs
        .len_entry
        .iter()
        .map(|(k2, v2)| (k2.clone(), *v2))
        .collect();
    cmap.len_form = len_form_map(cs);
    cmap.result_len = rlen;
    cmap.cons = cs.cons.clone();
    (cmap, fd.ensures)
}

// ------------------------------------------------------------ recorrido (replay)

fn found(cs: &CsV, env: &Env) -> Ctl {
    Ctl::Found(Box::new(FoundData {
        cs: cs.clone(),
        env: env.clone(),
    }))
}

/// Recorre un bloque y devuelve el estado al final; restaura cs/env
/// a la foto de entrada (espejo de _v_walk_block).
pub fn walk_block(
    stmts: &[Node],
    cs: &mut CsV,
    env: &mut Env,
    v: &V,
    target: usize,
    dq: &mut Vec<String>,
) -> VRes<CsV> {
    let snap_cs = cs.clone();
    let snap_env = env.clone();
    let mut result: VRes<CsV> = Ok(CsV::new());
    for st in stmts {
        match walk_stmt(st, cs, env, v, target, dq) {
            Ok(()) => {}
            Err(e) => {
                result = Err(e);
                break;
            }
        }
    }
    if result.is_ok() {
        result = Ok(cs.clone());
    }
    *cs = snap_cs;
    *env = snap_env;
    result
}

fn is_stmt_kind(n: &Node) -> bool {
    matches!(
        n.kind,
        Kind::VarDecl { .. }
            | Kind::Assign { .. }
            | Kind::ExprStmt { .. }
            | Kind::Return { .. }
            | Kind::If { .. }
            | Kind::Each { .. }
            | Kind::While { .. }
            | Kind::Loop { .. }
            | Kind::Cases { .. }
            | Kind::Stop
            | Kind::Skip
            | Kind::Spawn { .. }
    )
}

pub fn walk_any(
    n: &Node,
    cs: &mut CsV,
    env: &mut Env,
    v: &V,
    target: usize,
    dq: &mut Vec<String>,
) -> VRes<()> {
    if matches!(n.kind, Kind::Fnlit { .. }) {
        return Ok(());
    }
    if is_stmt_kind(n) {
        walk_stmt(n, cs, env, v, target, dq)
    } else {
        walk_expr(n, cs, env, v, target, dq)
    }
}

pub fn walk_expr(
    e: &Node,
    cs: &mut CsV,
    env: &mut Env,
    v: &V,
    target: usize,
    dq: &mut Vec<String>,
) -> VRes<()> {
    match &e.kind {
        Kind::Call { f, args } => {
            for a in args {
                walk_expr(a, cs, env, v, target, dq)?;
            }
            if nid(e) == target {
                return Err(found(cs, env));
            }
            if let Kind::Var(nm) = &f.kind {
                if let Some(fd) = v.funcs.get(nm) {
                    for (prm, a) in fd.params.iter().zip(args.iter()) {
                        if prm.change {
                            if let Kind::Var(vn) = &a.kind {
                                reset_var(cs, vn);
                            }
                        }
                    }
                }
            }
            Ok(())
        }
        Kind::Fnlit { params, body, .. } => {
            if contains_ptr(e, target) {
                dq.push(format!("fnlit:{}", e.line));
                let mut cs2 = init_fnlit_cs(e, cs, env, v);
                let mut env2: Env = env.clone();
                for prm in params {
                    env2.insert(prm.name.clone(), prm.ty.clone());
                }
                walk_block(body, &mut cs2, &mut env2, v, target, dq)?;
            }
            Ok(())
        }
        Kind::If { cond, then, els, .. } => {
            walk_expr(cond, cs, env, v, target, dq)?;
            if_common(cond, e.line, then, els.as_deref(), cs, env, v, target, dq)
        }
        _ => {
            let mut kids: Vec<&Node> = Vec::new();
            for_each_child(e, &mut |c| kids.push(c));
            for c in kids {
                walk_any(c, cs, env, v, target, dq)?;
            }
            Ok(())
        }
    }
}

fn if_common(
    cond: &Node,
    line: usize,
    then_s: &[Node],
    else_s: Option<&[Node]>,
    cs: &mut CsV,
    env: &mut Env,
    v: &V,
    target: usize,
    dq: &mut Vec<String>,
) -> VRes<()> {
    let pre = cs.clone();
    let in_then = block_contains(then_s, target);
    let in_else = else_s.map(|es| block_contains(es, target)).unwrap_or(false);
    if in_then || in_else {
        if in_then {
            dq.push(format!("if:{line}:T"));
            let mut cs_then = pre.clone();
            apply_branch(&mut cs_then, cond, true, env, v);
            walk_block(then_s, &mut cs_then, env, v, target, dq)?;
        } else {
            dq.push(format!("if:{line}:F"));
            let es = else_s.unwrap();
            let mut cs_else = pre.clone();
            apply_branch(&mut cs_else, cond, false, env, v);
            walk_block(es, &mut cs_else, env, v, target, dq)?;
        }
        return Err(Ctl::BadPath);
    }
    let mut cs_then = pre.clone();
    apply_branch(&mut cs_then, cond, true, env, v);
    let end_then = walk_block(then_s, &mut cs_then, env, v, target, dq)?;
    let then_ret = returns_always(then_s);
    let states: Vec<CsV> = match else_s {
        None => {
            let mut fall = pre.clone();
            apply_branch(&mut fall, cond, false, env, v);
            if then_ret {
                vec![fall]
            } else {
                vec![end_then, fall]
            }
        }
        Some(es) => {
            let mut cs_else = pre.clone();
            apply_branch(&mut cs_else, cond, false, env, v);
            let end_else = walk_block(es, &mut cs_else, env, v, target, dq)?;
            let else_ret = returns_always(es);
            if then_ret && !else_ret {
                vec![end_else]
            } else if else_ret && !then_ret {
                vec![end_then]
            } else {
                vec![end_then, end_else]
            }
        }
    };
    *cs = merge_many(states, &pre);
    Ok(())
}

fn loop_stmt(
    st: &Node,
    cs: &mut CsV,
    env: &mut Env,
    v: &V,
    target: usize,
    dq: &mut Vec<String>,
) -> VRes<()> {
    let (kind_name, body): (&str, &[Node]) = match &st.kind {
        Kind::Each { body, .. } => ("loop", body),
        Kind::While { body, .. } => ("while", body),
        Kind::Loop { body } => ("loop", body),
        _ => unreachable!(),
    };
    let mut elem_ty: Option<Ty> = None;
    match &st.kind {
        Kind::Each { var, seq, .. } => {
            walk_expr(seq, cs, env, v, target, dq)?;
            let rs = resolve(&typeof_(seq, env, v), &v.ctx.aliases);
            elem_ty = Some(match &rs {
                Ty::List(e, ..) => (**e).clone(),
                Ty::Map(k2, _, ..) => (**k2).clone(),
                _ => Ty::Any,
            });
            let _ = var;
        }
        Kind::While { cond, .. } => {
            walk_expr(cond, cs, env, v, target, dq)?;
        }
        _ => {}
    }
    let assigned = assigned_vars(body);
    if block_contains(body, target) {
        dq.push(format!("{kind_name}:{}:in", st.line));
        let mut entry = cs.clone();
        for nm in &assigned {
            reset_var(&mut entry, nm);
        }
        let mut env2: Env = env.clone();
        match &st.kind {
            Kind::Each { var, .. } => {
                let et = elem_ty.clone().unwrap_or(Ty::Any);
                set_loop_var(&mut entry, var, &et, v);
                env2.insert(var.clone(), widen(&et, &v.ctx.aliases));
            }
            Kind::While { cond, .. } => {
                apply_branch(&mut entry, cond, true, env, v);
            }
            _ => {}
        }
        walk_block(body, &mut entry, &mut env2, v, target, dq)?;
        return Err(Ctl::BadPath);
    }
    let mut post = cs.clone();
    for nm in &assigned {
        reset_var(&mut post, nm);
    }
    *cs = post;
    Ok(())
}

fn cases_stmt(
    st: &Node,
    cs: &mut CsV,
    env: &mut Env,
    v: &V,
    target: usize,
    dq: &mut Vec<String>,
) -> VRes<()> {
    let (scrut, arms, other) = match &st.kind {
        Kind::Cases { scrut, arms, other } => (scrut, arms, other),
        _ => unreachable!(),
    };
    walk_expr(scrut, cs, env, v, target, dq)?;
    let pre = cs.clone();
    for (idx, arm) in arms.iter().enumerate() {
        if block_contains(&arm.body, target) {
            dq.push(format!("cases:{}:{idx}", st.line));
            let mut cs_arm = pre.clone();
            walk_block(&arm.body, &mut cs_arm, env, v, target, dq)?;
            return Err(Ctl::BadPath);
        }
    }
    if let Some(o) = other {
        if block_contains(o, target) {
            dq.push(format!("cases:{}:{}", st.line, arms.len()));
            let mut cs_o = pre.clone();
            walk_block(o, &mut cs_o, env, v, target, dq)?;
            return Err(Ctl::BadPath);
        }
    }
    let mut end_states: Vec<(CsV, bool)> = Vec::new();
    for arm in arms {
        let mut cs_arm = pre.clone();
        let end = walk_block(&arm.body, &mut cs_arm, env, v, target, dq)?;
        end_states.push((end, returns_always(&arm.body)));
    }
    if let Some(o) = other {
        let mut cs_o = pre.clone();
        let end = walk_block(o, &mut cs_o, env, v, target, dq)?;
        end_states.push((end, returns_always(o)));
    }
    let mut states: Vec<CsV> = end_states
        .into_iter()
        .filter(|(_, ret)| !*ret)
        .map(|(s, _)| s)
        .collect();
    if states.is_empty() {
        states = vec![pre.clone()];
    }
    *cs = merge_many(states, &pre);
    Ok(())
}

pub fn walk_stmt(
    st: &Node,
    cs: &mut CsV,
    env: &mut Env,
    v: &V,
    target: usize,
    dq: &mut Vec<String>,
) -> VRes<()> {
    match &st.kind {
        Kind::VarDecl { name, ty, init, .. } => {
            walk_expr(init, cs, env, v, target, dq)?;
            let ti = typeof_(init, env, v);
            let r = subset3(&ti, ty, &v.ctx.aliases);
            env.insert(name.clone(), widen(ty, &v.ctx.aliases));
            set_var(cs, name, init, &ti, Some(ty), r == Trit::Yes, env, v);
            Ok(())
        }
        Kind::Assign { name, path, init } => {
            let plain = path.is_empty();
            if plain && !env.contains_key(name) {
                if let Kind::Fnlit { params, ret, .. } = &init.kind {
                    let ft = Ty::Func(
                        params.iter().map(|p| p.ty.clone()).collect(),
                        Box::new(ret.clone().unwrap_or(Ty::None_)),
                    );
                    env.insert(name.clone(), ft);
                }
            }
            walk_expr(init, cs, env, v, target, dq)?;
            if !plain {
                for step in path {
                    if let TargetStep::Index { idx, .. } = step {
                        walk_expr(idx, cs, env, v, target, dq)?;
                    }
                }
                return Ok(());
            }
            if env.contains_key(name) {
                let declared = env[name].clone();
                let ti = typeof_(init, env, v);
                let r = subset3(&ti, &declared, &v.ctx.aliases);
                set_var(cs, name, init, &ti, None, r == Trit::Yes, env, v);
            } else {
                let ti = typeof_(init, env, v);
                let w = widen(&ti, &v.ctx.aliases);
                env.insert(name.clone(), w);
                set_var(cs, name, init, &ti, None, true, env, v);
            }
            Ok(())
        }
        Kind::Spawn { e } => walk_expr(e, cs, env, v, target, dq),
        Kind::ExprStmt { e } => walk_expr(e, cs, env, v, target, dq),
        Kind::Return { e } => {
            walk_expr(e, cs, env, v, target, dq)?;
            if nid(st) == target {
                return Err(found(cs, env));
            }
            Ok(())
        }
        Kind::If { cond, then, els, .. } => {
            walk_expr(cond, cs, env, v, target, dq)?;
            if_common(cond, st.line, then, els.as_deref(), cs, env, v, target, dq)
        }
        Kind::Each { .. } | Kind::While { .. } | Kind::Loop { .. } => {
            loop_stmt(st, cs, env, v, target, dq)
        }
        Kind::Cases { .. } => cases_stmt(st, cs, env, v, target, dq),
        _ => Ok(()),
    }
}

/// Replay hasta el sitio (espejo de _v_replay).
/// Ok((cs, env)) en el sitio; Err(()) = ruta invalida.
pub fn replay(
    site: &Site,
    items: &[Item],
    v: &V,
    cert_path: Option<&Vec<String>>,
) -> Result<(CsV, Env), ()> {
    let mut dq: Vec<String> = Vec::new();
    let target: usize = site.node.map(|n| nid(n)).unwrap_or(0);
    let run = |dq: &mut Vec<String>| -> VRes<(CsV, Env)> {
        if site.ctx == "top" {
            let mut cs = CsV::new();
            let mut env: Env = BTreeMap::new();
            for it in items {
                if let Item::Expr(n) = it {
                    walk_any(n, &mut cs, &mut env, v, target, dq)?;
                }
            }
            return Err(Ctl::BadPath);
        }
        let fd = v.funcs.get(&site.ctx).ok_or(Ctl::BadPath)?;
        let mut cs = init_fundef_cs(fd, v);
        let mut env: Env = BTreeMap::new();
        for p in fd.params {
            env.insert(p.name.clone(), p.ty.clone());
        }
        if site.node.is_none() {
            let end = walk_block(fd.body, &mut cs, &mut env, v, usize::MAX, dq)?;
            return Ok((end, env));
        }
        walk_block(fd.body, &mut cs, &mut env, v, target, dq)?;
        Err(Ctl::BadPath)
    };
    match run(&mut dq) {
        Ok((cs_end, env_end)) => {
            if let Some(cp) = cert_path {
                if &dq != cp {
                    return Err(());
                }
            }
            Ok((cs_end, env_end))
        }
        Err(Ctl::Found(f)) => {
            if let Some(cp) = cert_path {
                if &dq != cp {
                    return Err(());
                }
            }
            Ok((f.cs, f.env))
        }
        Err(Ctl::BadPath) => Err(()),
    }
}
