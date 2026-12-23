//! Bajada a x86-64 y escritura del ELF (RFC 0002): sin libc, sin linker.
//! La maquina ejecuta las operaciones reales con las guardas de la seccion 6;
//! los mensajes de fallo se precalculan (el fragmento del 0002 es constante)
//! y salen identicos a spec/tino_spec.py.

use crate::check::StaticError;
use crate::parser::{Kind, Lit, Node};
use crate::types::{choose_size, resolve, Aliases, Ty};
use std::collections::HashMap;

const BASE: u64 = 0x400000;
const PAGE: usize = 0x1000;

#[derive(Clone, Debug, PartialEq)]
enum Value {
    Int(i64),
    Bool(bool),
    Text(String),
    Atom(String),
}

impl Value {
    fn fmt(&self) -> String {
        match self {
            Value::Int(v) => v.to_string(),
            Value::Bool(b) => if *b { "true".into() } else { "false".into() },
            Value::Text(s) => format!("\"{s}\""),
            Value::Atom(n) => n.clone(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Reg {
    Rax = 0,
    Rcx = 1,
    Rdx = 2,
    Rsi = 6,
    Rdi = 7,
    R8 = 8,
    R9 = 9,
    R10 = 10,
}

fn rex(reg: Reg, rm: Reg) -> u8 {
    let mut r = 0x48u8;
    if (reg as u8) >= 8 {
        r |= 0x4;
    }
    if (rm as u8) >= 8 {
        r |= 0x1;
    }
    r
}
fn code(r: Reg) -> u8 {
    (r as u8) & 7
}

struct Fail {
    label: String,
    str_label: String,
    msg_len: usize,
    upto: usize,
}

struct Asm {
    path: String,
    src: String,
    b: Vec<u8>,
    labels: HashMap<String, usize>,
    rel: Vec<(usize, String)>,
    abs: Vec<(usize, String)>,
    rodata: Vec<(String, Vec<u8>)>,
    fails: Vec<Fail>,
    atom_map: HashMap<String, i32>,
    atom_slots: Vec<Option<String>>,
    str_n: usize,
    lbl_n: usize,
}

impl Asm {
    fn new() -> Asm {
        Asm {
            path: String::new(),
            src: String::new(),
            b: Vec::new(),
            labels: HashMap::new(),
            rel: Vec::new(),
            abs: Vec::new(),
            rodata: Vec::new(),
            fails: Vec::new(),
            atom_map: HashMap::new(),
            atom_slots: Vec::new(),
            str_n: 0,
            lbl_n: 0,
        }
    }
    fn here(&self) -> usize {
        self.b.len()
    }
    fn label(&mut self) -> String {
        self.lbl_n += 1;
        format!(".L{}", self.lbl_n)
    }
    fn mark(&mut self, name: &str) {
        self.labels.insert(name.to_string(), self.here());
    }
    fn rel32(&mut self, label: &str) {
        self.rel.push((self.here(), label.to_string()));
        self.b.extend(&0i32.to_le_bytes());
    }
    fn jmp(&mut self, label: &str) {
        self.b.push(0xE9);
        self.rel32(label);
    }
    fn jcc(&mut self, cc: u8, label: &str) {
        self.b.push(0x0F);
        self.b.push(0x80 + cc);
        self.rel32(label);
    }
    fn call(&mut self, label: &str) {
        self.b.push(0xE8);
        self.rel32(label);
    }
    fn push_rax(&mut self) {
        self.b.push(0x50);
    }
    fn pop_rax(&mut self) {
        self.b.push(0x58);
    }
    fn pop_rcx(&mut self) {
        self.b.push(0x59);
    }
    fn mov_rax_rcx(&mut self) {
        self.b.extend(&[0x48, 0x89, 0xC8]);
    }
    fn mov_rax_rdi(&mut self) {
        self.b.extend(&[0x48, 0x89, 0xF8]);
    }
    fn mov_rdi_rax(&mut self) {
        self.b.extend(&[0x48, 0x89, 0xC7]);
    }
    fn mov_rax_r9(&mut self) {
        self.b.extend(&[0x4C, 0x89, 0xC8]);
    }
    fn mov_r9_rax(&mut self) {
        self.b.extend(&[0x49, 0x89, 0xC1]);
    }
    fn mov_rax_imm32(&mut self, v: i32) {
        self.b.push(0xB8);
        self.b.extend(&v.to_le_bytes());
    }
    fn movabs_rax_label(&mut self, label: &str) {
        self.b.extend(&[0x48, 0xB8]);
        self.abs.push((self.here(), label.to_string()));
        self.b.extend(&0u64.to_le_bytes());
    }
    fn movabs_rcx_imm(&mut self, v: i64) {
        self.b.extend(&[0x48, 0xB9]);
        self.b.extend(&v.to_le_bytes());
    }
    fn movabs_r10_imm(&mut self, v: i64) {
        self.b.extend(&[0x49, 0xBA]);
        self.b.extend(&v.to_le_bytes());
    }
    fn mov_rsi_label(&mut self, label: &str) {
        self.b.extend(&[0x48, 0xBE]);
        self.abs.push((self.here(), label.to_string()));
        self.b.extend(&0u64.to_le_bytes());
    }
    fn mov_edi(&mut self, v: i32) {
        self.b.push(0xBF);
        self.b.extend(&v.to_le_bytes());
    }
    fn mov_edx(&mut self, v: i32) {
        self.b.push(0xBA);
        self.b.extend(&v.to_le_bytes());
    }
    fn mov_eax(&mut self, v: i32) {
        self.b.push(0xB8);
        self.b.extend(&v.to_le_bytes());
    }
    fn mov_r8_imm(&mut self, v: i32) {
        self.b.extend(&[0x49, 0xC7, 0xC0]);
        self.b.extend(&v.to_le_bytes());
    }
    fn syscall(&mut self) {
        self.b.extend(&[0x0F, 0x05]);
    }
    fn xor_rax(&mut self) {
        self.b.extend(&[0x48, 0x31, 0xC0]);
    }
    fn test_rax(&mut self) {
        self.b.extend(&[0x48, 0x85, 0xC0]);
    }
    fn test_rcx(&mut self) {
        self.b.extend(&[0x48, 0x85, 0xC9]);
    }
    fn cmp_rax_rcx(&mut self) {
        self.b.extend(&[0x48, 0x39, 0xC8]);
    }
    fn cmp_rax_imm(&mut self, v: i64) {
        if (i32::MIN as i64..=i32::MAX as i64).contains(&v) {
            self.b.push(0x48);
            self.b.push(0x3D);
            self.b.extend(&(v as i32).to_le_bytes());
        } else {
            self.movabs_rcx_imm(v);
            self.cmp_rax_rcx();
        }
    }
    fn setcc_al(&mut self, cc: u8) {
        self.b.push(0x0F);
        self.b.push(0x90 + cc);
        self.b.push(0xC0);
    }
    fn movzx_rax_al(&mut self) {
        self.b.extend(&[0x48, 0x0F, 0xB6, 0xC0]);
    }
    fn load_rbp(&mut self, off: i32, dst: Reg) {
        let d = code(dst);
        if (-128..=127).contains(&off) {
            self.b.push(rex(dst, Reg::Rdi)); // REX.W solo (rm=rbp)
            self.b.push(0x8B);
            self.b.push(0x40 | (d << 3) | 5);
            self.b.push(off as u8);
        } else {
            self.b.push(rex(dst, Reg::Rdi));
            self.b.push(0x8B);
            self.b.push(0x80 | (d << 3) | 5);
            self.b.extend(&off.to_le_bytes());
        }
    }
    fn store_rbp(&mut self, off: i32, src: Reg) {
        let d = code(src);
        if (-128..=127).contains(&off) {
            self.b.push(rex(src, Reg::Rdi));
            self.b.push(0x89);
            self.b.push(0x40 | (d << 3) | 5);
            self.b.push(off as u8);
        } else {
            self.b.push(rex(src, Reg::Rdi));
            self.b.push(0x89);
            self.b.push(0x80 | (d << 3) | 5);
            self.b.extend(&off.to_le_bytes());
        }
    }
    fn lea_rbp(&mut self, off: i32, dst: Reg) {
        let d = code(dst);
        if (-128..=127).contains(&off) {
            self.b.push(rex(dst, Reg::Rdi));
            self.b.push(0x8D);
            self.b.push(0x40 | (d << 3) | 5);
            self.b.push(off as u8);
        } else {
            self.b.push(rex(dst, Reg::Rdi));
            self.b.push(0x8D);
            self.b.push(0x80 | (d << 3) | 5);
            self.b.extend(&off.to_le_bytes());
        }
    }
    fn str_blob(&mut self, bytes: Vec<u8>) -> String {
        let name = format!(".S{}", self.str_n);
        self.str_n += 1;
        self.rodata.push((name.clone(), bytes));
        name
    }
    fn text_blob(&mut self, s: &str) -> String {
        let mut v = Vec::new();
        v.extend(&(s.len() as u64).to_le_bytes());
        v.extend(s.as_bytes());
        self.str_blob(v)
    }
    fn atom_id(&mut self, name: &str) -> i32 {
        let id = match self.atom_map.get(name) {
            Some(&i) => i,
            None => {
                let i = self.atom_slots.len() as i32;
                self.atom_map.insert(name.to_string(), i);
                i
            }
        };
        while (self.atom_slots.len() as i32) <= id {
            self.atom_slots.push(None);
        }
        if self.atom_slots[id as usize].is_none() {
            let lbl = self.text_blob(name);
            self.atom_slots[id as usize] = Some(lbl);
        }
        id
    }
    fn new_fail(&mut self, msg: &str, upto: usize) -> String {
        let label = self.label();
        let bytes = error_block(msg, &self.path.clone(), &self.src.clone())
            .into_bytes();
        let str_label = self.str_blob(bytes.clone());
        self.fails.push(Fail {
            label: label.clone(),
            str_label,
            msg_len: bytes.len(),
            upto,
        });
        label
    }
}

// cc: o=0, e=4, ne=5, b=2, a=7, s=8, ns=9, l=12, ge=13, le=14, g=15

struct Ctx {
    upto: usize,
    in_pred: bool,
}

pub struct Slots {
    expr: Vec<i32>,
    pred: i32,
    buf_end: i32,
    ctors: HashMap<usize, (i32, usize)>,
    frame: i32,
}

pub fn compile(
    exprs: &[Node],
    aliases: &Aliases,
    atom_ids: &HashMap<String, i64>,
    path: &str,
    src: &str,
) -> Result<Vec<u8>, StaticError> {
    let mut a = Asm::new();
    a.path = path.to_string();
    a.src = src.to_string();
    for (k, v) in atom_ids {
        a.atom_map.insert(k.clone(), *v as i32);
    }
    let slots = assign_slots(exprs);
    let mut ctx = Ctx { upto: 0, in_pred: false };
    let mut printers: Vec<Ty> = Vec::new();

    // ---- entrada
    a.b.push(0x55); // push rbp
    a.b.extend(&[0x48, 0x89, 0xE5]); // mov rbp, rsp
    a.b.push(0x48);
    a.b.push(0x81);
    a.b.push(0xEC);
    a.b.extend(&(-slots.frame).to_le_bytes()); // sub rsp, FRAME

    // ---- expresiones: calculan y guardan en su slot
    for (i, e) in exprs.iter().enumerate() {
        ctx.upto = i;
        a.emit(e, &slots, &mut ctx, aliases)?;
        a.pop_rax();
        a.store_rbp(slots.expr[i], Reg::Rax);
        let t = e.ty();
        check_printable(&t, aliases, e)?;
        printers.push(t);
    }

    // ---- imprimir todo y salir con 0
    for (i, t) in printers.iter().enumerate() {
        a.load_rbp(slots.expr[i], Reg::Rdi);
        a.call(&printer_for(t, aliases));
    }
    a.mov_edi(0);
    a.mov_eax(60);
    a.syscall();

    // ---- bloques de fallo (seccion 6)
    let fails = std::mem::take(&mut a.fails);
    for f in fails {
        a.mark(&f.label);
        a.mov_rsi_label(&f.str_label);
        a.mov_edx(f.msg_len as i32);
        a.mov_edi(2);
        a.mov_eax(1);
        a.syscall();
        // el mensaje ya termina en \n (como spec)
        for i in 0..f.upto {
            a.load_rbp(slots.expr[i], Reg::Rdi);
            a.call(&printer_for(&printers[i], aliases));
        }
        a.mov_edi(1);
        a.mov_eax(60);
        a.syscall();
    }

    // ---- ayudantes
    emit_helpers(&mut a, &slots);

    // ---- impresoras de structs imprimibles (recursivos)
    let mut st_seen: std::collections::HashSet<String> =
        std::collections::HashSet::new();
    let mut st_list: Vec<(String, Vec<Ty>)> = Vec::new();
    for t in &printers {
        collect_structs(t, aliases, &mut st_seen, &mut st_list);
    }
    for (name, fts) in &st_list {
        emit_struct_printer(&mut a, name, fts, aliases);
    }

    // ---- rodata: cadenas de texto, booleanos, tabla de atomos
    a.rodata.push((".Strue".into(), b"true".to_vec()));
    a.rodata.push((".Sfalse".into(), b"false".to_vec()));
    for (name, bytes) in std::mem::take(&mut a.rodata) {
        a.mark(&name);
        a.b.extend(&bytes);
    }
    // la tabla de atomos siempre existe (p_atom la referencia),
    // indexada por el id global de declaracion
    let slots = a.atom_slots.clone();
    a.mark(".ATOMS");
    for slot in slots {
        match slot {
            Some(lbl) => {
                a.abs.push((a.here(), lbl));
                a.b.extend(&0u64.to_le_bytes());
            }
            None => a.b.extend(&0u64.to_le_bytes()),
        }
    }

    // ---- parches
    for (pos, lbl) in std::mem::take(&mut a.rel) {
        let target = *a
            .labels
            .get(&lbl)
            .ok_or_else(|| internal(&format!("label sin marcar: {lbl}")))?;
        let rel = target as i64 - (pos as i64 + 4);
        a.b[pos..pos + 4].copy_from_slice(&(rel as i32).to_le_bytes());
    }
    for (pos, lbl) in std::mem::take(&mut a.abs) {
        let target = *a
            .labels
            .get(&lbl)
            .ok_or_else(|| internal(&format!("label sin marcar: {lbl}")))?;
        let vaddr = BASE + PAGE as u64 + target as u64;
        a.b[pos..pos + 8].copy_from_slice(&vaddr.to_le_bytes());
    }

    Ok(elf(&a.b))
}

/// Error de ejecucion: una sola linea (asi lo imprime spec).
fn error_block(msg: &str, _path: &str, _src: &str) -> String {
    format!("error: {msg}\n")
}

fn internal(msg: &str) -> StaticError {
    StaticError {
        msg: msg.to_string(),
        line: 1,
        col: 1,
        length: 1,
        note: None,
        help: None,
    }
}

fn printer_for(t: &Ty, aliases: &Aliases) -> String {
    if let Ty::Name(n, _, _) = t {
        if !aliases.contains_key(n) {
            return "p_atom".into(); // atomo de variante
        }
        let r = resolve(t, aliases);
        if matches!(r, Ty::Struct(_)) {
            return format!("p_st_{n}");
        }
        return printer_for(&r, aliases);
    }
    match resolve(t, aliases) {
        Ty::Range { .. } => "p_int".into(),
        Ty::Base(b) if b == "Int" => "p_int".into(),
        Ty::Base(b) if b == "Bool" => "p_bool".into(),
        Ty::Base(b) if b == "Text" => "p_text".into(),
        _ => "p_int".into(),
    }
}

fn printable(t: &Ty, aliases: &Aliases) -> bool {
    match t {
        Ty::Name(n, _, _) => {
            if !aliases.contains_key(n) {
                return true; // atomo
            }
            printable(&resolve(t, aliases), aliases)
        }
        Ty::Range { .. } => true,
        Ty::Base(b) => matches!(b.as_str(), "Int" | "Bool" | "Text"),
        Ty::Where { base, .. } => printable(base, aliases),
        Ty::Struct(fields) => fields.iter().all(|(_, ft)| printable(ft, aliases)),
        Ty::Union(x, y) | Ty::Inter(x, y) => {
            printable(x, aliases) && printable(y, aliases)
        }
        Ty::Any => true,
        _ => false,
    }
}

fn check_printable(t: &Ty, aliases: &Aliases, e: &Node) -> Result<(), StaticError> {
    if printable(t, aliases) {
        return Ok(());
    }
    Err(StaticError {
        msg: format!(
            "the compiler cannot print a value of type {} yet",
            crate::types::render(&t, aliases, false)
        ),
        line: e.line,
        col: e.col,
        length: 1,
        note: Some(
            "the reference interpreter prints it; the compiler catches up later"
                .to_string(),
        ),
        help: None,
    })
}

/// Recolecta los tipos struct imprimibles (con sus campos) en orden.
fn collect_structs(
    t: &Ty,
    aliases: &Aliases,
    seen: &mut std::collections::HashSet<String>,
    out: &mut Vec<(String, Vec<Ty>)>,
) {
    if let Ty::Name(n, _, _) = t {
        if !aliases.contains_key(n) || !seen.insert(n.clone()) {
            return;
        }
        let r = resolve(t, aliases);
        if let Ty::Struct(fields) = r {
            let fts: Vec<Ty> = fields.iter().map(|(_, ft)| ft.clone()).collect();
            for ft in &fts {
                collect_structs(ft, aliases, seen, out);
            }
            out.push((n.clone(), fts));
        }
    }
}

/// p_st_N: escribe `Nombre(f: v, ...)` en stdout, espejo de render(spec).
fn emit_struct_printer(
    a: &mut Asm,
    name: &str,
    fts: &[Ty],
    aliases: &Aliases,
) {
    a.mark(&format!("p_st_{name}"));
    a.b.push(0x41);
    a.b.push(0x54); // push r12
    a.b.extend(&[0x49, 0x89, 0xFC]); // mov r12, rdi
    let open = format!("{name}(");
    let ob = a.str_blob(open.clone().into_bytes());
    a.movabs_rax_label(&ob);
    a.b.extend(&[0x48, 0x89, 0xC6]); // mov rsi, rax
    a.mov_edx(open.len() as i32);
    a.mov_edi(1);
    a.mov_eax(1);
    a.syscall();
    for (i, ft) in fts.iter().enumerate() {
        if i > 0 {
            let sep = a.str_blob(b", ".to_vec());
            a.movabs_rax_label(&sep);
            a.b.extend(&[0x48, 0x89, 0xC6]);
            a.mov_edx(2);
            a.mov_edi(1);
            a.mov_eax(1);
            a.syscall();
        }
        a.b.extend(&[0x49, 0x8B, 0x7C, 0x24, (8 * i) as u8]); // mov rdi,[r12+8i]
        a.call(&printer_for(ft, aliases));
    }
    let cb = a.str_blob(b")".to_vec());
    a.movabs_rax_label(&cb);
    a.b.extend(&[0x48, 0x89, 0xC6]);
    a.mov_edx(1);
    a.mov_edi(1);
    a.mov_eax(1);
    a.syscall();
    a.b.push(0x41);
    a.b.push(0x5C); // pop r12
    a.b.push(0xC3); // ret
}

fn assign_slots(exprs: &[Node]) -> Slots {
    let mut expr = Vec::new();
    let mut n = 0i32;
    for _ in exprs {
        n += 8;
        expr.push(-n);
    }
    n += 8;
    let pred = -n;
    let mut order: Vec<(usize, usize)> = Vec::new();
    for e in exprs {
        walk_ctor(e, &mut |node, nfields| {
            order.push((node as *const Node as usize, nfields));
        });
    }
    let mut ctors = HashMap::new();
    for (ptr, nfields) in order {
        n += 8 * nfields as i32;
        ctors.insert(ptr, (-n, nfields));
    }
    let buf_end = -n;
    n += 32;
    let frame = (n + 15) & !15;
    Slots { expr, pred, buf_end, ctors, frame }
}

fn walk_ctor(e: &Node, f: &mut impl FnMut(&Node, usize)) {
    match &e.kind {
        Kind::Ctor { args, .. } => {
            f(e, args.len());
            for a in args {
                walk_ctor(&a.v, f);
            }
        }
        Kind::Bin { a, b, .. } => {
            walk_ctor(a, f);
            walk_ctor(b, f);
        }
        Kind::Un { a } | Kind::Neg { a } | Kind::In { a, .. } => walk_ctor(a, f),
        Kind::Index { a, idx } => {
            walk_ctor(a, f);
            walk_ctor(idx, f);
        }
        Kind::Field { a, .. } => walk_ctor(a, f),
        Kind::List { elems } => {
            for x in elems {
                walk_ctor(x, f);
            }
        }
        Kind::Map { pairs } => {
            for (k, v) in pairs {
                walk_ctor(k, f);
                walk_ctor(v, f);
            }
        }
        _ => {}
    }
}

// ------------------------------------------------------------------ emit

impl Asm {
    /// emit deja el valor en la pila (guardas de la seccion 6 incluidas).
    fn emit(
        &mut self,
        e: &Node,
        slots: &Slots,
        ctx: &mut Ctx,
        aliases: &Aliases,
    ) -> Result<(), StaticError> {
        match &e.kind {
            Kind::Lit(l) => match l {
                Lit::Int(v) => {
                    if (-2147483648..=2147483647).contains(v) {
                        self.mov_rax_imm32(*v as i32);
                    } else {
                        self.movabs_rcx_imm(*v);
                        self.mov_rax_rcx();
                    }
                }
                Lit::Bool(b) => self.mov_rax_imm32(*b as i32),
                Lit::Text(s) => {
                    let lbl = self.text_blob(s);
                    self.movabs_rax_label(&lbl);
                }
                Lit::Float(_) => {
                    return Err(unsupported(e, "Real values are not compiled yet"));
                }
                Lit::Bytes(_) => {
                    return Err(unsupported(e, "Bytes values are not compiled yet"));
                }
                Lit::None_ => return Err(unsupported(e, "none is not compiled yet")),
            },
            Kind::Var(name) => {
                if ctx.in_pred {
                    self.load_rbp(slots.pred, Reg::Rax);
                } else {
                    let id = self.atom_id(name);
                    self.mov_rax_imm32(id);
                }
            }
            Kind::Bin { op, a, b } => {
                if e.or_fallback.get() {
                    return Err(unsupported(
                        e,
                        "or with a none fallback (maps) is not compiled yet",
                    ));
                }
                self.emit(a, slots, ctx, aliases)?;
                self.emit(b, slots, ctx, aliases)?;
                self.pop_rcx(); // b
                self.pop_rax(); // a
                self.binop(e, op, a, b, ctx, aliases)?;
            }
            Kind::Un { a } => {
                self.emit(a, slots, ctx, aliases)?;
                self.pop_rax();
                self.test_rax();
                self.setcc_al(4); // sete: not
                self.movzx_rax_al();
            }
            Kind::Neg { a } => {
                self.emit(a, slots, ctx, aliases)?;
                self.pop_rax();
                self.b.extend(&[0x48, 0xF7, 0xD8]); // neg rax
            }
            Kind::In { a, ty } => match e.infold.get() {
                Some(true) => self.mov_rax_imm32(1),
                Some(false) => self.mov_rax_imm32(0),
                None => {
                    self.emit(a, slots, ctx, aliases)?;
                    self.pop_rax();
                    self.emit_fits(Reg::Rax, ty, slots, ctx, aliases)?;
                }
            },
            Kind::Index { a, idx } => {
                let n = match &a.kind {
                    Kind::List { elems } => elems.len() as i64,
                    _ => {
                        return Err(unsupported(
                            e,
                            "indexing needs a constant list literal",
                        ))
                    }
                };
                self.emit(a, slots, ctx, aliases)?;
                self.emit(idx, slots, ctx, aliases)?;
                self.pop_rcx(); // indice
                self.pop_rax(); // puntero [len][elems]
                let fail = self.new_fail(
                    &format!(
                        "index {} out of range for list of length {n} (line {})",
                        const_eval(idx)
                            .map(|v| v.fmt())
                            .unwrap_or_else(|| "?".into()),
                        e.line
                    ),
                    ctx.upto,
                );
                self.b.extend(&[0x48, 0x8B, 0x10]); // mov rdx, [rax] = n
                self.b.extend(&[0x49, 0x89, 0xCA]); // mov r10, rcx: real = idx
                self.b.extend(&[0x48, 0x83, 0xF9, 0x00]); // cmp rcx, 0
                let pos = self.label();
                self.jcc(9, &pos); // jns: idx >= 0
                self.b.extend(&[0x49, 0x01, 0xD2]); // add r10, rdx: idx + n
                self.b.extend(&[0x49, 0x83, 0xFA, 0x00]); // cmp r10, 0
                self.jcc(12, &fail); // jl: real < 0
                let chk = self.label();
                self.jmp(&chk);
                self.mark(&pos); // idx >= 0: real = idx (ya en r10)
                self.mark(&chk);
                self.b.extend(&[0x49, 0x39, 0xD2]); // cmp r10, rdx: real vs n
                self.jcc(13, &fail); // jge: real >= n
                self.b.extend(&[0x49, 0xC1, 0xE2, 0x03]); // shl r10, 3
                self.b.extend(&[0x4E, 0x8D, 0x44, 0x10, 0x08]); // lea r8,[rax+r10+8]
                self.b.extend(&[0x4D, 0x8B, 0x00]); // mov r8, [r8]
                self.b.extend(&[0x4C, 0x89, 0xC0]); // mov rax, r8
            }
            Kind::Field { a, name } => {
                self.emit(a, slots, ctx, aliases)?;
                self.pop_rax();
                if name == "len" {
                    self.b.extend(&[0x48, 0x8B, 0x00]); // mov rax, [rax]
                } else {
                    let idx = struct_field_index(&a.ty(), name, aliases);
                    let off = (idx as i32) * 8;
                    if (-128..=127).contains(&off) {
                        self.b.extend(&[0x48, 0x8B, 0x40, off as u8]);
                    } else {
                        self.b.extend(&[0x48, 0x8B, 0x80]);
                        self.b.extend(&off.to_le_bytes());
                    }
                }
            }
            Kind::Ctor { args, .. } => {
                let ptr = e as *const Node as usize;
                let (base, nfields) = *slots
                    .ctors
                    .get(&ptr)
                    .ok_or_else(|| internal("slot de ctor sin asignar"))?;
                for (i, arg) in args.iter().enumerate() {
                    self.emit(&arg.v, slots, ctx, aliases)?;
                    self.pop_rax();
                    let off = base + 8 * i as i32;
                    self.store_rbp(off, Reg::Rax);
                }
                self.lea_rbp(base, Reg::Rax);
            }
            Kind::List { elems } => {
                if elems.is_empty() {
                    return Err(unsupported(e, "empty lists are not compiled yet"));
                }
                let mut body: Vec<u8> = Vec::new();
                body.extend(&(elems.len() as u64).to_le_bytes());
                for x in elems {
                    let v = const_eval(x)
                        .ok_or_else(|| unsupported(x, "list elements must be constant"))?;
                    body.extend(&value_bits(&v, self)?.to_le_bytes());
                }
                let lbl = self.str_blob(body);
                self.movabs_rax_label(&lbl);
            }
            Kind::Map { .. } => {
                return Err(unsupported(e, "map literals are not compiled yet"));
            }
        }
        // guarda del contexto Check (seccion 6): valor en rax
        if let Some(g) = e.guard.borrow().clone() {
            self.emit_fits(Reg::Rax, &g, slots, ctx, aliases)?;
            self.test_rax();
            let fail = self.new_fail(&guard_msg(e, &g, aliases)?, ctx.upto);
            self.jcc(4, &fail); // je: no pertenece
            self.mov_rax_r9(); // valor original (emit_fits lo preserva)
        }
        self.push_rax();
        Ok(())
    }

    fn binop(
        &mut self,
        e: &Node,
        op: &str,
        a: &Node,
        b: &Node,
        ctx: &mut Ctx,
        aliases: &Aliases,
    ) -> Result<(), StaticError> {
        match op {
            "and" => self.b.extend(&[0x48, 0x21, 0xC8]), // and rax, rcx
            "or" => self.b.extend(&[0x48, 0x09, 0xC8]),  // or rax, rcx
            "==" | "<>" => {
                let ka = cmp_kind(&a.ty(), aliases);
                let kb = cmp_kind(&b.ty(), aliases);
                if ka == 3 || kb == 3 {
                    return Err(unsupported(
                        e,
                        "comparison of Text/Real/Bytes is not compiled yet",
                    ));
                }
                if ka != kb {
                    // tipos distintos: la igualdad es siempre falsa (spec _eq)
                    self.mov_rax_imm32(if op == "==" { 0 } else { 1 });
                    return Ok(());
                }
                self.cmp_rax_rcx();
                self.setcc_al(if op == "==" { 4 } else { 5 });
                self.movzx_rax_al();
            }
            "<" | "<=" | ">" | ">=" => {
                let ka = cmp_kind(&a.ty(), aliases);
                if ka != 0 {
                    return Err(unsupported(
                        e,
                        "ordering comparison of Bool/Text is not compiled yet",
                    ));
                }
                self.cmp_rax_rcx();
                let cc = match op {
                    "<" => 12,
                    "<=" => 14,
                    ">" => 15,
                    _ => 13,
                };
                self.setcc_al(cc);
                self.movzx_rax_al();
            }
            "+" | "-" | "*" | "/" | "%" => {
                if matches!(resolve(&a.ty(), aliases), Ty::Base(b) if b == "Text") {
                    return Err(unsupported(
                        e,
                        "Text concatenation is not compiled yet (no heap)",
                    ));
                }
                if matches!(op, "/" | "%") {
                    self.test_rcx();
                    let fail = self.new_fail(
                        &format!("division by zero (line {})", e.line),
                        ctx.upto,
                    );
                    self.jcc(4, &fail); // je: divisor 0
                }
                match op {
                    "+" => self.b.extend(&[0x48, 0x01, 0xC8]), // add
                    "-" => self.b.extend(&[0x48, 0x29, 0xC8]), // sub
                    "*" => self.b.extend(&[0x48, 0x0F, 0xAF, 0xC1]), // imul
                    "/" => self.emit_idiv(false),
                    _ => self.emit_idiv(true),
                }
                self.emit_size_guard(e, a, b, ctx, aliases)?;
            }
            _ => return Err(unsupported(e, &format!("operator '{op}' not compiled"))),
        }
        Ok(())
    }

    fn emit_idiv(&mut self, modulo: bool) {
        // MIN / -1 y MIN % -1 sin trampa: el spec da MIN y 0
        let normal = self.label();
        let end = self.label();
        self.movabs_r10_imm(i64::MIN);
        self.b.extend(&[0x4C, 0x39, 0xD0]); // cmp rax, r10
        self.jcc(5, &normal); // jne -> comun
        self.b.extend(&[0x48, 0x83, 0xF9, 0xFF]); // cmp rcx, -1
        self.jcc(5, &normal); // jne -> comun
        if modulo {
            self.xor_rax(); // MIN % -1 = 0
        }
        self.jmp(&end);
        self.mark(&normal);
        self.b.extend(&[0x48, 0x99]); // cqo
        self.b.extend(&[0x48, 0xF7, 0xF9]); // idiv rcx
        if modulo {
            // rem con signo del divisor (Python): sumar divisor si difieren
            let ok = self.label();
            let addq = self.label();
            self.b.extend(&[0x48, 0x85, 0xD2]); // test rdx, rdx
            self.jcc(4, &ok); // je: rem 0
            self.b.extend(&[0x49, 0x89, 0xD2]); // mov r10, rdx
            self.b.extend(&[0x49, 0x31, 0xCA]); // xor r10, rcx
            self.jcc(8, &addq); // js: signos distintos
            self.jmp(&ok);
            self.mark(&addq);
            self.b.extend(&[0x48, 0x01, 0xCA]); // add rdx, rcx
            self.mark(&ok);
            self.b.extend(&[0x48, 0x89, 0xD0]); // mov rax, rdx
        }
        self.mark(&end);
    }

    fn emit_size_guard(
        &mut self,
        e: &Node,
        a: &Node,
        b: &Node,
        ctx: &mut Ctx,
        aliases: &Aliases,
    ) -> Result<(), StaticError> {
        let sa = choose_size(&a.ty(), aliases);
        let sb = choose_size(&b.ty(), aliases);
        let bits = sa.0.max(sb.0);
        let unsigned = sa.4 && sb.4;
        if bits == 64 {
            if !unsigned {
                let msg = self.size_fail(e, a, b, aliases)?;
                let fail = self.new_fail(&msg, ctx.upto);
                self.jcc(0, &fail); // jo: desborde de la ALU
            }
            // u64: el rango cubre todo patron de bits; limites evitados
            return Ok(());
        }
        let (lo, hi) = if unsigned {
            (0, (1i64 << bits) - 1)
        } else {
            (-(1i64 << (bits - 1)), (1i64 << (bits - 1)) - 1)
        };
        let msg = self.size_fail(e, a, b, aliases)?;
        let fail = self.new_fail(&msg, ctx.upto);
        self.cmp_rax_imm(lo);
        if unsigned {
            self.jcc(2, &fail); // jb
        } else {
            self.jcc(12, &fail); // jl
        }
        self.cmp_rax_imm(hi);
        if unsigned {
            self.jcc(7, &fail); // ja
        } else {
            self.jcc(15, &fail); // jg
        }
        Ok(())
    }

    fn size_fail(
        &mut self,
        e: &Node,
        a: &Node,
        b: &Node,
        aliases: &Aliases,
    ) -> Result<String, StaticError> {
        let sa = choose_size(&a.ty(), aliases);
        let sb = choose_size(&b.ty(), aliases);
        let bits = sa.0.max(sb.0);
        let size_name = if sa.4 && sb.4 {
            match bits {
                8 => "UInt8",
                16 => "UInt16",
                32 => "UInt32",
                _ => "UInt64",
            }
        } else {
            match bits {
                8 => "Int8",
                16 => "Int16",
                32 => "Int32",
                _ => "Int64",
            }
        };
        let av = const_eval(a).map(|v| v.fmt()).unwrap_or_else(|| "?".into());
        let bv = const_eval(b).map(|v| v.fmt()).unwrap_or_else(|| "?".into());
        let op = match &e.kind {
            Kind::Bin { op, .. } => op.clone(),
            _ => "+".into(),
        };
        Ok(format!(
            "overflow: {av} {op} {bv} does not fit {size_name} (line {})",
            e.line
        ))
    }

    /// rax = 0/1 segun el valor (en src) pertenece a t. Preserva R9.
    fn emit_fits(
        &mut self,
        src: Reg,
        t: &Ty,
        slots: &Slots,
        ctx: &mut Ctx,
        aliases: &Aliases,
    ) -> Result<(), StaticError> {
        let t = resolve(t, aliases);
        match src {
            Reg::R9 => {}
            Reg::Rax => self.mov_r9_rax(),
            _ => return Err(internal("emit_fits: registro no soportado")),
        }
        let false_l = self.label();
        let end_l = self.label();
        match &t {
            Ty::Any => self.mov_rax_imm32(1),
            Ty::Never => self.mov_rax_imm32(0),
            Ty::Range { lo, hi, closed } => {
                self.mov_rax_r9();
                self.cmp_rax_imm(*lo);
                self.jcc(12, &false_l); // jl
                self.cmp_rax_imm(*hi);
                if *closed {
                    self.jcc(15, &false_l); // jg
                } else {
                    self.jcc(13, &false_l); // jge
                }
                self.mov_rax_imm32(1);
                self.jmp(&end_l);
                self.mark(&false_l);
                self.mov_rax_imm32(0);
                self.mark(&end_l);
            }
            Ty::Base(b) if b == "Int" || b == "Bool" || b == "Text" => {
                self.mov_rax_imm32(1)
            }
            Ty::Union(x, y) => {
                let try_b = self.label();
                self.emit_fits(Reg::R9, x, slots, ctx, aliases)?;
                self.test_rax();
                self.jcc(4, &try_b); // je: probar la otra rama
                self.jmp(&end_l);
                self.mark(&try_b);
                self.emit_fits(Reg::R9, y, slots, ctx, aliases)?;
                self.test_rax();
                self.jcc(4, &false_l);
                self.jmp(&end_l);
                self.mark(&false_l);
                self.mov_rax_imm32(0);
                self.mark(&end_l);
            }
            Ty::Inter(x, y) => {
                self.emit_fits(Reg::R9, x, slots, ctx, aliases)?;
                self.test_rax();
                self.jcc(4, &false_l);
                self.emit_fits(Reg::R9, y, slots, ctx, aliases)?;
                self.test_rax();
                self.jcc(4, &false_l);
                self.mov_rax_imm32(1);
                self.jmp(&end_l);
                self.mark(&false_l);
                self.mov_rax_imm32(0);
                self.mark(&end_l);
            }
            Ty::Where { base, pred, .. } => {
                self.emit_fits(Reg::R9, base, slots, ctx, aliases)?;
                self.test_rax();
                self.jcc(4, &false_l);
                self.store_rbp(slots.pred, Reg::R9);
                let saved = ctx.in_pred;
                ctx.in_pred = true;
                let r = self.emit(pred, slots, ctx, aliases);
                ctx.in_pred = saved;
                r?;
                self.pop_rax();
                self.test_rax();
                self.jcc(4, &false_l);
                self.mov_rax_imm32(1);
                self.jmp(&end_l);
                self.mark(&false_l);
                self.mov_rax_imm32(0);
                self.mark(&end_l);
            }
            _ => {
                return Err(unsupported(
                    &Node::new(Kind::Lit(Lit::Bool(true)), 1, 1),
                    "runtime membership check for this type is not compiled yet",
                ));
            }
        }
        Ok(())
    }
}

fn cmp_kind(t: &Ty, aliases: &Aliases) -> u8 {
    match resolve(t, aliases) {
        Ty::Range { .. } => 0,
        Ty::Base(b) if b == "Int" => 0,
        Ty::Base(b) if b == "Bool" => 1,
        Ty::Name(..) => 2,
        _ => 3,
    }
}

fn struct_field_index(t: &Ty, name: &str, aliases: &Aliases) -> usize {
    let t = resolve(t, aliases);
    if let Ty::Struct(fields) = t {
        fields.iter().position(|(f, _)| f == name).unwrap_or(0)
    } else {
        0
    }
}

fn guard_msg(e: &Node, g: &Ty, aliases: &Aliases) -> Result<String, StaticError> {
    let v = const_eval(e)
        .map(|v| v.fmt())
        .ok_or_else(|| unsupported(e, "guard message needs a constant value"))?;
    Ok(format!(
        "value {v} does not fit {} (line {})",
        crate::types::render(g, aliases, true),
        e.line
    ))
}

fn unsupported(e: &Node, what: &str) -> StaticError {
    StaticError {
        msg: format!("the compiler does not support this yet: {what}"),
        line: e.line,
        col: e.col,
        length: 1,
        note: Some(
            "the reference interpreter (spec/) already implements it; \
             the compiler catches up in the next step"
                .to_string(),
        ),
        help: None,
    }
}

// ------------------------------------------------------------ evaluacion

fn const_eval(e: &Node) -> Option<Value> {
    match &e.kind {
        Kind::Lit(l) => match l {
            Lit::Int(v) => Some(Value::Int(*v)),
            Lit::Bool(b) => Some(Value::Bool(*b)),
            Lit::Text(s) => Some(Value::Text(s.clone())),
            _ => None,
        },
        Kind::Var(_) => match e.ty.borrow().clone()? {
            Ty::Name(n, _, _) => Some(Value::Atom(n)),
            _ => None,
        },
        Kind::Neg { a } => match const_eval(a)? {
            Value::Int(v) => Some(Value::Int(v.wrapping_neg())),
            _ => None,
        },
        Kind::Bin { op, a, b } => {
            let x = const_eval(a)?;
            let y = const_eval(b)?;
            match (op.as_str(), x, y) {
                ("+", Value::Int(p), Value::Int(q)) => Some(Value::Int(p + q)),
                ("-", Value::Int(p), Value::Int(q)) => Some(Value::Int(p - q)),
                ("*", Value::Int(p), Value::Int(q)) => Some(Value::Int(p * q)),
                ("/", Value::Int(p), Value::Int(q)) => {
                    if q == 0 {
                        None
                    } else {
                        Some(Value::Int(p.wrapping_div(q)))
                    }
                }
                ("%", Value::Int(p), Value::Int(q)) => {
                    if q == 0 {
                        None
                    } else {
                        let mut r = p % q;
                        if r != 0 && (r < 0) != (q < 0) {
                            r += q;
                        }
                        Some(Value::Int(r))
                    }
                }
                ("and", Value::Bool(p), Value::Bool(q)) => Some(Value::Bool(p && q)),
                ("or", Value::Bool(p), Value::Bool(q)) => Some(Value::Bool(p || q)),
                ("==", Value::Int(p), Value::Int(q)) => Some(Value::Bool(p == q)),
                ("<>", Value::Int(p), Value::Int(q)) => Some(Value::Bool(p != q)),
                ("<", Value::Int(p), Value::Int(q)) => Some(Value::Bool(p < q)),
                ("<=", Value::Int(p), Value::Int(q)) => Some(Value::Bool(p <= q)),
                (">", Value::Int(p), Value::Int(q)) => Some(Value::Bool(p > q)),
                (">=", Value::Int(p), Value::Int(q)) => Some(Value::Bool(p >= q)),
                ("==", Value::Bool(p), Value::Bool(q)) => Some(Value::Bool(p == q)),
                ("<>", Value::Bool(p), Value::Bool(q)) => Some(Value::Bool(p != q)),
                _ => None,
            }
        }
        Kind::Un { a } => match const_eval(a)? {
            Value::Bool(b) => Some(Value::Bool(!b)),
            _ => None,
        },
        _ => None,
    }
}

fn value_bits(v: &Value, a: &mut Asm) -> Result<u64, StaticError> {
    Ok(match v {
        Value::Int(i) => *i as u64,
        Value::Bool(b) => *b as u64,
        Value::Atom(name) => a.atom_id(name) as u64,
        Value::Text(_) => {
            return Err(StaticError {
                msg: "the compiler does not support this yet: \
                      lists of Text are not compiled yet"
                    .to_string(),
                line: 1,
                col: 1,
                length: 1,
                note: None,
                help: None,
            })
        }
    })
}

// ------------------------------------------------------------- ayudantes

fn emit_helpers(a: &mut Asm, slots: &Slots) {
    // p_int: rdi = entero; escribe decimal + "\n"
    a.mark("p_int");
    a.mov_rax_rdi();
    a.mov_r8_imm(1); // positivo por defecto
    a.test_rax();
    let pos = a.label();
    a.jcc(9, &pos); // jns
    a.mov_r8_imm(0);
    a.b.extend(&[0x48, 0xF7, 0xD8]); // neg rax
    a.mark(&pos);
    a.lea_rbp(slots.buf_end, Reg::Rsi);
    a.movabs_rcx_imm(10);
    let loop_l = a.label();
    a.mark(&loop_l);
    a.b.extend(&[0x48, 0x31, 0xD2]); // xor rdx, rdx
    a.b.extend(&[0x48, 0xF7, 0xF1]); // div rcx
    a.b.extend(&[0x48, 0x83, 0xC2, 0x30]); // add rdx, '0'
    a.b.extend(&[0x48, 0xFF, 0xCE]); // dec rsi
    a.b.extend(&[0x88, 0x16]); // mov [rsi], dl
    a.test_rax();
    a.jcc(5, &loop_l); // jne
    let no_sign = a.label();
    a.b.extend(&[0x4D, 0x85, 0xC0]); // test r8, r8
    a.jcc(5, &no_sign); // jne: positivo
    a.b.extend(&[0x48, 0xFF, 0xCE]); // dec rsi
    a.b.extend(&[0xC6, 0x06, 0x2D]); // mov byte [rsi], '-'
    a.mark(&no_sign);
    a.lea_rbp(slots.buf_end, Reg::Rdx);
    a.b.extend(&[0x48, 0x29, 0xF2]); // sub rdx, rsi
    a.mov_eax(1);
    a.mov_edi(1);
    a.syscall();
    a.jmp("nl");

    // p_bool: rdi = 0/1
    a.mark("p_bool");
    a.b.extend(&[0x48, 0x85, 0xFF]); // test rdi, rdi
    let tru = a.label();
    a.jcc(5, &tru); // jne
    a.mov_rsi_label(".Sfalse");
    a.mov_edx(5);
    let w = a.label();
    a.jmp(&w);
    a.mark(&tru);
    a.mov_rsi_label(".Strue");
    a.mov_edx(4);
    a.mark(&w);
    a.mov_eax(1);
    a.mov_edi(1);
    a.syscall();
    a.jmp("nl");

    // p_text: rdi = [len][bytes]; imprime "contenido"
    a.mark("p_text");
    a.b.push(0x57); // push rdi
    a.b.push(0x6A);
    a.b.push(0x22); // push '"'
    a.b.extend(&[0x48, 0x89, 0xE6]);
    a.mov_edx(1);
    a.mov_edi(1);
    a.mov_eax(1);
    a.syscall();
    a.pop_rax();
    a.b.push(0x5F); // pop rdi
    a.b.extend(&[0x48, 0x8B, 0x17]); // mov rdx, [rdi]
    a.b.extend(&[0x48, 0x8D, 0x77, 0x08]); // lea rsi, [rdi+8]
    a.mov_eax(1);
    a.mov_edi(1);
    a.syscall();
    a.b.push(0x6A);
    a.b.push(0x22); // push '"'
    a.b.extend(&[0x48, 0x89, 0xE6]);
    a.mov_edx(1);
    a.mov_edi(1);
    a.mov_eax(1);
    a.syscall();
    a.pop_rax();
    a.jmp("nl");

    // p_atom: rdi = id; .ATOMS[id] = puntero a [len][bytes]
    a.mark("p_atom");
    a.movabs_rax_label(".ATOMS");
    a.b.extend(&[0x48, 0xC1, 0xE7, 0x03]); // shl rdi, 3
    a.b.extend(&[0x48, 0x01, 0xF8]); // add rax, rdi
    a.b.extend(&[0x48, 0x8B, 0x30]); // mov rsi, [rax]
    a.b.extend(&[0x48, 0x8B, 0x16]); // mov rdx, [rsi]
    a.b.extend(&[0x48, 0x83, 0xC6, 0x08]); // add rsi, 8
    a.mov_eax(1);
    a.mov_edi(1);
    a.syscall();
    a.jmp("nl");

    // nl: "\n" en stdout
    a.mark("nl");
    a.b.push(0x6A);
    a.b.push(0x0A);
    a.b.extend(&[0x48, 0x89, 0xE6]);
    a.mov_edx(1);
    a.mov_edi(1);
    a.mov_eax(1);
    a.syscall();
    a.pop_rax();
    a.b.push(0xC3); // ret
}

// --------------------------------------------------------------- el ELF

fn elf(code: &[u8]) -> Vec<u8> {
    let mut b: Vec<u8> = Vec::new();
    b.extend_from_slice(b"\x7fELF\x02\x01\x01");
    b.resize(16, 0);
    b.extend(&2u16.to_le_bytes()); // ET_EXEC
    b.extend(&62u16.to_le_bytes()); // EM_X86_64
    b.extend(&1u32.to_le_bytes());
    b.extend(&(BASE + PAGE as u64).to_le_bytes()); // e_entry
    b.extend(&64u64.to_le_bytes()); // e_phoff
    b.extend(&0u64.to_le_bytes());
    b.extend(&0u32.to_le_bytes());
    b.extend(&64u16.to_le_bytes());
    b.extend(&56u16.to_le_bytes());
    b.extend(&2u16.to_le_bytes());
    b.extend(&0u16.to_le_bytes());
    b.extend(&0u16.to_le_bytes());
    b.extend(&0u16.to_le_bytes());
    // PT_LOAD RX: codigo + datos
    b.extend(&1u32.to_le_bytes());
    b.extend(&5u32.to_le_bytes());
    b.extend(&(PAGE as u64).to_le_bytes());
    b.extend(&(BASE + PAGE as u64).to_le_bytes());
    b.extend(&(BASE + PAGE as u64).to_le_bytes());
    b.extend(&(code.len() as u64).to_le_bytes());
    b.extend(&(code.len() as u64).to_le_bytes());
    b.extend(&(PAGE as u64).to_le_bytes());
    // PT_GNU_STACK RW
    b.extend(&0x6474e551u32.to_le_bytes());
    b.extend(&6u32.to_le_bytes());
    b.extend(&0u64.to_le_bytes());
    b.extend(&0u64.to_le_bytes());
    b.extend(&0u64.to_le_bytes());
    b.extend(&0u64.to_le_bytes());
    b.extend(&0u64.to_le_bytes());
    b.extend(&16u64.to_le_bytes());
    b.resize(PAGE, 0);
    b.extend(code);
    b
}
