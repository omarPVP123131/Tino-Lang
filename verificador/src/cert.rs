//! Formato del certificado `TINO-CERT-1` y verificacion completa
//! (RFC 0006, secs. 1 y 5). Espejo de `_parse_cert`/`verify` de
//! `spec/tino_verifier.py`.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use tino::parser::Item;
use tino::types::{Aliases, Ty};
use crate::arith::{collect_atom_ids, CtxV};
use crate::replay::{
    build_cmap, clauses_value, collect_goals, enumerate_sites, replay, Env,
    FuncInfo, Site, V,
};

/// Fila `suma coeff*atom <= rhs`.
pub type Row = (BTreeMap<String, i128>, i128);
/// Clave de fila para comparar (sin orden del mapa).
pub type RowKey = (Vec<(String, i128)>, i128);

pub fn rowkey(r: &Row) -> RowKey {
    (
        r.0.iter().map(|(a, c)| (a.clone(), *c)).collect(),
        r.1,
    )
}

#[derive(Clone)]
pub struct Entry {
    pub kind: String,
    pub name: String,
    pub line: usize,
    pub col: usize,
    pub ctx: String,
    pub path: Vec<String>,
    pub goal: Row,
    pub hyps: Vec<(String, Row)>,
    pub weights: Vec<i128>,
}

impl Entry {
    pub fn key(&self) -> (String, String, usize, usize) {
        (self.kind.clone(), self.name.clone(), self.line, self.col)
    }
}

fn parse_row(s: &str) -> Result<Row, ()> {
    let (lhs, sep, rhs) = match s.find(" <= ") {
        Some(i) => (&s[..i], true, &s[i + 4..]),
        None => return Err(()),
    };
    let _ = sep;
    let r: i128 = rhs.parse().map_err(|_| ())?;
    let mut coeffs: BTreeMap<String, i128> = BTreeMap::new();
    if lhs.trim() != "0" {
        for term in lhs.split(' ') {
            let (cs, at) = match term.find('*') {
                Some(i) => (&term[..i], &term[i + 1..]),
                None => return Err(()),
            };
            if at.is_empty() {
                return Err(());
            }
            let c: i128 = cs.parse().map_err(|_| ())?;
            if c == 0 || coeffs.contains_key(at) {
                return Err(());
            }
            coeffs.insert(at.to_string(), c);
        }
    }
    Ok((coeffs, r))
}

/// Valida el formato de una decision de ruta (espejo de _v_dec_kind).
fn dec_kind_valid(d: &str) -> bool {
    let parts: Vec<&str> = d.split(':').collect();
    let int_ok = |s: &str| s.parse::<i64>().is_ok();
    match parts[0] {
        "if" => parts.len() == 3 && (parts[2] == "T" || parts[2] == "F") && int_ok(parts[1]),
        "while" | "loop" => parts.len() == 3 && parts[2] == "in" && int_ok(parts[1]),
        "cases" => parts.len() == 3 && int_ok(parts[1]) && int_ok(parts[2]),
        "fnlit" => parts.len() == 2 && int_ok(parts[1]),
        _ => false,
    }
}

/// Valida el formato de un origen de hipotesis (espejo de _v_origin).
fn origin_valid(o: &str) -> bool {
    if let Some(rest) = o.strip_prefix("clause:") {
        return !rest.is_empty();
    }
    if o.starts_with("branch:") {
        let p: Vec<&str> = o.split(':').collect();
        return p.len() == 3
            && (p[2] == "T" || p[2] == "F")
            && p[1].parse::<i64>().is_ok();
    }
    for pre in ["interval:", "fin:", "eps:"] {
        if let Some(rest) = o.strip_prefix(pre) {
            return !rest.is_empty();
        }
    }
    false
}

fn hexline(lines: &[String], i: usize, tag: &str) -> Result<Option<String>, ()> {
    let p = format!("{tag} ");
    let v = lines.get(i).and_then(|l| l.strip_prefix(&p)).ok_or(())?;
    if v == "none" && tag == "target-sha256" {
        return Ok(None);
    }
    if v.len() != 64
        || !v.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
    {
        return Err(());
    }
    Ok(Some(v.to_string()))
}

/// Analiza el certificado (espejo estricto de _parse_cert).
pub fn parse_cert(text: &str) -> Result<(String, Option<String>, Vec<Entry>), ()> {
    if !text.ends_with('\n') {
        return Err(());
    }
    let mut lines: Vec<String> = text.split('\n').map(|s| s.to_string()).collect();
    lines.pop();
    if lines.len() < 5 || lines[0] != "TINO-CERT-1" || lines[lines.len() - 1] != "end" {
        return Err(());
    }
    if lines.iter().any(|l| l.is_empty()) {
        return Err(());
    }
    let src_hash = hexline(&lines, 1, "source-sha256")?.unwrap();
    let tgt_hash = hexline(&lines, 2, "target-sha256")?;
    let n: i64 = lines[3]
        .strip_prefix("entries ")
        .ok_or(())?
        .parse()
        .map_err(|_| ())?;
    if n < 0 {
        return Err(());
    }
    let mut entries: Vec<Entry> = Vec::new();
    let mut i: usize = 4;
    for k in 0..n as usize {
        if i + 3 >= lines.len() || lines[i] != format!("entry e{k}") {
            return Err(());
        }
        let parts: Vec<&str> = lines[i + 1].split(' ').collect();
        if parts.len() != 4
            || parts[0] != "site"
            || !matches!(parts[1], "call" | "return" | "finproof" | "spawn")
        {
            return Err(());
        }
        let lc: Vec<&str> = parts[3].split(':').collect();
        if lc.len() != 2 {
            return Err(());
        }
        let ln: usize = lc[0].parse().map_err(|_| ())?;
        let col: usize = lc[1].parse().map_err(|_| ())?;
        let ptoks: Vec<&str> = lines[i + 2].split(' ').collect();
        if ptoks.len() < 2 || ptoks[0] != "path" {
            return Err(());
        }
        let ctx = ptoks[1].to_string();
        let decs: Vec<String> = ptoks[2..].iter().map(|s| s.to_string()).collect();
        for d in &decs {
            if !dec_kind_valid(d) {
                return Err(());
            }
        }
        if !lines[i + 3].starts_with("goal ") {
            return Err(());
        }
        let goal = parse_row(&lines[i + 3][5..])?;
        i += 4;
        let mut hyps: Vec<(String, Row)> = Vec::new();
        while i < lines.len() && lines[i].starts_with("hyp ") {
            let rest = &lines[i][4..];
            let (origin, row_s) = match rest.find(' ') {
                Some(j) => (&rest[..j], &rest[j + 1..]),
                None => return Err(()),
            };
            if !origin_valid(origin) {
                return Err(());
            }
            hyps.push((origin.to_string(), parse_row(row_s)?));
            i += 1;
        }
        if i >= lines.len() || !lines[i].starts_with("weights ") {
            return Err(());
        }
        let mut weights: Vec<i128> = Vec::new();
        for x in lines[i][8..].split(' ') {
            weights.push(x.parse().map_err(|_| ())?);
        }
        if weights.is_empty() {
            return Err(());
        }
        i += 1;
        entries.push(Entry {
            kind: parts[1].to_string(),
            name: parts[2].to_string(),
            line: ln,
            col,
            ctx,
            path: decs,
            goal,
            hyps,
            weights,
        });
    }
    if i != lines.len() - 1 {
        return Err(());
    }
    Ok((src_hash, tgt_hash, entries))
}

/// La combinacion Farkas deriva una contradiccion (espejo de _v_arith_ok):
/// pesos no negativos, el primero positivo, cada atomo suma 0 y el lado
/// derecho total es < 0, todo dentro de i128.
pub fn arith_ok(entry: &Entry) -> bool {
    let weights = &entry.weights;
    if weights.len() != 1 + entry.hyps.len() {
        return false;
    }
    if weights[0] <= 0 || weights.iter().any(|w| *w < 0) {
        return false;
    }
    let mut accs: HashMap<&str, i128> = HashMap::new();
    let mut acc_r: i128 = 0;
    let rows: Vec<&Row> = std::iter::once(&entry.goal)
        .chain(entry.hyps.iter().map(|(_, r)| r))
        .collect();
    for (idx, (c, r)) in rows.iter().enumerate() {
        let w = weights[idx];
        if w.abs() > i128::MAX {
            return false;
        }
        for (a, v) in c.iter() {
            let p = match w.checked_mul(*v) {
                Some(p) => p,
                None => return false,
            };
            if p.abs() > i128::MAX {
                return false;
            }
            let e = accs.entry(a.as_str()).or_insert(0);
            *e = match e.checked_add(p) {
                Some(x) => x,
                None => return false,
            };
            if e.abs() > i128::MAX {
                return false;
            }
        }
        let pr = match w.checked_mul(*r) {
            Some(x) => x,
            None => return false,
        };
        if pr.abs() > i128::MAX {
            return false;
        }
        acc_r = match acc_r.checked_add(pr) {
            Some(x) => x,
            None => return false,
        };
        if acc_r.abs() > i128::MAX {
            return false;
        }
    }
    accs.values().all(|v| *v == 0) && acc_r < 0
}

/// Indice de la primera hipotesis no fundamentada, o None (espejo de
/// _v_entry_grounded).
pub fn entry_grounded(
    entry: &Entry,
    exp_hyps: &HashSet<(String, RowKey)>,
) -> Option<usize> {
    for (i, (origin, row)) in entry.hyps.iter().enumerate() {
        if !exp_hyps.contains(&(origin.clone(), rowkey(row))) {
            return Some(i);
        }
    }
    None
}

// ------------------------------------------------------------ verificacion completa

fn parse_source(
    items: &[Item],
) -> (Aliases, HashMap<String, i64>, HashMap<String, FuncInfo<'_>>) {
    let mut aliases: Aliases = HashMap::new();
    for it in items {
        if let Item::Decl { name, ty, .. } = it {
            aliases.entry(name.clone()).or_insert_with(|| ty.clone());
        }
    }
    let atom_ids = collect_atom_ids(items, &aliases);
    let atoms_rev: HashMap<i64, String> =
        atom_ids.iter().map(|(k, x)| (*x, k.clone())).collect();
    let mut funcs: HashMap<String, FuncInfo> = HashMap::new();
    for it in items {
        if let Item::Fundef {
            name,
            params,
            ret,
            requires,
            ensures,
            body,
            line,
            col,
            ..
        } = it
        {
            funcs.insert(
                name.clone(),
                FuncInfo {
                    name: name.clone(),
                    params,
                    ret,
                    requires,
                    ensures,
                    body,
                    line: *line,
                    col: *col,
                },
            );
        }
    }
    drop(atoms_rev);
    (aliases, atom_ids, funcs)
}

/// Verifica un certificado. Ok(()) si verifica; Err(razon) si no
/// (mensajes de la seccion 5 del RFC 0006). Espejo de `verify`.
pub fn verify(
    cert_text: &str,
    source: &[u8],
    target: Option<&[u8]>,
) -> Result<(), String> {
    let (src_hash, tgt_hash, entries) =
        parse_cert(cert_text).map_err(|_| "malformed certificate".to_string())?;
    if tino::sha256::sha256_hex(source) != src_hash {
        return Err("source hash mismatch".to_string());
    }
    if let Some(t) = target {
        let ok = match &tgt_hash {
            Some(h) => tino::sha256::sha256_hex(t) == *h,
            None => false,
        };
        if !ok {
            return Err("target hash mismatch".to_string());
        }
    }
    let text = std::str::from_utf8(source)
        .map_err(|_| "malformed certificate".to_string())?;
    let items = tino::parser::parse(text)
        .map_err(|_| "malformed certificate".to_string())?;
    let (aliases, atom_ids, funcs) = parse_source(&items);
    let atoms_rev: HashMap<i64, String> =
        atom_ids.iter().map(|(k, x)| (*x, k.clone())).collect();
    let mut v = V {
        ctx: CtxV {
            aliases,
            atom_ids,
            atoms_rev,
        },
        funcs,
        bounds: RefCell::new(HashMap::new()),
        aux: HashMap::new(),
    };
    for e in &entries {
        if e.kind == "finproof" {
            v.aux
                .entry((e.line, e.col))
                .or_default()
                .push(e.clone());
        }
    }
    let sites = enumerate_sites(&items, &v.funcs);
    let mut by_site: HashMap<(String, String, usize, usize), Vec<Entry>> =
        HashMap::new();
    for e in &entries {
        if e.kind != "finproof" {
            by_site.entry(e.key()).or_default().push(e.clone());
        }
    }
    let mut ordered: Vec<&Site> = sites.values().collect();
    ordered.sort_by(|a, b| {
        (a.line, a.col, a.kind.as_str(), a.name.as_str()).cmp(&(
            b.line, b.col, b.kind.as_str(), b.name.as_str(),
        ))
    });
    let no_entries: Vec<Entry> = Vec::new();
    for site in ordered {
        let ents: &Vec<Entry> = by_site.get(&site.key()).unwrap_or(&no_entries);
        let loc = format!("{}' at {}:{}", site.name, site.line, site.col);
        let paths: HashSet<Vec<String>> =
            ents.iter().map(|e| e.path.clone()).collect();
        if paths.len() > 1 {
            return Err(format!("obligation of '{loc}: invalid path"));
        }
        if ents.iter().any(|e| e.ctx != site.ctx) {
            return Err(format!("obligation of '{loc}: invalid path"));
        }
        let cert_path: Option<Vec<String>> =
            paths.iter().next().cloned();
        let (mut cs_site, env_site) = replay(site, &items, &v, cert_path.as_ref())
            .map_err(|_| format!("obligation of '{loc}: invalid path"))?;
        let (cmap, clauses) = build_cmap(site, &mut cs_site, &env_site, &v);
        let mut env_c: Env = std::collections::BTreeMap::new();
        for prm in site.fd.params {
            env_c.insert(prm.name.clone(), prm.ty.clone());
        }
        env_c.insert(
            "result".to_string(),
            site.fd.ret.clone().unwrap_or(Ty::None_),
        );
        let needed = collect_goals(clauses, &cmap, &mut cs_site, &v, &env_c);
        let mut by_goal: HashMap<RowKey, Vec<Entry>> = HashMap::new();
        for e in ents {
            by_goal.entry(rowkey(&e.goal)).or_default().push(e.clone());
        }
        for e in ents {
            let key = rowkey(&e.goal);
            let exp_hyps = match needed.get(&key) {
                Some((_, hyps)) => hyps,
                None => {
                    return Err(
                        "goal does not match any leaf of the clause".to_string()
                    )
                }
            };
            if let Some(bad) = entry_grounded(e, exp_hyps) {
                return Err(format!(
                    "hypothesis {bad} is not grounded in the source"
                ));
            }
            if !arith_ok(e) {
                return Err("weights do not derive a contradiction".to_string());
            }
        }
        if clauses_value(clauses, &cmap, &mut cs_site, &v, &by_goal, &env_c)
            != Some(true)
        {
            if ents.is_empty() {
                return Err(format!("obligation of '{loc} is not covered"));
            }
            return Err(format!("obligation of '{loc}: clause is not proven"));
        }
    }
    for e in &entries {
        if e.kind != "finproof" && !sites.contains_key(&e.key()) {
            return Err("goal does not match any leaf of the clause".to_string());
        }
    }
    Ok(())
}

