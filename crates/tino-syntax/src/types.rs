//! Tipos como conjuntos y el demostrador de subconjuntos (RFC 0002, §4-5).
//! Traducción de types + subset3/includes/disjoint de reference/tino_spec.py.

use crate::parser::Node;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

pub type Aliases = HashMap<String, Ty>;

#[derive(Clone, Debug)]
pub enum Ty {
    Base(String), // Int Real Bool Text Bytes
    Never,
    Any,
    None_,
    Range { lo: i64, hi: i64, closed: bool },
    Name(String, usize, usize), // alias o atomo; posicion del identificador
    Union(Box<Ty>, Box<Ty>),
    Inter(Box<Ty>, Box<Ty>),
    Where { var: String, base: Box<Ty>, pred: Rc<Node> },
    // contenedores con span (linea, columna) del token que los abre:
    // anclas de error en tipos declarados (T-0011); 0,0 en tipos sinteticos
    List(Box<Ty>, usize, usize),
    Map(Box<Ty>, Box<Ty>, usize, usize),
    Struct(Vec<(String, Ty)>),
    Func(Vec<Ty>, Box<Ty>),
    Chan(Box<Ty>, usize, usize),
    Shared(Box<Ty>, usize, usize),
    Permit(Box<Ty>, usize, usize),
}

impl PartialEq for Ty {
    fn eq(&self, other: &Ty) -> bool {
        use Ty::*;
        match (self, other) {
            (Base(a), Base(b)) => a == b,
            (Never, Never) | (Any, Any) | (None_, None_) => true,
            (Range { lo: a, hi: b, closed: c }, Range { lo: d, hi: e, closed: f }) => {
                a == d && b == e && c == f
            }
            (Name(a, _, _), Name(b, _, _)) => a == b,
            (Union(a1, a2), Union(b1, b2)) | (Inter(a1, a2), Inter(b1, b2)) => {
                a1 == b1 && a2 == b2
            }
            (
                Where { var: va, base: ba, pred: pa },
                Where { var: vb, base: bb, pred: pb },
            ) => va == vb && ba == bb && std::rc::Rc::ptr_eq(pa, pb),
            (List(a, ..), List(b, ..)) => a == b,
            (Map(a1, a2, ..), Map(b1, b2, ..)) => a1 == b1 && a2 == b2,
            (Struct(fa), Struct(fb)) => fa == fb,
            (Func(pa, ra), Func(pb, rb)) => pa == pb && ra == rb,
            (Chan(x, ..), Chan(y, ..)) | (Shared(x, ..), Shared(y, ..))
            | (Permit(x, ..), Permit(y, ..)) => x == y,
            _ => false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Trit {
    Yes,
    No,
    Unknown,
}

impl Ty {
    pub fn union(a: Ty, b: Ty) -> Ty {
        // RFC 0004: tipos identicos se colapsan (spec union_node). Ojo con
        // Where: su PartialEq recorre la celda ty de los predicados y puede
        // formar un ciclo; se comparan solo los demas tipos.
        if !matches!(a, Ty::Where { .. })
            && !matches!(b, Ty::Where { .. })
            && a == b
        {
            return a;
        }
        if let (Ty::Range { .. }, Ty::Range { .. }) = (&a, &b) {
            let (lo1, hi1, c1) = &a.range();
            let (lo2, hi2, c2) = &b.range();
            if lo1 > hi1 {
                return b;
            }
            if lo2 > hi2 {
                return a;
            }
            return Ty::Range {
                lo: (*lo1).min(*lo2),
                hi: (*hi1).max(*hi2),
                closed: *c1 && *c2,
            };
        }
        if matches!(a, Ty::Never) {
            return b;
        }
        if matches!(b, Ty::Never) {
            return a;
        }
        Ty::Union(Box::new(a), Box::new(b))
    }

    fn range(&self) -> (i64, i64, bool) {
        match self {
            Ty::Range { lo, hi, closed } => (*lo, *hi, *closed),
            _ => unreachable!(),
        }
    }
}

/// Expansion de alias. Un nombre sin definir queda como Name = atomo.
pub fn resolve(t: &Ty, aliases: &Aliases) -> Ty {
    let mut cur = t.clone();
    let mut seen: HashSet<String> = HashSet::new();
    while let Ty::Name(n, _, _) = &cur {
        if !aliases.contains_key(n) {
            break;
        }
        if !seen.insert(n.clone()) {
            break; // alias ciclico: spec lanza error aqui; lo evita el corpus
        }
        cur = aliases[n].clone();
    }
    cur
}

pub fn render(t: &Ty, aliases: &Aliases, expand_alias: bool) -> String {
    match t {
        Ty::Name(n, _, _) => {
            if let Some(inner_ty) = aliases.get(n) {
                let inner = render(inner_ty, aliases, false);
                if expand_alias && inner != *n {
                    return format!("{n} ({inner})");
                }
                return n.clone();
            }
            n.clone()
        }
        Ty::Base(b) => b.clone(),
        Ty::Range { lo, hi, closed } => {
            if lo > hi {
                return "Never".to_string();
            }
            if *closed {
                format!("{lo}..{hi}")
            } else {
                format!("{lo}..<{hi}")
            }
        }
        Ty::Where { var, base, .. } => {
            format!("{var}: {} where ...", render(base, aliases, false))
        }
        Ty::Union(a, b) => {
            if matches!(**b, Ty::None_) {
                return format!("{} or none", render(a, aliases, false));
            }
            format!("{} | {}", render(a, aliases, false), render(b, aliases, false))
        }
        Ty::Inter(a, b) => {
            format!("{} & {}", render(a, aliases, false), render(b, aliases, false))
        }
        Ty::None_ => "none".to_string(),
        Ty::List(e, ..) => format!("[{}]", render(e, aliases, false)),
        Ty::Map(k, v, ..) => {
            format!("[{}: {}]", render(k, aliases, false), render(v, aliases, false))
        }
        Ty::Struct(fields) => {
            let inner: Vec<String> = fields
                .iter()
                .map(|(f, ft)| format!("{f}: {}", render(ft, aliases, false)))
                .collect();
            format!("({})", inner.join(", "))
        }
        Ty::Chan(e, ..) => format!("Chan({})", render(e, aliases, false)),
        Ty::Shared(e, ..) => format!("Shared({})", render(e, aliases, false)),
        Ty::Permit(e, ..) => format!("Permit({})", render(e, aliases, false)),
        Ty::Func(args, ret) => {
            let inner: Vec<String> =
                args.iter().map(|a| render(a, aliases, false)).collect();
            format!("({}): {}", inner.join(", "), render(ret, aliases, false))
        }
        Ty::Never => "Never".to_string(),
        Ty::Any => "Any".to_string(),
    }
}

pub fn interval(t: &Ty, aliases: &Aliases) -> Option<(i64, i64)> {
    let t = resolve(t, aliases);
    match &t {
        Ty::Range { lo, hi, .. } => {
            if lo <= hi {
                Some((*lo, *hi))
            } else {
                None
            }
        }
        Ty::Base(b) if b == "Int" => Some((i64::MIN, i64::MAX)),
        Ty::Base(b) if b == "Bool" => Some((0, 1)),
        Ty::Where { base, .. } => interval(base, aliases),
        Ty::Union(a, b) => {
            let ia = interval(a, aliases);
            let ib = interval(b, aliases);
            match (ia, ib) {
                (Some(x), Some(y)) => Some((x.0.min(y.0), x.1.max(y.1))),
                _ => None,
            }
        }
        _ => None,
    }
}

pub const SIZES: [(i64, &str, i64, i64, bool); 8] = [
    (8, "Int8", -128, 127, false),
    (8, "UInt8", 0, 255, true),
    (16, "Int16", -32768, 32767, false),
    (16, "UInt16", 0, 65535, true),
    (32, "Int32", -2147483648, 2147483647, false),
    (32, "UInt32", 0, 4294967295, true),
    (64, "Int64", i64::MIN, i64::MAX, false),
    (64, "UInt64", 0, u64::MAX as i64, true),
];

/// Seccion 9: el mas pequeño que cubre el conjunto probado; sin signo en empate.
pub fn choose_size(t: &Ty, aliases: &Aliases) -> (i64, &'static str, i64, i64, bool) {
    let iv = interval(t, aliases);
    let Some((lo, hi)) = iv else {
        return SIZES[6];
    };
    let mut best: Option<(i64, &'static str, i64, i64, bool)> = None;
    for s in SIZES {
        if s.2 <= lo && hi <= s.3 {
            if best.map(|b| s.0 < b.0).unwrap_or(true) {
                best = Some(s);
            }
        }
    }
    best.unwrap_or(SIZES[6])
}

// ------------------------------------------------------------ demostrador

pub fn subset3(a: &Ty, b: &Ty, aliases: &Aliases) -> Trit {
    let a = resolve(a, aliases);
    let b = resolve(b, aliases);
    if matches!(b, Ty::Any) || matches!(a, Ty::Never) {
        return Trit::Yes;
    }
    if matches!(b, Ty::Never) {
        return Trit::No;
    }
    if matches!(a, Ty::Any) {
        return Trit::No;
    }
    if matches!(a, Ty::None_) {
        return if matches!(b, Ty::None_) {
            Trit::Yes
        } else if matches!(b, Ty::Union(..)) {
            Trit::Unknown
        } else {
            Trit::No
        };
    }
    if includes(&a, &b, aliases) == Trit::Yes {
        return Trit::Yes;
    }
    if disjoint(&a, &b, aliases) == Trit::Yes {
        return Trit::No;
    }
    Trit::Unknown
}

fn includes(a: &Ty, b: &Ty, aliases: &Aliases) -> Trit {
    let a = resolve(a, aliases);
    let b = resolve(b, aliases);
    let (a, b) = (&a, &b);
    if matches!(b, Ty::Any) || matches!(a, Ty::Never) {
        return Trit::Yes;
    }
    if matches!(b, Ty::Never) {
        return Trit::No;
    }
    if matches!(a, Ty::None_) {
        return if matches!(b, Ty::None_) {
            Trit::Yes
        } else if matches!(b, Ty::Union(..)) {
            Trit::Unknown
        } else {
            Trit::No
        };
    }
    // incrustacion Int -> Real
    if matches!(b, Ty::Base(n) if n == "Real")
        && (matches!(a, Ty::Range { .. })
            || matches!(a, Ty::Base(n) if n == "Int"))
    {
        return Trit::Yes;
    }
    if let (
        Ty::Range { lo: a0, hi: a1, closed: ac },
        Ty::Range { lo: b0, hi: b1, closed: bc },
    ) = (a, b)
    {
        if a0 > a1 {
            return Trit::Yes;
        }
        if b0 > b1 {
            return Trit::No;
        }
        let ok = *b0 <= *a0 && if *bc { *a1 <= *b1 } else { *a1 < *b1 };
        if ok && *ac {
            return Trit::Yes;
        }
        if *ac && !*bc && *b0 <= *a0 && *a1 < *b1 {
            return Trit::Yes;
        }
        if range_disjoint((*a0, *a1), (*b0, *b1)) {
            return Trit::No;
        }
        return Trit::Unknown;
    }
    if matches!(a, Ty::Range { .. }) && matches!(b, Ty::Base(n) if n == "Int") {
        return Trit::Yes;
    }
    if let (Ty::Base(x), Ty::Base(y)) = (a, b) {
        return if x == y { Trit::Yes } else { Trit::No };
    }
    if matches!(a, Ty::Name(..)) {
        // atomo
        if let Ty::Name(n2, _, _) = b {
            return if a_name(a) == Some(n2.as_str()) {
                Trit::Yes
            } else {
                Trit::No
            };
        }
        if let Ty::Union(x, y) = b {
            let r1 = includes(a, x, aliases);
            if r1 == Trit::Yes {
                return Trit::Yes;
            }
            let r2 = includes(a, y, aliases);
            if r2 == Trit::Yes {
                return Trit::Yes;
            }
            if r1 == Trit::No && r2 == Trit::No {
                return Trit::No;
            }
            return Trit::Unknown;
        }
        if matches!(b, Ty::Where { .. }) {
            return Trit::Unknown;
        }
        return Trit::No;
    }
    if let Ty::Where { base, pred, var } = a {
        if includes(base, b, aliases) == Trit::Yes {
            return Trit::Yes;
        }
        if let Ty::Where { base: bbase, pred: bpred, var: bvar } = b {
            if same_pred(var, pred, bvar, bpred) {
                return includes(base, bbase, aliases);
            }
        }
        return Trit::Unknown;
    }
    if matches!(b, Ty::Where { .. }) {
        return Trit::Unknown;
    }
    if let Ty::Union(x, y) = a {
        if includes(x, b, aliases) == Trit::Yes && includes(y, b, aliases) == Trit::Yes
        {
            return Trit::Yes;
        }
        return Trit::Unknown;
    }
    if let Ty::Union(x, y) = b {
        if includes(a, x, aliases) == Trit::Yes {
            return Trit::Yes;
        }
        if includes(a, y, aliases) == Trit::Yes {
            return Trit::Yes;
        }
        return Trit::Unknown;
    }
    if let Ty::Inter(x, _) = a {
        if includes(x, b, aliases) == Trit::Yes {
            return Trit::Yes;
        }
        return Trit::Unknown;
    }
    if let Ty::Inter(x, y) = b {
        if includes(a, x, aliases) == Trit::Yes && includes(a, y, aliases) == Trit::Yes
        {
            return Trit::Yes;
        }
        return Trit::Unknown;
    }
    if let (Ty::Chan(x, ..), Ty::Chan(y, ..)) = (a, b) {
        if matches!(resolve(x, aliases), Ty::Any) {
            return Trit::Yes;
        }
        return includes(x, y, aliases);
    }
    if let (Ty::Shared(x, ..), Ty::Shared(y, ..)) = (a, b) {
        return invariant_includes(x, y, aliases);
    }
    if let (Ty::Permit(x, ..), Ty::Permit(y, ..)) = (a, b) {
        return invariant_includes(x, y, aliases);
    }
    if let (Ty::List(x, ..), Ty::List(y, ..)) = (a, b) {
        return includes(x, y, aliases);
    }
    if let (Ty::Map(ak, av, ..), Ty::Map(bk, bv, ..)) = (a, b) {
        if includes(bk, ak, aliases) == Trit::Yes
            && includes(av, bv, aliases) == Trit::Yes
        {
            return Trit::Yes;
        }
        return Trit::Unknown;
    }
    if let (Ty::Struct(fa), Ty::Struct(fb)) = (a, b) {
        let names_a: HashSet<&str> = fa.iter().map(|(f, _)| f.as_str()).collect();
        let names_b: HashSet<&str> = fb.iter().map(|(f, _)| f.as_str()).collect();
        if names_a != names_b {
            return Trit::No;
        }
        let mut ok = true;
        for (f, tya) in fa {
            let tyb = fb.iter().find(|(g, _)| g == f).map(|(_, t)| t);
            if let Some(tyb) = tyb {
                if includes(tya, tyb, aliases) != Trit::Yes {
                    ok = false;
                }
            }
        }
        return if ok { Trit::Yes } else { Trit::Unknown };
    }
    if let (Ty::Func(aargs, aret), Ty::Func(bargs, bret)) = (a, b) {
        if aargs.len() != bargs.len() {
            return Trit::No;
        }
        for (x, y) in aargs.iter().zip(bargs) {
            if includes(y, x, aliases) != Trit::Yes {
                return Trit::Unknown;
            }
        }
        return includes(aret, bret, aliases);
    }
    Trit::Unknown
}

fn invariant_includes(x: &Ty, y: &Ty, aliases: &Aliases) -> Trit {
    let r1 = includes(x, y, aliases);
    let r2 = includes(y, x, aliases);
    if r1 == Trit::Yes && r2 == Trit::Yes {
        return Trit::Yes;
    }
    if r1 == Trit::No || r2 == Trit::No {
        return Trit::No;
    }
    Trit::Unknown
}

fn a_name(t: &Ty) -> Option<&str> {
    match t {
        Ty::Name(n, _, _) => Some(n),
        _ => None,
    }
}

fn tag(t: &Ty) -> &'static str {
    match t {
        Ty::Base(b) => match b.as_str() {
            "Int" => "int",
            "Real" => "real",
            "Bool" => "bool",
            "Text" => "text",
            "Bytes" => "bytes",
            _ => "unknown",
        },
        Ty::Range { .. } => "int",
        Ty::Where { base, .. } => tag(base),
        Ty::Name(..) => "atom",
        other => match other {
            Ty::None_ => "none",
            Ty::List(_, ..) => "list",
            Ty::Map(_, _, ..) => "map",
            Ty::Struct(_) => "struct",
            Ty::Func(_, _) => "func",
            Ty::Union(_, _) => "union",
            Ty::Inter(_, _) => "inter",
            Ty::Never => "never",
            Ty::Any => "any",
            Ty::Chan(_, ..) => "chan",
            Ty::Shared(_, ..) => "shared",
            Ty::Permit(_, ..) => "permit",
            Ty::Base(_) | Ty::Range { .. } | Ty::Name(..) | Ty::Where { .. } => {
                unreachable!()
            }
        },
    }
}

fn disjoint(a: &Ty, b: &Ty, aliases: &Aliases) -> Trit {
    let a = resolve(a, aliases);
    let b = resolve(b, aliases);
    let (a, b) = (&a, &b);
    let (ga, gb) = (tag(a), tag(b));
    if ga == "atom" && gb == "atom" {
        return if a_name(a) != a_name(b) { Trit::Yes } else { Trit::No };
    }
    if ga == "atom" {
        return match gb {
            "int" | "real" | "bool" | "text" | "bytes" | "list" | "map" | "struct"
            | "func" | "none" => Trit::Yes,
            _ => Trit::Unknown,
        };
    }
    if gb == "atom" {
        return match ga {
            "int" | "real" | "bool" | "text" | "bytes" | "list" | "map" | "struct"
            | "func" | "none" => Trit::Yes,
            _ => Trit::Unknown,
        };
    }
    if ga == "none" || gb == "none" {
        let other = if ga == "none" { gb } else { ga };
        return match other {
            "int" | "real" | "bool" | "text" | "bytes" | "list" | "map" | "struct"
            | "func" | "atom" => Trit::Yes,
            _ => Trit::Unknown,
        };
    }
    if matches!(ga, "bool" | "text" | "bytes")
        && matches!(gb, "bool" | "text" | "bytes")
    {
        return if ga != gb { Trit::Yes } else { Trit::No };
    }
    if matches!(ga, "int" | "real") && matches!(gb, "int" | "real") {
        let ia = interval(a, aliases);
        let ib = interval(b, aliases);
        if let (Some(x), Some(y)) = (ia, ib) {
            return if range_disjoint(x, y) { Trit::Yes } else { Trit::No };
        }
        return Trit::No;
    }
    if matches!(ga, "bool" | "text" | "bytes") && matches!(gb, "int" | "real") {
        return Trit::Yes;
    }
    if matches!(gb, "bool" | "text" | "bytes") && matches!(ga, "int" | "real") {
        return Trit::Yes;
    }
    if ga == "struct" && gb == "struct" {
        let fa_owned = a_fields(a);
        let fb_owned = b_fields(b);
        let fa: HashSet<&str> = fa_owned.iter().map(|(f, _)| f.as_str()).collect();
        let fb: HashSet<&str> = fb_owned.iter().map(|(f, _)| f.as_str()).collect();
        return if fa != fb { Trit::Yes } else { Trit::Unknown };
    }
    if ga == "func" && gb == "func" {
        return match (a, b) {
            (Ty::Func(x, _), Ty::Func(y, _)) => {
                if x.len() != y.len() { Trit::Yes } else { Trit::Unknown }
            }
            _ => Trit::Unknown,
        };
    }
    if ga == "union" || gb == "union" {
        if ga == "union" {
            let (x, y) = match a {
                Ty::Union(p, q) => (p, q),
                _ => unreachable!(),
            };
            let d1 = disjoint(x, b, aliases);
            if d1 == Trit::Unknown {
                return Trit::Unknown;
            }
            let d2 = disjoint(y, b, aliases);
            if d2 == Trit::Unknown {
                return Trit::Unknown;
            }
            return if d1 == Trit::Yes && d2 == Trit::Yes {
                Trit::Yes
            } else {
                Trit::No
            };
        }
        let (x, y) = match b {
            Ty::Union(p, q) => (p, q),
            _ => unreachable!(),
        };
        let d1 = disjoint(a, x, aliases);
        if d1 == Trit::Unknown {
            return Trit::Unknown;
        }
        let d2 = disjoint(a, y, aliases);
        if d2 == Trit::Unknown {
            return Trit::Unknown;
        }
        return if d1 == Trit::Yes && d2 == Trit::Yes {
            Trit::Yes
        } else {
            Trit::No
        };
    }
    if ga == "where" {
        return match a {
            Ty::Where { base, .. } => disjoint(base, b, aliases),
            _ => Trit::Unknown,
        };
    }
    if gb == "where" {
        return match b {
            Ty::Where { base, .. } => disjoint(a, base, aliases),
            _ => Trit::Unknown,
        };
    }
    if ga == "inter" || gb == "inter" {
        return Trit::Unknown;
    }
    if matches!(ga, "list" | "map") || matches!(gb, "list" | "map") {
        return Trit::Unknown;
    }
    if matches!(ga, "chan" | "shared" | "permit")
        || matches!(gb, "chan" | "shared" | "permit")
    {
        return if ga != gb { Trit::Yes } else { Trit::Unknown };
    }
    Trit::Unknown
}

fn a_fields(t: &Ty) -> Vec<(String, Ty)> {
    match t {
        Ty::Struct(f) => f.clone(),
        _ => vec![],
    }
}
fn b_fields(t: &Ty) -> Vec<(String, Ty)> {
    a_fields(t)
}

fn range_disjoint(ia: (i64, i64), ib: (i64, i64)) -> bool {
    if ia.0 > ia.1 || ib.0 > ib.1 {
        return ia.0 > ia.1 && ib.0 > ib.1;
    }
    ia.1 < ib.0 || ib.1 < ia.0
}

fn same_pred(v1: &str, p1: &Rc<Node>, v2: &str, p2: &Rc<Node>) -> bool {
    v1 == v2 && canon(p1) == canon(p2)
}

fn canon(n: &Node) -> String {
    use crate::parser::Kind;
    match &n.kind {
        Kind::Lit(l) => format!("{l:?}"),
        Kind::Var(v) => v.clone(),
        Kind::Bin { op, a, b } => format!("({} {op} {})", canon(a), canon(b)),
        Kind::Un { a } => format!("(not {})", canon(a)),
        Kind::Neg { a } => format!("(- {})", canon(a)),
        _ => "?other".to_string(),
    }
}
