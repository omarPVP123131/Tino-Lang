//! Contratos demostrables (RFC 0005): validación del fragmento, intervalos,
//! formas lineales y Fourier-Motzkin sobre los racionales.
//! Traducción de la sección de contratos de reference/tino_spec.py: tres
//! resultados (demostrado / refutado / desconocido) y nunca chequeo en
//! runtime. Topes de la norma: LIM=2^63, 12 átomos, 48 restricciones.

use crate::check::{widen, FnInfo, Scope};
use tino_syntax::diag::StaticError;
use tino_syntax::parser::{Kind, Lit, Node, Param, TargetStep};
use tino_syntax::types::{resolve, subset3, Aliases, Trit, Ty};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

pub type Iv = (Option<i128>, Option<i128>);
pub const LIM: i128 = 1 << 63;
const FMCAP: i128 = 1 << 124;
const MAXV: usize = 12;
const MAXR: usize = 48;
pub const HELP_FRAG: &str = "contracts may use parameters, result, old(p), \
    literals, +, -, *, comparisons, and, or, not, 'in' with a range, and .len";
const RTB: &str = "contracts over Real, Text and Bytes are not allowed yet";
const OPT: &str = "contracts over optional values are not allowed yet";
const GEN: &str = "this expression is not allowed in contracts";
pub const FINCATS: [&str; 5] = ["bool", "atom", "none", "fin", "boolnone"];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CpErr {
    Sat,
    Cap,
}
type CpRes<T> = Result<T, CpErr>;

/// Contexto de tipos que necesita el demostrador.
pub struct Ctx<'a> {
    pub aliases: &'a Aliases,
    pub atom_ids: &'a HashMap<String, i64>,
    pub atoms_rev: &'a HashMap<i64, String>,
}

/// Vista minima del entorno para el demostrador: tipos y firmas.
pub type Env2<'a> = (&'a HashMap<String, Ty>, &'a HashMap<String, FnInfo>);

// ------------------------------------------------------------ valores finitos

#[derive(Clone, Debug)]
pub enum FinVal {
    Bool(bool),
    Int(i128),
    Float(f64),
    Text(String),
    Bytes(Vec<u8>),
    Atom(String),
    NoneVal,
}

impl FinVal {
    pub fn from_lit(l: &Lit) -> FinVal {
        match l {
            Lit::Bool(b) => FinVal::Bool(*b),
            Lit::Int(v) => FinVal::Int(*v as i128),
            Lit::Float(f) => FinVal::Float(*f),
            Lit::Text(s) => FinVal::Text(s.clone()),
            Lit::Bytes(b) => FinVal::Bytes(b.clone()),
            Lit::None_ => FinVal::NoneVal,
        }
    }

    /// Igualdad estilo Python (True == 1, 1.0 == 1).
    pub fn py_eq(&self, o: &FinVal) -> bool {
        use FinVal::*;
        match (self, o) {
            (Bool(a), Bool(b)) => a == b,
            (Int(a), Int(b)) => a == b,
            (Float(a), Float(b)) => a == b,
            (Bool(a), Int(b)) | (Int(b), Bool(a)) => (*a as i128) == *b,
            (Bool(a), Float(b)) | (Float(b), Bool(a)) => ((*a as i128) as f64) == *b,
            (Int(a), Float(b)) | (Float(b), Int(a)) => (*a as f64) == *b,
            (Text(a), Text(b)) => a == b,
            (Bytes(a), Bytes(b)) => a == b,
            (Atom(a), Atom(b)) => a == b,
            (NoneVal, NoneVal) => true,
            _ => false,
        }
    }
}

/// Conjunto finito de valores (listas cortas, sin duplicados por py_eq).
pub type FinSet = Vec<FinVal>;

fn fs_dedup(v: FinSet) -> FinSet {
    let mut out: FinSet = Vec::new();
    for x in v {
        if !out.iter().any(|y| y.py_eq(&x)) {
            out.push(x);
        }
    }
    out
}
fn fs_union(a: &FinSet, b: &FinSet) -> FinSet {
    let mut out = a.clone();
    for x in b {
        if !out.iter().any(|y| y.py_eq(x)) {
            out.push(x.clone());
        }
    }
    out
}
fn fs_inter(a: &FinSet, b: &FinSet) -> FinSet {
    a.iter()
        .filter(|x| b.iter().any(|y| y.py_eq(x)))
        .cloned()
        .collect()
}
fn fs_diff(a: &FinSet, b: &FinSet) -> FinSet {
    a.iter()
        .filter(|x| !b.iter().any(|y| y.py_eq(x)))
        .cloned()
        .collect()
}
fn fs_eq(a: &FinSet, b: &FinSet) -> bool {
    a.len() == b.len() && a.iter().all(|x| b.iter().any(|y| y.py_eq(x)))
}

/// True: el conjunto es {true}; False: {false}; None: otro caso.
pub fn trit_of_set(s: Option<&FinSet>) -> Option<bool> {
    let s = s?;
    if s.len() == 1 {
        if s[0].py_eq(&FinVal::Bool(true)) {
            return Some(true);
        }
        if s[0].py_eq(&FinVal::Bool(false)) {
            return Some(false);
        }
    }
    None
}

// ------------------------------------------------------------ formas lineales

#[derive(Clone, Debug, PartialEq)]
pub struct Form {
    pub c: BTreeMap<String, i128>,
    pub k: i128,
    pub e: Iv,
}

fn satb(v: Option<i128>) -> Option<i128> {
    match v {
        None => None,
        Some(x) if x.abs() > LIM => None,
        Some(x) => Some(x),
    }
}
fn chk(v: i128) -> CpRes<i128> {
    if v.abs() > LIM {
        Err(CpErr::Sat)
    } else {
        Ok(v)
    }
}
fn fconst(k: i128) -> CpRes<Form> {
    chk(k)?;
    Ok(Form { c: BTreeMap::new(), k, e: (Some(0), Some(0)) })
}
fn eadd(x: Option<i128>, y: Option<i128>) -> CpRes<Option<i128>> {
    match (x, y) {
        (Some(a), Some(b)) => Ok(Some(chk(a + b)?)),
        _ => Ok(None),
    }
}
fn fadd(a: &Form, b: &Form) -> CpRes<Form> {
    let mut c = a.c.clone();
    for (at, v) in &b.c {
        let nv = chk(c.get(at).copied().unwrap_or(0) + *v)?;
        if nv != 0 {
            c.insert(at.clone(), nv);
        } else {
            c.remove(at);
        }
    }
    Ok(Form {
        c,
        k: chk(a.k + b.k)?,
        e: (eadd(a.e.0, b.e.0)?, eadd(a.e.1, b.e.1)?),
    })
}
fn fscale(a: &Form, m: i128) -> CpRes<Form> {
    if m == 0 {
        return Ok(Form { c: BTreeMap::new(), k: 0, e: (Some(0), Some(0)) });
    }
    chk(m)?;
    let mut c = BTreeMap::new();
    for (at, v) in &a.c {
        let nv = chk(v * m)?;
        if nv != 0 {
            c.insert(at.clone(), nv);
        }
    }
    let (elo, ehi) = a.e;
    let e = if m > 0 {
        (
            elo.map(|x| chk(x * m)).transpose()?,
            ehi.map(|x| chk(x * m)).transpose()?,
        )
    } else {
        (
            ehi.map(|x| chk(x * m)).transpose()?,
            elo.map(|x| chk(x * m)).transpose()?,
        )
    };
    Ok(Form { c, k: chk(a.k * m)?, e })
}
fn fsub(a: &Form, b: &Form) -> CpRes<Form> {
    let nb = fscale(b, -1)?;
    fadd(a, &nb)
}
fn form_plus(f: Form, delta: i128) -> Form {
    Form { k: f.k + delta, ..f }
}
fn opaque_named(cs: &mut Cs, iv: Iv, varname: Option<&str>) -> Form {
    let at = format!("o{}", cs.counter);
    cs.counter += 1;
    cs.atoms.insert(at.clone(), iv);
    if let Some(vn) = varname {
        let ver = cs.opaque_ver.get(vn).copied().unwrap_or(0);
        cs.opaque_ver.insert(vn.to_string(), ver + 1);
        cs.opaque_of.insert(at.clone(), (vn.to_string(), ver));
    }
    let mut c = BTreeMap::new();
    c.insert(at, 1);
    Form { c, k: 0, e: (Some(0), Some(0)) }
}
fn opaque(cs: &mut Cs, iv: Iv) -> Form {
    opaque_named(cs, iv, None)
}
fn form_interval(f: &Form, cs: &Cs) -> Iv {
    let mut acc: Iv = (Some(f.k), Some(f.k));
    for (at, coef) in &f.c {
        let mut iv = cs.atoms.get(at).copied().unwrap_or((None, None));
        if let Some(pn) = cs.atom_param.get(at) {
            if let Some(v) = cs.viv.get(pn) {
                iv = *v;
            }
        }
        acc = iv_add(acc, iv_mul((Some(*coef), Some(*coef)), iv));
    }
    iv_add(acc, f.e)
}

// ------------------------------------------------------------ estado de flujo

#[derive(Clone, Default)]
pub struct Cs {
    pub atoms: HashMap<String, Iv>,
    pub counter: i64,
    pub forms: HashMap<String, Form>,
    pub viv: HashMap<String, Iv>,
    pub decl_iv: HashMap<String, Iv>,
    pub fin: HashMap<String, Option<FinSet>>,
    pub decl_fin: HashMap<String, Option<FinSet>>,
    pub cons: Vec<(Form, String)>,
    pub len_entry: HashMap<String, Iv>,
    pub entry_atoms: HashMap<String, String>,
    pub atom_param: HashMap<String, String>,
    pub entry_fin: HashMap<String, Option<FinSet>>,
    pub len_atoms: HashMap<String, String>,
    pub lens: HashMap<String, Iv>,
    pub opaque_of: HashMap<String, (String, i64)>,
    pub opaque_ver: HashMap<String, i64>,
    pub path: Vec<String>,
}

impl Cs {
    pub fn new() -> Cs {
        Cs::default()
    }
}

// ------------------------------------------------------------ intervalos

fn iv_add(a: Iv, b: Iv) -> Iv {
    (
        satb(match (a.0, b.0) {
            (Some(x), Some(y)) => Some(x + y),
            _ => None,
        }),
        satb(match (a.1, b.1) {
            (Some(x), Some(y)) => Some(x + y),
            _ => None,
        }),
    )
}
fn iv_neg(a: Iv) -> Iv {
    (satb(a.1.map(|v| -v)), satb(a.0.map(|v| -v)))
}
fn iv_sub(a: Iv, b: Iv) -> Iv {
    iv_add(a, iv_neg(b))
}
fn iv_mul(a: Iv, b: Iv) -> Iv {
    if a == (Some(0), Some(0)) || b == (Some(0), Some(0)) {
        return (Some(0), Some(0));
    }
    if a.0.is_none() || a.1.is_none() || b.0.is_none() || b.1.is_none() {
        return (None, None);
    }
    let (a0, a1, b0, b1) = (a.0.unwrap(), a.1.unwrap(), b.0.unwrap(), b.1.unwrap());
    let vals = [a0 * b0, a0 * b1, a1 * b0, a1 * b1];
    (
        satb(Some(*vals.iter().min().unwrap())),
        satb(Some(*vals.iter().max().unwrap())),
    )
}
fn iv_hull(a: Iv, b: Iv) -> Iv {
    (
        match (a.0, b.0) {
            (Some(x), Some(y)) => Some(x.min(y)),
            _ => None,
        },
        match (a.1, b.1) {
            (Some(x), Some(y)) => Some(x.max(y)),
            _ => None,
        },
    )
}
fn iv_inter(a: Iv, b: Iv) -> Iv {
    let lo = match (a.0, b.0) {
        (None, y) => y,
        (x, None) => x,
        (Some(x), Some(y)) => Some(x.max(y)),
    };
    let hi = match (a.1, b.1) {
        (None, y) => y,
        (x, None) => x,
        (Some(x), Some(y)) => Some(x.min(y)),
    };
    (lo, hi)
}
fn iv_tighten(iv: Iv, op: &str, oiv: Iv) -> Iv {
    let (mut lo, mut hi) = iv;
    match op {
        "==" => return iv_inter(iv, oiv),
        "<=" => {
            if let Some(h) = oiv.1 {
                hi = Some(match hi {
                    None => h,
                    Some(x) => x.min(h),
                });
            }
        }
        "<" => {
            if let Some(h) = oiv.1 {
                let bnd = h - 1;
                hi = Some(match hi {
                    None => bnd,
                    Some(x) => x.min(bnd),
                });
            }
        }
        ">=" => {
            if let Some(l) = oiv.0 {
                lo = Some(match lo {
                    None => l,
                    Some(x) => x.max(l),
                });
            }
        }
        ">" => {
            if let Some(l) = oiv.0 {
                let bnd = l + 1;
                lo = Some(match lo {
                    None => bnd,
                    Some(x) => x.max(bnd),
                });
            }
        }
        _ => {}
    }
    (satb(lo), satb(hi))
}
fn iv_divmod(op: &str, a: Iv, b: Iv) -> Iv {
    if b.0.is_none()
        || b.1.is_none()
        || (b.0.unwrap() <= 0 && 0 <= b.1.unwrap())
        || a.0.is_none()
        || a.1.is_none()
    {
        return (None, None);
    }
    let (a0, a1, b0, b1) = (a.0.unwrap(), a.1.unwrap(), b.0.unwrap(), b.1.unwrap());
    if op == "/" {
        let mut vals = Vec::new();
        for x in [a0, a1] {
            for y in [b0, b1] {
                let mut q = x.abs() / y.abs();
                if (x < 0) != (y < 0) {
                    q = -q;
                }
                vals.push(q);
            }
        }
        return (
            satb(Some(*vals.iter().min().unwrap() - 1)),
            satb(Some(*vals.iter().max().unwrap() + 1)),
        );
    }
    let m = b0.abs().max(b1.abs()) - 1;
    (satb(Some(-m)), satb(Some(m)))
}

fn flip_op(op: &str) -> String {
    match op {
        "<" => ">=",
        "<=" => ">",
        ">" => "<=",
        ">=" => "<",
        "==" => "<>",
        "<>" => "==",
        other => other,
    }
    .to_string()
}
fn is_cmp_op(op: &str) -> bool {
    matches!(op, "<" | "<=" | ">" | ">=" | "==" | "<>")
}

/// Valor entero de una expresión constante, o None si no lo es.
pub fn const_int(node: &Node) -> Option<i128> {
    match &node.kind {
        Kind::Lit(Lit::Int(v)) => {
            let x = *v as i128;
            if x.abs() <= LIM {
                Some(x)
            } else {
                None
            }
        }
        Kind::Neg { a } => const_int(a).map(|v| -v),
        Kind::Bin { op, a, b } if op == "+" || op == "-" || op == "*" => {
            let x = const_int(a)?;
            let y = const_int(b)?;
            let r = match op.as_str() {
                "+" => x + y,
                "-" => x - y,
                _ => x * y,
            };
            if r.abs() <= LIM {
                Some(r)
            } else {
                None
            }
        }
        _ => None,
    }
}

// ------------------------------------------------------------ tipos: categorias

fn ty_key(t: &Ty) -> String {
    match t {
        Ty::Base(b) => format!("B{b}"),
        Ty::Never => "N".into(),
        Ty::Any => "A".into(),
        Ty::None_ => "n".into(),
        Ty::Range { lo, hi, closed } => format!("R{lo},{hi},{closed}"),
        Ty::Name(n, _, _) => format!("{n}"),
        Ty::Union(a, b) => format!("U({},{})", ty_key(a), ty_key(b)),
        Ty::Inter(a, b) => format!("I({},{})", ty_key(a), ty_key(b)),
        Ty::Where { var, base, .. } => format!("W{var}({})", ty_key(base)),
        Ty::List(e, ..) => format!("L({})", ty_key(e)),
        Ty::Chan(e, ..) => format!("C({})", ty_key(e)),
        Ty::Shared(e, ..) => format!("H({})", ty_key(e)),
        Ty::Permit(e, ..) => format!("P({})", ty_key(e)),
        Ty::Map(k, v, ..) => format!("M({},{})", ty_key(k), ty_key(v)),
        Ty::Struct(fs) => format!(
            "S({})",
            fs.iter()
                .map(|(f, ft)| format!("{f}:{}", ty_key(ft)))
                .collect::<Vec<_>>()
                .join(",")
        ),
        Ty::Func(args, ret) => format!(
            "F({}->{})",
            args.iter().map(ty_key).collect::<Vec<_>>().join(","),
            ty_key(ret)
        ),
    }
}

/// El pase 2.5 del compilador guarda los brazos de variante como rangos
/// [id, id]; al resolverse desde un alias, un rango unitario con id de
/// átomo conocido ES el átomo (en el espec queda como nombre).
fn atom_of_range(lo: i64, hi: i64, closed: bool, ctx: &Ctx) -> Option<String> {
    if lo == hi && closed {
        ctx.atoms_rev.get(&lo).cloned()
    } else {
        None
    }
}

fn has_none_ty(t: &Ty, ctx: &Ctx) -> bool {
    match resolve(t, ctx.aliases) {
        Ty::None_ => true,
        Ty::Union(a, b) => has_none_ty(&a, ctx) || has_none_ty(&b, ctx),
        _ => false,
    }
}

pub fn leaf_cats(t: Option<&Ty>, ctx: &Ctx) -> HashSet<String> {
    match t {
        None => ["other".to_string()].into_iter().collect(),
        Some(t) => leaf_cats_rec(t, ctx, false, &HashSet::new()),
    }
}
fn leaf_cats_rec(
    t: &Ty,
    ctx: &Ctx,
    from_alias: bool,
    seen: &HashSet<String>,
) -> HashSet<String> {
    let was_name = matches!(t, Ty::Name(..));
    let r = resolve(t, ctx.aliases);
    let eff = was_name || from_alias;
    let mut seen2 = seen.clone();
    if !seen2.insert(ty_key(&r)) {
        return ["other".to_string()].into_iter().collect();
    }
    match &r {
        Ty::Base(b) => [match b.as_str() {
            "Int" => "int",
            "Bool" => "bool",
            "Real" => "real",
            "Text" => "text",
            "Bytes" => "bytes",
            _ => "other",
        }
        .to_string()]
        .into_iter()
        .collect(),
        Ty::Range { lo, hi, closed } => {
            if eff && atom_of_range(*lo, *hi, *closed, ctx).is_some() {
                ["atom".to_string()].into_iter().collect()
            } else {
                ["int".to_string()].into_iter().collect()
            }
        }
        Ty::Where { base, .. } => leaf_cats_rec(base, ctx, eff, &seen2),
        Ty::Name(..) => ["atom".to_string()].into_iter().collect(),
        Ty::None_ => ["none".to_string()].into_iter().collect(),
        Ty::Chan(_, ..) | Ty::Shared(_, ..) | Ty::Permit(_, ..) => {
            ["other".to_string()].into_iter().collect()
        }
        Ty::Union(a, b) => {
            let mut s = leaf_cats_rec(a, ctx, eff, &seen2);
            s.extend(leaf_cats_rec(b, ctx, eff, &seen2));
            s
        }
        Ty::Inter(a, b) => {
            let sa = leaf_cats_rec(a, ctx, eff, &seen2);
            let sb = leaf_cats_rec(b, ctx, eff, &seen2);
            let inter: HashSet<String> = sa.intersection(&sb).cloned().collect();
            if inter.is_empty() {
                ["other".to_string()].into_iter().collect()
            } else {
                inter
            }
        }
        Ty::List(_, ..) => ["list".to_string()].into_iter().collect(),
        Ty::Map(..) => ["map".to_string()].into_iter().collect(),
        Ty::Struct(_) => ["struct".to_string()].into_iter().collect(),
        Ty::Func(..) => ["func".to_string()].into_iter().collect(),
        Ty::Never => ["never".to_string()].into_iter().collect(),
        Ty::Any => ["any".to_string()].into_iter().collect(),
    }
}

pub fn cat(t: Option<&Ty>, ctx: &Ctx) -> String {
    let s = leaf_cats(t, ctx);
    if s.len() == 1 {
        return s.into_iter().next().unwrap();
    }
    if s.len() == 2 && s.contains("int") && s.contains("none") {
        return "intnone".into();
    }
    if s.len() == 2 && s.contains("bool") && s.contains("none") {
        return "boolnone".into();
    }
    if s.iter().all(|x| x == "atom" || x == "none")
        || s.iter().all(|x| x == "bool" || x == "atom" || x == "none")
    {
        return "fin".into();
    }
    "other".into()
}

/// Intervalo de un tipo (categorías enteras); (None, None) si no aplica.
pub fn interval_type(t: Option<&Ty>, ctx: &Ctx) -> Iv {
    match t {
        None => (None, None),
        Some(t) => interval_type_rec(t, ctx, false),
    }
}
fn interval_type_rec(t: &Ty, ctx: &Ctx, from_alias: bool) -> Iv {
    let was_name = matches!(t, Ty::Name(..));
    let r = resolve(t, ctx.aliases);
    let eff = was_name || from_alias;
    match &r {
        Ty::Range { lo, hi, closed } => {
            if eff && atom_of_range(*lo, *hi, *closed, ctx).is_some() {
                return (None, None);
            }
            let lo = *lo as i128;
            let hiv = if *closed { *hi as i128 } else { *hi as i128 - 1 };
            if lo > hiv {
                return (None, None);
            }
            (satb(Some(lo)), satb(Some(hiv)))
        }
        Ty::Base(b) if b == "Int" => (Some(-(1i128 << 63)), Some((1i128 << 63) - 1)),
        Ty::Where { base, var, pred } => {
            let mut iv = interval_type_rec(base, ctx, eff);
            for at in flatten_atoms(pred, true) {
                match at {
                    EAtom::In { expr, ty, pol } => {
                        if pol {
                            if let Kind::Var(nm) = &expr.kind {
                                if nm == var {
                                    if let Ty::Range { lo, hi, closed } =
                                        resolve(ty, ctx.aliases)
                                    {
                                        let hiv = if closed {
                                            hi as i128
                                        } else {
                                            hi as i128 - 1
                                        };
                                        iv = iv_tighten(
                                            iv,
                                            ">=",
                                            (Some(lo as i128), Some(lo as i128)),
                                        );
                                        iv = iv_tighten(
                                            iv,
                                            "<=",
                                            (Some(hiv), Some(hiv)),
                                        );
                                    }
                                }
                            }
                        }
                    }
                    EAtom::Cmp { op, l, r } => {
                        for (side, other, rev) in [(l, r, false), (r, l, true)] {
                            if let Kind::Var(nm) = &side.kind {
                                if nm == var {
                                    if let Some(c) = const_int(other) {
                                        let e = if rev {
                                            flip_op(&op)
                                        } else {
                                            op.clone()
                                        };
                                        iv = iv_tighten(
                                            iv,
                                            &e,
                                            (Some(c), Some(c)),
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
            iv
        }
        Ty::Union(a, b) => {
            if has_none_ty(&r, ctx) {
                return (None, None);
            }
            iv_hull(
                interval_type_rec(a, ctx, eff),
                interval_type_rec(b, ctx, eff),
            )
        }
        Ty::Inter(a, b) => {
            if has_none_ty(&r, ctx) {
                return (None, None);
            }
            iv_inter(
                interval_type_rec(a, ctx, eff),
                interval_type_rec(b, ctx, eff),
            )
        }
        _ => (None, None),
    }
}

/// Conjunto finito de valores de un tipo, o None si es infinito/top.
pub fn finset_type(t: Option<&Ty>, ctx: &Ctx) -> Option<FinSet> {
    match t {
        None => None,
        Some(t) => finset_type_rec(t, ctx, false, &HashSet::new()),
    }
}
fn finset_type_rec(
    t: &Ty,
    ctx: &Ctx,
    from_alias: bool,
    seen: &HashSet<String>,
) -> Option<FinSet> {
    let was_name = matches!(t, Ty::Name(..));
    let r = resolve(t, ctx.aliases);
    let eff = was_name || from_alias;
    let mut seen2 = seen.clone();
    if !seen2.insert(ty_key(&r)) {
        return None;
    }
    match &r {
        Ty::Base(b) if b == "Bool" => {
            Some(vec![FinVal::Bool(true), FinVal::Bool(false)])
        }
        Ty::Range { lo, hi, closed } => match atom_of_range(*lo, *hi, *closed, ctx) {
            Some(nm) if eff => Some(vec![FinVal::Atom(nm)]),
            _ => None,
        },
        Ty::Name(n, _, _) => Some(vec![FinVal::Atom(n.clone())]),
        Ty::None_ => Some(vec![FinVal::NoneVal]),
        Ty::Union(a, b) => {
            let sa = finset_type_rec(a, ctx, eff, &seen2)?;
            let sb = finset_type_rec(b, ctx, eff, &seen2)?;
            Some(fs_union(&sa, &sb))
        }
        Ty::Inter(a, b) => {
            let sa = finset_type_rec(a, ctx, eff, &seen2)?;
            let sb = finset_type_rec(b, ctx, eff, &seen2)?;
            Some(fs_inter(&sa, &sb))
        }
        Ty::Where { var, base, pred } => {
            let base_set = finset_type_rec(base, ctx, eff, &seen2)?;
            let mut out = Vec::new();
            for v in base_set {
                if matches!(eval_fin(pred, var, &v, ctx), Some(FinVal::Bool(true)))
                {
                    out.push(v);
                }
            }
            Some(out)
        }
        _ => None,
    }
}

// ------------------------------------------------------------ predicados finitos

fn num_cmp(a: &FinVal, b: &FinVal) -> Option<i32> {
    fn toi(v: &FinVal) -> Option<i128> {
        match v {
            FinVal::Bool(x) => Some(*x as i128),
            FinVal::Int(x) => Some(*x),
            _ => None,
        }
    }
    fn tof(v: &FinVal) -> Option<f64> {
        match v {
            FinVal::Bool(x) => Some((*x as i128) as f64),
            FinVal::Int(x) => Some(*x as f64),
            FinVal::Float(x) => Some(*x),
            _ => None,
        }
    }
    if matches!(a, FinVal::Float(_)) || matches!(b, FinVal::Float(_)) {
        let (x, y) = (tof(a)?, tof(b)?);
        return Some(if x < y {
            -1
        } else if x > y {
            1
        } else {
            0
        });
    }
    let (x, y) = (toi(a)?, toi(b)?);
    Some(if x < y {
        -1
    } else if x > y {
        1
    } else {
        0
    })
}

fn fin_contains_ty(ty: &Ty, v: &FinVal, ctx: &Ctx) -> bool {
    match resolve(ty, ctx.aliases) {
        Ty::Range { lo, hi, closed } => {
            let hiv = if closed { hi as i128 } else { hi as i128 - 1 };
            match v {
                FinVal::Int(x) => *x >= lo as i128 && *x <= hiv,
                FinVal::Atom(nm) => match ctx.atom_ids.get(nm) {
                    Some(id) => *id as i128 >= lo as i128 && *id as i128 <= hiv,
                    None => false,
                },
                _ => false,
            }
        }
        Ty::Name(n, _, _) => matches!(v, FinVal::Atom(a) if a == &n),
        Ty::Union(a, b) => fin_contains_ty(&a, v, ctx) || fin_contains_ty(&b, v, ctx),
        Ty::Base(b) if b == "Bool" => matches!(v, FinVal::Bool(_)),
        Ty::None_ => matches!(v, FinVal::NoneVal),
        _ => false,
    }
}

/// Evaluación mínima para filtrar conjuntos finitos por un `where`
/// (equivalente a eval_node del espec sobre Bool/átomo/none).
pub fn eval_fin(node: &Node, var: &str, val: &FinVal, ctx: &Ctx) -> Option<FinVal> {
    match &node.kind {
        Kind::Lit(l) => Some(FinVal::from_lit(l)),
        Kind::Var(nm) => {
            if nm == var {
                Some(val.clone())
            } else {
                Some(FinVal::Atom(nm.clone()))
            }
        }
        Kind::Neg { a } => match eval_fin(a, var, val, ctx) {
            Some(FinVal::Int(x)) => Some(FinVal::Int(-x)),
            Some(FinVal::Float(f)) => Some(FinVal::Float(-f)),
            _ => None,
        },
        Kind::Un { a } => match eval_fin(a, var, val, ctx) {
            Some(FinVal::Bool(b)) => Some(FinVal::Bool(!b)),
            _ => None,
        },
        Kind::Bin { op, a, b } => {
            let x = eval_fin(a, var, val, ctx)?;
            let y = eval_fin(b, var, val, ctx)?;
            match op.as_str() {
                "and" => match (x, y) {
                    (FinVal::Bool(p), FinVal::Bool(q)) => {
                        Some(FinVal::Bool(p && q))
                    }
                    _ => None,
                },
                "or" => match (x, y) {
                    (FinVal::Bool(p), FinVal::Bool(q)) => {
                        Some(FinVal::Bool(p || q))
                    }
                    _ => None,
                },
                "==" => Some(FinVal::Bool(x.py_eq(&y))),
                "<>" => Some(FinVal::Bool(!x.py_eq(&y))),
                "<" | "<=" | ">" | ">=" => {
                    let c = num_cmp(&x, &y)?;
                    Some(FinVal::Bool(match op.as_str() {
                        "<" => c < 0,
                        "<=" => c <= 0,
                        ">" => c > 0,
                        _ => c >= 0,
                    }))
                }
                "+" | "-" | "*" | "/" | "%" => match (x, y) {
                    (FinVal::Int(p), FinVal::Int(q)) => {
                        let r = match op.as_str() {
                            "+" => p.checked_add(q),
                            "-" => p.checked_sub(q),
                            "*" => p.checked_mul(q),
                            "/" => {
                                if q == 0 {
                                    None
                                } else {
                                    p.checked_div(q)
                                }
                            }
                            _ => {
                                if q == 0 {
                                    None
                                } else {
                                    p.checked_rem(q)
                                }
                            }
                        };
                        r.map(FinVal::Int)
                    }
                    _ => None,
                },
                _ => None,
            }
        }
        Kind::In { a, ty } => {
            let x = eval_fin(a, var, val, ctx)?;
            Some(FinVal::Bool(fin_contains_ty(ty, &x, ctx)))
        }
        Kind::Field { a, name } if name == "len" => match eval_fin(a, var, val, ctx) {
            Some(FinVal::Text(s)) => {
                Some(FinVal::Int(s.chars().count() as i128))
            }
            _ => None,
        },
        _ => None,
    }
}

// ------------------------------------------------------------ átomos de comparación

pub enum EAtom<'a> {
    Cmp { op: String, l: &'a Node, r: &'a Node },
    In { expr: &'a Node, ty: &'a Ty, pol: bool },
}

/// Átomos de comparación de un predicado, con polaridad aplicada.
pub fn flatten_atoms<'a>(node: &'a Node, pol: bool) -> Vec<EAtom<'a>> {
    let mut out = Vec::new();
    flatten_into(node, pol, &mut out);
    out
}
fn flatten_into<'a>(node: &'a Node, pol: bool, out: &mut Vec<EAtom<'a>>) {
    match &node.kind {
        Kind::Bin { op, a, b } if op == "and" => {
            if pol {
                flatten_into(a, true, out);
                flatten_into(b, true, out);
            }
        }
        Kind::Bin { op, a, b } if op == "or" => {
            if !pol {
                flatten_into(a, false, out);
                flatten_into(b, false, out);
            }
        }
        Kind::Un { a } => flatten_into(a, !pol, out),
        Kind::Bin { op, a, b } if is_cmp_op(op) => {
            let eop = if pol { op.clone() } else { flip_op(op) };
            out.push(EAtom::Cmp { op: eop, l: a, r: b });
        }
        Kind::In { a, ty } => out.push(EAtom::In { expr: a, ty, pol }),
        _ => {}
    }
}

// ------------------------------------------------------------ nodos

fn node_ty(node: &Node) -> Option<Ty> {
    node.ty.borrow().clone()
}

pub fn lookup_named(callnode: &Node, env: Env2<'_>) -> Option<FnInfo> {
    if let Kind::Call { f, .. } = &callnode.kind {
        if let Kind::Var(nm) = &f.kind {
            if !env.0.contains_key(nm) {
                if let Some(info) = env.1.get(nm) {
                    if !info.builtin_print && info.builtin_conc.is_none() {
                        return Some(info.clone());
                    }
                }
            }
        }
    }
    None
}

pub fn len_interval(node: &Node, cs: &Cs) -> Iv {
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
            if let Some(v) = cs.lens.get(nm) {
                return *v;
            }
            if let Some(v) = cs.len_entry.get(nm) {
                return *v;
            }
            (Some(0), None)
        }
        Kind::Old(nm) => {
            if let Some(v) = cs.len_entry.get(nm) {
                return *v;
            }
            (Some(0), None)
        }
        _ => (Some(0), None),
    }
}

/// Intervalo de una expresión Int usando el estado de flujo.
pub fn interval_eval(node: &Node, cs: &Cs, env: Env2<'_>, ctx: &Ctx) -> Iv {
    match &node.kind {
        Kind::Lit(Lit::Int(v)) => (satb(Some(*v as i128)), satb(Some(*v as i128))),
        Kind::Lit(_) => (None, None),
        Kind::Var(nm) => match cs.viv.get(nm) {
            Some(iv) => *iv,
            None => interval_type(node_ty(node).as_ref(), ctx),
        },
        Kind::Neg { a } => iv_neg(interval_eval(a, cs, env, ctx)),
        Kind::Field { a, name } if name == "len" => len_interval(a, cs),
        Kind::Bin { op, a, b } => {
            if op == "+" || op == "-" || op == "*" || op == "/" || op == "%" {
                let ia = interval_eval(a, cs, env, ctx);
                let ib = interval_eval(b, cs, env, ctx);
                return match op.as_str() {
                    "+" => iv_add(ia, ib),
                    "-" => iv_sub(ia, ib),
                    "*" => iv_mul(ia, ib),
                    _ => iv_divmod(op, ia, ib),
                };
            }
            interval_type(node_ty(node).as_ref(), ctx)
        }
        Kind::Call { .. } => {
            let mut iv = interval_type(node_ty(node).as_ref(), ctx);
            if let Some(fd) = lookup_named(node, env) {
                if let Some(bounds) = fd.result_bounds {
                    iv = iv_inter(iv, bounds);
                }
            }
            iv
        }
        _ => interval_type(node_ty(node).as_ref(), ctx),
    }
}

pub fn int_form(node: &Node, cs: &mut Cs, env: Env2<'_>, ctx: &Ctx) -> Form {
    match int_form_inner(node, cs, env, ctx) {
        Ok(f) => f,
        Err(CpErr::Sat) => {
            let iv = interval_eval(node, cs, env, ctx);
            opaque(cs, iv)
        }
        Err(CpErr::Cap) => unreachable!(),
    }
}
fn int_form_inner(
    node: &Node,
    cs: &mut Cs,
    env: Env2<'_>,
    ctx: &Ctx,
) -> CpRes<Form> {
    match &node.kind {
        Kind::Lit(Lit::Int(v)) => fconst(*v as i128),
        Kind::Lit(_) => {
            let iv = interval_eval(node, cs, env, ctx);
            Ok(opaque(cs, iv))
        }
        Kind::Var(nm) => {
            if let Some(f) = cs.forms.get(nm).cloned() {
                return Ok(f);
            }
            let iv = match cs.viv.get(nm) {
                Some(v) => *v,
                None => interval_type(node_ty(node).as_ref(), ctx),
            };
            Ok(opaque_named(cs, iv, Some(nm)))
        }
        Kind::Neg { a } => {
            let f = int_form_inner(a, cs, env, ctx)?;
            fscale(&f, -1)
        }
        Kind::Bin { op, a, b } if op == "+" || op == "-" || op == "*" => {
            let lf = int_form_inner(a, cs, env, ctx)?;
            let rf = int_form_inner(b, cs, env, ctx)?;
            match op.as_str() {
                "+" => fadd(&lf, &rf),
                "-" => fsub(&lf, &rf),
                _ => {
                    if lf.c.is_empty() {
                        fscale(&rf, lf.k)
                    } else if rf.c.is_empty() {
                        fscale(&lf, rf.k)
                    } else {
                        let iv = interval_eval(node, cs, env, ctx);
                        Ok(opaque(cs, iv))
                    }
                }
            }
        }
        _ => {
            let iv = interval_eval(node, cs, env, ctx);
            Ok(opaque(cs, iv))
        }
    }
}

// ------------------------------------------------------------ Fourier-Motzkin

#[derive(Clone, Copy)]
struct Rat {
    n: i128,
    d: i128, // > 0, reducido
}
fn gcd128(a: i128, b: i128) -> i128 {
    let (mut a, mut b) = (a.abs(), b.abs());
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    if a == 0 {
        1
    } else {
        a
    }
}
impl Rat {
    fn new(n: i128, d: i128) -> CpRes<Rat> {
        if d == 0 {
            return Err(CpErr::Cap);
        }
        let (n, d) = if d < 0 { (-n, -d) } else { (n, d) };
        if n == 0 {
            return Ok(Rat { n: 0, d: 1 });
        }
        let g = gcd128(n, d);
        Ok(Rat { n: n / g, d: d / g })
    }
    fn from_int(v: i128) -> Rat {
        Rat { n: v, d: 1 }
    }
    fn zero() -> Rat {
        Rat { n: 0, d: 1 }
    }
    fn check(self) -> CpRes<Rat> {
        if self.n.abs() > FMCAP || self.d.abs() > FMCAP {
            Err(CpErr::Cap)
        } else {
            Ok(self)
        }
    }
    fn add(self, o: Rat) -> CpRes<Rat> {
        let t1 = self.n.checked_mul(o.d).ok_or(CpErr::Cap)?;
        let t2 = o.n.checked_mul(self.d).ok_or(CpErr::Cap)?;
        let s = t1.checked_add(t2).ok_or(CpErr::Cap)?;
        let dd = self.d.checked_mul(o.d).ok_or(CpErr::Cap)?;
        Rat::new(s, dd)?.check()
    }
    fn mul(self, o: Rat) -> CpRes<Rat> {
        let n = self.n.checked_mul(o.n).ok_or(CpErr::Cap)?;
        let d = self.d.checked_mul(o.d).ok_or(CpErr::Cap)?;
        Rat::new(n, d)?.check()
    }
    fn neg(self) -> Rat {
        Rat { n: -self.n, d: self.d }
    }
    fn is_zero(self) -> bool {
        self.n == 0
    }
    fn sign(self) -> i32 {
        self.n.signum() as i32
    }
}

fn feasible(forms_le0: &[Form], cs: Option<&Cs>) -> CpRes<bool> {
    let mut rows: Vec<(BTreeMap<String, i128>, i128)> = Vec::new();
    let mut vars_set: HashSet<String> = HashSet::new();
    let mut err_bounds: Vec<(String, Option<i128>, Option<i128>)> = Vec::new();

    for f in forms_le0 {
        let mut coeffs = f.c.clone();
        if f.e != (Some(0), Some(0)) {
            let eid = format!("e{}", err_bounds.len());
            err_bounds.push((eid.clone(), f.e.0, f.e.1));
            *coeffs.entry(eid).or_insert(0) += 1;
        }
        for at in coeffs.keys() {
            vars_set.insert(at.clone());
        }
        rows.push((coeffs, -f.k));
    }
    let mut sorted_vars: Vec<String> = vars_set.iter().cloned().collect();
    sorted_vars.sort();
    for at in &sorted_vars {
        let is_err = at.len() > 1
            && at.starts_with('e')
            && at[1..].chars().all(|c| c.is_ascii_digit());
        if is_err {
            continue;
        }
        let iv: Iv = cs
            .and_then(|c| c.atoms.get(at).copied())
            .unwrap_or((None, None));
        if let Some(hi) = iv.1 {
            let mut m = BTreeMap::new();
            m.insert(at.clone(), 1i128);
            rows.push((m, hi));
        }
        if let Some(lo) = iv.0 {
            let mut m = BTreeMap::new();
            m.insert(at.clone(), -1i128);
            rows.push((m, -lo));
        }
    }
    for (eid, elo, ehi) in &err_bounds {
        if let Some(ehi) = ehi {
            let mut m = BTreeMap::new();
            m.insert(eid.clone(), 1i128);
            rows.push((m, *ehi));
        }
        if let Some(elo) = elo {
            let mut m = BTreeMap::new();
            m.insert(eid.clone(), -1i128);
            rows.push((m, -*elo));
        }
    }
    let mut seen: HashSet<(Vec<(String, i128)>, i128)> = HashSet::new();
    let mut urows: Vec<(BTreeMap<String, i128>, i128)> = Vec::new();
    for (c, r) in rows {
        if r.abs() > FMCAP {
            return Err(CpErr::Cap);
        }
        for v in c.values() {
            if v.abs() > FMCAP {
                return Err(CpErr::Cap);
            }
        }
        let key: Vec<(String, i128)> =
            c.iter().map(|(k, v)| (k.clone(), *v)).collect();
        if seen.insert((key, r)) {
            urows.push((c, r));
        }
    }
    if vars_set.len() > MAXV || urows.len() > MAXR {
        return Err(CpErr::Cap);
    }
    fm(urows, &vars_set)
}

fn fm(
    rows_in: Vec<(BTreeMap<String, i128>, i128)>,
    vars_set: &HashSet<String>,
) -> CpRes<bool> {
    let mut rows: Vec<(BTreeMap<String, Rat>, Rat)> = rows_in
        .iter()
        .map(|(c, r)| {
            (
                c.iter()
                    .filter(|(_, v)| **v != 0)
                    .map(|(k, v)| (k.clone(), Rat::from_int(*v)))
                    .collect(),
                Rat::from_int(*r),
            )
        })
        .collect();
    let mut vars: Vec<String> = vars_set.iter().cloned().collect();
    vars.sort();
    for v in &vars {
        let mut pos: Vec<(BTreeMap<String, Rat>, Rat)> = Vec::new();
        let mut neg: Vec<(BTreeMap<String, Rat>, Rat)> = Vec::new();
        let mut zero: Vec<(BTreeMap<String, Rat>, Rat)> = Vec::new();
        for (c, r) in rows.into_iter() {
            let cv = c.get(v).copied().unwrap_or(Rat::zero());
            match cv.sign() {
                1 => pos.push((c, r)),
                -1 => neg.push((c, r)),
                _ => zero.push((c, r)),
            }
        }
        let mut new = zero;
        for (pc, pr) in &pos {
            let ap = pc.get(v).copied().unwrap_or(Rat::zero());
            for (nc, nr) in &neg {
                let an = nc.get(v).copied().unwrap_or(Rat::zero());
                let mp = an.neg();
                let mn = ap;
                let mut c: BTreeMap<String, Rat> = BTreeMap::new();
                let mut keys: HashSet<&String> =
                    pc.keys().chain(nc.keys()).collect();
                keys.remove(v);
                for key in keys {
                    let val = mp
                        .mul(pc.get(key).copied().unwrap_or(Rat::zero()))?
                        .add(mn.mul(nc.get(key).copied().unwrap_or(Rat::zero()))?)?;
                    if !val.is_zero() {
                        c.insert(key.clone(), val);
                    }
                }
                let rhs = mp.mul(*pr)?.add(mn.mul(*nr)?)?;
                new.push((c, rhs));
                if new.len() > MAXR {
                    return Err(CpErr::Cap);
                }
            }
        }
        rows = new;
    }
    Ok(rows.iter().all(|(_, r)| r.sign() >= 0))
}


// ------------------------------------------------------------ certificado (RFC 0006)

#[derive(Clone)]
pub struct CertSite {
    pub kind: String,
    pub name: String,
    pub line: i64,
    pub col: i64,
    pub ctx: String,
    pub path: Vec<String>,
}

#[derive(Clone)]
pub struct CertEntry {
    pub site: (String, String, i64, i64),
    pub ctx: String,
    pub path: Vec<String>,
    pub goal: (BTreeMap<String, i128>, i128),
    pub hyps: Vec<(String, (BTreeMap<String, i128>, i128))>,
    pub weights: Vec<i128>,
}

struct CertRec {
    ctx: Vec<String>,
    sites: Vec<CertSite>,
    entries: Vec<CertEntry>,
    overflow: Option<(i64, i64)>,
    /// hashes sha256 de los modulos del programa (RFC 0008);
    /// Some activa el certificado v2
    modules: Option<Vec<String>>,
}

thread_local! {
    static CERT: RefCell<CertRec> = RefCell::new(CertRec {
        ctx: Vec::new(),
        sites: Vec::new(),
        entries: Vec::new(),
        overflow: None,
        modules: None,
    });
}

pub fn cert_begin() {
    CERT.with(|c| {
        let mut r = c.borrow_mut();
        r.ctx.clear();
        r.sites.clear();
        r.entries.clear();
        r.overflow = None;
        r.modules = None;
    });
}

/// Activa el certificado v2 con los hashes de los archivos modulo
/// en su orden de carga (sin el principal), RFC 0008 seccion 3.
pub fn cert_set_modules(mods: Vec<String>) {
    CERT.with(|c| c.borrow_mut().modules = Some(mods));
}

pub fn cert_ctx_push(name: &str) {
    CERT.with(|c| c.borrow_mut().ctx.push(name.to_string()));
}

pub fn cert_ctx_pop() {
    CERT.with(|c| {
        c.borrow_mut().ctx.pop();
    });
}

pub fn cert_site_push(kind: &str, name: &str, line: i64, col: i64, path: &[String]) {
    CERT.with(|c| {
        let mut r = c.borrow_mut();
        let ctx = r.ctx.last().cloned().unwrap_or_else(|| "top".to_string());
        r.sites.push(CertSite {
            kind: kind.to_string(),
            name: name.to_string(),
            line,
            col,
            ctx,
            path: path.to_vec(),
        });
    });
}

pub fn cert_site_pop() {
    CERT.with(|c| {
        c.borrow_mut().sites.pop();
    });
}

fn cert_sites_nonempty() -> bool {
    CERT.with(|c| !c.borrow().sites.is_empty())
}

fn cert_cur_site() -> Option<CertSite> {
    CERT.with(|c| c.borrow().sites.last().cloned())
}

fn cert_set_overflow(line: i64, col: i64) {
    CERT.with(|c| {
        let mut r = c.borrow_mut();
        if r.overflow.is_none() {
            r.overflow = Some((line, col));
        }
    });
}

fn cert_add_entry(e: CertEntry) {
    CERT.with(|c| c.borrow_mut().entries.push(e));
}

pub fn cert_overflow() -> Option<(i64, i64)> {
    CERT.with(|c| c.borrow().overflow)
}

fn cert_finset_of(
    at: &str,
    cs: &Cs,
    fin_extra: &HashMap<String, Option<FinSet>>,
) -> Option<FinSet> {
    if let Some(v) = fin_extra.get(at) {
        if v.is_some() {
            return v.clone();
        }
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

fn cert_canon(
    coeffs: &BTreeMap<String, i128>,
    rhs: i128,
) -> (BTreeMap<String, i128>, i128) {
    let items: Vec<(&String, i128)> = coeffs
        .iter()
        .filter(|(_, v)| **v != 0)
        .map(|(a, v)| (a, *v))
        .collect();
    let mut g: i128 = 0;
    for (_, v) in &items {
        g = gcd128(g, v.abs());
    }
    g = gcd128(g, rhs.abs());
    let mut out = BTreeMap::new();
    let mut r = rhs;
    if g > 1 {
        for (a, v) in &items {
            out.insert((*a).clone(), *v / g);
        }
        r = rhs / g;
    } else {
        for (a, v) in &items {
            out.insert((*a).clone(), *v);
        }
    }
    (out, r)
}

fn cert_tracked_fm(
    rows: Vec<(BTreeMap<String, Rat>, Rat)>,
    vars: &BTreeSet<String>,
) -> Result<Option<Vec<Rat>>, ()> {
    let n = rows.len();
    let mut cur: Vec<(BTreeMap<String, Rat>, Rat, Vec<Rat>)> = Vec::new();
    for (idx, (c, r)) in rows.into_iter().enumerate() {
        let mut w = vec![Rat::zero(); n];
        w[idx] = Rat::from_int(1);
        cur.push((c, r, w));
    }
    for v in vars {
        let mut pos: Vec<(BTreeMap<String, Rat>, Rat, Vec<Rat>)> = Vec::new();
        let mut neg: Vec<(BTreeMap<String, Rat>, Rat, Vec<Rat>)> = Vec::new();
        let mut zero: Vec<(BTreeMap<String, Rat>, Rat, Vec<Rat>)> = Vec::new();
        for item in cur.into_iter() {
            let cv = item.0.get(v).copied().unwrap_or(Rat::zero());
            match cv.sign() {
                1 => pos.push(item),
                -1 => neg.push(item),
                _ => zero.push(item),
            }
        }
        let mut new = zero;
        for (pc, pr, pw) in &pos {
            let ap = pc.get(v).copied().unwrap_or(Rat::zero());
            for (nc, nr, nw) in &neg {
                let an = nc.get(v).copied().unwrap_or(Rat::zero());
                let mp = an.neg();
                let mn = ap;
                let mut c: BTreeMap<String, Rat> = BTreeMap::new();
                let mut keys: BTreeSet<String> = BTreeSet::new();
                for k in pc.keys().chain(nc.keys()) {
                    keys.insert(k.clone());
                }
                keys.remove(v);
                for key in &keys {
                    let val = mp
                        .mul(pc.get(key).copied().unwrap_or(Rat::zero()))
                        .and_then(|x| {
                            mn.mul(nc.get(key).copied().unwrap_or(Rat::zero()))
                                .and_then(|y| x.add(y))
                        })
                        .map_err(|_| ())?;
                    if val.n.abs() > FMCAP || val.d > FMCAP {
                        return Err(());
                    }
                    if !val.is_zero() {
                        c.insert(key.clone(), val);
                    }
                }
                let rhs = mp
                    .mul(*pr)
                    .and_then(|x| mn.mul(*nr).and_then(|y| x.add(y)))
                    .map_err(|_| ())?;
                if rhs.n.abs() > FMCAP || rhs.d > FMCAP {
                    return Err(());
                }
                let mut w: Vec<Rat> = Vec::with_capacity(n);
                for i in 0..n {
                    let val = mp
                        .mul(pw[i])
                        .and_then(|x| mn.mul(nw[i]).and_then(|y| x.add(y)))
                        .map_err(|_| ())?;
                    w.push(val);
                }
                new.push((c, rhs, w));
                if new.len() > 2048 {
                    return Err(());
                }
            }
        }
        cur = new;
    }
    for (c, r, w) in cur {
        if c.is_empty() && r.sign() < 0 {
            return Ok(Some(w));
        }
    }
    Ok(None)
}

fn cert_form_row(
    f: &Form,
    err: &mut Vec<(String, Option<i128>, Option<i128>)>,
) -> (BTreeMap<String, i128>, i128) {
    let mut coeffs = f.c.clone();
    if f.e != (Some(0), Some(0)) {
        let eid = format!("e{}", err.len());
        err.push((eid.clone(), f.e.0, f.e.1));
        *coeffs.entry(eid).or_insert(0) += 1;
    }
    (coeffs, -f.k)
}

fn cert_rename(
    at: &str,
    cs: &Cs,
    eps_ids: &HashSet<String>,
    eps_map: &mut HashMap<String, usize>,
    op_map: &mut HashMap<String, usize>,
) -> String {
    if eps_ids.contains(at) {
        let n = eps_map.len();
        return format!("e{}", *eps_map.entry(at.to_string()).or_insert(n));
    }
    if let Some((vn, ver)) = cs.opaque_of.get(at) {
        return format!("{vn}${ver}");
    }
    if let Some(rest) = at.strip_prefix('o') {
        if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) {
            let n = op_map.len();
            return format!("o${}", *op_map.entry(at.to_string()).or_insert(n));
        }
    }
    if let Some(rest) = at.strip_prefix("p:") {
        return format!("old:{rest}");
    }
    if let Some(rest) = at.strip_prefix("b:") {
        return rest.to_string();
    }
    at.to_string()
}

fn cert_ren_row(
    row: &(BTreeMap<String, i128>, i128),
    cs: &Cs,
    eps_ids: &HashSet<String>,
    eps_map: &mut HashMap<String, usize>,
    op_map: &mut HashMap<String, usize>,
) -> (BTreeMap<String, i128>, i128) {
    let mut out = BTreeMap::new();
    for (a, v) in &row.0 {
        out.insert(cert_rename(a, cs, eps_ids, eps_map, op_map), *v);
    }
    (out, row.1)
}

fn cert_entry(
    goal_form: &Form,
    cons: &[(Form, String)],
    cs: &Cs,
    fin_extra: &HashMap<String, Option<FinSet>>,
) -> Option<CertEntry> {
    let site = cert_cur_site()?;
    let mut err: Vec<(String, Option<i128>, Option<i128>)> = Vec::new();
    let mut hyp_forms: Vec<(String, (BTreeMap<String, i128>, i128))> = Vec::new();
    for (f, origin) in cons {
        hyp_forms.push((origin.clone(), cert_form_row(f, &mut err)));
    }
    let grow = cert_form_row(goal_form, &mut err);
    let mut vars_set: BTreeSet<String> = BTreeSet::new();
    for a in grow.0.keys() {
        vars_set.insert(a.clone());
    }
    for (_, (c, _)) in &hyp_forms {
        for a in c.keys() {
            vars_set.insert(a.clone());
        }
    }
    let eps_ids: HashSet<String> = err.iter().map(|(e, _, _)| e.clone()).collect();
    let mut rows: Vec<(String, BTreeMap<String, i128>, i128)> = hyp_forms
        .iter()
        .map(|(o, (c, r))| (o.clone(), c.clone(), *r))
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
        let fs = match cert_finset_of(at, cs, fin_extra) {
            Some(v) if !v.is_empty() => v,
            _ => continue,
        };
        let mut vals: Vec<i128> = Vec::new();
        let mut okv = true;
        for v in &fs {
            match v {
                FinVal::Bool(b) => vals.push(if *b { 1 } else { 0 }),
                FinVal::Int(x) => vals.push(*x),
                _ => {
                    okv = false;
                    break;
                }
            }
        }
        if !okv || vals.is_empty() {
            continue;
        }
        let mx = *vals.iter().max().unwrap();
        let mn = *vals.iter().min().unwrap();
        let mut c1 = BTreeMap::new();
        c1.insert(at.clone(), 1);
        rows.push((format!("fin:{at}"), c1, mx));
        let mut c2 = BTreeMap::new();
        c2.insert(at.clone(), -1);
        rows.push((format!("fin:{at}"), c2, -mn));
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
            rows.push((format!("eps:{eid}"), c, -*lo));
        }
    }
    let mut seen: HashSet<(Vec<(String, i128)>, i128)> = HashSet::new();
    let mut hyp_rows: Vec<(String, BTreeMap<String, i128>, i128)> = Vec::new();
    for (origin, c, r) in rows {
        let (cc, rr) = cert_canon(&c, r);
        let key: Vec<(String, i128)> =
            cc.iter().map(|(a, v)| (a.clone(), *v)).collect();
        if !seen.insert((key, rr)) {
            continue;
        }
        hyp_rows.push((origin, cc, rr));
    }
    let goal_row = cert_canon(&grow.0, grow.1);
    let mut fm_rows: Vec<(BTreeMap<String, Rat>, Rat)> = hyp_rows
        .iter()
        .map(|(_, c, r)| {
            (
                c.iter()
                    .map(|(a, v)| (a.clone(), Rat::from_int(*v)))
                    .collect(),
                Rat::from_int(*r),
            )
        })
        .collect();
    fm_rows.push((
        goal_row
            .0
            .iter()
            .map(|(a, v)| (a.clone(), Rat::from_int(*v)))
            .collect(),
        Rat::from_int(goal_row.1),
    ));
    let w = match cert_tracked_fm(fm_rows, &vars_set) {
        Ok(Some(w)) => w,
        Ok(None) => return None,
        Err(()) => {
            cert_set_overflow(site.line, site.col);
            return None;
        }
    };
    let mut order_w: Vec<Rat> = Vec::with_capacity(w.len());
    order_w.push(w[w.len() - 1]);
    order_w.extend_from_slice(&w[..w.len() - 1]);
    let mut lcm: i128 = 1;
    for x in &order_w {
        lcm = match lcm.checked_mul(x.d / gcd128(lcm, x.d)) {
            Some(v) => v,
            None => {
                cert_set_overflow(site.line, site.col);
                return None;
            }
        };
    }
    let mut ints: Vec<i128> = Vec::new();
    for x in &order_w {
        match x.mul(Rat::from_int(lcm)) {
            Ok(r) => ints.push(r.n),
            Err(_) => {
                cert_set_overflow(site.line, site.col);
                return None;
            }
        }
    }
    let mut g: i128 = 0;
    for v in &ints {
        g = gcd128(g, v.abs());
    }
    if g > 1 {
        for v in ints.iter_mut() {
            *v /= g;
        }
    }
    if ints[0] <= 0 || ints.iter().any(|v| *v < 0) {
        return None;
    }
    let mut eps_map: HashMap<String, usize> = HashMap::new();
    let mut op_map: HashMap<String, usize> = HashMap::new();
    let goal_r = cert_ren_row(&goal_row, cs, &eps_ids, &mut eps_map, &mut op_map);
    let mut hyps_r: Vec<(String, (BTreeMap<String, i128>, i128))> = Vec::new();
    for (origin, c, r) in &hyp_rows {
        let mut o2 = origin.clone();
        for pre in ["interval:", "fin:", "eps:"] {
            if let Some(rest) = o2.strip_prefix(pre) {
                let rn = cert_rename(rest, cs, &eps_ids, &mut eps_map, &mut op_map);
                o2 = format!("{pre}{rn}");
                break;
            }
        }
        hyps_r.push((
            o2,
            cert_ren_row(&(c.clone(), *r), cs, &eps_ids, &mut eps_map, &mut op_map),
        ));
    }
    // comprobación de cotas i128 (espejo de la suma del verificador)
    let mut accs: HashMap<String, i128> = HashMap::new();
    let mut acc_r: i128 = 0;
    let mut bad = false;
    let mut seq: Vec<&(BTreeMap<String, i128>, i128)> = Vec::new();
    seq.push(&goal_r);
    for (_, r) in &hyps_r {
        seq.push(r);
    }
    'outer: for (idx, (c, r)) in seq.iter().enumerate() {
        let wgt = ints[idx];
        for (a, v) in c.iter() {
            let p = match wgt.checked_mul(*v) {
                Some(x) => x,
                None => {
                    bad = true;
                    break 'outer;
                }
            };
            let acc = accs.entry(a.clone()).or_insert(0);
            *acc = match acc.checked_add(p) {
                Some(x) => x,
                None => {
                    bad = true;
                    break 'outer;
                }
            };
        }
        let pr = match wgt.checked_mul(*r) {
            Some(x) => x,
            None => {
                bad = true;
                break 'outer;
            }
        };
        acc_r = match acc_r.checked_add(pr) {
            Some(x) => x,
            None => {
                bad = true;
                break 'outer;
            }
        };
    }
    if bad {
        cert_set_overflow(site.line, site.col);
        return None;
    }
    Some(CertEntry {
        site: (site.kind.clone(), site.name.clone(), site.line, site.col),
        ctx: site.ctx.clone(),
        path: site.path.clone(),
        goal: goal_r,
        hyps: hyps_r,
        weights: ints,
    })
}

fn cert_hook(
    goal: &Form,
    cons: &[(Form, String)],
    cs: &Cs,
    fin_extra: &HashMap<String, Option<FinSet>>,
) {
    if !cert_sites_nonempty() {
        return;
    }
    if let Some(e) = cert_entry(goal, cons, cs, fin_extra) {
        cert_add_entry(e);
    }
}

fn cert_neg_form(x: &Form) -> Option<Form> {
    fscale(x, -1).ok().map(|y| form_plus(y, 1))
}

/// Emite las entradas Farkas de una hoja decidida por conjuntos
/// finitos (sin FM en el demostrador original).
fn cert_fin_cmp(
    fa: Option<Form>,
    fb: Option<Form>,
    op: &str,
    t: bool,
    cmap: &Cmap,
    cs: &Cs,
) {
    let (fa, fb) = match (fa, fb) {
        (Some(a), Some(b)) => (a, b),
        _ => return,
    };
    if !cert_sites_nonempty() {
        return;
    }
    let mut fin_extra: HashMap<String, Option<FinSet>> = HashMap::new();
    for at in fa.c.keys().chain(fb.c.keys()) {
        if at == "result" {
            fin_extra.insert(at.clone(), cmap.result_fin.clone());
        }
    }
    let d = match fsub(&fa, &fb) {
        Ok(x) => x,
        Err(_) => return,
    };
    let nd = match fscale(&d, -1) {
        Ok(x) => x,
        Err(_) => return,
    };
    // (es_refutación, forma)
    let mut goals: Vec<(bool, Option<Form>)> = Vec::new();
    match op {
        "<=" => goals.push((false, if t { cert_neg_form(&d) } else { Some(d.clone()) })),
        "<" => {
            let d1 = form_plus(d.clone(), 1);
            goals.push((false, if t { cert_neg_form(&d1) } else { Some(d1) }));
        }
        ">=" => goals.push((false, if t { cert_neg_form(&nd) } else { Some(nd.clone()) })),
        ">" => {
            let e1 = form_plus(nd.clone(), 1);
            goals.push((false, if t { cert_neg_form(&e1) } else { Some(e1) }));
        }
        "==" => {
            if t {
                goals.push((false, cert_neg_form(&d)));
                goals.push((false, cert_neg_form(&nd)));
            } else {
                goals.push((true, Some(d.clone())));
                goals.push((true, Some(nd.clone())));
            }
        }
        "<>" => {
            if t {
                goals.push((true, Some(d.clone())));
                goals.push((true, Some(nd.clone())));
            } else {
                goals.push((false, cert_neg_form(&d)));
                goals.push((false, cert_neg_form(&nd)));
            }
        }
        _ => return,
    }
    for (is_ref, g) in goals {
        if let Some(gf) = g {
            if let Some(e) = cert_entry(&gf, &cmap.cons, cs, &fin_extra) {
                cert_add_entry(e);
                if is_ref {
                    break;
                }
            }
        }
    }
}

fn cert_atom_form(at: String) -> Form {
    let mut c = BTreeMap::new();
    c.insert(at, 1);
    Form { c, k: 0, e: (Some(0), Some(0)) }
}

fn cert_bool_form(node: &Node, cmap: &Cmap, cs: &mut Cs, ctx: &Ctx) -> Option<Form> {
    match &node.kind {
        Kind::Lit(Lit::Bool(b)) => fconst(if *b { 1 } else { 0 }).ok(),
        Kind::Lit(Lit::Int(v)) => fconst(*v as i128).ok(),
        Kind::Lit(_) => None,
        Kind::Var(nm) => {
            if nm == "result" {
                if let Some(f) = &cmap.result_f {
                    return Some(f.clone());
                }
                return Some(cert_atom_form("result".to_string()));
            }
            if let Some(f) = cmap.params_f.get(nm) {
                return Some(f.clone());
            }
            if let Some(f) = cmap.params_bf.get(nm) {
                return Some(f.clone());
            }
            Some(cert_atom_form(format!("b:{nm}")))
        }
        Kind::Old(nm) => {
            if let Some(f) = cmap.old_f.get(nm) {
                return Some(f.clone());
            }
            Some(cert_atom_form(format!("b:old:{nm}")))
        }
        Kind::Un { a } => {
            let f = cert_bool_form(a, cmap, cs, ctx)?;
            fconst(1).ok().and_then(|one| fsub(&one, &f).ok())
        }
        Kind::Neg { a } => {
            let f = cert_bool_form(a, cmap, cs, ctx)?;
            fscale(&f, -1).ok()
        }
        _ => Some(contract_int_form(node, cmap, cs, ctx)),
    }
}

fn cert_bool_expr_form(arg: &Node, cs: &mut Cs, env: Env2<'_>, ctx: &Ctx) -> Option<Form> {
    match &arg.kind {
        Kind::Lit(Lit::Bool(b)) => fconst(if *b { 1 } else { 0 }).ok(),
        Kind::Lit(Lit::Int(v)) => fconst(*v as i128).ok(),
        Kind::Lit(_) => None,
        Kind::Var(nm) => {
            if let Some(f) = cs.forms.get(nm) {
                return Some(f.clone());
            }
            Some(cert_atom_form(format!("b:{nm}")))
        }
        Kind::Un { a } => {
            let f = cert_bool_expr_form(a, cs, env, ctx)?;
            fconst(1).ok().and_then(|one| fsub(&one, &f).ok())
        }
        Kind::Neg { a } => {
            let f = cert_bool_expr_form(a, cs, env, ctx)?;
            fscale(&f, -1).ok()
        }
        _ => Some(int_form(arg, cs, env, ctx)),
    }
}

fn cert_aux_cmap(cs: &Cs) -> Cmap {
    Cmap {
        params_f: cs.forms.clone(),
        params_fin: cs.fin.clone(),
        params_bf: HashMap::new(),
        old_f: HashMap::new(),
        old_fin: cs.entry_fin.clone(),
        result_f: None,
        result_fin: None,
        len_iv: cs.len_entry.clone(),
        len_form: len_form_map(cs),
        result_len: (Some(0), None),
        cons: cs.cons.clone(),
    }
}

fn cert_aux_push(node: &Node, cs: &Cs) {
    let nm = match &node.kind {
        Kind::Bin { a, .. } => match &a.kind {
            Kind::Var(v) => v.clone(),
            _ => "-".to_string(),
        },
        Kind::In { a, .. } => match &a.kind {
            Kind::Var(v) => v.clone(),
            _ => "-".to_string(),
        },
        _ => "-".to_string(),
    };
    cert_site_push("finproof", &nm, node.line as i64, node.col as i64, &cs.path);
}

fn cert_aux_cmp(fa: &Form, fb: &Form, op: &str, t: bool, node: &Node, cs: &Cs, ctx: &Ctx) {
    let _ = ctx;
    if cert_sites_nonempty() {
        return;
    }
    cert_aux_push(node, cs);
    let cmap = cert_aux_cmap(cs);
    cert_fin_cmp(Some(fa.clone()), Some(fb.clone()), op, t, &cmap, cs);
    cert_site_pop();
}

fn cert_aux_in(
    f: &Form,
    clo: &Form,
    chi: &Form,
    t1: Option<bool>,
    t2: Option<bool>,
    node: &Node,
    cs: &Cs,
    ctx: &Ctx,
) {
    let _ = ctx;
    if cert_sites_nonempty() {
        return;
    }
    cert_aux_push(node, cs);
    let cmap = cert_aux_cmap(cs);
    if let Some(a) = t1 {
        cert_fin_cmp(Some(f.clone()), Some(clo.clone()), ">=", a, &cmap, cs);
    }
    if let Some(b) = t2 {
        cert_fin_cmp(Some(f.clone()), Some(chi.clone()), "<=", b, &cmap, cs);
    }
    cert_site_pop();
}

fn cert_row_text(row: &(BTreeMap<String, i128>, i128)) -> String {
    let (c, r) = row;
    if c.is_empty() {
        return format!("0 <= {r}");
    }
    let terms: Vec<String> =
        c.iter().map(|(a, v)| format!("{v}*{a}")).collect();
    format!("{} <= {}", terms.join(" "), r)
}

pub fn cert_build(src: &[u8], target: Option<&[u8]>) -> Result<String, (i64, i64)> {
    if let Some(ov) = cert_overflow() {
        return Err(ov);
    }
    let all: Vec<CertEntry> = CERT.with(|c| c.borrow().entries.clone());
    let mut seen: HashSet<String> = HashSet::new();
    let mut uniq: Vec<CertEntry> = Vec::new();
    for e in all {
        let mut k = format!(
            "{:?}|{}|{}|{}",
            e.site,
            e.ctx,
            e.path.join("\u{1}"),
            cert_row_text(&e.goal)
        );
        for (o, r) in &e.hyps {
            k.push_str(&format!("|{} {}", o, cert_row_text(r)));
        }
        k.push_str(&format!("|ws{:?}", e.weights));
        if seen.insert(k) {
            uniq.push(e);
        }
    }
    let mut groups: BTreeMap<(i64, i64, String, String), Vec<usize>> = BTreeMap::new();
    for (i, e) in uniq.iter().enumerate() {
        groups
            .entry((e.site.2, e.site.3, e.site.0.clone(), e.site.1.clone()))
            .or_default()
            .push(i);
    }
    let tgt = match target {
        Some(b) => tino_syntax::sha256::sha256_hex(b),
        None => "none".to_string(),
    };
    let modules: Option<Vec<String>> =
        CERT.with(|c| c.borrow().modules.clone());
    let mut lines: Vec<String> = vec![
        if modules.is_some() {
            "TINO-CERT-2".to_string()
        } else {
            "TINO-CERT-1".to_string()
        },
        format!("source-sha256 {}", tino_syntax::sha256::sha256_hex(src)),
        format!("target-sha256 {tgt}"),
    ];
    if let Some(mods) = &modules {
        lines.push(format!("modules {}", mods.len()));
        for (i, h) in mods.iter().enumerate() {
            lines.push(format!("module {} {h}", i + 1));
        }
    }
    lines.push(format!("entries {}", uniq.len()));
    let mut n = 0usize;
    for ((ln, col, kind, name), idxs) in &groups {
        for i in idxs {
            let e = &uniq[*i];
            lines.push(format!("entry e{n}"));
            n += 1;
            lines.push(format!("site {kind} {name} {ln}:{col}"));
            let mut p = format!("path {}", e.ctx);
            for d in &e.path {
                p.push(' ');
                p.push_str(d);
            }
            lines.push(p);
            lines.push(format!("goal {}", cert_row_text(&e.goal)));
            for (o, r) in &e.hyps {
                lines.push(format!("hyp {o} {}", cert_row_text(r)));
            }
            lines.push(format!(
                "weights {}",
                e.weights
                    .iter()
                    .map(|w| w.to_string())
                    .collect::<Vec<_>>()
                    .join(" ")
            ));
        }
    }
    lines.push("end".to_string());
    Ok(lines.join("\n") + "\n")
}

/// True: E<=0 demostrado. False: refutado. None: desconocido.
pub fn prove_le(e_form: &Form, cons: &[(Form, String)], cs: &Cs) -> Option<bool> {
    let plain: Vec<Form> = cons.iter().map(|(f, _)| f.clone()).collect();
    let fin_extra: HashMap<String, Option<FinSet>> = HashMap::new();
    let work = || -> CpRes<Option<bool>> {
        let neg_e = form_plus(fscale(e_form, -1)?, 1);
        let mut c1: Vec<Form> = plain.clone();
        c1.push(neg_e.clone());
        if !feasible(&c1, Some(cs))? {
            cert_hook(&neg_e, cons, cs, &fin_extra);
            return Ok(Some(true));
        }
        let mut c2: Vec<Form> = plain.clone();
        c2.push(e_form.clone());
        if !feasible(&c2, Some(cs))? {
            cert_hook(e_form, cons, cs, &fin_extra);
            return Ok(Some(false));
        }
        Ok(None)
    };
    match work() {
        Ok(v) => v,
        Err(_) => None,
    }
}

pub fn prove_cmp(
    fa: &Form,
    fb: &Form,
    op: &str,
    cons: &[(Form, String)],
    cs: &Cs,
) -> Option<bool> {
    let d = match fsub(fa, fb) {
        Ok(d) => d,
        Err(_) => return None,
    };
    match op {
        "<=" => prove_le(&d, cons, cs),
        "<" => prove_le(&form_plus(d, 1), cons, cs),
        ">=" => match fscale(&d, -1) {
            Ok(nd) => prove_le(&nd, cons, cs),
            Err(_) => None,
        },
        ">" => match fscale(&d, -1) {
            Ok(nd) => prove_le(&form_plus(nd, 1), cons, cs),
            Err(_) => None,
        },
        "==" | "<>" => {
            let a = prove_le(&d, cons, cs);
            let nd = match fscale(&d, -1) {
                Ok(f) => f,
                Err(_) => return None,
            };
            let b = prove_le(&nd, cons, cs);
            let r = if a == Some(true) && b == Some(true) {
                Some(true)
            } else if a == Some(false) || b == Some(false) {
                Some(false)
            } else {
                None
            };
            match (op, r) {
                ("<>", Some(x)) => Some(!x),
                _ => r,
            }
        }
        _ => None,
    }
}

fn and3(a: Option<bool>, b: Option<bool>) -> Option<bool> {
    if a == Some(false) || b == Some(false) {
        Some(false)
    } else if a == Some(true) && b == Some(true) {
        Some(true)
    } else {
        None
    }
}
fn or3(a: Option<bool>, b: Option<bool>) -> Option<bool> {
    if a == Some(true) || b == Some(true) {
        Some(true)
    } else if a == Some(false) && b == Some(false) {
        Some(false)
    } else {
        None
    }
}
fn flip3(a: Option<bool>) -> Option<bool> {
    a.map(|x| !x)
}
fn finset_eq_trit(fa: &FinSet, fb: &FinSet, op: &str) -> Option<bool> {
    let (mut has_t, mut has_f) = (false, false);
    for x in fa {
        for y in fb {
            if x.py_eq(y) {
                has_t = true;
            } else {
                has_f = true;
            }
        }
    }
    let r = if has_t && !has_f {
        Some(true)
    } else if has_f && !has_t {
        Some(false)
    } else {
        None
    };
    match (op, r) {
        ("<>", Some(x)) => Some(!x),
        _ => r,
    }
}

// ------------------------------------------------------------ conjuntos en el cuerpo

pub fn finset_body(node: &Node, cs: &mut Cs, env: Env2<'_>, ctx: &Ctx) -> Option<FinSet> {
    match &node.kind {
        Kind::Lit(l) => Some(vec![FinVal::from_lit(l)]),
        Kind::Var(nm) => {
            if let Some(v) = cs.fin.get(nm) {
                return v.clone();
            }
            finset_type(node_ty(node).as_ref(), ctx)
        }
        Kind::Un { a } => {
            let s = finset_body(a, cs, env, ctx)?;
            let mut out = Vec::new();
            for x in &s {
                if let FinVal::Bool(b) = x {
                    out.push(FinVal::Bool(!b));
                }
            }
            Some(fs_dedup(out))
        }
        Kind::Bin { op, a, b } if op == "and" || op == "or" => {
            let sa = finset_body(a, cs, env, ctx)?;
            let sb = finset_body(b, cs, env, ctx)?;
            let mut out = Vec::new();
            for x in &sa {
                for y in &sb {
                    if let (FinVal::Bool(p), FinVal::Bool(q)) = (x, y) {
                        out.push(FinVal::Bool(if op == "and" {
                            *p && *q
                        } else {
                            *p || *q
                        }));
                    }
                }
            }
            Some(fs_dedup(out))
        }
        Kind::Bin { op, .. } if is_cmp_op(op) => {
            match bool_body(node, cs, env, ctx) {
                Some(true) => Some(vec![FinVal::Bool(true)]),
                Some(false) => Some(vec![FinVal::Bool(false)]),
                None => Some(vec![FinVal::Bool(true), FinVal::Bool(false)]),
            }
        }
        Kind::In { .. } => match bool_body(node, cs, env, ctx) {
            Some(true) => Some(vec![FinVal::Bool(true)]),
            Some(false) => Some(vec![FinVal::Bool(false)]),
            None => Some(vec![FinVal::Bool(true), FinVal::Bool(false)]),
        },
        _ => finset_type(node_ty(node).as_ref(), ctx),
    }
}

pub fn bool_body(node: &Node, cs: &mut Cs, env: Env2<'_>, ctx: &Ctx) -> Option<bool> {
    let cons = cs.cons.clone();
    match &node.kind {
        Kind::Lit(Lit::Bool(b)) => Some(*b),
        Kind::Lit(_) => None,
        Kind::Var(nm) => {
            if let Some(v) = cs.fin.get(nm) {
                return trit_of_set(v.as_ref());
            }
            trit_of_set(finset_type(node_ty(node).as_ref(), ctx).as_ref())
        }
        Kind::Un { a } => flip3(bool_body(a, cs, env, ctx)),
        Kind::Bin { op, a, b } if op == "and" => {
            and3(bool_body(a, cs, env, ctx), bool_body(b, cs, env, ctx))
        }
        Kind::Bin { op, a, b } if op == "or" => {
            or3(bool_body(a, cs, env, ctx), bool_body(b, cs, env, ctx))
        }
        Kind::Bin { op, a, b } if is_cmp_op(op) => {
            let ca = cat(node_ty(a).as_ref(), ctx);
            let cb = cat(node_ty(b).as_ref(), ctx);
            if ca == "int" && cb == "int" {
                let fa = int_form(a, cs, env, ctx);
                let fb = int_form(b, cs, env, ctx);
                let t = prove_cmp(&fa, &fb, op, &cons, cs);
                if let Some(tv) = t {
                    cert_aux_cmp(&fa, &fb, op, tv, node, cs, ctx);
                }
                return t;
            }
            if op == "==" || op == "<>" {
                let fa = finset_body(a, cs, env, ctx)?;
                let fb = finset_body(b, cs, env, ctx)?;
                return finset_eq_trit(&fa, &fb, op);
            }
            None
        }
        Kind::In { a, ty } => {
            if let Ty::Range { lo, hi, closed } = resolve(ty, ctx.aliases) {
                let hiv = if closed { hi as i128 } else { hi as i128 - 1 };
                let f = int_form(a, cs, env, ctx);
                let clo = match fconst(lo as i128) {
                    Ok(f) => f,
                    Err(_) => return None,
                };
                let chi = match fconst(hiv) {
                    Ok(f) => f,
                    Err(_) => return None,
                };
                let t1 = prove_cmp(&f, &clo, ">=", &cons, cs);
                let t2 = prove_cmp(&f, &chi, "<=", &cons, cs);
                let t = and3(t1, t2);
                if t.is_some() {
                    cert_aux_in(&f, &clo, &chi, t1, t2, node, cs, ctx);
                }
                return t;
            }
            None
        }
        _ => trit_of_set(finset_type(node_ty(node).as_ref(), ctx).as_ref()),
    }
}

// ------------------------------------------------------------ evaluación de contratos

pub struct Cmap {
    pub params_f: HashMap<String, Form>,
    pub params_fin: HashMap<String, Option<FinSet>>,
    pub params_bf: HashMap<String, Form>,
    pub old_f: HashMap<String, Form>,
    pub old_fin: HashMap<String, Option<FinSet>>,
    pub result_f: Option<Form>,
    pub result_fin: Option<FinSet>,
    pub len_iv: HashMap<String, Iv>,
    pub len_form: HashMap<String, Form>,
    pub result_len: Iv,
    pub cons: Vec<(Form, String)>,
}

pub fn contract_int_form(node: &Node, cmap: &Cmap, cs: &mut Cs, ctx: &Ctx) -> Form {
    match contract_int_form_inner(node, cmap, cs, ctx) {
        Ok(f) => f,
        Err(CpErr::Sat) => opaque(cs, (None, None)),
        Err(CpErr::Cap) => unreachable!(),
    }
}
fn contract_int_form_inner(
    node: &Node,
    cmap: &Cmap,
    cs: &mut Cs,
    ctx: &Ctx,
) -> CpRes<Form> {
    match &node.kind {
        Kind::Lit(Lit::Int(v)) => fconst(*v as i128),
        Kind::Lit(_) => Ok(opaque(cs, (None, None))),
        Kind::Var(nm) => {
            if nm == "result" {
                return Ok(match &cmap.result_f {
                    Some(f) => f.clone(),
                    None => opaque(cs, (None, None)),
                });
            }
            Ok(match cmap.params_f.get(nm) {
                Some(f) => f.clone(),
                None => opaque(cs, (None, None)),
            })
        }
        Kind::Old(nm) => Ok(match cmap.old_f.get(nm) {
            Some(f) => f.clone(),
            None => opaque(cs, (None, None)),
        }),
        Kind::Neg { a } => {
            let f = contract_int_form_inner(a, cmap, cs, ctx)?;
            fscale(&f, -1)
        }
        Kind::Field { a: obj, name } if name == "len" => {
            let nm: Option<String> = match &obj.kind {
                Kind::Var(n) if n != "result" => Some(n.clone()),
                Kind::Old(n) => Some(n.clone()),
                _ => None,
            };
            if let Some(nm) = &nm {
                if let Some(f) = cmap.len_form.get(nm) {
                    return Ok(f.clone());
                }
            }
            let iv = contract_len(obj, cmap);
            Ok(opaque(cs, iv))
        }
        Kind::Bin { op, a, b } if op == "+" || op == "-" || op == "*" => {
            let lf = contract_int_form_inner(a, cmap, cs, ctx)?;
            let rf = contract_int_form_inner(b, cmap, cs, ctx)?;
            match op.as_str() {
                "+" => fadd(&lf, &rf),
                "-" => fsub(&lf, &rf),
                _ => {
                    if lf.c.is_empty() {
                        fscale(&rf, lf.k)
                    } else if rf.c.is_empty() {
                        fscale(&lf, rf.k)
                    } else {
                        let iv = iv_mul(
                            form_interval(&lf, cs),
                            form_interval(&rf, cs),
                        );
                        Ok(opaque(cs, iv))
                    }
                }
            }
        }
        _ => Ok(opaque(cs, (None, None))),
    }
}

fn contract_len(obj: &Node, cmap: &Cmap) -> Iv {
    match &obj.kind {
        Kind::Var(nm) => {
            if nm == "result" {
                cmap.result_len
            } else {
                cmap.len_iv.get(nm).copied().unwrap_or((Some(0), None))
            }
        }
        Kind::Old(nm) => cmap.len_iv.get(nm).copied().unwrap_or((Some(0), None)),
        _ => (Some(0), None),
    }
}

pub fn contract_finset(
    node: &Node,
    cmap: &Cmap,
    cs: &mut Cs,
    ctx: &Ctx,
) -> Option<FinSet> {
    match &node.kind {
        Kind::Lit(l) => Some(vec![FinVal::from_lit(l)]),
        Kind::Var(nm) => {
            if nm == "result" {
                return cmap.result_fin.clone();
            }
            if let Some(v) = cmap.params_fin.get(nm) {
                return v.clone();
            }
            if let Some(ty) = node_ty(node) {
                if let Ty::Name(n, _, _) = resolve(&ty, ctx.aliases) {
                    return Some(vec![FinVal::Atom(n)]);
                }
            }
            None
        }
        Kind::Old(nm) => cmap.old_fin.get(nm).cloned().flatten(),
        Kind::Bin { .. } | Kind::Un { .. } | Kind::In { .. } => {
            match contract_bool(node, cmap, cs, ctx) {
                Some(true) => Some(vec![FinVal::Bool(true)]),
                Some(false) => Some(vec![FinVal::Bool(false)]),
                None => Some(vec![FinVal::Bool(true), FinVal::Bool(false)]),
            }
        }
        _ => None,
    }
}

pub fn contract_bool(
    node: &Node,
    cmap: &Cmap,
    cs: &mut Cs,
    ctx: &Ctx,
) -> Option<bool> {
    match &node.kind {
        Kind::Lit(Lit::Bool(b)) => Some(*b),
        Kind::Lit(_) => None,
        Kind::Var(nm) => {
            if nm == "result" {
                let t = trit_of_set(cmap.result_fin.as_ref());
                if let Some(tv) = t {
                    cert_fin_cmp(
                        cert_bool_form(node, cmap, cs, ctx),
                        fconst(1).ok(),
                        "==",
                        tv,
                        cmap,
                        cs,
                    );
                }
                return t;
            }
            if let Some(v) = cmap.params_fin.get(nm) {
                let t = trit_of_set(v.as_ref());
                if let Some(tv) = t {
                    cert_fin_cmp(
                        cert_bool_form(node, cmap, cs, ctx),
                        fconst(1).ok(),
                        "==",
                        tv,
                        cmap,
                        cs,
                    );
                }
                return t;
            }
            trit_of_set(contract_finset(node, cmap, cs, ctx).as_ref())
        }
        Kind::Old(nm) => {
            let t = trit_of_set(cmap.old_fin.get(nm).cloned().flatten().as_ref());
            if let Some(tv) = t {
                cert_fin_cmp(
                    cert_bool_form(node, cmap, cs, ctx),
                    fconst(1).ok(),
                    "==",
                    tv,
                    cmap,
                    cs,
                );
            }
            t
        }
        Kind::Un { a } => flip3(contract_bool(a, cmap, cs, ctx)),
        Kind::Bin { op, a, b } if op == "and" => and3(
            contract_bool(a, cmap, cs, ctx),
            contract_bool(b, cmap, cs, ctx),
        ),
        Kind::Bin { op, a, b } if op == "or" => or3(
            contract_bool(a, cmap, cs, ctx),
            contract_bool(b, cmap, cs, ctx),
        ),
        Kind::Bin { op, a, b } if is_cmp_op(op) => {
            let ca = cat(node_ty(a).as_ref(), ctx);
            let cb = cat(node_ty(b).as_ref(), ctx);
            if ca == "int" && cb == "int" {
                let fa = contract_int_form(a, cmap, cs, ctx);
                let fb = contract_int_form(b, cmap, cs, ctx);
                return prove_cmp(&fa, &fb, op, &cmap.cons, cs);
            }
            if op == "==" || op == "<>" {
                let fa = contract_finset(a, cmap, cs, ctx)?;
                let fb = contract_finset(b, cmap, cs, ctx)?;
                let r = finset_eq_trit(&fa, &fb, op);
                if let Some(rv) = r {
                    cert_fin_cmp(
                        cert_bool_form(a, cmap, cs, ctx),
                        cert_bool_form(b, cmap, cs, ctx),
                        op,
                        rv,
                        cmap,
                        cs,
                    );
                }
                return r;
            }
            None
        }
        Kind::In { a, ty } => {
            if let Ty::Range { lo, hi, closed } = resolve(ty, ctx.aliases) {
                let hiv = if closed { hi as i128 } else { hi as i128 - 1 };
                let f = contract_int_form(a, cmap, cs, ctx);
                let clo = match fconst(lo as i128) {
                    Ok(f) => f,
                    Err(_) => return None,
                };
                let chi = match fconst(hiv) {
                    Ok(f) => f,
                    Err(_) => return None,
                };
                let t1 = prove_cmp(&f, &clo, ">=", &cmap.cons, cs);
                let t2 = prove_cmp(&f, &chi, "<=", &cmap.cons, cs);
                return and3(t1, t2);
            }
            None
        }
        _ => trit_of_set(contract_finset(node, cmap, cs, ctx).as_ref()),
    }
}

/// True: todas demostradas. False: alguna refutada. None: desconocido.
pub fn prove_clauses(
    clauses: &[Node],
    cmap: &Cmap,
    cs: &mut Cs,
    ctx: &Ctx,
) -> Option<bool> {
    let mut status = Some(true);
    for cl in clauses {
        let t = contract_bool(cl, cmap, cs, ctx);
        if t == Some(false) {
            return Some(false);
        }
        if t.is_none() {
            status = None;
        }
    }
    status
}

// ------------------------------------------------------------ restricciones y refinamiento

/// Restricciones (formas <= 0) de los átomos de un predicado.
pub fn extract_cons<F: FnMut(&Node) -> Option<Form>>(
    node: &Node,
    form_func: &mut F,
    ctx: &Ctx,
    pol: bool,
) -> Vec<Form> {
    let mut out = Vec::new();
    extract_into(node, form_func, ctx, pol, &mut out);
    out
}
fn extract_into<F: FnMut(&Node) -> Option<Form>>(
    node: &Node,
    ff: &mut F,
    ctx: &Ctx,
    pol: bool,
    out: &mut Vec<Form>,
) {
    match &node.kind {
        Kind::Bin { op, a, b } if op == "and" => {
            if pol {
                extract_into(a, ff, ctx, true, out);
                extract_into(b, ff, ctx, true, out);
            }
        }
        Kind::Bin { op, a, b } if op == "or" => {
            if !pol {
                extract_into(a, ff, ctx, false, out);
                extract_into(b, ff, ctx, false, out);
            }
        }
        Kind::Un { a } => extract_into(a, ff, ctx, !pol, out),
        Kind::Bin { op, a, b } if is_cmp_op(op) => {
            let eop = if pol { op.clone() } else { flip_op(op) };
            if eop == "<>" {
                return;
            }
            let fa = match ff(a) {
                Some(f) => f,
                None => return,
            };
            let fb = match ff(b) {
                Some(f) => f,
                None => return,
            };
            let d = match fsub(&fa, &fb) {
                Ok(d) => d,
                Err(_) => return,
            };
            match eop.as_str() {
                "<=" => out.push(d),
                "<" => out.push(form_plus(d, 1)),
                ">=" => match fscale(&d, -1) {
                    Ok(f) => out.push(f),
                    Err(_) => return,
                },
                ">" => match fscale(&d, -1) {
                    Ok(f) => out.push(form_plus(f, 1)),
                    Err(_) => return,
                },
                "==" => {
                    out.push(d.clone());
                    match fscale(&d, -1) {
                        Ok(f) => out.push(f),
                        Err(_) => return,
                    }
                }
                _ => {}
            }
        }
        Kind::In { a, ty } if pol => {
            if let Ty::Range { lo, hi, closed } = resolve(ty, ctx.aliases) {
                let hiv = if closed { hi as i128 } else { hi as i128 - 1 };
                let f = match ff(a) {
                    Some(f) => f,
                    None => return,
                };
                match fscale(&f, -1) {
                    Ok(nf) => out.push(form_plus(nf, lo as i128)),
                    Err(_) => return,
                }
                out.push(form_plus(f, -hiv));
            }
        }
        _ => {}
    }
}

pub fn each_child<'a>(node: &'a Node, f: &mut dyn FnMut(&'a Node)) {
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
            for (k, v) in pairs {
                f(k);
                f(v);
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
        _ => {}
    }
}

pub fn node_mentions(node: &Node, nm: &str) -> bool {
    if let Kind::Var(n) = &node.kind {
        if n == nm {
            return true;
        }
    }
    let mut found = false;
    each_child(node, &mut |c| {
        if !found && node_mentions(c, nm) {
            found = true;
        }
    });
    found
}

/// Refina viv[] con átomos 'variable <cmp> expresión' hasta punto fijo.
pub fn refine_viv(cs: &mut Cs, exprs: &[(&Node, bool)], env: Env2<'_>, ctx: &Ctx) {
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
                        Kind::Var(n) => n.clone(),
                        _ => continue,
                    };
                    if !cs.viv.contains_key(&nm) {
                        continue;
                    }
                    if let Ty::Range { lo, hi, closed } = resolve(ty, ctx.aliases) {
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
                            Kind::Var(n) => n.clone(),
                            _ => continue,
                        };
                        if !cs.viv.contains_key(&nm) {
                            continue;
                        }
                        if node_mentions(other, &nm) {
                            continue;
                        }
                        let oiv = interval_eval(other, cs, env, ctx);
                        let e = if rev { flip_op(op) } else { op.clone() };
                        if e == "<>" {
                            continue;
                        }
                        let new = iv_tighten(cs.viv[&nm], &e, oiv);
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

pub enum BoolConj<'a> {
    VarBool(&'a Node, bool),
    Eq(&'a Node, &'a Node, bool),
}

fn bool_conjuncts<'a>(node: &'a Node, pol: bool, out: &mut Vec<BoolConj<'a>>) {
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
        Kind::Var(_) => out.push(BoolConj::VarBool(node, pol)),
        Kind::Bin { op, a, b } if op == "==" || op == "<>" => {
            let eff = (op == "==") == pol;
            out.push(BoolConj::Eq(a, b, eff));
        }
        _ => {}
    }
}

/// Refina cs.fin con coyunturas Bool/átomos de un predicado.
pub fn refine_fin_from(cs: &mut Cs, expr: &Node, pol: bool, env: Env2<'_>, ctx: &Ctx) {
    let mut items: Vec<BoolConj> = Vec::new();
    bool_conjuncts(expr, pol, &mut items);
    if items.is_empty() {
        return;
    }
    for _ in 0..2 {
        let mut changed = false;
        for item in &items {
            match item {
                BoolConj::VarBool(node, want_true) => {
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
                BoolConj::Eq(a, b, eff) => {
                    for (side, other) in [(a, b), (b, a)] {
                        let nm = match &side.kind {
                            Kind::Var(n) => n.clone(),
                            _ => continue,
                        };
                        let cur = match cs.fin.get(&nm) {
                            Some(Some(s)) => s.clone(),
                            _ => continue,
                        };
                        let ofs = match finset_body(other, cs, env, ctx) {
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

// ------------------------------------------------------------ estado de flujo: altas y fusiones

pub fn set_var(
    env: &mut Scope,
    name: &str,
    expr: &Node,
    expr_ty: &Ty,
    declared_ty: Option<&Ty>,
    subset_yes: bool,
    ctx: &Ctx,
) {
    let view: Env2 = (&env.types, &env.funcs);
    let cs = match env.cs.as_mut() {
        Some(c) => c,
        None => return,
    };
    let cat_v = cat(Some(expr_ty), ctx);
    let dcat = declared_ty.map(|t| cat(Some(t), ctx));
    if cat_v == "int" || dcat.as_deref() == Some("int") {
        let decl_iv = if let Some(dt) = declared_ty {
            interval_type(Some(dt), ctx)
        } else if let Some(iv) = cs.decl_iv.get(name) {
            *iv
        } else {
            interval_type(Some(&widen(expr_ty, ctx.aliases)), ctx)
        };
        let f = int_form(expr, cs, view, ctx);
        let fi = form_interval(&f, cs);
        let viv = iv_inter(fi, decl_iv);
        if subset_yes {
            cs.forms.insert(name.to_string(), f);
        } else {
            let op = opaque_named(cs, viv, Some(name));
            cs.forms.insert(name.to_string(), op);
        }
        cs.viv.insert(name.to_string(), viv);
        cs.decl_iv.insert(name.to_string(), decl_iv);
        cs.fin.remove(name);
        cs.decl_fin.remove(name);
    } else if FINCATS.contains(&cat_v.as_str())
        || dcat.as_deref().map(|d| FINCATS.contains(&d)).unwrap_or(false)
    {
        let mut fs = finset_body(expr, cs, view, ctx);
        let dfs = if let Some(dt) = declared_ty {
            finset_type(Some(dt), ctx)
        } else if let Some(d) = cs.decl_fin.get(name) {
            d.clone()
        } else {
            finset_type(Some(&widen(expr_ty, ctx.aliases)), ctx)
        };
        if let (Some(f), Some(d)) = (&fs, &dfs) {
            fs = Some(fs_inter(f, d));
        }
        cs.fin.insert(name.to_string(), fs);
        cs.decl_fin.insert(name.to_string(), dfs);
        cs.forms.remove(name);
        cs.viv.remove(name);
        cs.decl_iv.remove(name);
    } else if cat_v == "list"
        || cat_v == "map"
        || cat_v == "text"
        || matches!(dcat.as_deref(), Some("list" | "map" | "text"))
    {
        let li = len_interval(expr, cs);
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

pub fn reset_var(cs: &mut Cs, name: &str) {
    if let Some(iv) = cs.decl_iv.get(name).copied() {
        let op = opaque_named(cs, iv, Some(name));
        cs.forms.insert(name.to_string(), op);
        cs.viv.insert(name.to_string(), iv);
    }
    if let Some(d) = cs.decl_fin.get(name).cloned() {
        cs.fin.insert(name.to_string(), d);
    }
    if cs.lens.contains_key(name) {
        cs.lens.insert(name.to_string(), (Some(0), None));
    }
}

pub fn set_loop_var(cs: &mut Cs, name: &str, elem_ty: &Ty, ctx: &Ctx) {
    let c = cat(Some(elem_ty), ctx);
    if c == "int" {
        let iv = interval_type(Some(elem_ty), ctx);
        let op = opaque_named(cs, iv, Some(name));
        cs.forms.insert(name.to_string(), op);
        cs.viv.insert(name.to_string(), iv);
        cs.decl_iv.insert(name.to_string(), iv);
    } else if FINCATS.contains(&c.as_str()) {
        let fs = finset_type(Some(elem_ty), ctx);
        cs.fin.insert(name.to_string(), fs.clone());
        cs.decl_fin.insert(name.to_string(), fs);
    } else if c == "list" || c == "map" || c == "text" {
        cs.lens.insert(name.to_string(), (Some(0), None));
    }
}

pub fn merge_many(states: Vec<Cs>, pre: &Cs) -> Cs {
    let mut res = pre.clone();
    for s in &states {
        for (at, iv) in &s.atoms {
            res.atoms.insert(at.clone(), *iv);
        }
        res.counter = res.counter.max(s.counter);
        for (k2, v2) in &s.opaque_of {
            res.opaque_of.insert(k2.clone(), v2.clone());
        }
        for (k2, v2) in &s.opaque_ver {
            let e2 = res.opaque_ver.entry(k2.clone()).or_insert(0);
            *e2 = (*e2).max(*v2);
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
            for v in vl.iter().flatten() {
                hull = Some(match hull {
                    None => *v,
                    Some(h) => iv_hull(h, *v),
                });
            }
            let hull = hull
                .unwrap_or_else(|| pre.viv.get(&nm).copied().unwrap_or((None, None)));
            let op = opaque_named(&mut res, hull, Some(&nm));
            res.forms.insert(nm.clone(), op);
            res.viv.insert(nm.clone(), hull);
        }
    }
    if states.len() == 1 {
        res.cons = states[0].cons.clone();
    }
    for nm in pre.fin.keys().cloned().collect::<Vec<_>>() {
        let pre_v = pre.fin.get(&nm).cloned().unwrap_or(None);
        let vals: Vec<Option<FinSet>> = states
            .iter()
            .map(|s| s.fin.get(&nm).cloned().unwrap_or_else(|| pre_v.clone()))
            .collect();
        if vals.iter().any(|v| v.is_none()) {
            res.fin.insert(nm.clone(), None);
        } else {
            let mut u: FinSet = Vec::new();
            for v in vals.iter().flatten() {
                u = fs_union(&u, v);
            }
            res.fin.insert(nm.clone(), Some(u));
        }
    }
    for nm in pre.lens.keys().cloned().collect::<Vec<_>>() {
        let mut hull: Option<Iv> = None;
        for s in &states {
            let v = s.lens.get(&nm).copied().unwrap_or(pre.lens[&nm]);
            hull = Some(match hull {
                None => v,
                Some(h) => iv_hull(h, v),
            });
        }
        if let Some(h) = hull {
            res.lens.insert(nm.clone(), h);
        }
    }
    res
}

pub fn apply_branch(
    cs: &mut Cs,
    cond: &Node,
    pol: bool,
    dec: Option<String>,
    env: Env2<'_>,
    ctx: &Ctx,
) {
    if let Some(d) = dec {
        cs.path.push(d);
    }
    let origin = format!("branch:{}:{}", cond.line, if pol { "T" } else { "F" });
    let add = {
        let mut ff = |e: &Node| Some(int_form(e, cs, env, ctx));
        extract_cons(cond, &mut ff, ctx, pol)
    };
    cs.cons.extend(add.into_iter().map(|f| (f, origin.clone())));
    refine_viv(cs, &[(cond, pol)], env, ctx);
    refine_fin_from(cs, cond, pol, env, ctx);
}

pub fn assigned_vars(stmts: &[Node]) -> HashSet<String> {
    fn walk(node: &Node, out: &mut HashSet<String>) {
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
        each_child(node, &mut |c| walk(c, out));
    }
    let mut out = HashSet::new();
    for s in stmts {
        walk(s, &mut out);
    }
    out
}

// ------------------------------------------------------------ entradas de función

fn entry_maps(
    params: &[Param],
    ctx: &Ctx,
    cs: &mut Cs,
) -> (HashMap<String, Form>, HashMap<String, Option<FinSet>>) {
    let mut params_f: HashMap<String, Form> = HashMap::new();
    let mut params_fin: HashMap<String, Option<FinSet>> = HashMap::new();
    for prm in params {
        let nm = &prm.name;
        let c = cat(Some(&prm.ty), ctx);
        if c == "int" {
            let at = format!("p:{nm}");
            let iv = interval_type(Some(&prm.ty), ctx);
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
            let fs = finset_type(Some(&prm.ty), ctx);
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

fn len_form_map(cs: &Cs) -> HashMap<String, Form> {
    cs.len_atoms
        .iter()
        .map(|(nm, at)| {
            let mut c = BTreeMap::new();
            c.insert(at.clone(), 1);
            (nm.clone(), Form { c, k: 0, e: (Some(0), Some(0)) })
        })
        .collect()
}

pub fn init_fundef_cs(
    name: &str,
    params: &[Param],
    requires: &[Node],
    env: Env2<'_>,
    ctx: &Ctx,
) -> Cs {
    let mut cs = Cs::new();
    let (params_f, params_fin) = entry_maps(params, ctx, &mut cs);
    let cmap = Cmap {
        params_f: params_f.clone(),
        params_fin: params_fin.clone(),
        old_f: params_f,
        old_fin: params_fin,
        result_f: None,
        result_fin: None,
        len_iv: cs.len_entry.clone(),
        len_form: len_form_map(&cs),
        result_len: (Some(0), None),
        cons: vec![],
        params_bf: HashMap::new(),
    };
    let mut cons: Vec<(Form, String)> = Vec::new();
    for cl in requires {
        let mut ff = |e: &Node| Some(contract_int_form(e, &cmap, &mut cs, ctx));
        let origin = format!("clause:{name}");
        cons.extend(
            extract_cons(cl, &mut ff, ctx, true)
                .into_iter()
                .map(|f| (f, origin.clone())),
        );
    }
    cs.cons = cons;
    let exprs: Vec<(&Node, bool)> = requires.iter().map(|c| (c, true)).collect();
    refine_viv(&mut cs, &exprs, env, ctx);
    for cl in requires {
        refine_fin_from(&mut cs, cl, true, env, ctx);
    }
    let keys: Vec<String> = cs.entry_fin.keys().cloned().collect();
    for nm in keys {
        if let Some(v) = cs.fin.get(&nm).cloned() {
            cs.entry_fin.insert(nm, v);
        }
    }
    cs
}

pub fn init_fnlit_cs(
    params: &[Param],
    outer_cs: Option<&Cs>,
    outer_t: &HashMap<String, Ty>,
    line: usize,
    ctx: &Ctx,
) -> Cs {
    let mut cs = Cs::new();
    let _ = entry_maps(params, ctx, &mut cs);
    let pnames: HashSet<String> =
        params.iter().map(|p| p.name.clone()).collect();
    if let Some(outer) = outer_cs {
        for nm in outer_t.keys() {
            if pnames.contains(nm) {
                continue;
            }
            if let Some(of) = outer.forms.get(nm) {
                let iv = match outer.viv.get(nm) {
                    Some(v) => *v,
                    None => form_interval(of, outer),
                };
                let op = opaque_named(&mut cs, iv, Some(nm));
                cs.forms.insert(nm.clone(), op);
                cs.viv.insert(nm.clone(), iv);
                cs.decl_iv.insert(
                    nm.clone(),
                    outer.decl_iv.get(nm).copied().unwrap_or(iv),
                );
            } else if let Some(ov) = outer.fin.get(nm) {
                cs.fin.insert(nm.clone(), ov.clone());
                cs.decl_fin.insert(
                    nm.clone(),
                    outer.decl_fin.get(nm).cloned().unwrap_or(None),
                );
            }
            if let Some(le) = outer.len_entry.get(nm) {
                cs.len_entry.insert(nm.clone(), *le);
                let at = format!("len:{nm}");
                cs.atoms.insert(at.clone(), *le);
                cs.len_atoms.insert(nm.clone(), at);
            }
            if let Some(lv) = outer.lens.get(nm) {
                cs.lens.insert(nm.clone(), *lv);
            }
        }
    }
    if let Some(outer) = outer_cs {
        cs.path = outer.path.clone();
        cs.path.push(format!("fnlit:{line}"));
    }
    cs
}

// ------------------------------------------------------------ obligaciones

pub fn prove_call(
    fd: &FnInfo,
    argnodes: &[Node],
    cs: &mut Cs,
    env: Env2<'_>,
    ctx: &Ctx,
) -> Option<bool> {
    let mut params_f: HashMap<String, Form> = HashMap::new();
    let mut params_fin: HashMap<String, Option<FinSet>> = HashMap::new();
    let mut params_bf: HashMap<String, Form> = HashMap::new();
    let mut len_iv: HashMap<String, Iv> = HashMap::new();
    for (prm, arg) in fd.params.iter().zip(argnodes.iter()) {
        let nm = &prm.name;
        if cat(Some(&prm.ty), ctx) == "int" {
            let f = int_form(arg, cs, env, ctx);
            params_f.insert(nm.clone(), f);
        }
        let fs = finset_body(arg, cs, env, ctx);
        params_fin.insert(nm.clone(), fs);
        let li = len_interval(arg, cs);
        len_iv.insert(nm.clone(), li);
        if let Some(f) = cert_bool_expr_form(arg, cs, env, ctx) {
            params_bf.insert(nm.clone(), f);
        }
    }
    let cmap = Cmap {
        params_f,
        params_fin,
        old_f: HashMap::new(),
        old_fin: HashMap::new(),
        result_f: None,
        result_fin: None,
        len_iv,
        len_form: HashMap::new(),
        result_len: (Some(0), None),
        cons: cs.cons.clone(),
        params_bf,
    };
    prove_clauses(&fd.requires, &cmap, cs, ctx)
}

pub fn prove_ensures(
    ensures: &[Node],
    cs: &mut Cs,
    ctx: &Ctx,
    result_f: &Option<Form>,
    result_fin: &Option<FinSet>,
    result_len: Iv,
) -> Option<bool> {
    if ensures.is_empty() {
        return Some(true);
    }
    let mut old_f: HashMap<String, Form> = HashMap::new();
    for (nm, at) in cs.entry_atoms.clone() {
        let mut c = BTreeMap::new();
        c.insert(at, 1);
        old_f.insert(nm, Form { c, k: 0, e: (Some(0), Some(0)) });
    }
    let mut params_fin = cs.entry_fin.clone();
    for (k, v) in cs.fin.clone() {
        params_fin.insert(k, v);
    }
    let cmap = Cmap {
        params_f: cs.forms.clone(),
        params_fin,
        old_f,
        old_fin: cs.entry_fin.clone(),
        result_f: result_f.clone(),
        result_fin: result_fin.clone(),
        len_iv: cs.len_entry.clone(),
        len_form: len_form_map(cs),
        result_len,
        cons: cs.cons.clone(),
        params_bf: HashMap::new(),
    };
    prove_clauses(ensures, &cmap, cs, ctx)
}

pub fn implicit_result(
    body: &[Node],
    ret_ty: &Ty,
    cs: &mut Cs,
    env: Env2<'_>,
    ctx: &Ctx,
) -> (Option<Form>, Option<FinSet>, Iv) {
    if let Some(last) = body.last() {
        if let Kind::ExprStmt { e } = &last.kind {
            if matches!(&e.kind, Kind::Lit(Lit::None_)) {
                return (None, Some(vec![FinVal::NoneVal]), (Some(0), None));
            }
            let f = int_form(e, cs, env, ctx);
            let fs = finset_body(e, cs, env, ctx);
            let li = len_interval(e, cs);
            return (Some(f), fs, li);
        }
    }
    let iv = interval_type(Some(ret_ty), ctx);
    (Some(opaque(cs, iv)), None, (Some(0), None))
}

/// Cotas de `result` deducibles de los ensures (para llamadas anidadas).
pub fn solve_result_bounds(
    params: &[Param],
    ret_t: &Ty,
    ensures: &[Node],
    ctx: &Ctx,
) -> Iv {
    let iv = interval_type(Some(ret_t), ctx);
    if ensures.is_empty() {
        return iv;
    }
    let mut mini = Cs::new();
    let (params_f, _) = entry_maps(params, ctx, &mut mini);
    mini.atoms.insert("R".to_string(), iv);
    let mut rc = BTreeMap::new();
    rc.insert("R".to_string(), 1);
    let cmap = Cmap {
        params_f: params_f.clone(),
        params_fin: HashMap::new(),
        old_f: params_f,
        old_fin: HashMap::new(),
        result_f: Some(Form { c: rc, k: 0, e: (Some(0), Some(0)) }),
        result_fin: None,
        len_iv: mini.len_entry.clone(),
        len_form: HashMap::new(),
        result_len: (Some(0), None),
        cons: vec![],
        params_bf: HashMap::new(),
    };
    let (mut lo, mut hi) = iv;
    for clause in ensures {
        for at in flatten_atoms(clause, true) {
            match at {
                EAtom::In { expr, ty, pol } => {
                    if pol {
                        if let Kind::Var(nm) = &expr.kind {
                            if nm == "result" {
                                if let Ty::Range { lo: rlo, hi: rhi, closed } =
                                    resolve(ty, ctx.aliases)
                                {
                                    let hiv = if closed {
                                        rhi as i128
                                    } else {
                                        rhi as i128 - 1
                                    };
                                    lo = Some(match lo {
                                        None => rlo as i128,
                                        Some(x) => x.max(rlo as i128),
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
                    let fa = contract_int_form(l, &cmap, &mut mini, ctx);
                    let fb = contract_int_form(r, &cmap, &mut mini, ctx);
                    let d = match fsub(&fa, &fb) {
                        Ok(d) => d,
                        Err(_) => continue,
                    };
                    if d.c.keys().any(|k| k != "R") {
                        continue;
                    }
                    let mut les: Vec<Form> = Vec::new();
                    if op == "<=" || op == "==" {
                        les.push(d.clone());
                    }
                    if op == "<" {
                        les.push(form_plus(d.clone(), 1));
                    }
                    if op == ">=" || op == "==" {
                        match fscale(&d, -1) {
                            Ok(f) => les.push(f),
                            Err(_) => continue,
                        }
                    }
                    if op == ">" {
                        match fscale(&d, -1) {
                            Ok(f) => les.push(form_plus(f, 1)),
                            Err(_) => continue,
                        }
                    }
                    for e in les {
                        let c = e.c.get("R").copied().unwrap_or(0);
                        let elo = match e.e.0 {
                            Some(x) => x,
                            None => continue,
                        };
                        if c == 0 {
                            continue;
                        }
                        let num = -e.k - elo;
                        let (tnum, tden) = if c < 0 { (-num, -c) } else { (num, c) };
                        if c > 0 {
                            let b = tnum.div_euclid(tden);
                            hi = Some(match hi {
                                None => b,
                                Some(x) => x.min(b),
                            });
                        } else {
                            let b = -((-tnum).div_euclid(tden));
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

// ------------------------------------------------------------ validación del fragmento

fn fmt_len_text(s: &str) -> usize {
    let mut n = 2;
    for ch in s.chars() {
        n += match ch {
            '\\' | '"' | '\n' => 2,
            _ => 1,
        };
    }
    n
}
fn fmt_len_bytes(b: &[u8]) -> usize {
    let mut n = 3;
    for &c in b {
        n += if (32..127).contains(&c) && c != 34 && c != 92 {
            1
        } else {
            4
        };
    }
    n
}
fn fmt_len_float(f: f64) -> usize {
    if f.is_nan() {
        return 3;
    }
    if f.is_infinite() {
        return if f > 0.0 { 3 } else { 4 };
    }
    format!("{:?}", f).len()
}

pub fn frag_len(node: &Node) -> usize {
    match &node.kind {
        Kind::Var(nm) => nm.len(),
        Kind::Old(nm) => 4 + nm.len() + 1,
        Kind::Lit(l) => match l {
            Lit::None_ => 4,
            Lit::Bool(b) => {
                if *b {
                    4
                } else {
                    5
                }
            }
            Lit::Int(v) => v.to_string().len().max(1),
            Lit::Float(f) => fmt_len_float(*f).max(1),
            Lit::Text(s) => fmt_len_text(s),
            Lit::Bytes(b) => fmt_len_bytes(b),
        },
        Kind::Bin { op, .. } => op.len(),
        Kind::Un { .. } => 3,
        Kind::Neg { .. } => 1,
        Kind::In { .. } => 2,
        Kind::Field { name, .. } => name.len(),
        Kind::Call { f, .. } => match &f.kind {
            Kind::Var(nm) => nm.len(),
            _ => 1,
        },
        _ => 1,
    }
}

fn frag_err(node: &Node, note: &str) -> StaticError {
    StaticError { file: None,
        msg: "contract is outside the provable fragment".to_string(),
        line: node.line,
        col: node.col,
        length: frag_len(node),
        note: Some(note.to_string()),
        help: Some(HELP_FRAG.to_string()),
    }
}

fn bad_cat(node: &Node, ctx: &Ctx) -> Result<(), StaticError> {
    let c = cat(node_ty(node).as_ref(), ctx);
    if c == "real" || c == "text" || c == "bytes" {
        return Err(frag_err(node, RTB));
    }
    if c == "intnone" {
        return Err(frag_err(node, OPT));
    }
    Ok(())
}

fn frag_val(
    node: &Node,
    kind_requires: bool,
    params: &HashMap<String, (Ty, bool)>,
    ctx: &Ctx,
) -> Result<(), StaticError> {
    match &node.kind {
        Kind::Lit(l) => match l {
            Lit::Float(_) | Lit::Text(_) | Lit::Bytes(_) => {
                Err(frag_err(node, RTB))
            }
            _ => Ok(()),
        },
        Kind::Var(nm) => {
            if nm == "result" {
                if kind_requires {
                    return Err(frag_err(
                        node,
                        "'result' is only allowed in 'ensures'",
                    ));
                }
                let c = cat(node_ty(node).as_ref(), ctx);
                if c == "real" || c == "text" || c == "bytes" {
                    return Err(frag_err(node, RTB));
                }
                if c == "intnone" {
                    return Err(frag_err(node, OPT));
                }
                if c == "list" || c == "map" || c == "struct" || c == "func" {
                    return Err(frag_err(node, GEN));
                }
                return Ok(());
            }
            if let Some((pty, _)) = params.get(nm) {
                let c = cat(Some(pty), ctx);
                if c == "real"
                    || c == "text"
                    || c == "bytes"
                    || c == "intnone"
                    || c == "list"
                    || c == "map"
                    || c == "struct"
                    || c == "func"
                {
                    bad_cat(node, ctx)?;
                    return Err(frag_err(node, GEN));
                }
                return Ok(());
            }
            if let Some(ty) = node_ty(node) {
                match resolve(&ty, ctx.aliases) {
                    Ty::Name(..) => return Ok(()),
                    Ty::Func(..) => {
                        return Err(frag_err(
                            node,
                            "functions cannot be used in contracts",
                        ))
                    }
                    _ => {}
                }
            }
            Err(frag_err(node, GEN))
        }
        Kind::Old(_) => {
            if kind_requires {
                return Err(frag_err(
                    node,
                    "'old' is only allowed in 'ensures', applied to a parameter",
                ));
            }
            let c = cat(node_ty(node).as_ref(), ctx);
            if c == "real"
                || c == "text"
                || c == "bytes"
                || c == "intnone"
                || c == "list"
                || c == "map"
                || c == "struct"
                || c == "func"
            {
                bad_cat(node, ctx)?;
                return Err(frag_err(node, GEN));
            }
            Ok(())
        }
        Kind::Bin { op, a, b } => {
            if op == "/" || op == "%" {
                return Err(frag_err(
                    node,
                    "division and modulo are not allowed in contracts",
                ));
            }
            frag_val(a, kind_requires, params, ctx)?;
            frag_val(b, kind_requires, params, ctx)?;
            if op == "and" || op == "or" {
                for side in [a.as_ref(), b.as_ref()] {
                    let sty = node_ty(side).unwrap_or(Ty::Any);
                    if subset3(&sty, &Ty::Base("Bool".into()), ctx.aliases)
                        != Trit::Yes
                    {
                        return Err(frag_err(side, GEN));
                    }
                }
                return Ok(());
            }
            let ca = cat(node_ty(a).as_ref(), ctx);
            let cb = cat(node_ty(b).as_ref(), ctx);
            let is_ord = op == "<" || op == "<=" || op == ">" || op == ">=";
            let is_eq = op == "==" || op == "<>";
            let bad = if is_ord {
                ca != "int" || cb != "int"
            } else if is_eq {
                !(ca == "int" && cb == "int")
                    && !(FINCATS.contains(&ca.as_str())
                        && FINCATS.contains(&cb.as_str()))
            } else {
                ca != "int" || cb != "int"
            };
            if bad {
                let target = if is_eq {
                    if ca != "int" && !FINCATS.contains(&ca.as_str()) {
                        a.as_ref()
                    } else {
                        b.as_ref()
                    }
                } else if ca != "int" {
                    a.as_ref()
                } else {
                    b.as_ref()
                };
                bad_cat(target, ctx)?;
                return Err(frag_err(node, GEN));
            }
            Ok(())
        }
        Kind::Un { a } => frag_val(a, kind_requires, params, ctx),
        Kind::Neg { a } => {
            frag_val(a, kind_requires, params, ctx)?;
            let c = cat(node_ty(a).as_ref(), ctx);
            if c != "int" {
                bad_cat(a, ctx)?;
                return Err(frag_err(a, GEN));
            }
            Ok(())
        }
        Kind::In { a, ty } => {
            frag_val(a, kind_requires, params, ctx)?;
            if !matches!(resolve(ty, ctx.aliases), Ty::Range { .. }) {
                return Err(frag_err(
                    node,
                    "only ranges are allowed after 'in' in contracts",
                ));
            }
            Ok(())
        }
        Kind::Field { a: obj, name } => {
            if name != "len" {
                return Err(frag_err(
                    node,
                    "only '.len' is allowed in contracts",
                ));
            }
            let lennote = "'.len' in contracts applies to a parameter or \
                'old(parameter)'";
            match &obj.kind {
                Kind::Var(nm) => {
                    if nm == "result" {
                        if kind_requires {
                            return Err(frag_err(
                                obj,
                                "'result' is only allowed in 'ensures'",
                            ));
                        }
                        let c = cat(node_ty(obj).as_ref(), ctx);
                        if c != "list" && c != "map" && c != "text" {
                            return Err(frag_err(obj, lennote));
                        }
                        return Ok(());
                    }
                    if let Some((pty, ch)) = params.get(nm) {
                        let c = cat(Some(pty), ctx);
                        if c != "list" && c != "map" && c != "text" {
                            return Err(frag_err(obj, lennote));
                        }
                        if !kind_requires && *ch {
                            return Err(frag_err(obj, "'len' of a 'change' parameter is only allowed through 'old(p)' in 'ensures'"));
                        }
                        return Ok(());
                    }
                    Err(frag_err(obj, lennote))
                }
                Kind::Old(nm) => {
                    if kind_requires {
                        return Err(frag_err(
                            obj,
                            "'old' is only allowed in 'ensures', applied to a parameter",
                        ));
                    }
                    match params.get(nm) {
                        Some((pty, _)) => {
                            let c = cat(Some(pty), ctx);
                            if c != "list" && c != "map" && c != "text" {
                                return Err(frag_err(obj, lennote));
                            }
                            Ok(())
                        }
                        None => Err(frag_err(obj, lennote)),
                    }
                }
                _ => Err(frag_err(obj, lennote)),
            }
        }
        Kind::Call { .. } => {
            Err(frag_err(node, "calls are not allowed in contracts"))
        }
        Kind::Index { .. } => {
            Err(frag_err(node, "indexing is not allowed in contracts"))
        }
        _ => Err(frag_err(node, GEN)),
    }
}

/// Validación del fragmento de una cláusula (ya tipada).
pub fn validate_clause_fragment(
    node: &Node,
    kind_requires: bool,
    params: &HashMap<String, (Ty, bool)>,
    ctx: &Ctx,
) -> Result<(), StaticError> {
    frag_val(node, kind_requires, params, ctx)
}
