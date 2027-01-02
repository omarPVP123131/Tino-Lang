//! Chequeo del RFC 0002 — reglas Lit/Var/Sub/Check/Error con todos los
//! errores por corrida (seccion 8) y mensajes identicos a reference/tino_spec.py.

use tino_syntax::parser::{Item, Kind, Lit, Node, TargetStep};
use crate::contract::{self, Cs};
pub use tino_syntax::diag::{render, StaticError};
use tino_syntax::types::{
    self, choose_size, render as render_ty, resolve, subset3, Aliases, Trit, Ty,
};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug)]
struct CertCtxGuard;

impl CertCtxGuard {
    fn new(name: &str) -> Self {
        contract::cert_ctx_push(name);
        CertCtxGuard
    }
}

impl Drop for CertCtxGuard {
    fn drop(&mut self) {
        contract::cert_ctx_pop();
    }
}


struct Checker<'a> {
    aliases: &'a Aliases,
    atoms: &'a HashSet<String>,
    atom_ids: &'a HashMap<String, i64>,
    atoms_rev: HashMap<i64, String>,
    /// Inferencia del elemento de canal desde los `send`
    /// (ver check_block2): generación en curso y siguiente.
    chan_gen: std::cell::Cell<usize>,
    chan_next: std::cell::Cell<usize>,
    /// nombre -> generación que declaró el canal inferido
    chan_decl_gen: std::cell::RefCell<HashMap<String, usize>>,
    /// (generación, nombre) -> tipos enviados vistos
    chan_sends: std::cell::RefCell<HashMap<(usize, String), Vec<Ty>>>,
    /// (generación, nombre) -> elemento refinado (pasada 2)
    chan_refine: std::cell::RefCell<HashMap<(usize, String), Ty>>,
    /// T-0033: (generación, nombre) -> (función, índice, elemento
    /// declarado) al pasar un canal inferido como argumento
    /// directo a un parámetro `Chan(T)`.
    chan_param_aliases:
        std::cell::RefCell<HashMap<(usize, String), Vec<(String, usize, Ty)>>>,
    /// T-0033: cuerpos de función clonados antes de checar, para
    /// verificar que un parámetro `Chan(T)` del callee solo se
    /// usa como canal de `send`/`recv` (no se reenvía).
    func_bodies: std::cell::RefCell<HashMap<String, Vec<Node>>>,
}

type Env = HashMap<String, Ty>;

/// Permisos de una variable (RFC 0003, seccion 4).
#[derive(Clone, Default)]
pub struct Mut {
    pub change: bool,
    pub loop_: bool,
    pub param: bool,
}

/// Firma de una funcion para llamadas y valores funcion.
#[derive(Clone)]
pub struct FnInfo {
    pub params: Vec<tino_syntax::parser::Param>,
    pub ret: Ty,
    pub builtin_print: bool,
    pub builtin_conc: Option<String>,
    pub builtin_lib: Option<String>,
    /// RFC 0005: clausulas de contrato (con tipos anotados al validar)
    pub requires: Vec<Node>,
    pub ensures: Vec<Node>,
    pub result_bounds: Option<contract::Iv>,
}

/// Alcance del chequeo de funciones (secciones 2-5): tipos + permisos +
/// bloques + profundidad de bucles + retorno + referencias para capturas.
#[derive(Default)]
pub struct Scope {
    pub types: Env,
    /// Tipo declarado/inferido SIN ensanchar (T-0027 fase 2): el
    /// `types` guardado va ensanchado por `widen` (espejo del espec),
    /// pero la impresion y los tags de captura necesitan la union
    /// original (`Bool | none`, no `Bool | Int`).
    pub decl: HashMap<String, Ty>,
    pub muts: HashMap<String, Mut>,
    pub blocks: Vec<HashSet<String>>,
    pub locals: HashSet<String>,
    pub loop_depth: usize,
    pub ret: Option<Ty>,
    pub in_fn: bool,
    pub refs: HashSet<String>,
    pub funcs: HashMap<String, FnInfo>,
    /// firmas de variables locales que valen funciones (literales)
    pub local_sigs: HashMap<String, Vec<tino_syntax::parser::Param>>,
    /// RFC 0005: estado de flujo del demostrador (None fuera de funcion o
    /// en la validacion de clausulas)
    pub cs: Option<Cs>,
    /// estado al final del ultimo bloque checado (para merges)
    pub cs_end: Option<Cs>,
    /// (nombre, ensures) de la funcion en curso, si hay
    pub fn_ctx: Option<(String, Vec<Node>)>,
}

impl Scope {
    pub fn empty() -> Scope {
        Scope::default()
    }
    /// Declara con tipo almacenado ensanchado y tipo declarado crudo.
    fn declare2(&mut self, name: &str, stored: Ty, declared: Ty, m: Mut) {
        self.decl.insert(name.to_string(), declared);
        self.types.insert(name.to_string(), stored);
        self.muts.insert(name.to_string(), m);
        if let Some(b) = self.blocks.last_mut() {
            b.insert(name.to_string());
        }
        self.locals.insert(name.to_string());
    }
    fn push_block(&mut self) {
        self.blocks.push(HashSet::new());
    }
    fn pop_block(&mut self) {
        self.blocks.pop();
    }
    fn in_current_block(&self, name: &str) -> bool {
        self.blocks.last().map(|b| b.contains(name)).unwrap_or(false)
    }
    fn declare(&mut self, name: &str, t: Ty, m: Mut) {
        self.decl.insert(name.to_string(), t.clone());
        self.types.insert(name.to_string(), t);
        self.muts.insert(name.to_string(), m);
        if let Some(b) = self.blocks.last_mut() {
            b.insert(name.to_string());
        }
        self.locals.insert(name.to_string());
    }
}

/// RFC 0003 seccion 3: los tipos cuyo conjunto son enteros se ensanchan
/// a Int (recursivo dentro de estructuras); el resto tal cual.
pub(crate) fn widen(t: &Ty, aliases: &Aliases) -> Ty {
    // RFC 0003, seccion 3 (espejo fiel del espec): los tipos cuyo
    // conjunto son enteros se ensanchan a Int, con `none` incluido
    // (`is_intish(none) = true`). La presencia de `T | none` viaja
    // en el tag (T-0027 fase 2), no en el tipo almacenado: el
    // layout lo fija la anotacion/el inicializador, no este tipo.
    if is_intish(t, aliases) {
        return Ty::Base("Int".into());
    }
    // Espejo fiel del espec: los alias se despliegan tambien aqui
    // (un struct vale su estructura; la identidad nominal viaja
    // en el valor, palabra 0, T-0030, no en el tipo almacenado).
    let r = resolve(t, aliases);
    match &r {
        Ty::List(e, ..) => Ty::List(Box::new(widen(e, aliases)), 0, 0),
        Ty::Chan(e, ..) => Ty::Chan(Box::new(widen(e, aliases)), 0, 0),
        Ty::Shared(e, ..) => Ty::Shared(Box::new(widen(e, aliases)), 0, 0),
        Ty::Permit(e, ..) => Ty::Permit(Box::new(widen(e, aliases)), 0, 0),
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
        Ty::Union(a, b) => {
            Ty::union(widen(a, aliases), widen(b, aliases))
        }
        _ => t.clone(),
    }
}

/// ¿Puede el builtin print mostrar este tipo sin mentir? Espejo de
/// printable() en codegen.rs (que gobierna el eco de expresiones
/// superiores): mantener ambos en sintonia.
/// ¿Union escalar+puntero imprimible por despacho de clase (espejo
/// de mixed_dispatch en codegen)? Sin ramas Real (sus bits fingen
/// puntero ante el despacho). Exige al menos una rama escalar y
/// exactamente una de puntero imprimible.
fn mixed_printable_ty(t: &Ty, aliases: &Aliases) -> bool {
    fn walk(t: &Ty, aliases: &Aliases, out: &mut Vec<Ty>, depth: usize) {
        if depth > 64 {
            return;
        }
        match resolve(t, aliases) {
            Ty::Union(a, b) | Ty::Inter(a, b) => {
                walk(&a, aliases, out, depth + 1);
                walk(&b, aliases, out, depth + 1);
            }
            Ty::Where { base, .. } => walk(&base, aliases, out, depth + 1),
            other => out.push(other),
        }
    }
    let mut branches = Vec::new();
    walk(t, aliases, &mut branches, 0);
    // clases escalares distinguibles por el despacho: una sola
    // (espejo de mixed_dispatch en codegen; Real plano vale)
    let mut labels: std::collections::HashSet<&str> =
        std::collections::HashSet::new();
    let mut ptr: Option<Ty> = None;
    for b in &branches {
        match b {
            Ty::Base(n) if n == "Real" => {
                labels.insert("r");
            }
            Ty::Base(n) if n == "Int" => {
                labels.insert("i");
            }
            Ty::Base(n) if n == "Bool" => {
                labels.insert("b");
            }
            Ty::Base(n) if n == "Text" || n == "Bytes" => {
                if ptr.is_some() {
                    return false;
                }
                ptr = Some(b.clone());
            }
            Ty::Base(_) => return false,
            Ty::Range { .. } => {
                labels.insert("i");
            }
            Ty::None_ => {
                labels.insert("n");
            }
            Ty::Never => {}
            Ty::Name(..) => {
                labels.insert("a");
            } // atomo: resolve no lo despliega
            Ty::Any => return false,
            other => {
                if ptr.is_some() {
                    return false;
                }
                ptr = Some(other.clone());
            }
        }
    }
    labels.len() == 1
        && ptr
            .as_ref()
            .map(|p| printable_arg(p, aliases))
            .unwrap_or(false)
}

/// ¿Todos los miembros de la union son structs? (espejo de
/// `union_all_structs` en codegen: despacho por id nominal).
fn all_struct_members_c(t: &Ty, aliases: &Aliases) -> bool {
    fn walk(t: &Ty, aliases: &Aliases, depth: usize) -> bool {
        if depth > 64 {
            return false;
        }
        match resolve(t, aliases) {
            Ty::Union(a, b) | Ty::Inter(a, b) => {
                walk(&a, aliases, depth + 1) && walk(&b, aliases, depth + 1)
            }
            Ty::Where { base, .. } => walk(&base, aliases, depth + 1),
            Ty::Struct(_) => true,
            _ => false,
        }
    }
    walk(t, aliases, 0)
}

/// Miembros de una union aplanados (espejo de `union_members` en
/// codegen), sin los `none` si `strip_none`.
fn union_members_c(t: &Ty, aliases: &Aliases, strip_none: bool) -> Vec<Ty> {
    fn flat(
        t: &Ty,
        aliases: &Aliases,
        strip_none: bool,
        out: &mut Vec<Ty>,
        depth: usize,
    ) {
        if depth > 64 {
            return;
        }
        match resolve(t, aliases) {
            Ty::Union(a, b) | Ty::Inter(a, b) => {
                flat(&a, aliases, strip_none, out, depth + 1);
                flat(&b, aliases, strip_none, out, depth + 1);
            }
            Ty::Where { base, .. } => {
                flat(&base, aliases, strip_none, out, depth + 1)
            }
            Ty::None_ if strip_none => {}
            other => out.push(other),
        }
    }
    let mut out = Vec::new();
    flat(t, aliases, strip_none, &mut out, 0);
    out
}

/// Clave estructural de firma (espejo simplificado de `ty_key`).
fn sig_key(
    t: &Ty,
    aliases: &Aliases,
    seen: &mut std::collections::HashSet<String>,
) -> String {
    match t {
        Ty::Name(n, _, _) => {
            if !aliases.contains_key(n) {
                return format!("atom:{n}");
            }
            if !seen.insert(n.clone()) {
                return format!("rec:{n}");
            }
            let def = aliases[n].clone();
            let k = sig_key(&def, aliases, seen);
            seen.remove(n);
            k
        }
        Ty::Base(b) if b == "Int" => "int".into(),
        Ty::Range { .. } => "int".into(),
        Ty::Base(b) => format!("base:{b}"),
        Ty::Never => "never".into(),
        Ty::Any => "any".into(),
        Ty::None_ => "none".into(),
        Ty::Union(a, b) => format!(
            "union({},{})",
            sig_key(a, aliases, seen),
            sig_key(b, aliases, seen)
        ),
        Ty::Inter(a, b) => format!(
            "inter({},{})",
            sig_key(a, aliases, seen),
            sig_key(b, aliases, seen)
        ),
        Ty::Where { base, .. } => {
            format!("where({})", sig_key(base, aliases, seen))
        }
        Ty::List(e, ..) => format!("list({})", sig_key(e, aliases, seen)),
        Ty::Map(k, v, ..) => format!(
            "map({},{})",
            sig_key(k, aliases, seen),
            sig_key(v, aliases, seen)
        ),
        Ty::Struct(fields) => {
            let inner: Vec<String> = fields
                .iter()
                .map(|(f, ft)| format!("{f}:{}", sig_key(ft, aliases, seen)))
                .collect();
            format!("struct({})", inner.join(","))
        }
        Ty::Func(args, ret) => {
            let inner: Vec<String> = args
                .iter()
                .map(|a| sig_key(a, aliases, seen))
                .collect();
            format!("func({})->{}", inner.join(","), sig_key(ret, aliases, seen))
        }
        Ty::Chan(e, ..) => format!("chan({})", sig_key(e, aliases, seen)),
        Ty::Shared(e, ..) => format!("shared({})", sig_key(e, aliases, seen)),
        Ty::Permit(e, ..) => format!("permit({})", sig_key(e, aliases, seen)),
    }
}

fn sig_key_of(t: &Ty, aliases: &Aliases) -> String {
    let mut seen = std::collections::HashSet::new();
    sig_key(t, aliases, &mut seen)
}

/// Todos los miembros (sin `none`) son mapas con la misma firma.
fn identical_map_sig_c(t: &Ty, aliases: &Aliases) -> Option<(Ty, Ty)> {
    let ms = union_members_c(t, aliases, true);
    if ms.len() < 2 {
        return None;
    }
    let (k0, v0) = match resolve(&ms[0], aliases) {
        Ty::Map(k, v, ..) => ((*k).clone(), (*v).clone()),
        _ => return None,
    };
    let (kk, kv) = (sig_key_of(&k0, aliases), sig_key_of(&v0, aliases));
    if ms.iter().all(|m| {
        matches!(resolve(m, aliases), Ty::Map(k, v, ..)
            if sig_key_of(&k, aliases) == kk && sig_key_of(&v, aliases) == kv)
    }) {
        Some((k0, v0))
    } else {
        None
    }
}

/// Todos los miembros (sin `none`) son listas con el mismo elemento.
fn identical_list_sig_c(t: &Ty, aliases: &Aliases) -> Option<Ty> {
    let ms = union_members_c(t, aliases, true);
    if ms.len() < 2 {
        return None;
    }
    let e0 = match resolve(&ms[0], aliases) {
        Ty::List(e, ..) => (*e).clone(),
        _ => return None,
    };
    let ek = sig_key_of(&e0, aliases);
    if ms.iter().all(|m| {
        matches!(resolve(m, aliases), Ty::List(e, ..)
            if sig_key_of(&e, aliases) == ek)
    }) {
        Some(e0)
    } else {
        None
    }
}

/// Miembros todos numericos (Int/Real/Range/none): q_real o entero.
fn numeric_members_ok(t: &Ty, aliases: &Aliases) -> bool {
    union_members_c(t, aliases, false).iter().all(|m| {
        matches!(m, Ty::Base(b) if b == "Int" || b == "Real")
            || matches!(m, Ty::Range { .. } | Ty::None_)
    })
}

/// Union de listas con elemento comun numerico (espejo de
/// `union_list_elem` en codegen): solo interesa si existe.
fn union_list_elem_ok(t: &Ty, aliases: &Aliases) -> bool {
    fn elem_ok(e: &Ty, aliases: &Aliases) -> bool {
        match resolve(e, aliases) {
            Ty::Base(b) => b == "Int" || b == "Real",
            Ty::Range { .. } => true,
            Ty::Union(..) => numeric_members_ok(e, aliases),
            _ => false,
        }
    }
    let ms = union_members_c(t, aliases, false);
    if ms.len() < 2 {
        return false;
    }
    let mut any = false;
    for m in &ms {
        match resolve(m, aliases) {
            Ty::List(e, ..) => {
                if !elem_ok(&e, aliases) {
                    return false;
                }
                any = true;
            }
            _ => return false,
        }
    }
    any
}

/// Union de listas con igual clase de layout (espejo de
/// `merged_container_sig` en codegen): devuelve el elemento
/// fusionado si todos los miembros son listas con el mismo
/// `elem_paired` y el fusionado comparte la clase.
fn merged_list_elem_c(t: &Ty, aliases: &Aliases) -> Option<Ty> {
    fn fold(ts: Vec<Ty>, aliases: &Aliases) -> Option<Ty> {
        // deduplica por firma: [Text:Int]|[Text:Text] fusiona la
        // clave en Text, no en Text|Text (imposible de despachar)
        let mut out: Vec<Ty> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for t in ts {
            if seen.insert(sig_key_of(&t, aliases)) {
                out.push(t);
            }
        }
        out.into_iter()
            .reduce(|a, b| Ty::Union(Box::new(a), Box::new(b)))
    }
    let ms = union_members_c(t, aliases, true);
    if ms.len() < 2 {
        return None;
    }
    let mut class: Option<bool> = None;
    let mut elems = Vec::new();
    for m in &ms {
        match resolve(m, aliases) {
            Ty::List(e, ..) => {
                let c = Checker::is_paired_elem_ty(&e, aliases);
                match class {
                    None => class = Some(c),
                    Some(c0) if c0 != c => return None,
                    _ => {}
                }
                elems.push((*e).clone());
            }
            _ => return None,
        }
    }
    let merged = fold(elems, aliases)?;
    if Checker::is_paired_elem_ty(&merged, aliases) == class.unwrap() {
        Some(merged)
    } else {
        None
    }
}

/// Union de mapas con igual clase de layout (espejo de
/// `merged_container_sig` en codegen): la entrada mide segun
/// el valor pareado o no; devuelve clave y valor fusionados.
fn merged_map_sig_c(t: &Ty, aliases: &Aliases) -> Option<(Ty, Ty)> {
    fn fold(ts: Vec<Ty>, aliases: &Aliases) -> Option<Ty> {
        // deduplica por firma: [Text:Int]|[Text:Text] fusiona la
        // clave en Text, no en Text|Text (imposible de despachar)
        let mut out: Vec<Ty> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for t in ts {
            if seen.insert(sig_key_of(&t, aliases)) {
                out.push(t);
            }
        }
        out.into_iter()
            .reduce(|a, b| Ty::Union(Box::new(a), Box::new(b)))
    }
    let ms = union_members_c(t, aliases, true);
    if ms.len() < 2 {
        return None;
    }
    let mut class: Option<bool> = None;
    let mut keys = Vec::new();
    let mut vals = Vec::new();
    for m in &ms {
        match resolve(m, aliases) {
            Ty::Map(k, v, ..) => {
                let c = Checker::is_paired_elem_ty(&v, aliases);
                match class {
                    None => class = Some(c),
                    Some(c0) if c0 != c => return None,
                    _ => {}
                }
                keys.push((*k).clone());
                vals.push((*v).clone());
            }
            _ => return None,
        }
    }
    let mk = fold(keys, aliases)?;
    let mv = fold(vals, aliases)?;
    if Checker::is_paired_elem_ty(&mv, aliases) == class.unwrap() {
        Some((mk, mv))
    } else {
        None
    }
}

/// `T or none` en la raiz de la union (espejo de codegen).
fn union_none_other_flat_c(t: &Ty, aliases: &Aliases) -> Option<Ty> {
    fn members(
        t: &Ty,
        aliases: &Aliases,
        hn: &mut bool,
        out: &mut Vec<Ty>,
        d: usize,
    ) {
        if d > 64 {
            return;
        }
        match resolve(t, aliases) {
            Ty::Union(a, b) | Ty::Inter(a, b) => {
                members(&a, aliases, hn, out, d + 1);
                members(&b, aliases, hn, out, d + 1);
            }
            Ty::Where { base, .. } => members(&base, aliases, hn, out, d + 1),
            Ty::None_ => *hn = true,
            other => {
                if !out.iter().any(|x| x == &other) {
                    out.push(other);
                }
            }
        }
    }
    let (mut hn, mut out) = (false, Vec::new());
    members(t, aliases, &mut hn, &mut out, 0);
    if hn && out.len() == 1 {
        Some(out[0].clone())
    } else {
        None
    }
}

fn union_none_other_c<'x>(a: &'x Ty, b: &'x Ty) -> Option<&'x Ty> {
    if matches!(a, Ty::None_) {
        Some(b)
    } else if matches!(b, Ty::None_) {
        Some(a)
    } else {
        None
    }
}

/// ¿Union numerica con algun `Real` (o `Real` exacto)? Espejo de
/// `numeric_union_real` en codegen (que exige al menos un Real).
fn numeric_real_c(t: &Ty, aliases: &Aliases) -> bool {
    fn walk(t: &Ty, aliases: &Aliases, has_real: &mut bool) -> bool {
        match resolve(t, aliases) {
            Ty::Union(a, b) | Ty::Inter(a, b) => {
                walk(&a, aliases, has_real) && walk(&b, aliases, has_real)
            }
            Ty::Where { base, .. } => walk(&base, aliases, has_real),
            Ty::Base(b) if b == "Int" => true,
            Ty::Base(b) if b == "Real" => {
                *has_real = true;
                true
            }
            Ty::Range { .. } | Ty::None_ => true,
            _ => false,
        }
    }
    let mut hr = false;
    walk(t, aliases, &mut hr) && hr
}

/// ¿La clave admite `none` con otro miembro no-`none`? (clave de
/// presencia: imprimible por su tag pareado, espejo de codegen)
fn presence_key_ok_c(t: &Ty, aliases: &Aliases) -> bool {
    fn walk(
        t: &Ty,
        aliases: &Aliases,
        hn: &mut bool,
        ho: &mut bool,
        d: usize,
    ) {
        if d > 64 {
            return;
        }
        match resolve(t, aliases) {
            Ty::Union(a, b) | Ty::Inter(a, b) => {
                walk(&a, aliases, hn, ho, d + 1);
                walk(&b, aliases, hn, ho, d + 1);
            }
            Ty::Where { base, .. } => walk(&base, aliases, hn, ho, d + 1),
            Ty::None_ => *hn = true,
            _ => *ho = true,
        }
    }
    let (mut hn, mut ho) = (false, false);
    walk(t, aliases, &mut hn, &mut ho, 0);
    hn && ho
}

/// Espejo de `bool_scalar_mix` en codegen (T-0028): union
/// escalar con `Bool` y algun numerico, sin miembros puntero.
fn bool_scalar_mix_c(t: &Ty, aliases: &Aliases) -> bool {
    let mut has_bool = false;
    let mut has_num = false;
    for m in union_members_c(t, aliases, false) {
        match resolve(&m, aliases) {
            Ty::Base(b) if b.as_str() == "Bool" => has_bool = true,
            Ty::Base(b) if matches!(b.as_str(), "Int" | "Real") => {
                has_num = true
            }
            Ty::Range { .. } => has_num = true,
            Ty::None_ => {}
            _ => return false,
        }
    }
    has_bool && has_num
}

/// Espejo de `dyn_printable` en codegen (T-0028): despacho por
/// la clase del valor; escalares solo Int/rango, sin `none`.
fn dyn_printable_c(t: &Ty, aliases: &Aliases) -> bool {
    fn go(t: &Ty, aliases: &Aliases, depth: usize) -> bool {
        if depth > 32 {
            return false;
        }
        match resolve(t, aliases) {
            Ty::Base(b) => matches!(b.as_str(), "Int" | "Text" | "Bytes"),
            Ty::Range { .. } => true,
            Ty::Struct(fields) => fields.iter().all(|(_, ft)| {
                go(ft, aliases, depth + 1) || printable_arg(ft, aliases)
            }),
            Ty::List(e, ..) => {
                !Checker::is_paired_elem_ty(&e, aliases) && go(&e, aliases, depth + 1)
            }
            Ty::Map(k, v, ..) => {
                (go(&k, aliases, depth + 1) || printable_arg(&k, aliases))
                    && (go(&v, aliases, depth + 1) || printable_arg(&v, aliases))
                    && !bool_scalar_mix_c(&k, aliases)
                    && !(numeric_real_c(&k, aliases)
                        && has_none(&k, aliases)
                        && !presence_key_ok_c(&k, aliases))
            }
            Ty::Union(a, b) => {
                go(&a, aliases, depth + 1) && go(&b, aliases, depth + 1)
            }
            Ty::Func(..) | Ty::Chan(_, ..) => true,
            Ty::Where { base, .. } => go(&base, aliases, depth + 1),
            _ => false,
        }
    }
    go(t, aliases, 0)
}

pub(crate) fn printable_arg(t: &Ty, aliases: &Aliases) -> bool {
    match resolve(t, aliases) {
        Ty::Base(b) => matches!(b.as_str(), "Int" | "Real" | "Bool" | "Text" | "Bytes"),
        Ty::Range { .. } | Ty::Never => true,
        Ty::Chan(_, ..) | Ty::Shared(_, ..) | Ty::Permit(_, ..) => true,
        Ty::Name(..) => true, // atomo: resolve no lo despliega
        Ty::Struct(fields) => {
            fields.iter().all(|(_, ft)| printable_arg(ft, aliases))
        }
        Ty::None_ => true,
        Ty::List(e, ..) => printable_arg(&e, aliases),
        Ty::Map(k, v, ..) => {
            // clave Real exacta o union numerica con Real sin
            // none: va pareada e imprimible; con none sigue
            // rc 2 (residual 9); espejo de codegen
            printable_arg(&k, aliases)
                && printable_arg(&v, aliases)
                && !bool_scalar_mix_c(&k, aliases)
                && !(numeric_real_c(&k, aliases)
                    && has_none(&k, aliases)
                    && !presence_key_ok_c(&k, aliases))
        }
        Ty::Where { base, .. } => printable_arg(&base, aliases),
        // Espejo del brazo Union de `printable` en codegen (T-0029):
        // `T or none` por centinela; numericas por q_real/entero;
        // union de listas numericas por el elemento comun; firmas
        // identicas de mapas/listas por su impresor; escalar+puntero
        // por despacho de clase. El resto no tiene impresor.
        Ty::Union(a, b) => {
            if let Some(o) = union_none_other_c(&a, &b) {
                printable_arg(o, aliases)
            } else if let Some(o) = union_none_other_flat_c(t, aliases) {
                // ((T | none) | T): un solo miembro no-none
                printable_arg(&o, aliases)
            } else {
                numeric_members_ok(t, aliases)
                    || bool_scalar_mix_c(t, aliases)
                    || union_list_elem_ok(t, aliases)
                    || identical_map_sig_c(t, aliases)
                        .map(|(k, v)| {
                            printable_arg(&k, aliases)
                                && printable_arg(&v, aliases)
                        })
                        .unwrap_or(false)
                    || identical_list_sig_c(t, aliases)
                        .map(|e| printable_arg(&e, aliases))
                        .unwrap_or(false)
                    || merged_list_elem_c(t, aliases)
                        .map(|e| printable_arg(&e, aliases))
                        .unwrap_or(false)
                    || merged_map_sig_c(t, aliases)
                        .map(|(k, v)| {
                            printable_arg(&k, aliases)
                                && printable_arg(&v, aliases)
                        })
                        .unwrap_or(false)
                    || mixed_printable_ty(t, aliases)
                    || all_struct_members_c(t, aliases)
                    || dyn_printable_c(t, aliases)
            }
        }
        Ty::Func(..) => true, // anidado: q_dyn imprime <function>
        // Union/Any/Mapa/Real: error estatico honesto (T-0002)
        _ => false,
    }
}

/// Una lista literal se imprime elemento a elemento (codegen): cada
/// elemento debe ser imprimible por su tipo o ser otra lista literal.
fn literal_printable(n: &Node, aliases: &Aliases) -> bool {
    match &n.kind {
        Kind::List { elems } => elems.iter().all(|e| {
            literal_printable(e, aliases) || printable_arg(&e.ty(), aliases)
        }),
        _ => false,
    }
}

/// RFC 0007: Shared/Permit son lineales (tambien en uniones y alias).
pub(crate) fn is_linear_type(t: &Ty, aliases: &Aliases) -> bool {
    match resolve(t, aliases) {
        Ty::Shared(_, ..) | Ty::Permit(_, ..) => true,
        Ty::Union(a, b) => {
            is_linear_type(&a, aliases) || is_linear_type(&b, aliases)
        }
        Ty::Where { base, .. } => is_linear_type(&base, aliases),
        _ => false,
    }
}

/// Clave de un patron de 'cases' (espacio unico con finite_members).
fn pattern_key(pat: &Node) -> String {
    match &pat.kind {
        Kind::Var(n) => n.clone(),
        Kind::Lit(l) => match l {
            Lit::Int(v) => v.to_string(),
            Lit::Bool(b) => if *b { "true" } else { "false" }.to_string(),
            Lit::Text(t) => t.clone(),
            Lit::None_ => "none".to_string(),
            _ => "?".to_string(),
        },
        Kind::Neg { a } => match &a.kind {
            Kind::Lit(Lit::Int(v)) => format!("-{v}"),
            _ => "?".to_string(),
        },
        _ => "?".to_string(),
    }
}

fn pattern_render(pat: &Node) -> String {
    match &pat.kind {
        Kind::Var(n) => n.clone(),
        Kind::Lit(l) => match l {
            Lit::Int(v) => v.to_string(),
            Lit::Bool(b) => if *b { "true" } else { "false" }.to_string(),
            Lit::Text(t) => format!("\"{t}\""),
            Lit::None_ => "none".to_string(),
            _ => "?".to_string(),
        },
        Kind::Neg { a } => match &a.kind {
            Kind::Lit(Lit::Int(v)) => format!("-{v}"),
            _ => "?".to_string(),
        },
        _ => "?".to_string(),
    }
}

fn is_pattern_ok(pat: &Node) -> bool {
    match &pat.kind {
        Kind::Var(_) => true,
        Kind::Lit(_) => true,
        Kind::Neg { a } => matches!(&a.kind, Kind::Lit(Lit::Int(_))),
        _ => false,
    }
}

/// ¿El bloque termina siempre con 'return' o un 'loop' infinito?
fn returns_always(stmts: &[Node]) -> bool {
    let last = match stmts.last() {
        Some(s) => s,
        None => return false,
    };
    match &last.kind {
        Kind::Return { .. } => true,
        Kind::If { els: Some(e), then, .. } => {
            returns_always(then) && returns_always(e)
        }
        Kind::Loop { body } => returns_always(body),
        Kind::Cases { arms, other: Some(o), .. } => {
            returns_always(o) && arms.iter().all(|a| returns_always(&a.body))
        }
        _ => false,
    }
}

fn block_value_node(stmts: &[Node]) -> Option<&Node> {
    stmts.last()
}

/// T-0011: ancla canonica del error de valor de bloque = la expresion
/// culpable (la guarda sigue yendo al nodo de sentencia).
fn anchor_node(node: &Node) -> &Node {
    match &node.kind {
        Kind::ExprStmt { e } => e,
        _ => node,
    }
}

fn kind_name(k: &Kind) -> &'static str {
    match k {
        Kind::VarDecl { .. } => "vardecl",
        Kind::Assign { .. } => "assign",
        Kind::ExprStmt { .. } => "exprstmt",
        Kind::If { .. } => "if",
        Kind::Each { .. } => "each",
        Kind::While { .. } => "while",
        Kind::Loop { .. } => "loop",
        Kind::Cases { .. } => "cases",
        Kind::Return { .. } => "return",
        Kind::Stop => "stop",
        Kind::Skip => "skip",
        Kind::Spawn { .. } => "spawn",
        _ => "expr",
    }
}

/// Valor de tipo finito (variantes, Bool, atomos); None si es infinito.
fn finite_members(t: &Ty, aliases: &Aliases, seen: &mut HashSet<String>)
    -> Option<HashSet<String>>
{
    let key = format!("{:?}", t);
    if !seen.insert(key) {
        return None;
    }
    let r = resolve(t, aliases);
    match &r {
        Ty::Name(n, _, _) => {
            let mut s = HashSet::new();
            s.insert(n.clone());
            Some(s)
        }
        Ty::Union(a, b) => {
            let sa = finite_members(a, aliases, seen)?;
            let sb = finite_members(b, aliases, seen)?;
            Some(sa.union(&sb).cloned().collect())
        }
        Ty::Base(b) if b == "Bool" => {
            let mut s = HashSet::new();
            s.insert("true".to_string());
            s.insert("false".to_string());
            Some(s)
        }
        _ => None,
    }
}

fn func_type_of(info: &FnInfo) -> Ty {
    Ty::Func(
        info.params.iter().map(|p| p.ty.clone()).collect(),
        Box::new(info.ret.clone()),
    )
}

impl<'a> Checker<'a> {
    fn ctx(&self) -> contract::Ctx<'_> {
        contract::Ctx {
            aliases: self.aliases,
            atom_ids: self.atom_ids,
            atoms_rev: &self.atoms_rev,
        }
    }

    fn check_type(
        &self,
        t: &Ty,
        statics: &mut Vec<StaticError>,
    ) -> Result<(), StaticError> {
        self.check_type_ctx(t, statics, 1, 1)
    }

    fn check_type_ctx(
        &self,
        t: &Ty,
        statics: &mut Vec<StaticError>,
        line: usize,
        col: usize,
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
                self.check_type_ctx(base, statics, line, col)?;
                let mut env = Scope::empty();
                env.push_block();
                env.types.insert(var.clone(), (**base).clone());
                let pt = self.check_expr(pred, &mut env, statics)?;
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
            Ty::Chan(elem, ..) => {
                self.check_type_ctx(elem, statics, line, col)?;
                Ok(())
            }
            Ty::Shared(elem, ..) => {
                self.check_type_ctx(elem, statics, line, col)?;
                if is_linear_type(elem, self.aliases) {
                    return Err(store_linear_err(
                        "a shared block", elem, line, col));
                }
                Ok(())
            }
            Ty::Permit(elem, ..) => {
                self.check_type_ctx(elem, statics, line, col)?;
                if is_linear_type(elem, self.aliases) {
                    return Err(store_linear_err(
                        "a permit", elem, line, col));
                }
                Ok(())
            }
            Ty::List(elem, ..) => {
                self.check_type_ctx(elem, statics, line, col)?;
                if is_linear_type(elem, self.aliases) {
                    return Err(store_linear_err(
                        "a list", elem, line, col));
                }
                Ok(())
            }
            Ty::Map(k, v, ..) => {
                self.check_type_ctx(k, statics, line, col)?;
                self.check_type_ctx(v, statics, line, col)?;
                if is_linear_type(k, self.aliases) {
                    return Err(store_linear_err("a map", k, line, col));
                }
                if is_linear_type(v, self.aliases) {
                    return Err(store_linear_err("a map", v, line, col));
                }
                Ok(())
            }
            Ty::Struct(fields) => {
                for (_f, ft) in fields {
                    self.check_type_ctx(ft, statics, line, col)?;
                    if is_linear_type(ft, self.aliases) {
                        return Err(store_linear_err(
                            "a struct", ft, line, col));
                    }
                }
                Ok(())
            }
            _ => {
                for field in ["a", "b", "base", "elem", "key", "val", "ret"] {
                    if let Some(child) = child_of(t, field) {
                        self.check_type_ctx(child, statics, line, col)?;
                    }
                }
                if let Ty::Struct(fields) = t {
                    for (_f, ft) in fields {
                        self.check_type_ctx(ft, statics, line, col)?;
                    }
                }
                if let Ty::Func(args, ret) = t {
                    for a in args {
                        self.check_type_ctx(a, statics, line, col)?;
                    }
                    self.check_type_ctx(ret, statics, line, col)?;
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
        env: &mut Scope,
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
        env: &mut Scope,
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
            Kind::Old(nm) => {
                if let Some(t) = env.types.get(nm) {
                    Ok(t.clone())
                } else {
                    let mut err = StaticError::new(
                        format!("unknown name '{nm}'"),
                        e.line,
                        e.col,
                        nm.len(),
                    );
                    err.help = Some(
                        "declare it or check the spelling".to_string());
                    Err(err)
                }
            }
            Kind::Var(name) => {
                if let Some(t) = env.types.get(name) {
                    env.refs.insert(name.clone());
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
                if let Some(info) = env.funcs.get(name) {
                    // RFC 0005: funcion con contratos no vale como valor
                    if !info.requires.is_empty() || !info.ensures.is_empty() {
                        let mut err = StaticError::new(
                            format!("function '{name}' has contracts and \
                                     cannot be used as a value"),
                            e.line,
                            e.col,
                            name.len(),
                        );
                        err.help = Some(format!(
                            "call '{name}' by name, or remove its contracts"));
                        return Err(err);
                    }
                    return Ok(func_type_of(info));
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
            Kind::Call { f, args } => {
                self.check_call(e, f, args, env, statics, "call")
            }
            Kind::Fnlit { params, ret, body } => self.check_fnlit(
                e, params, ret.as_ref(), body, env, statics),
            Kind::If { .. } => self.check_if_node(e, env, statics),
            Kind::VarDecl { .. } | Kind::Assign { .. }
            | Kind::ExprStmt { .. } | Kind::Each { .. }
            | Kind::While { .. } | Kind::Loop { .. }
            | Kind::Cases { .. } | Kind::Return { .. }
            | Kind::Spawn { .. }
            | Kind::Stop | Kind::Skip => {
                // una sentencia en posicion de expresion no existe
                Err(StaticError::new(
                    format!("cannot evaluate '{}' as an expression",
                            kind_name(&e.kind)),
                    e.line,
                    e.col,
                    1,
                ))
            }
            Kind::Bin { .. } => self.check_bin(e, env, statics),
            Kind::In { a, ty } => {
                self.check_expr(a, env, statics)?;
                self.check_type_ctx(ty, statics, e.line, e.col)?;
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
                    Ty::List(elem, ..) => {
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
                    Ty::Map(k, v, ..) => {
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
                        &Ty::List(Box::new(Ty::Any), 0, 0),
                        self.aliases,
                        Some("only lists and maps can be indexed".to_string()),
                    )),
                }
            }
            Kind::Field { a, name } => {
                let ta = self.check_expr(a, env, statics)?;
                let tares = resolve(&ta, self.aliases);
                if name == "len" {
                    let ok = matches!(&tares, Ty::List(_, ..) | Ty::Map(_, _, ..))
                        || matches!(&tares, Ty::Base(b) if b == "Text");
                    if ok {
                        return Ok(Ty::Base("Int".into()));
                    }
                    return Err(type_mismatch(
                        a,
                        &ta,
                        &Ty::List(Box::new(Ty::Any), 0, 0),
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
                            self.retype_to(&arg.v, wt);
                        }
                        Trit::Yes => {
                            self.retype_to(&arg.v, wt);
                        }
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
                // El tipo del constructor es la estructura
                // desplegada (espejo del espec): la identidad
                // nominal viaja en el valor (palabra 0).
                Ok(Ty::Struct(want_fields.clone()))
            }
            Kind::List { elems } => {
                if elems.is_empty() {
                    return Ok(Ty::List(Box::new(Ty::Never), 0, 0));
                }
                let mut types = Vec::new();
                for x in elems {
                    self.check_expr(x, env, statics)?;
                    types.push(self.lit_elem_ty(x, env));
                }
                for (x, t) in elems.iter().zip(types.iter()) {
                    if is_linear_type(t, self.aliases) {
                        let mut err = StaticError::new(
                            "linear value cannot be stored in a list"
                                .to_string(),
                            x.line, x.col, 1,
                        );
                        err.help = Some(
                            "move the value instead of storing it in a list"
                                .to_string());
                        return Err(err);
                    }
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
                // ramas contenedor de pareado mixto (p. ej.
                // [Int] | [Int|Real] como elemento): los literales
                // elemento se construyen planos uniformes, que es
                // como los lee el impresor plano del exterior
                if Self::mixed_container_union(&u, self.aliases) {
                    for x in elems {
                        self.force_flat_literal(x);
                    }
                }
                Ok(Ty::List(Box::new(u), 0, 0))
            }
            Kind::Map { pairs } => {
                if pairs.is_empty() {
                    return Ok(Ty::Map(Box::new(Ty::Never), Box::new(Ty::Never), 0, 0));
                }
                let mut kt: Option<Ty> = None;
                let mut vt: Option<Ty> = None;
                for (kx, vx) in pairs {
                    self.check_expr(kx, env, statics)?;
                    self.check_expr(vx, env, statics)?;
                    let tk = self.lit_elem_ty(kx, env);
                    let tv = self.lit_elem_ty(vx, env);
                    if is_linear_type(&tk, self.aliases)
                        || is_linear_type(&tv, self.aliases)
                    {
                        let bad = if is_linear_type(&tk, self.aliases) {
                            kx
                        } else {
                            vx
                        };
                        let mut err = StaticError::new(
                            "linear value cannot be stored in a map"
                                .to_string(),
                            bad.line, bad.col, 1,
                        );
                        err.help = Some(
                            "move the value instead of storing it in a map"
                                .to_string());
                        return Err(err);
                    }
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
                if Self::mixed_container_union(&vt, self.aliases) {
                    for (_, vx) in pairs {
                        self.force_flat_literal(vx);
                    }
                }
                Ok(Ty::Map(Box::new(kt), Box::new(vt), 0, 0))
            }
        }
    }

    // =========================================== funciones (RFC 0003)

    fn check_cond(
        &self,
        node: &Node,
        env: &mut Scope,
        statics: &mut Vec<StaticError>,
        note: &str,
    ) -> Result<(), StaticError> {
        let tc = self.check_expr(node, env, statics)?;
        let boolt = Ty::Base("Bool".into());
        match subset3(&tc, &boolt, self.aliases) {
            Trit::No => Err(type_mismatch(
                node, &tc, &boolt, self.aliases,
                Some(note.to_string()))),
            Trit::Unknown => {
                node.guard.replace(Some(boolt));
                Ok(())
            }
            Trit::Yes => Ok(()),
        }
    }

    fn check_if_node(
        &self,
        e: &Node,
        env: &mut Scope,
        statics: &mut Vec<StaticError>,
    ) -> Result<Ty, StaticError> {
        if let Kind::If { cond, then, els, .. } = &e.kind {
            self.check_cond(cond, env, statics,
                            "'if' needs a Bool condition")?;
            if env.cs.is_none() {
                let then_ty = self.check_block(then, env, statics)?;
                return match els {
                    None => Ok(Ty::None_),
                    Some(b) => {
                        let else_ty = self.check_block(b, env, statics)?;
                        Ok(Ty::union(then_ty, else_ty))
                    }
                };
            }
            // RFC 0005: flujo con ramas y fusión de estados
            let ctx = self.ctx();
            let pre = env.cs.clone().unwrap();
            let mut cs_then = pre.clone();
            contract::apply_branch(&mut cs_then, cond, true, Some(format!("if:{}:T", cond.line)), (&env.types, &env.funcs), &ctx);
            env.cs = Some(cs_then.clone());
            let then_ty = self.check_block(then, env, statics)?;
            let end_then = env.cs_end.clone().unwrap_or_else(|| cs_then.clone());
            let then_ret = returns_always(then);
            match els {
                None => {
                    let mut fall = pre.clone();
                    contract::apply_branch(&mut fall, cond, false, Some(format!("if:{}:F", cond.line)), (&env.types, &env.funcs), &ctx);
                    let states = if then_ret {
                        vec![fall]
                    } else {
                        vec![end_then, fall]
                    };
                    env.cs = Some(contract::merge_many(states, &pre));
                    Ok(Ty::None_)
                }
                Some(b) => {
                    let mut cs_else = pre.clone();
                    contract::apply_branch(&mut cs_else, cond, false, Some(format!("if:{}:F", cond.line)), (&env.types, &env.funcs), &ctx);
                    env.cs = Some(cs_else.clone());
                    let else_ty = self.check_block(b, env, statics)?;
                    let end_else =
                        env.cs_end.clone().unwrap_or_else(|| cs_else.clone());
                    let else_ret = returns_always(b);
                    let states = if then_ret && !else_ret {
                        vec![end_else]
                    } else if else_ret && !then_ret {
                        vec![end_then]
                    } else {
                        vec![end_then, end_else]
                    };
                    env.cs = Some(contract::merge_many(states, &pre));
                    Ok(Ty::union(then_ty, else_ty))
                }
            }
        } else {
            Err(StaticError::new("internal: not an if".to_string(),
                                 e.line, e.col, 1))
        }
    }

    fn check_call(
        &self,
        e: &Node,
        f: &Node,
        args: &[Node],
        env: &mut Scope,
        statics: &mut Vec<StaticError>,
        site_kind: &str,
    ) -> Result<Ty, StaticError> {
        // RFC 0005: llamada por nombre a funcion con 'requires' no pasa
        // por el caso Var (quedaria prohibida como valor); se anota la
        // obligacion y se prueba tras checar los argumentos
        let mut contracted: Option<FnInfo> = None;
        let tf: Ty = match &f.kind {
            Kind::Var(nm) if !env.types.contains_key(nm) => {
                match env.funcs.get(nm) {
                    Some(info) if !info.builtin_print => {
                        let t = func_type_of(info);
                        f.ty.replace(Some(t.clone()));
                        if !info.requires.is_empty() {
                            contracted = Some(info.clone());
                        }
                        t
                    }
                    _ => self.check_expr(f, env, statics)?,
                }
            }
            _ => self.check_expr(f, env, statics)?,
        };
        // print builtin: variadic, cada argumento debe ser imprimible
        if let Kind::Var(n) = &f.kind {
            let is_builtin = env.funcs.get(n)
                .map(|i| i.builtin_print).unwrap_or(false)
                && !env.types.contains_key(n);
            if is_builtin {
                for a in args {
                    let ta = self.check_expr(a, env, statics)?;
                    if matches!(resolve(&ta, self.aliases), Ty::Func(..)) {
                        let mut err = StaticError::new(
                            "cannot print a function".to_string(),
                            a.line, a.col, 1,
                        );
                        err.help = Some(
                            "call it first or pass a value".to_string());
                        return Err(err);
                    }
                    // T-0027 f.2: una variable se imprime por su tipo
                    // declarado, no por el ensanchado (`Bool | none`,
                    // no `Bool | Int`).
                    let ta_eff = self.eff_decl_ty(a, env);
                    if !printable_arg(&ta_eff, self.aliases)
                        && !literal_printable(a, self.aliases)
                    {
                        let mut err = StaticError::new(
                            format!(
                                "the compiler cannot print a value of type {} yet",
                                tino_syntax::types::render(&ta, self.aliases, false)
                            ),
                            a.line, a.col, 1,
                        );
                        err.note = Some(
                            "the reference interpreter prints it; the compiler catches up later"
                                .to_string(),
                        );
                        return Err(err);
                    }
                }
                return Ok(Ty::None_);
            }
        }
        // RFC 0007: palabras de biblioteca de concurrencia
        if let Kind::Var(n) = &f.kind {
            if !env.types.contains_key(n) {
                if let Some(bname) = env.funcs.get(n)
                    .and_then(|i| i.builtin_conc.clone())
                {
                    return self.check_conc_call(
                        &bname, e, args, env, statics);
                }
            }
        }
        // RFC 0008: biblioteca general (push/read/save/text)
        if let Kind::Var(n) = &f.kind {
            if !env.types.contains_key(n) {
                if let Some(bname) = env.funcs.get(n)
                    .and_then(|i| i.builtin_lib.clone())
                {
                    return self.check_lib_call(
                        &bname, e, args, env, statics);
                }
            }
        }
        let rf = resolve(&tf, self.aliases);
        let (argtys, ret) = match &rf {
            Ty::Func(at, rt) => (at.clone(), (**rt).clone()),
            _ => {
                let mut err = StaticError::new(
                    format!("cannot call a value of type {}",
                            render_ty(&tf, self.aliases, false)),
                    e.line, e.col, 1,
                );
                err.help = Some("only functions can be called".to_string());
                return Err(err);
            }
        };
        let fname = match &f.kind {
            Kind::Var(n) => n.clone(),
            _ => "function".to_string(),
        };
        if args.len() != argtys.len() {
            let mut err = StaticError::new(
                format!("wrong number of arguments for '{fname}': expected {}, found {}", argtys.len(), args.len()),
                e.line, e.col, 1,
            );
            err.note = Some("wrong call signature".to_string());
            err.help = Some("check the number of arguments".to_string());
            return Err(err);
        }
        // firmas para el emparejamiento de 'change'
        let sig: Option<Vec<tino_syntax::parser::Param>> =
            if let Kind::Var(n) = &f.kind {
                env.local_sigs.get(n).cloned()
                    .or_else(|| env.funcs.get(n)
                        .map(|i| i.params.clone()))
            } else if let Kind::Fnlit { params, .. } = &f.kind {
                Some(params.clone())
            } else {
                None
            };
        // RFC 0004, 4: anota en cada argumento si la firma lo declara change
        for (i, a) in args.iter().enumerate() {
            let sc = match &sig {
                Some(sp) => i < sp.len() && sp[i].change,
                None => a.change_arg.get(),
            };
            a.change_sig.set(sc);
        }
        let mut seen_change: HashSet<String> = HashSet::new();
        let mut change_resets: Vec<String> = Vec::new();
        for (i, (a, want)) in args.iter().zip(argtys.iter()).enumerate() {
            let ta = self.check_expr(a, env, statics)?;
            if a.change_arg.get() {
                let nm = match &a.kind {
                    Kind::Var(n) => n.clone(),
                    _ => {
                        return Err(StaticError::new(
                            "'change' argument must be a variable".to_string(),
                            a.line, a.col, 1,
                        ));
                    }
                };
                if !seen_change.insert(nm.clone()) {
                    let mut err = StaticError::new(
                        format!("variable '{nm}' passed with 'change' twice"),
                        a.line, a.col, nm.len(),
                    );
                    err.help = Some("pass it once".to_string());
                    return Err(err);
                }
                let mi = env.muts.get(&nm);
                let ok = match mi {
                    Some(m) => !(m.param && !m.change) && !m.loop_,
                    None => false,
                };
                if !ok {
                    let help = if mi.map(|m| m.loop_).unwrap_or(false) {
                        "use a variable declared before the loop".to_string()
                    } else {
                        format!("declare it as 'change {nm}: T' to allow assignment")
                    };
                    let mut err = StaticError::new(
                        format!("variable '{nm}' cannot be passed with 'change'"),
                        a.line, a.col, nm.len(),
                    );
                    err.help = Some(help);
                    return Err(err);
                }
                // el permiso se concede en la firma Y en la llamada
                if let Some(sp) = &sig {
                    if i < sp.len() && !sp[i].change {
                        let mut err = StaticError::new(
                            format!("cannot pass 'change' to parameter '{}': it is not declared with 'change'",
                                    sp[i].name),
                            a.line, a.col, 1,
                        );
                        err.help = Some(format!(
                            "declare it as 'change {}: {}'",
                            sp[i].name, render_ty(want, self.aliases, false)));
                        return Err(err);
                    }
                    if i < sp.len() && sp[i].change {
                        change_resets.push(nm.clone());
                    }
                }
            }
            match subset3(&ta, want, self.aliases) {
                Trit::No => {
                    return Err(type_mismatch(
                        a, &ta, want, self.aliases,
                        Some(format!(
                            "argument {} does not fit the parameter type",
                            i + 1)),
                    ));
                }
                Trit::Unknown => {
                    a.guard.replace(Some(want.clone()));
                }
                Trit::Yes => {
                    // T-0032: Chan(Any) -> Chan(T) es Yes
                    // ciego; la cola manda.
                    if chan_any_needs_guard(&ta, want, self.aliases) {
                        a.guard.replace(Some(want.clone()));
                    }
                }
            }
            // T-0033: canal inferido pasado directo a un
            // parametro `Chan(T)` declarado de una funcion
            // nombrada: se registra el alias para el refinado
            // del cuerpo llamante (ver chan_refine_map).
            if let Kind::Var(n) = &f.kind {
                let named = !env.types.contains_key(n)
                    && env.funcs.get(n).map_or(false, |info| {
                        !info.builtin_print
                            && info.builtin_conc.is_none()
                            && info.builtin_lib.is_none()
                    });
                if named {
                    if let Kind::Var(cn) = &a.kind {
                        if let Some(g) =
                            self.chan_decl_gen.borrow().get(cn).copied()
                        {
                            if let Ty::Chan(el, ..) =
                                resolve(want, self.aliases)
                            {
                                if !matches!(
                                    resolve(&el, self.aliases),
                                    Ty::Any
                                ) {
                                    self.chan_param_aliases
                                        .borrow_mut()
                                        .entry((g, cn.clone()))
                                        .or_default()
                                        .push((n.clone(), i, (*el).clone()));
                                }
                            }
                        }
                    }
                }
            }
        }
        // RFC 0005: probar el 'requires' del callee contra los argumentos
        if let Some(info) = &contracted {
            if env.cs.is_some() {
                let ctx = self.ctx();
                let proof = {
                    let cs = env.cs.as_mut().unwrap();
                    let pth = cs.path.clone();
                    contract::cert_site_push(
                        site_kind, &fname, f.line as i64, f.col as i64, &pth);
                    let r = contract::prove_call(
                        info, args, cs, (&env.types, &env.funcs), &ctx);
                    contract::cert_site_pop();
                    r
                };
                if proof == Some(false) {
                    let mut err = StaticError::new(
                        format!("'requires' of '{fname}' is provably \
                                 false here"),
                        f.line, f.col, fname.len(),
                    );
                    err.help = Some(
                        "these argument values can never satisfy it"
                            .to_string());
                    return Err(err);
                }
                if proof.is_none() {
                    let mut err = StaticError::new(
                        format!("cannot prove 'requires' of '{fname}' at \
                                 this call"),
                        f.line, f.col, fname.len(),
                    );
                    err.help = Some(
                        "make the argument values provably satisfy it: \
                         narrow their types or values"
                            .to_string());
                    return Err(err);
                }
            }
        }
        for (a, want) in args.iter().zip(argtys.iter()) {
            self.retype_to(a, want);
        }
        // tras la llamada, todo 'change' vuelve a opaco
        if env.cs.is_some() {
            let cs = env.cs.as_mut().unwrap();
            for nm in &change_resets {
                contract::reset_var(cs, nm);
            }
        }
        Ok(ret)
    }

    fn conc_arity(
        &self,
        name: &str,
        e: &Node,
        nargs: usize,
        want: usize,
    ) -> Result<(), StaticError> {
        if nargs != want {
            let mut err = StaticError::new(
                format!("wrong number of arguments for '{name}': expected {}, found {}",
                        want, nargs),
                e.line, e.col, 1,
            );
            err.note = Some("wrong call signature".to_string());
            err.help = Some("check the number of arguments".to_string());
            return Err(err);
        }
        Ok(())
    }

    fn conc_chan_arg(
        &self,
        a: &Node,
        env: &mut Scope,
        statics: &mut Vec<StaticError>,
        who: &str,
    ) -> Result<Ty, StaticError> {
        let ta = self.check_expr(a, env, statics)?;
        let r = resolve(&ta, self.aliases);
        match &r {
            Ty::Chan(_, ..) => Ok(r),
            _ => Err(type_mismatch(
                a, &ta, &Ty::Chan(Box::new(Ty::Any), 0, 0), self.aliases,
                Some(format!("'{who}' needs a channel")),
            )),
        }
    }

    fn conc_cap_arg(
        &self,
        a: &Node,
        env: &mut Scope,
        statics: &mut Vec<StaticError>,
        who: &str,
    ) -> Result<Ty, StaticError> {
        let ta = self.check_expr(a, env, statics)?;
        let r = resolve(&ta, self.aliases);
        match &r {
            Ty::Shared(_, ..) | Ty::Permit(_, ..) => Ok(r),
            _ => Err(type_mismatch(
                a, &ta, &Ty::Shared(Box::new(Ty::Any), 0, 0), self.aliases,
                Some(format!(
                    "'{who}' needs a shared block or a permit")),
            )),
        }
    }

    fn check_conc_call(
        &self,
        name: &str,
        e: &Node,
        args: &[Node],
        env: &mut Scope,
        statics: &mut Vec<StaticError>,
    ) -> Result<Ty, StaticError> {
        for a in args {
            if a.change_arg.get() {
                return Err(StaticError::new(
                    format!("'{name}' does not accept 'change' arguments"),
                    a.line, a.col, 1,
                ));
            }
        }
        match name {
            "channel" => {
                self.conc_arity(name, e, args.len(), 1)?;
                let ta = self.check_expr(&args[0], env, statics)?;
                let intt = Ty::Base("Int".into());
                match subset3(&ta, &intt, self.aliases) {
                    Trit::No => {
                        return Err(type_mismatch(
                            &args[0], &ta, &intt, self.aliases,
                            Some("channel capacity must be Int".to_string()),
                        ));
                    }
                    Trit::Unknown => {
                        args[0].guard.replace(Some(intt));
                    }
                    Trit::Yes => {}
                }
                Ok(Ty::Chan(Box::new(Ty::Any), 0, 0))
            }
            "send" => {
                self.conc_arity(name, e, args.len(), 2)?;
                let rc = self.conc_chan_arg(&args[0], env, statics, "send")?;
                let elem = match &rc {
                    Ty::Chan(el, ..) => (**el).clone(),
                    _ => unreachable!(),
                };
                let tv = self.check_expr(&args[1], env, statics)?;
                // inferencia de canal: anota el tipo enviado a
                // un canal inferido (`Any` al declararse) de este
                // cuerpo. El registro va por `chan_decl_gen` (solo
                // los inferidos estan ahi), no por el elemento
                // actual: en las pasadas refinadas el elemento ya
                // es concreto y el punto fijo de `check_block2`
                // necesita los envios de cada pasada.
                if let Kind::Var(cn) = &args[0].kind {
                    if let Some(g) =
                        self.chan_decl_gen.borrow().get(cn).copied()
                    {
                        self.chan_sends
                            .borrow_mut()
                            .entry((g, cn.clone()))
                            .or_default()
                            .push(tv.clone());
                    }
                }
                match subset3(&tv, &elem, self.aliases) {
                    Trit::No => {
                        return Err(type_mismatch(
                            &args[1], &tv, &elem, self.aliases,
                            Some("sent value does not fit the channel type"
                                .to_string()),
                        ));
                    }
                    Trit::Unknown => {
                        args[1].guard.replace(Some(elem));
                    }
                    Trit::Yes => {
                        if chan_any_needs_guard(&tv, &elem, self.aliases) {
                            args[1].guard.replace(Some(elem.clone()));
                        }
                    }
                }
                Ok(Ty::None_)
            }
            "recv" => {
                self.conc_arity(name, e, args.len(), 1)?;
                let rc = self.conc_chan_arg(&args[0], env, statics, "recv")?;
                Ok(match rc {
                    Ty::Chan(el, ..) => *el,
                    _ => unreachable!(),
                })
            }
            "shared" => {
                self.conc_arity(name, e, args.len(), 1)?;
                let tv = self.check_expr(&args[0], env, statics)?;
                if is_linear_type(&tv, self.aliases) {
                    let mut err = StaticError::new(
                        "linear value cannot be stored in a shared block"
                            .to_string(),
                        args[0].line, args[0].col, 1,
                    );
                    err.help = Some(
                        "a block holds plain values, not capabilities"
                            .to_string());
                    return Err(err);
                }
                Ok(Ty::Shared(Box::new(tv), 0, 0))
            }
            "permit" => {
                self.conc_arity(name, e, args.len(), 1)?;
                let ta = self.check_expr(&args[0], env, statics)?;
                let r = resolve(&ta, self.aliases);
                match &r {
                    Ty::Shared(el, ..) => Ok(Ty::Permit(el.clone(), 0, 0)),
                    _ => Err(type_mismatch(
                        &args[0], &ta,
                        &Ty::Shared(Box::new(Ty::Any), 0, 0), self.aliases,
                        Some("'permit' needs the owner handle (Shared); a Permit is already a capability"
                            .to_string()),
                    )),
                }
            }
            "reclaim" => {
                self.conc_arity(name, e, args.len(), 1)?;
                let ta = self.check_expr(&args[0], env, statics)?;
                let r = resolve(&ta, self.aliases);
                match &r {
                    Ty::Permit(el, ..) => Ok(Ty::Shared(el.clone(), 0, 0)),
                    _ => Err(type_mismatch(
                        &args[0], &ta,
                        &Ty::Permit(Box::new(Ty::Any), 0, 0), self.aliases,
                        Some("'reclaim' needs a Permit".to_string()),
                    )),
                }
            }
            "get" => {
                self.conc_arity(name, e, args.len(), 1)?;
                let r = self.conc_cap_arg(&args[0], env, statics, "get")?;
                Ok(match r {
                    Ty::Shared(el, ..) | Ty::Permit(el, ..) => *el,
                    _ => unreachable!(),
                })
            }
            "set" => {
                self.conc_arity(name, e, args.len(), 2)?;
                let r = self.conc_cap_arg(&args[0], env, statics, "set")?;
                let elem = match &r {
                    Ty::Shared(el, ..) | Ty::Permit(el, ..) => (**el).clone(),
                    _ => unreachable!(),
                };
                let tv = self.check_expr(&args[1], env, statics)?;
                match subset3(&tv, &elem, self.aliases) {
                    Trit::No => {
                        return Err(type_mismatch(
                            &args[1], &tv, &elem, self.aliases,
                            Some("stored value does not fit the block type"
                                .to_string()),
                        ));
                    }
                    Trit::Unknown => {
                        args[1].guard.replace(Some(elem));
                    }
                    Trit::Yes => {
                        if chan_any_needs_guard(&tv, &elem, self.aliases) {
                            args[1].guard.replace(Some(elem.clone()));
                        }
                    }
                }
                Ok(Ty::None_)
            }
            "spawn" => Err(StaticError::new(
                "'spawn' is a statement, not a call: use 'spawn f(args)'"
                    .to_string(),
                e.line, e.col, 5,
            )),
            _ => Err(StaticError::new(
                format!("'{name}' is not a concurrency builtin"),
                e.line, e.col, name.len(),
            )),
        }
    }

    /// RFC 0008: palabras de biblioteca generales (push/read/save/text),
    /// espejo de check_lib_call de reference/tino_spec.py.
    fn check_lib_call(
        &self,
        name: &str,
        e: &Node,
        args: &[Node],
        env: &mut Scope,
        statics: &mut Vec<StaticError>,
    ) -> Result<Ty, StaticError> {
        for a in args {
            if a.change_arg.get() {
                return Err(StaticError::new(
                    format!("'{name}' does not accept 'change' arguments"),
                    a.line, a.col, 1,
                ));
            }
        }
        let textt = Ty::Base("Text".into());
        let bytest = Ty::Base("Bytes".into());
        match name {
            "push" => {
                e.lib_push.set(true);
                self.conc_arity(name, e, args.len(), 2)?;
                let ta = self.check_expr(&args[0], env, statics)?;
                let r = resolve(&ta, self.aliases);
                let elem = match &r {
                    Ty::List(el, ..) => (**el).clone(),
                    Ty::Any => {
                        args[0].guard.replace(Some(
                            Ty::List(Box::new(Ty::Any), 0, 0)));
                        Ty::Any
                    }
                    _ => {
                        return Err(type_mismatch(
                            &args[0], &ta,
                            &Ty::List(Box::new(Ty::Any), 0, 0),
                            self.aliases,
                            Some("'push' needs a list".to_string()),
                        ));
                    }
                };
                let tv = self.check_expr(&args[1], env, statics)?;
                if is_linear_type(&tv, self.aliases) {
                    let mut err = StaticError::new(
                        "linear value cannot be stored in a list"
                            .to_string(),
                        args[1].line, args[1].col, 1,
                    );
                    err.help = Some(
                        "move the value instead of storing it in a list"
                            .to_string());
                    return Err(err);
                }
                let rv = subset3(&tv, &elem, self.aliases);
                if rv != Trit::No {
                    self.retype_to(&args[1], &elem);
                }
                let out_elem = if matches!(rv, Trit::Yes) {
                    elem
                } else {
                    Ty::union(elem, tv)
                };
                Ok(Ty::List(Box::new(out_elem), 0, 0))
            }
            "read" => {
                self.conc_arity(name, e, args.len(), 1)?;
                let ta = self.check_expr(&args[0], env, statics)?;
                match subset3(&ta, &textt, self.aliases) {
                    Trit::No => {
                        return Err(type_mismatch(
                            &args[0], &ta, &textt, self.aliases,
                            Some("'read' needs a Text path".to_string()),
                        ));
                    }
                    Trit::Unknown => {
                        args[0].guard.replace(Some(textt));
                    }
                    Trit::Yes => {}
                }
                Ok(bytest)
            }
            "save" => {
                self.conc_arity(name, e, args.len(), 2)?;
                let ta = self.check_expr(&args[0], env, statics)?;
                match subset3(&ta, &textt, self.aliases) {
                    Trit::No => {
                        return Err(type_mismatch(
                            &args[0], &ta, &textt, self.aliases,
                            Some("'save' needs a Text path".to_string()),
                        ));
                    }
                    Trit::Unknown => {
                        args[0].guard.replace(Some(textt));
                    }
                    Trit::Yes => {}
                }
                let tv = self.check_expr(&args[1], env, statics)?;
                match subset3(&tv, &bytest, self.aliases) {
                    Trit::No => {
                        return Err(type_mismatch(
                            &args[1], &tv, &bytest, self.aliases,
                            Some("'save' needs Bytes data".to_string()),
                        ));
                    }
                    Trit::Unknown => {
                        args[1].guard.replace(Some(bytest));
                    }
                    Trit::Yes => {}
                }
                Ok(Ty::None_)
            }
            "text" => {
                self.conc_arity(name, e, args.len(), 1)?;
                let ta = self.check_expr(&args[0], env, statics)?;
                match subset3(&ta, &bytest, self.aliases) {
                    Trit::No => {
                        return Err(type_mismatch(
                            &args[0], &ta, &bytest, self.aliases,
                            Some("'text' needs Bytes".to_string()),
                        ));
                    }
                    Trit::Unknown => {
                        args[0].guard.replace(Some(bytest));
                    }
                    Trit::Yes => {}
                }
                Ok(textt)
            }
            _ => Err(StaticError::new(
                format!("'{name}' is not a library builtin"),
                e.line, e.col, name.len(),
            )),
        }
    }

    fn check_fnlit(
        &self,
        e: &Node,
        params: &[tino_syntax::parser::Param],
        ret: Option<&Ty>,
        body: &[Node],
        env: &mut Scope,
        statics: &mut Vec<StaticError>,
    ) -> Result<Ty, StaticError> {
        let outer_t = std::mem::take(&mut env.types);
        let outer_d = std::mem::take(&mut env.decl);
        let outer_m = std::mem::take(&mut env.muts);
        let outer_sigs = std::mem::take(&mut env.local_sigs);
        let outer_blocks = std::mem::take(&mut env.blocks);
        let outer_locals = std::mem::take(&mut env.locals);
        let outer_refs = std::mem::take(&mut env.refs);
        let outer_loop = env.loop_depth;
        let outer_ret = env.ret.take();
        let outer_infn = env.in_fn;
        let outer_cs = env.cs.clone();
        let outer_fn = env.fn_ctx.take();
        env.types = outer_t.clone();
        env.decl = outer_d.clone();
        env.muts = outer_m.clone();
        env.local_sigs = outer_sigs.clone();
        env.blocks = Vec::new();
        env.push_block();
        env.locals = HashSet::new();
        env.refs = HashSet::new();
        env.loop_depth = 0;
        env.in_fn = true;
        env.ret = Some(ret.cloned().unwrap_or(Ty::None_));
        // RFC 0005: estado fresco (los hechos exteriores llegan opacos)
        {
            let ctx = self.ctx();
            env.cs = Some(contract::init_fnlit_cs(
                params, outer_cs.as_ref(), &outer_t, e.line, &ctx));
        }
        env.fn_ctx = None;
        let mut result = Ok(Ty::None_);
        let mut seen: HashSet<String> = HashSet::new();
        for pr in params {
            if let Err(err) = self.check_type_ctx(&pr.ty, statics, pr.line, pr.col) {
                result = Err(err);
                break;
            }
            if !seen.insert(pr.name.clone()) {
                result = Err(StaticError::new(
                    format!("duplicate parameter '{}'", pr.name),
                    pr.line, pr.col, pr.len,
                ));
                break;
            }
            env.types.insert(pr.name.clone(), pr.ty.clone());
            env.decl.insert(pr.name.clone(), pr.ty.clone());
            env.muts.insert(pr.name.clone(), Mut {
                change: pr.change, loop_: false, param: true,
            });
            env.blocks.last_mut().unwrap().insert(pr.name.clone());
            env.locals.insert(pr.name.clone());
        }
        if result.is_ok() {
            result = (|| {
                let ret_ty = self.check_block2(body, env, statics)?;
                if !returns_always(body) {
                    let want = env.ret.clone().unwrap_or(Ty::None_);
                    match subset3(&ret_ty, &want, self.aliases) {
                        Trit::No => {
                            let node = block_value_node(body)
                                .unwrap_or(e);
                            return Err(type_mismatch(
                                anchor_node(node), &ret_ty, &want, self.aliases,
                                Some("the function must end with a value of its return type".to_string()),
                            ));
                        }
                        Trit::Unknown => {
                            if let Some(node) = block_value_node(body) {
                                node.guard.replace(Some(want));
                            }
                        }
                        Trit::Yes => {
                            if chan_any_needs_guard(
                                &ret_ty, &want, self.aliases)
                            {
                                if let Some(node) = block_value_node(body) {
                                    node.guard.replace(Some(want));
                                }
                            }
                        }
                    }
                }
                Ok(Ty::None_)
            })();
        }
        // capturas: variables libres del entorno exterior (por copia)
        let body_refs = std::mem::take(&mut env.refs);
        if result.is_ok() {
            let mut caps: Vec<String> = body_refs.iter()
                .filter(|n| outer_t.contains_key(*n)
                    && !env.locals.contains(*n))
                .cloned().collect();
            caps.sort();
            let captys: Vec<Ty> = caps
                .iter()
                .map(|n| {
                    outer_d.get(n).cloned()
                        .or_else(|| outer_t.get(n).cloned())
                        .unwrap_or(Ty::None_)
                })
                .collect();
            e.captures.replace(Some(caps));
            e.cap_ty.replace(Some(captys));
        }
        env.types = outer_t;
        env.decl = outer_d;
        env.muts = outer_m;
        env.local_sigs = outer_sigs;
        env.blocks = outer_blocks;
        env.locals = outer_locals;
        env.refs = outer_refs.union(&body_refs).cloned().collect();
        env.loop_depth = outer_loop;
        env.ret = outer_ret;
        env.in_fn = outer_infn;
        env.cs = outer_cs;
        env.fn_ctx = outer_fn;
        result.map(|_| {
            let mut info = FnInfo {
                params: params.to_vec(),
                ret: ret.cloned().unwrap_or(Ty::None_),
                builtin_print: false, builtin_conc: None,
                builtin_lib: None,
                requires: vec![],
                ensures: vec![],
                result_bounds: None,
            };
            info.params = params.to_vec();
            func_type_of(&info)
        })
    }

    /// Firmas de todas las funciones antes de chequear cuerpos (permite
    /// la recursion mutua) y forma de 'main' (RFC 0003, seccion 2).
    fn pass_signatures(
        &self,
        items: &[Item],
        file_of: &[usize],
        statics: &mut Vec<StaticError>,
    ) -> Result<HashMap<String, FnInfo>, StaticError> {
        let mut funcs: HashMap<String, FnInfo> = HashMap::new();
        for (idx, it) in items.iter().enumerate() {
            let before = statics.len();
            let r: Result<(), StaticError> = (|| {
                if let Item::Fundef {
                    name, params, ret, line, col, len, requires, ensures, ..
                } = it
                {
                    if funcs.contains_key(name) {
                        let mut err = StaticError::new(
                            format!("function '{name}' is already defined"),
                            *line, *col, *len,
                        );
                        err.help = Some("remove one of the definitions"
                                        .to_string());
                        return Err(err);
                    }
                    if self.aliases.contains_key(name) {
                        let mut err = StaticError::new(
                            format!("'{name}' is a type, not a function"),
                            *line, *col, *len,
                        );
                        err.note = Some(
                            "types and functions share one namespace"
                                .to_string());
                        return Err(err);
                    }
                    for pr in params {
                        self.check_type_ctx(&pr.ty, statics, pr.line, pr.col)?;
                    }
                    if let Some(r) = ret {
                        self.check_type_ctx(r, statics, *line, *col)?;
                    }
                    funcs.insert(name.clone(), FnInfo {
                        params: params.clone(),
                        ret: ret.clone().unwrap_or(Ty::None_),
                        builtin_print: false, builtin_conc: None,
                        builtin_lib: None,
                        requires: requires.clone(),
                        ensures: ensures.clone(),
                        result_bounds: None,
                    });
                }
                Ok(())
            })();
            for e in &mut statics[before..] {
                if e.file.is_none() {
                    e.file = Some(file_of[idx]);
                }
            }
            if let Err(mut e) = r {
                if e.file.is_none() {
                    e.file = Some(file_of[idx]);
                }
                return Err(e);
            }
        }
        if !funcs.contains_key("print") {
            funcs.insert("print".to_string(), FnInfo {
                params: vec![],
                ret: Ty::None_,
                builtin_print: true, builtin_conc: None,
                builtin_lib: None,
                requires: vec![],
                ensures: vec![],
                result_bounds: None,
            });
        }
        for bn in ["spawn", "channel", "send", "recv", "shared",
                   "permit", "reclaim", "get", "set"] {
            if !funcs.contains_key(bn) {
                funcs.insert(bn.to_string(), FnInfo {
                    params: vec![],
                    ret: Ty::None_,
                    builtin_print: false,
                    builtin_conc: Some(bn.to_string()),
                    builtin_lib: None,
                    requires: vec![],
                    ensures: vec![],
                    result_bounds: None,
                });
            }
        }
        // RFC 0008: biblioteca general; solo si el usuario no las definio
        for bn in ["push", "read", "save", "text"] {
            if !funcs.contains_key(bn) {
                funcs.insert(bn.to_string(), FnInfo {
                    params: vec![],
                    ret: Ty::None_,
                    builtin_print: false,
                    builtin_conc: None,
                    builtin_lib: Some(bn.to_string()),
                    requires: vec![],
                    ensures: vec![],
                    result_bounds: None,
                });
            }
        }
        // forma de main
        for (idx, it) in items.iter().enumerate() {
            if let Item::Fundef { name, params, ret, line, col, .. } = it {
                if name == "main" {
                    if !params.is_empty() {
                        let mut err = StaticError::new(
                            "main must take no arguments".to_string(),
                            *line, *col, 4,
                        );
                        err.help = Some("remove the parameters".to_string());
                        err.file = Some(file_of[idx]);
                        return Err(err);
                    }
                    if let Some(r) = ret {
                        if !matches!(resolve(r, self.aliases),
                                     Ty::Base(b) if b == "none")
                            && !matches!(r, Ty::None_)
                        {
                            let mut err = StaticError::new(
                                "main must return none".to_string(),
                                *line, *col, 4,
                            );
                            err.help = Some(
                                "remove the return type or use none"
                                    .to_string());
                            err.file = Some(file_of[idx]);
                            return Err(err);
                        }
                    }
                }
            }
        }
        // RFC 0005: contratos de cada función (tipado, fragmento, cotas)
        let mut fnames: Vec<String> = Vec::new();
        for it in items {
            if let Item::Fundef { name, .. } = it {
                fnames.push(name.clone());
            }
        }
        let mut file_of_name: HashMap<String, usize> = HashMap::new();
        for (idx, it) in items.iter().enumerate() {
            if let Item::Fundef { name, .. } = it {
                file_of_name.insert(name.clone(), file_of[idx]);
            }
        }
        for nm in fnames {
            let mut info = funcs[&nm].clone();
            if let Err(mut e) = self.validate_contracts(&mut info, &funcs) {
                if e.file.is_none() {
                    e.file = file_of_name.get(&nm).copied();
                }
                return Err(e);
            }
            funcs.insert(nm, info);
        }
        Ok(funcs)
    }

    /// RFC 0005: tipa y valida el fragmento de los contratos de una
    /// función; anota `result_bounds` y los tipos de los nodos cláusula.
    fn validate_contracts(
        &self,
        info: &mut FnInfo,
        funcs: &HashMap<String, FnInfo>,
    ) -> Result<(), StaticError> {
        let ctx = self.ctx();
        let mut params: HashMap<String, (Ty, bool)> = HashMap::new();
        for p in &info.params {
            params.insert(p.name.clone(), (p.ty.clone(), p.change));
        }
        let ret_t = info.ret.clone();
        for kind_requires in [true, false] {
            let nclauses = if kind_requires {
                info.requires.len()
            } else {
                info.ensures.len()
            };
            for idx in 0..nclauses {
                let clause: &Node = if kind_requires {
                    &info.requires[idx]
                } else {
                    &info.ensures[idx]
                };
                let mut scope = Scope::empty();
                scope.push_block();
                for (pn, (pty, ch)) in &params {
                    scope.types.insert(pn.clone(), pty.clone());
                    scope.muts.insert(pn.clone(), Mut {
                        change: *ch, loop_: false, param: true,
                    });
                }
                scope.types.insert("result".to_string(), ret_t.clone());
                scope.funcs = funcs.clone();
                let mut scratch: Vec<StaticError> = Vec::new();
                let t = self.check_expr(clause, &mut scope, &mut scratch)?;
                let boolt = Ty::Base("Bool".to_string());
                if subset3(&t, &boolt, self.aliases) != Trit::Yes {
                    let kind =
                        if kind_requires { "requires" } else { "ensures" };
                    return Err(type_mismatch(
                        clause, &t, &boolt, self.aliases,
                        Some(format!("'{kind}' must be a Bool expression")),
                    ));
                }
                contract::validate_clause_fragment(
                    clause, kind_requires, &params, &ctx)?;
            }
        }
        let bounds = contract::solve_result_bounds(
            &info.params.clone(), &ret_t, &info.ensures.clone(), &ctx);
        info.result_bounds = Some(bounds);
        Ok(())
    }

    fn check_fundef(
        &self,
        name: &str,
        params: &[tino_syntax::parser::Param],
        ret: Option<&Ty>,
        body: &[Node],
        funcs: &HashMap<String, FnInfo>,
        statics: &mut Vec<StaticError>,
        line: usize,
        col: usize,
        len: usize,
    ) -> Result<(), StaticError> {
        let _ = name;
        let mut env = Scope::empty();
        env.funcs = funcs.clone();
        env.push_block();
        env.in_fn = true;
        env.ret = Some(ret.cloned().unwrap_or(Ty::None_));
        let mut seen: HashSet<String> = HashSet::new();
        for pr in params {
            self.check_type_ctx(&pr.ty, statics, pr.line, pr.col)?;
            if !seen.insert(pr.name.clone()) {
                let mut err = StaticError::new(
                    format!("duplicate parameter '{}'", pr.name),
                    pr.line, pr.col, pr.len,
                );
                err.help = Some(
                    "give each parameter a distinct name".to_string());
                return Err(err);
            }
            env.types.insert(pr.name.clone(), pr.ty.clone());
            env.decl.insert(pr.name.clone(), pr.ty.clone());
            env.muts.insert(pr.name.clone(), Mut {
                change: pr.change, loop_: false, param: true,
            });
            env.blocks.last_mut().unwrap().insert(pr.name.clone());
            env.locals.insert(pr.name.clone());
        }
        // RFC 0005: estado de flujo inicial desde la firma y el requires
        let (req_clauses, ens_clauses) = match funcs.get(name) {
            Some(info) => (info.requires.clone(), info.ensures.clone()),
            None => (vec![], vec![]),
        };
        {
            let ctx = self.ctx();
            let cs0 =
                contract::init_fundef_cs(name, params, &req_clauses, (&env.types, &env.funcs), &ctx);
            env.cs = Some(cs0);
        }
        let _cert_guard = CertCtxGuard::new(name);
        env.fn_ctx = Some((name.to_string(), ens_clauses.clone()));
        let ret_ty = self.check_block2(body, &mut env, statics)?;
        mv_function(params, body, &HashMap::new(), funcs, self.aliases)?;
        if !returns_always(body) {
            let want = env.ret.clone().unwrap_or(Ty::None_);
            match subset3(&ret_ty, &want, self.aliases) {
                Trit::No => {
                    let fallback;
                    let node = match block_value_node(body) {
                        Some(n) => n,
                        None => {
                            fallback = Node::new(Kind::Lit(Lit::None_), 1, 1);
                            &fallback
                        }
                    };
                    return Err(type_mismatch(
                        anchor_node(node), &ret_ty, &want, self.aliases,
                        Some("the function must end with a value of its return type".to_string()),
                    ));
                }
                Trit::Unknown => {
                    if let Some(node) = block_value_node(body) {
                        node.guard.replace(Some(want));
                    }
                }
                Trit::Yes => {
                    if chan_any_needs_guard(&ret_ty, &want, self.aliases) {
                        if let Some(node) = block_value_node(body) {
                            node.guard.replace(Some(want));
                        }
                    }
                }
            }
        }
        // RFC 0005: obligación de ensures al retorno implícito
        if !ens_clauses.is_empty() && !returns_always(body) {
            let mut cs_use = match env.cs_end.take() {
                Some(c) => c,
                None => env.cs.clone().unwrap_or_default(),
            };
            let ctx = self.ctx();
            let (rf, rfin, rlen) =
                contract::implicit_result(body, &ret_ty, &mut cs_use, (&env.types, &env.funcs), &ctx);
            let pth = cs_use.path.clone();
            contract::cert_site_push("return", name, line as i64, col as i64, &pth);
            let proof = contract::prove_ensures(
                &ens_clauses, &mut cs_use, &ctx, &rf, &rfin, rlen);
            contract::cert_site_pop();
            if proof == Some(false) {
                let mut err = StaticError::new(
                    format!("'ensures' of '{name}' is provably false at \
                             the end of the function"),
                    line, col, len,
                );
                err.help = Some(
                    "this return value can never satisfy it".to_string());
                return Err(err);
            }
            if proof.is_none() {
                let mut err = StaticError::new(
                    format!("cannot prove 'ensures' of '{name}' at the \
                             end of the function"),
                    line, col, len,
                );
                err.help = Some(
                    "return a value that provably satisfies it, or \
                     strengthen 'requires'"
                        .to_string());
                return Err(err);
            }
        }
        Ok(())
    }

    /// Chequea un cuerpo de función; si declara canales
    /// inferidos (`x = channel(n)`, elemento `Any`), recoge los
    /// tipos de cada `send(x, v)` directo y, cuando todos son
    /// concretos y `x` no escapa, re-chequea declarando `x` con
    /// el elemento dado por la union de los envíos (sano: todo
    /// `recv(x)` solo puede producir esos tipos). Si la segunda
    /// pasada introduce errores, se restaura la primera. Sin
    /// envíos (o con escape) el elemento queda `Any` y la
    /// compuerta honesta de impresión se mantiene.
    fn check_block2(
        &self,
        body: &[Node],
        env: &mut Scope,
        statics: &mut Vec<StaticError>,
    ) -> Result<Ty, StaticError> {
        let gen = self.chan_next.get();
        self.chan_next.set(gen + 1);
        let saved_gen = self.chan_gen.get();
        self.chan_gen.set(gen);
        let saved_decl = self.chan_decl_gen.borrow().clone();
        let n_err = statics.len();
        let ret1 = self.check_block(body, env, statics)?;
        // `send`/`recv` del usuario sombrean a los builtin:
        // sin builtin no hay registro fiable de envios.
        let user_builtin = ["send", "recv"].iter().any(|bn| {
            env.funcs
                .get(*bn)
                .map_or(false, |i| i.builtin_conc.as_deref() != Some(*bn))
        });
        let drain_sends = |checker: &Self| -> Vec<(String, Vec<Ty>)> {
            let mut mine: Vec<(String, Vec<Ty>)> = Vec::new();
            let mut sends = checker.chan_sends.borrow_mut();
            let keys: Vec<(usize, String)> = sends
                .keys()
                .filter(|(g, _)| *g == gen)
                .cloned()
                .collect();
            for k in keys {
                if let Some(v) = sends.remove(&k) {
                    mine.push((k.1, v));
                }
            }
            mine
        };
        // La pasada 1 puede traer errores de la compuerta `Any`
        // (p. ej. imprimir un `recv`): el refinado corre igual.
        // Punto fijo: un envio puede ser el `recv` de otro canal
        // refinado (`send(y, recv(x))`), asi que se re-chequea
        // hasta que el mapa de refinado deja de cambiar (tope de
        // iteraciones: sin convergencia se restaura la pasada 1).
        let mut refine = self.chan_refine_map(
            gen, body, drain_sends(self), user_builtin, &env.funcs);
        let result = if refine.is_empty() {
            Ok(ret1)
        } else {
            let base_refine =
                std::mem::take(&mut *self.chan_refine.borrow_mut());
            let mut outcome: Option<Ty> = None;
            for _ in 0..8 {
                {
                    let mut cur = self.chan_refine.borrow_mut();
                    *cur = base_refine.clone();
                    cur.extend(refine.clone());
                }
                clear_pass_caches(body);
                let mut scratch: Vec<StaticError> = Vec::new();
                let r = self.check_block(body, env, &mut scratch);
                let refine2 = self.chan_refine_map(
                    gen, body, drain_sends(self), user_builtin, &env.funcs);
                let stable = refine2 == refine;
                refine = refine2;
                if stable {
                    if let Ok(ret2) = r {
                        if scratch.is_empty() {
                            outcome = Some(ret2);
                        }
                    }
                    break;
                }
            }
            *self.chan_refine.borrow_mut() = base_refine;
            match outcome {
                Some(ret2) => {
                    // Refinado sano y estable: se retiran solo
                    // los errores de la compuerta de imprimir
                    // `Any` (limitacion del compilador que el
                    // refinado cura; el espec si imprime `Any`).
                    // Los demas errores de la primera pasada son
                    // del espec sobre `Any` (aritmetica, unarios:
                    // rc 2 en ambos) y el refinado no los vuelve
                    // validos: se conservan.
                    let tail: Vec<StaticError> =
                        statics.drain(n_err..).collect();
                    statics.extend(tail.into_iter().filter(|e| {
                        !e.msg.starts_with(
                            "the compiler cannot print a value of type",
                        )
                    }));
                    Ok(ret2)
                }
                None => {
                    // Restaurar errores y anotaciones de la
                    // primera pasada tal cual.
                    statics.truncate(n_err);
                    clear_pass_caches(body);
                    self.check_block(body, env, statics)
                }
            }
        };
        self.chan_sends
            .borrow_mut()
            .retain(|(g, _), _| *g != gen);
        *self.chan_decl_gen.borrow_mut() = saved_decl;
        self.chan_gen.set(saved_gen);
        result
    }

    /// Mapa de refinado de `check_block2` para una pasada:
    /// union de los tipos de los `send` directos por canal y,
    /// cuando un canal inferido se pasa a parametros `Chan(T)`
    /// (T-0033) de forma unica y cada callee solo usa ese
    /// parametro como canal de `send`/`recv`, el elemento
    /// declarado `T`. Sin envios ni parametros, sin refinado.
    fn chan_refine_map(
        &self,
        gen: usize,
        body: &[Node],
        mine: Vec<(String, Vec<Ty>)>,
        user_builtin: bool,
        funcs: &HashMap<String, FnInfo>,
    ) -> HashMap<(usize, String), Ty> {
        let mut refine: HashMap<(usize, String), Ty> = HashMap::new();
        if user_builtin {
            return refine;
        }
        let mut by_name: HashMap<String, Vec<Ty>> = mine.into_iter().collect();
        {
            let aliases = self.chan_param_aliases.borrow();
            for (g, nm) in aliases.keys() {
                if *g == gen {
                    by_name.entry(nm.clone()).or_default();
                }
            }
        }
        for (name, tvs) in &by_name {
            if tvs.iter().any(|t| {
                matches!(resolve(t, self.aliases), Ty::Any)
            }) {
                continue;
            }
            // T-0033: sitios (funcion, indice, elemento) que
            // recibieron este canal inferido como argumento.
            let mut param_elem: Option<Ty> = None;
            let mut param_sites: Vec<(String, usize)> = Vec::new();
            let mut param_bad = false;
            {
                let aliases = self.chan_param_aliases.borrow();
                if let Some(list) = aliases.get(&(gen, name.clone())) {
                    if !list.is_empty() {
                        let mut sites: Vec<(String, usize, String)> =
                            Vec::new();
                        for (fname, idx, el) in list {
                            let key = (
                                fname.clone(),
                                *idx,
                                render_ty(el, self.aliases, false),
                            );
                            if !sites.contains(&key) {
                                sites.push(key);
                            }
                        }
                        let elems: HashSet<&String> =
                            sites.iter().map(|site| &site.2).collect();
                        if elems.len() != 1 {
                            param_bad = true;
                        } else {
                            param_elem = Some(list[0].2.clone());
                            for (fname, idx, _) in &sites {
                                param_sites.push((fname.clone(), *idx));
                                let ok = funcs.get(fname).map_or(
                                    false,
                                    |info| {
                                        info.params.get(*idx).map_or(
                                            false,
                                            |prm| {
                                                self.func_bodies
                                                    .borrow()
                                                    .get(fname)
                                                    .map_or(false, |fb| {
                                                        !chan_var_escapes(
                                                            fb, &prm.name)
                                                    })
                                            },
                                        )
                                    },
                                );
                                if !ok {
                                    param_bad = true;
                                }
                            }
                        }
                    }
                }
            }
            if param_bad {
                continue;
            }
            let escapes = if param_elem.is_some() {
                let sites = &param_sites;
                chan_var_escapes_param(body, name, &|cn, ix| {
                    sites.iter().any(|(f2, i2)| f2 == cn && *i2 == ix)
                })
            } else {
                chan_var_escapes(body, name)
            };
            if escapes {
                continue;
            }
            let mut parts: Vec<Ty> = tvs.clone();
            if let Some(el) = param_elem {
                parts.push(el);
            }
            if parts.is_empty() {
                continue;
            }
            let mut it = parts.into_iter();
            let first = it.next().unwrap();
            let elem = it.fold(first, |a, t| Ty::union(a, t));
            refine.insert((gen, name.clone()), elem);
        }
        refine
    }

    fn check_block(
        &self,
        stmts: &[Node],
        env: &mut Scope,
        statics: &mut Vec<StaticError>,
    ) -> Result<Ty, StaticError> {
        let snap_t = env.types.clone();
        let snap_d = env.decl.clone();
        let snap_m = env.muts.clone();
        let snap_s = env.local_sigs.clone();
        let snap_cs = env.cs.clone();
        env.push_block();
        let mut last_ty = Ty::None_;
        let mut degraded = false;
        for st in stmts {
            match self.check_stmt(st, env, statics) {
                Ok(t) => last_ty = t,
                Err(err) => {
                    // T-0024 (RFC 0002 §8): todos los errores de la
                    // corrida; se anota y se sigue con la siguiente.
                    statics.push(err);
                    degraded = true;
                    self.recover_stmt(st, env);
                }
            }
        }
        env.pop_block();
        env.types = snap_t;
        env.decl = snap_d;
        env.muts = snap_m;
        env.local_sigs = snap_s;
        if snap_cs.is_some() {
            env.cs_end = env.cs.clone();
            env.cs = snap_cs;
        }
        Ok(if degraded { Ty::Never } else { last_ty })
    }

    /// T-0024: tras un error de sentencia, el entorno queda usable
    /// para seguir sin cascadas (espejo de _recover_stmt del espec).
    fn recover_stmt(&self, st: &Node, env: &mut Scope) {
        match &st.kind {
            Kind::VarDecl { name, ty, .. } => {
                if !env.types.contains_key(name)
                    && !env.in_current_block(name)
                {
                    env.declare2(name, widen(ty, self.aliases), ty.clone(), Mut::default());
                }
            }
            Kind::Assign { name, path, .. } => {
                if path.is_empty()
                    && !env.types.contains_key(name)
                    && !env.in_current_block(name)
                {
                    env.declare(name, Ty::Never, Mut::default());
                }
            }
            _ => {}
        }
    }

    fn check_stmt(
        &self,
        st: &Node,
        env: &mut Scope,
        statics: &mut Vec<StaticError>,
    ) -> Result<Ty, StaticError> {
        match &st.kind {
            Kind::VarDecl { name, ty, init, len } => {
                self.check_type_ctx(ty, statics, st.line, st.col)?;
                let ti = self.check_expr(init, env, statics)?;
                let r = subset3(&ti, ty, self.aliases);
                match r {
                    Trit::No => {
                        return Err(type_mismatch(
                            init, &ti, ty, self.aliases,
                            Some("value does not fit the declared type"
                                 .to_string()),
                        ));
                    }
                    Trit::Unknown => {
                        init.guard.replace(Some(ty.clone()));
                    }
                    Trit::Yes => {
                        if chan_any_needs_guard(&ti, ty, self.aliases) {
                            init.guard.replace(Some(ty.clone()));
                        }
                    }
                }
                if env.in_current_block(name) {
                    let mut err = StaticError::new(
                        format!("variable '{name}' is already declared"),
                        st.line, st.col, *len,
                    );
                    err.note = Some(
                        "each name is declared once per block".to_string());
                    err.help = Some(
                        "use another name or remove the first declaration"
                            .to_string());
                    return Err(err);
                }
                env.declare2(name, widen(ty, self.aliases), ty.clone(), Mut::default());
                {
                    let ctx = self.ctx();
                    contract::set_var(env, name, init, &ti, Some(ty),
                                      r == Trit::Yes, &ctx);
                }
                self.retype_to(init, ty);
                Ok(Ty::None_)
            }
            Kind::Assign { name, path, init } => {
                // un literal de funcion se declara antes de chequear su
                // cuerpo (recursion directa; el tipo solo depende de la firma)
                if path.is_empty() && !env.types.contains_key(name) {
                    if let Kind::Fnlit { params, ret, .. } = &init.kind {
                        let info = FnInfo {
                            params: params.clone(),
                            ret: ret.clone().unwrap_or(Ty::None_),
                            builtin_print: false, builtin_conc: None,
                            builtin_lib: None,
                            requires: vec![],
                            ensures: vec![],
                            result_bounds: None,
                        };
                        env.declare(name, func_type_of(&info),
                                    Mut::default());
                        env.local_sigs.insert(name.clone(),
                                              params.clone());
                    }
                }
                let ti = self.check_expr(init, env, statics)?;
                if env.types.contains_key(name) {
                    let mi = env.muts.get(name).cloned()
                        .unwrap_or_default();
                    // ancla: inicio del ultimo paso del camino (si lo
                    // hay) o la raiz; el ancho es el largo del nombre
                    let (aline, acol) = match path.last() {
                        Some(TargetStep::Field { line, col, .. })
                        | Some(TargetStep::Index { line, col, .. }) => {
                            (*line, *col)
                        }
                        None => (st.line, st.col),
                    };
                    if mi.param && !mi.change {
                        let mut err = StaticError::new(
                            format!("cannot assign to immutable parameter '{name}'"),
                            aline, acol, name.len(),
                        );
                        err.help = Some(format!(
                            "declare it as 'change {name}: T' to allow assignment"));
                        return Err(err);
                    }
                    if mi.loop_ {
                        let mut err = StaticError::new(
                            format!("cannot assign to loop variable '{name}'"),
                            aline, acol, name.len(),
                        );
                        err.help = Some(
                            "use a variable declared before the loop"
                                .to_string());
                        return Err(err);
                    }
                    let mut want = env.types[name].clone();
                    if !path.is_empty() {
                        let root_decl = env.decl.get(name).cloned();
                        want = self.path_target_type(
                            path, &want, root_decl, st.line, st.col, env,
                            statics)?;
                    }
                    let r = subset3(&ti, &want, self.aliases);
                    match r {
                        Trit::No => {
                            return Err(type_mismatch(
                                init, &ti, &want, self.aliases,
                                Some("value does not fit the variable's type".to_string()),
                            ));
                        }
                        Trit::Unknown => {
                            init.guard.replace(Some(want.clone()));
                        }
                        Trit::Yes => {
                            if chan_any_needs_guard(
                                &ti, &want, self.aliases)
                            {
                                init.guard.replace(Some(want.clone()));
                            }
                        }
                    }
                    if path.is_empty() {
                        let ctx = self.ctx();
                        contract::set_var(env, name, init, &ti, None,
                                          r == Trit::Yes, &ctx);
                    }
                    self.retype_to(init, &want);
                    return Ok(Ty::None_);
                }
                if !path.is_empty() {
                    // un camino exige una variable ya declarada (sin
                    // declaracion implicita: no se declara un campo)
                    let mut err = StaticError::new(
                        format!("assignment to undeclared variable '{name}'"),
                        st.line, st.col, name.len(),
                    );
                    err.help = Some("declare the variable first".to_string());
                    return Err(err);
                }
                // declaracion implicita con inferencia
                let mut decl_ti = ti.clone();
                if matches!(
                    resolve(&ti, self.aliases),
                    Ty::Chan(el, ..) if matches!(resolve(&el, self.aliases), Ty::Any)
                ) {
                    // canal inferido: se registra para refinar
                    // el elemento desde los envíos (check_block2)
                    self.chan_decl_gen
                        .borrow_mut()
                        .insert(name.clone(), self.chan_gen.get());
                    let key = (self.chan_gen.get(), name.clone());
                    if let Some(elem) =
                        self.chan_refine.borrow().get(&key).cloned()
                    {
                        decl_ti = Ty::Chan(Box::new(elem), 0, 0);
                    }
                }
                env.declare2(name, widen(&decl_ti, self.aliases), decl_ti, Mut::default());
                {
                    let ctx = self.ctx();
                    contract::set_var(env, name, init, &ti, None, true, &ctx);
                }
                // la variable vale una funcion: conservar su firma
                if let Kind::Fnlit { params, .. } = &init.kind {
                    env.local_sigs.insert(name.clone(), params.clone());
                } else if let Kind::Var(src) = &init.kind {
                    if let Some(p) = env.local_sigs.get(src).cloned() {
                        env.local_sigs.insert(name.clone(), p);
                    } else if let Some(info) = env.funcs.get(src) {
                        env.local_sigs.insert(name.clone(),
                                              info.params.clone());
                    }
                }
                Ok(Ty::None_)
            }
            Kind::Spawn { e } => {
                if let Some(info) = env.funcs.get("spawn") {
                    if info.builtin_conc.is_none()
                        && info.builtin_lib.is_none() && !info.builtin_print {
                        let mut err = StaticError::new(
                            "'spawn' is a user-defined function and cannot be used as a statement".to_string(),
                            st.line, st.col, 5,
                        );
                        err.help = Some(
                            "rename the function or remove the spawn statement"
                                .to_string());
                        return Err(err);
                    }
                }
                let (f, args) = match &e.kind {
                    Kind::Call { f, args } => (f, args),
                    _ => {
                        let mut err = StaticError::new(
                            "spawn requires a call".to_string(),
                            st.line, st.col, 5,
                        );
                        err.help = Some(
                            "spawn a call by name or a function literal: spawn f(args)".to_string());
                        return Err(err);
                    }
                };
                for a in args.iter() {
                    if a.change_arg.get() {
                        let mut err = StaticError::new(
                            "cannot pass 'change' to a spawned task"
                                .to_string(),
                            a.line, a.col, 1,
                        );
                        err.help = Some(
                            "a task receives copies; send the result back through a channel".to_string());
                        return Err(err);
                    }
                }
                if let Kind::Var(n) = &f.kind {
                    if !env.types.contains_key(n) {
                        if let Some(info) = env.funcs.get(n) {
                            if info.builtin_conc.is_some()
                                || info.builtin_lib.is_some()
                                || info.builtin_print
                            {
                                let mut err = StaticError::new(
                                    "spawn requires a call".to_string(),
                                    st.line, st.col, 5,
                                );
                                err.help = Some(
                                    "only user functions and function literals can be spawned".to_string());
                                return Err(err);
                            }
                        }
                    }
                }
                self.check_call(e, f, args, env, statics, "spawn")?;
                Ok(Ty::None_)
            }
            Kind::ExprStmt { e } => self.check_expr(e, env, statics),
            Kind::If { .. } => self.check_if_node(st, env, statics),
            Kind::Each { var, seq, body } => {
                let ts = self.check_expr(seq, env, statics)?;
                let seq_decl = self.eff_decl_ty(seq, env);
                let rs = resolve(&seq_decl, self.aliases);
                let elem = match &rs {
                    Ty::List(e, ..) => (**e).clone(),
                    Ty::Map(k, _, ..) => (**k).clone(),
                    _ => {
                        let mut err = StaticError::new(
                            format!("'each' needs a list or a map, found {}",
                                    render_ty(&ts, self.aliases, false)),
                            st.line, st.col, 4,
                        );
                        err.help = Some(
                            "iterate over a list or over the keys of a map"
                                .to_string());
                        return Err(err);
                    }
                };
                let pre_cs = env.cs.clone();
                let assigned = if pre_cs.is_some() {
                    contract::assigned_vars(body)
                } else {
                    HashSet::new()
                };
                if let Some(pre) = &pre_cs {
                    let mut entry = pre.clone();
                    for v in &assigned {
                        contract::reset_var(&mut entry, v);
                    }
                    entry.path.push(format!("loop:{}:in", st.line));
                    let ctx = self.ctx();
                    contract::set_loop_var(&mut entry, var, &elem, &ctx);
                    env.cs = Some(entry);
                }
                let snap_t = std::mem::take(&mut env.types);
                let snap_d = std::mem::take(&mut env.decl);
                let snap_m = std::mem::take(&mut env.muts);
                env.types = snap_t.clone();
                env.decl = snap_d.clone();
                env.muts = snap_m.clone();
                env.types.insert(var.clone(), widen(&elem, self.aliases));
                env.decl.insert(var.clone(), elem.clone());
                env.muts.insert(var.clone(), Mut {
                    change: false, loop_: true, param: false,
                });
                env.loop_depth += 1;
                let r = self.check_block(body, env, statics);
                env.loop_depth -= 1;
                env.types = snap_t;
                env.decl = snap_d;
                env.muts = snap_m;
                if let Some(pre) = &pre_cs {
                    let mut post = pre.clone();
                    for v in &assigned {
                        contract::reset_var(&mut post, v);
                    }
                    env.cs = Some(post);
                }
                r?;
                Ok(Ty::None_)
            }
            Kind::While { cond, body } => {
                self.check_cond(cond, env, statics,
                                "'while' needs a Bool condition")?;
                let pre_cs = env.cs.clone();
                let assigned = if pre_cs.is_some() {
                    contract::assigned_vars(body)
                } else {
                    HashSet::new()
                };
                if let Some(pre) = &pre_cs {
                    let mut entry = pre.clone();
                    for v in &assigned {
                        contract::reset_var(&mut entry, v);
                    }
                    entry.path.push(format!("while:{}:in", st.line));
                    let ctx = self.ctx();
                    contract::apply_branch(&mut entry, cond, true, None, (&env.types, &env.funcs), &ctx);
                    env.cs = Some(entry);
                }
                env.loop_depth += 1;
                let r = self.check_block(body, env, statics);
                env.loop_depth -= 1;
                if let Some(pre) = &pre_cs {
                    let mut post = pre.clone();
                    for v in &assigned {
                        contract::reset_var(&mut post, v);
                    }
                    env.cs = Some(post);
                }
                r?;
                Ok(Ty::None_)
            }
            Kind::Loop { body } => {
                let pre_cs = env.cs.clone();
                let assigned = if pre_cs.is_some() {
                    contract::assigned_vars(body)
                } else {
                    HashSet::new()
                };
                if let Some(pre) = &pre_cs {
                    let mut entry = pre.clone();
                    for v in &assigned {
                        contract::reset_var(&mut entry, v);
                    }
                    entry.path.push(format!("loop:{}:in", st.line));
                    env.cs = Some(entry);
                }
                env.loop_depth += 1;
                let r = self.check_block(body, env, statics);
                env.loop_depth -= 1;
                if let Some(pre) = &pre_cs {
                    let mut post = pre.clone();
                    for v in &assigned {
                        contract::reset_var(&mut post, v);
                    }
                    env.cs = Some(post);
                }
                r?;
                Ok(Ty::None_)
            }
            Kind::Cases { .. } => self.check_cases(st, env, statics),
            Kind::Stop | Kind::Skip => {
                let w = match &st.kind {
                    Kind::Stop => "stop",
                    _ => "skip",
                };
                if env.loop_depth == 0 {
                    return Err(StaticError::new(
                        format!("'{w}' outside of a loop"),
                        st.line, st.col, w.len(),
                    ));
                }
                Ok(Ty::None_)
            }
            Kind::Return { e } => {
                if !env.in_fn {
                    return Err(StaticError::new(
                        "'return' outside of a function".to_string(),
                        st.line, st.col, 6,
                    ));
                }
                let te = self.check_expr(e, env, statics)?;
                let want = env.ret.clone().unwrap_or(Ty::None_);
                match subset3(&te, &want, self.aliases) {
                    Trit::No => {
                        return Err(type_mismatch(
                            e, &te, &want, self.aliases,
                            Some("the returned value does not fit the declared return type".to_string()),
                        ));
                    }
                    Trit::Unknown => {
                        e.guard.replace(Some(want.clone()));
                    }
                    Trit::Yes => {
                        if chan_any_needs_guard(&te, &want, self.aliases) {
                            e.guard.replace(Some(want.clone()));
                        }
                    }
                }
                self.retype_to(e, &want);
                // RFC 0005: obligacion de ensures en este retorno
                let obligation = match &env.fn_ctx {
                    Some((fname, ensures))
                        if !ensures.is_empty() && env.cs.is_some() =>
                    {
                        Some((fname.clone(), ensures.clone()))
                    }
                    _ => None,
                };
                if let Some((fname, ensures)) = obligation {
                    let ctx = self.ctx();
                    let proof = {
                        let cs = env.cs.as_mut().unwrap();
                        let (rf, rfin, rlen) =
                            if matches!(&e.kind, Kind::Lit(Lit::None_)) {
                                (None,
                                 Some(vec![contract::FinVal::NoneVal]),
                                 (Some(0), None))
                            } else {
                                (Some(contract::int_form(e, cs, (&env.types, &env.funcs), &ctx)),
                                 contract::finset_body(e, cs, (&env.types, &env.funcs), &ctx),
                                 contract::len_interval(e, cs))
                            };
                        let pth = cs.path.clone();
                        contract::cert_site_push(
                            "return", &fname, st.line as i64, st.col as i64, &pth);
                        let r = contract::prove_ensures(
                            &ensures, cs, &ctx, &rf, &rfin, rlen);
                        contract::cert_site_pop();
                        r
                    };
                    if proof == Some(false) {
                        let mut err = StaticError::new(
                            format!("'ensures' of '{fname}' is provably \
                                     false at this return"),
                            st.line, st.col, 6,
                        );
                        err.help = Some(
                            "this return value can never satisfy it"
                                .to_string());
                        return Err(err);
                    }
                    if proof.is_none() {
                        let mut err = StaticError::new(
                            format!("cannot prove 'ensures' of '{fname}' \
                                     at this return"),
                            st.line, st.col, 6,
                        );
                        err.help = Some(
                            "return a value that provably satisfies it, \
                             or strengthen 'requires'"
                                .to_string());
                        return Err(err);
                    }
                }
                Ok(Ty::None_)
            }
            _ => Err(StaticError::new(
                format!("unsupported statement"),
                st.line, st.col, 1,
            )),
        }
    }

    fn check_cases(
        &self,
        st: &Node,
        env: &mut Scope,
        statics: &mut Vec<StaticError>,
    ) -> Result<Ty, StaticError> {
        let (scrut, arms, other) = match &st.kind {
            Kind::Cases { scrut, arms, other } => (scrut, arms, other),
            _ => return Err(StaticError::new("internal".into(),
                                             st.line, st.col, 1)),
        };
        let tsc = self.check_expr(scrut, env, statics)?;
        let mut seen: HashSet<String> = HashSet::new();
        for arm in arms {
            let pat = &arm.pat;
            if !is_pattern_ok(pat) {
                let mut err = StaticError::new(
                    "case pattern must be an atom, integer, boolean, or text literal".to_string(),
                    pat.line, pat.col, 1,
                );
                err.help = Some(
                    "use a variant name, a number, true/false, or text".to_string());
                return Err(err);
            }
            let tp = match &pat.kind {
                Kind::Var(n) => {
                    if env.types.contains_key(n) {
                        let mut err = StaticError::new(
                            "case pattern must be an atom, integer, boolean, or text literal".to_string(),
                            pat.line, pat.col, n.len(),
                        );
                        err.help = Some(
                            "use a variant name such as 'Red'".to_string());
                        return Err(err);
                    }
                    if !self.atoms.contains(n) {
                        let mut err = StaticError::new(
                            format!("unknown name '{n}'"),
                            pat.line, pat.col, n.len(),
                        );
                        err.help = Some(
                            "declare it or check the spelling".to_string());
                        return Err(err);
                    }
                    Ty::Name(n.clone(), pat.line, pat.col)
                }
                _ => self.check_expr(pat, env, statics)?,
            };
            match subset3(&tp, &tsc, self.aliases) {
                Trit::No => {
                    let mut err = StaticError::new(
                        format!("case {} cannot be a value of {}",
                                render_ty(&tp, self.aliases, false),
                                render_ty(&tsc, self.aliases, false)),
                        pat.line, pat.col, 1,
                    );
                    err.note = Some(format!(
                        "no value is shared with {}",
                        render_ty(&tsc, self.aliases, false)));
                    return Err(err);
                }
                Trit::Unknown => {
                    pat.guard.replace(Some(tsc.clone()));
                }
                Trit::Yes => {}
            }
            let key = pattern_key(pat);
            if !seen.insert(key.clone()) {
                let mut err = StaticError::new(
                    format!("duplicate case '{}'", pattern_render(pat)),
                    pat.line, pat.col, 1,
                );
                err.note = Some(
                    "each value is matched only once".to_string());
                return Err(err);
            }
        }
        // exhaustividad
        let mut fin_seen: HashSet<String> = HashSet::new();
        let finite = finite_members(&tsc, self.aliases, &mut fin_seen);
        if let Some(finite) = finite {
            if other.is_none() {
                let mut missing: Vec<String> = finite.iter()
                    .filter(|m| !seen.contains(*m))
                    .cloned().collect();
                missing.sort();
                if !missing.is_empty() {
                    let mut err = StaticError::new(
                        format!("cases does not cover '{}'",
                                render_ty(&tsc, self.aliases, false)),
                        st.line, st.col, 5,
                    );
                    err.note = Some(format!("missing: {}",
                                            missing.join(", ")));
                    err.help = Some(
                        "add the missing cases or an 'other' branch"
                            .to_string());
                    return Err(err);
                }
            }
        } else if other.is_none() {
            let mut err = StaticError::new(
                format!("cases on {} needs 'other'",
                        render_ty(&tsc, self.aliases, false)),
                st.line, st.col, 5,
            );
            err.note = Some(
                "no finite set of patterns covers every value".to_string());
            err.help = Some(
                "add an 'other' branch".to_string());
            return Err(err);
        }
        env.loop_depth += 1;
        let mut value: Option<Ty> = None;
        // RFC 0005: cada brazo parte del estado previo; se funden los
        // que no retornan siempre (como el 'if' de check_if_node)
        let pre_cs = env.cs.clone();
        let mut end_states: Vec<(Cs, bool)> = Vec::new();
        let mut res = Ok(());
        for (ai, arm) in arms.iter().enumerate() {
            if let Some(pre) = &pre_cs {
                env.cs = Some(pre.clone());
                if let Some(cs2) = env.cs.as_mut() {
                    cs2.path.push(format!("cases:{}:{}", st.line, ai));
                }
            }
            match self.check_block(&arm.body, env, statics) {
                Ok(v) => {
                    if let Some(pre) = &pre_cs {
                        let st = env.cs_end.clone().unwrap_or_else(|| pre.clone());
                        end_states.push((st, returns_always(&arm.body)));
                    }
                    value = Some(match value {
                        None => v,
                        Some(prev) => Ty::union(prev, v),
                    });
                }
                Err(err) => {
                    res = Err(err);
                    break;
                }
            }
        }
        if res.is_ok() {
            if let Some(o) = other {
                if let Some(pre) = &pre_cs {
                    env.cs = Some(pre.clone());
                    if let Some(cs2) = env.cs.as_mut() {
                        cs2.path.push(format!("cases:{}:{}", st.line, arms.len()));
                    }
                }
                match self.check_block(o, env, statics) {
                    Ok(v) => {
                        if let Some(pre) = &pre_cs {
                            let st =
                                env.cs_end.clone().unwrap_or_else(|| pre.clone());
                            end_states.push((st, returns_always(o)));
                        }
                        value = Some(match value {
                            None => v,
                            Some(prev) => Ty::union(prev, v),
                        });
                    }
                    Err(err) => res = Err(err),
                }
            }
        }
        env.loop_depth -= 1;
        if let Some(pre) = &pre_cs {
            let mut states: Vec<Cs> = end_states
                .into_iter()
                .filter(|(_, ret)| !ret)
                .map(|(s, _)| s)
                .collect();
            if states.is_empty() {
                states.push(pre.clone());
            }
            env.cs = Some(contract::merge_many(states, pre));
        }
        res?;
        Ok(value.unwrap_or(Ty::None_))
    }

    fn check_bin(
        &self,
        e: &Node,
        env: &mut Scope,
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
            // las funciones no se comparan (RFC 0003, seccion 5)
            if matches!(resolve(&ta, self.aliases), Ty::Func(..))
                || matches!(resolve(&tb, self.aliases), Ty::Func(..))
            {
                let mut err = StaticError::new(
                    "functions cannot be compared".to_string(),
                    e.line, e.col, 1,
                );
                err.help = Some(
                    "compare their results instead".to_string());
                return Err(err);
            }
            let ae = self.elem_exact_real(&ta);
            let be = self.elem_exact_real(&tb);
            if ae && !be {
                self.retype_to(b, &ta);
            } else if be && !ae {
                self.retype_to(a, &tb);
            }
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
        ("elem", Ty::List(x, ..)) => Some(x),
        ("elem", Ty::Chan(x, ..)) | ("elem", Ty::Shared(x, ..))
        | ("elem", Ty::Permit(x, ..)) => Some(x),
        ("key", Ty::Map(k, _, ..)) => Some(k),
        ("val", Ty::Map(_, v, ..)) => Some(v),
        ("ret", Ty::Func(_, r)) => Some(r),
        _ => None,
    }
}

fn ty_pos(t: &Ty, line: usize, col: usize) -> (usize, usize) {
    // T-0011: el ancla canonica es el nodo culpable; los contenedores
    // guardan su span desde el parser (0,0 en tipos sinteticos: ahi
    // manda el contexto que pasa el llamador).
    let (l, c) = match t {
        Ty::Name(_, l, c) => (*l, *c),
        Ty::List(_, l, c) | Ty::Chan(_, l, c) | Ty::Shared(_, l, c)
        | Ty::Permit(_, l, c) => (*l, *c),
        Ty::Map(_, _, l, c) => (*l, *c),
        _ => (0, 0),
    };
    if l == 0 {
        (line, col)
    } else {
        (l, c)
    }
}

fn store_linear_err(word: &str, t: &Ty, line: usize, col: usize) -> StaticError {
    let (l, c) = ty_pos(t, line, col);
    let mut e = StaticError::new(
        format!("linear value cannot be stored in {word}"), l, c, 1);
    e.help = Some(if word == "a shared block" || word == "a permit" {
        "a block holds plain values, not capabilities".to_string()
    } else {
        format!("move the value instead of storing it in {word}")
    });
    e
}

// ------------------------------------------------------------ RFC 0007, s4:
// analisis de flujo movido/vivo, independiente del de tipos.

fn mv_err(line: usize, col: usize, name: &str) -> StaticError {
    StaticError::new(
        format!("use of moved value '{name}'"), line, col, name.len())
}

fn mv_use(
    name: &str,
    line: usize,
    col: usize,
    env: &HashMap<String, Ty>,
    moved: &HashSet<String>,
) -> Result<(), StaticError> {
    if env.contains_key(name) && moved.contains(name) {
        return Err(mv_err(line, col, name));
    }
    Ok(())
}

fn mv_function(
    params: &[tino_syntax::parser::Param],
    body: &[Node],
    cap_env: &HashMap<String, Ty>,
    funcs: &HashMap<String, FnInfo>,
    aliases: &Aliases,
) -> Result<(), StaticError> {
    let mut env: HashMap<String, Ty> = cap_env.clone();
    for pr in params {
        if pr.change && is_linear_type(&pr.ty, aliases) {
            let mut e = StaticError::new(
                "change parameter cannot have linear type".to_string(),
                pr.line, pr.col, pr.len,
            );
            e.help = Some(
                "linear values (Shared/Permit) move; they cannot be written back".to_string());
            return Err(e);
        }
        env.insert(pr.name.clone(), pr.ty.clone());
    }
    mv_block(body, &mut env, &mut HashSet::new(), funcs, aliases)
}

fn mv_block(
    stmts: &[Node],
    env: &mut HashMap<String, Ty>,
    moved: &mut HashSet<String>,
    funcs: &HashMap<String, FnInfo>,
    aliases: &Aliases,
) -> Result<(), StaticError> {
    let snap_env = env.clone();
    let entry_moved = moved.clone();
    let mut declared: HashSet<String> = HashSet::new();
    for st in stmts {
        mv_stmt(st, env, moved, funcs, aliases, &mut declared)?;
    }
    *env = snap_env;
    for nm in &declared {
        if entry_moved.contains(nm) {
            moved.insert(nm.clone());
        } else {
            moved.remove(nm);
        }
    }
    Ok(())
}

fn mv_maybe_move_src(
    init: &Node,
    env: &HashMap<String, Ty>,
    moved: &mut HashSet<String>,
    aliases: &Aliases,
) {
    if let Kind::Var(nm) = &init.kind {
        if let Some(t) = env.get(nm) {
            if is_linear_type(t, aliases) {
                moved.insert(nm.clone());
            }
        }
    }
}

fn mv_stmt(
    st: &Node,
    env: &mut HashMap<String, Ty>,
    moved: &mut HashSet<String>,
    funcs: &HashMap<String, FnInfo>,
    aliases: &Aliases,
    declared: &mut HashSet<String>,
) -> Result<(), StaticError> {
    match &st.kind {
        Kind::VarDecl { name, ty, init, .. } => {
            mv_expr(init, env, moved, funcs, aliases)?;
            mv_maybe_move_src(init, env, moved, aliases);
            env.insert(name.clone(), widen(ty, aliases));
            declared.insert(name.clone());
            moved.remove(name);
            Ok(())
        }
        Kind::Assign { name, path, init } => {
            if path.is_empty() {
                let is_new = !env.contains_key(name);
                mv_expr(init, env, moved, funcs, aliases)?;
                mv_maybe_move_src(init, env, moved, aliases);
                if is_new {
                    let ti = init.ty();
                    env.insert(name.clone(), widen(&ti, aliases));
                    declared.insert(name.clone());
                }
                moved.remove(name);
                return Ok(());
            }
            for step in path {
                if let TargetStep::Index { idx, .. } = step {
                    mv_expr(idx, env, moved, funcs, aliases)?;
                }
            }
            mv_use(name, st.line, st.col, env, moved)?;
            mv_expr(init, env, moved, funcs, aliases)
        }
        Kind::ExprStmt { e } => mv_expr(e, env, moved, funcs, aliases),
        Kind::Spawn { e } => mv_expr(e, env, moved, funcs, aliases),
        Kind::If { cond, then, els, .. } => {
            mv_if_like(cond, then, els.as_deref(), env, moved, funcs,
                       aliases)
        }
        Kind::While { cond, body } => {
            mv_loop(Some(cond), body, env, moved, funcs, aliases)
        }
        Kind::Loop { body } => mv_loop(None, body, env, moved, funcs, aliases),
        Kind::Each { var, seq, body } => {
            mv_each(var, seq, body, env, moved, funcs, aliases)
        }
        Kind::Cases { scrut, arms, other } => {
            mv_cases(scrut, arms, other, env, moved, funcs, aliases)
        }
        Kind::Return { e } => mv_expr(e, env, moved, funcs, aliases),
        Kind::Stop | Kind::Skip => Ok(()),
        _ => Ok(()),
    }
}

fn mv_if_like(
    cond: &Node,
    then: &[Node],
    els: Option<&[Node]>,
    env: &mut HashMap<String, Ty>,
    moved: &mut HashSet<String>,
    funcs: &HashMap<String, FnInfo>,
    aliases: &Aliases,
) -> Result<(), StaticError> {
    mv_expr(cond, env, moved, funcs, aliases)?;
    let pre = moved.clone();
    *moved = pre.clone();
    mv_block(then, env, moved, funcs, aliases)?;
    let then_moved = moved.clone();
    let then_ret = returns_always(then);
    let merged = if let Some(els) = els {
        *moved = pre.clone();
        mv_block(els, env, moved, funcs, aliases)?;
        let else_moved = moved.clone();
        let else_ret = returns_always(els);
        if then_ret && !else_ret {
            else_moved
        } else if else_ret && !then_ret {
            then_moved
        } else {
            then_moved.union(&else_moved).cloned().collect()
        }
    } else if then_ret {
        pre
    } else {
        pre.union(&then_moved).cloned().collect()
    };
    *moved = merged;
    Ok(())
}

fn mv_loop(
    cond: Option<&Node>,
    body: &[Node],
    env: &mut HashMap<String, Ty>,
    moved: &mut HashSet<String>,
    funcs: &HashMap<String, FnInfo>,
    aliases: &Aliases,
) -> Result<(), StaticError> {
    let pre = moved.clone();
    let run = |entry: &HashSet<String>,
               env: &mut HashMap<String, Ty>,
               moved: &mut HashSet<String>|
     -> Result<HashSet<String>, StaticError> {
        *moved = entry.clone();
        if let Some(c) = cond {
            mv_expr(c, env, moved, funcs, aliases)?;
        }
        mv_block(body, env, moved, funcs, aliases)?;
        Ok(moved.clone())
    };
    let end1 = run(&pre, env, moved)?;
    let entry2: HashSet<String> = pre.union(&end1).cloned().collect();
    let result = if entry2 != pre {
        let end2 = run(&entry2, env, moved)?;
        pre.union(&end2).cloned().collect()
    } else {
        entry2
    };
    *moved = result;
    Ok(())
}

fn mv_each(
    var: &str,
    seq: &Node,
    body: &[Node],
    env: &mut HashMap<String, Ty>,
    moved: &mut HashSet<String>,
    funcs: &HashMap<String, FnInfo>,
    aliases: &Aliases,
) -> Result<(), StaticError> {
    mv_expr(seq, env, moved, funcs, aliases)?;
    let sty = resolve(&seq.ty(), aliases);
    let elem = match &sty {
        Ty::List(e, ..) => (**e).clone(),
        Ty::Map(k, _, ..) => (**k).clone(),
        _ => Ty::Any,
    };
    let pre = moved.clone();
    let run = |entry: &HashSet<String>,
               env: &mut HashMap<String, Ty>,
               moved: &mut HashSet<String>|
     -> Result<HashSet<String>, StaticError> {
        *moved = entry.clone();
        let old_ty = env.get(var).cloned();
        let was_moved = moved.contains(var);
        env.insert(var.to_string(), widen(&elem, aliases));
        moved.remove(var);
        let r = mv_block(body, env, moved, funcs, aliases);
        match old_ty {
            Some(t) => {
                env.insert(var.to_string(), t);
            }
            None => {
                env.remove(var);
            }
        }
        if was_moved {
            moved.insert(var.to_string());
        } else {
            moved.remove(var);
        }
        r?;
        Ok(moved.clone())
    };
    let end1 = run(&pre, env, moved)?;
    let entry2: HashSet<String> = pre.union(&end1).cloned().collect();
    let result = if entry2 != pre {
        let end2 = run(&entry2, env, moved)?;
        pre.union(&end2).cloned().collect()
    } else {
        entry2
    };
    *moved = result;
    Ok(())
}

fn mv_cases(
    scrut: &Node,
    arms: &[tino_syntax::parser::CaseArm],
    other: &Option<Vec<Node>>,
    env: &mut HashMap<String, Ty>,
    moved: &mut HashSet<String>,
    funcs: &HashMap<String, FnInfo>,
    aliases: &Aliases,
) -> Result<(), StaticError> {
    mv_expr(scrut, env, moved, funcs, aliases)?;
    let pre = moved.clone();
    let mut merged = pre.clone();
    for arm in arms {
        *moved = pre.clone();
        mv_block(&arm.body, env, moved, funcs, aliases)?;
        if !returns_always(&arm.body) {
            merged = merged.union(moved).cloned().collect();
        }
    }
    if let Some(o) = other {
        *moved = pre.clone();
        mv_block(o, env, moved, funcs, aliases)?;
        if !returns_always(o) {
            merged = merged.union(moved).cloned().collect();
        }
    }
    *moved = merged;
    Ok(())
}

fn mv_children(n: &Node) -> Vec<&Node> {
    match &n.kind {
        Kind::Bin { a, b, .. } => vec![a.as_ref(), b.as_ref()],
        Kind::Un { a } | Kind::Neg { a } => vec![a.as_ref()],
        Kind::In { a, .. } => vec![a.as_ref()],
        Kind::Index { a, idx } => vec![a.as_ref(), idx.as_ref()],
        Kind::Field { a, .. } => vec![a.as_ref()],
        Kind::Ctor { args, .. } => args.iter().map(|x| &x.v).collect(),
        Kind::List { elems } => elems.iter().collect(),
        Kind::Map { pairs } => {
            pairs.iter().flat_map(|(k, v)| [k, v]).collect()
        }
        Kind::Call { f, args } => {
            let mut v: Vec<&Node> = vec![f.as_ref()];
            v.extend(args.iter());
            v
        }
        Kind::If { cond, then, els, .. } => {
            let mut v: Vec<&Node> = vec![cond.as_ref()];
            v.extend(then.iter());
            if let Some(e) = els {
                v.extend(e.iter());
            }
            v
        }
        Kind::Fnlit { body, .. } => body.iter().collect(),
        Kind::VarDecl { init, .. } => vec![init.as_ref()],
        Kind::Assign { path, init, .. } => {
            let mut v: Vec<&Node> = Vec::new();
            for step in path {
                if let TargetStep::Index { idx, .. } = step {
                    v.push(idx.as_ref());
                }
            }
            v.push(init.as_ref());
            v
        }
        Kind::ExprStmt { e } | Kind::Return { e }
        | Kind::Spawn { e } => vec![e.as_ref()],
        Kind::Each { seq, body, .. } => {
            let mut v: Vec<&Node> = vec![seq.as_ref()];
            v.extend(body.iter());
            v
        }
        Kind::While { cond, body } => {
            let mut v: Vec<&Node> = vec![cond.as_ref()];
            v.extend(body.iter());
            v
        }
        Kind::Loop { body } => body.iter().collect(),
        Kind::Cases { scrut, arms, other } => {
            let mut v: Vec<&Node> = vec![scrut.as_ref()];
            for arm in arms {
                v.extend(arm.body.iter());
            }
            if let Some(o) = other {
                v.extend(o.iter());
            }
            v
        }
        _ => vec![],
    }
}

fn mv_find_var_node(n: &Node, name: &str) -> Option<(usize, usize)> {
    if let Kind::Var(nm) = &n.kind {
        if nm == name {
            return Some((n.line, n.col));
        }
    }
    for c in mv_children(n) {
        if let Some(p) = mv_find_var_node(c, name) {
            return Some(p);
        }
    }
    None
}

fn mv_fnlit(
    e: &Node,
    params: &[tino_syntax::parser::Param],
    body: &[Node],
    env: &mut HashMap<String, Ty>,
    moved: &mut HashSet<String>,
    funcs: &HashMap<String, FnInfo>,
    aliases: &Aliases,
) -> Result<(), StaticError> {
    let mut caps: HashMap<String, Ty> = HashMap::new();
    let cap_names = e.captures.borrow().clone().unwrap_or_default();
    for nm in &cap_names {
        if let Some(ty) = env.get(nm).cloned() {
            let (l, c) = body
                .iter()
                .find_map(|st| mv_find_var_node(st, nm))
                .unwrap_or((e.line, e.col));
            if moved.contains(nm) {
                return Err(mv_err(l, c, nm));
            }
            if is_linear_type(&ty, aliases) {
                let mut err = StaticError::new(
                    format!("linear value '{nm}' cannot be captured"),
                    l, c, nm.len(),
                );
                err.help = Some(
                    "pass it as an argument (it moves) instead of capturing it".to_string());
                return Err(err);
            }
            caps.insert(nm.clone(), ty);
        }
    }
    mv_function(params, body, &caps, funcs, aliases)
}

fn mv_arg(
    a: &Node,
    env: &mut HashMap<String, Ty>,
    moved: &mut HashSet<String>,
    funcs: &HashMap<String, FnInfo>,
    aliases: &Aliases,
    mv: bool,
) -> Result<(), StaticError> {
    if let Kind::Var(nm) = &a.kind {
        if env.contains_key(nm) {
            if moved.contains(nm) {
                return Err(mv_err(a.line, a.col, nm));
            }
            if mv {
                moved.insert(nm.clone());
            }
        }
        return Ok(());
    }
    mv_expr(a, env, moved, funcs, aliases)
}

fn mv_call(
    f: &Node,
    args: &[Node],
    env: &mut HashMap<String, Ty>,
    moved: &mut HashSet<String>,
    funcs: &HashMap<String, FnInfo>,
    aliases: &Aliases,
) -> Result<(), StaticError> {
    let fname: Option<String> = match &f.kind {
        Kind::Var(nm) => Some(nm.clone()),
        _ => None,
    };
    let mut bname: Option<String> = None;
    let mut sig_args: Option<Vec<Ty>> = None;
    if let Some(nm) = &fname {
        if env.contains_key(nm) {
            mv_use(nm, f.line, f.col, env, moved)?;
        } else if let Some(info) = funcs.get(nm) {
            if let Some(b) = &info.builtin_conc {
                bname = Some(b.clone());
            } else if !info.builtin_print {
                sig_args = Some(
                    info.params.iter().map(|p| p.ty.clone()).collect());
            }
        }
    } else {
        mv_expr(f, env, moved, funcs, aliases)?;
    }
    if sig_args.is_none() && bname.is_none() {
        if let Ty::Func(at, _) = resolve(&f.ty(), aliases) {
            sig_args = Some(at);
        }
    }
    for (i, a) in args.iter().enumerate() {
        let mut mv = false;
        if let Some(b) = &bname {
            if b == "send" && i == 1 {
                mv = true;
            } else if (b == "permit" || b == "reclaim") && i == 0 {
                mv = true;
            }
        } else if !a.change_arg.get() {
            if let Some(at) = &sig_args {
                if i < at.len() && is_linear_type(&at[i], aliases) {
                    mv = true;
                }
            }
        }
        mv_arg(a, env, moved, funcs, aliases, mv)?;
    }
    Ok(())
}

fn mv_expr(
    e: &Node,
    env: &mut HashMap<String, Ty>,
    moved: &mut HashSet<String>,
    funcs: &HashMap<String, FnInfo>,
    aliases: &Aliases,
) -> Result<(), StaticError> {
    match &e.kind {
        Kind::Var(nm) => mv_use(nm, e.line, e.col, env, moved),
        Kind::Lit(_) | Kind::Old(_) => Ok(()),
        Kind::Fnlit { params, body, .. } => {
            mv_fnlit(e, params, body, env, moved, funcs, aliases)
        }
        Kind::Call { f, args } => {
            mv_call(f, args, env, moved, funcs, aliases)
        }
        Kind::If { cond, then, els, .. } => {
            mv_if_like(cond, then, els.as_deref(), env, moved, funcs,
                       aliases)
        }
        _ => {
            for c in mv_children(e) {
                mv_expr(c, env, moved, funcs, aliases)?;
            }
            Ok(())
        }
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
        file: None,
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
    // aritmetica en i128 (como Python en el spec) y luego clamp a i64
    let a0 = ia.0 as i128;
    let a1 = ia.1 as i128;
    let b0 = ib.0 as i128;
    let b1 = ib.1 as i128;
    let cl = |v: i128| -> i64 {
        v.clamp(i64::MIN as i128, i64::MAX as i128) as i64
    };
    match op {
        "+" => Some((cl(a0 + b0), cl(a1 + b1))),
        "-" => Some((cl(a0 - b1), cl(a1 - b0))),
        "*" => {
            let vals = [a0 * b0, a0 * b1, a1 * b0, a1 * b1];
            Some((cl(*vals.iter().min()?), cl(*vals.iter().max()?)))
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
            Some((cl(*vals.iter().min()?), cl(*vals.iter().max()?)))
        }
        "%" => {
            if b0 <= 0 && 0 <= b1 {
                return None;
            }
            let m = b0.abs().max(b1.abs()) - 1;
            Some((cl(-m), cl(m)))
        }
        _ => None,
    }
}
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
        Ty::List(e, ..) => Ty::List(Box::new(expand_atom_arms(e, atom_ids)), 0, 0),
        Ty::Map(k, v, ..) => Ty::Map(
            Box::new(expand_atom_arms(k, atom_ids)),
            Box::new(expand_atom_arms(v, atom_ids)),
         0, 0),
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
            Ty::List(e, ..) => walk(e, aliases, found, seen),
            Ty::Map(k, v, ..) => {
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

/// El camino completo de reference/tino_spec.py::run_source en cuatro pasadas.
/// Resultado del chequeo: items completos (tipos, exprs, fundefs).
pub struct Checked {
    pub items: Vec<Item>,
    pub has_main: bool,
    pub statics: Vec<StaticError>,
    pub aliases: Aliases,
    pub atom_ids: HashMap<String, i64>,
    /// el usuario definio su propio 'print' (no usar el builtin)
    pub user_print: bool,
}

/// T-0032: `includes(Chan(Any), Chan(T))` es `Yes`
/// incondicional, pero la cola de un canal `Any` puede traer
/// payloads de otra clase: un destino `Chan(T)` debe caminar
/// la cola (`emit_guard`) en vez de fiarse del `Yes`. Verdadero
/// cuando el origen es `Chan(Any)` y el destino algun `Chan(_)`.
fn chan_any_needs_guard(ta: &Ty, want: &Ty, aliases: &Aliases) -> bool {
    matches!(resolve(ta, aliases), Ty::Chan(el, ..) if matches!(resolve(&el, aliases), Ty::Any))
        && matches!(resolve(want, aliases), Ty::Chan(..))
}

/// ¿El nombre `name` se usa en `stmts` fuera de la posición
/// directa de argumento de `send`/`recv` (escapa como alias,
/// argumento, valor guardado...), sombreando los builtin
/// `send`/`recv`? Sirve a la inferencia de canal de
/// `check_block2`: con escape no hay refinado sano.
fn chan_var_escapes(stmts: &[Node], name: &str) -> bool {
    chan_var_escapes_p(stmts, name, None)
}

/// Como `chan_var_escapes`, pero un uso como argumento directo
/// de una llamada a funcion nombrada tambien cuenta como
/// seguro si `param_ok`(funcion, indice) lo aprueba (T-0033:
/// parametros `Chan(T)` cuyo callee no reenvia el canal).
fn chan_var_escapes_param(
    stmts: &[Node],
    name: &str,
    param_ok: &dyn Fn(&str, usize) -> bool,
) -> bool {
    chan_var_escapes_p(stmts, name, Some(param_ok))
}

fn chan_var_escapes_p(
    stmts: &[Node],
    name: &str,
    param_ok: Option<&dyn Fn(&str, usize) -> bool>,
) -> bool {
    fn declares(st: &Node, name: &str) -> bool {
        match &st.kind {
            Kind::VarDecl { name: n, .. } => n == name,
            Kind::Assign { name: n, path, .. } => path.is_empty() && n == name,
            _ => false,
        }
    }
    fn walk_stmts(
        stmts: &[Node],
        name: &str,
        shadow: bool,
        param_ok: Option<&dyn Fn(&str, usize) -> bool>,
    ) -> bool {
        let mut shadow = shadow;
        for st in stmts {
            if walk(st, name, shadow, false, param_ok) {
                return true;
            }
            if declares(st, "send") || declares(st, "recv") {
                return true;
            }
            if matches!(&st.kind, Kind::VarDecl { name: n, .. } if n == name) {
                shadow = true;
            }
        }
        false
    }
    fn walk(
        n: &Node,
        name: &str,
        shadow: bool,
        ok_arg0: bool,
        param_ok: Option<&dyn Fn(&str, usize) -> bool>,
    ) -> bool {
        if shadow {
            return false;
        }
        match &n.kind {
            Kind::Var(v) if v == name => !ok_arg0,
            Kind::Old(v) if v == name => true,
            Kind::Call { f, args } => {
                let builtin = matches!(&f.kind, Kind::Var(b) if b == "send" || b == "recv");
                if walk(f, name, shadow, false, param_ok) {
                    return true;
                }
                args.iter().enumerate().any(|(i, a)| {
                    let ok = (builtin && i == 0) || match (&f.kind, param_ok) {
                        (Kind::Var(cn), Some(p)) => p(cn, i),
                        _ => false,
                    };
                    walk(a, name, shadow, ok, param_ok)
                })
            }
            Kind::Fnlit { params, body, .. } => {
                let sh = params.iter().any(|p| p.name == name);
                walk_stmts(body, name, sh, param_ok)
            }
            Kind::VarDecl { init, .. } => walk(init, name, shadow, false, param_ok),
            Kind::Assign { init, .. } => walk(init, name, shadow, false, param_ok),
            Kind::Bin { a, b, .. } => {
                walk(a, name, shadow, false, param_ok) || walk(b, name, shadow, false, param_ok)
            }
            Kind::Un { a } | Kind::Neg { a } => walk(a, name, shadow, false, param_ok),
            Kind::In { a, .. } => walk(a, name, shadow, false, param_ok),
            Kind::Index { a, idx } => {
                walk(a, name, shadow, false, param_ok) || walk(idx, name, shadow, false, param_ok)
            }
            Kind::Field { a, .. } => walk(a, name, shadow, false, param_ok),
            Kind::Ctor { args, .. } => {
                args.iter().any(|a| walk(&a.v, name, shadow, false, param_ok))
            }
            Kind::List { elems } => {
                elems.iter().any(|e| walk(e, name, shadow, false, param_ok))
            }
            Kind::Map { pairs } => pairs.iter().any(|(k, v)| {
                walk(k, name, shadow, false, param_ok) || walk(v, name, shadow, false, param_ok)
            }),
            Kind::ExprStmt { e } => walk(e, name, shadow, false, param_ok),
            Kind::Spawn { e } => walk(e, name, shadow, false, param_ok),
            Kind::If { cond, then, els, .. } => {
                walk(cond, name, shadow, false, param_ok)
                    || walk_stmts(then, name, shadow, param_ok)
                    || els.as_ref().map_or(false, |e| walk_stmts(e, name, shadow, param_ok))
            }
            Kind::Each { var, seq, body } => {
                walk(seq, name, shadow, false, param_ok)
                    || walk_stmts(body, name, var == name, param_ok)
            }
            Kind::While { cond, body } => {
                walk(cond, name, shadow, false, param_ok) || walk_stmts(body, name, shadow, param_ok)
            }
            Kind::Loop { body } => walk_stmts(body, name, shadow, param_ok),
            Kind::Cases { scrut, arms, other } => {
                if walk(scrut, name, shadow, false, param_ok) {
                    return true;
                }
                for arm in arms {
                    let pat_var = matches!(&arm.pat.kind, Kind::Var(v) if v == name);
                    if !pat_var && walk(&arm.pat, name, shadow, false, param_ok) {
                        return true;
                    }
                    if walk_stmts(&arm.body, name, shadow || pat_var, param_ok) {
                        return true;
                    }
                }
                other.as_ref().map_or(false, |o| walk_stmts(o, name, shadow, param_ok))
            }
            Kind::Return { e } => walk(e, name, shadow, false, param_ok),
            _ => false,
        }
    }
    walk_stmts(stmts, name, false, param_ok)
}

/// Limpia las anotaciones `ty`/`guard` que `check_block2` dejo
/// en los nodos al re-chequear un cuerpo: `check_expr` memoiza
/// en `ty`, asi que sin limpiar la pasada refinada reutilizaria
/// los tipos `Any` de la primera.
fn clear_pass_caches(stmts: &[Node]) {
    fn expr(n: &Node) {
        n.ty.borrow_mut().take();
        n.guard.borrow_mut().take();
        match &n.kind {
            Kind::Lit(_) | Kind::Var(_) | Kind::Old(_) | Kind::Stop
            | Kind::Skip => {}
            Kind::Bin { a, b, .. } => { expr(a); expr(b); }
            Kind::Un { a } | Kind::Neg { a } => expr(a),
            Kind::In { a, .. } => expr(a),
            Kind::Index { a, idx } => { expr(a); expr(idx); }
            Kind::Field { a, .. } => expr(a),
            Kind::Ctor { args, .. } => {
                for a in args { expr(&a.v); }
            }
            Kind::List { elems } => {
                for e in elems { expr(e); }
            }
            Kind::Map { pairs } => {
                for (k, v) in pairs { expr(k); expr(v); }
            }
            Kind::Call { f, args } => {
                expr(f);
                for a in args { expr(a); }
            }
            Kind::Fnlit { body, .. } => {
                for st in body { expr(st); }
            }
            Kind::VarDecl { init, .. } => expr(init),
            Kind::Assign { init, path, .. } => {
                for step in path {
                    if let TargetStep::Index { idx, .. } = step {
                        expr(idx);
                    }
                }
                expr(init);
            }
            Kind::ExprStmt { e } | Kind::Spawn { e } => expr(e),
            Kind::If { cond, then, els, .. } => {
                expr(cond);
                for st in then { expr(st); }
                if let Some(els) = els {
                    for st in els { expr(st); }
                }
            }
            Kind::Each { seq, body, .. } => {
                expr(seq);
                for st in body { expr(st); }
            }
            Kind::While { cond, body } => {
                expr(cond);
                for st in body { expr(st); }
            }
            Kind::Loop { body } => {
                for st in body { expr(st); }
            }
            Kind::Cases { scrut, arms, other } => {
                expr(scrut);
                for arm in arms {
                    expr(&arm.pat);
                    for st in &arm.body { expr(st); }
                }
                if let Some(o) = other {
                    for st in o { expr(st); }
                }
            }
            Kind::Return { e } => expr(e),
        }
    }
    for st in stmts { expr(st); }
}

pub fn run(src: &str) -> Checked {
    let mut statics: Vec<StaticError> = Vec::new();
    let items = match tino_syntax::parser::parse(src) {
        Ok(items) => items,
        Err(e) => {
            statics.push(e);
            vec![]
        }
    };
    let nf = items.len();
    run_items(items, vec![0; nf], statics)
}

/// Como run() pero con items ya expandidos de varios archivos
/// (RFC 0008): file_of[i] es el indice de items[i] en la lista de
/// archivos (0 = el principal) y etiqueta los errores estaticos.
pub fn run_files(items: Vec<Item>, file_of: Vec<usize>) -> Checked {
    run_items(items, file_of, Vec::new())
}

fn run_items(
    items: Vec<Item>,
    file_of: Vec<usize>,
    mut statics: Vec<StaticError>,
) -> Checked {
    // RFC 0009 (ffi-spec): ninguna declaracion 'extern' es valida
    // todavia; se reporta antes que cualquier otro pase (espejo del
    // ensamblado del interprete, que la rechaza al expandir modulos).
    for (idx, it) in items.iter().enumerate() {
        if let Item::ExternDecl { line, col, .. } = it {
            let mut err = StaticError::new(
                "'extern' declarations are not implemented yet".to_string(),
                *line,
                *col,
                6,
            );
            err.help = Some(
                "remove the 'extern' declaration until the FFI lands (RFC 0009)"
                    .to_string(),
            );
            err.file = Some(file_of[idx]);
            statics.push(err);
            return Checked {
                items,
                has_main: false,
                statics,
                aliases: HashMap::new(),
                atom_ids: HashMap::new(),
                user_print: false,
            };
        }
    }

    // pase 1: registrar todos los nombres (referencias hacia adelante)
    let mut aliases: Aliases = HashMap::new();
    for (idx, it) in items.iter().enumerate() {
        if let Item::Decl { name, ty, line, col } = it {
            if aliases.contains_key(name) {
                let mut err = StaticError::new(
                    format!("type '{name}' is already defined"),
                    *line,
                    *col,
                    name.len(),
                );
                err.file = Some(file_of[idx]);
                statics.push(err);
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
    let atoms_rev: HashMap<i64, String> = atom_ids
        .iter()
        .map(|(k, v)| (*v, k.clone()))
        .collect();
    let checker = Checker {
        aliases: &aliases,
        atoms: &atoms,
        atom_ids: &atom_ids,
        atoms_rev,
        chan_gen: std::cell::Cell::new(0),
        chan_next: std::cell::Cell::new(1),
        chan_decl_gen: std::cell::RefCell::new(HashMap::new()),
        chan_sends: std::cell::RefCell::new(HashMap::new()),
        chan_refine: std::cell::RefCell::new(HashMap::new()),
        chan_param_aliases: std::cell::RefCell::new(HashMap::new()),
        func_bodies: std::cell::RefCell::new(HashMap::new()),
    };
    for it in items.iter() {
        if let Item::Fundef { name, body, .. } = it {
            checker
                .func_bodies
                .borrow_mut()
                .insert(name.clone(), body.clone());
        }
    }
    for (idx, it) in items.iter().enumerate() {
        if let Item::Decl { ty, line, col, .. } = it {
            let before = statics.len();
            if let Err(e) = checker.check_type_ctx(ty, &mut statics, *line, *col) {
                statics.push(e);
            }
            for e in &mut statics[before..] {
                if e.file.is_none() {
                    e.file = Some(file_of[idx]);
                }
            }
        }
    }

    // pase 4 (RFC 0003): firmas de funciones y forma del programa
    let funcs = match checker.pass_signatures(&items, &file_of, &mut statics) {
        Ok(f) => Some(f),
        Err(e) => {
            statics.push(e);
            None
        }
    };
    let has_main = funcs.as_ref()
        .map(|f| f.contains_key("main"))
        .unwrap_or(false);
    let top_exprs: Vec<&Node> = items.iter().filter_map(|it| match it {
        Item::Expr(e) => Some(e),
        _ => None,
    }).collect();
    if has_main && !top_exprs.is_empty() {
        let first = top_exprs[0];
        let mut err = StaticError::new(
            "program has top-level expressions and 'main'".to_string(),
            first.line, first.col, 1,
        );
        err.help = Some(
            "move the expressions into 'main'".to_string());
        err.file = items
            .iter()
            .position(|it| matches!(it, Item::Expr(_)))
            .map(|i| file_of[i]);
        statics.push(err);
    }

    // pase 5: cuerpos de las funciones (T-0024: con firmas validas se
    // chequean siempre; el catch es por funcion)
    {
        if let Some(funcs) = &funcs {
            for (idx, it) in items.iter().enumerate() {
                if let Item::Fundef {
                    name, params, ret, body, line, col, len, ..
                } = it
                {
                    let before = statics.len();
                    if let Err(e) = checker.check_fundef(
                        name, params, ret.as_ref(), body, funcs,
                        &mut statics, *line, *col, *len,
                    ) {
                        statics.push(e);
                    }
                    for e in &mut statics[before..] {
                        if e.file.is_none() {
                            e.file = Some(file_of[idx]);
                        }
                    }
                }
            }
        }
    }

    // pase 6: expresiones del fragmento (solo sin 'main')
    let mut exprs: Vec<Node> = Vec::new();
    if funcs.is_some() && !has_main {
        let mut env = Scope::empty();
        env.push_block();
        env.cs = Some(Cs::new());
        if let Some(f) = &funcs {
            env.funcs = f.clone();
        }
        for (idx, it) in items.iter().enumerate() {
            if let Item::Expr(e) = it {
                let before = statics.len();
                match checker.check_expr(e, &mut env, &mut statics) {
                    Ok(_t) => exprs.push(e.clone()),
                    Err(err) => statics.push(err),
                }
                for e in &mut statics[before..] {
                    if e.file.is_none() {
                        e.file = Some(file_of[idx]);
                    }
                }
            }
        }
    }

    // T-0038: la compuerta de imprimir `Any` es una limitacion del
    // compilador (el espec imprime Any y no tiene ese error): si la
    // corrida ya trae errores genuinos del checker, el error de la
    // compuerta es ruido en cascada (p. ej. un `spawn` mal formado
    // que impide refinar el canal de un `recv` posterior) y se retira;
    // sola, queda como el rechazo honesto rc 2 de siempre.
    const GATE: &str = "the compiler cannot print a value of type";
    if statics.iter().any(|e| !e.msg.starts_with(GATE)) {
        statics.retain(|e| !e.msg.starts_with(GATE));
    }

    let user_print = items
        .iter()
        .any(|it| matches!(it, Item::Fundef { name, .. } if name == "print"));
    Checked {
        items,
        has_main,
        statics,
        aliases,
        atom_ids,
        user_print,
    }
}


impl<'a> Checker<'a> {
    /// Tipo del valor al final de un camino de escritura (RFC 0004, 4).
    /// Reglas identicas a la lectura del RFC 0002: campo de struct,
    /// indice de lista (Int) y llave de mapa. `prev_col` acompana la
    /// posicion del paso anterior para los errores de tipo.
    /// Re-anota un literal de lista/mapa con el tipo destino: su
    /// construccion debe usar el layout del destino (p. ej. una
    /// lista mixta guardada en un [Real] exacto va pareada). Recurre
    /// a los elementos literales anidados.
    /// ¿Admite el tipo el valor `none` (el mismo o una union con
    /// el)? Para no borrar presencia al re-tipificar literales.
    fn admits_none_ty(t: &Ty, aliases: &Aliases) -> bool {
        match resolve(t, aliases) {
            Ty::None_ => true,
            Ty::Union(a, b) => {
                Self::admits_none_ty(&a, aliases)
                    || Self::admits_none_ty(&b, aliases)
            }
            Ty::Where { base, .. } => Self::admits_none_ty(&base, aliases),
            _ => false,
        }
    }

    /// ¿El valor de `orig` trae un `none` en alguna posicion que
    /// el layout de `dest` no puede representar (y se perderia
    /// al construir el literal ya con el tipo destino)?
    fn presence_erased(orig: &Ty, dest: &Ty, aliases: &Aliases) -> bool {
        match (resolve(orig, aliases), resolve(dest, aliases)) {
            (Ty::None_, d) => !Self::admits_none_ty(&d, aliases),
            (Ty::Union(a, b), _) => {
                Self::presence_erased(&a, dest, aliases)
                    || Self::presence_erased(&b, dest, aliases)
            }
            (Ty::List(o, ..), Ty::List(d, ..)) => {
                Self::presence_erased(&o, &d, aliases)
            }
            (Ty::Map(ok, ov, ..), Ty::Map(dk, dv, ..)) => {
                Self::presence_erased(&ok, &dk, aliases)
                    || Self::presence_erased(&ov, &dv, aliases)
            }
            (Ty::Struct(of), Ty::Struct(df)) => of
                .iter()
                .zip(df.iter())
                .any(|((_, ot), (_, dt))| {
                    Self::presence_erased(ot, dt, aliases)
                }),
            _ => false,
        }
    }

    /// Destino injertado con la presencia que `orig` trae y
    /// `dest` no admite: la construccion conserva los tags de
    /// presencia y la guarda contra `dest` puede fallar como
    /// en el espec (`[none]` contra `[Int]`).
    fn graft_presence(orig: &Ty, dest: &Ty, aliases: &Aliases) -> Ty {
        match (resolve(orig, aliases), resolve(dest, aliases)) {
            (Ty::None_, d) => {
                if Self::admits_none_ty(&d, aliases) {
                    dest.clone()
                } else {
                    Ty::union(dest.clone(), Ty::None_)
                }
            }
            (Ty::Union(a, b), _) => {
                if Self::presence_erased(&a, dest, aliases) {
                    Self::graft_presence(&a, dest, aliases)
                } else if Self::presence_erased(&b, dest, aliases) {
                    Self::graft_presence(&b, dest, aliases)
                } else {
                    dest.clone()
                }
            }
            (Ty::List(o, ..), Ty::List(d, ..)) => Ty::List(
                Box::new(Self::graft_presence(&o, &d, aliases)),
                0,
                0,
            ),
            (Ty::Map(ok, ov, ..), Ty::Map(dk, dv, ..)) => Ty::Map(
                Box::new(Self::graft_presence(&ok, &dk, aliases)),
                Box::new(Self::graft_presence(&ov, &dv, aliases)),
                0,
                0,
            ),
            (Ty::Struct(of), Ty::Struct(df)) => Ty::Struct(
                of.iter()
                    .zip(df.iter())
                    .map(|((n, ot), (_, dt))| {
                        (
                            n.clone(),
                            Self::graft_presence(ot, dt, aliases),
                        )
                    })
                    .collect(),
            ),
            _ => dest.clone(),
        }
    }

    fn retype_to(&self, node: &Node, dest: &Ty) {
        // Nunca borrar presencia: si el valor trae `none` donde
        // el destino no lo admite, se construye con la presencia
        // injertada (y la guarda contra el destino falla).
        let orig = node
            .src_ty
            .borrow()
            .clone()
            .unwrap_or_else(|| node.ty());
        let forced;
        let dest: &Ty = if Self::presence_erased(&orig, dest, self.aliases)
        {
            forced = Self::graft_presence(&orig, dest, self.aliases);
            node.src_ty.replace(Some(forced.clone()));
            &forced
        } else {
            dest
        };
        match &node.kind {
            Kind::List { elems } => {
                let rt = resolve(dest, self.aliases);
                if let Ty::List(et, ..) = &rt {
                    if node.src_ty.borrow().is_none() {
                        let orig = node.ty.borrow().clone();
                        node.src_ty.replace(orig);
                    }
                    node.ty.replace(Some(dest.clone()));
                    let et = (**et).clone();
                    for x in elems {
                        self.retype_to(x, &et);
                    }
                } else if let Some((nty, cet)) =
                    Self::union_list_dest(dest, self.aliases)
                {
                    // destino union de listas con ramas de pareado
                    // mixto: construccion plana uniforme (ty =
                    // union) para que la impresora plana por
                    // defecto lea cualquier rama
                    if node.src_ty.borrow().is_none() {
                        let orig = node.ty.borrow().clone();
                        node.src_ty.replace(orig);
                    }
                    node.ty.replace(Some(nty));
                    for x in elems {
                        self.retype_to(x, &cet);
                    }
                }
            }
            Kind::Map { pairs } => {
                let rt = resolve(dest, self.aliases);
                if let Ty::Map(kt, vt, ..) = &rt {
                    if node.src_ty.borrow().is_none() {
                        let orig = node.ty.borrow().clone();
                        node.src_ty.replace(orig);
                    }
                    node.ty.replace(Some(dest.clone()));
                    // Clave con forma `Real` hacia una clave
                    // destino simple: el espec la acepta (si es
                    // entera) y la conserva al imprimir; sin ktag
                    // la forma se perderia en silencio. La guarda
                    // marca el contexto Check para que el codegen
                    // la rechace honesto (rc 2) al construir.
                    let kt = (**kt).clone();
                    if !Self::is_paired_elem_ty(&kt, self.aliases)
                        && node.guard.borrow().is_none()
                        && pairs.iter().any(|(k, _)| {
                            Self::key_may_carry_real_form(
                                &k.ty(),
                                self.aliases,
                            )
                        })
                    {
                        node.guard.replace(Some(dest.clone()));
                    }
                    let vt = (**vt).clone();
                    for (_, v) in pairs {
                        self.retype_to(v, &vt);
                    }
                } else if let Some((nty, ckt, cvt)) =
                    Self::union_map_dest(dest, self.aliases)
                {
                    // Un literal ya pareado por su tipo propio
                    // (valores `Real` hacia `[Text: Real] |
                    // [Text: Int]`) se construye pareado con su
                    // forma: la impresora dinamica despacha por
                    // la forma en la palabra de clase (T-0028 D2)
                    // y el plano uniforme perderia la forma
                    // flotante (los bits se imprimirian enteros).
                    let lit_paired = match resolve(&orig, self.aliases) {
                        Ty::Map(_, lv, ..) => {
                            Self::is_paired_elem_ty(&lv, self.aliases)
                        }
                        _ => false,
                    };
                    if !lit_paired {
                        // destino union de mapas mixto: plano uniforme
                        if node.src_ty.borrow().is_none() {
                            let orig = node.ty.borrow().clone();
                            node.src_ty.replace(orig);
                        }
                        node.ty.replace(Some(nty));
                        for (k, v) in pairs {
                            self.retype_to(k, &ckt);
                            self.retype_to(v, &cvt);
                        }
                    }
                }
            }
            Kind::If { then, els, .. } => {
                self.retype_block_tail(then, dest);
                if let Some(b) = els {
                    self.retype_block_tail(b, dest);
                }
            }
            Kind::Cases { arms, other, .. } => {
                for arm in arms {
                    self.retype_block_tail(&arm.body, dest);
                }
                if let Some(b) = other {
                    self.retype_block_tail(b, dest);
                }
            }
            _ => {}
        }
    }

    /// Ramas hoja de una union/interseccion (tras alias/Where).
    fn union_branches(t: &Ty, aliases: &Aliases, out: &mut Vec<Ty>) {
        match resolve(t, aliases) {
            Ty::Union(a, b) | Ty::Inter(a, b) => {
                Self::union_branches(&a, aliases, out);
                Self::union_branches(&b, aliases, out);
            }
            Ty::Where { base, .. } => {
                Self::union_branches(&base, aliases, out)
            }
            other => out.push(other),
        }
    }

    /// Destino union de listas con ramas de pareado mixto:
    /// (ty a anotar en el nodo = la union, elemento comun).
    /// None si las ramas son uniformes (el inferido ya sirve).
    fn union_list_dest(
        t: &Ty,
        aliases: &Aliases,
    ) -> Option<(Ty, Ty)> {
        let mut branches = Vec::new();
        Self::union_branches(t, aliases, &mut branches);
        let mut elems: Vec<Ty> = Vec::new();
        for b in &branches {
            match b {
                Ty::List(e, ..) => elems.push((**e).clone()),
                _ => return None,
            }
        }
        if elems.len() < 2 {
            return None;
        }
        let p0 = Self::is_paired_elem_ty(&elems[0], aliases);
        let mixed = elems
            .iter()
            .any(|e| Self::is_paired_elem_ty(e, aliases) != p0);
        if !mixed {
            return None;
        }
        let common = elems
            .into_iter()
            .reduce(|a, b| Ty::Union(Box::new(a), Box::new(b)))?;
        Some((t.clone(), common))
    }

    /// Destino union de mapas con valores de pareado mixto:
    /// (ty a anotar = la union, llave y valor comunes).
    fn union_map_dest(
        t: &Ty,
        aliases: &Aliases,
    ) -> Option<(Ty, Ty, Ty)> {
        let mut branches = Vec::new();
        Self::union_branches(t, aliases, &mut branches);
        let mut ks: Vec<Ty> = Vec::new();
        let mut vs: Vec<Ty> = Vec::new();
        for b in &branches {
            match b {
                Ty::Map(k, v, ..) => {
                    ks.push((**k).clone());
                    vs.push((**v).clone());
                }
                _ => return None,
            }
        }
        if vs.len() < 2 {
            return None;
        }
        let p0 = Self::is_paired_elem_ty(&vs[0], aliases);
        let mixed = vs
            .iter()
            .any(|v| Self::is_paired_elem_ty(v, aliases) != p0);
        if !mixed {
            return None;
        }
        let ck = ks
            .into_iter()
            .reduce(|a, b| Ty::Union(Box::new(a), Box::new(b)))?;
        let cv = vs
            .into_iter()
            .reduce(|a, b| Ty::Union(Box::new(a), Box::new(b)))?;
        Some((t.clone(), ck, cv))
    }

    /// Hojas de un tipo ya desplegadas: solo Int/Real/rango tras
    /// listas/mapas/uniones (sin `none`).
    fn leaves_numeric(t: &Ty, aliases: &Aliases) -> bool {
        match resolve(t, aliases) {
            Ty::Union(a, b) | Ty::Inter(a, b) => {
                Self::leaves_numeric(&a, aliases)
                    && Self::leaves_numeric(&b, aliases)
            }
            Ty::Where { base, .. } => {
                Self::leaves_numeric(&base, aliases)
            }
            Ty::List(e, ..) => Self::leaves_numeric(&e, aliases),
            Ty::Map(k, v, ..) => {
                Self::leaves_numeric(&k, aliases)
                    && Self::leaves_numeric(&v, aliases)
            }
            Ty::Base(b) => matches!(b.as_str(), "Int" | "Real"),
            Ty::Range { .. } => true,
            _ => false,
        }
    }

    /// ¿Union de ramas lista/mapa con pareado mixto y hojas
    /// numericas sin `none`? (p. ej. `[Int] | [Int | Real]`.)
    fn mixed_container_union(t: &Ty, aliases: &Aliases) -> bool {
        let mut branches = Vec::new();
        Self::union_branches(t, aliases, &mut branches);
        if branches.len() < 2 {
            return false;
        }
        let mut p0: Option<bool> = None;
        let mut mixed = false;
        for b in &branches {
            let p = match b {
                Ty::List(e, ..) => Self::is_paired_elem_ty(e, aliases),
                Ty::Map(k, v, ..) => {
                    Self::is_paired_elem_ty(k, aliases)
                        || Self::is_paired_elem_ty(v, aliases)
                }
                _ => return false,
            };
            match p0 {
                None => p0 = Some(p),
                Some(q) => {
                    if q != p {
                        mixed = true;
                    }
                }
            }
        }
        mixed && Self::leaves_numeric(t, aliases)
    }

    /// Fuerza construccion plana (stride sin tags) en un literal
    /// contenedor y sus literales anidados: el elemento pareado
    /// de cada nivel se anota con un sustituto plano (Int). El
    /// `src_ty` conserva el tipo inferido original.
    fn force_flat_literal(&self, node: &Node) {
        match &node.kind {
            Kind::List { elems } => {
                if node.src_ty.borrow().is_none() {
                    let orig = node.ty.borrow().clone();
                    node.src_ty.replace(orig);
                }
                let et = match resolve(&node.ty(), self.aliases) {
                    Ty::List(e, ..) => (*e).clone(),
                    _ => Ty::Base("Int".into()),
                };
                let flat = if Self::is_paired_elem_ty(&et, self.aliases) {
                    Ty::Base("Int".into())
                } else {
                    et
                };
                node.ty.replace(Some(Ty::List(Box::new(flat), 0, 0)));
                for x in elems {
                    self.force_flat_literal(x);
                }
            }
            Kind::Map { pairs } => {
                if node.src_ty.borrow().is_none() {
                    let orig = node.ty.borrow().clone();
                    node.src_ty.replace(orig);
                }
                let (kt, vt) = match resolve(&node.ty(), self.aliases) {
                    Ty::Map(k, v, ..) => ((*k).clone(), (*v).clone()),
                    _ => {
                        (Ty::Base("Int".into()), Ty::Base("Int".into()))
                    }
                };
                let fk = if Self::is_paired_elem_ty(&kt, self.aliases) {
                    Ty::Base("Int".into())
                } else {
                    kt
                };
                let fv = if Self::is_paired_elem_ty(&vt, self.aliases) {
                    Ty::Base("Int".into())
                } else {
                    vt
                };
                node.ty.replace(Some(Ty::Map(
                    Box::new(fk),
                    Box::new(fv),
                    0,
                    0,
                )));
                for (k, v) in pairs {
                    self.force_flat_literal(k);
                    self.force_flat_literal(v);
                }
            }
            Kind::If { then, els, .. } => {
                self.force_flat_block(then);
                if let Some(b) = els {
                    self.force_flat_block(b);
                }
            }
            Kind::Cases { arms, other, .. } => {
                for arm in arms {
                    self.force_flat_block(&arm.body);
                }
                if let Some(b) = other {
                    self.force_flat_block(b);
                }
            }
            _ => {}
        }
    }

    fn force_flat_block(&self, block: &[Node]) {
        if let Some(last) = block.last() {
            if let Kind::ExprStmt { e } = &last.kind {
                self.force_flat_literal(e);
            }
        }
    }

    /// Re-anota el valor final de un bloque (ultima sentencia
    /// expresion) con el tipo destino.
    fn retype_block_tail(&self, block: &[Node], dest: &Ty) {
        if let Some(last) = block.last() {
            if let Kind::ExprStmt { e } = &last.kind {
                self.retype_to(e, dest);
            }
        }
    }

    /// ¿El tipo es Real exacto (sin uniones), tras desplegar alias
    /// y `Where` (un `Pos = x: Real where ...` tambien va pareado)?
    fn is_exact_real_ty(t: &Ty, aliases: &Aliases) -> bool {
        match resolve(t, aliases) {
            Ty::Base(b) => b == "Real",
            Ty::Where { base, .. } => {
                Self::is_exact_real_ty(&base, aliases)
            }
            _ => false,
        }
    }

    /// Recolecta las banderas de un tipo para las decisiones de
    /// pareado: `num_ok` = miembros en {Int, Real, rango, none};
    /// `pres_ok` = miembros en {Int, Bool, Real, rango, none}.
    /// Espejo exacto de los predicados de codegen (`elem_paired`,
    /// `field_paired`, `presence_union`): ambos lados deben fijar
    /// el mismo layout.
    fn paired_flags(
        t: &Ty,
        aliases: &Aliases,
        num_ok: &mut bool,
        pres_ok: &mut bool,
        has_real: &mut bool,
        has_none: &mut bool,
        has_bool: &mut bool,
    ) {
        match resolve(t, aliases) {
            Ty::Union(a, b) | Ty::Inter(a, b) => {
                Self::paired_flags(&a, aliases, num_ok, pres_ok, has_real, has_none, has_bool);
                Self::paired_flags(&b, aliases, num_ok, pres_ok, has_real, has_none, has_bool);
            }
            Ty::Where { base, .. } => {
                Self::paired_flags(&base, aliases, num_ok, pres_ok, has_real, has_none, has_bool)
            }
            Ty::Base(b) if b == "Int" => {}
            Ty::Base(b) if b == "Bool" => {
                *num_ok = false;
                *has_bool = true;
            }
            Ty::Base(b) if b == "Real" => {
                *has_real = true;
            }
            Ty::Range { .. } => {}
            Ty::None_ => {
                *has_none = true;
            }
            _ => {
                *num_ok = false;
                *pres_ok = false;
            }
        }
    }

    fn paired_collect(
        t: &Ty,
        aliases: &Aliases,
    ) -> (bool, bool, bool, bool, bool) {
        let (mut num_ok, mut pres_ok) = (true, true);
        let (mut hr, mut hn, mut hb) = (false, false, false);
        Self::paired_flags(t, aliases, &mut num_ok, &mut pres_ok, &mut hr, &mut hn, &mut hb);
        (num_ok, pres_ok, hr, hn, hb)
    }

    /// ¿El tipo estatico puede portar la forma flotante de un
    /// `Real` (exacto o union numerica con Real, sin `none`)?
    fn key_may_carry_real_form(t: &Ty, aliases: &Aliases) -> bool {
        if Self::is_exact_real_ty(t, aliases) {
            return true;
        }
        let (num_ok, _, has_real, has_none, _) =
            Self::paired_collect(t, aliases);
        num_ok && has_real && !has_none
    }

    /// Elemento/campo que viaja pareado (payload, tag): `Real`
    /// exacto, union numerica con Real (`Int | Real`, tambien con
    /// rama `none`) o union de presencia escalar (`Int | none`,
    /// `Bool | none`) (T-0027 fase 2).
    fn is_paired_elem_ty(t: &Ty, aliases: &Aliases) -> bool {
        if Self::is_exact_real_ty(t, aliases) {
            return true;
        }
        let (num_ok, pres_ok, has_real, has_none, has_bool) =
            Self::paired_collect(t, aliases);
        (num_ok && has_real)
            || (pres_ok && has_none && !(has_bool && has_real))
            || bool_scalar_mix_c(t, aliases)
    }

    /// Campo de struct pareado: `Real` exacto, union numerica
    /// con Real sin `none`, o union de presencia escalar.
    fn is_paired_field_ty(t: &Ty, aliases: &Aliases) -> bool {
        if Self::is_exact_real_ty(t, aliases) {
            return true;
        }
        let (num_ok, pres_ok, has_real, has_none, has_bool) =
            Self::paired_collect(t, aliases);
        (num_ok && has_real && !has_none)
            || (pres_ok && has_none && !(has_bool && has_real))
            || bool_scalar_mix_c(t, aliases)
    }

    /// ¿La lista tiene elemento Real exacto?
    fn elem_exact_real(&self, t: &Ty) -> bool {
        let es_real = |x: &Ty| {
            matches!(resolve(x, self.aliases),
                     Ty::Base(ref b) if b.as_str() == "Real")
        };
        match resolve(t, self.aliases) {
            Ty::List(e, ..) => es_real(&e),
            _ => false,
        }
    }

    /// Tipo declarado efectivo de una cadena de lecturas (raiz
    /// variable con tipo declarado, indexaciones y campos): para
    /// la imprimibilidad, espejo del `eff_ty` de codegen.
    /// Tipo de un elemento/clave/valor de literal para la
    /// inferencia: en lecturas (variable, indice, campo) manda el
    /// tipo declarado crudo, no el ensanchado del entorno
    /// (`widen` convierte el `none` de `T | none` en `Int` y
    /// borraba la presencia de la clave de un mapa literal).
    fn lit_elem_ty(&self, x: &Node, env: &Scope) -> Ty {
        match &x.kind {
            Kind::Var(_)
            | Kind::Index { .. }
            | Kind::Field { .. } => self.eff_decl_ty(x, env),
            _ => x.ty(),
        }
    }

    fn eff_decl_ty(&self, n: &Node, env: &Scope) -> Ty {
        match &n.kind {
            Kind::Var(nm) => env
                .decl
                .get(nm)
                .cloned()
                .unwrap_or_else(|| n.ty()),
            Kind::Index { a, .. } => {
                let ct = self.eff_decl_ty(a, env);
                match resolve(&ct, self.aliases) {
                    Ty::List(e, ..) => (*e).clone(),
                    Ty::Map(_, v, ..) => {
                        Ty::union((*v).clone(), Ty::None_)
                    }
                    _ => n.ty(),
                }
            }
            Kind::Field { a, name } => {
                let ct = self.eff_decl_ty(a, env);
                match resolve(&ct, self.aliases) {
                    Ty::Struct(fs) => fs
                        .iter()
                        .find(|(f, _)| f == name)
                        .map(|(_, ft)| ft.clone())
                        .unwrap_or_else(|| n.ty()),
                    _ => n.ty(),
                }
            }
            _ => n.ty(),
        }
    }

    fn path_target_type(
        &self,
        path: &[tino_syntax::parser::TargetStep],
        root: &Ty,
        root_decl: Option<Ty>,
        line: usize,
        col: usize,
        env: &mut Scope,
        statics: &mut Vec<StaticError>,
    ) -> Result<Ty, StaticError> {
        use tino_syntax::parser::TargetStep;
        let mut ty = root.clone();
        // Tipo declarado en paralelo: fija los flags de pareado
        // (layout real del heap); `ty` (ensanchado) fija la
        // validacion y el subconjunto de la hoja.
        let mut tyd = root_decl.unwrap_or_else(|| root.clone());
        let mut prev_col = col;
        for step in path {
            let base = ty.clone();
            let tares = resolve(&base, self.aliases);
            match step {
                TargetStep::Field {
                    name, idx, off, paired, line: fl, col: fc,
                } => {
                    if name == "len" {
                        let mut err = StaticError::new(
                            "invalid assignment target".to_string(),
                            *fl, *fc, name.len(),
                        );
                        err.help = Some(
                            "assign to a variable, a field like 'p.x', or an \
                             index like 'xs[i]'"
                                .to_string(),
                        );
                        return Err(err);
                    }
                    if let Ty::Struct(fields) = &tares {
                        for (i, (f, ft)) in fields.iter().enumerate() {
                            if f == name {
                                idx.set(i as i32);
                                // offset en bytes con los campos
                                // `Real` exactos pareados (payload,
                                // tag): 16 bytes por campo pareado
                                // palabra 0: id nominal (T-0030)
                                let mut o = 8;
                                for (_, oft) in fields.iter().take(i) {
                                    o += if Self::is_paired_field_ty(
                                        oft, self.aliases,
                                    ) {
                                        16
                                    } else {
                                        8
                                    };
                                }
                                off.set(o);
                                let (p_d, ft_d) = match resolve(
                                    &tyd, self.aliases,
                                ) {
                                    Ty::Struct(dfields) => dfields
                                        .iter()
                                        .find(|(f, _)| f == name)
                                        .map(|(_, dft)| {
                                            (
                                                Self::is_paired_field_ty(
                                                    dft, self.aliases,
                                                ),
                                                dft.clone(),
                                            )
                                        })
                                        .unwrap_or((false, ft.clone())),
                                    _ => (
                                        Self::is_paired_field_ty(
                                            ft, self.aliases,
                                        ),
                                        ft.clone(),
                                    ),
                                };
                                paired.set(p_d);
                                tyd = ft_d;
                                ty = ft.clone();
                                prev_col = *fc;
                                break;
                            }
                        }
                        if prev_col == *fc {
                            continue; // encontrado arriba
                        }
                        let mut err = StaticError::new(
                            format!("struct has no field '{name}'"),
                            *fl, *fc, name.len(),
                        );
                        let names: Vec<String> =
                            fields.iter().map(|(f, _)| f.clone()).collect();
                        err.note = Some(format!("fields: {}", names.join(", ")));
                        return Err(err);
                    }
                    return Err(Self::path_dummy_mismatch(
                        line, prev_col, &base,
                        &Ty::Struct(vec![]), self.aliases,
                        "field access needs a struct",
                    ));
                }
                TargetStep::Index { idx: node, line: il, col: ic, is_map, paired } => {
                    let ti = self.check_expr(node, env, statics)?;
                    match &tares {
                        Ty::List(elem, ..) => {
                            let intt = Ty::Base("Int".into());
                            match subset3(&ti, &intt, self.aliases) {
                                Trit::No => {
                                    return Err(type_mismatch(
                                        node, &ti, &intt, self.aliases,
                                        Some("list index must be Int".to_string()),
                                    ));
                                }
                                Trit::Unknown => {
                                    node.guard.replace(Some(
                                        resolve(&intt, self.aliases),
                                    ));
                                }
                                Trit::Yes => {}
                            }
                            ty = (**elem).clone();
                            let elem_d = match resolve(&tyd, self.aliases) {
                                Ty::List(de, ..) => (*de).clone(),
                                _ => (**elem).clone(),
                            };
                            tyd = elem_d.clone();
                            // elemento pareado (payload, tag) en el
                            // heap (T-0026 f.1 / presencia T-0027 f.2)
                            if Self::is_paired_elem_ty(&elem_d, self.aliases) {
                                paired.set(true);
                            }
                        }
                        Ty::Map(k, v, ..) => {
                            is_map.set(true);
                            match subset3(&ti, k, self.aliases) {
                                Trit::No => {
                                    return Err(type_mismatch(
                                        node, &ti, k, self.aliases,
                                        Some(
                                            "map key does not fit the key type"
                                                .to_string(),
                                        ),
                                    ));
                                }
                                Trit::Unknown => {
                                    node.guard.replace(Some(
                                        resolve(k, self.aliases),
                                    ));
                                }
                                Trit::Yes => {}
                            }
                            ty = (**v).clone();
                            let val_d = match resolve(&tyd, self.aliases) {
                                Ty::Map(_, dv, ..) => (*dv).clone(),
                                _ => (**v).clone(),
                            };
                            tyd = val_d.clone();
                            // valor pareado (clave, payload, tag) con
                            // paso 24 (T-0026 f.1 / presencia T-0027 f.2)
                            if Self::is_paired_elem_ty(&val_d, self.aliases) {
                                paired.set(true);
                            }
                        }
                        _ => {
                            let _ = (il, ic);
                            return Err(Self::path_dummy_mismatch(
                                line, prev_col, &base,
                                &Ty::List(Box::new(Ty::Any), 0, 0), self.aliases,
                                "only lists and maps can be indexed",
                            ));
                        }
                    }
                    prev_col = *ic;
                }
            }
        }
        // La hoja se ensancha como en el espec (la raiz guardada ya
        // va ensanchada en profundidad, salvo el alias de struct que
        // conserva su nombre con los campos crudos: `p.x = none` con
        // campo `Int | none` choca contra `Int`, no contra la union).
        Ok(widen(&ty, self.aliases))
    }

    /// type_mismatch con posicion dada (el camino no es un nodo expr).
    fn path_dummy_mismatch(
        line: usize,
        col: usize,
        got: &Ty,
        want: &Ty,
        aliases: &Aliases,
        note: &str,
    ) -> StaticError {
        let dummy = Node::new(Kind::Lit(Lit::None_), line, col);
        type_mismatch(&dummy, got, want, aliases, Some(note.to_string()))
    }
}
