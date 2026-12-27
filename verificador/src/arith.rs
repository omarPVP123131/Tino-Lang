//! Aritmética pura del verificador (RFC 0006, sec. 3): intervalos,
//! formas lineales, categorías de tipos y conjuntos finitos.
//! Espejo de las funciones matemáticas homónimas del espec
//! (`cp_iv_*`, `cp_f*`, `cp_cat`, ...), reimplementadas sin el
//! demostrador: aqui no hay eliminacion de Fourier-Motzkin.

use std::collections::{BTreeMap, HashMap, HashSet};
use tino_syntax::parser::{Item, Kind, Lit, Node};
use tino_syntax::types::{resolve, Aliases, Ty};

pub type Iv = (Option<i128>, Option<i128>);
pub const LIM: i128 = 1 << 63;

pub struct CtxV {
    pub aliases: Aliases,
    pub atom_ids: HashMap<String, i64>,
    pub atoms_rev: HashMap<i64, String>,
}

pub fn satb(v: Option<i128>) -> Option<i128> {
    match v {
        None => None,
        Some(x) if x.abs() > LIM => None,
        Some(x) => Some(x),
    }
}
fn chk(v: i128) -> Option<i128> {
    if v.abs() > LIM {
        None
    } else {
        Some(v)
    }
}

pub fn iv_add(a: Iv, b: Iv) -> Iv {
    (
        satb(match (a.0, b.0) {
            (Some(x), Some(y)) => chk(x + y),
            _ => None,
        }),
        satb(match (a.1, b.1) {
            (Some(x), Some(y)) => chk(x + y),
            _ => None,
        }),
    )
}
pub fn iv_neg(a: Iv) -> Iv {
    (satb(a.1.map(|v| -v)), satb(a.0.map(|v| -v)))
}
pub fn iv_sub(a: Iv, b: Iv) -> Iv {
    iv_add(a, iv_neg(b))
}
pub fn iv_mul(a: Iv, b: Iv) -> Iv {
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
pub fn iv_hull(a: Iv, b: Iv) -> Iv {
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
pub fn iv_inter(a: Iv, b: Iv) -> Iv {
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
pub fn iv_tighten(iv: Iv, op: &str, oiv: Iv) -> Iv {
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
pub fn iv_divmod(op: &str, a: Iv, b: Iv) -> Iv {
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
pub fn flip_op(op: &str) -> String {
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
pub fn is_cmp_op(op: &str) -> bool {
    matches!(op, "<" | "<=" | ">" | ">=" | "==" | "<>")
}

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

pub type FinSet = Vec<FinVal>;

pub fn fs_dedup(v: FinSet) -> FinSet {
    let mut out: FinSet = Vec::new();
    for x in v {
        if !out.iter().any(|y| y.py_eq(&x)) {
            out.push(x);
        }
    }
    out
}
pub fn fs_union(a: &FinSet, b: &FinSet) -> FinSet {
    let mut out = a.clone();
    for x in b {
        if !out.iter().any(|y| y.py_eq(x)) {
            out.push(x.clone());
        }
    }
    out
}
pub fn fs_inter(a: &FinSet, b: &FinSet) -> FinSet {
    a.iter()
        .filter(|x| b.iter().any(|y| y.py_eq(x)))
        .cloned()
        .collect()
}
pub fn fs_diff(a: &FinSet, b: &FinSet) -> FinSet {
    a.iter()
        .filter(|x| !b.iter().any(|y| y.py_eq(x)))
        .cloned()
        .collect()
}
pub fn fs_eq(a: &FinSet, b: &FinSet) -> bool {
    a.len() == b.len() && a.iter().all(|x| b.iter().any(|y| y.py_eq(x)))
}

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
pub fn and3(a: Option<bool>, b: Option<bool>) -> Option<bool> {
    if a == Some(false) || b == Some(false) {
        return Some(false);
    }
    if a == Some(true) && b == Some(true) {
        return Some(true);
    }
    None
}
pub fn or3(a: Option<bool>, b: Option<bool>) -> Option<bool> {
    if a == Some(true) || b == Some(true) {
        return Some(true);
    }
    if a == Some(false) && b == Some(false) {
        return Some(false);
    }
    None
}
pub fn flip3(a: Option<bool>) -> Option<bool> {
    a.map(|x| !x)
}
pub fn finset_eq_trit(fa: &FinSet, fb: &FinSet, op: &str) -> Option<bool> {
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

// ------------------------------------------------------------ formas lineales

#[derive(Clone, Debug, PartialEq)]
pub struct Form {
    pub c: BTreeMap<String, i128>,
    pub k: i128,
    pub e: Iv,
}

fn eadd(x: Option<i128>, y: Option<i128>) -> Option<Option<i128>> {
    match (x, y) {
        (Some(a), Some(b)) => chk(a + b).map(Some),
        _ => Some(None),
    }
}
pub fn fconst(k: i128) -> Option<Form> {
    chk(k)?;
    Some(Form { c: BTreeMap::new(), k, e: (Some(0), Some(0)) })
}
pub fn fadd(a: &Form, b: &Form) -> Option<Form> {
    let mut c = a.c.clone();
    for (at, v) in &b.c {
        let nv = chk(c.get(at).copied().unwrap_or(0) + *v)?;
        if nv != 0 {
            c.insert(at.clone(), nv);
        } else {
            c.remove(at);
        }
    }
    Some(Form {
        c,
        k: chk(a.k + b.k)?,
        e: (eadd(a.e.0, b.e.0)?, eadd(a.e.1, b.e.1)?),
    })
}
pub fn fscale(a: &Form, m: i128) -> Option<Form> {
    if m == 0 {
        return Some(Form { c: BTreeMap::new(), k: 0, e: (Some(0), Some(0)) });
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
    let scale_bound = |v: Option<i128>| -> Option<Option<i128>> {
        match v {
            None => Some(None),
            Some(x) => chk(x * m).map(Some),
        }
    };
    let e = if m > 0 {
        (scale_bound(elo)?, scale_bound(ehi)?)
    } else {
        (scale_bound(ehi)?, scale_bound(elo)?)
    };
    Some(Form { c, k: chk(a.k * m)?, e })
}
pub fn fsub(a: &Form, b: &Form) -> Option<Form> {
    let nb = fscale(b, -1)?;
    fadd(a, &nb)
}
pub fn form_plus(f: &Form, delta: i128) -> Form {
    Form { k: f.k + delta, c: f.c.clone(), e: f.e }
}

// ------------------------------------------------------------ categorias e intervalos de tipos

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

fn atom_of_range(lo: i64, hi: i64, closed: bool, ctx: &CtxV) -> Option<String> {
    if lo == hi && closed {
        ctx.atoms_rev.get(&lo).cloned()
    } else {
        None
    }
}

fn has_none_ty(t: &Ty, ctx: &CtxV) -> bool {
    match resolve(t, &ctx.aliases) {
        Ty::None_ => true,
        Ty::Union(a, b) => has_none_ty(&a, ctx) || has_none_ty(&b, ctx),
        _ => false,
    }
}

pub fn leaf_cats(t: Option<&Ty>, ctx: &CtxV) -> HashSet<String> {
    match t {
        None => ["other".to_string()].into_iter().collect(),
        Some(t) => leaf_cats_rec(t, ctx, false, &HashSet::new()),
    }
}
fn leaf_cats_rec(
    t: &Ty,
    ctx: &CtxV,
    from_alias: bool,
    seen: &HashSet<String>,
) -> HashSet<String> {
    let was_name = matches!(t, Ty::Name(..));
    let r = resolve(t, &ctx.aliases);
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
        Ty::Chan(_, ..) | Ty::Shared(_, ..) | Ty::Permit(_, ..) => {
            ["other".to_string()].into_iter().collect()
        }
        Ty::Map(..) => ["map".to_string()].into_iter().collect(),
        Ty::Struct(_) => ["struct".to_string()].into_iter().collect(),
        Ty::Func(..) => ["func".to_string()].into_iter().collect(),
        Ty::Never => ["never".to_string()].into_iter().collect(),
        Ty::Any => ["any".to_string()].into_iter().collect(),
    }
}

pub fn cat(t: Option<&Ty>, ctx: &CtxV) -> String {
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

pub const FINCATS: [&str; 5] = ["bool", "atom", "none", "fin", "boolnone"];

pub fn interval_type(t: Option<&Ty>, ctx: &CtxV) -> Iv {
    match t {
        None => (None, None),
        Some(t) => interval_type_rec(t, ctx, false),
    }
}
fn interval_type_rec(t: &Ty, ctx: &CtxV, from_alias: bool) -> Iv {
    let was_name = matches!(t, Ty::Name(..));
    let r = resolve(t, &ctx.aliases);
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
        Ty::Base(b) if b == "Int" => {
            (Some(-(1i128 << 63)), Some((1i128 << 63) - 1))
        }
        Ty::Where { base, var, pred } => {
            let mut iv = interval_type_rec(base, ctx, eff);
            for at in flatten_atoms(pred, true) {
                match at {
                    EAtom::In { expr, ty, pol } => {
                        if pol {
                            if let Kind::Var(nm) = &expr.kind {
                                if nm == var {
                                    if let Ty::Range { lo, hi, closed } =
                                        resolve(ty, &ctx.aliases)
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

pub fn finset_type(t: Option<&Ty>, ctx: &CtxV) -> Option<FinSet> {
    match t {
        None => None,
        Some(t) => finset_type_rec(t, ctx, false, &HashSet::new()),
    }
}
fn finset_type_rec(
    t: &Ty,
    ctx: &CtxV,
    from_alias: bool,
    seen: &HashSet<String>,
) -> Option<FinSet> {
    let was_name = matches!(t, Ty::Name(..));
    let r = resolve(t, &ctx.aliases);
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
                if matches!(eval_fin(pred, var, &v, ctx), Some(FinVal::Bool(true))) {
                    out.push(v);
                }
            }
            Some(out)
        }
        _ => None,
    }
}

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

fn fin_contains_ty(ty: &Ty, v: &FinVal, ctx: &CtxV) -> bool {
    match resolve(ty, &ctx.aliases) {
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

pub fn eval_fin(node: &Node, var: &str, val: &FinVal, ctx: &CtxV) -> Option<FinVal> {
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
                    (FinVal::Bool(p), FinVal::Bool(q)) => Some(FinVal::Bool(p && q)),
                    _ => None,
                },
                "or" => match (x, y) {
                    (FinVal::Bool(p), FinVal::Bool(q)) => Some(FinVal::Bool(p || q)),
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
            Some(FinVal::Text(s)) => Some(FinVal::Int(s.chars().count() as i128)),
            _ => None,
        },
        _ => None,
    }
}

// ------------------------------------------------------------ atomos de comparacion

pub enum EAtom<'a> {
    Cmp { op: String, l: &'a Node, r: &'a Node },
    In { expr: &'a Node, ty: &'a Ty, pol: bool },
}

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

/// Valor entero de una expresion constante, o None si no lo es.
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

/// Restricciones (formas <= 0) de los atomos de un predicado.
pub fn extract_cons<F: FnMut(&Node) -> Option<Form>>(
    node: &Node,
    ff: &mut F,
    pol: bool,
) -> Vec<Form> {
    let mut out = Vec::new();
    extract_into(node, ff, pol, &mut out);
    out
}
fn extract_into<F: FnMut(&Node) -> Option<Form>>(
    node: &Node,
    ff: &mut F,
    pol: bool,
    out: &mut Vec<Form>,
) {
    match &node.kind {
        Kind::Bin { op, a, b } if op == "and" => {
            if pol {
                extract_into(a, ff, true, out);
                extract_into(b, ff, true, out);
            }
        }
        Kind::Bin { op, a, b } if op == "or" => {
            if !pol {
                extract_into(a, ff, false, out);
                extract_into(b, ff, false, out);
            }
        }
        Kind::Un { a } => extract_into(a, ff, !pol, out),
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
                Some(d) => d,
                None => return,
            };
            match eop.as_str() {
                "<=" => out.push(d),
                "<" => out.push(form_plus(&d, 1)),
                ">=" => match fscale(&d, -1) {
                    Some(f) => out.push(f),
                    None => return,
                },
                ">" => match fscale(&d, -1) {
                    Some(f) => out.push(form_plus(&f, 1)),
                    None => return,
                },
                "==" => {
                    out.push(d.clone());
                    match fscale(&d, -1) {
                        Some(f) => out.push(f),
                        None => return,
                    }
                }
                _ => {}
            }
        }
        _ => {}
    }
}

// ------------------------------------------------------------ tipos: utilidades

pub fn is_intish(t: &Ty, aliases: &Aliases) -> bool {
    match resolve(t, aliases) {
        Ty::Range { .. } => true,
        Ty::Base(b) => b == "Int",
        Ty::Where { base, .. } => is_intish(&base, aliases),
        Ty::Union(a, b) => is_intish(&a, aliases) && is_intish(&b, aliases),
        Ty::None_ => true,
        _ => false,
    }
}

pub fn widen(t: &Ty, aliases: &Aliases) -> Ty {
    if is_intish(t, aliases) {
        return Ty::Base("Int".into());
    }
    let r = resolve(t, aliases);
    match &r {
        Ty::List(e, ..) => Ty::List(Box::new(widen(e, aliases)), 0, 0),
        Ty::Map(k, v, ..) => Ty::Map(
            Box::new(widen(k, aliases)),
            Box::new(widen(v, aliases)),
         0, 0),
        Ty::Struct(fields) => Ty::Struct(
            fields
                .iter()
                .map(|(f, ft)| (f.clone(), widen(ft, aliases)))
                .collect(),
        ),
        Ty::Union(a, b) => Ty::union(widen(a, aliases), widen(b, aliases)),
        _ => t.clone(),
    }
}

/// Ids de atomos de variantes en orden de declaracion (espejo del
/// pase 2 del chequeador; el verificador no lo ejecuta, solo lo lee).
pub fn collect_atom_ids(items: &[Item], aliases: &Aliases) -> HashMap<String, i64> {
    let mut ids: HashMap<String, i64> = HashMap::new();
    let mut next: i64 = 0;
    fn walk(
        t: &Ty,
        aliases: &Aliases,
        ids: &mut HashMap<String, i64>,
        next: &mut i64,
        seen: &mut HashSet<String>,
    ) {
        match t {
            Ty::Name(n, _, _) => {
                if let Some(inner) = aliases.get(n) {
                    if seen.insert(n.clone()) {
                        walk(inner, aliases, ids, next, seen);
                    }
                } else if !ids.contains_key(n) {
                    ids.insert(n.clone(), *next);
                    *next += 1;
                }
            }
            Ty::Union(a, b) => {
                walk(a, aliases, ids, next, seen);
                walk(b, aliases, ids, next, seen);
            }
            Ty::Where { base, .. } => walk(base, aliases, ids, next, seen),
            Ty::List(e, ..) => walk(e, aliases, ids, next, seen),
            Ty::Map(k, v, ..) => {
                walk(k, aliases, ids, next, seen);
                walk(v, aliases, ids, next, seen);
            }
            Ty::Struct(fields) => {
                for (_f, ft) in fields {
                    walk(ft, aliases, ids, next, seen);
                }
            }
            Ty::Func(args, ret) => {
                for a in args {
                    walk(a, aliases, ids, next, seen);
                }
                walk(ret, aliases, ids, next, seen);
            }
            Ty::Inter(a, b) => {
                walk(a, aliases, ids, next, seen);
                walk(b, aliases, ids, next, seen);
            }
            _ => {}
        }
    }
    let mut seen: HashSet<String> = HashSet::new();
    for it in items {
        if let Item::Decl { ty, .. } = it {
            walk(ty, aliases, &mut ids, &mut next, &mut seen);
        }
    }
    ids
}

/// Cotas de una operacion entera (espejo de _int_op_bounds del espec).
pub fn int_op_bounds(op: &str, ia: (i128, i128), ib: (i128, i128)) -> Option<(i128, i128)> {
    let (a0, a1) = ia;
    let (b0, b1) = ib;
    match op {
        "+" => Some((a0 + b0, a1 + b1)),
        "-" => Some((a0 - b1, a1 - b0)),
        "*" => {
            let vals = [a0 * b0, a0 * b1, a1 * b0, a1 * b1];
            Some((*vals.iter().min().unwrap(), *vals.iter().max().unwrap()))
        }
        "/" => {
            if b0 <= 0 && 0 <= b1 {
                return None;
            }
            let mut vals = Vec::new();
            for a in [a0, a1] {
                for b in [b0, b1] {
                    let q = a.abs() / b.abs();
                    vals.push(if (a < 0) == (b < 0) { q } else { -q });
                }
            }
            Some((*vals.iter().min().unwrap(), *vals.iter().max().unwrap()))
        }
        "%" => {
            if b0 <= 0 && 0 <= b1 {
                return None;
            }
            let m = b0.abs().max(b1.abs()) - 1;
            Some((-m, m))
        }
        _ => None,
    }
}
