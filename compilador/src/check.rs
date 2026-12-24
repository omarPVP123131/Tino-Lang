//! Chequeo del RFC 0002 — reglas Lit/Var/Sub/Check/Error con todos los
//! errores por corrida (seccion 8) y mensajes identicos a spec/tino_spec.py.

use crate::parser::{Item, Kind, Lit, Node};
use crate::types::{
    self, choose_size, render as render_ty, resolve, subset3, Aliases, Trit, Ty,
};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug)]
pub struct StaticError {
    pub msg: String,
    pub line: usize,
    pub col: usize,
    pub length: usize,
    pub note: Option<String>,
    pub help: Option<String>,
}

impl StaticError {
    fn new(msg: String, line: usize, col: usize, length: usize) -> StaticError {
        StaticError { msg, line, col, length, note: None, help: None }
    }
}

/// Renderiza igual que render_static de spec/tino_spec.py (seccion 8).
pub fn render(err: &StaticError, filename: &str, src_lines: &[&str]) -> String {
    let mut out = String::new();
    out.push_str(&format!("error: {}\n", err.msg));
    out.push_str(&format!("  --> {}:{}:{}\n", filename, err.line, err.col));
    out.push_str("   |\n");
    if err.line >= 1 && err.line <= src_lines.len() {
        let src = src_lines[err.line - 1];
        out.push_str(&format!("{:>3} | {}\n", err.line, src));
        let pad = " ".repeat(err.col.saturating_sub(1));
        out.push_str(&format!("   | {}{}\n", pad, "^".repeat(err.length.max(1))));
    }
    if let Some(n) = &err.note {
        out.push_str(&format!("   = note: {n}\n"));
    }
    if let Some(h) = &err.help {
        out.push_str(&format!("   = help: {h}\n"));
    }
    out.pop(); // sin el \n final: eprintln! lo agrega
    out
}

// 16 palabras del RFC 0001 §3 (0002 §1) + preludio no sombreable
const RESERVED: [&str; 26] = [
    "if", "else", "each", "in", "while", "loop", "return", "stop", "skip",
    "change", "cases", "other", "where", "not", "and", "or",
    "true", "false", "none", "Int", "Real", "Bool", "Text", "Bytes", "Never",
    "Any",
];

pub fn is_reserved(name: &str) -> bool {
    RESERVED.contains(&name)
}

struct Checker<'a> {
    aliases: &'a Aliases,
    atoms: &'a HashSet<String>,
    atom_ids: &'a HashMap<String, i64>,
}

type Env = HashMap<String, Ty>;

impl<'a> Checker<'a> {
    fn check_type(
        &self,
        t: &Ty,
        statics: &mut Vec<StaticError>,
    ) -> Result<(), StaticError> {
        match t {
            Ty::Name(n, line, col) => {
                if self.aliases.contains_key(n) {
                    return Ok(());
                }
                let mut e = StaticError::new(
                    format!("unknown type '{n}'"),
                    *line,
                    *col,
                    n.len(),
                );
                e.help = Some("define it first with Name = ...".to_string());
                return Err(e);
            }
            Ty::Union(a, b) => {
                self.check_union_operand(a, statics)?;
                self.check_union_operand(b, statics)?;
                Ok(())
            }
            Ty::Where { var, base, pred } => {
                self.check_type(base, statics)?;
                let mut env = Env::new();
                env.insert(var.clone(), (**base).clone());
                let pt = self.check_expr(pred, &env, statics)?;
                if !matches!(&pt, Ty::Base(b) if b == "Bool") {
                    return Err(StaticError::new(
                        "where predicate must be Bool".to_string(),
                        pred.line,
                        pred.col,
                        1,
                    ));
                }
                Ok(())
            }
            _ => {
                for field in ["a", "b", "base", "elem", "key", "val", "ret"] {
                    if let Some(child) = child_of(t, field) {
                        self.check_type(child, statics)?;
                    }
                }
                if let Ty::Struct(fields) = t {
                    for (_f, ft) in fields {
                        self.check_type(ft, statics)?;
                    }
                }
                if let Ty::Func(args, ret) = t {
                    for a in args {
                        self.check_type(a, statics)?;
                    }
                    self.check_type(ret, statics)?;
                }
                Ok(())
            }
        }
    }

    fn check_union_operand(
        &self,
        t: &Ty,
        statics: &mut Vec<StaticError>,
    ) -> Result<(), StaticError> {
        if let Ty::Name(n, _, _) = t {
            if !self.aliases.contains_key(n) {
                return Ok(()); // atomo de variante
            }
        }
        if matches!(t, Ty::Union(_, _)) {
            return self.check_type(t, statics);
        }
        self.check_type(t, statics)
    }

    fn check_expr(
        &self,
        e: &Node,
        env: &Env,
        statics: &mut Vec<StaticError>,
    ) -> Result<Ty, StaticError> {
        if let Some(t) = e.ty.borrow().clone() {
            return Ok(t);
        }
        let t = self._check_expr(e, env, statics)?;
        e.ty.replace(Some(t.clone()));
        Ok(t)
    }

    fn _check_expr(
        &self,
        e: &Node,
        env: &Env,
        statics: &mut Vec<StaticError>,
    ) -> Result<Ty, StaticError> {
        match &e.kind {
            Kind::Lit(l) => Ok(match l {
                Lit::Bool(_) => Ty::Base("Bool".into()),
                Lit::Int(v) => Ty::Range { lo: *v, hi: *v, closed: true },
                Lit::Float(_) => Ty::Base("Real".into()),
                Lit::Text(_) => Ty::Base("Text".into()),
                Lit::Bytes(_) => Ty::Base("Bytes".into()),
                Lit::None_ => Ty::None_,
            }),
            Kind::Var(name) => {
                if let Some(t) = env.get(name) {
                    return Ok(t.clone());
                }
                if self.aliases.contains_key(name) {
                    let mut err = StaticError::new(
                        format!("'{name}' is a type, not a value"),
                        e.line,
                        e.col,
                        name.len(),
                    );
                    err.note =
                        Some("types cannot be used as values".to_string());
                    return Err(err);
                }
                if self.atoms.contains(name) {
                    return Ok(Ty::Name(name.clone(), e.line, e.col));
                }
                let mut err = StaticError::new(
                    format!("unknown name '{name}'"),
                    e.line,
                    e.col,
                    name.len(),
                );
                err.help =
                    Some("declare it or check the spelling".to_string());
                Err(err)
            }
            Kind::Un { a } => {
                let ta = self.check_expr(a, env, statics)?;
                let boolt = Ty::Base("Bool".into());
                let tab = bounds_ty(&ta, self.atom_ids, self.aliases);
                match subset3(&tab, &boolt, self.aliases) {
                    Trit::No => Err(type_mismatch(
                        a,
                        &ta,
                        &boolt,
                        self.aliases,
                        Some("'not' needs Bool".to_string()),
                    )),
                    Trit::Unknown => {
                        a.guard.replace(Some(resolve(&boolt, self.aliases)));
                        Ok(boolt)
                    }
                    Trit::Yes => Ok(boolt),
                }
            }
            Kind::Neg { a } => {
                let ta = self.check_expr(a, env, statics)?;
                if is_intish(&ta, self.aliases) {
                    return Ok(match &ta {
                        Ty::Range { lo, hi, closed } => Ty::Range {
                            lo: -hi,
                            hi: -lo,
                            closed: *closed,
                        },
                        other => other.clone(),
                    });
                }
                if is_realish(&ta, self.aliases) {
                    return Ok(Ty::Base("Real".into()));
                }
                Err(type_mismatch(
                    a,
                    &ta,
                    &Ty::Base("Int".into()),
                    self.aliases,
                    Some("unary '-' needs a number".to_string()),
                ))
            }
            Kind::Bin { .. } => self.check_bin(e, env, statics),
            Kind::In { a, ty } => {
                self.check_expr(a, env, statics)?;
                self.check_type(ty, statics)?;
                // pertenencia decidible ahora (solo) o en runtime
                let ab = bounds_ty(&a.ty(), self.atom_ids, self.aliases);
                let r = subset3(&ab, ty, self.aliases);
                match r {
                    Trit::Yes => e.infold.set(Some(true)),
                    Trit::No => e.infold.set(Some(false)),
                    Trit::Unknown => e.infold.set(None),
                }
                Ok(Ty::Base("Bool".into()))
            }
            Kind::Index { a, idx } => {
                let ta = self.check_expr(a, env, statics)?;
                let ti = self.check_expr(idx, env, statics)?;
                let tares = resolve(&ta, self.aliases);
                let intt = Ty::Base("Int".into());
                match &tares {
                    Ty::List(elem) => {
                        let tib = bounds_ty(&ti, self.atom_ids, self.aliases);
                        match subset3(&tib, &intt, self.aliases) {
                            Trit::No => {
                                return Err(type_mismatch(
                                    idx,
                                    &ti,
                                    &intt,
                                    self.aliases,
                                    Some(
                                        "list index must be Int".to_string(),
                                    ),
                                ));
                            }
                            Trit::Unknown => {
                                idx.guard.replace(Some(resolve(
                                    &intt,
                                    self.aliases,
                                )));
                            }
                            Trit::Yes => {}
                        }
                        Ok((**elem).clone())
                    }
                    Ty::Map(k, v) => {
                        let tib = bounds_ty(&ti, self.atom_ids, self.aliases);
                        match subset3(&tib, k, self.aliases) {
                            Trit::No => {
                                return Err(type_mismatch(
                                    idx,
                                    &ti,
                                    k,
                                    self.aliases,
                                    Some(
                                        "map key does not fit the key type"
                                            .to_string(),
                                    ),
                                ));
                            }
                            Trit::Unknown => {
                                idx.guard
                                    .replace(Some(resolve(k, self.aliases)));
                            }
                            Trit::Yes => {}
                        }
                        Ok(Ty::union((**v).clone(), Ty::None_))
                    }
                    _ => Err(type_mismatch(
                        a,
                        &ta,
                        &Ty::List(Box::new(Ty::Any)),
                        self.aliases,
                        Some("only lists and maps can be indexed".to_string()),
                    )),
                }
            }
            Kind::Field { a, name } => {
                let ta = self.check_expr(a, env, statics)?;
                let tares = resolve(&ta, self.aliases);
                if name == "len" {
                    let ok = matches!(&tares, Ty::List(_) | Ty::Map(_, _))
                        || matches!(&tares, Ty::Base(b) if b == "Text");
                    if ok {
                        return Ok(Ty::Base("Int".into()));
                    }
                    return Err(type_mismatch(
                        a,
                        &ta,
                        &Ty::List(Box::new(Ty::Any)),
                        self.aliases,
                        Some("'len' needs a list, map or Text".to_string()),
                    ));
                }
                if let Ty::Struct(fields) = &tares {
                    for (f, ft) in fields {
                        if f == name {
                            return Ok(ft.clone());
                        }
                    }
                    let mut err = StaticError::new(
                        format!("struct has no field '{name}'"),
                        e.line,
                        e.col,
                        name.len(),
                    );
                    let names: Vec<String> =
                        fields.iter().map(|(f, _)| f.clone()).collect();
                    err.note = Some(format!("fields: {}", names.join(", ")));
                    return Err(err);
                }
                Err(type_mismatch(
                    a,
                    &ta,
                    &Ty::Struct(vec![]),
                    self.aliases,
                    Some("field access needs a struct".to_string()),
                ))
            }
            Kind::Ctor { name, args } => {
                let Some(decl) = self.aliases.get(name) else {
                    let mut err = StaticError::new(
                        format!("unknown type '{name}' as constructor"),
                        e.line,
                        e.col,
                        name.len(),
                    );
                    err.help = Some(
                        "define the struct first: Name = (field: Type, ...)"
                            .to_string(),
                    );
                    return Err(err);
                };
                let tdef = resolve(decl, self.aliases);
                let Ty::Struct(want_fields) = &tdef else {
                    return Err(StaticError::new(
                        format!("'{name}' is not a struct type"),
                        e.line,
                        e.col,
                        name.len(),
                    ));
                };
                let want: HashMap<&str, &Ty> =
                    want_fields.iter().map(|(f, t)| (f.as_str(), t)).collect();
                let field_names: Vec<String> =
                    want_fields.iter().map(|(f, _)| f.clone()).collect();
                let mut seen: HashSet<&str> = HashSet::new();
                for arg in args {
                    if !seen.insert(arg.name.as_str()) {
                        statics.push(StaticError::new(
                            format!("duplicate field '{}'", arg.name),
                            arg.line,
                            arg.col,
                            arg.len,
                        ));
                        continue;
                    }
                    let Some(wt) = want.get(arg.name.as_str()) else {
                        statics.push(StaticError::new(
                            format!("struct '{name}' has no field '{}'",
                                    arg.name),
                            arg.line,
                            arg.col,
                            arg.len,
                        ));
                        let mut err = StaticError::new(String::new(), 1, 1, 1);
                        err.note =
                            Some(format!("fields: {}", field_names.join(", ")));
                        // nota pegada al error anterior (formato spec)
                        if let Some(last) = statics.last_mut() {
                            last.note = err.note;
                        }
                        continue;
                    };
                    let ft = self.check_expr(&arg.v, env, statics)?;
                    let ftb = bounds_ty(&ft, self.atom_ids, self.aliases);
                    match subset3(&ftb, wt, self.aliases) {
                        Trit::No => {
                            statics.push(type_mismatch(
                                &arg.v,
                                &ft,
                                wt,
                                self.aliases,
                                None,
                            ));
                        }
                        Trit::Unknown => {
                            arg.v.guard.replace(Some(Ty::clone(wt)));
                        }
                        Trit::Yes => {}
                    }
                }
                for f in &field_names {
                    if !seen.contains(f.as_str()) {
                        let mut err = StaticError::new(
                            format!("missing field '{f}'"),
                            e.line,
                            e.col,
                            name.len(),
                        );
                        err.note =
                            Some(format!("fields: {}", field_names.join(", ")));
                        return Err(err);
                    }
                }
                Ok(tdef)
            }
            Kind::List { elems } => {
                if elems.is_empty() {
                    return Ok(Ty::List(Box::new(Ty::Never)));
                }
                let mut types = Vec::new();
                for x in elems {
                    types.push(self.check_expr(x, env, statics)?);
                }
                let mut u = types[0].clone();
                for t in types.iter().skip(1) {
                    u = Ty::union(u, t.clone());
                }
                for x in elems {
                    let xt = x.ty();
                    let xtb = bounds_ty(&xt, self.atom_ids, self.aliases);
                    if subset3(&xtb, &u, self.aliases) == Trit::Unknown {
                        x.guard.replace(Some(u.clone()));
                    }
                }
                Ok(Ty::List(Box::new(u)))
            }
            Kind::Map { pairs } => {
                if pairs.is_empty() {
                    return Ok(Ty::Map(Box::new(Ty::Never), Box::new(Ty::Never)));
                }
                let mut kt: Option<Ty> = None;
                let mut vt: Option<Ty> = None;
                for (kx, vx) in pairs {
                    let tk = self.check_expr(kx, env, statics)?;
                    let tv = self.check_expr(vx, env, statics)?;
                    kt = Some(match kt {
                        None => tk,
                        Some(prev) => Ty::union(prev, tk),
                    });
                    vt = Some(match vt {
                        None => tv,
                        Some(prev) => Ty::union(prev, tv),
                    });
                }
                let kt = kt.unwrap();
                let vt = vt.unwrap();
                for (kx, vx) in pairs {
                    let kxb = bounds_ty(&kx.ty(), self.atom_ids, self.aliases);
                    if subset3(&kxb, &kt, self.aliases) == Trit::Unknown {
                        kx.guard.replace(Some(kt.clone()));
                    }
                    let vxb = bounds_ty(&vx.ty(), self.atom_ids, self.aliases);
                    if subset3(&vxb, &vt, self.aliases) == Trit::Unknown {
                        vx.guard.replace(Some(vt.clone()));
                    }
                }
                Ok(Ty::Map(Box::new(kt), Box::new(vt)))
            }
        }
    }

    fn check_bin(
        &self,
        e: &Node,
        env: &Env,
        statics: &mut Vec<StaticError>,
    ) -> Result<Ty, StaticError> {
        let (op, a, b) = match &e.kind {
            Kind::Bin { op, a, b } => (op.clone(), a, b),
            _ => unreachable!(),
        };
        let ta = self.check_expr(a, env, statics)?;
        let tb = self.check_expr(b, env, statics)?;
        let boolt = Ty::Base("Bool".into());

        if op == "and" || op == "or" {
            if op == "or"
                && has_none(&ta, self.aliases)
                && !is_bool(&ta, self.aliases)
            {
                // modo respaldo: el resultado puede ensancharse a la union
                e.or_fallback.set(true);
                let inner = strip_none(&ta, self.aliases);
                let tbb = bounds_ty(&tb, self.atom_ids, self.aliases);
                let r = subset3(&tbb, &inner, self.aliases);
                if r == Trit::Yes {
                    return Ok(inner);
                }
                return Ok(Ty::union(inner, tb));
            }
            for (side, node) in [(&ta, a), (&tb, b)] {
                let sb = bounds_ty(side, self.atom_ids, self.aliases);
                match subset3(&sb, &boolt, self.aliases) {
                    Trit::No => {
                        return Err(type_mismatch(
                            node,
                            side,
                            &boolt,
                            self.aliases,
                            Some(format!("'{op}' needs Bool")),
                        ));
                    }
                    Trit::Unknown => {
                        node.guard.replace(Some(resolve(&boolt, self.aliases)));
                    }
                    Trit::Yes => {}
                }
            }
            return Ok(boolt);
        }
        if op == "==" || op == "<>" {
            return Ok(boolt); // igualdad siempre permitida
        }
        if matches!(op.as_str(), "<" | "<=" | ">" | ">=") {
            if subset3(&ta, &tb, self.aliases) == Trit::No
                && subset3(&tb, &ta, self.aliases) == Trit::No
            {
                return Err(type_mismatch(
                    b,
                    &tb,
                    &ta,
                    self.aliases,
                    Some("comparison between values that can never meet".to_string()),
                ));
            }
            return Ok(boolt);
        }
        if matches!(op.as_str(), "+" | "-" | "*" | "/" | "%") {
            if op == "+" && is_text(&ta, self.aliases) && is_text(&tb, self.aliases)
            {
                return Ok(Ty::Base("Text".into()));
            }
            let realish_either = is_realish(&ta, self.aliases)
                || is_realish(&tb, self.aliases);
            let numish_both = is_numish(&ta, self.aliases)
                && is_numish(&tb, self.aliases);
            if realish_either && numish_both {
                let cond1 = is_real_only(&ta, self.aliases)
                    || is_real_only(&tb, self.aliases)
                    || (is_realish(&ta, self.aliases)
                        && is_realish(&tb, self.aliases));
                if cond1 {
                    let cond2 = !(is_intish(&ta, self.aliases)
                        && is_intish(&tb, self.aliases))
                        || is_real_only(&ta, self.aliases)
                        || is_real_only(&tb, self.aliases);
                    if cond2 {
                        return Ok(Ty::Base("Real".into()));
                    }
                }
            }
            if is_intish(&ta, self.aliases) && is_intish(&tb, self.aliases) {
                let ia = types::interval(&ta, self.aliases);
                let ib = types::interval(&tb, self.aliases);
                if let (Some(ia), Some(ib)) = (ia, ib) {
                    if let Some(res) = int_op_bounds(&op, ia, ib) {
                        return Ok(Ty::Range {
                            lo: res.0,
                            hi: res.1,
                            closed: true,
                        });
                    }
                }
                let sa = choose_size(&ta, self.aliases);
                let sb = choose_size(&tb, self.aliases);
                let bits = sa.0.max(sb.0);
                if sa.4 && sb.4 {
                    return Ok(Ty::Range {
                        lo: 0,
                        hi: ((1u64 << bits) - 1) as i64,
                        closed: true,
                    });
                }
                return Ok(Ty::Range {
                    lo: -(1i64 << (bits - 1)),
                    hi: (1i64 << (bits - 1)) - 1,
                    closed: true,
                });
            }
            return Err(type_mismatch(
                b,
                &tb,
                &ta,
                self.aliases,
                Some(format!("'{op}' needs numbers or Text (+)")),
            ));
        }
        let mut err = StaticError::new(
            format!("unknown operator '{op}'"),
            e.line,
            e.col,
            1,
        );
        err.note = None;
        Err(err)
    }
}

fn child_of<'t>(t: &'t Ty, field: &str) -> Option<&'t Ty> {
    match (field, t) {
        ("a", Ty::Union(x, _)) | ("a", Ty::Inter(x, _)) => Some(x),
        ("b", Ty::Union(_, y)) | ("b", Ty::Inter(_, y)) => Some(y),
        ("base", Ty::Where { base, .. }) => Some(base),
        ("elem", Ty::List(x)) => Some(x),
        ("key", Ty::Map(k, _)) => Some(k),
        ("val", Ty::Map(_, v)) => Some(v),
        ("ret", Ty::Func(_, r)) => Some(r),
        _ => None,
    }
}

fn type_mismatch(
    node: &Node,
    got: &Ty,
    want: &Ty,
    aliases: &Aliases,
    note: Option<String>,
) -> StaticError {
    let note = note.unwrap_or_else(|| {
        format!(
            "{} and {} share no value",
            render_ty(got, aliases, true),
            render_ty(want, aliases, true)
        )
    });
    StaticError {
        msg: format!(
            "{} cannot be a value of {}",
            render_ty(got, aliases, true),
            render_ty(want, aliases, true)
        ),
        line: node.line,
        col: node.col,
        length: 1,
        note: Some(note),
        help: None,
    }
}

fn is_bool(t: &Ty, aliases: &Aliases) -> bool {
    matches!(resolve(t, aliases), Ty::Base(b) if b == "Bool")
}
fn is_text(t: &Ty, aliases: &Aliases) -> bool {
    matches!(resolve(t, aliases), Ty::Base(b) if b == "Text")
}
fn is_intish(t: &Ty, aliases: &Aliases) -> bool {
    match resolve(t, aliases) {
        Ty::Range { .. } => true,
        Ty::Base(b) => b == "Int",
        Ty::Where { base, .. } => is_intish(&base, aliases),
        Ty::Union(a, b) => is_intish(&a, aliases) && is_intish(&b, aliases),
        Ty::None_ => true,
        _ => false,
    }
}
fn is_real_only(t: &Ty, aliases: &Aliases) -> bool {
    matches!(resolve(t, aliases), Ty::Base(b) if b == "Real")
}
fn is_realish(t: &Ty, aliases: &Aliases) -> bool {
    match resolve(t, aliases) {
        Ty::Base(b) => b == "Real" || b == "Int",
        Ty::Range { .. } => true,
        Ty::Where { base, .. } => is_realish(&base, aliases),
        _ => false,
    }
}
fn is_numish(t: &Ty, aliases: &Aliases) -> bool {
    is_realish(t, aliases)
}
fn has_none(t: &Ty, aliases: &Aliases) -> bool {
    match resolve(t, aliases) {
        Ty::None_ => true,
        Ty::Union(a, b) => has_none(&a, aliases) || has_none(&b, aliases),
        _ => false,
    }
}
fn strip_none(t: &Ty, aliases: &Aliases) -> Ty {
    let t = resolve(t, aliases);
    match t {
        Ty::None_ => Ty::Never,
        Ty::Union(a, b) => {
            if has_none(&a, aliases) {
                Ty::union(strip_none(&a, aliases), *b)
            } else {
                Ty::union(*a, strip_none(&b, aliases))
            }
        }
        other => other,
    }
}

fn int_op_bounds(op: &str, ia: (i64, i64), ib: (i64, i64)) -> Option<(i64, i64)> {
    let (a0, a1) = ia;
    let (b0, b1) = ib;
    match op {
        "+" => Some((a0 + b0, a1 + b1)),
        "-" => Some((a0 - b1, a1 - b0)),
        "*" => {
            let vals = [a0 * b0, a0 * b1, a1 * b0, a1 * b1];
            Some((vals.iter().min().copied()?, vals.iter().max().copied()?))
        }
        "/" => {
            if b0 <= 0 && 0 <= b1 {
                return None;
            }
            let mut vals = Vec::new();
            for a in [a0, a1] {
                for b in [b0, b1] {
                    let q = a.abs().wrapping_div(b.abs());
                    vals.push(if (a < 0) == (b < 0) { q } else { -q });
                }
            }
            Some((vals.iter().min().copied()?, vals.iter().max().copied()?))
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

/// Limites [lo,hi] de un valor, como los construye spec (siempre enteros).
/// Los atomos usan su id global en orden de declaracion.
fn bounds_ty(t: &Ty, atom_ids: &HashMap<String, i64>, aliases: &Aliases) -> Ty {
    let r = resolve(t, aliases);
    match &r {
        Ty::Range { .. } => r.clone(),
        Ty::Name(n, _, _) => {
            let id = atom_ids.get(n).copied().unwrap_or(0);
            Ty::Range { lo: id, hi: id, closed: true }
        }
        _ => r,
    }
}

/// Ids de atomos en orden de declaracion (como spec al construir los tipos).
fn collect_atom_ids(items: &[Item], aliases: &Aliases) -> HashMap<String, i64> {
    let mut ids: HashMap<String, i64> = HashMap::new();
    let mut next: i64 = 0;
    fn walk(t: &Ty, aliases: &Aliases, ids: &mut HashMap<String, i64>,
             next: &mut i64, seen: &mut HashSet<String>) {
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
            Ty::List(e) => walk(e, aliases, ids, next, seen),
            Ty::Map(k, v) => {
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

/// Sustituye los nombres de atomos por su rango [id, id] dentro de un tipo.
fn expand_atom_arms(t: &Ty, atom_ids: &HashMap<String, i64>) -> Ty {
    match t {
        Ty::Name(n, line, col) => {
            if let Some(&id) = atom_ids.get(n) {
                Ty::Range { lo: id, hi: id, closed: true }
            } else {
                Ty::Name(n.clone(), *line, *col)
            }
        }
        Ty::Union(a, b) => Ty::Union(
            Box::new(expand_atom_arms(a, atom_ids)),
            Box::new(expand_atom_arms(b, atom_ids)),
        ),
        Ty::Inter(a, b) => Ty::Inter(
            Box::new(expand_atom_arms(a, atom_ids)),
            Box::new(expand_atom_arms(b, atom_ids)),
        ),
        Ty::Where { base, pred, var } => Ty::Where {
            base: Box::new(expand_atom_arms(base, atom_ids)),
            pred: pred.clone(),
            var: var.clone(),
        },
        Ty::List(e) => Ty::List(Box::new(expand_atom_arms(e, atom_ids))),
        Ty::Map(k, v) => Ty::Map(
            Box::new(expand_atom_arms(k, atom_ids)),
            Box::new(expand_atom_arms(v, atom_ids)),
        ),
        Ty::Struct(fields) => Ty::Struct(
            fields
                .iter()
                .map(|(f, ft)| (f.clone(), expand_atom_arms(ft, atom_ids)))
                .collect(),
        ),
        Ty::Func(args, ret) => Ty::Func(
            args.iter().map(|a| expand_atom_arms(a, atom_ids)).collect(),
            Box::new(expand_atom_arms(ret, atom_ids)),
        ),
        other => other.clone(),
    }
}

fn collect_atoms(aliases: &Aliases) -> HashSet<String> {
    let mut found = HashSet::new();
    let mut seen: HashSet<String> = HashSet::new();
    fn walk(t: &Ty, aliases: &Aliases, found: &mut HashSet<String>,
             seen: &mut HashSet<String>) {
        match t {
            Ty::Name(n, _, _) => {
                if let Some(inner) = aliases.get(n) {
                    if seen.insert(n.clone()) {
                        walk(inner, aliases, found, seen);
                    }
                } else {
                    found.insert(n.clone());
                }
            }
            Ty::Union(a, b) => {
                walk(a, aliases, found, seen);
                walk(b, aliases, found, seen);
            }
            Ty::Where { base, .. } => walk(base, aliases, found, seen),
            Ty::List(e) => walk(e, aliases, found, seen),
            Ty::Map(k, v) => {
                walk(k, aliases, found, seen);
                walk(v, aliases, found, seen);
            }
            Ty::Struct(fields) => {
                for (_f, ft) in fields {
                    walk(ft, aliases, found, seen);
                }
            }
            Ty::Func(args, ret) => {
                for a in args {
                    walk(a, aliases, found, seen);
                }
                walk(ret, aliases, found, seen);
            }
            Ty::Inter(a, b) => {
                walk(a, aliases, found, seen);
                walk(b, aliases, found, seen);
            }
            _ => {}
        }
    }
    for t in aliases.values() {
        walk(t, aliases, &mut found, &mut seen);
    }
    found
}

/// El camino completo de spec/tino_spec.py::run_source en cuatro pasadas.
pub fn run(
    src: &str,
) -> (Vec<Node>, Vec<StaticError>, Aliases, HashMap<String, i64>) {
    let mut statics: Vec<StaticError> = Vec::new();
    let items = match crate::parser::parse(src) {
        Ok(items) => items,
        Err(e) => {
            statics.push(e);
            vec![]
        }
    };

    // pase 1: registrar todos los nombres (referencias hacia adelante)
    let mut aliases: Aliases = HashMap::new();
    for it in &items {
        if let Item::Decl { name, ty, line, col } = it {
            if aliases.contains_key(name) {
                statics.push(StaticError::new(
                    format!("type '{name}' is already defined"),
                    *line,
                    *col,
                    name.len(),
                ));
                continue;
            }
            aliases.insert(name.clone(), ty.clone());
        }
    }

    // pase 2: atomos de variantes (nombres + ids en orden de declaracion)
    let atoms = collect_atoms(&aliases);
    let atom_ids = collect_atom_ids(&items, &aliases);

    // pase 2.5: los brazos de variantes se guardan como su rango [id, id]
    // (spec guarda el valor en el tipo; asi `Red in Color` decide sin runtime)
    {
        let keys: Vec<String> = aliases.keys().cloned().collect();
        for k in keys {
            let t = aliases[&k].clone();
            let t = expand_atom_arms(&t, &atom_ids);
            aliases.insert(k, t);
        }
    }

    // pase 3: validar los tipos declarados (y sus predicados where)
    let checker = Checker {
        aliases: &aliases,
        atoms: &atoms,
        atom_ids: &atom_ids,
    };
    for it in &items {
        if let Item::Decl { ty, .. } = it {
            if let Err(e) = checker.check_type(ty, &mut statics) {
                statics.push(e);
            }
        }
    }

    // pase 4: chequear las expresiones
    let mut exprs = Vec::new();
    let env = Env::new();
    for it in items {
        if let Item::Expr(e) = it {
            match checker.check_expr(&e, &env, &mut statics) {
                Ok(_t) => exprs.push(e),
                Err(err) => statics.push(err),
            }
        }
    }

    (exprs, statics, aliases, atom_ids)
}
