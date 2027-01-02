//! Bajada a x86-64 y escritura del ELF (RFC 0002): sin libc, sin linker.
//! La maquina ejecuta las operaciones reales con las guardas de la seccion 6;
//! los mensajes de fallo se precalculan (el fragmento del 0002 es constante)
//! y salen identicos a reference/tino_spec.py.

use tino_syntax::diag::StaticError;
use tino_syntax::parser::{Kind, Lit, Node};
use tino_syntax::types::{choose_size, resolve, subset3, Aliases, Trit, Ty};
use std::collections::HashMap;

const BASE: u64 = 0x400000;
const PAGE: usize = 0x1000;
/// Segmento RW propio (0003): contador de profundidad + heap de cierres.
const RW_BASE: u64 = BASE + 0x200000;
const DEPTH_ADDR: u64 = RW_BASE;
const HEAP_PTR_ADDR: u64 = RW_BASE + 8;
const HEAP_START: u64 = RW_BASE + 0x1000;
const HEAP_SIZE: u64 = 64 * 1024 * 1024;
/// Suelo de la pila (principal o de tarea, mmap): los slots de
/// ctor viven ahi y un struct en pila (`v: P | Int = P(..)`) debe
/// contar como puntero en el despacho por clase.
const STACK_FLOOR: u64 = 0x7F00_0000_0000;
/// Pila de cada tarea (RFC 0007, seccion 5.2): mmap propio por tarea.
const TASK_STACK_SIZE: i64 = 8 * 1024 * 1024;
/// Globales del scheduler en el segmento RW (tras DEPTH y HEAP_PTR).
const CUR_TASK_ADDR: u64 = RW_BASE + 16;
const READY_HEAD_ADDR: u64 = RW_BASE + 24;
const READY_TAIL_ADDR: u64 = RW_BASE + 32;
const NEXT_TID_ADDR: u64 = RW_BASE + 40;
const ALIVE_ADDR: u64 = RW_BASE + 48;
const ALL_HEAD_ADDR: u64 = RW_BASE + 56;
const SCHED_RSP_ADDR: u64 = RW_BASE + 64;

#[derive(Clone, Debug, PartialEq)]
enum Value {
    Int(i64),
    Bool(bool),
    Text(String),
    Bytes(Vec<u8>),
    Atom(String),
    NoneVal,
    Real(f64),
    List(Vec<Value>),
    Map(Vec<(Value, Value)>),
    Struct(String, Vec<(String, Value)>),
}

/// repr de un f64 como el de Python (el fmt del espec): digitos cortos
/// (los de Rust con {:e}, que tambien son los mas cortos que round-trip)
/// y notacion fija si -4 < decpt <= 16, exponencial si no, con e±NN.
fn py_real_repr(v: f64) -> String {
    if v.is_nan() {
        return "nan".into();
    }
    if v.is_infinite() {
        return if v < 0.0 { "-inf".into() } else { "inf".into() };
    }
    if v == 0.0 {
        return if v.is_sign_negative() { "-0.0".into() } else { "0.0".into() };
    }
    let neg = v < 0.0;
    let s = format!("{:e}", v.abs()); // "d.ddddde<exp>" o "de<exp>"
    let (mant, exp_s) = s.split_once('e').unwrap();
    let exp: i64 = exp_s.parse().unwrap();
    let digits: String = mant.chars().filter(|c| *c != '.').collect();
    let decpt = exp + 1; // digitos antes del punto decimal
    let mut out = String::new();
    if neg {
        out.push('-');
    }
    if decpt > -4 && decpt <= 16 {
        if decpt >= digits.len() as i64 {
            out.push_str(&digits);
            for _ in 0..(decpt - digits.len() as i64) {
                out.push('0');
            }
            out.push_str(".0");
        } else if decpt > 0 {
            let d = decpt as usize;
            out.push_str(&digits[..d]);
            out.push('.');
            out.push_str(&digits[d..]);
        } else {
            out.push_str("0.");
            for _ in 0..(-decpt) {
                out.push('0');
            }
            out.push_str(&digits);
        }
    } else {
        out.push_str(&digits[..1]);
        if digits.len() > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push('e');
        out.push(if exp >= 0 { '+' } else { '-' });
        let ae = exp.abs();
        if ae < 10 {
            out.push('0');
        }
        out.push_str(&ae.to_string());
    }
    out
}

impl Value {
    fn fmt(&self) -> String {
        match self {
            Value::Int(v) => v.to_string(),
            Value::Bool(b) => if *b { "true".into() } else { "false".into() },
            Value::Text(s) => format!(
                "\"{}\"",
                s.replace('\\', "\\\\")
                    .replace('"', "\\\"")
                    .replace('\n', "\\n")
            ),
            Value::Bytes(bs) => {
                let inner: String = bs
                    .iter()
                    .map(|&c| {
                        if (32..127).contains(&c) && c != b'"' && c != b'\\' {
                            (c as char).to_string()
                        } else {
                            format!("\\x{c:02x}")
                        }
                    })
                    .collect();
                format!("b\"{inner}\"")
            }
            Value::Atom(n) => n.clone(),
            Value::NoneVal => "none".into(),
            Value::Real(f) => py_real_repr(*f),
            Value::List(xs) => {
                let inner: Vec<String> = xs.iter().map(|x| x.fmt()).collect();
                format!("[{}]", inner.join(", "))
            }
            Value::Map(ps) => {
                let inner: Vec<String> =
                    ps.iter().map(|(k, v)| format!("{}: {}", k.fmt(), v.fmt())).collect();
                format!("[{}]", inner.join(", "))
            }
            Value::Struct(n, fs) => {
                let inner: Vec<String> =
                    fs.iter().map(|(f, v)| format!("{f}: {}", v.fmt())).collect();
                format!("{n}({})", inner.join(", "))
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Reg {
    Rax = 0,
    Rcx = 1,
    Rdx = 2,
    Rbx = 3,
    Rsp = 4,
    Rbp = 5,
    Rsi = 6,
    Rdi = 7,
    R8 = 8,
    R9 = 9,
    R10 = 10,
    R11 = 11,
    R12 = 12,
    R13 = 13,
    R14 = 14,
    R15 = 15,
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
    /// T-0035: fallo de overflow binario con operandos en runtime
    /// (pila al saltar: [rsp] = b, [rsp+8] = a); piezas de texto
    /// (etiqueta, largo) pre/medio/post.
    ovf: Option<OvfFail>,
}

struct OvfFail {
    pre: (String, usize),
    mid: (String, usize),
    post: (String, usize),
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
    /// T-0030: ids nominales de constructor (palabra 0 del valor)
    ctor_map: HashMap<String, i64>,
    atom_slots: Vec<Option<String>>,
    /// T-0028: nombres de funcion para `<function nombre>` (la
    /// palabra de clase de un cierre guarda 6 | id<<8; id 0 =
    /// literal anonimo). Vec<(nombre, blob [len][bytes])>.
    fn_names: Vec<(String, String)>,
    /// T-0028 etapa D2: formas de mapa para q_dyn_map
    /// (stride, clave pareada, valor pareado, impresora tag-0 de
    /// clave, impresora tag-0 de valor) indexadas por id-1; la
    /// palabra de clase guarda 5 | id<<8.
    map_shapes: Vec<(i64, bool, bool, String, String)>,
    map_shape_map: std::collections::HashMap<String, i64>,
    /// T-0028 etapa D1: helpers de igualdad por constructor
    /// para q_dyn_eq (`q_eqst_<nombre>`), deduplicados por nombre.
    struct_eqs: Vec<(String, Vec<(String, Ty)>)>,
    user_funcs: std::collections::HashSet<String>,
    /// T-0026 fase 1: tipos de parametro por funcion definida
    fn_param_tys: HashMap<String, Vec<Ty>>,
    str_n: usize,
    lbl_n: usize,
    list_printers: Vec<(String, Ty)>,
    list_seen: std::collections::HashSet<String>,
    /// impresoras a medida para listas literales en mensajes de
    /// guarda: (etiqueta, impresora por elemento, en orden)
    lit_printers: Vec<(String, Vec<String>)>,
    /// impresoras de listas mixtas para mensajes de guarda (T-0023):
    /// (etiqueta, tipo de la rama puntero, etiqueta escalar)
    mix_printers: Vec<(String, Ty, String)>,
    /// impresoras de fallo de guarda por push: (etiqueta, impresora
    /// del resto de la lista, impresora del elemento anadido)
    pushfail_printers: Vec<(String, String, String, bool)>,
    /// impresoras de escalar mixto (uniones escalar+puntero):
    /// (etiqueta, etiqueta escalar, tipo de la rama puntero)
    mixscalar_printers: Vec<(String, String, Ty)>,
    /// impresoras de mapas: (etiqueta, tipo clave, tipo valor)
    map_printers: Vec<(String, Ty, Ty)>,
    /// setters de mapas: (etiqueta, tipo clave, valor pareado, nodo)
    map_setters: Vec<(String, Ty, Ty, bool, bool, *const tino_syntax::parser::Node)>,
    /// impresoras de `T or none`: (etiqueta, tipo no-none)
    opt_printers: Vec<(String, Ty)>,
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
            ctor_map: HashMap::new(),
            atom_slots: Vec::new(),
            fn_names: Vec::new(),
            map_shapes: Vec::new(),
            map_shape_map: std::collections::HashMap::new(),
            struct_eqs: Vec::new(),
            user_funcs: std::collections::HashSet::new(),
            fn_param_tys: HashMap::new(),
            str_n: 0,
            lbl_n: 0,
            list_printers: Vec::new(),
            list_seen: std::collections::HashSet::new(),
            lit_printers: Vec::new(),
            mix_printers: Vec::new(),
            pushfail_printers: Vec::new(),
            mixscalar_printers: Vec::new(),
            map_printers: Vec::new(),
            map_setters: Vec::new(),
            opt_printers: Vec::new(),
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
    fn mark_at(&mut self, name: &str, off: usize) {
        self.labels.insert(name.to_string(), self.here() + off);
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
    fn movabs_r9_imm(&mut self, v: i64) {
        self.b.extend(&[0x49, 0xB9]);
        self.b.extend(&v.to_le_bytes());
    }
    fn mov_rcx_label(&mut self, label: &str) {
        self.b.extend(&[0x48, 0xB9]);
        self.b.extend(&0u64.to_le_bytes());
        self.abs.push((self.here() - 8, label.to_string()));
    }
    fn mov_r9_label(&mut self, label: &str) {
        self.b.extend(&[0x49, 0xB9]);
        self.b.extend(&0u64.to_le_bytes());
        self.abs.push((self.here() - 8, label.to_string()));
    }
    fn movabs_r10_imm(&mut self, v: i64) {
        self.b.extend(&[0x49, 0xBA]);
        self.b.extend(&v.to_le_bytes());
    }

    /// Salta a `int_l` si el registro `src` (rax=0, rcx=1, rdi=7)
    /// guarda un Int en forma cruda (el valor que el espec conserva
    /// con forma entera dentro de un contexto Real: `x: Real = 2`
    /// imprime `2`). Sin tags, esos bits hay que distinguirlos de
    /// los de un f64 por rango: < 2^53 en positivo, o como i64 en
    /// [-(2^53-1), -1] salvo el NaN canonico negativo (que como
    /// entero seria -(2^51)). Usa r10 de scratch.
    fn jcc_intform(&mut self, src: u8, int_l: &str) {
        let no_l = self.label();
        let modrm = 0xC0 | (src << 3) | 0x02; // cmp src, r10
        self.movabs_r10_imm(1i64 << 53);
        self.b.extend(&[0x49, 0x3B, modrm]); // REX.W+B: cmp src, r10
        self.jcc(2, int_l); // jb: 0 <= v < 2^53
        self.movabs_r10_imm(-9007199254740991i64);
        self.b.extend(&[0x49, 0x3B, modrm]); // REX.W+B: cmp src, r10
        self.jcc(2, &no_l); // jb: fuera del rango negativo
        self.movabs_r10_imm(i64::from_be_bytes([0xFF, 0xF8, 0, 0, 0, 0, 0, 0]));
        self.b.extend(&[0x49, 0x3B, modrm]); // REX.W+B: cmp src, r10
        self.jcc(4, &no_l); // je: NaN canonico, no entero
        self.movabs_r10_imm(i64::from_be_bytes([0xFF, 0xF0, 0, 0, 0, 0, 0, 0]));
        self.b.extend(&[0x49, 0x3B, modrm]); // REX.W+B: cmp src, r10
        self.jcc(4, &no_l); // je: -inf, no entero
        self.jmp(int_l);
        self.mark(&no_l);
    }
    /// Fija el tag de forma (en rcx) para guardar junto al payload
    /// que ya esta en rax: forma estatica si se demuestra; si no, el
    /// tag de la variable origen; si no, la discriminacion por rango
    /// heredada (transicion hasta etiquetar parametros y retornos).
    fn emit_tag_for(&mut self, init: &Node, frame: &Frame, aliases: &Aliases) {
        if matches!(init.kind, Kind::Lit(Lit::None_)) {
            // literal none: tag de ausencia
            self.b.extend(&[0xB9, 0x02, 0x00, 0x00, 0x00]); // mov ecx, 2
            return;
        }
        // el slot de la variable origen manda sobre la forma
        // estatica: un parametro `Int | none` tiene forma Int
        // estatica pero su tag en runtime puede ser 2 (ausencia)
        if let Some(toff) = var_tag_slot(init, frame) {
            self.load_rbp(toff, Reg::Rcx);
            return;
        }
        if matches!(init.kind, Kind::Lit(Lit::Bool(_)))
            || is_plain_bool_ty(&eff_ty(init, frame, aliases), aliases)
        {
            // forma Bool (tag 3): un Bool pelon en un destino
            // `Int | Bool` (o `Bool | Real`) debe distinguirse
            // del entero 0/1 en runtime (T-0028)
            self.b.extend(&[0xB9, 0x03, 0x00, 0x00, 0x00]); // mov ecx, 3
            return;
        }
        match form_of(init, frame) {
            NumForm::Float => {
                self.b.extend(&[0xB9, 0x01, 0x00, 0x00, 0x00]); // mov ecx, 1
            }
            NumForm::Int => {
                self.b.extend(&[0x31, 0xC9]); // xor ecx, ecx
            }
            NumForm::Unknown => {
                if let Some(toff) = var_tag_slot(init, frame) {
                    self.load_rbp(toff, Reg::Rcx);
                } else if rcx_tagged(init, frame, aliases) {
                    // el tag ya viene en rcx tras emitir (fase 1)
                } else if sentinel_operand(init, frame, aliases) {
                    // puntero|none sin slot: ausencia = payload 0
                    let pres_l = self.label();
                    let done_l = self.label();
                    self.b.extend(&[0x48, 0x85, 0xC0]); // test rax, rax
                    self.jcc(5, &pres_l); // jne: presente
                    self.b.extend(&[0xB9, 0x02, 0x00, 0x00, 0x00]); // mov ecx, 2
                    self.jmp(&done_l);
                    self.mark(&pres_l);
                    self.b.extend(&[0x31, 0xC9]); // xor ecx, ecx
                    self.mark(&done_l);
                } else {
                    let int_l = self.label();
                    let done_l = self.label();
                    self.jcc_intform(0, &int_l);
                    self.b.extend(&[0xB9, 0x01, 0x00, 0x00, 0x00]); // mov ecx, 1
                    self.jmp(&done_l);
                    self.mark(&int_l);
                    self.b.extend(&[0x31, 0xC9]); // xor ecx, ecx
                    self.mark(&done_l);
                }
            }
        }
    }

    /// Imprime un escalar de union mixta con `Real` (`Real | Text`):
    /// primero por clase (la rama puntero no necesita tag) y el
    /// escalar por el tag de forma (slot de la variable, rcx del
    /// retorno etiquetado, o forma estatica). rax = payload.
    fn emit_print_mixed_real(
        &mut self,
        arg: &Node,
        frame: &Frame,
        ptr_ty: &Ty,
        aliases: &Aliases,
    ) {
        register_print_ty(self, ptr_ty, aliases);
        let pl = q_printer_nested(ptr_ty, aliases);
        let ptr_l = self.label();
        let sc_l = self.label();
        let int_l = self.label();
        let none_l = self.label();
        let done_l = self.label();
        let tag_in_rcx = rcx_tagged(arg, frame, aliases)
            && tagged_real(arg, frame, aliases).is_none();
        if tag_in_rcx {
            self.b.push(0x51); // push rcx (el salto por clase lo pisa)
        }
        emit_ptr_class_jump(
            self,
            &ptr_l,
            &sc_l,
            matches!(resolve(ptr_ty, aliases), Ty::Struct(_)),
        );
        self.mark(&sc_l);
        self.b.extend(&[0x48, 0x89, 0xC7]); // mov rdi, rax
        if tag_in_rcx {
            self.b.push(0x59); // pop rcx (tag)
        } else if let Some(toff) = tagged_real(arg, frame, aliases) {
            self.load_rbp(toff, Reg::Rcx);
        } else if matches!(form_of(arg, frame), NumForm::Int) {
            self.b.extend(&[0x31, 0xC9]); // xor ecx, ecx
        } else {
            self.b.extend(&[0xB9, 0x01, 0x00, 0x00, 0x00]); // mov ecx, 1
        }
        self.b.extend(&[0x48, 0x83, 0xF9, 0x02]); // cmp rcx, 2
        self.jcc(4, &none_l); // je: ausente
        self.b.extend(&[0x48, 0x85, 0xC9]); // test rcx, rcx
        self.jcc(4, &int_l); // je: forma entera
        self.call("q_real_f");
        self.jmp(&done_l);
        self.mark(&int_l);
        self.call("q_int");
        self.jmp(&done_l);
        self.mark(&none_l);
        self.call("q_none");
        self.jmp(&done_l);
        self.mark(&ptr_l);
        if tag_in_rcx {
            self.b.push(0x59); // pop rcx (descartar)
        }
        self.b.extend(&[0x48, 0x89, 0xC7]); // mov rdi, rax
        self.call(&pl);
        self.mark(&done_l);
    }

    /// Tag de forma por rango en rcx (payload en rax): para
    /// candidatos sin nodo ni tags en memoria (elementos de
    /// listas/mapas planos, valores encolados).
    fn emit_range_tag_rcx(&mut self) {
        let int_l = self.label();
        let done_l = self.label();
        self.jcc_intform(0, &int_l);
        self.b.extend(&[0xB9, 0x01, 0x00, 0x00, 0x00]); // mov ecx, 1
        self.jmp(&done_l);
        self.mark(&int_l);
        self.b.extend(&[0x31, 0xC9]); // xor ecx, ecx
        self.mark(&done_l);
    }

    /// Salta a `int_l` si `n` tiene forma entera: por forma estatica,
    /// por tag en memoria (locales etiquetados) o, en transicion, por
    /// la discriminacion por rango heredada.
    fn emit_jump_if_intform(
        &mut self,
        n: &Node,
        frame: &Frame,
        src: u8,
        int_l: &str,
        aliases: &Aliases,
    ) {
        match form_of(n, frame) {
            NumForm::Int => self.jmp(int_l),
            NumForm::Float => {}
            NumForm::Unknown => {
                if let Some(toff) = tagged_real(n, frame, aliases) {
                    self.load_rbp(toff, Reg::R10);
                    self.b.extend(&[0x4D, 0x85, 0xD2]); // test r10, r10
                    self.jcc(4, int_l); // je: tag entero
                } else if may_intform(n, aliases) {
                    self.jcc_intform(src, int_l);
                }
            }
        }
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
    /// write(2, etiqueta, len): pieza de un mensaje de error.
    fn write_stderr(&mut self, label: &str, len: usize) {
        self.mov_rsi_label(label);
        self.mov_edx(len as i32);
        self.mov_edi(2);
        self.mov_eax(1);
        self.syscall();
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
        v.extend(&1u64.to_le_bytes()); // clase Text en [ptr-8]
        v.extend(&(s.len() as u64).to_le_bytes());
        v.extend(s.as_bytes());
        self.str_blob(v)
    }
    fn bytes_blob(&mut self, bs: &[u8]) -> String {
        let mut v = Vec::new();
        v.extend(&3u64.to_le_bytes()); // clase Bytes en [ptr-8]
        v.extend(&(bs.len() as u64).to_le_bytes());
        v.extend(bs);
        self.str_blob(v)
    }
    /// Id nominal de un constructor (palabra 0 del struct en
    /// memoria); 0 queda reservado como invalido.
    fn ctor_id(&mut self, name: &str) -> i64 {
        match self.ctor_map.get(name) {
            Some(&i) => i,
            None => {
                let i = self.ctor_map.len() as i64 + 1;
                self.ctor_map.insert(name.to_string(), i);
                i
            }
        }
    }

    /// Id (1-based) del nombre de una funcion definida usada
    /// como valor; su blob `[len][bytes]` nace aqui para que la
    /// tabla `.FNNAMES` pueda referenciarlo.
    fn fn_name_id(&mut self, name: &str) -> i64 {
        if let Some(i) = self.fn_names.iter().position(|(n, _)| n == name) {
            return i as i64 + 1;
        }
        let mut v = Vec::new();
        v.extend(&(name.len() as u64).to_le_bytes());
        v.extend(name.as_bytes());
        let lbl = self.str_blob(v);
        self.fn_names.push((name.to_string(), lbl));
        self.fn_names.len() as i64
    }

    /// Impresora del payload con tag 0 (forma entera/presente)
    /// en un mapa pareado: espejo de los brazos de tag de
    /// emit_map_printer (bool-mix y union numerica van directos
    /// a q_int; la base de presencia a su impresora anidada).
    fn tag0_printer(t: &Ty, aliases: &Aliases, is_key: bool) -> String {
        if bool_scalar_mix(t, aliases) || numeric_union_real(t, aliases) {
            return "q_int".into();
        }
        let base = if is_key {
            presence_key_base(t, aliases)
        } else {
            presence_strip(t, aliases)
        };
        match base {
            Some(b) => q_printer_nested(&b, aliases),
            None => q_printer_nested(t, aliases),
        }
    }

    /// Id (1-based) de la forma de un mapa: su word de clase
    /// (5 | id<<8) viaja con el objeto para q_dyn_map.
    fn map_shape_id(
        &mut self,
        k: &Ty,
        v: &Ty,
        pk: bool,
        pv: bool,
        aliases: &Aliases,
    ) -> i64 {
        let key = format!(
            "{}|{}|{}|{}",
            list_tag(k, aliases),
            list_tag(v, aliases),
            pk,
            pv
        );
        if let Some(&i) = self.map_shape_map.get(&key) {
            return i;
        }
        register_print_ty(self, k, aliases);
        register_print_ty(self, v, aliases);
        let stride = map_stride(pv, pk);
        let kpr = Self::tag0_printer(k, aliases, true);
        let vpr = Self::tag0_printer(v, aliases, false);
        self.map_shapes.push((stride, pk, pv, kpr, vpr));
        let id = self.map_shapes.len() as i64;
        self.map_shape_map.insert(key, id);
        id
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
    fn new_fail(&mut self, msg: &str, _upto: usize) -> String {
        let label = self.label();
        let bytes = error_block(msg, &self.path.clone(), &self.src.clone())
            .into_bytes();
        let str_label = self.str_blob(bytes.clone());
        self.fails.push(Fail {
            label: label.clone(),
            str_label,
            msg_len: bytes.len(),
            ovf: None,
        });
        label
    }
    /// T-0035: fallo de overflow cuyo mensaje formatea los
    /// operandos (a en [rsp+8], b en [rsp]) en runtime, como el
    /// espec. Sin `?` para operandos no constantes.
    fn new_fail_ovf(&mut self, op: &str, size_name: &str, line: usize) -> String {
        let label = self.label();
        let pre_b = b"error: overflow: ".to_vec();
        let mid_b = format!(" {op} ").into_bytes();
        let post_b =
            format!(" does not fit {size_name} (line {line})\n").into_bytes();
        let pre = (self.str_blob(pre_b.clone()), pre_b.len());
        let mid = (self.str_blob(mid_b.clone()), mid_b.len());
        let post = (self.str_blob(post_b.clone()), post_b.len());
        self.fails.push(Fail {
            label: label.clone(),
            str_label: String::new(),
            msg_len: 0,
            ovf: Some(OvfFail { pre, mid, post }),
        });
        label
    }
}

// cc: o=0, e=4, ne=5, b=2, a=7, s=8, ns=9, l=12, ge=13, le=14, g=15

struct Ctx {
    upto: usize,
    in_pred: bool,
    /// dentro de un literal con guarda (contexto Check): los
    /// literales anidados heredan el chequeo por elemento
    /// (residual f1); los literales inferidos planos de
    /// `force_flat_literal` no lo activan
    in_guard_lit: bool,
    /// dentro de un literal cuya guarda SI corre (walker): las
    /// guardas de los nodos interiores no se emiten, el walker
    /// del exterior atribuye el fallo a la raiz (NG2)
    in_walker_lit: bool,
    /// bucles activos: (etiqueta de salida, etiqueta de continuacion)
    loops: Vec<(String, String)>,
    /// epilogo de la funcion actual (para 'return')
    epilogue: Option<String>,
    /// el usuario definio su propio 'print'
    user_print: bool,
    /// coercion Int -> Real pendiente: (puntero al nodo destino,
    /// tipo destino); pila porque los sitios se anidan
    expect: Vec<(usize, Ty)>,
    /// T-0026 fase 1: la funcion actual devuelve `Real` etiquetado
    /// (el tag de retorno viaja en rcx)
    ret_tagged: bool,
    /// tipo de retorno declarado de la funcion actual (copia
    /// de retornos agregados con conversion de layout)
    ret_ty: Option<Ty>,
}

/// Marco de una funcion (o del fragmento): temporales + tamanio.
#[derive(Clone)]
pub struct Frame {
    pred: i32,
    pred_tag: i32,
    cand_tag: i32,
    buf_end: i32,
    clos: i32,
    lp1: i32,
    lp2: i32,
    /// T-0038: scrutinee de `cases`. Slot dedicado: `lp1` es el
    /// cursor de `each` y compartirlo segfaultaba con `cases`
    /// dentro del bucle (incluso con `skip`, que salta el
    /// epilogo de restauracion del cursor).
    lp3: i32,
    frame: i32,
    /// nombre del constructor que construyo el valor vigente de
    /// cada slot (la identidad nominal del espec sigue al
    /// constructor, no al tipo declarado; ver eq_shape_var)
    ctor_names: HashMap<i32, String>,
    /// forma numerica por slot (T-0026): el espec conserva la forma
    /// del valor (un Int en contexto Real imprime como entero); el
    /// analisis estatico la rastrea por variable y por retorno.
    forms: HashMap<i32, NumForm>,
    /// T-0026 fase 1: slot de tag de forma junto al payload, por
    /// variable local `Real` (payload -> tag).
    tag_slots: HashMap<i32, i32>,
    /// T-0026 fase 1: (payload, tag) de cada parametro, en orden.
    params: Vec<(i32, Option<i32>)>,
    /// T-0026 (transporte): clase de tag de cada captura de
    /// este fnlit (indice -> clase 1/2), para leer su tag de la
    /// region de tags del objeto cierre.
    cap_tags: HashMap<usize, i32>,
    /// numero de capturas del fnlit cuyo cuerpo es este marco
    /// (0 en funciones normales): dimensiona la region de tags.
    ncap: usize,
    /// tipo declarado de cada slot local (destino de las copias
    /// con conversion de layout en asignaciones)
    var_tys: HashMap<i32, Ty>,
    /// tipos de las capturas de este marco (indice -> tipo)
    cap_tys: HashMap<usize, Ty>,
}

/// Enlace de un nombre durante el pre-paso.
#[derive(Clone, Copy)]
enum Binding {
    Slot(i32),
    Cap(usize),
}

/// Pre-paso: asigna slots por alcance y anota en cada nodo su slot o su
/// indice de captura; para los literales, el origen de cada captura.
struct Binder {
    scopes: Vec<HashMap<String, Binding>>,
    n: i32,
    ctor_names: HashMap<i32, String>,
    forms: HashMap<i32, NumForm>,
    tag_slots: HashMap<i32, i32>,
    params: Vec<(i32, Option<i32>)>,
    /// clase de tag de las capturas del marco exterior en curso
    /// (para empaquetar al crear un fnlit dentro del cuerpo)
    cap_tags: HashMap<usize, i32>,
    ncap: usize,
    var_tys: HashMap<i32, Ty>,
    cap_tys: HashMap<usize, Ty>,
    aliases: Aliases,
    /// T-0038: mientras se liga el init de una asignacion que
    /// declara (`f = (n)... f(n-1)...`), el (nombre, slot) recien
    /// asignado; la captura de ese nombre en el fnlit directo se
    /// marca fuente (2, slot) = autocaptura a parchear tras guardar
    /// (espejo de `_fill_caps` del espec).
    pending_self: Option<(String, i32)>,
}

impl Binder {
    fn new(seed: HashMap<i32, NumForm>, aliases: Aliases) -> Binder {
        // n deja fijos: clos=-8, pred=-16, buf_end=-80 (iguales en todo marco)
        Binder {
            scopes: vec![HashMap::new()],
            n: 128,
            ctor_names: HashMap::new(),
            forms: seed,
            tag_slots: HashMap::new(),
            params: Vec::new(),
            cap_tags: HashMap::new(),
            ncap: 0,
            var_tys: HashMap::new(),
            cap_tys: HashMap::new(),
            aliases,
            pending_self: None,
        }
    }
    fn alloc(&mut self, name: &str) -> Binding {
        self.n += 8;
        let b = Binding::Slot(-self.n);
        self.scopes.last_mut().unwrap().insert(name.to_string(), b);
        b
    }
    /// Asigna un parametro; si su tipo es `Real` lleva tag detras
    /// del payload y queda registrado en `params`/`tag_slots`.
    /// Asigna un slot payload y, si `tagged`, su slot de tag detras.
    fn alloc_tagged(
        &mut self,
        name: &str,
        tagged: bool,
    ) -> (Binding, Option<i32>) {
        let payload = self.alloc(name);
        let toff = if tagged {
            match self.alloc(&format!("\0tag\0{name}")) {
                Binding::Slot(o) => Some(o),
                Binding::Cap(_) => None,
            }
        } else {
            None
        };
        if let (Binding::Slot(poff), Some(toff)) = (payload, toff) {
            self.tag_slots.insert(poff, toff);
        }
        (payload, toff)
    }

    fn alloc_param(
        &mut self,
        name: &str,
        tagged: bool,
        ty: &Ty,
    ) -> Binding {
        let (payload, toff) = self.alloc_tagged(name, tagged);
        if let Binding::Slot(o) = payload {
            self.var_tys.insert(o, ty.clone());
        }
        self.params.push(match payload {
            Binding::Slot(o) => (o, toff),
            Binding::Cap(_) => (-1, toff),
        });
        payload
    }

    fn lookup(&self, name: &str) -> Option<Binding> {
        for sc in self.scopes.iter().rev() {
            if let Some(b) = sc.get(name) {
                return Some(*b);
            }
        }
        None
    }
    fn push(&mut self) {
        self.scopes.push(HashMap::new());
    }
    fn pop(&mut self) {
        self.scopes.pop();
    }
    fn finish(&mut self, _buf: i32) -> Frame {
        let frame = (self.n + 15) & !15;
        // layout desde rbp: buf[-8..-72] clos -80 pred -88 lp1 -96 lp2 -104
        // cand_tag -112 pred_tag -120 lp3 -128; locales desde -136
        Frame {
            pred: -88,
            pred_tag: -120,
            cand_tag: -112,
            buf_end: -8,
            clos: -80,
            lp1: -96,
            lp2: -104,
            lp3: -128,
            frame,
            ctor_names: std::mem::take(&mut self.ctor_names),
            forms: std::mem::take(&mut self.forms),
            tag_slots: std::mem::take(&mut self.tag_slots),
            params: std::mem::take(&mut self.params),
            cap_tags: std::mem::take(&mut self.cap_tags),
            ncap: self.ncap,
            var_tys: std::mem::take(&mut self.var_tys),
            cap_tys: std::mem::take(&mut self.cap_tys),
        }
    }
}

/// region de tags del objeto cierre: 8 + 8*n valores, luego un
/// slot por captura (tag de forma o presencia; 0 si no lleva).
fn cap_tag_off(i: usize, n: usize) -> i32 {
    8 + 8 * (n + i) as i32
}

/// 1 = tag de forma (Real exacto), 2 = presencia (Real or none).
fn tag_class(t: &Ty, aliases: &Aliases) -> i32 {
    if is_exact_real(t, aliases) || numeric_union_no_none(t, aliases) {
        1
    } else if is_real_ty(t, aliases)
        || numeric_union_real(t, aliases)
        || presence_union(t, aliases)
        || mixed_real_ptr(t, aliases).is_some()
    {
        2
    } else {
        0
    }
}

fn error_block(msg: &str, _path: &str, _src: &str) -> String {
    format!("error: {msg}\n")
}

fn internal(msg: &str) -> StaticError {
    StaticError {
        file: None,
        msg: msg.to_string(),
        line: 1,
        col: 1,
        length: 1,
        note: None,
        help: None,
    }
}

/// Variante de printer_for SIN salto de linea (para print builtin).
fn q_printer_for(t: &Ty, aliases: &Aliases) -> String {
    if dyn_printable(t, aliases) && !printable_static(t, aliases) {
        return "q_dyn".into();
    }
    match resolve(t, aliases) {
        Ty::List(e, ..) => {
            if let Some(l) = mix_list_label(&e, aliases) {
                return l;
            }
        }
        Ty::Union(..) => {
            if let Some(l) = mix_scalar_label(t, aliases) {
                return l;
            }
        }
        _ => {}
    }
    let p = printer_for(t, aliases);
    match p.as_str() {
        "p_int" => "q_int".into(),
        "p_real" => "q_real".into(),
        "p_bool" => "q_bool".into(),
        "p_text" => "q_textq".into(), // T-0001: print usa render (RFC 0003 §7): entrecomillado
        "p_bytes" => "q_bytes".into(),
        "p_atom" => "q_atom".into(),
        "p_chan" => "q_chan".into(),
        "p_cap" => "q_cap".into(),
        "p_none" => "q_none".into(),
        // p_st_* ya termina sin salto de linea
        other if other.starts_with("p_list_") => format!("q{}", &other[1..]),
        other if other.starts_with("p_map_") => format!("q{}", &other[1..]),
        other if other.starts_with("p_opt_") => format!("q{}", &other[1..]),
        other => other.to_string(),
    }
}

/// Clave estructural de un tipo para casar structs por sus campos
/// (los alias se despliegan; los nombres ya en curso cortan ciclos).
fn ty_key(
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
            let k = ty_key(&def, aliases, seen);
            seen.remove(n);
            k
        }
        Ty::Base(b) => format!("base:{b}"),
        Ty::Range { lo, hi, closed } => {
            format!("range:{lo}:{hi}:{}", *closed as u8)
        }
        Ty::Never => "never".into(),
        Ty::Any => "any".into(),
        Ty::None_ => "none".into(),
        Ty::Union(a, b) => format!(
            "union({},{})",
            ty_key(a, aliases, seen),
            ty_key(b, aliases, seen)
        ),
        Ty::Inter(a, b) => format!(
            "inter({},{})",
            ty_key(a, aliases, seen),
            ty_key(b, aliases, seen)
        ),
        Ty::Where { base, .. } => {
            format!("where({})", ty_key(base, aliases, seen))
        }
        Ty::List(e, ..) => format!("list({})", ty_key(e, aliases, seen)),
        Ty::Map(k, v, ..) => format!(
            "map({},{})",
            ty_key(k, aliases, seen),
            ty_key(v, aliases, seen)
        ),
        Ty::Struct(fields) => {
            let inner: Vec<String> = fields
                .iter()
                .map(|(f, ft)| format!("{f}:{}", ty_key(ft, aliases, seen)))
                .collect();
            format!("struct({})", inner.join(","))
        }
        Ty::Func(args, ret) => {
            let inner: Vec<String> = args
                .iter()
                .map(|a| ty_key(a, aliases, seen))
                .collect();
            format!("func({})->{}", inner.join(","), ty_key(ret, aliases, seen))
        }
        Ty::Chan(e, ..) => format!("chan({})", ty_key(e, aliases, seen)),
        Ty::Shared(e, ..) => format!("shared({})", ty_key(e, aliases, seen)),
        Ty::Permit(e, ..) => format!("permit({})", ty_key(e, aliases, seen)),
    }
}

/// El alias que nombra directamente a esa estructura (`R = Q` nombra
/// a `Q`, el constructor; dos structs con los mismos campos tienen
/// dos nombres y cada `Name` conserva el suyo).
fn canonical_struct_name(t: &Ty, aliases: &Aliases) -> Option<String> {
    let mut seen: std::collections::HashSet<String> =
        std::collections::HashSet::new();
    let mut cur = t.clone();
    loop {
        match cur {
            Ty::Name(n, _, _) => {
                if !seen.insert(n.clone()) {
                    return None;
                }
                let def = aliases.get(&n)?.clone();
                if matches!(def, Ty::Struct(_)) {
                    return Some(n);
                }
                cur = def;
            }
            Ty::Struct(fields) => {
                let target = ty_key(
                    &Ty::Struct(fields),
                    aliases,
                    &mut std::collections::HashSet::new(),
                );
                let mut names: Vec<String> =
                    aliases.keys().cloned().collect();
                names.sort();
                return names.into_iter().find(|n| {
                    let r = resolve(&Ty::Name(n.clone(), 0, 0), aliases);
                    matches!(&r, Ty::Struct(_))
                        && ty_key(
                            &r,
                            aliases,
                            &mut std::collections::HashSet::new(),
                        ) == target
                });
            }
            _ => return None,
        }
    }
}

fn printer_for(t: &Ty, aliases: &Aliases) -> String {
    if let Ty::Struct(_) = t {
        // despacho maestro por id nominal (la forma estatica
        // puede diferir de la del valor: `p: P = Q(..)` con
        // campos Int~Real ensanchados; el cuerpo correcto es
        // el del constructor del valor)
        return if canonical_struct_name(t, aliases).is_some() {
            "p_st_any".into()
        } else {
            "p_int".into()
        };
    }
    if let Ty::Name(n, _, _) = t {
        if !aliases.contains_key(n) {
            return "p_atom".into(); // atomo de variante
        }
        let r = resolve(t, aliases);
        if matches!(r, Ty::Struct(_)) {
            return if canonical_struct_name(t, aliases).is_some() {
                "p_st_any".into()
            } else {
                "p_int".into()
            };
        }
        return printer_for(&r, aliases);
    }
    match resolve(t, aliases) {
        Ty::Range { .. } => "p_int".into(),
        Ty::Base(b) if b == "Int" => "p_int".into(),
        Ty::Base(b) if b == "Real" => "p_real".into(),
        Ty::Base(b) if b == "Bool" => "p_bool".into(),
        Ty::Base(b) if b == "Text" => "p_text".into(),
        Ty::Base(b) if b == "Bytes" => "p_bytes".into(),
        Ty::Chan(_, ..) => "p_chan".into(),
        Ty::Shared(_, ..) | Ty::Permit(_, ..) => "p_cap".into(),
        Ty::List(e, ..) => format!("p_list_{}", list_tag(&e, aliases)),
        Ty::Map(k, v, ..) => format!(
            "p_map_{}_{}",
            list_tag(&k, aliases),
            list_tag(&v, aliases)
        ),
        Ty::None_ => "p_none".into(),
        Ty::Where { base, .. } => printer_for(&base, aliases),
        Ty::Union(a, b) => {
            // `T or none`: impresora con despacho por el centinela 0
            if let Some(o) = union_none_other(&a, &b) {
                format!("p_opt_{}", list_tag(&opt_base(o, aliases), aliases))
            } else if let Some(o) = union_none_other_flat(t, aliases) {
                // ((T | none) | T) de la inferencia de literales
                format!("p_opt_{}", list_tag(&opt_base(&o, aliases), aliases))
            } else if numeric_union_real(&Ty::Union(a.clone(), b.clone()), aliases) {
                // Int | Real: q_real discrimina la forma del valor
                "p_real".into()
            } else if let Some(elem) =
                union_list_elem(&Ty::Union(a.clone(), b.clone()), aliases)
            {
                // `[Int] | [Int | Real]`: impresora de lista comun; si
                // el elemento comun es Real pero las ramas no son
                // todas [Real] exacto, las listas van planas.
                if elem_paired(&elem, aliases)
                    && !union_lists_all_paired(t, aliases)
                {
                    "p_list_rp".into()
                } else {
                    format!("p_list_{}", list_tag(&elem, aliases))
                }
            } else if let Some((k, v, _)) =
                identical_map_sig(&Ty::Union(a.clone(), b.clone()), aliases)
            {
                format!(
                    "p_map_{}_{}",
                    list_tag(&k, aliases),
                    list_tag(&v, aliases)
                )
            } else if let Some(e) =
                identical_list_sig(&Ty::Union(a.clone(), b.clone()), aliases)
            {
                format!("p_list_{}", list_tag(&e, aliases))
            } else if let Some(sig) = merged_container_sig(
                &Ty::Union(a.clone(), b.clone()),
                aliases,
            ) {
                // misma clase de layout: un impresor con el tipo
                // fusionado despacha por posicion
                match sig {
                    MergedSig::List(e) => {
                        format!("p_list_{}", list_tag(&e, aliases))
                    }
                    MergedSig::Map(k, v) => format!(
                        "p_map_{}_{}",
                        list_tag(&k, aliases),
                        list_tag(&v, aliases)
                    ),
                }
            } else if union_all_structs(
                &Ty::Union(a.clone(), b.clone()),
                aliases,
            ) {
                "p_st_any".into()
            } else if dyn_printable(t, aliases) {
                // mezcla escalar/puntero sin impresor estatico:
                // despacho por la clase del valor (T-0028)
                "p_dyn".into()
            } else {
                "p_int".into()
            }
        }
        _ => {
            if dyn_printable(t, aliases) {
                "p_dyn".into()
            } else {
                "p_int".into()
            }
        }
    }
}

fn printable_static(t: &Ty, aliases: &Aliases) -> bool {
    match t {
        Ty::Name(n, _, _) => {
            if !aliases.contains_key(n) {
                return true; // atomo
            }
            printable_static(&resolve(t, aliases), aliases)
        }
        Ty::Range { .. } | Ty::Never => true,
        Ty::Base(b) => matches!(b.as_str(), "Int" | "Real" | "Bool" | "Text" | "Bytes"),
        Ty::Where { base, .. } => printable_static(base, aliases),
        Ty::Struct(fields) => fields.iter().all(|(_, ft)| printable_static(ft, aliases)),
        Ty::List(e, ..) => printable_static(e, aliases),
        Ty::Map(k, v, ..) => {
            // clave Real exacta o union numerica con Real sin
            // none: va pareada (tag en la entrada) e imprimible;
            // con none la forma sigue sin viajar (residual 9)
            printable_static(k, aliases)
                && printable_static(v, aliases)
                && !bool_scalar_mix(k, aliases)
                && !(numeric_union_real(k, aliases)
                    && ty_admits_none(k, aliases)
                    && presence_key_base(k, aliases).is_none())
        }
        Ty::Chan(_, ..) | Ty::Shared(_, ..) | Ty::Permit(_, ..) => true,
        Ty::None_ => true,
        Ty::Union(a, b) => {
            if let Some(o) = union_none_other(a, b) {
                printable_static(o, aliases)
            } else if let Some(o) = union_none_other_flat(t, aliases) {
                // ((T | none) | T): un solo miembro no-none
                printable_static(&o, aliases)
            } else {
                numeric_union_real(t, aliases)
                    || bool_scalar_mix(t, aliases)
                    || union_list_elem(t, aliases).is_some()
                    || identical_map_sig(t, aliases)
                        .map(|(k, v, _)| {
                            printable_static(&k, aliases)
                                && printable_static(&v, aliases)
                        })
                        .unwrap_or(false)
                    || identical_list_sig(t, aliases)
                        .map(|e| printable_static(&e, aliases))
                        .unwrap_or(false)
                    || merged_container_sig(t, aliases)
                        .map(|s| match s {
                            MergedSig::List(e) => printable_static(&e, aliases),
                            MergedSig::Map(k, v) => {
                                printable_static(&k, aliases)
                                    && printable_static(&v, aliases)
                            }
                        })
                        .unwrap_or(false)
                    || union_all_structs(t, aliases)
                    || matches!(resolve(t, aliases), Ty::Union(..))
                        && {
                            // Int/Range puros: los imprime p_int
                            fn solo_ints(
                                t: &Ty,
                                aliases: &Aliases,
                            ) -> bool {
                                match resolve(t, aliases) {
                                    Ty::Union(x, y) | Ty::Inter(x, y) => {
                                        solo_ints(&x, aliases)
                                            && solo_ints(&y, aliases)
                                    }
                                    Ty::Where { base, .. } => {
                                        solo_ints(&base, aliases)
                                    }
                                    Ty::Base(ref b) if b == "Int" => true,
                                    Ty::Range { .. } | Ty::None_ => true,
                                    _ => false,
                                }
                            }
                            solo_ints(t, aliases) || mix_printable_codegen(t, aliases)
                        }
            }
        }
        // Union/Any/Mapa/Func/Real: error estatico honesto
        // (espejo de printable_arg en check.rs).
        _ => false,
    }
}

/// Imprimible por despacho dinamico de clase (`q_dyn`, T-0028):
/// los escalares son solo `Int`/rango (sin tag de forma, un
/// `Real`/`Bool`/`none` seria indistinguible) y los punteros
/// se despachan por la palabra de clase `[ptr-8]`. Las listas
/// van planas (paso 8) para que `q_dyn_list` las recorra.
fn dyn_printable(t: &Ty, aliases: &Aliases) -> bool {
    fn go(t: &Ty, aliases: &Aliases, depth: usize) -> bool {
        if depth > 32 {
            return false;
        }
        match resolve(t, aliases) {
            Ty::Base(b) => matches!(b.as_str(), "Int" | "Text" | "Bytes"),
            Ty::Range { .. } => true,
            Ty::Struct(fields) => fields.iter().all(|(_, ft)| {
                go(ft, aliases, depth + 1) || printable_static(ft, aliases)
            }),
            Ty::List(e, ..) => {
                !elem_paired(&e, aliases) && go(&e, aliases, depth + 1)
            }
            Ty::Map(k, v, ..) => {
                (go(&k, aliases, depth + 1) || printable_static(&k, aliases))
                    && (go(&v, aliases, depth + 1)
                        || printable_static(&v, aliases))
                    && !bool_scalar_mix(&k, aliases)
                    && !(numeric_union_real(&k, aliases)
                        && ty_admits_none(&k, aliases)
                        && presence_key_base(&k, aliases).is_none())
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

fn printable(t: &Ty, aliases: &Aliases) -> bool {
    printable_static(t, aliases) || dyn_printable(t, aliases)
}

fn check_printable(t: &Ty, aliases: &Aliases, e: &Node) -> Result<(), StaticError> {
    if printable(t, aliases) {
        return Ok(());
    }
    Err(StaticError {
        file: None,
        msg: format!(
            "the compiler cannot print a value of type {} yet",
            tino_syntax::types::render(&t, aliases, false)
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
    out: &mut Vec<(String, Vec<(String, Ty)>)>,
) {
    if let Ty::Name(n, _, _) = t {
        if !aliases.contains_key(n) || !seen.insert(n.clone()) {
            return;
        }
        let r = resolve(t, aliases);
        if let Ty::Struct(fields) = r {
            for (_, ft) in &fields {
                collect_structs(ft, aliases, seen, out);
            }
            out.push((n.clone(), fields.clone()));
        }
    }
}

/// Etiqueta de tipo para impresoras de listas (una por tipo de elemento).
fn list_tag(t: &Ty, aliases: &Aliases) -> String {
    if matches!(resolve(t, aliases), Ty::Struct(_)) {
        if let Some(n) = canonical_struct_name(t, aliases) {
            return format!("s{n}");
        }
    }
    match resolve(t, aliases) {
        Ty::Base(b) => match b.as_str() {
            "Int" => "i".into(),
            "Real" => "r".into(),
            "Bool" => "b".into(),
            "Text" => "t".into(),
            "Bytes" => "y".into(),
            _ => "i".into(),
        },
        Ty::Range { .. } => "i".into(),
        Ty::Never => "n".into(),
        Ty::Any => "a".into(),
        Ty::None_ => "o".into(),
        Ty::List(e, ..) => format!("l{}", list_tag(&e, aliases)),
        Ty::Struct(_) => "i".into(),
        Ty::Name(..) => "a".into(), // atomo
        Ty::Chan(_, ..) => "c".into(),
        Ty::Shared(_, ..) | Ty::Permit(_, ..) => "k".into(),
        Ty::Map(k, v, ..) => {
            format!("m{}_{}", list_tag(&k, aliases), list_tag(&v, aliases))
        }
        Ty::Func(..) => "f".into(),
        Ty::Where { base, .. } => list_tag(&base, aliases),
        Ty::Union(..) | Ty::Inter(..) => {
            // Ojo: "u" a secas colisiona entre la lista de escalares
            // de union (`[Int | Real]`) y la lista de listas de union
            // (`[[Int | Real], [Int]]` inferido): la segunda lleva
            // el elemento comun tras "lu".
            match union_list_elem(t, aliases) {
                Some(elem) => format!("lu{}", list_tag(&elem, aliases)),
                None => {
                    if let Some((k, v, _)) = identical_map_sig(t, aliases) {
                        format!(
                            "um{}_{}",
                            list_tag(&k, aliases),
                            list_tag(&v, aliases)
                        )
                    } else if let Some(e) =
                        identical_list_sig(t, aliases)
                    {
                        format!("ul{}", list_tag(&e, aliases))
                    } else if let Some(sig) =
                        merged_container_sig(t, aliases)
                    {
                        match sig {
                            MergedSig::List(e) => {
                                format!("ul{}", list_tag(&e, aliases))
                            }
                            MergedSig::Map(k, v) => format!(
                                "um{}_{}",
                                list_tag(&k, aliases),
                                list_tag(&v, aliases)
                            ),
                        }
                    } else {
                        // union generica: etiquetas ordenadas de
                        // los miembros (un "u" a secas colisionaba
                        // entre uniones distintas: Int|Text y
                        // Bool|Text comparten prefijo pero no
                        // impresor)
                        let mut tags: Vec<String> = union_members(
                            t, aliases, false)
                            .iter()
                            .map(|m| list_tag(m, aliases))
                            .collect();
                        tags.sort();
                        tags.dedup();
                        format!("u{}", tags.join("_"))
                    }
                }
            }
        }
    }
}

/// Base de una union centinela sin ningun `none` (aunque el
/// tipo lo repita por uniones del binder o declaracion): los
/// miembros no-`none` unidos, o el tipo tal cual si no quedan.
fn opt_base(t: &Ty, aliases: &Aliases) -> Ty {
    let ms = union_members(t, aliases, true);
    match ms.len() {
        0 => t.clone(),
        1 => ms.into_iter().next().unwrap(),
        _ => ms
            .into_iter()
            .reduce(|a, b| Ty::Union(Box::new(a), Box::new(b)))
            .unwrap_or_else(|| t.clone()),
    }
}

/// Registra las impresoras de lista que el tipo necesita (recursivo).

/// ¿Union cuyos miembros (tras desplegar) son todos Int/Range/Real
/// (o none)? Se imprime con q_real, que discrimina la forma entera
/// cruda de los bits f64. Devuelve true solo si algun miembro es Real.
fn numeric_union_real(t: &Ty, aliases: &Aliases) -> bool {
    fn members(
        t: &Ty,
        aliases: &Aliases,
        has_real: &mut bool,
    ) -> bool {
        match resolve(t, aliases) {
            Ty::Union(a, b) | Ty::Inter(a, b) => {
                members(&a, aliases, has_real)
                    && members(&b, aliases, has_real)
            }
            Ty::Where { base, .. } => members(&base, aliases, has_real),
            Ty::Base(b) if b == "Int" => true,
            Ty::Base(b) if b == "Real" => {
                *has_real = true;
                true
            }
            Ty::Range { .. } | Ty::None_ => true,
            _ => false,
        }
    }
    let mut has_real = false;
    members(t, aliases, &mut has_real) && has_real
}

/// Union de listas con elementos numericos compatibles
/// (`[Int] | [Int | Real]`): devuelve el tipo de elemento para la
/// impresora de lista (Real si algun miembro lo es: q_real
/// discrimina la forma de cada elemento en tiempo de ejecucion).
fn union_list_elem(t: &Ty, aliases: &Aliases) -> Option<Ty> {
    fn members(t: &Ty, aliases: &Aliases, out: &mut Vec<Ty>) -> bool {
        match resolve(t, aliases) {
            Ty::Union(a, b) | Ty::Inter(a, b) => {
                members(&a, aliases, out) && members(&b, aliases, out)
            }
            Ty::Where { base, .. } => members(&base, aliases, out),
            Ty::List(e, ..) => {
                out.push((*e).clone());
                true
            }
            _ => false,
        }
    }
    fn elem_ok(e: &Ty, aliases: &Aliases) -> bool {
        match resolve(e, aliases) {
            Ty::Base(b) => matches!(b.as_str(), "Int" | "Real"),
            Ty::Range { .. } => true,
            Ty::Union(..) => numeric_union_real(e, aliases),
            _ => false,
        }
    }
    let mut elems = Vec::new();
    if !members(t, aliases, &mut elems) || elems.len() < 2 {
        return None;
    }
    if !elems.iter().all(|e| elem_ok(e, aliases)) {
        return None;
    }
    let any_real = elems
        .iter()
        .any(|e| numeric_union_real(e, aliases)
            || matches!(resolve(e, aliases), Ty::Base(ref b) if b == "Real"));
    if any_real {
        Some(Ty::Base("Real".to_string()))
    } else {
        Some(elems[0].clone())
    }
}

/// Miembros de una union aplanados (resolviendo alias y `Where`),
/// sin los `none` si `strip_none`.
fn union_members(
    t: &Ty,
    aliases: &Aliases,
    strip_none: bool,
) -> Vec<Ty> {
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

/// Clave de firma para despacho de impresores de uniones: igual que
/// `ty_key` pero Int y Range comparten clase (mismo impresor y
/// layout plano), sin importar los bounds.
fn print_sig_key(
    t: &Ty,
    aliases: &Aliases,
    seen: &mut std::collections::HashSet<String>,
) -> String {
    match resolve(t, aliases) {
        Ty::Base(b) if b == "Int" => "int".into(),
        Ty::Range { .. } => "int".into(),
        Ty::Base(b) => format!("base:{b}"),
        Ty::Never => "never".into(),
        Ty::Any => "any".into(),
        Ty::None_ => "none".into(),
        Ty::Union(a, b) => format!(
            "union({},{})",
            print_sig_key(&a, aliases, seen),
            print_sig_key(&b, aliases, seen)
        ),
        Ty::Inter(a, b) => format!(
            "inter({},{})",
            print_sig_key(&a, aliases, seen),
            print_sig_key(&b, aliases, seen)
        ),
        Ty::Where { base, .. } => {
            format!("where({})", print_sig_key(&base, aliases, seen))
        }
        Ty::List(e, ..) => {
            format!("list({})", print_sig_key(&e, aliases, seen))
        }
        Ty::Map(k, v, ..) => format!(
            "map({},{})",
            print_sig_key(&k, aliases, seen),
            print_sig_key(&v, aliases, seen)
        ),
        Ty::Struct(fields) => {
            let inner: Vec<String> = fields
                .iter()
                .map(|(f, ft)| {
                    format!("{f}:{}", print_sig_key(ft, aliases, seen))
                })
                .collect();
            format!("struct({})", inner.join(","))
        }
        Ty::Func(args, ret) => {
            let inner: Vec<String> = args
                .iter()
                .map(|a| print_sig_key(a, aliases, seen))
                .collect();
            format!(
                "func({})->{}",
                inner.join(","),
                print_sig_key(&ret, aliases, seen)
            )
        }
        Ty::Chan(e, ..) => {
            format!("chan({})", print_sig_key(&e, aliases, seen))
        }
        Ty::Shared(e, ..) => {
            format!("shared({})", print_sig_key(&e, aliases, seen))
        }
        Ty::Permit(e, ..) => {
            format!("permit({})", print_sig_key(&e, aliases, seen))
        }
        Ty::Name(n, ..) => format!("name:{n}"),
    }
}

fn print_sig_key_of(t: &Ty, aliases: &Aliases) -> String {
    let mut seen = std::collections::HashSet::new();
    print_sig_key(t, aliases, &mut seen)
}

/// Todos los miembros (sin `none`) son mapas con la misma firma
/// (clave, valor): un solo impresor de mapa los despacha.
fn identical_map_sig(t: &Ty, aliases: &Aliases) -> Option<(Ty, Ty, Ty)> {
    let ms = union_members(t, aliases, true);
    if ms.len() < 2 {
        return None;
    }
    let first = ms[0].clone();
    let (k0, v0) = match resolve(&first, aliases) {
        Ty::Map(k, v, ..) => ((*k).clone(), (*v).clone()),
        _ => return None,
    };
    let (kk, kv) = (print_sig_key_of(&k0, aliases), print_sig_key_of(&v0, aliases));
    if ms.iter().all(|m| {
        matches!(resolve(m, aliases), Ty::Map(k, v, ..)
            if print_sig_key_of(&k, aliases) == kk && print_sig_key_of(&v, aliases) == kv)
    }) {
        Some((k0, v0, first))
    } else {
        None
    }
}

/// Todos los miembros (sin `none`) son listas con el mismo
/// elemento: un solo impresor de lista los despacha.
fn identical_list_sig(t: &Ty, aliases: &Aliases) -> Option<Ty> {
    let ms = union_members(t, aliases, true);
    if ms.len() < 2 {
        return None;
    }
    let e0 = match resolve(&ms[0], aliases) {
        Ty::List(e, ..) => (*e).clone(),
        _ => return None,
    };
    let ek = print_sig_key_of(&e0, aliases);
    if ms.iter().all(|m| {
        matches!(resolve(m, aliases), Ty::List(e, ..)
            if print_sig_key_of(&e, aliases) == ek)
    }) {
        Some(e0)
    } else {
        None
    }
}

/// ¿Todos los miembros lista de la union tienen elemento Real
/// exacto? (sus listas van pareadas; si no, el elemento comun Real
/// se imprime con la impresora plana p_list_rp.)
fn union_lists_all_paired(t: &Ty, aliases: &Aliases) -> bool {
    fn members(t: &Ty, aliases: &Aliases, out: &mut Vec<Ty>) -> bool {
        match resolve(t, aliases) {
            Ty::Union(a, b) | Ty::Inter(a, b) => {
                members(&a, aliases, out) && members(&b, aliases, out)
            }
            Ty::Where { base, .. } => members(&base, aliases, out),
            Ty::List(e, ..) => {
                out.push((*e).clone());
                true
            }
            _ => false,
        }
    }
    let mut elems = Vec::new();
    members(t, aliases, &mut elems) && !elems.is_empty()
        && elems.iter().all(|e| elem_paired(e, aliases))
}

/// Union de contenedores con la misma clase de layout por
/// miembro: todas listas con igual `elem_paired` de elemento, o
/// todos mapas con igual `elem_paired` de valor (la entrada de
/// mapa mide 16 o 24 segun el valor; la clave siempre ocupa una
/// palabra). Un unico impresor con el tipo fusionado
/// (elemento/clave/valor unidos) despacha cada posicion por
/// clase o por tag, como en `[Int | Text]`. Con clases
/// distintas el paso mentiria sobre el layout: sin impresor.
enum MergedSig {
    List(Ty),
    Map(Ty, Ty),
}

fn merged_container_sig(t: &Ty, aliases: &Aliases) -> Option<MergedSig> {
    fn fold(ts: Vec<Ty>, aliases: &Aliases) -> Option<Ty> {
        // deduplica por firma: [Text:Int]|[Text:Text] fusiona la
        // clave en Text, no en Text|Text (imposible de despachar)
        let mut out: Vec<Ty> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for t in ts {
            if seen.insert(print_sig_key_of(&t, aliases)) {
                out.push(t);
            }
        }
        out.into_iter()
            .reduce(|a, b| Ty::Union(Box::new(a), Box::new(b)))
    }
    let ms = union_members(t, aliases, true);
    if ms.len() < 2 {
        return None;
    }
    match resolve(&ms[0], aliases) {
        Ty::List(..) => {
            let mut class: Option<bool> = None;
            let mut elems = Vec::new();
            for m in &ms {
                match resolve(m, aliases) {
                    Ty::List(e, ..) => {
                        let c = elem_paired(&e, aliases);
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
            if elem_paired(&merged, aliases) == class.unwrap() {
                Some(MergedSig::List(merged))
            } else {
                None
            }
        }
        Ty::Map(..) => {
            let mut class: Option<bool> = None;
            let mut keys = Vec::new();
            let mut vals = Vec::new();
            for m in &ms {
                match resolve(m, aliases) {
                    Ty::Map(k, v, ..) => {
                        let c = elem_paired(&v, aliases);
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
            if elem_paired(&mv, aliases) == class.unwrap() {
                Some(MergedSig::Map(mk, mv))
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Si (a, b) es `T or none` (en algun orden), devuelve T.
fn union_none_other_flat(t: &Ty, aliases: &Aliases) -> Option<Ty> {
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
            Ty::Where { base, .. } => {
                members(&base, aliases, hn, out, d + 1)
            }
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

fn union_none_other<'x>(a: &'x Ty, b: &'x Ty) -> Option<&'x Ty> {
    if matches!(a, Ty::None_) {
        Some(b)
    } else if matches!(b, Ty::None_) {
        Some(a)
    } else {
        None
    }
}

fn register_print_ty(a: &mut Asm, t: &Ty, aliases: &Aliases) {
    match resolve(t, aliases) {
        Ty::List(e, ..) => {
            if dyn_printable(&e, aliases) && !printable_static(&e, aliases) {
                // elemento dinamico: la impresora de lista lo
                // despacha elemento a elemento con q_dyn
                let name = format!("p_list_{}", list_tag(&e, aliases));
                if a.list_seen.insert(name.clone()) {
                    a.list_printers.push((name, (*e).clone()));
                }
                register_print_ty(a, &e, aliases);
                return;
            }
            if let Some((scalar, pt)) = mixed_dispatch(&e, aliases) {
                if !numeric_union_real(&e, aliases) && !is_or_none(&e, aliases) {
                    register_mix_printer(a, &pt, &scalar, aliases);
                    register_print_ty(a, &e, aliases);
                    return;
                }
            }
            let name = format!("p_list_{}", list_tag(&e, aliases));
            if a.list_seen.insert(name.clone()) {
                a.list_printers.push((name, (*e).clone()));
            }
            register_print_ty(a, &e, aliases);
        }
        Ty::Struct(fields) => {
            for (_, ft) in fields.iter() {
                register_print_ty(a, ft, aliases);
            }
        }
        Ty::Union(ua, ub) => {
            if dyn_printable(t, aliases) && !printable_static(t, aliases) {
                // q_dyn despacha por la clase del valor; nada que
                // registrar (los structs se emiten para todos los
                // alias y las listas anidadas van por q_dyn_list)
            } else if let Some(o) = union_none_other_flat(t, aliases) {
                // ((T | none) | T): impresora opt de la base unica
                let name = format!("q_opt_{}", list_tag(&opt_base(&o, aliases), aliases));
                if !a.opt_printers.iter().any(|(n, _)| *n == name) {
                    a.opt_printers.push((name, opt_base(&o, aliases)));
                }
                register_print_ty(a, &opt_base(&o, aliases), aliases);
            } else if let Some(o) = union_none_other(&ua, &ub) {
                // base sin ningun `none`: tipos ya unidos por el
                // binder (o escritos asi) pueden repetirlo; la
                // impresora opt salta a la de la base y con
                // `none` dentro saltaria a si misma (bucle)
                let base = opt_base(o, aliases);
                let name = format!("q_opt_{}", list_tag(&base, aliases));
                if !a.opt_printers.iter().any(|(n, _)| *n == name) {
                    a.opt_printers.push((name, base.clone()));
                }
                register_print_ty(a, &base, aliases);
            } else if let Some((k, v, first)) = identical_map_sig(
                &Ty::Union(ua.clone(), ub.clone()),
                aliases,
            ) {
                let name = q_printer_for(&first, aliases);
                if !a.map_printers.iter().any(|(n, _, _)| *n == name) {
                    a.map_printers.push((name, k.clone(), v.clone()));
                    register_print_ty(a, &k, aliases);
                    register_print_ty(a, &v, aliases);
                }
            } else if let Some(elem) = identical_list_sig(
                &Ty::Union(ua.clone(), ub.clone()),
                aliases,
            ) {
                let name = format!("p_list_{}", list_tag(&elem, aliases));
                if a.list_seen.insert(name.clone()) {
                    a.list_printers.push((name, elem.clone()));
                }
                register_print_ty(a, &elem, aliases);
            } else if let Some(elem) =
                union_list_elem(&Ty::Union(ua.clone(), ub.clone()), aliases)
            {
                let name = if elem_paired(&elem, aliases)
                    && !union_lists_all_paired(
                        &Ty::Union(ua.clone(), ub.clone()), aliases)
                {
                    "p_list_rp".to_string()
                } else {
                    format!("p_list_{}", list_tag(&elem, aliases))
                };
                if a.list_seen.insert(name.clone()) {
                    a.list_printers.push((name, elem.clone()));
                }
                register_print_ty(a, &elem, aliases);
            } else if let Some(sig) = merged_container_sig(
                &Ty::Union(ua.clone(), ub.clone()),
                aliases,
            ) {
                match sig {
                    MergedSig::List(e) => {
                        if printable(&e, aliases) {
                            let name =
                                format!("p_list_{}", list_tag(&e, aliases));
                            if a.list_seen.insert(name.clone()) {
                                a.list_printers.push((name, e.clone()));
                            }
                            register_print_ty(a, &e, aliases);
                        }
                    }
                    MergedSig::Map(k, v) => {
                        if printable(&k, aliases)
                            && printable(&v, aliases)
                        {
                            // los mapas se registran con nombre
                            // q_ (ese es el cuerpo que se emite)
                            let name = format!(
                                "q_map_{}_{}",
                                list_tag(&k, aliases),
                                list_tag(&v, aliases)
                            );
                            if !a.map_printers.iter().any(|(n, _, _)| *n == name) {
                                a.map_printers.push((name, k.clone(), v.clone()));
                                register_print_ty(a, &k, aliases);
                                register_print_ty(a, &v, aliases);
                            }
                        }
                    }
                }
            } else if let Some((scalar, pt)) =
                mixed_dispatch(&Ty::Union(ua.clone(), ub.clone()), aliases)
            {
                if !numeric_union_real(&Ty::Union(ua.clone(), ub.clone()), aliases)
                    && !is_or_none(&Ty::Union(ua.clone(), ub.clone()), aliases)
                {
                    let name = mix_scalar_label(
                        &Ty::Union(ua.clone(), ub.clone()),
                        aliases,
                    )
                    .unwrap_or_default();
                    if !name.is_empty()
                        && !a.mixscalar_printers.iter().any(|(n, _, _)| *n == name)
                    {
                        a.mixscalar_printers.push((name, scalar, pt.clone()));
                    }
                    register_print_ty(a, &pt, aliases);
                }
            }
        }
        Ty::Map(k, v, ..) => {
            let name = q_printer_for(t, aliases);
            if !a.map_printers.iter().any(|(n, _, _)| *n == name) {
                a.map_printers
                    .push((name, (*k).clone(), (*v).clone()));
                register_print_ty(a, &k, aliases);
                register_print_ty(a, &v, aliases);
            }
        }
        Ty::Where { base, .. } => register_print_ty(a, &base, aliases),
        _ => {}
    }
}

/// Impresora para un valor en posicion anidada (elemento de lista o campo
/// de struct): el Text va entrecomillado, como en el fmt del interprete.
fn q_printer_nested(t: &Ty, aliases: &Aliases) -> String {
    if dyn_printable(t, aliases) && !printable_static(t, aliases) {
        return "q_dyn".into();
    }
    if matches!(resolve(t, aliases), Ty::Base(ref b) if b == "Text") {
        return "q_textq".into();
    }
    if matches!(resolve(t, aliases), Ty::Range { .. }) {
        // Un rango puede guardar la forma flotante (2.0 cabe en
        // 0..10): sin tag en el contenedor, q_int imprimiria los
        // bits; q_real discrimina por rango (entero < 2^53 ->
        // entero, resto -> flotante).
        return "q_real".into();
    }
    q_printer_for(t, aliases)
}

/// q_textq: rdi = Text; lo escribe entrecomillado escapando la barra, la
/// comilla y el salto de linea, espejo del fmt para valores anidados.
fn emit_textq(a: &mut Asm) {
    a.mark("q_textq");
    a.push_reg(Reg::Rbx);
    a.push_reg(Reg::R12);
    a.b.extend(&[0x48, 0x89, 0xFB]); // mov rbx, rdi
    a.b.extend(&[0x4C, 0x8B, 0x27]); // mov r12, [rdi]
    a.b.extend(&[0x48, 0x83, 0xC3, 0x08]); // add rbx, 8
    a.b.extend(&[0x49, 0x01, 0xDC]); // add r12, rbx
    a.b.extend(&[0xB1, 0x22]); // mov cl, '"'
    emit_write_byte(a);
    let tq_loop = a.label();
    let tq_fin = a.label();
    let tq_bs = a.label();
    let tq_qt = a.label();
    let tq_nl = a.label();
    a.mark(&tq_loop);
    a.b.extend(&[0x4C, 0x39, 0xE3]); // cmp rbx, r12
    a.jcc(3, &tq_fin); // jae
    a.b.extend(&[0x48, 0x0F, 0xB6, 0x0B]); // movzx ecx, byte [rbx]
    a.b.extend(&[0x48, 0xFF, 0xC3]); // inc rbx
    a.b.extend(&[0x80, 0xF9, 0x5C]); // cmp cl, '\'
    a.jcc(4, &tq_bs); // je
    a.b.extend(&[0x80, 0xF9, 0x22]); // cmp cl, '"'
    a.jcc(4, &tq_qt); // je
    a.b.extend(&[0x80, 0xF9, 0x0A]); // cmp cl, '\n'
    a.jcc(4, &tq_nl); // je
    emit_write_byte(a);
    a.jmp(&tq_loop);
    a.mark(&tq_bs);
    a.b.extend(&[0xB1, 0x5C]); // mov cl, '\'
    emit_write_byte(a);
    a.b.extend(&[0xB1, 0x5C]); // mov cl, '\' (el syscall pisa rcx)
    emit_write_byte(a);
    a.jmp(&tq_loop);
    a.mark(&tq_qt);
    a.b.extend(&[0xB1, 0x5C]); // mov cl, '\'
    emit_write_byte(a);
    a.b.extend(&[0xB1, 0x22]); // mov cl, '"'
    emit_write_byte(a);
    a.jmp(&tq_loop);
    a.mark(&tq_nl);
    a.b.extend(&[0xB1, 0x5C]); // mov cl, '\'
    emit_write_byte(a);
    a.b.extend(&[0xB1, 0x6E]); // mov cl, 'n'
    emit_write_byte(a);
    a.jmp(&tq_loop);
    a.mark(&tq_fin);
    a.b.extend(&[0xB1, 0x22]); // mov cl, '"'
    emit_write_byte(a);
    a.pop_reg(Reg::R12);
    a.pop_reg(Reg::Rbx);
    a.b.push(0xC3); // ret
}

/// r_text_len: rdi = Text -> rax = numero de puntos de codigo (como el
/// .len del interprete; el campo guardado cuenta bytes UTF-8).
fn emit_text_len(a: &mut Asm) {
    a.mark("r_text_len");
    a.b.extend(&[0x4C, 0x8B, 0x17]); // mov r10, [rdi] = bytes restantes
    a.b.extend(&[0x48, 0x8D, 0x77, 0x08]); // lea rsi, [rdi+8]
    a.b.extend(&[0x31, 0xC9]); // xor ecx, ecx (cuenta)
    let tl_done = a.label();
    let tl_loop = a.label();
    a.mark(&tl_loop);
    a.b.extend(&[0x4D, 0x85, 0xD2]); // test r10, r10
    a.jcc(4, &tl_done); // je: sin bytes, fin
    a.b.extend(&[0x0F, 0xB6, 0x06]); // movzx eax, byte [rsi]
    a.b.extend(&[0x49, 0xFF, 0xCA]); // dec r10
    a.b.extend(&[0x48, 0xFF, 0xC6]); // inc rsi
    a.b.extend(&[0x25, 0xC0, 0x00, 0x00, 0x00]); // and eax, 0xC0
    a.b.extend(&[0x3D, 0x80, 0x00, 0x00, 0x00]); // cmp eax, 0x80
    a.jcc(4, &tl_loop); // je: byte de continuacion, no cuenta
    a.b.extend(&[0x48, 0xFF, 0xC1]); // inc rcx
    a.jmp(&tl_loop);
    a.mark(&tl_done);
    a.b.extend(&[0x48, 0x89, 0xC8]); // mov rax, rcx
    a.b.push(0xC3); // ret
}

/// p_list_X / q_list_X: rdi = lista; formato del fmt del interprete:
/// `[e0, e1, ...]` con cada elemento por su impresora anidada.
fn emit_list_printer(a: &mut Asm, name: &str, elem: &Ty, aliases: &Aliases) {
    // [Real] exacto: lista pareada (payload, tag); cada elemento se
    // imprime por su tag, sin discriminar por rango (T-0026 f.1).
    // p_list_rp (elemento comun Real de una union de listas no
    // puras) va plana: sus listas se construyeron sin parear.
    let paired = elem_paired(elem, aliases) && name != "p_list_rp";
    register_print_ty(a, elem, aliases);
    let qn = format!("q{}", &name[1..]);
    let el = q_printer_nested(elem, aliases);
    a.mark(name);
    a.mov_edx(1);
    let body = a.label();
    a.jmp(&body);
    a.mark(&qn);
    a.b.extend(&[0x31, 0xD2]); // xor edx, edx
    a.mark(&body);
    a.push_reg(Reg::Rbx);
    a.push_reg(Reg::R12);
    a.push_reg(Reg::R13);
    a.push_reg(Reg::R14);
    a.b.extend(&[0x41, 0x89, 0xD6]); // mov r14d, edx
    a.b.extend(&[0x48, 0x89, 0xFB]); // mov rbx, rdi
    a.b.extend(&[0x4C, 0x8B, 0x27]); // mov r12, [rdi] = len
    a.b.extend(&[0x48, 0x83, 0xC3, 0x08]); // add rbx, 8
    a.b.extend(&[0x49, 0x89, 0xDD]); // mov r13, rbx (inicio)
    if paired {
        a.b.extend(&[0x49, 0xC1, 0xE4, 0x04]); // shl r12, 4
        a.b.extend(&[0x4E, 0x8D, 0x24, 0x23]); // lea r12, [rbx+r12]
    } else {
        a.b.extend(&[0x4E, 0x8D, 0x24, 0xE3]); // lea r12, [rbx+r12*8]
    }
    a.b.extend(&[0xB1, 0x5B]); // mov cl, '['
    emit_write_byte(a);
    let lp_loop = a.label();
    let lp_done = a.label();
    let lp_first = a.label();
    let lp_fin = a.label();
    a.mark(&lp_loop);
    a.b.extend(&[0x4C, 0x39, 0xE3]); // cmp rbx, r12
    a.jcc(3, &lp_done); // jae
    a.b.extend(&[0x4C, 0x39, 0xEB]); // cmp rbx, r13
    a.jcc(4, &lp_first); // je: primero, sin separador
    a.b.extend(&[0xB1, 0x2C]); // mov cl, ','
    emit_write_byte(a);
    a.b.extend(&[0xB1, 0x20]); // mov cl, ' '
    emit_write_byte(a);
    a.mark(&lp_first);
    a.b.extend(&[0x48, 0x8B, 0x3B]); // mov rdi, [rbx]
    if paired {
        // tag en [rbx+8]: 2 ausente -> q_none; presente: forma
        // (entero -> q_int, flotante -> q_real_f) o la base de la
        // union de presencia (`Bool | none` -> false)
        a.b.extend(&[0x48, 0x8B, 0x43, 0x08]); // mov rax, [rbx+8]
        let lp_none = a.label();
        let lp_done2 = a.label();
        a.b.extend(&[0x48, 0x83, 0xF8, 0x02]); // cmp rax, 2
        a.jcc(4, &lp_none); // je: ausente
        let pres_base = if bool_scalar_mix(elem, aliases) {
            // Bool+escalar con `none`: la base tambien es mixta y
            // su impresor no discrimina; despacho explicito por tag
            None
        } else {
            presence_strip(elem, aliases)
        };
        if let Some(base) = pres_base {
            let pr = q_printer_nested(&base, aliases);
            a.push_reg(Reg::Rbx);
            a.push_reg(Reg::R12);
            a.push_reg(Reg::R13);
            a.push_reg(Reg::R14);
            a.call(&pr);
            a.pop_reg(Reg::R14);
            a.pop_reg(Reg::R13);
            a.pop_reg(Reg::R12);
            a.pop_reg(Reg::Rbx);
            a.jmp(&lp_done2);
        }
        let lp_bool = a.label();
        a.b.extend(&[0x48, 0x83, 0xF8, 0x03]); // cmp rax, 3
        a.jcc(4, &lp_bool); // je: forma Bool (T-0028)
        a.b.extend(&[0x48, 0x85, 0xC0]); // test rax, rax
        let lp_int = a.label();
        a.jcc(4, &lp_int); // je: forma entera
        a.push_reg(Reg::Rbx);
        a.push_reg(Reg::R12);
        a.push_reg(Reg::R13);
        a.push_reg(Reg::R14);
        a.call("q_real_f");
        a.pop_reg(Reg::R14);
        a.pop_reg(Reg::R13);
        a.pop_reg(Reg::R12);
        a.pop_reg(Reg::Rbx);
        a.jmp(&lp_done2);
        a.mark(&lp_none);
        a.push_reg(Reg::Rbx);
        a.push_reg(Reg::R12);
        a.push_reg(Reg::R13);
        a.push_reg(Reg::R14);
        a.call("q_none");
        a.pop_reg(Reg::R14);
        a.pop_reg(Reg::R13);
        a.pop_reg(Reg::R12);
        a.pop_reg(Reg::Rbx);
        a.jmp(&lp_done2);
        a.mark(&lp_int);
        a.push_reg(Reg::Rbx);
        a.push_reg(Reg::R12);
        a.push_reg(Reg::R13);
        a.push_reg(Reg::R14);
        a.call("q_int");
        a.pop_reg(Reg::R14);
        a.pop_reg(Reg::R13);
        a.pop_reg(Reg::R12);
        a.pop_reg(Reg::Rbx);
        a.jmp(&lp_done2);
        a.mark(&lp_bool);
        a.push_reg(Reg::Rbx);
        a.push_reg(Reg::R12);
        a.push_reg(Reg::R13);
        a.push_reg(Reg::R14);
        a.call("q_bool");
        a.pop_reg(Reg::R14);
        a.pop_reg(Reg::R13);
        a.pop_reg(Reg::R12);
        a.pop_reg(Reg::Rbx);
        a.mark(&lp_done2);
        a.b.extend(&[0x48, 0x83, 0xC3, 0x10]); // add rbx, 16
    } else {
        a.push_reg(Reg::Rbx);
        a.push_reg(Reg::R12);
        a.push_reg(Reg::R13);
        a.push_reg(Reg::R14);
        a.call(&el);
        a.pop_reg(Reg::R14);
        a.pop_reg(Reg::R13);
        a.pop_reg(Reg::R12);
        a.pop_reg(Reg::Rbx);
        a.b.extend(&[0x48, 0x83, 0xC3, 0x08]); // add rbx, 8
    }
    a.jmp(&lp_loop);
    a.mark(&lp_done);
    a.b.extend(&[0xB1, 0x5D]); // mov cl, ']'
    emit_write_byte(a);
    a.b.extend(&[0x45, 0x85, 0xF6]); // test r14d, r14d
    a.jcc(4, &lp_fin); // je: sin salto (q_)
    a.b.extend(&[0xB1, 0x0A]); // mov cl, '\n'
    emit_write_byte(a);
    a.mark(&lp_fin);
    a.pop_reg(Reg::R14);
    a.pop_reg(Reg::R13);
    a.pop_reg(Reg::R12);
    a.pop_reg(Reg::Rbx);
    a.b.push(0xC3); // ret
}

/// Impresora a medida de una lista literal construida SIN parear
/// (layout del destino): el heap no guarda tags de forma, asi que
/// cada elemento se imprime con la impresora que dicta su forma
/// estatica en el literal (mensajes de guarda: `[0.0]`, no `[0]`).
/// rdi = lista; stride 8; el largo es el del literal por construccion.
fn emit_lit_list_printer(a: &mut Asm, name: &str, elem_printers: &[String]) {
    a.mark(name);
    a.push_reg(Reg::Rbx);
    a.b.extend(&[0x48, 0x89, 0xFB]); // mov rbx, rdi
    a.b.extend(&[0x48, 0x83, 0xC3, 0x08]); // add rbx, 8 (primer elemento)
    a.b.extend(&[0xB1, 0x5B]); // mov cl, '['
    emit_write_byte(a);
    for (i, pr) in elem_printers.iter().enumerate() {
        if i > 0 {
            a.b.extend(&[0xB1, 0x2C]); // mov cl, ','
            emit_write_byte(a);
            a.b.extend(&[0xB1, 0x20]); // mov cl, ' '
            emit_write_byte(a);
        }
        a.b.extend(&[0x48, 0x8B, 0x3B]); // mov rdi, [rbx]
        a.push_reg(Reg::Rbx);
        a.call(pr);
        a.pop_reg(Reg::Rbx);
        a.b.extend(&[0x48, 0x83, 0xC3, 0x08]); // add rbx, 8
    }
    a.b.extend(&[0xB1, 0x5D]); // mov cl, ']'
    emit_write_byte(a);
    a.pop_reg(Reg::Rbx);
    a.b.push(0xC3); // ret
}

/// Registra la impresora a medida para la lista de impresoras por
/// elemento dada (deduplicada por contenido); devuelve su etiqueta.
fn register_lit_list_printer(a: &mut Asm, elem_printers: Vec<String>) -> String {
    if let Some((n, _)) =
        a.lit_printers.iter().find(|(_, ps)| *ps == elem_printers)
    {
        return n.clone();
    }
    let name = format!("q_litlst{}", a.lit_printers.len());
    a.lit_printers.push((name.clone(), elem_printers));
    name
}

/// print de una lista literal: elemento a elemento, cada uno con la
/// impresora de su tipo estatico (los elementos pueden diferir: el
/// interprete despacha por valor y aqui decidimos por elemento).

/// Registra (si falta) el setter de mapas para claves de tipo `kt`:
/// q_mapset_<tag> compara por contenido con la forma de la clave y
/// reemplaza o anade (con crecimiento por duplicado). Devuelve la
/// etiqueta. Claves sin forma estatica: error honesto.
fn register_map_setter(
    a: &mut Asm,
    kt: &Ty,
    vt: &Ty,
    paired_v: bool,
    paired_k: bool,
    e: &Node,
    aliases: &Aliases,
) -> Result<String, StaticError> {
    let sk = key_shape(kt, aliases);
    if matches!(sk, EqShape::Dyn) {
        return Err(unsupported(
            e,
            "map keys without a static shape are not compiled yet",
        ));
    }
    let mut name = format!("q_mapset_{}", list_tag(kt, aliases));
    if paired_v {
        name.push_str("rp");
    }
    if paired_k {
        name.push_str("kp");
    }
    if !a.map_setters.iter().any(|(n, _, _, _, _, _)| *n == name) {
        a.map_setters.push((
            name.clone(),
            kt.clone(),
            vt.clone(),
            paired_v,
            paired_k,
            e as *const Node,
        ));
    }
    Ok(name)
}

impl Asm {

    /// rax entero -> rax con los bits del f64 equivalente (SSE2).
    fn emit_int_to_real(&mut self) {
        self.b.extend(&[0xF2, 0x48, 0x0F, 0x2A, 0xC0]); // cvtsi2sd xmm0, rax
        self.b.extend(&[0x66, 0x48, 0x0F, 0x7E, 0xC0]); // movq rax, xmm0
    }

    /// Sigue la cadena de reenvio de un mapa en `reg`: al realojar,
    /// el mapa viejo apunta en [0] al nuevo y el vigente se apunta a
    /// si mismo. Deja `reg` = mapa vigente (scratch: rax o rdx).
    fn emit_resolve_map(&mut self, reg: Reg) {
        let scratch = if reg == Reg::Rax { Reg::Rdx } else { Reg::Rax };
        let loop_l = self.label();
        let done_l = self.label();
        self.mark(&loop_l);
        self.load_mem(scratch, reg, 0); // scratch = [reg] = siguiente
        self.cmp_rr(reg, scratch); // cmp reg, scratch
        self.jcc(4, &done_l); // je: se apunta a si mismo
        self.mov_rr(reg, scratch);
        self.jmp(&loop_l);
        self.mark(&done_l);
    }

    /// Busca la clave de `rcx` en el mapa de `rax`: sale rax = valor o
    /// 0 si la clave falta (none). Estado en pila: [i][n][clave][mapa].
    fn emit_map_get(
        &mut self,
        e: &Node,
        kt: &Ty,
        paired_v: bool,
        aliases: &Aliases,
        track_present: bool,
    ) -> Result<(), StaticError> {
        let sk = key_shape(kt, aliases);
        if matches!(sk, EqShape::Dyn) {
            return Err(unsupported(
                e,
                "map keys without a static shape are not compiled yet",
            ));
        }
        let stride = map_stride(paired_v, map_key_paired(kt, aliases));
        let loop_l = self.label();
        let found_l = self.label();
        let miss_l = self.label();
        let done_l = self.label();
        self.emit_resolve_map(Reg::Rax); // rax = mapa vigente
        self.b.extend(&[0x41, 0x50]); // push r8 = tag de la clave buscada
        self.push_rax(); // mapa
        self.push_reg(Reg::Rcx); // clave: [clave][mapa]
        self.load_mem(Reg::Rax, Reg::Rsp, 8); // mapa
        self.load_mem(Reg::Rax, Reg::Rax, 16); // n
        self.push_rax(); // n: [n][clave][mapa]
        self.mov_rax_imm32(0);
        self.push_rax(); // i=0: [i][n][clave][mapa]
        self.mark(&loop_l);
        self.load_mem(Reg::Rax, Reg::Rsp, 0); // i
        self.b.extend(&[0x48, 0x3B, 0x44, 0x24, 0x08]); // cmp rax, [rsp+8] = n
        self.jcc(3, &miss_l); // jae: clave ausente
        // clave_i = [mapa + 24 + paso*i] en rax; rcx = clave buscada
        self.load_mem(Reg::Rax, Reg::Rsp, 0); // i
        emit_stride_i(self, Reg::Rax, Reg::Rcx, stride); // rax = paso*i
        self.load_mem(Reg::Rcx, Reg::Rsp, 24); // mapa
        self.b.extend(&[0x48, 0x01, 0xC8]); // add rax, rcx
        self.b.extend(&[0x48, 0x83, 0xC0, 0x18]); // add rax, 24
        if matches!(sk, EqShape::Pres(_))
            && map_key_paired(kt, aliases)
        {
            // r8 = ktag de la entrada (rax = direccion de entrada)
            self.load_mem(
                Reg::R8,
                Reg::Rax,
                if paired_v { 24 } else { 16 },
            );
        }
        self.b.extend(&[0x48, 0x8B, 0x00]); // mov rax, [rax] = clave_i
        self.load_mem(Reg::Rcx, Reg::Rsp, 16); // clave
        if matches!(sk, EqShape::Pres(_)) {
            self.load_mem(Reg::R9, Reg::Rsp, 32); // r9 = tag buscado
        }
        self.emit_eq_shape(e, &sk, &sk, false)?;
        self.test_rax();
        self.jcc(5, &found_l); // jne: encontrada
        self.b.extend(&[0x48, 0xFF, 0x04, 0x24]); // inc qword [rsp]
        self.jmp(&loop_l);
        self.mark(&found_l);
        // rax = [mapa + 32 + paso*i]
        self.load_mem(Reg::Rax, Reg::Rsp, 0); // i
        emit_stride_i(self, Reg::Rax, Reg::Rcx, stride); // rax = paso*i
        self.load_mem(Reg::Rcx, Reg::Rsp, 24); // mapa
        self.b.extend(&[0x48, 0x01, 0xC8]); // add rax, rcx
        self.b.extend(&[0x48, 0x83, 0xC0, 0x20]); // add rax, 32
        if paired_v {
            // tag de forma del valor en [rax+8]: rcx (o r8 si rcx
            // lleva la presencia para el consumidor directo)
            if track_present {
                self.b.extend(&[0x4C, 0x8B, 0x40, 0x08]); // mov r8,[rax+8]
            } else {
                self.b.extend(&[0x48, 0x8B, 0x48, 0x08]); // mov rcx,[rax+8]
            }
        } else if !track_present {
            // presente sin tag guardado: rcx = 0 (convencion de
            // presencia: 2 = ausente, el resto presente)
            self.b.extend(&[0x31, 0xC9]); // xor ecx, ecx
        }
        self.b.extend(&[0x48, 0x8B, 0x00]); // mov rax, [rax] = valor
        if track_present {
            // T-0027: la presencia viaja en rcx para el consumidor
            // directo (print(m[k])); el centinela 0 solo no distingue
            // "valor 0 presente" de "clave ausente"
            self.b.extend(&[0xB9, 0x01, 0x00, 0x00, 0x00]); // mov ecx, 1
        }
        self.jmp(&done_l);
        self.mark(&miss_l);
        self.b.extend(&[0x31, 0xC0]); // xor eax, eax = none
        if track_present {
            self.b.extend(&[0xB9, 0x00, 0x00, 0x00, 0x00]); // mov ecx, 0 (presencia)
            if paired_v {
                self.b.extend(&[0x41, 0xB8, 0x02, 0x00, 0x00, 0x00]); // mov r8d, 2 (ausente)
            }
        } else {
            // ausente: tag 2 (presencia) tambien sin valor pareado
            self.b.extend(&[0xB9, 0x02, 0x00, 0x00, 0x00]); // mov ecx, 2
        }
        self.mark(&done_l);
        self.b.extend(&[0x48, 0x83, 0xC4, 0x28]); // add rsp, 40 (con tag buscado)
        Ok(())
    }

    /// Envuelve register_map_setter como metodo (uso en emit).
    fn register_map_setter(
        &mut self,
        kt: &Ty,
        vt: &Ty,
        paired_v: bool,
        paired_k: bool,
        e: &Node,
        aliases: &Aliases,
    ) -> Result<String, StaticError> {
        register_map_setter(self, kt, vt, paired_v, paired_k, e, aliases)
    }
}

/// q_map_<ktag>_<vtag>: rdi = mapa **** [next][cap][n][k0][v0]...;
/// imprime `["a": 1, "b": 2]` con los impresores anidados de clave y
/// valor (Text entrecomillado, espejo de render del espec).

/// q_opt_<tag>: rdi = valor de `T or none`; el centinela 0 imprime
/// `none` y cualquier otro valor va a la impresora de T.
fn emit_opt_printer(a: &mut Asm, name: &str, t: &Ty, aliases: &Aliases) {
    let no_none = a.label();
    a.mark(name);
    a.b.extend(&[0x48, 0x85, 0xFF]); // test rdi, rdi
    a.jcc(5, &no_none); // jne: hay valor
    a.call("q_none");
    a.b.push(0xC3); // ret
    a.mark(&no_none);
    let pr = q_printer_for(t, aliases);
    a.jmp(&pr); // cola: la impresora de T retorna al llamante
}

fn emit_map_printer(a: &mut Asm, name: &str, kt: &Ty, vt: &Ty, aliases: &Aliases) {
    // valor Real exacto: entradas pareadas (clave, payload, tag);
    let paired_v = elem_paired(vt, aliases);
    let paired_k = map_key_paired(kt, aliases);
    let stride = map_stride(paired_v, paired_k);
    a.mark(name);
    a.emit_resolve_map(Reg::Rdi); // rdi = mapa vigente
    a.b.push(0x53); // push rbx
    a.b.push(0x41); a.b.push(0x54); // push r12
    a.b.push(0x41); a.b.push(0x55); // push r13
    a.b.extend(&[0x48, 0x83, 0xEC, 0x08]); // sub rsp, 8 (alineacion)
    a.b.extend(&[0x48, 0x89, 0xFB]); // mov rbx, rdi = mapa
    a.b.extend(&[0x4C, 0x8B, 0x67, 0x10]); // mov r12, [rdi+16] = n
    a.b.extend(&[0x4D, 0x31, 0xED]); // xor r13, r13 = i
    a.b.extend(&[0xB1, 0x5B]); // mov cl, '['
    emit_write_byte(a);
    let loop_l = a.label();
    let fin_l = a.label();
    let sin_sep = a.label();
    a.mark(&loop_l);
    a.b.extend(&[0x49, 0x83, 0xFC, 0x00]); // cmp r12, 0
    a.jcc(4, &fin_l); // je
    a.b.extend(&[0x4D, 0x83, 0xFD, 0x00]); // cmp r13, 0
    a.jcc(4, &sin_sep); // je: sin separador en el primero
    a.b.extend(&[0xB1, 0x2C]); // mov cl, ','
    emit_write_byte(a);
    a.b.extend(&[0xB1, 0x20]); // mov cl, ' '
    emit_write_byte(a);
    a.mark(&sin_sep);
    // rdi = [rbx + 24 + 16*i] (clave)
    a.b.extend(&[0x4C, 0x89, 0xE8]); // mov rax, r13
    emit_stride_i(a, Reg::Rax, Reg::Rcx, stride);
    a.b.extend(&[0x48, 0x01, 0xD8]); // add rax, rbx
    a.b.extend(&[0x48, 0x83, 0xC0, 0x18]); // add rax, 24
    if paired_k {
        // tag de la clave: [rax+16|24] (rax = slot de la clave)
        a.b.extend(&[0x48, 0x8B, 0x48, if paired_v { 0x18 } else { 0x10 }]); // mov rcx, [rax+N] = tag clave
        a.b.extend(&[0x48, 0x8B, 0x38]); // mov rdi, [rax]
        let lk_fin = a.label();
        if let Some(base) = presence_key_base(kt, aliases) {
            // clave de presencia: tag 2 -> none; presente por la
            // base (forma si la base es numerica con Real)
            let lk_none = a.label();
            a.b.extend(&[0x48, 0x83, 0xF9, 0x02]); // cmp rcx, 2
            a.jcc(4, &lk_none); // je: ausente
            if is_exact_real(&base, aliases)
                || numeric_union_real(&base, aliases)
            {
                a.b.extend(&[0x48, 0x85, 0xC9]); // test rcx, rcx
                let lk_int = a.label();
                a.jcc(4, &lk_int); // je: forma entera
                a.call("q_real_f");
                a.jmp(&lk_fin);
                a.mark(&lk_int);
                a.call("q_int");
                a.jmp(&lk_fin);
            } else {
                let pk = q_printer_nested(&base, aliases);
                a.call(&pk);
                a.jmp(&lk_fin);
            }
            a.mark(&lk_none);
            a.call("q_none");
            a.jmp(&lk_fin);
        } else {
            a.b.extend(&[0x48, 0x85, 0xC9]); // test rcx, rcx
            let lk_int = a.label();
            a.jcc(4, &lk_int); // je: forma entera
            a.call("q_real_f");
            a.jmp(&lk_fin);
            a.mark(&lk_int);
            a.call("q_int");
            a.jmp(&lk_fin);
        }
        a.mark(&lk_fin);
    } else {
        a.b.extend(&[0x48, 0x8B, 0x38]); // mov rdi, [rax]
        let pk = q_printer_nested(kt, aliases);
        a.call(&pk);
    }
    a.b.extend(&[0xB1, 0x3A]); // mov cl, ':'
    emit_write_byte(a);
    a.b.extend(&[0xB1, 0x20]); // mov cl, ' '
    emit_write_byte(a);
    // rdi = [rbx + 32 + 16*i] (valor)
    a.b.extend(&[0x4C, 0x89, 0xE8]); // mov rax, r13
    emit_stride_i(a, Reg::Rax, Reg::Rcx, stride);
    a.b.extend(&[0x48, 0x01, 0xD8]); // add rax, rbx
    a.b.extend(&[0x48, 0x83, 0xC0, 0x20]); // add rax, 32
    if paired_v {
        // tag en [rax+8]: 2 ausente -> q_none; presente: forma o
        // la base de la union de presencia
        a.b.extend(&[0x48, 0x8B, 0x48, 0x08]); // mov rcx, [rax+8] = tag
        a.b.extend(&[0x48, 0x8B, 0x38]); // mov rdi, [rax] = payload
        let lp_none = a.label();
        let lp_fin = a.label();
        a.b.extend(&[0x48, 0x83, 0xF9, 0x02]); // cmp rcx, 2
        a.jcc(4, &lp_none); // je: ausente
        if let Some(base) =
            presence_strip(vt, aliases).filter(|_| !bool_scalar_mix(vt, aliases))
        {
            let pr = q_printer_nested(&base, aliases);
            a.call(&pr);
            a.jmp(&lp_fin);
        }
        let lp_bool = a.label();
        a.b.extend(&[0x48, 0x83, 0xF9, 0x03]); // cmp rcx, 3
        a.jcc(4, &lp_bool); // je: forma Bool (T-0028)
        a.b.extend(&[0x48, 0x85, 0xC9]); // test rcx, rcx
        let lp_int = a.label();
        a.jcc(4, &lp_int); // je: forma entera
        a.call("q_real_f");
        a.jmp(&lp_fin);
        a.mark(&lp_none);
        a.call("q_none");
        a.jmp(&lp_fin);
        a.mark(&lp_bool);
        a.call("q_bool");
        a.jmp(&lp_fin);
        a.mark(&lp_int);
        a.call("q_int");
        a.mark(&lp_fin);
    } else {
        a.b.extend(&[0x48, 0x8B, 0x38]); // mov rdi, [rax]
        let pv = q_printer_nested(vt, aliases);
        a.call(&pv);
    }
    a.b.extend(&[0x49, 0xFF, 0xC5]); // inc r13
    a.b.extend(&[0x49, 0xFF, 0xCC]); // dec r12
    a.jmp(&loop_l);
    a.mark(&fin_l);
    a.b.extend(&[0xB1, 0x5D]); // mov cl, ']'
    emit_write_byte(a);
    a.b.extend(&[0x48, 0x83, 0xC4, 0x08]); // add rsp, 8
    a.b.push(0x41); a.b.push(0x5D); // pop r13
    a.b.push(0x41); a.b.push(0x5C); // pop r12
    a.b.push(0x5B); // pop rbx
    a.b.push(0xC3); // ret
}

/// q_mapset_<ktag>: rdi = mapa, rsi = clave, rdx = valor; rax = mapa
/// vigente. Si la clave existe reemplaza el valor; si no, anade
/// (crece por duplicado). Al realojar deja el reenvio en el viejo
/// ([0] = nuevo) para que cualquier puntero guardado siga vigente.
/// El estado vive en slots de pila: [rsp]=mapa [rsp+8]=clave
/// [rsp+16]=valor [rsp+24]=n [rsp+32]=i (luego: capacidad nueva).
fn emit_map_setter(
    a: &mut Asm,
    name: &str,
    kt: &Ty,
    vt: &Ty,
    paired_v: bool,
    paired_k: bool,
    e: &Node,
    aliases: &Aliases,
) {
    // Entrada pareada (valor Real exacto): (clave, payload, tag),
    // paso 24; el tag llega en rcx. Con clave pareada la entrada
    // lleva ademas el tag de la clave al final (paso 32) y llega
    // en r8. Pila (48 B, 56 con clave pareada): [rsp]=mapa
    // [rsp+8]=clave [rsp+16]=valor [rsp+24]=tag [rsp+32]=n
    // [rsp+40]=i (luego: capacidad nueva) [rsp+48]=tag_clave.
    let stride = map_stride(paired_v, paired_k);
    let frame_sz: u8 = if paired_k { 56 } else { 48 };
    let sk = key_shape(kt, aliases);
    let loop_l = a.label();
    let found_l = a.label();
    let grow_l = a.label();
    let append_l = a.label();
    let realloc_l = a.label();
    let nc_ok = a.label();
    let set1_l = a.label();
    let done_l = a.label();
    a.mark(name);
    a.emit_resolve_map(Reg::Rdi); // rdi = mapa vigente
    a.b.extend(&[0x48, 0x83, 0xEC, frame_sz]); // sub rsp, 48|56
    a.b.extend(&[0x48, 0x89, 0x3C, 0x24]); // mov [rsp], rdi
    a.b.extend(&[0x48, 0x89, 0x74, 0x24, 0x08]); // mov [rsp+8], rsi
    a.b.extend(&[0x48, 0x89, 0x54, 0x24, 0x10]); // mov [rsp+16], rdx
    if paired_v {
        a.b.extend(&[0x48, 0x89, 0x4C, 0x24, 0x18]); // mov [rsp+24], rcx = tag
    }
    if paired_k {
        a.b.extend(&[0x4C, 0x89, 0x44, 0x24, 0x30]); // mov [rsp+48], r8 = tag clave
    }
    a.b.extend(&[0x48, 0x8B, 0x04, 0x24]); // mov rax, [rsp] = mapa
    a.b.extend(&[0x48, 0x8B, 0x40, 0x10]); // mov rax, [rax+16] = n
    a.b.extend(&[0x48, 0x89, 0x44, 0x24, 0x20]); // mov [rsp+32], rax = n
    a.b.extend(&[0x48, 0x31, 0xC0]); // xor eax, eax
    a.b.extend(&[0x48, 0x89, 0x44, 0x24, 0x28]); // mov [rsp+40], rax = i=0
    a.mark(&loop_l);
    a.b.extend(&[0x48, 0x8B, 0x44, 0x24, 0x28]); // mov rax, [rsp+40] = i
    a.b.extend(&[0x48, 0x3B, 0x44, 0x24, 0x20]); // cmp rax, [rsp+32] = n
    a.jcc(3, &grow_l); // jae
    // rax = [mapa + 24 + paso*i] (clave existente)
    a.b.extend(&[0x48, 0x8B, 0x44, 0x24, 0x28]); // mov rax, [rsp+40]
    emit_stride_i(a, Reg::Rax, Reg::Rcx, stride);
    a.b.extend(&[0x48, 0x8B, 0x4C, 0x24, 0x00]); // mov rcx, [rsp] = mapa
    a.b.extend(&[0x48, 0x01, 0xC8]); // add rax, rcx
    a.b.extend(&[0x48, 0x83, 0xC0, 0x18]); // add rax, 24
    if matches!(sk, EqShape::Pres(_)) && paired_k {
        // r8 = ktag de la entrada (rax = direccion de entrada)
        a.load_mem(Reg::R8, Reg::Rax, if paired_v { 24 } else { 16 });
    }
    a.b.extend(&[0x48, 0x8B, 0x00]); // mov rax, [rax] = clave_i
    a.b.extend(&[0x48, 0x8B, 0x4C, 0x24, 0x08]); // mov rcx, [rsp+8] = clave
    if matches!(sk, EqShape::Pres(_)) && paired_k {
        a.load_mem(Reg::R9, Reg::Rsp, 48); // r9 = ktag nuevo
    }
    let _ = a.emit_eq_shape(e, &sk, &sk, false);
    a.b.extend(&[0x48, 0x85, 0xC0]); // test rax, rax
    a.jcc(5, &found_l); // jne
    a.b.extend(&[0x48, 0xFF, 0x44, 0x24, 0x28]); // inc qword [rsp+40]
    a.jmp(&loop_l);
    a.mark(&found_l);
    // [mapa + 32 + paso*i] = valor (, [..+40] = tag)
    a.b.extend(&[0x48, 0x8B, 0x44, 0x24, 0x28]); // mov rax, [rsp+40]
    emit_stride_i(a, Reg::Rax, Reg::Rcx, stride);
    a.b.extend(&[0x48, 0x8B, 0x4C, 0x24, 0x00]); // mov rcx, [rsp]
    a.b.extend(&[0x48, 0x01, 0xC8]); // add rax, rcx
    a.b.extend(&[0x48, 0x83, 0xC0, 0x20]); // add rax, 32
    a.b.extend(&[0x48, 0x8B, 0x4C, 0x24, 0x10]); // mov rcx, [rsp+16] = valor
    a.b.extend(&[0x48, 0x89, 0x08]); // mov [rax], rcx
    if paired_v {
        a.b.extend(&[0x48, 0x8B, 0x4C, 0x24, 0x18]); // mov rcx, [rsp+24] = tag
        a.b.extend(&[0x48, 0x89, 0x48, 0x08]); // mov [rax+8], rcx
    }
    a.b.extend(&[0x48, 0x8B, 0x04, 0x24]); // mov rax, [rsp] = mapa
    a.jmp(&done_l);
    a.mark(&grow_l);
    // capacidad = [mapa+8]; si capacidad > n, cabe
    a.b.extend(&[0x48, 0x8B, 0x04, 0x24]); // mov rax, [rsp] = mapa
    a.b.extend(&[0x48, 0x8B, 0x48, 0x08]); // mov rcx, [rax+8] = cap
    a.b.extend(&[0x48, 0x3B, 0x4C, 0x24, 0x20]); // cmp rcx, [rsp+32] = n
    a.jcc(5, &append_l); // jne: cap > n cabe (append)
    a.jmp(&realloc_l);
    a.mark(&append_l);
    // dir = mapa + paso*n; [dir+24] = clave; [dir+32] = valor; n++
    a.b.extend(&[0x48, 0x8B, 0x44, 0x24, 0x20]); // mov rax, [rsp+32] = n
    emit_stride_i(a, Reg::Rax, Reg::Rcx, stride);
    a.b.extend(&[0x48, 0x8B, 0x4C, 0x24, 0x00]); // mov rcx, [rsp]
    a.b.extend(&[0x48, 0x01, 0xC8]); // add rax, rcx
    a.b.extend(&[0x48, 0x8B, 0x4C, 0x24, 0x08]); // mov rcx, [rsp+8] = clave
    a.b.extend(&[0x48, 0x89, 0x48, 0x18]); // mov [rax+24], rcx
    a.b.extend(&[0x48, 0x8B, 0x4C, 0x24, 0x10]); // mov rcx, [rsp+16] = valor
    a.b.extend(&[0x48, 0x89, 0x48, 0x20]); // mov [rax+32], rcx
    if paired_v {
        a.b.extend(&[0x48, 0x8B, 0x4C, 0x24, 0x18]); // mov rcx, [rsp+24] = tag
        a.b.extend(&[0x48, 0x89, 0x48, 0x28]); // mov [rax+40], rcx
    }
    if paired_k {
        a.b.extend(&[0x48, 0x8B, 0x4C, 0x24, 0x30]); // mov rcx, [rsp+48] = tag clave
        a.b.extend(&[0x48, 0x89, 0x48, if paired_v { 0x30 } else { 0x28 }]); // mov [rax+40|48], rcx
    }
    a.b.extend(&[0x48, 0xFF, 0x44, 0x24, 0x20]); // inc qword [rsp+32]
    a.b.extend(&[0x48, 0x8B, 0x44, 0x24, 0x20]); // mov rax, [rsp+32] = n+1
    a.b.extend(&[0x48, 0x8B, 0x4C, 0x24, 0x00]); // mov rcx, [rsp] = mapa
    a.b.extend(&[0x48, 0x89, 0x41, 0x10]); // mov [rcx+16], rax
    a.b.extend(&[0x48, 0x89, 0xC8]); // mov rax, rcx = mapa
    a.jmp(&done_l);
    a.mark(&realloc_l);
    // newcap = max(1, 2*cap) -> [rsp+40]
    a.b.extend(&[0x48, 0x8B, 0x04, 0x24]); // mov rax, [rsp] = mapa
    a.b.extend(&[0x48, 0x8B, 0x48, 0x08]); // mov rcx, [rax+8] = cap
    a.b.extend(&[0x48, 0x01, 0xC9]); // add rcx, rcx
    a.b.extend(&[0x48, 0x83, 0xF9, 0x01]); // cmp rcx, 1
    a.jcc(3, &nc_ok); // jae
    a.jmp(&set1_l);
    a.mark(&set1_l);
    a.b.extend(&[0xB9, 0x01, 0x00, 0x00, 0x00]); // mov ecx, 1
    a.mark(&nc_ok);
    a.b.extend(&[0x48, 0x89, 0x4C, 0x24, 0x28]); // mov [rsp+40], rcx = newcap
    // bytes = 24 + paso*newcap -> rdx; alloc dinamico (rax = ndst)
    a.b.extend(&[0x48, 0x89, 0xCA]); // mov rdx, rcx
    emit_stride_i(a, Reg::Rdx, Reg::Rax, stride);
    a.b.extend(&[0x48, 0x83, 0xC2, 0x20]); // add rdx, 32 (clase + cabecera)
    a.b.extend(&[0x48, 0xB9]); // movabs rcx, HEAP_PTR
    a.b.extend(&HEAP_PTR_ADDR.to_le_bytes());
    a.b.extend(&[0x4C, 0x8B, 0x01]); // mov r8, [rcx]
    a.b.extend(&[0x4D, 0x89, 0xC1]); // mov r9, r8
    a.b.extend(&[0x49, 0x01, 0xD1]); // add r9, rdx
    a.b.extend(&[0x4C, 0x89, 0x09]); // mov [rcx], r9
    a.b.extend(&[0x4C, 0x89, 0xC0]); // mov rax, r8 = ndst
    a.b.extend(&[0x48, 0x83, 0xC0, 0x08]); // add rax, 8 (tras la clase)
    // clase Map con la forma del setter (5 | id<<8). Ojo: `e`
    // puede ser un temporal ya liberado (IndexAssign), por eso
    // el tipo valor viaja explicito desde el registro.
    let _ = e;
    let sid = a.map_shape_id(kt, vt, paired_k, paired_v, aliases);
    let cw5: i32 = 5 | ((sid as i32) << 8);
    a.b.extend(&[0x48, 0xC7, 0x40, 0xF8]);
    a.b.extend(&cw5.to_le_bytes());

    // [rax] = rax (vigente); [rax+8] = newcap; [rax+16] = n
    a.b.extend(&[0x48, 0x89, 0xC1]); // mov rcx, rax
    a.b.extend(&[0x48, 0x89, 0x08]); // mov [rax], rcx
    a.b.extend(&[0x48, 0x8B, 0x4C, 0x24, 0x28]); // mov rcx, [rsp+40]
    a.b.extend(&[0x48, 0x89, 0x48, 0x08]); // mov [rax+8], rcx
    a.b.extend(&[0x48, 0x8B, 0x4C, 0x24, 0x20]); // mov rcx, [rsp+32] = n
    a.b.extend(&[0x48, 0x89, 0x48, 0x10]); // mov [rax+16], rcx
    // copiar pares: rep movsb (rdi=ndst+24, rsi=mapa+24, rcx=paso*n)
    a.b.extend(&[0x48, 0x8D, 0x78, 0x18]); // lea rdi, [rax+24]
    a.b.extend(&[0x48, 0x8B, 0x74, 0x24, 0x00]); // mov rsi, [rsp] = mapa
    a.b.extend(&[0x48, 0x83, 0xC6, 0x18]); // add rsi, 24
    a.b.extend(&[0x48, 0x8B, 0x4C, 0x24, 0x20]); // mov rcx, [rsp+32] = n
    emit_stride_i(a, Reg::Rcx, Reg::Rdx, stride);
    a.b.extend(&[0xF3, 0xA4]); // rep movsb
    // append en ndst: rcx = ndst + paso*n; pares en +24/+32 (+40 tag)
    a.b.extend(&[0x48, 0x8B, 0x4C, 0x24, 0x20]); // mov rcx, [rsp+32] = n
    emit_stride_i(a, Reg::Rcx, Reg::Rdx, stride);
    a.b.extend(&[0x48, 0x01, 0xC1]); // add rcx, rax (ndst)
    a.b.extend(&[0x48, 0x8B, 0x54, 0x24, 0x08]); // mov rdx, [rsp+8] = clave
    a.b.extend(&[0x48, 0x89, 0x51, 0x18]); // mov [rcx+24], rdx
    a.b.extend(&[0x48, 0x8B, 0x54, 0x24, 0x10]); // mov rdx, [rsp+16] = valor
    a.b.extend(&[0x48, 0x89, 0x51, 0x20]); // mov [rcx+32], rdx
    if paired_v {
        a.b.extend(&[0x48, 0x8B, 0x54, 0x24, 0x18]); // mov rdx, [rsp+24] = tag
        a.b.extend(&[0x48, 0x89, 0x51, 0x28]); // mov [rcx+40], rdx
    }
    if paired_k {
        a.b.extend(&[0x48, 0x8B, 0x54, 0x24, 0x30]); // mov rdx, [rsp+48] = tag clave
        a.b.extend(&[0x48, 0x89, 0x51, if paired_v { 0x30 } else { 0x28 }]); // mov [rcx+40|48], rdx
    }
    // n++ -> [rax+16] (rax sigue siendo ndst)
    a.b.extend(&[0x48, 0xFF, 0x44, 0x24, 0x20]); // inc qword [rsp+32]
    a.b.extend(&[0x48, 0x8B, 0x4C, 0x24, 0x20]); // mov rcx, [rsp+32]
    a.b.extend(&[0x48, 0x89, 0x48, 0x10]); // mov [rax+16], rcx
    // reenvio: viejo[0] = ndst (rax)
    a.b.extend(&[0x48, 0x8B, 0x4C, 0x24, 0x00]); // mov rcx, [rsp] = mapa viejo
    a.b.extend(&[0x48, 0x89, 0x01]); // mov [rcx], rax
    a.mark(&done_l);
    a.b.extend(&[0x48, 0x83, 0xC4, frame_sz]); // add rsp, 48|56
    a.b.push(0xC3); // ret
}

fn emit_print_literal(
    a: &mut Asm,
    node: &Node,
    frame: &Frame,
    ctx: &mut Ctx,
    aliases: &Aliases,
) -> Result<(), StaticError> {
    let elems = match &node.kind {
        Kind::List { elems } => elems,
        _ => unreachable!(),
    };
    a.b.extend(&[0xB1, 0x5B]); // mov cl, '['
    emit_write_byte(a);
    for (i, el) in elems.iter().enumerate() {
        if i > 0 {
            a.b.extend(&[0xB1, 0x2C]); // mov cl, ','
            emit_write_byte(a);
            a.b.extend(&[0xB1, 0x20]); // mov cl, ' '
            emit_write_byte(a);
        }
        if matches!(el.kind, Kind::List { .. }) {
            emit_print_literal(a, el, frame, ctx, aliases)?;
        } else {
            a.emit(el, frame, ctx, aliases)?;
            a.pop_rax();
            a.b.extend(&[0x48, 0x89, 0xC7]); // mov rdi, rax
            register_print_ty(a, &eff_ty(el, frame, aliases), aliases);
            if let Some(ptr_ty) =
                mixed_real_ptr(&eff_ty(el, frame, aliases), aliases)
            {
                if tagged_real(el, frame, aliases).is_some()
                    || rcx_tagged(el, frame, aliases)
                    || matches!(
                        form_of(el, frame),
                        NumForm::Int | NumForm::Float
                    )
                {
                    a.emit_print_mixed_real(el, frame, &ptr_ty, aliases);
                } else {
                    let pr =
                        q_printer_nested(&eff_ty(el, frame, aliases), aliases);
                    a.call(&pr);
                }
            } else if let Some(toff) = tagged_real(el, frame, aliases) {
                let int_l = a.label();
                let done_l = a.label();
                let none_l = a.label();
                a.load_rbp(toff, Reg::Rcx);
                a.b.extend(&[0x48, 0x83, 0xF9, 0x02]); // cmp rcx, 2 = ausente
                a.jcc(4, &none_l);
                if let Some(base) = presence_strip(&eff_ty(el, frame, aliases), aliases) {
                    let pr = q_printer_for(&base, aliases);
                    a.call(&pr);
                    a.jmp(&done_l);
                }
                a.b.extend(&[0x48, 0x85, 0xC9]); // test rcx, rcx
                a.jcc(4, &int_l); // je: forma entera (tag)
                a.call("q_real_f");
                a.jmp(&done_l);
                a.mark(&none_l);
                a.call("q_none");
                a.jmp(&done_l);
                a.mark(&int_l);
                a.call("q_int");
                a.mark(&done_l);
            } else {
            let pr = if is_real_ty(&el.ty(), aliases) {
                match form_of(el, frame) {
                    NumForm::Float => "q_real_f".to_string(),
                    NumForm::Int => "q_int".to_string(),
                    NumForm::Unknown => {
                        if !may_intform(el, aliases) {
                            "q_real_f".to_string()
                        } else {
                            q_printer_nested(&el.ty(), aliases)
                        }
                    }
                }
            } else {
                q_printer_nested(&el.ty(), aliases)
            };
            a.call(&pr);
            }
        }
    }
    a.b.extend(&[0xB1, 0x5D]); // mov cl, ']'
    emit_write_byte(a);
    Ok(())
}

/// Cuerpo de un impresor de structs: escribe `Nombre(f: v, ...)`
/// en stdout, espejo de render(spec). La etiqueta la pone el
/// despachante de grupo (o `p_st_N` si el grupo tiene un nombre).
fn emit_struct_printer(
    a: &mut Asm,
    label: &str,
    name: &str,
    fts: &[(String, Ty)],
    aliases: &Aliases,
) {
    a.mark(label);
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
    let (layout, _) = struct_layout(fts, aliases);
    for (i, (fname, ft)) in fts.iter().enumerate() {
        if i > 0 {
            let sep = a.str_blob(b", ".to_vec());
            a.movabs_rax_label(&sep);
            a.b.extend(&[0x48, 0x89, 0xC6]);
            a.mov_edx(2);
            a.mov_edi(1);
            a.mov_eax(1);
            a.syscall();
        }
        let lab = format!("{fname}: ");
        let lb = a.str_blob(lab.clone().into_bytes());
        a.movabs_rax_label(&lb);
        a.b.extend(&[0x48, 0x89, 0xC6]);
        a.mov_edx(lab.len() as i32);
        a.mov_edi(1);
        a.mov_eax(1);
        a.syscall();
        let (off, paired) = layout[i];
        a.load_mem(Reg::Rdi, Reg::R12, off); // payload del campo
        if paired {
            // tag en [r12+off+8]: 2 ausente -> q_none; presente:
            // forma o la base de la union de presencia
            a.load_mem(Reg::R8, Reg::R12, off + 8);
            let int_l = a.label();
            let fin_l = a.label();
            let none_l = a.label();
            a.b.extend(&[0x49, 0x83, 0xF8, 0x02]); // cmp r8, 2
            a.jcc(4, &none_l); // je: ausente
            if let Some(base) = presence_strip(ft, aliases)
                .filter(|_| !bool_scalar_mix(ft, aliases))
            {
                let pr = q_printer_nested(&base, aliases);
                a.b.push(0x41);
                a.b.push(0x54); // push r12
                a.call(&pr);
                a.b.push(0x41);
                a.b.push(0x5C); // pop r12
                a.jmp(&fin_l);
            }
            let bool_l = a.label();
            a.b.extend(&[0x49, 0x83, 0xF8, 0x03]); // cmp r8, 3
            a.jcc(4, &bool_l); // je: forma Bool (T-0028)
            a.b.extend(&[0x4D, 0x85, 0xC0]); // test r8, r8
            a.jcc(4, &int_l); // je: forma entera
            a.b.push(0x41);
            a.b.push(0x54); // push r12
            a.call("q_real_f");
            a.b.push(0x41);
            a.b.push(0x5C); // pop r12
            a.jmp(&fin_l);
            a.mark(&none_l);
            a.b.push(0x41);
            a.b.push(0x54); // push r12
            a.call("q_none");
            a.b.push(0x41);
            a.b.push(0x5C); // pop r12
            a.jmp(&fin_l);
            a.mark(&int_l);
            a.b.push(0x41);
            a.b.push(0x54); // push r12
            a.call("q_int");
            a.b.push(0x41);
            a.b.push(0x5C); // pop r12
            a.jmp(&fin_l);
            a.mark(&bool_l);
            a.b.push(0x41);
            a.b.push(0x54); // push r12
            a.call("q_bool");
            a.b.push(0x41);
            a.b.push(0x5C); // pop r12
            a.mark(&fin_l);
        } else {
            a.call(&q_printer_nested(ft, aliases));
        }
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

// ------------------------------------------------------------------ emit

pub fn compile(
    checked: &tino_check::check::Checked,
    path: &str,
    src: &str,
) -> Result<Vec<u8>, StaticError> {
    let aliases = &checked.aliases;
    let atom_ids = &checked.atom_ids;
    let mut a = Asm::new();
    a.path = path.to_string();
    a.src = src.to_string();
    for (k, v) in atom_ids {
        a.atom_map.insert(k.clone(), *v as i32);
    }
    // ---- pre-paso: enlace de slots/capturas ----
    let mut fn_frames: HashMap<String, Frame> = HashMap::new();
    let mut top_exprs: Vec<&Node> = Vec::new();
    let mut defs: Vec<(&String, &Vec<tino_syntax::parser::Param>, &Vec<Node>)> =
        Vec::new();
    for item in &checked.items {
        match item {
            tino_syntax::parser::Item::Fundef { name, params, body, .. } => {
                defs.push((name, params, body));
            }
            tino_syntax::parser::Item::Expr(e) => top_exprs.push(e),
            _ => {}
        }
    }
    // Resumenes de forma de retorno por funcion (T-0026): punto fijo
    // sobre los cuerpos ya enlazados; lo no resumido es Unknown.
    FN_FORMS.with(|f| f.borrow_mut().clear());
    for _ in 0..16 {
        let mut changed = false;
        for (name, params, body) in &defs {
            let fr = bind_body(params, body, aliases);
            let rf = return_form(body, &fr);
            let prev =
                FN_FORMS.with(|f| f.borrow_mut().insert((*name).clone(), rf));
            if prev != Some(rf) {
                changed = true;
            }
            fn_frames.insert((*name).clone(), fr);
        }
        if !changed {
            break;
        }
    }
    let mut top_seed: HashMap<i32, NumForm> = HashMap::new();
    let mut top_frame = {
        let mut b = Binder::new(top_seed.clone(), aliases.clone());
        for e in &top_exprs {
            bind_expr(e, &mut b);
        }
        b.finish(0)
    };
    for _ in 0..15 {
        if top_frame.forms == top_seed {
            break;
        }
        top_seed = top_frame.forms.clone();
        let mut b = Binder::new(top_seed.clone(), aliases.clone());
        for e in &top_exprs {
            bind_expr(e, &mut b);
        }
        top_frame = b.finish(0);
    }
    for item in &checked.items {
        if let tino_syntax::parser::Item::Fundef { name, params, .. } = item {
            a.user_funcs.insert(name.clone());
            a.fn_param_tys.insert(
                name.clone(),
                params.iter().map(|pr| pr.ty.clone()).collect(),
            );
        }
    }
    let needs_sched = {
        let mut used = false;
        for item in &checked.items {
            match item {
                tino_syntax::parser::Item::Fundef { body, .. } => {
                    for st in body {
                        if node_uses_conc(st, &a.user_funcs) {
                            used = true;
                        }
                    }
                }
                tino_syntax::parser::Item::Expr(e) => {
                    if node_uses_conc(e, &a.user_funcs) {
                        used = true;
                    }
                }
                _ => {}
            }
        }
        used
    };
    let top_label = a.label();

    // ---- literales fnlit a emitir (cuerpos propios) ----
    let mut fnlit_nodes: Vec<*const Node> = Vec::new();
    for item in &checked.items {
        match item {
            tino_syntax::parser::Item::Fundef { body, .. } => {
                for st in body {
                    collect_fnlits(st, &mut fnlit_nodes);
                }
            }
            tino_syntax::parser::Item::Expr(e) => collect_fnlits(e, &mut fnlit_nodes),
            _ => {}
        }
    }

    // ---- punto de entrada ----
    let mut ctx = Ctx {
        upto: 0,
        in_pred: false,
        in_guard_lit: false,
        in_walker_lit: false,
        loops: Vec::new(),
        epilogue: None,
        user_print: checked.user_print,
        expect: Vec::new(),
        ret_tagged: false,
        ret_ty: None,
    };
    a.b.push(0x55); // push rbp
    a.b.extend(&[0x48, 0x89, 0xE5]); // mov rbp, rsp
    init_heap(&mut a);
    if needs_sched {
        init_depth(&mut a);
        // la tarea inicial: main (o el fragmento superior) como cierre
        heap_alloc(&mut a, 16);
        a.b.extend(&[0x48, 0xC7, 0x40, 0xF8, 6, 0, 0, 0]); // clase 6 en [rax-8]
        a.b.extend(&[0x48, 0x89, 0xC1]); // mov rcx, rax = clos
        a.b.extend(&[0x48, 0xBA]); // movabs rdx, codigo
        if checked.has_main {
            a.abs.push((a.b.len(), "f_main".to_string()));
        } else {
            a.abs.push((a.b.len(), top_label.clone()));
        }
        a.b.extend(&[0u8; 8]);
        a.b.extend(&[0x48, 0x89, 0x11]); // mov [rcx], rdx
        a.b.extend(&[0x48, 0x31, 0xD2]); // xor edx, edx
        a.b.extend(&[0x48, 0x89, 0x51, 0x08]); // mov [rcx+8], rdx
        a.mov_rdi_rax(); // rdi = clos
        a.mov_ri32(Reg::Rsi, 0);
        a.mov_ri32(Reg::Rdx, 0);
        a.mov_ri32(Reg::Rcx, 0);
        a.mov_ri32(Reg::R8, 0);
        a.mov_ri32(Reg::R9, 0);
        a.call("r_task_create");
        a.call("r_sched_run");
    } else if checked.has_main {
        init_depth(&mut a);
        a.call("f_main");
    } else {
        for e in &top_exprs {
            a.emit(e, &top_frame, &mut ctx, aliases)?;
            a.pop_rax();
            let t = e.ty();
            check_printable(&t, aliases, e)?;
            a.b.extend(&[0x48, 0x89, 0xC7]); // mov rdi, rax
            register_print_ty(&mut a, &t, aliases);
            let pr = printer_for(&t, aliases);
            a.call(&pr);
            if pr.starts_with("p_st_") {
                a.call("nl");
            }
        }
    }
    a.mov_eax(60);
    a.mov_edi(0);
    a.syscall();

    // ---- funciones definidas ----
    for item in &checked.items {
        if let tino_syntax::parser::Item::Fundef {
            name, body, ..
        } = item
        {
            let frame = fn_frames
                .get(name)
                .cloned()
                .ok_or_else(|| internal("marco de funcion sin asignar"))?;
            a.mark(&format!("f_{name}"));
            prologue(&mut a, frame.frame);
            if let tino_syntax::parser::Item::Fundef { params, .. } = item {
                copy_args(&mut a, params, &frame);
            }
            let ret_l = a.label();
            let save_ep = ctx.epilogue.replace(ret_l.clone());
            let save_ret_tagged = ctx.ret_tagged;
            ctx.ret_tagged = fundef_ret_tagged(item, aliases);
            let save_ret_ty =
                std::mem::replace(&mut ctx.ret_ty, fundef_ret_ty(item));
            let save_loops = std::mem::take(&mut ctx.loops);
            for st in body.iter() {
                a.emit_stmt(st, &frame, false, &mut ctx, aliases)?;
            }
            // valor implicito del ultimo renglon: copia si es agregado
            if let Some(Kind::ExprStmt { e }) = body.last().map(|n| &n.kind) {
                let dst_ty =
                    ctx.ret_ty.clone().unwrap_or_else(|| e.ty());
                if may_be_aggregate(&e.ty(), aliases)
                    || may_be_aggregate(&dst_ty, aliases)
                {
                    a.emit_private_copy(
                        &e.ty(),
                        &dst_ty,
                        &frame,
                        &mut ctx,
                        aliases,
                    )?;
                } else if ctx.ret_tagged {
                    a.emit_tag_for(e, &frame, aliases);
                }
            }
            a.mark(&ret_l);
            if let tino_syntax::parser::Item::Fundef { params, .. } = item {
                emit_writeback(&mut a, params, &frame);
            }
            a.b.push(0xC9); // leave
            a.b.push(0xC3); // ret
            ctx.epilogue = save_ep;
            ctx.ret_tagged = save_ret_tagged;
            ctx.ret_ty = save_ret_ty;
            ctx.loops = save_loops;
        }
    }

    // ---- cuerpos de literales fnlit ----
    for ptr in &fnlit_nodes {
        let frame = FRAMES
            .with(|f| f.borrow().get(&(*ptr as usize)).cloned())
            .ok_or_else(|| internal("marco de fnlit sin asignar"))?;
        a.mark(&format!("fn_{:x}", *ptr as usize));
        prologue(&mut a, frame.frame);
        // T-0038: snapshot por llamada (espejo de `scope =
        // dict(fd.caps)` del espec): las capturas viven en una
        // copia superficial del objeto cierre; reasignar una
        // captura muta la copia de esta llamada y no persiste,
        // mientras los agregados capturados quedan compartidos
        // (la mutacion por camino si persiste, como en el espec).
        // heap_alloc preserva r10 y rbx.
        if frame.ncap > 0 {
            heap_alloc(&mut a, (8 + 16 * frame.ncap) as i64);
            // la copia hereda la palabra de clase del origen (r10):
            // un cierre con nombre conserva su id tras la foto
            a.b.extend(&[0x49, 0x8B, 0x4A, 0xF8]); // mov rcx, [r10-8]
            a.b.extend(&[0x48, 0x89, 0x48, 0xF8]); // mov [rax-8], rcx
            a.mov_rr(Reg::Rcx, Reg::Rax); // rcx = copia nueva
            for i in 0..(2 * frame.ncap + 1) {
                let off = 8 * i as i32;
                a.load_mem(Reg::Rax, Reg::R10, off);
                a.store_mem(Reg::Rcx, Reg::Rax, off);
            }
            a.mov_rr(Reg::R10, Reg::Rcx); // r10 = copia
        }
        // el cierre llega en r10 (convencion de llamada): se guarda en
        // el slot fijo del marco para las lecturas de capturas
        a.store_rbp(frame.clos, Reg::R10);
        let node: &Node = unsafe { &**ptr };
        if let Kind::Fnlit { params, .. } = &node.kind {
            copy_args(&mut a, params, &frame);
        }
        let ret_l = a.label();
        let save_ep = ctx.epilogue.replace(ret_l.clone());
        let save_ret_tagged = ctx.ret_tagged;
        ctx.ret_tagged = fnlit_ret_tagged(node, aliases);
        let save_ret_ty = std::mem::replace(
            &mut ctx.ret_ty,
            match resolve(&node.ty(), aliases) {
                Ty::Func(_, ret) => Some((*ret).clone()),
                _ => None,
            },
        );
        if let Kind::Fnlit { body, .. } = &node.kind {
            for st in body.iter() {
                a.emit_stmt(st, &frame, false, &mut ctx, aliases)?;
            }
            if let Some(Kind::ExprStmt { e }) = body.last().map(|n| &n.kind) {
                let dst_ty =
                    ctx.ret_ty.clone().unwrap_or_else(|| e.ty());
                if may_be_aggregate(&e.ty(), aliases)
                    || may_be_aggregate(&dst_ty, aliases)
                {
                    a.emit_private_copy(
                        &e.ty(),
                        &dst_ty,
                        &frame,
                        &mut ctx,
                        aliases,
                    )?;
                } else if ctx.ret_tagged {
                    a.emit_tag_for(e, &frame, aliases);
                }
            }
        }
        a.mark(&ret_l);
        if let Kind::Fnlit { params, .. } = &node.kind {
            emit_writeback(&mut a, params, &frame);
        }
        a.b.push(0xC9); // leave
        a.b.push(0xC3); // ret
        ctx.epilogue = save_ep;
        ctx.ret_tagged = save_ret_tagged;
        ctx.ret_ty = save_ret_ty;
    }

    if needs_sched && !checked.has_main {
        // el fragmento superior como cuerpo de la tarea inicial
        a.mark(&top_label);
        prologue(&mut a, top_frame.frame);
        for e in &top_exprs {
            a.emit(e, &top_frame, &mut ctx, aliases)?;
            a.pop_rax();
            let t = e.ty();
            check_printable(&t, aliases, e)?;
            a.b.extend(&[0x48, 0x89, 0xC7]); // mov rdi, rax
            register_print_ty(&mut a, &t, aliases);
            let pr = printer_for(&t, aliases);
            a.call(&pr);
            if pr.starts_with("p_st_") {
                a.call("nl");
            }
        }
        a.b.push(0xC9); // leave
        a.b.push(0xC3); // ret
    }

    // ---- bloques de fallo: mensaje + exit 1 (sin reimpresion) ----
    let fails = std::mem::take(&mut a.fails);
    for f in fails {
        a.mark(&f.label);
        if let Some(ov) = &f.ovf {
            // T-0035: "error: overflow: " + a + " op " + b +
            // " does not fit ..." en stderr; a/b salen de la pila
            // ([rsp] = b, [rsp+8] = a, empujados en el binop).
            a.write_stderr(&ov.pre.0, ov.pre.1);
            a.b.extend(&[0x48, 0x8B, 0x7C, 0x24, 0x08]); // mov rdi, [rsp+8] (a)
            a.call("q_int_err");
            a.write_stderr(&ov.mid.0, ov.mid.1);
            a.b.extend(&[0x48, 0x8B, 0x3C, 0x24]); // mov rdi, [rsp] (b)
            a.call("q_int_err");
            a.write_stderr(&ov.post.0, ov.post.1);
        } else {
            a.mov_rsi_label(&f.str_label);
            a.mov_edx(f.msg_len as i32);
            a.mov_edi(2);
            a.mov_eax(1);
            a.syscall();
        }
        a.mov_edi(1);
        a.mov_eax(60);
        a.syscall();
    }

    // ---- ayudantes
    emit_helpers(&mut a, &top_frame);
    emit_conc_runtime(&mut a);

    // ---- impresoras de structs imprimibles (recursivos)
    let mut st_seen: std::collections::HashSet<String> =
        std::collections::HashSet::new();
    let mut st_list: Vec<(String, Vec<(String, Ty)>)> = Vec::new();
    for k in aliases.keys() {
        collect_structs(
            &Ty::Name(k.clone(), 0, 0),
            aliases,
            &mut st_seen,
            &mut st_list,
        );
    }
    for (_name, fts) in &st_list {
        for (_, ft) in fts {
            register_print_ty(&mut a, ft, aliases);
        }
    }
    // impresoras de structs: un despacho maestro por el id
    // nominal de la palabra 0 (T-0030) a los cuerpos de cada
    // nombre. El impreso lo dirige el constructor del valor, no
    // el tipo estatico del sitio: `q: Q = P(..)` imprime `P(..)`
    // y `p: P = Q(..)` (Int ensanchado a Real) imprime con el
    // layout plano de Q, no con el pareado de P.
    if !st_list.is_empty() {
        a.mark("p_st_any");
        a.b.extend(&[0x48, 0x8B, 0x07]); // mov rax, [rdi] (id nominal)
        let mut bodies: Vec<(String, Vec<(String, Ty)>, String)> =
            Vec::new();
        for (name, fts) in &st_list {
            let lbl = a.label();
            let id = a.ctor_id(name);
            a.b.extend(&[0x48, 0x3D]); // cmp rax, id
            a.b.extend(&(id as i32).to_le_bytes());
            a.jcc(4, &lbl); // je: este constructor
            bodies.push((name.clone(), fts.clone(), lbl));
        }
        let def_lbl = bodies[0].2.clone();
        a.jmp(&def_lbl);
        for (name, fts, lbl) in &bodies {
            a.mark(&format!("p_st_{name}"));
            emit_struct_printer(&mut a, lbl, name, fts, aliases);
        }
    }
    if st_list.is_empty() {
        // q_dyn referencia p_st_any; sin structs declarados la
        // clase 4 es inalcanzable y el cuerpo es un ret vacio
        a.mark("p_st_any");
        a.b.push(0xC3); // ret
    }
    // ---- impresoras de listas (tipadas, recursivas)
    let mut li = 0;
    while li < a.list_printers.len() {
        let (lname, lelem) = a.list_printers[li].clone();
        emit_list_printer(&mut a, &lname, &lelem, aliases);
        li += 1;
    }
    // ---- impresoras mixtas de guardas (pueden registrar listas nuevas)
    let mut mi = 0;
    while mi < a.mix_printers.len() {
        let (mname, mpt, msc) = a.mix_printers[mi].clone();
        emit_mix_list_printer(&mut a, &mname, &mpt, &msc, aliases);
        mi += 1;
        while li < a.list_printers.len() {
            let (lname, lelem) = a.list_printers[li].clone();
            emit_list_printer(&mut a, &lname, &lelem, aliases);
            li += 1;
        }
    }

    // ---- impresoras de fallo por push ----
    let mut fi = 0;
    while fi < a.pushfail_printers.len() {
        let (fname, frest, flast, fpaired) = a.pushfail_printers[fi].clone();
        emit_pushfail_printer(&mut a, &fname, &frest, &flast, fpaired);
        fi += 1;
        while li < a.list_printers.len() {
            let (lname, lelem) = a.list_printers[li].clone();
            emit_list_printer(&mut a, &lname, &lelem, aliases);
            li += 1;
        }
    }

    // ---- impresoras de escalar mixto ----
    let mut xi = 0;
    while xi < a.mixscalar_printers.len() {
        let (xname, xsc, xpt) = a.mixscalar_printers[xi].clone();
        emit_mix_scalar_printer(&mut a, &xname, &xsc, &xpt, aliases);
        xi += 1;
        while li < a.list_printers.len() {
            let (lname, lelem) = a.list_printers[li].clone();
            emit_list_printer(&mut a, &lname, &lelem, aliases);
            li += 1;
        }
    }

    // ---- impresoras de listas literales (mensajes de guarda) ----
    let mut ti = 0;
    while ti < a.lit_printers.len() {
        let (tname, tps) = a.lit_printers[ti].clone();
        emit_lit_list_printer(&mut a, &tname, &tps);
        ti += 1;
        while li < a.list_printers.len() {
            let (lname, lelem) = a.list_printers[li].clone();
            emit_list_printer(&mut a, &lname, &lelem, aliases);
            li += 1;
        }
    }

    // ---- impresoras de mapas (pueden registrar setters) ----
    let mut pi = 0;
    while pi < a.map_printers.len() {
        let (pname, pkt, pvt) = a.map_printers[pi].clone();
        emit_map_printer(&mut a, &pname, &pkt, &pvt, aliases);
        pi += 1;
    }
    // ---- impresoras de `T or none` ----
    let mut oi = 0;
    while oi < a.opt_printers.len() {
        let (oname, oty) = a.opt_printers[oi].clone();
        emit_opt_printer(&mut a, &oname, &oty, aliases);
        oi += 1;
    }
    // ---- setters de mapas ----
    let mut si = 0;
    while si < a.map_setters.len() {
        let (sname, skt, svt, spaired, spk, snode) = a.map_setters[si].clone();
        emit_map_setter(
            &mut a,
            &sname,
            &skt,
            &svt,
            spaired,
            spk,
            unsafe { &*snode },
            aliases,
        );
        si += 1;
    }

    // ---- igualdad dinamica (T-0028 D1): helpers por ctor y
    // el comparador por clase de payload
    let mut qi = 0;
    while qi < a.struct_eqs.len() {
        let (sname, sfields) = a.struct_eqs[qi].clone();
        emit_struct_eq_helper(&mut a, &sname, &sfields, aliases);
        qi += 1;
    }
    emit_dyn_eq_printer(&mut a);

    // ---- rodata: booleanos
    a.rodata.push((".Strue".into(), b"true".to_vec()));
    a.rodata.push((".Sfalse".into(), b"false".to_vec()));
    // cota inferior de datos legitimos del segmento RX: lo que
    // este por debajo es codigo (un entero con esos bits no es
    // un puntero, T-0028/HX5)
    a.mark(".rodata_lo");
    for (name, bytes) in std::mem::take(&mut a.rodata) {
        a.mark(&name);
        a.b.extend(&bytes);
    }

    // la tabla de atomos siempre existe (p_atom la referencia)
    let aslots = a.atom_slots.clone();
    a.mark(".ATOMS");
    for slot in aslots {
        match slot {
            Some(lbl) => {
                a.abs.push((a.here(), lbl));
                a.b.extend(&0u64.to_le_bytes());
            }
            None => a.b.extend(&0u64.to_le_bytes()),
        }
    }

    // tabla de nombres de funcion (id-1 -> puntero a [len][bytes])
    let fnames = a.fn_names.clone();
    a.mark(".FNNAMES");
    for (_n, lbl) in &fnames {
        a.abs.push((a.here(), lbl.clone()));
        a.b.extend(&0u64.to_le_bytes());
    }

    // tabla de formas de mapa: [stride][pk][pv][kpr][vpr] (40 B)
    let shapes = a.map_shapes.clone();
    a.mark(".MAPSHAPES");
    for (stride, pk, pv, kpr, vpr) in &shapes {
        a.b.extend(&stride.to_le_bytes());
        a.b.extend(&(*pk as i64).to_le_bytes());
        a.b.extend(&(*pv as i64).to_le_bytes());
        a.abs.push((a.here(), kpr.clone()));
        a.b.extend(&0u64.to_le_bytes());
        a.abs.push((a.here(), vpr.clone()));
        a.b.extend(&0u64.to_le_bytes());
    }

    a.mark(".etext");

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

/// Copia los argumentos entrantes ([rbp+16+8*(n-1-i)]) a sus slots
/// locales (-136-8i: los params se asignan primero en el binder).
fn copy_args(a: &mut Asm, params: &[tino_syntax::parser::Param], frame: &Frame) {
    // La pila de entrada trae un item por argumento y uno mas (el
    // tag, encima del payload) por parametro `Real` (fase 1).
    let items = |from: usize| -> i32 {
        frame.params[from..]
            .iter()
            .map(|pp| if pp.1.is_some() { 2 } else { 1 })
            .sum()
    };
    for (i, _p) in params.iter().enumerate() {
        let (poff, toff) = match frame.params.get(i) {
            Some(pp) => *pp,
            None => continue,
        };
        let after = items(i + 1) + if toff.is_some() { 1 } else { 0 };
        let src = 16 + 8 * after;
        a.load_rbp(src, Reg::Rax);
        a.store_rbp(poff, Reg::Rax);
        if let Some(toff) = toff {
            a.load_rbp(src - 8, Reg::Rax);
            a.store_rbp(toff, Reg::Rax);
        }
    }
}

/// Escritura de regreso de los parametros 'change' (RFC 0004, 4): si la
/// llamada concedio un puntero (≠ 0), el valor actual del slot vuelve al
/// almacenamiento del llamador. Se emite en el epilogo de cada funcion.
fn emit_writeback(
    a: &mut Asm,
    params: &[tino_syntax::parser::Param],
    frame: &Frame,
) {
    // Los punteros change viven tras la region de valores (un item
    // por argumento, dos si el parametro es `Real` etiquetado).
    let total: i32 = frame
        .params
        .iter()
        .map(|pp| if pp.1.is_some() { 2 } else { 1 })
        .sum();
    let mut j: i32 = 0;
    for (i, p) in params.iter().enumerate() {
        if !p.change {
            continue;
        }
        let (slot, toff) = frame
            .params
            .get(i)
            .copied()
            .unwrap_or((-136 - 8 * i as i32, None));
        let disp = 16 + 8 * total + 8 * j;
        a.b.push(0x50); // push rax (valor de retorno)
        a.b.push(0x51); // push rcx (el tag de retorno viaja en rcx)
        a.b.extend(&[0x48, 0x8B, 0x85]); // mov rax, [rbp+disp] (puntero)
        a.b.extend(&disp.to_le_bytes());
        a.b.extend(&[0x48, 0x85, 0xC0]); // test rax, rax
        let lbl = a.label();
        a.jcc(4, &lbl); // je (sin concesion: no se escribe)
        a.b.extend(&[0x48, 0x8B, 0x8D]); // mov rcx, [rbp+slot]
        a.b.extend(&slot.to_le_bytes());
        a.b.extend(&[0x48, 0x89, 0x08]); // mov [rax], rcx
        if let Some(toff) = toff {
            // El tag vuelve a [ptr-8]: el binder asigna el slot
            // de tag justo tras el payload (adyacente). Los args
            // sin slot adyacente (capturas, vars sin tag) los
            // frena la compuerta del sitio de llamada.
            a.load_rbp(toff, Reg::Rcx);
            a.b.extend(&[0x48, 0x89, 0x48, 0xF8]); // mov [rax-8], rcx
        }
        a.mark(&lbl);
        a.b.push(0x59); // pop rcx
        a.b.push(0x58); // pop rax
        j += 1;
    }
}

fn prologue(a: &mut Asm, frame: i32) {
    a.b.push(0x55); // push rbp
    a.b.extend(&[0x48, 0x89, 0xE5]); // mov rbp, rsp
    a.b.extend(&[0x48, 0x81, 0xEC]); // sub rsp, imm32
    a.b.extend(&frame.to_le_bytes());
}

/// Inicializa el heap en el segmento RW propio (rbx = puntero vivo).
fn init_heap(a: &mut Asm) {
    a.b.extend(&[0x48, 0xB9]); // movabs rcx, HEAP_PTR
    a.b.extend(&HEAP_PTR_ADDR.to_le_bytes());
    a.b.extend(&[0x48, 0xBA]); // movabs rdx, HEAP_START
    a.b.extend(&HEAP_START.to_le_bytes());
    a.b.extend(&[0x48, 0x89, 0x11]); // mov [rcx], rdx
    a.b.extend(&[0x48, 0xBB]); // movabs rbx, HEAP_START
    a.b.extend(&HEAP_START.to_le_bytes());
}

fn init_depth(a: &mut Asm) {
    a.b.extend(&[0x48, 0xB9]); // movabs rcx, DEPTH
    a.b.extend(&DEPTH_ADDR.to_le_bytes());
    a.b.extend(&[0x48, 0x31, 0xD2]); // xor edx, edx
    a.b.extend(&[0x48, 0x89, 0x11]); // mov [rcx], rdx
}

/// Reserva n bytes (alineados a 8) en el heap; deja el puntero en rax.
/// Usa rcx/rdx/r8; preserva rbx y r10.
fn heap_alloc(a: &mut Asm, n: i64) {
    a.b.extend(&[0x48, 0xB9]); // movabs rcx, HEAP_PTR
    a.b.extend(&HEAP_PTR_ADDR.to_le_bytes());
    a.b.extend(&[0x48, 0x8B, 0x11]); // mov rdx, [rcx]
    a.b.extend(&[0x49, 0x89, 0xD0]); // mov r8, rdx
    a.b.extend(&[0x49, 0x83, 0xC0, 0x08]); // add r8, 8 (prefijo de clase)
    a.b.extend(&[0x48, 0x81, 0xC2]); // add rdx, imm32
    a.b.extend(&((n + 8) as i32).to_le_bytes());
    a.b.extend(&[0x48, 0x89, 0x11]); // mov [rcx], rdx
    a.b.extend(&[0x4C, 0x89, 0xC0]); // mov rax, r8
}

/// Escribe el byte de cl en stdout (1 byte); pisa rax/rcx/rdx/rsi/rdi/r11.
fn emit_write_byte(a: &mut Asm) {
    a.b.extend(&[0x48, 0x83, 0xEC, 0x08]); // sub rsp, 8
    a.b.extend(&[0x88, 0x0C, 0x24]); // mov [rsp], cl
    a.b.extend(&[0x48, 0x89, 0xE6]); // mov rsi, rsp
    a.mov_edx(1);
    a.mov_edi(1);
    a.mov_eax(1);
    a.syscall();
    a.b.extend(&[0x48, 0x83, 0xC4, 0x08]); // add rsp, 8
}

/// ¿El tipo es un agregado que se copia al asignar? (RFC 0004, 3)
fn is_aggregate(ty: &Ty, aliases: &Aliases) -> bool {
    matches!(resolve(ty, aliases), Ty::List(_, ..) | Ty::Struct(_) | Ty::Map(..))
}

/// T-0034: agregado directo, o union con algun miembro agregado
/// (una lectura de mapa `[Int]|none` puede traer la lista).
fn may_be_aggregate(ty: &Ty, aliases: &Aliases) -> bool {
    if is_aggregate(ty, aliases) {
        return true;
    }
    matches!(resolve(ty, aliases), Ty::Union(..))
        && union_members(ty, aliases, false)
            .iter()
            .any(|m| is_aggregate(m, aliases))
}

/// T-0034 (correccion): copiar convirtiendo una lista pareada
/// hacia destino plano descartaria los tags en runtime (rc 2)
/// donde la construccion embebida + las guardas del destino ya
/// dan el veredicto del espec (p. ej. `[Real]` con `0.0` hacia
/// `[[Int]]` imprime `[[0]]`). Esos casos no se copian aqui.
fn copy_drops_tags(src: &Ty, dst: &Ty, aliases: &Aliases) -> bool {
    fn paired_list(t: &Ty, aliases: &Aliases) -> bool {
        match resolve(t, aliases) {
            Ty::List(et, ..) => elem_paired(&et, aliases),
            Ty::Union(..) => union_members(t, aliases, false)
                .iter()
                .any(|m| paired_list(m, aliases)),
            _ => false,
        }
    }
    paired_list(src, aliases) && !paired_list(dst, aliases)
}

/// ¿El valor nace fresco en el sitio (literal/ctor)? Entonces no se copia.
fn is_fresh(kind: &Kind) -> bool {
    matches!(
        kind,
        Kind::List { .. } | Kind::Ctor { .. } | Kind::Map { .. } | Kind::Call { .. }
    )
}

fn collect_fnlits(e: &Node, out: &mut Vec<*const Node>) {
    match &e.kind {
        Kind::Fnlit { body, .. } => {
            out.push(e as *const Node);
            // los literales anidados tambien emiten cuerpo propio
            for st in body {
                collect_fnlits(st, out);
            }
        }
        Kind::Bin { a, b, .. } => {
            collect_fnlits(a, out);
            collect_fnlits(b, out);
        }
        Kind::Un { a } | Kind::Neg { a } | Kind::In { a, .. }
        | Kind::Field { a, .. } | Kind::Return { e: a } => {
            collect_fnlits(a, out)
        }
        Kind::Index { a, idx } => {
            collect_fnlits(a, out);
            collect_fnlits(idx, out);
        }
        Kind::Ctor { args, .. } => {
            for x in args {
                collect_fnlits(&x.v, out);
            }
        }
        Kind::List { elems } => {
            for x in elems {
                collect_fnlits(x, out);
            }
        }
        Kind::Map { pairs } => {
            for (k, v) in pairs {
                collect_fnlits(k, out);
                collect_fnlits(v, out);
            }
        }
        Kind::Call { f, args } => {
            collect_fnlits(f, out);
            for x in args {
                collect_fnlits(x, out);
            }
        }
        Kind::If { cond, then, els, .. } => {
            collect_fnlits(cond, out);
            for st in then {
                collect_fnlits(st, out);
            }
            if let Some(eb) = els {
                for st in eb {
                    collect_fnlits(st, out);
                }
            }
        }
        Kind::Each { seq, body, .. } => {
            collect_fnlits(seq, out);
            for st in body {
                collect_fnlits(st, out);
            }
        }
        Kind::While { cond, body } => {
            collect_fnlits(cond, out);
            for st in body {
                collect_fnlits(st, out);
            }
        }
        Kind::Loop { body } => {
            for st in body {
                collect_fnlits(st, out);
            }
        }
        Kind::ExprStmt { e: inner } => collect_fnlits(inner, out),
        Kind::Cases { scrut, arms, other } => {
            collect_fnlits(scrut, out);
            for arm in arms {
                collect_fnlits(&arm.pat, out);
                for st in &arm.body {
                    collect_fnlits(st, out);
                }
            }
            if let Some(ob) = other {
                for st in ob {
                    collect_fnlits(st, out);
                }
            }
        }
        Kind::Spawn { e } => collect_fnlits(e, out),
        Kind::VarDecl { init, .. } | Kind::Assign { init, .. } => {
            collect_fnlits(init, out)
        }
        _ => {}
    }
}

/// Anota slots/capturas en todos los nodos de un cuerpo de funcion.
/// Las formas por slot se iteran hasta el punto fijo (una asignacion
/// dentro de un bucle debe ensanchar la forma de usos anteriores).
fn bind_body(
    params: &[tino_syntax::parser::Param],
    body: &[Node],
    aliases: &Aliases,
) -> Frame {
    let mut seed: HashMap<i32, NumForm> = HashMap::new();
    let mut frame = bind_body_once(params, body, seed.clone(), aliases);
    for _ in 0..15 {
        if frame.forms == seed {
            break;
        }
        seed = frame.forms.clone();
        frame = bind_body_once(params, body, seed.clone(), aliases);
    }
    frame
}

fn bind_body_once(
    params: &[tino_syntax::parser::Param],
    body: &[Node],
    seed: HashMap<i32, NumForm>,
    aliases: &Aliases,
) -> Frame {
    let mut b = Binder::new(seed, aliases.clone());
    for pr in params {
        let tagged = tag_candidate(&pr.ty, aliases);
        b.alloc_param(&pr.name, tagged, &pr.ty);
    }
    bind_block(body, &mut b);
    b.finish(0)
}

/// Forma numerica de lo que una funcion devuelve: union de los
/// `return` y del valor implicito (el `ExprStmt` final de cada
/// bloque alcanzable), con las formas del marco ya enlazado.
fn stmt_returns_form(stmts: &[Node], fr: &Frame, acc: &mut Option<NumForm>) {
    let n = stmts.len();
    for (i, st) in stmts.iter().enumerate() {
        match &st.kind {
            Kind::Return { e } => {
                let f = num_form(e, &fr.forms);
                *acc = Some(acc.map_or(f, |a| a.join(f)));
            }
            Kind::ExprStmt { e } if i + 1 == n => {
                let f = num_form(e, &fr.forms);
                *acc = Some(acc.map_or(f, |a| a.join(f)));
            }
            Kind::If { then, els, .. } => {
                stmt_returns_form(then, fr, acc);
                if let Some(eb) = els {
                    stmt_returns_form(eb, fr, acc);
                }
            }
            Kind::Cases { arms, other, .. } => {
                for arm in arms {
                    stmt_returns_form(&arm.body, fr, acc);
                }
                if let Some(ob) = other {
                    stmt_returns_form(ob, fr, acc);
                }
            }
            _ => {}
        }
    }
}

/// ¿La funcion devuelve `Real` (con tag)? Por `ret` declarado o por
/// el tipo de algun `return` alcanzable (retorno inferido).
fn body_returns_real_ty(stmts: &[Node], aliases: &Aliases) -> bool {
    stmts.iter().any(|st| match &st.kind {
        Kind::Return { e } => needs_form_tag(&e.ty(), aliases),
        Kind::If { then, els, .. } => {
            body_returns_real_ty(then, aliases)
                || els.as_ref().map_or(false, |eb| body_returns_real_ty(eb, aliases))
        }
        Kind::Cases { arms, other, .. } => {
            arms.iter().any(|a| body_returns_real_ty(&a.body, aliases))
                || other
                    .as_ref()
                    .map_or(false, |ob| body_returns_real_ty(ob, aliases))
        }
        _ => false,
    })
}

fn fundef_ret_ty(item: &tino_syntax::parser::Item) -> Option<Ty> {
    match item {
        tino_syntax::parser::Item::Fundef { ret, .. } => ret.clone(),
        _ => None,
    }
}

fn fundef_ret_tagged(
    item: &tino_syntax::parser::Item,
    aliases: &Aliases,
) -> bool {
    match item {
        tino_syntax::parser::Item::Fundef { ret, body, .. } => {
            ret.as_ref().map_or(false, |t| needs_form_tag(t, aliases))
                || body_returns_real_ty(body, aliases)
        }
        _ => false,
    }
}

fn fnlit_ret_tagged(node: &Node, aliases: &Aliases) -> bool {
    match resolve(&node.ty(), aliases) {
        Ty::Func(_, ret) => needs_form_tag(&ret, aliases),
        _ => false,
    }
}

fn return_form(body: &[Node], fr: &Frame) -> NumForm {
    let mut acc = None;
    stmt_returns_form(body, fr, &mut acc);
    acc.unwrap_or(NumForm::Unknown)
}

fn bind_block(stmts: &[Node], b: &mut Binder) {
    b.push();
    for st in stmts {
        bind_stmt(st, b);
    }
    b.pop();
}

fn bind_stmt(st: &Node, b: &mut Binder) {
    match &st.kind {
        Kind::VarDecl { name, ty, init, .. } => {
            bind_expr(init, b);
            b.alloc(name);
            let off = match b.lookup(name) {
                Some(Binding::Slot(off)) => off,
                _ => -1,
            };
            st.slot.set(off);
            let eff_init = binder_eff_ty(init, b);
            if off != -1
                && (tag_candidate(ty, &b.aliases)
                    || tag_candidate(&eff_init, &b.aliases))
            {
                // T-0026 fase 1: cada local Real lleva su tag de forma
                // en el slot siguiente al payload
                let tag_binding = b.alloc(&format!("\0tag\0{name}"));
                if let Binding::Slot(toff) = tag_binding {
                    b.tag_slots.insert(off, toff);
                }
            }
            if off != -1 {
                let vty = if !needs_form_tag(ty, &b.aliases)
                    && needs_form_tag(&eff_init, &b.aliases)
                {
                    union_dedup(ty.clone(), eff_init.clone(), &b.aliases)
                } else {
                    ty.clone()
                };
                b.var_tys.insert(off, vty);
            }
            if off != -1 {
                // declaracion: sin forma previa en este pase manda la
                // del inicializador; con semilla de un pase anterior
                // (punto fijo) se ensancha por union
                let f = num_form(init, &b.forms);
                let joined = match b.forms.get(&off).copied() {
                    Some(old) => old.join(f),
                    None => f,
                };
                b.forms.insert(off, joined);
            }
            if off != -1 {
                match &init.kind {
                    Kind::Ctor { name, .. } => {
                        b.ctor_names.insert(off, name.clone());
                    }
                    Kind::Var(src) => {
                        // el tag viaja con el valor: copiar el origen
                        let copia = b.lookup(src).and_then(|bd| match bd {
                            Binding::Slot(soff) => {
                                b.ctor_names.get(&soff).cloned()
                            }
                            _ => None,
                        });
                        if let Some(cn) = copia {
                            b.ctor_names.insert(off, cn);
                        }
                    }
                    _ => {}
                }
            }
        }
        Kind::Assign { name, path, init } => {
            // `y = expr` sin declaracion previa declara (Assign sin
            // camino): si el valor es Real lleva tag como VarDecl.
            // T-0038: declarando con fnlit directo, el nombre se liga
            // ANTES de ligar el init (espejo del pre-registro del
            // checker del espec): la autocaptura resuelve a este slot
            // y el fnlit la marca (2, slot) para parchear al guardar.
            let declares =
                path.is_empty() && b.lookup(name).is_none();
            let prealloc = declares
                && matches!(init.kind, Kind::Fnlit { .. });
            if prealloc {
                if let Binding::Slot(off) = b.alloc(name) {
                    b.pending_self = Some((name.clone(), off));
                }
            }
            bind_expr(init, b);
            b.pending_self = None;
            let eff_init = binder_eff_ty(init, b);
            if declares {
                if !prealloc {
                    b.alloc(name);
                }
                if tag_candidate(&eff_init, &b.aliases) {
                    if let Some(Binding::Slot(off)) = b.lookup(name) {
                        let tag_binding =
                            b.alloc(&format!("\0tag\0{name}"));
                        if let Binding::Slot(toff) = tag_binding {
                            b.tag_slots.insert(off, toff);
                        }
                    }
                }
            }
            if declares {
                if let Some(Binding::Slot(off)) = b.lookup(name) {
                    b.var_tys.insert(off, eff_init.clone());
                }
            }
            st.slot.set(match b.lookup(name) {
                Some(Binding::Slot(off)) => off,
                _ => -1,
            });
            if let Some(Binding::Cap(i)) = b.lookup(name) {
                st.cap_idx.set(i as i32);
            }
            if path.is_empty() {
                if let Some(Binding::Slot(off)) = b.lookup(name) {
                    // `y = none; y = 5`: el tipo efectivo de la
                    // variable declarada con `none` se une con el
                    // del nuevo valor (presencia `T | none`)
                    let cur_none = matches!(
                        b.var_tys.get(&off), Some(Ty::None_)
                    );
                    if cur_none && !matches!(eff_init, Ty::None_) {
                        let joined =
                            union_dedup(eff_init.clone(), Ty::None_, &b.aliases);
                        b.var_tys.insert(off, joined);
                    } else if let Some(cur) = b.var_tys.get(&off).cloned() {
                        if !needs_form_tag(&cur, &b.aliases)
                            && needs_form_tag(&eff_init, &b.aliases)
                        {
                            let joined =
                                union_dedup(cur, eff_init.clone(), &b.aliases);
                        b.var_tys.insert(off, joined);
                        }
                    }
                    let f = num_form(init, &b.forms);
                    let old = b.forms.get(&off).copied().unwrap_or(NumForm::Unknown);
                    b.forms.insert(off, old.join(f));
                    match &init.kind {
                        Kind::Ctor { name: cn, .. } => {
                            b.ctor_names.insert(off, cn.clone());
                        }
                        Kind::Var(src) => {
                            let copia = b.lookup(src).and_then(|bd| match bd {
                                Binding::Slot(soff) => {
                                    b.ctor_names.get(&soff).cloned()
                                }
                                _ => None,
                            });
                            match copia {
                                Some(cn) => {
                                    b.ctor_names.insert(off, cn);
                                }
                                None => {
                                    b.ctor_names.remove(&off);
                                }
                            }
                        }
                        _ => {
                            b.ctor_names.remove(&off);
                        }
                    }
                }
            }
            for step in path {
                if let tino_syntax::parser::TargetStep::Index { idx, .. } = step {
                    bind_expr(idx, b);
                }
            }
        }
        Kind::ExprStmt { e } => bind_expr(e, b),
        Kind::Spawn { e } => bind_expr(e, b),
        Kind::If { cond, then, els, .. } => {
            bind_expr(cond, b);
            bind_block(then, b);
            if let Some(eb) = els {
                bind_block(eb, b);
            }
        }
        Kind::Each { var, seq, body } => {
            bind_expr(seq, b);
            // sobre [Real] exacto la variable lleva tag (contenedores)
            let seq_eff = if matches!(seq.kind, Kind::Var(_))
                && seq.slot.get() != -1
            {
                b.var_tys
                    .get(&seq.slot.get())
                    .cloned()
                    .unwrap_or_else(|| seq.ty())
            } else {
                seq.ty()
            };
            let tagged = list_paired(&seq_eff, &b.aliases)
                || match resolve(&seq_eff, &b.aliases) {
                    Ty::Map(k2, ..) => map_key_paired(&k2, &b.aliases),
                    _ => false,
                };
            let vb = b.alloc_tagged(var, tagged).0; // siempre fresca
            if let Binding::Slot(off) = vb {
                st.slot.set(off);
                let vty = match resolve(&seq_eff, &b.aliases) {
                    Ty::List(e, ..) => (*e).clone(),
                    Ty::Map(k, ..) => (*k).clone(),
                    _ => seq.ty(),
                };
                b.var_tys.insert(off, vty);
            }
            bind_block(body, b);
        }
        Kind::While { cond, body } => {
            bind_expr(cond, b);
            bind_block(body, b);
        }
        Kind::Loop { body } => bind_block(body, b),
        Kind::Cases { scrut, arms, other } => {
            bind_expr(scrut, b);
            for arm in arms {
                bind_expr(&arm.pat, b);
                bind_block(&arm.body, b);
            }
            if let Some(ob) = other {
                bind_block(ob, b);
            }
        }
        Kind::Return { e } => bind_expr(e, b),
        Kind::Stop | Kind::Skip => {}
        _ => bind_expr(st, b),
    }
}

fn bind_expr(e: &Node, b: &mut Binder) {
    match &e.kind {
        Kind::Var(name) => {
            if let Some(binding) = b.lookup(name) {
                match binding {
                    Binding::Slot(off) => e.slot.set(off),
                    Binding::Cap(i) => e.cap_idx.set(i as i32),
                }
            }
        }
        Kind::Bin { a, b: rhs, .. } => {
            bind_expr(a, b);
            bind_expr(rhs, b);
        }
        Kind::Un { a } | Kind::Neg { a } | Kind::In { a, .. } => {
            bind_expr(a, b)
        }
        Kind::Index { a, idx } => {
            bind_expr(a, b);
            bind_expr(idx, b);
        }
        Kind::Field { a, .. } => bind_expr(a, b),
        Kind::Ctor { args, .. } => {
            for a in args {
                bind_expr(&a.v, b);
            }
            // region en la pila segun el layout: campo Real
            // exacto (payload, tag) ocupa dos slots (T-0026)
            let (_, total) = layout_of_ty(&e.ty(), &b.aliases);
            let total = if total == 0 {
                8 + 8 * args.len() as i32
            } else {
                total
            };
            b.n += total;
            e.slot.set(-b.n);
        }
        Kind::List { elems } => {
            for x in elems {
                bind_expr(x, b);
            }
        }
        Kind::Map { pairs } => {
            for (k, v) in pairs {
                bind_expr(k, b);
                bind_expr(v, b);
            }
        }
        Kind::Call { f, args } => {
            bind_expr(f, b);
            for a in args {
                bind_expr(a, b);
            }
        }
        Kind::Fnlit { params, body, .. } => {
            // origen de cada captura desde el alcance exterior
            let caps = e.captures.borrow().clone().unwrap_or_default();
            let mut srcs: Vec<(i8, i32)> = Vec::new();
            let mut tags: Vec<(i32, i8)> = Vec::new();
            for c in &caps {
                match b.lookup(c) {
                    Some(Binding::Slot(off)) => {
                        // T-0038: fuente 2 = autocaptura (el nombre se
                        // esta declarando con este mismo literal): al
                        // crear el cierre vale 0 y el Assign la
                        // parchea con el puntero del propio objeto.
                        let kind = if matches!(
                            &b.pending_self,
                            Some((nm, po)) if nm == c && *po == off
                        ) {
                            2
                        } else {
                            0
                        };
                        srcs.push((kind, off));
                        tags.push((
                            b.tag_slots.get(&off).copied().unwrap_or(0),
                            0,
                        ));
                    }
                    Some(Binding::Cap(i)) => {
                        srcs.push((1, i as i32));
                        tags.push((
                            b.cap_tags.get(&i).copied().unwrap_or(0),
                            1,
                        ));
                    }
                    None => {
                        srcs.push((0, 0));
                        tags.push((0, 0));
                    }
                }
            }
            e.cap_src.replace(Some(srcs));
            e.cap_tag.replace(Some(tags.clone()));
            // cuerpo del literal: marco propio, capturas primero
            let mut fb = Binder::new(HashMap::new(), b.aliases.clone());
            let cap_tys = e.cap_ty.borrow().clone().unwrap_or_default();
            for (i, c) in caps.iter().enumerate() {
                fb.scopes[0].insert(c.clone(), Binding::Cap(i));
                let cls = cap_tys
                    .get(i)
                    .map_or(0, |t| tag_class(t, &b.aliases));
                let (t, _) = tags.get(i).copied().unwrap_or((0, 0));
                if cls != 0 || t != 0 {
                    fb.cap_tags.insert(i, if cls != 0 { cls } else { 1 });
                }
                fb.cap_tys.insert(
                    i,
                    cap_tys.get(i).cloned().unwrap_or(Ty::None_),
                );
            }
            fb.ncap = caps.len();
            for pr in params {
                let tagged = tag_candidate(&pr.ty, &b.aliases);
                fb.alloc_param(&pr.name, tagged, &pr.ty);
            }
            bind_block(body, &mut fb);
            let fr = fb.finish(0);
            FRAMES.with(|f| f.borrow_mut()
                .insert(e as *const Node as usize, fr));
        }
        Kind::If { cond, then, els, .. } => {
            bind_expr(cond, b);
            bind_block(then, b);
            if let Some(eb) = els {
                bind_block(eb, b);
            }
        }
        Kind::Each { var, seq, body } => {
            bind_expr(seq, b);
            b.alloc(var);
            bind_block(body, b);
        }
        Kind::While { cond, body } => {
            bind_expr(cond, b);
            bind_block(body, b);
        }
        Kind::Loop { body } => bind_block(body, b),
        Kind::Cases { scrut, arms, other } => {
            bind_expr(scrut, b);
            for arm in arms {
                bind_expr(&arm.pat, b);
                bind_block(&arm.body, b);
            }
            if let Some(ob) = other {
                bind_block(ob, b);
            }
        }
        Kind::Spawn { e } => bind_expr(e, b),
        Kind::Return { e } => bind_expr(e, b),
        Kind::Stop | Kind::Skip | Kind::ExprStmt { .. }
        | Kind::VarDecl { .. } | Kind::Assign { .. } => {}
        _ => {}
    }
}

thread_local! {
    static FRAMES: std::cell::RefCell<HashMap<usize, Frame>> =
        std::cell::RefCell::new(HashMap::new());
}

// Resumenes de forma numerica de retorno por funcion (T-0026).
thread_local! {
    static FN_FORMS: std::cell::RefCell<HashMap<String, NumForm>> =
        std::cell::RefCell::new(HashMap::new());
}

// ------------------------------------------------------------------ emit

impl Asm {
    /// emit deja el valor en la pila (guardas de la seccion 6 incluidas).
    fn emit(
        &mut self,
        e: &Node,
        frame: &Frame,
        ctx: &mut Ctx,
        aliases: &Aliases,
    ) -> Result<(), StaticError> {
        match &e.kind {
            Kind::Spawn { .. } => {
                return Err(unsupported(e, "spawn is not compiled yet"));
            }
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
                    self.b.extend(&[0x48, 0x83, 0xC0, 0x08]); // rax = blob+8 (tras la clase)
                }
                Lit::Float(f) => {
                    self.movabs_rcx_imm(f.to_bits() as i64);
                    self.mov_rax_rcx();
                }
                Lit::Bytes(bs) => {
                    let lbl = self.bytes_blob(bs);
                    self.movabs_rax_label(&lbl);
                    self.b.extend(&[0x48, 0x83, 0xC0, 0x08]); // rax = blob+8 (tras la clase)
                }
                Lit::None_ => self.mov_rax_imm32(0), // centinela de none
            },
            Kind::Old(_) => {
                return Err(unsupported(e, "old(p) only appears in contracts"));
            }
            Kind::Var(name) => {
                if ctx.in_pred {
                    self.load_rbp(frame.pred, Reg::Rax);
                } else if e.slot.get() != -1 {
                    self.load_rbp(e.slot.get(), Reg::Rax);
                    if let Some(toff) = frame.tag_slots.get(&e.slot.get()).copied() {
                        // convencion de la fase 1: el tag viaja en rcx
                        self.load_rbp(toff, Reg::Rcx);
                    }
                } else if e.cap_idx.get() >= 0 {
                    // valor copiado en el cierre: [clos + 8 + 8*idx];
                    // su tag (si lleva) viaja en rcx desde la region
                    // de tags del objeto cierre
                    let idx = e.cap_idx.get();
                    self.load_rbp(frame.clos, Reg::Rax);
                    let off = 8 + 8 * idx;
                    if (-128..=127).contains(&off) {
                        self.b.extend(&[0x48, 0x8B, 0x40, off as u8]);
                    } else {
                        self.b.extend(&[0x48, 0x8B, 0x80]);
                        self.b.extend(&off.to_le_bytes());
                    }
                    if frame.cap_tags.contains_key(&(idx as usize)) {
                        self.b.push(0x50); // push rax = payload
                        self.load_rbp(frame.clos, Reg::Rax);
                        let toff = cap_tag_off(idx as usize, frame.ncap);
                        if (-128..=127).contains(&toff) {
                            self.b.extend(&[0x48, 0x8B, 0x40, toff as u8]);
                        } else {
                            self.b.extend(&[0x48, 0x8B, 0x80]);
                            self.b.extend(&toff.to_le_bytes());
                        }
                        self.b.extend(&[0x48, 0x89, 0xC1]); // mov rcx, rax
                        self.pop_rax();
                    }
                } else if self.atom_map.contains_key(name) {
                    let id = self.atom_id(name);
                    self.mov_rax_imm32(id);
                } else {
                    // funcion global como valor: cierre {codigo, 0 capturas}
                    heap_alloc(self, 16);
                    // clase Closure con el id del nombre: el
                    // impresor escribe <function nombre>
                    let cw: i32 = 6 | ((self.fn_name_id(name) as i32) << 8);
                    self.b.extend(&[0x48, 0xC7, 0x40, 0xF8]);
                    self.b.extend(&cw.to_le_bytes());
                    self.b.extend(&[0x48, 0x89, 0xC1]); // mov rcx, rax = obj
                    self.b.extend(&[0x48, 0xBA]); // movabs rdx, codigo
                    self.abs.push((self.b.len(), format!("f_{name}")));
                    self.b.extend(&[0u8; 8]);
                    self.b.extend(&[0x48, 0x89, 0x11]); // mov [rcx], rdx
                    self.b.extend(&[0x48, 0x31, 0xD2]); // xor edx, edx
                    self.b.extend(&[0x48, 0x89, 0x51, 0x08]); // mov [rcx+8], rdx
                    self.b.extend(&[0x48, 0x89, 0xC8]); // mov rax, rcx
                }
            }
            Kind::Bin { op, a, b } => {
                if e.or_fallback.get() {
                    return Err(unsupported(
                        e,
                        "or with a none fallback (maps) is not compiled yet",
                    ));
                }
                let (sha, shb) = (
                    eq_shape_var(a, frame, aliases),
                    eq_shape_var(b, frame, aliases),
                );
                if (op == "==" || op == "<>")
                    && (matches!(sha, EqShape::Mix(..))
                        || matches!(shb, EqShape::Mix(..))
                        || ((shape_contains_dyn(&sha)
                            || shape_contains_dyn(&shb))
                            && self.dyn_eq_ok(
                                &eff_ty(a, frame, aliases),
                                &eff_ty(b, frame, aliases),
                                aliases,
                            )))
                {
                    // Igualdad con union mixta o Int~Bool: la
                    // comparacion por formas (T-0028) manda sobre
                    // las rutas etiquetadas/escalares.
                    self.emit(a, frame, ctx, aliases)?;
                    self.emit(b, frame, ctx, aliases)?;
                    self.pop_rcx(); // b
                    self.pop_rax(); // a
                    self.emit_eq_values(e, a, b, frame, aliases)?;
                    if op == "<>" {
                        self.b.extend(&[0x48, 0x83, 0xF0, 0x01]); // xor rax, 1
                    }
                } else if (op == "==" || op == "<>")
                    && (is_real_or_none_ty(&a.ty(), aliases)
                        || is_real_or_none_ty(&b.ty(), aliases)
                        || paired_tag_read(a, frame, aliases)
                        || paired_tag_read(b, frame, aliases)
                        || cap_tagged_var(a, frame)
                        || cap_tagged_var(b, frame)
                        || num_kind_eff(&eff_ty(a, frame, aliases), aliases) == 1
                        || num_kind_eff(&eff_ty(b, frame, aliases), aliases) == 1
                        || ((presence_tagged_reg(a, frame, aliases)
                            || presence_tagged_reg(b, frame, aliases)
                            || sentinel_operand(a, frame, aliases)
                            || sentinel_operand(b, frame, aliases))
                            && (can_absent(a, frame, aliases)
                                || can_absent(b, frame, aliases)))
                        || bool_mix_eq_route(a, b, frame, aliases))
                {
                    // sin return: el envoltorio empuja el rax final
                    self.emit_eq_presence(e, op, a, b, frame, ctx, aliases)?;
                } else if matches!(op.as_str(), "<" | "<=" | ">" | ">=")
                    && bool_mix_ord_route(a, b, frame, aliases)
                {
                    // orden con union Bool+escalar: el Bool cuenta
                    // como su payload 0/1 (semantica del espec);
                    // va antes que la ruta etiquetada numerica
                    self.emit_bool_mix_ord(e, op, a, b, frame, ctx, aliases)?;
                } else if matches!(
                    op.as_str(),
                    "+" | "-" | "*" | "/" | "%" | "<" | "<=" | ">" | ">="
                ) && (paired_tag_read(a, frame, aliases)
                    || paired_tag_read(b, frame, aliases)
                    || cap_tagged_var(a, frame)
                    || cap_tagged_var(b, frame)
                    || tagged_real(a, frame, aliases).is_some()
                    || tagged_real(b, frame, aliases).is_some()
                    || ((presence_tagged_reg(a, frame, aliases)
                        || presence_tagged_reg(b, frame, aliases))
                        && (can_absent(a, frame, aliases)
                            || can_absent(b, frame, aliases))))
                {
                    self.emit_bin_tagged(e, op, a, b, frame, ctx, aliases)?;
                } else if matches!(op.as_str(), "<" | "<=" | ">" | ">=")
                    && (num_kind_eff(&eff_ty(a, frame, aliases), aliases) == 1
                        || num_kind_eff(&eff_ty(b, frame, aliases), aliases) == 1)
                {
                    // orden estatico numerico (p. ej. literales
                    // 9007199254740993 > 9007199254740992.0): la
                    // comparacion exacta vive en la ruta con tags
                    self.emit_bin_tagged(e, op, a, b, frame, ctx, aliases)?;
                } else {
                    self.emit(a, frame, ctx, aliases)?;
                    self.emit(b, frame, ctx, aliases)?;
                    self.pop_rcx(); // b
                    self.pop_rax(); // a
                    self.binop(e, op, a, b, frame, ctx, aliases)?;
                }
            }
            Kind::Un { a } => {
                self.emit(a, frame, ctx, aliases)?;
                self.pop_rax();
                self.test_rax();
                self.setcc_al(4); // sete: not
                self.movzx_rax_al();
            }
            Kind::Neg { a } => {
                self.emit(a, frame, ctx, aliases)?;
                self.pop_rax();
                if is_real_ty(&a.ty(), aliases) {
                    if let Some(toff) = tagged_real(a, frame, aliases) {
                        let int_l = self.label();
                        let done_l = self.label();
                        self.load_rbp(toff, Reg::Rcx);
                        self.b.extend(&[0x48, 0x85, 0xC9]); // test rcx, rcx
                        self.jcc(4, &int_l); // je: forma entera (tag)
                        self.movabs_rcx_imm(i64::MIN);
                        self.b.extend(&[0x48, 0x31, 0xC8]); // xor rax, rcx
                        self.jmp(&done_l);
                        self.mark(&int_l);
                        let fail = self.new_fail(
                            &format!(
                                "overflow: -({}) does not fit Int64 (line {})",
                                i64::MIN, e.line
                            ),
                            ctx.upto,
                        );
                        self.cmp_rax_imm(i64::MIN);
                        self.jcc(4, &fail); // je: INT64_MIN
                        self.b.extend(&[0x48, 0xF7, 0xD8]); // neg rax
                        self.mark(&done_l);
                    } else if rcx_tagged(a, frame, aliases) {
                        // tag del retorno en rcx: se conserva en la
                        // pila durante la negacion y vuelve a rcx
                        let int_l = self.label();
                        let done_l = self.label();
                        self.b.push(0x51); // push rcx (tag)
                        self.b.extend(&[0x48, 0x85, 0xC9]); // test rcx, rcx
                        self.jcc(4, &int_l); // je: forma entera (tag)
                        self.movabs_rcx_imm(i64::MIN);
                        self.b.extend(&[0x48, 0x31, 0xC8]); // xor rax, rcx
                        self.jmp(&done_l);
                        self.mark(&int_l);
                        let fail = self.new_fail(
                            &format!(
                                "overflow: -({}) does not fit Int64 (line {})",
                                i64::MIN, e.line
                            ),
                            ctx.upto,
                        );
                        self.cmp_rax_imm(i64::MIN);
                        self.jcc(4, &fail); // je: INT64_MIN
                        self.b.extend(&[0x48, 0xF7, 0xD8]); // neg rax
                        self.mark(&done_l);
                        self.b.push(0x59); // pop rcx (tag)
                    } else {
                    match form_of(a, frame) {
                        NumForm::Float => {
                            // bits f64 puros: voltear el signo
                            self.movabs_rcx_imm(i64::MIN);
                            self.b.extend(&[0x48, 0x31, 0xC8]); // xor rax, rcx
                        }
                        NumForm::Int => {
                            // forma entera conocida: negacion entera
                            // con el mismo overflow que el espec
                            let fail = self.new_fail(
                                &format!(
                                    "overflow: -({}) does not fit Int64 (line {})",
                                    i64::MIN, e.line
                                ),
                                ctx.upto,
                            );
                            self.cmp_rax_imm(i64::MIN);
                            self.jcc(4, &fail); // je: INT64_MIN
                            self.b.extend(&[0x48, 0xF7, 0xD8]); // neg rax
                        }
                        NumForm::Unknown => {
                            if may_intform(a, aliases) {
                                // forma entera cruda: negacion entera;
                                // si no, el bit de signo sobre los bits f64
                                let int_l = self.label();
                                let done_l = self.label();
                                self.jcc_intform(0, &int_l);
                                self.movabs_rcx_imm(i64::MIN);
                                self.b.extend(&[0x48, 0x31, 0xC8]); // xor rax, rcx
                                self.jmp(&done_l);
                                self.mark(&int_l);
                                self.b.extend(&[0x48, 0xF7, 0xD8]); // neg rax
                                self.mark(&done_l);
                            } else {
                                self.movabs_rcx_imm(i64::MIN);
                                self.b.extend(&[0x48, 0x31, 0xC8]); // xor rax, rcx
                            }
                        }
                    }
                    }
                } else {
                    // -INT64_MIN no cabe en Int64: mismo overflow de runtime
                    // que el espec (como en binop), nunca envoltura silenciosa.
                    let fail = self.new_fail(
                        &format!(
                            "overflow: -({}) does not fit Int64 (line {})",
                            i64::MIN, e.line
                        ),
                        ctx.upto,
                    );
                    self.cmp_rax_imm(i64::MIN);
                    self.jcc(4, &fail); // je: INT64_MIN
                    self.b.extend(&[0x48, 0xF7, 0xD8]); // neg rax
                }
            }
            Kind::In { a, ty } => match e.infold.get() {
                Some(true) => self.mov_rax_imm32(1),
                Some(false) => self.mov_rax_imm32(0),
                None => {
                    self.emit(a, frame, ctx, aliases)?;
                    self.pop_rax();
                    self.emit_tag_for(a, frame, aliases);
                    let ht = a.ty();
                    self.emit_fits_h(Reg::Rax, ty, Some(&ht), Some(&ht), frame, ctx, aliases)?;
                }
            },
            Kind::Index { a, idx } => {
                self.emit(a, frame, ctx, aliases)?;
                self.emit(idx, frame, ctx, aliases)?;
                self.emit_tag_for(idx, frame, aliases);
                self.b.extend(&[0x51]); // push rcx = tag de la clave
                self.b.extend(&[0x41, 0x58]); // pop r8 = tag clave
                self.pop_rcx(); // indice
                self.pop_rax(); // puntero [len][elems]
                if matches!(resolve(&eff_ty(a, frame, aliases), aliases), Ty::Map(..)) {
                    // m[clave]: valor o none si la clave falta (la
                    // clave sale del tipo declarado del contenedor,
                    // no del ensanchado: `[Int | none: _]` no es
                    // `[Int: _]`)
                    let kt = match resolve(&eff_ty(a, frame, aliases), aliases) {
                        Ty::Map(k, ..) => (*k).clone(),
                        _ => unreachable!(),
                    };
                    self.emit_map_get(
                        e,
                        &kt,
                        map_paired(&eff_ty(a, frame, aliases), aliases),
                        aliases,
                        false,
                    )?;
                } else {
                // el fallo: mensaje estatico si la lista es un literal
                // (largo conocido); si no, helper con el largo real.
                let const_n = match &a.kind {
                    Kind::List { elems } => Some(elems.len() as i64),
                    _ => None,
                };
                let fail = match const_n {
                    Some(n) => self.new_fail(
                        &format!(
                            "index {} out of range for list of length {n} (line {})",
                            const_eval(idx)
                                .map(|v| v.fmt())
                                .unwrap_or_else(|| "?".into()),
                            e.line
                        ),
                        ctx.upto,
                    ),
                    None => self.label(), // se marca tras el codigo de exito
                };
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
                let paired = list_paired(&eff_ty(a, frame, aliases), aliases);
                self.b.extend(&[0x49, 0xC1, 0xE2, if paired { 0x04 } else { 0x03 }]); // shl r10, 3|4
                self.b.extend(&[0x4E, 0x8D, 0x44, 0x10, 0x08]); // lea r8,[rax+r10+8]
                if paired {
                    // el tag del elemento queda en rcx (rcx_tagged);
                    // se lee antes que el payload destruya la direccion
                    self.b.extend(&[0x49, 0x8B, 0x48, 0x08]); // mov rcx,[r8+8]
                }
                self.b.extend(&[0x4D, 0x8B, 0x00]); // mov r8, [r8]
                self.b.extend(&[0x4C, 0x89, 0xC0]); // mov rax, r8
                if const_n.is_none() {
                    // bloque dinamico: rcx=idx y rdx=n siguen intactos
                    let end = self.label();
                    self.jmp(&end);
                    self.mark(&fail);
                    self.b.extend(&[0x48, 0x89, 0xCF]); // mov rdi, rcx = idx
                    self.b.extend(&[0x48, 0x89, 0xD6]); // mov rsi, rdx = n
                    self.b.extend(&[0x48, 0xC7, 0xC2]); // mov edx, line
                    self.b.extend(&(e.line as i32).to_le_bytes());
                    self.call("fail_index"); // no retorna
                    self.mark(&end);
                }
                }
            }
            Kind::Field { a, name } => {
                self.emit(a, frame, ctx, aliases)?;
                self.pop_rax();
                if name == "len" {
                    let is_text = matches!(
                        resolve(&a.ty(), aliases),
                        Ty::Base(ref b) if b == "Text"
                    );
                    if is_text {
                        self.b.extend(&[0x48, 0x89, 0xC7]); // mov rdi, rax
                        self.call("r_text_len");
                    } else if matches!(resolve(&a.ty(), aliases), Ty::Map(..)) {
                        // [next][cap][len][pares]: el largo va en [rax+16]
                        self.emit_resolve_map(Reg::Rax);
                        self.b.extend(&[0x48, 0x8B, 0x40, 0x10]); // mov rax,[rax+16]
                    } else {
                        self.b.extend(&[0x48, 0x8B, 0x00]); // mov rax, [rax]
                    }
                } else {
                    // layout desde el tipo declarado del base
                    // (el ensanchado pierde el pareo de campos:
                    // `Int | none` -> `Int`, sin tag en rcx)
                    let aty = eff_ty(a, frame, aliases);
                    let sty = if matches!(
                        resolve(&aty, aliases),
                        Ty::Struct(_)
                    ) {
                        aty.clone()
                    } else {
                        a.ty()
                    };
                    let idx = struct_field_index(&sty, name, aliases);
                    let (layout, _) = layout_of_ty(&sty, aliases);
                    let (off, paired) = layout
                        .get(idx)
                        .copied()
                        .unwrap_or((8 + idx as i32 * 8, false));
                    if paired {
                        // el tag queda en rcx (rcx_tagged); se lee
                        // antes que el payload pise rax
                        if (-128..=127).contains(&(off + 8)) {
                            self.b.extend(&[0x48, 0x8B, 0x48, (off + 8) as u8]); // mov rcx,[rax+off+8]
                        } else {
                            self.b.extend(&[0x48, 0x8B, 0x88]);
                            self.b.extend(&(off + 8).to_le_bytes());
                        }
                    }
                    if (-128..=127).contains(&off) {
                        self.b.extend(&[0x48, 0x8B, 0x40, off as u8]);
                    } else {
                        self.b.extend(&[0x48, 0x8B, 0x80]);
                        self.b.extend(&off.to_le_bytes());
                    }
                }
            }
            Kind::Ctor { name, args } => {
                let base = e.slot.get();
                if base == -1 {
                    return Err(internal("slot de ctor sin asignar"));
                }
                let (layout, _) = layout_of_ty(&e.ty(), aliases);
                // palabra 0: id nominal del constructor escrito
                // (la identidad viaja con el valor por cualquier
                // flujo: parametros, contenedores, retornos)
                let cid = self.ctor_id(name);
                self.b.extend(&[0x48, 0xB8]); // movabs rax, id
                self.b.extend(&cid.to_le_bytes());
                self.store_rbp(base, Reg::Rax);
                let ctorfail_l = self.label();
                let mut ctor_pres_check = false;
                let mut ctor_any_check = false;
                for (i, arg) in args.iter().enumerate() {
                    let (_, field_paired) = layout
                        .get(i)
                        .copied()
                        .unwrap_or((8 + 8 * i as i32, false));
                    if !field_paired {
                        // Sin tag de presencia el `none` se
                        // imprimiria `0` en el campo. Conversion
                        // en runtime: presente (tag /= 2) entra
                        // tal cual; ausente cae en el rc 2
                        // honesto tras guardar (el ctor vive en
                        // la pila y todavia no es visible).
                        let v = &arg.v;
                        let presence_risk =
                            ty_admits_none(&v.src_ty_or_ty(), aliases)
                                || ty_admits_none(&v.ty(), aliases)
                                || ty_admits_none(
                                    &eff_ty(v, frame, aliases),
                                    aliases,
                                );
                        if presence_risk
                            && !matches!(v.kind, Kind::Lit(_))
                        {
                            ctor_pres_check = true;
                            ctor_any_check = true;
                        }
                        let ft = match resolve(&e.ty(), aliases) {
                            Ty::Struct(fields) => fields
                                .get(i)
                                .map(|(_, ft)| ft.clone())
                                .unwrap_or_else(|| v.ty()),
                            _ => v.ty(),
                        };
                        if mixed_intform_risk(v, &ft, frame, aliases) {
                            return Err(unsupported(
                                e,
                                "integer-form values in a struct field whose type mixes Real with a pointer type are not compiled yet",
                            ));
                        }
                    }
                    self.emit(&arg.v, frame, ctx, aliases)?;
                    self.pop_rax();
                    if may_be_aggregate(&arg.v.ty(), aliases) {
                        // T-0034: conversion de layout al campo
                        // destino, y copia si el valor no nace
                        // fresco en el sitio (el campo no comparte
                        // heap con su fuente)
                        if let Ty::Struct(fields) =
                            resolve(&e.ty(), aliases)
                        {
                            if let Some((_, ft)) = fields.get(i) {
                                if (layout_differs(&arg.v.ty(), ft, aliases)
                                    || !is_fresh(&arg.v.kind))
                                    && !guard_always_fails(&arg.v, frame, aliases)
                                {
                                    let ft = ft.clone();
                                    self.emit_private_copy(
                                        &arg.v.ty(),
                                        &ft,
                                        frame,
                                        ctx,
                                        aliases,
                                    )?;
                                }
                            }
                        }
                    }
                    let (off, paired) = layout
                        .get(i)
                        .copied()
                        .unwrap_or((8 + 8 * i as i32, false));
                    self.store_rbp(base + off, Reg::Rax);
                    if paired {
                        self.emit_tag_for(&arg.v, frame, aliases);
                        self.store_rbp(base + off + 8, Reg::Rcx);
                    } else if ctor_pres_check {
                        self.emit_tag_for(&arg.v, frame, aliases);
                        self.b.extend(&[0x48, 0x83, 0xF9, 0x02]); // cmp rcx, 2
                        self.jcc(4, &ctorfail_l); // je: ausente
                    }
                    // el chequeo es por argumento: se apaga tras
                    // usarlo (cada campo plano con riesgo chequea
                    // solo su propio valor)
                    ctor_pres_check = false;
                }
                if ctor_any_check {
                    let ctordone_l = self.label();
                    self.jmp(&ctordone_l);
                    self.mark(&ctorfail_l);
                    self.emit_rt_unsupported(
                        "none values in a struct field whose type has no presence tag are not compiled yet",
                    );
                    self.mark(&ctordone_l);
                }
                self.lea_rbp(base, Reg::Rax);
            }
            Kind::List { elems } => {
                // RFC 0004: la lista es un valor fresco en el heap
                // [len][e0]...; cada literal crea su propio arbol.
                // [Real] exacto: pareada (payload, tag) por elemento.
                let paired = list_paired(&e.ty(), aliases);
                if paired {
                    // Literal pareado hacia destino plano con
                    // presencia viva: la guarda del nodo caminaria
                    // el heap pareado y rechazaria rc 1 donde el
                    // espec acepta (imprime el `none`). La copia
                    // de conversion en el sitio destino chequea
                    // cada tag en runtime (presente: paridad;
                    // ausente: rc 2). Sin presencia (o con forma
                    // `Real`, que atiende check_elems) la guarda
                    // queda como estaba.
                    let clear_g = match e.guard.borrow().clone() {
                        Some(gt) => match resolve(&gt, aliases) {
                            Ty::List(get, ..) => {
                                !elem_paired(&get, aliases)
                                    && !sentinel_presence_ty(
                                        &get,
                                        aliases,
                                    )
                                    && elems.iter().any(|x| {
                                        Self::lit_presence_risk(
                                            x, frame, aliases, 0,
                                        )
                                    })
                                    && !elems.iter().any(|x| {
                                        Self::real_bearing(
                                            &x.src_ty_or_ty(),
                                            aliases,
                                            0,
                                        ) || Self::real_bearing(
                                            &x.ty(),
                                            aliases,
                                            0,
                                        ) || Self::real_bearing(
                                            &eff_ty(x, frame, aliases),
                                            aliases,
                                            0,
                                        )
                                    })
                            }
                            _ => false,
                        },
                        None => false,
                    };
                    if clear_g {
                        e.guard.replace(None);
                    }
                }
                if !paired {
                    // Sin parear no hay tags en el heap: un elemento
                    // `none` se imprimiria `0` (salida falsa). El
                    // espec lo acepta y lo imprime `none`: rc 2
                    // honesto. Los literales no-none nunca pierden
                    // nada; el literal `none` lo rechaza la guarda
                    // (rc 1) antes que importar.
                    for x in elems.iter() {
                        let sx = x.src_ty_or_ty();
                        // `src_ty` puede venir injertado contra el
                        // destino sin el `none` (p. ej. el Var de un
                        // `Int | none` reescrito a `Int`); el tipo
                        // propio del nodo conserva la admision.
                        let elem_ty = match resolve(&e.ty(), aliases) {
                            Ty::List(et, ..) => (*et).clone(),
                            _ => x.ty(),
                        };
                        let presence_risk = ty_admits_none(&sx, aliases)
                            || ty_admits_none(&x.ty(), aliases)
                            || ty_admits_none(
                                &eff_ty(x, frame, aliases),
                                aliases,
                            );
                        // centinela (puntero|none): el payload 0
                        // distingue la ausencia sin tag guardado
                        if presence_risk
                            && !matches!(x.kind, Kind::Lit(_))
                            && !sentinel_presence_ty(&elem_ty, aliases)
                        {
                            return Err(unsupported(
                                e,
                                "none values inside a list whose element type has no presence tag are not compiled yet",
                            ));
                        }
                        if mixed_intform_risk(x, &elem_ty, frame, aliases) {
                            return Err(unsupported(
                                e,
                                "integer-form values inside a list whose element type mixes Real with a pointer type are not compiled yet",
                            ));
                        }
                    }
                }
                // Forma `Real` que el layout destino borraria:
                // si un elemento puede traer bits flotantes
                // (tipo estatico Real o union con Real, tambien
                // dentro de un contenedor) y el elemento destino
                // no va pareado, la guarda del nodo caminaria el
                // heap sin tags y un 0.0 colaria como entero por
                // rango (salida falsa). En ese caso cada elemento
                // se chequea con su tag verdadero antes de
                // guardarlo (abajo); al fallar se arma una lista
                // pareada temporal con la forma del origen para
                // el mensaje, y la guarda del nodo ya no corre.
                let dest_elem_ty: Option<Ty> =
                    match resolve(&e.ty(), aliases) {
                        Ty::List(et, ..) => Some((*et).clone()),
                        _ => None,
                    };
                let src_is_list = matches!(
                    resolve(&e.src_ty_or_ty(), aliases),
                    Ty::List(..)
                );
                let parent_checked = ctx.in_guard_lit;
                let check_elems = !paired
                    && src_is_list
                    && (parent_checked || e.guard.borrow().is_some())
                    && dest_elem_ty
                        .as_ref()
                        .map_or(false, |et| !elem_paired(et, aliases))
                    && elems.iter().any(|x| {
                        Self::real_bearing(&x.src_ty_or_ty(), aliases, 0)
                            || Self::real_bearing(&x.ty(), aliases, 0)
                            || Self::real_bearing(
                                &eff_ty(x, frame, aliases),
                                aliases,
                                0,
                            )
                    });
                let saved_in_guard_lit = ctx.in_guard_lit;
                let saved_in_walker_lit = ctx.in_walker_lit;
                if e.guard.borrow().is_some() {
                    ctx.in_guard_lit = true;
                    if !check_elems {
                        ctx.in_walker_lit = true;
                    }
                }
                let stride: i64 = if paired { 16 } else { 8 };
                let n = elems.len() as i64;
                heap_alloc(self, 8 + stride * n);
                self.b.extend(&[0x48, 0xC7, 0x40, 0xF8, 2, 0, 0, 0]); // clase 2 en [rax-8]
                self.b.extend(&[0x48, 0x89, 0xC1]); // mov rcx, rax = dst
                self.b.extend(&[0x48, 0xBA]); // movabs rdx, n
                self.b.extend(&n.to_le_bytes());
                self.b.extend(&[0x48, 0x89, 0x11]); // mov [rcx], rdx
                if n > 0 && check_elems {
                    self.b.extend(&[0x51]); // push rcx = dst
                    for x in elems.iter() {
                        self.emit(x, frame, ctx, aliases)?;
                        self.pop_rax(); // valor
                        // T-0034: copia privada del elemento (ver
                        // el camino normal de la lista).
                        {
                            let src_ty = eff_ty(x, frame, aliases);
                            let dst_ty = dest_elem_ty
                                .clone()
                                .unwrap_or_else(|| src_ty.clone());
                            if (may_be_aggregate(&src_ty, aliases)
                                || may_be_aggregate(&dst_ty, aliases))
                                && !copy_drops_tags(
                                    &src_ty, &dst_ty, aliases)
                                && !is_fresh(&x.kind)
                                && !guard_always_fails(
                                    x, frame, aliases)
                            {
                                self.emit_private_copy(
                                    &src_ty, &dst_ty, frame, ctx,
                                    aliases)?;
                            }
                        }
                        self.emit_tag_for(x, frame, aliases); // rcx = tag
                        self.b.extend(&[0x50]); // push rax = valor
                        self.b.extend(&[0x51]); // push rcx = tag
                    }
                    // pila: dst, v0,t0, ..., vn-1,tn-1 (tag arriba);
                    // elemento i: tag@[rsp+16*(n-1-i)], valor@+8;
                    // dst@[rsp+16n]
                    let fail_l = self.label();
                    let ok_l = self.label();
                    let det = dest_elem_ty.clone().unwrap();
                    for (i, x) in elems.iter().enumerate() {
                        let d = (16 * (n - 1 - i as i64)) as i32;
                        self.load_mem(Reg::Rax, Reg::Rsp, d + 8);
                        self.load_mem(Reg::Rcx, Reg::Rsp, d);
                        let hint = x.src_ty_or_ty();
                        let lay = x.ty();
                        self.emit_fits_h(
                            Reg::Rax,
                            &det,
                            Some(&hint),
                            Some(&lay),
                            frame,
                            ctx,
                            aliases,
                        )?;
                        self.test_rax();
                        self.jcc(4, &fail_l); // je: no pertenece
                    }
                    self.jmp(&ok_l);
                    self.mark(&fail_l);
                    // lista pareada temporal con la forma origen
                    heap_alloc(self, 8 + 16 * n);
                    self.b.extend(&[0x48, 0xC7, 0x40, 0xF8, 2, 0, 0, 0]); // clase 2 en [rax-8]
                    self.b.extend(&[0x48, 0xBA]); // movabs rdx, n
                    self.b.extend(&n.to_le_bytes());
                    self.b.extend(&[0x48, 0x89, 0x10]); // mov [rax], rdx
                    for j in 0..n {
                        let d = (16 * (n - 1 - j)) as i32;
                        self.load_mem(Reg::Rcx, Reg::Rsp, d + 8);
                        self.store_mem(
                            Reg::Rax,
                            Reg::Rcx,
                            (8 + 16 * j) as i32,
                        );
                        self.load_mem(Reg::Rcx, Reg::Rsp, d);
                        self.store_mem(
                            Reg::Rax,
                            Reg::Rcx,
                            (16 + 16 * j) as i32,
                        );
                    }
                    self.mov_r9_rax();
                    let src_r = resolve(&e.src_ty_or_ty(), aliases);
                    register_print_ty(self, &src_r, aliases);
                    let printer = q_printer_for(&src_r, aliases);
                    let dest_g = e
                        .guard
                        .borrow()
                        .clone()
                        .unwrap_or_else(|| e.ty());
                    self.emit_dyn_fail(&printer, &dest_g, e.line, aliases);
                    self.mark(&ok_l);
                    for i in 0..n {
                        let d = (16 * (n - 1 - i)) as i32;
                        self.load_mem(Reg::Rax, Reg::Rsp, d + 8);
                        self.load_mem(
                            Reg::R10,
                            Reg::Rsp,
                            (16 * n) as i32,
                        );
                        self.store_mem(
                            Reg::R10,
                            Reg::Rax,
                            (8 + 8 * i) as i32,
                        );
                    }
                    self.b.extend(&[0x48, 0x81, 0xC4]); // add rsp, 16n
                    self.b.extend(&((16 * n) as i32).to_le_bytes());
                    self.b.extend(&[0x58]); // pop rax = dst
                    // las guardas por elemento ya decidieron
                    e.guard.replace(None);
                } else if n > 0 {
                    self.b.extend(&[0x51]); // push rcx = dst
                    for (i, x) in elems.iter().enumerate() {
                        self.emit(x, frame, ctx, aliases)?;
                        self.pop_rax(); // valor (payload)
                        // T-0034: elemento agregado prestado (no
                        // fresco) entra copiado: el literal no
                        // comparte heap con sus fuentes.
                        {
                            let src_ty = eff_ty(x, frame, aliases);
                            let dst_ty = dest_elem_ty
                                .clone()
                                .unwrap_or_else(|| src_ty.clone());
                            if (may_be_aggregate(&src_ty, aliases)
                                || may_be_aggregate(&dst_ty, aliases))
                                && !copy_drops_tags(
                                    &src_ty, &dst_ty, aliases)
                                && !is_fresh(&x.kind)
                                && !guard_always_fails(
                                    x, frame, aliases)
                            {
                                self.emit_private_copy(
                                    &src_ty, &dst_ty, frame, ctx,
                                    aliases)?;
                            }
                        }
                        if paired {
                            // dst en r10 (rcx queda para el tag)
                            self.b.extend(&[0x4C, 0x8B, 0x14, 0x24]); // mov r10,[rsp]
                            let off = (8 + 16 * i) as i32;
                            self.b.extend(&[0x49, 0x89, 0x82]); // mov [r10+off],rax
                            self.b.extend(&off.to_le_bytes());
                            self.emit_tag_for(x, frame, aliases); // rcx = tag
                            // la ruta Unknown de emit_tag_for pisa r10:
                            // recargar el destino desde la pila
                            self.b.extend(&[0x4C, 0x8B, 0x14, 0x24]); // mov r10,[rsp]
                            self.b.extend(&[0x49, 0x89, 0x8A]); // mov [r10+off+8],rcx
                            self.b.extend(&(off + 8).to_le_bytes());
                        } else {
                            self.b.extend(&[0x48, 0x8B, 0x0C, 0x24]); // mov rcx,[rsp]
                            let off = (8 + 8 * i) as i32;
                            if (-128..=127).contains(&off) {
                                self.b.extend(&[0x48, 0x89, 0x41, off as u8]);
                            } else {
                                self.b.extend(&[0x48, 0x89, 0x81]);
                                self.b.extend(&off.to_le_bytes());
                            }
                        }
                    }
                    self.b.extend(&[0x58]); // pop rax = dst
                } else {
                    // dst ya esta en rax desde heap_alloc
                }
                ctx.in_guard_lit = saved_in_guard_lit;
                ctx.in_walker_lit = saved_in_walker_lit;
                // el valor queda en rax; el cierre de emit() lo empuja
            }
            Kind::Map { pairs } => {
                // [next][cap][n][k0][v0]... en el heap; cada par entra
                // por q_mapset_<ktag> (reemplaza si la clave ya existe).
                let kt = match resolve(&e.ty(), aliases) {
                    Ty::Map(k, ..) => (*k).clone(),
                    _ => pairs
                        .first()
                        .map(|(k, _)| k.ty())
                        .unwrap_or_else(|| Ty::Base("Int".into())),
                };
                let paired_v = map_paired(&e.ty(), aliases);
                let paired_k = map_key_paired(&kt, aliases);
                if !paired_v {
                    // Sin tag de presencia el valor `none` se
                    // imprimiria `0` (salida falsa), como en las
                    // listas sin parear: rc 2 honesto.
                    for (_, v) in pairs.iter() {
                        let vt = match resolve(&e.ty(), aliases) {
                            Ty::Map(_, v, ..) => (*v).clone(),
                            _ => v.ty(),
                        };
                        let presence_risk =
                            ty_admits_none(&v.src_ty_or_ty(), aliases)
                                || ty_admits_none(&v.ty(), aliases)
                                || ty_admits_none(
                                    &eff_ty(v, frame, aliases),
                                    aliases,
                                );
                        if presence_risk
                            && !matches!(v.kind, Kind::Lit(_))
                            && !sentinel_presence_ty(&vt, aliases)
                        {
                            return Err(unsupported(
                                e,
                                "none values in a map whose value type has no presence tag are not compiled yet",
                            ));
                        }
                        if mixed_intform_risk(v, &vt, frame, aliases) {
                            return Err(unsupported(
                                e,
                                "integer-form values in a map whose value type mixes Real with a pointer type are not compiled yet",
                            ));
                        }
                    }
                }
                if mixed_real_ptr(&kt, aliases).is_some() {
                    for (k, _) in pairs.iter() {
                        if mixed_intform_risk(k, &kt, frame, aliases) {
                            return Err(unsupported(
                                e,
                                "integer-form values as keys of a map whose key type mixes Real with a pointer type are not compiled yet",
                            ));
                        }
                    }
                }
                let parent_checked = ctx.in_guard_lit;
                // Clave con forma `Real` en un mapa de clave
                // simple: el espec la acepta (si es entera) y la
                // conserva al imprimir (`[0.0: 1]`); sin ktag
                // guardado la forma flotante se pierde en
                // silencio. Conversion en runtime (residual f1):
                // clave con tag 0 (entero) entra por el setter
                // plano tal cual; con tag 1 (flotante) no hay
                // representacion fiel sin ktag: rc 2 honesto de
                // runtime, chequeado por par en el build.
                let key_check = !paired_k
                    && (parent_checked || e.guard.borrow().is_some())
                    && pairs.iter().any(|(k, _)| {
                        Self::real_bearing(&k.src_ty_or_ty(), aliases, 0)
                            || Self::real_bearing(&k.ty(), aliases, 0)
                            || Self::real_bearing(
                                &eff_ty(k, frame, aliases),
                                aliases,
                                0,
                            )
                    });
                let keyfail_l = if key_check {
                    Some(self.label())
                } else {
                    None
                };
                if paired_v {
                    // Igual que en listas: literal pareado hacia
                    // destino plano con presencia viva en los
                    // valores. La guarda caminaria tags y
                    // rechazaria rc 1 donde el espec acepta; la
                    // copia de conversion chequea en runtime.
                    // Con claves/valores `Real` no se toca (los
                    // atienden key_check y check_vals).
                    let clear_g = match e.guard.borrow().clone() {
                        Some(gt) => match resolve(&gt, aliases) {
                            Ty::Map(_, gv, ..) => {
                                !elem_paired(&gv, aliases)
                                    && !sentinel_presence_ty(
                                        &gv,
                                        aliases,
                                    )
                                    && pairs.iter().any(|(_, v)| {
                                        Self::lit_presence_risk(
                                            v, frame, aliases, 0,
                                        )
                                    })
                                    && !pairs.iter().any(|(k, v)| {
                                        Self::real_bearing(
                                            &k.src_ty_or_ty(),
                                            aliases,
                                            0,
                                        )
                                            || Self::real_bearing(
                                                &k.ty(),
                                                aliases,
                                                0,
                                            )
                                            || Self::real_bearing(
                                                &eff_ty(k, frame, aliases),
                                                aliases,
                                                0,
                                            )
                                            || Self::real_bearing(
                                                &v.src_ty_or_ty(),
                                                aliases,
                                                0,
                                            )
                                            || Self::real_bearing(
                                                &v.ty(),
                                                aliases,
                                                0,
                                            )
                                            || Self::real_bearing(
                                                &eff_ty(v, frame, aliases),
                                                aliases,
                                                0,
                                            )
                                    })
                            }
                            _ => false,
                        },
                        None => false,
                    };
                    if clear_g {
                        e.guard.replace(None);
                    }
                }
                // Valores con forma `Real` hacia un valor destino
                // simple: como en las listas (ver el literal de
                // lista), se chequean con su tag verdadero antes
                // de insertar; al fallar, un mapa temporal en la
                // forma origen alimenta el mensaje.
                let dest_val_ty: Option<Ty> =
                    match resolve(&e.ty(), aliases) {
                        Ty::Map(_, vt, ..) => Some((*vt).clone()),
                        _ => None,
                    };
                let src_is_map = matches!(
                    resolve(&e.src_ty_or_ty(), aliases),
                    Ty::Map(..)
                );
                let check_vals = !paired_v
                    && src_is_map
                    && dest_val_ty
                        .as_ref()
                        .map_or(false, |vt| !elem_paired(vt, aliases))
                    && pairs.iter().any(|(_, v)| {
                        Self::real_bearing(&v.src_ty_or_ty(), aliases, 0)
                            || Self::real_bearing(&v.ty(), aliases, 0)
                            || Self::real_bearing(
                                &eff_ty(v, frame, aliases),
                                aliases,
                                0,
                            )
                    });
                let vt_lit = match resolve(&e.ty(), aliases) {
                    Ty::Map(_, v, ..) => (*v).clone(),
                    _ => Ty::Base("Int".into()),
                };
                let setter = self.register_map_setter(
                    &kt, &vt_lit, paired_v, paired_k, e, aliases,
                )?;
                let npair = pairs.len() as i64;
                heap_alloc(
                    self,
                    24 + map_stride(paired_v, paired_k) * npair,
                );
                // clase Map con su forma (5 | id<<8)
                let vt_of = match resolve(&e.ty(), aliases) {
                    Ty::Map(_, v, ..) => (*v).clone(),
                    _ => Ty::Base("Int".into()),
                };
                let sid = self.map_shape_id(&kt, &vt_of, paired_k, paired_v, aliases);
                let cw5: i32 = 5 | ((sid as i32) << 8);
                self.b.extend(&[0x48, 0xC7, 0x40, 0xF8]);
                self.b.extend(&cw5.to_le_bytes());

                // [rax] = rax (vigente); [rax+8] = capacidad = npair;
                // [rax+16] = 0 (largo)
                self.b.extend(&[0x48, 0x89, 0xC1]); // mov rcx, rax
                self.b.extend(&[0x48, 0x89, 0x08]); // mov [rax], rcx
                self.b.extend(&[0x48, 0xC7, 0x40, 0x08]); // mov qword [rax+8], imm32
                self.b.extend(&(npair as i32).to_le_bytes());
                self.b.extend(&[0x48, 0xC7, 0x40, 0x10, 0x00, 0x00, 0x00, 0x00]);
                let saved_in_guard_lit = ctx.in_guard_lit;
                let saved_in_walker_lit = ctx.in_walker_lit;
                if e.guard.borrow().is_some() {
                    ctx.in_guard_lit = true;
                    if !check_vals && !key_check {
                        ctx.in_walker_lit = true;
                    }
                }
                if npair > 0 && check_vals {
                    self.b.extend(&[0x50]); // push rax = dst
                    for (k, v) in pairs.iter() {
                        self.emit(k, frame, ctx, aliases)?;
                        self.pop_rax(); // clave
                        self.emit_tag_for(k, frame, aliases);
                        self.b.extend(&[0x50]); // push rax = clave
                        self.b.extend(&[0x51]); // push rcx = ktag
                        self.emit(v, frame, ctx, aliases)?;
                        self.pop_rax(); // valor
                        // T-0034: copia privada del valor (como en
                        // el camino normal del mapa).
                        {
                            let src_ty = eff_ty(v, frame, aliases);
                            let dst_ty = dest_val_ty
                                .clone()
                                .unwrap_or_else(|| src_ty.clone());
                            if (may_be_aggregate(&src_ty, aliases)
                                || may_be_aggregate(&dst_ty, aliases))
                                && !copy_drops_tags(
                                    &src_ty, &dst_ty, aliases)
                                && !is_fresh(&v.kind)
                                && !guard_always_fails(
                                    v, frame, aliases)
                            {
                                self.emit_private_copy(
                                    &src_ty, &dst_ty, frame, ctx,
                                    aliases)?;
                            }
                        }
                        self.emit_tag_for(v, frame, aliases);
                        self.b.extend(&[0x50]); // push rax = valor
                        self.b.extend(&[0x51]); // push rcx = vtag
                    }
                    // pila: dst, [k,kt,v,vt] por par (vt arriba);
                    // par i: vt@[rsp+32*(m-1-i)], v@+8, kt@+16,
                    // k@+24; dst@[rsp+32m]
                    if let Some(fl) = &keyfail_l {
                        for i in 0..npair {
                            let d = (32 * (npair - 1 - i)) as i32;
                            self.load_mem(Reg::Rcx, Reg::Rsp, d + 16);
                            self.b.extend(&[0x48, 0x83, 0xF9, 0x00]); // cmp rcx, 0
                            self.jcc(5, fl); // jne: forma flotante
                        }
                    }
                    let fail_l = self.label();
                    let ok_l = self.label();
                    let dvt = dest_val_ty.clone().unwrap();
                    for (i, (_, v)) in pairs.iter().enumerate() {
                        let d = (32 * (npair - 1 - i as i64)) as i32;
                        self.load_mem(Reg::Rax, Reg::Rsp, d + 8);
                        self.load_mem(Reg::Rcx, Reg::Rsp, d);
                        let hint = v.src_ty_or_ty();
                        let lay = v.ty();
                        self.emit_fits_h(
                            Reg::Rax,
                            &dvt,
                            Some(&hint),
                            Some(&lay),
                            frame,
                            ctx,
                            aliases,
                        )?;
                        self.test_rax();
                        self.jcc(4, &fail_l); // je: no pertenece
                    }
                    self.jmp(&ok_l);
                    self.mark(&fail_l);
                    // mapa temporal en la forma origen
                    let src_r = resolve(&e.src_ty_or_ty(), aliases);
                    let (skt, svt_s, paired_v_s, paired_k_s) = match &src_r {
                        Ty::Map(sk, sv, ..) => (
                            (**sk).clone(),
                            (**sv).clone(),
                            map_paired(&src_r, aliases),
                            map_key_paired(sk, aliases),
                        ),
                        _ => unreachable!(),
                    };
                    let setter_s = self.register_map_setter(
                        &skt, &svt_s, paired_v_s, paired_k_s, e, aliases,
                    )?;
                    heap_alloc(
                        self,
                        24 + map_stride(paired_v_s, paired_k_s) * npair,
                    );
                    self.b.extend(&[0x48, 0x89, 0xC1]); // mov rcx, rax
                    self.b.extend(&[0x48, 0x89, 0x08]); // mov [rax], rcx
                    self.b.extend(&[0x48, 0xC7, 0x40, 0x08]);
                    self.b.extend(&(npair as i32).to_le_bytes());
                    self.b.extend(
                        &[0x48, 0xC7, 0x40, 0x10, 0x00, 0x00, 0x00, 0x00],
                    );
                    self.b.extend(&[0x50]); // push rax = temporal
                    for i in 0..npair {
                        // slots desplazados por el push temporal (+8)
                        let d = (32 * (npair - 1 - i)) as i32 + 8;
                        self.load_mem(Reg::Rdi, Reg::Rsp, 0);
                        self.load_mem(Reg::Rsi, Reg::Rsp, d + 24);
                        self.load_mem(Reg::Rdx, Reg::Rsp, d + 8);
                        if paired_v_s {
                            self.load_mem(Reg::Rcx, Reg::Rsp, d);
                        }
                        if paired_k_s {
                            self.load_mem(Reg::R8, Reg::Rsp, d + 16);
                        }
                        self.call(&setter_s);
                        self.b.extend(&[0x48, 0x89, 0x04, 0x24]); // [rsp]=rax
                    }
                    self.pop_rax();
                    self.mov_r9_rax();
                    register_print_ty(self, &src_r, aliases);
                    let printer = q_printer_for(&src_r, aliases);
                    let dest_g = e
                        .guard
                        .borrow()
                        .clone()
                        .unwrap_or_else(|| e.ty());
                    self.emit_dyn_fail(&printer, &dest_g, e.line, aliases);
                    self.mark(&ok_l);
                    for i in 0..npair {
                        let d = (32 * (npair - 1 - i)) as i32;
                        self.load_mem(
                            Reg::Rdi,
                            Reg::Rsp,
                            (32 * npair) as i32,
                        );
                        self.load_mem(Reg::Rsi, Reg::Rsp, d + 24);
                        self.load_mem(Reg::Rdx, Reg::Rsp, d + 8);
                        if paired_k {
                            self.load_mem(Reg::R8, Reg::Rsp, d + 16);
                        }
                        self.call(&setter);
                        self.store_mem(
                            Reg::Rsp,
                            Reg::Rax,
                            (32 * npair) as i32,
                        );
                    }
                    self.b.extend(&[0x48, 0x81, 0xC4]); // add rsp, 32m
                    self.b.extend(&((32 * npair) as i32).to_le_bytes());
                    self.b.extend(&[0x58]); // pop rax = dst
                    // las guardas por valor ya decidieron
                    e.guard.replace(None);
                } else if npair > 0 {
                    self.b.extend(&[0x50]); // push rax = dst
                    for (k, v) in pairs.iter() {
                        self.emit(k, frame, ctx, aliases)?;
                        self.pop_rax();
                        if paired_k {
                            // tag de la clave tras emitirla (emit(v)
                            // pisa rcx): slot propio bajo la clave
                            self.emit_tag_for(k, frame, aliases);
                            self.b.extend(&[0x51]); // push tag clave
                        } else if let Some(fl) = &keyfail_l {
                            // clave simple: forma flotante (tag 1)
                            // no representable -> rc 2 de runtime
                            self.emit_tag_for(k, frame, aliases);
                            self.b.extend(&[0x48, 0x83, 0xF9, 0x00]); // cmp rcx, 0
                            self.jcc(5, fl); // jne: forma flotante
                        }
                        self.b.extend(&[0x50]); // push clave
                        self.emit(v, frame, ctx, aliases)?;
                        self.pop_rax();
                        // T-0034: valor agregado prestado entra
                        // copiado (como en las listas).
                        {
                            let src_ty = eff_ty(v, frame, aliases);
                            let dst_ty = dest_val_ty
                                .clone()
                                .unwrap_or_else(|| src_ty.clone());
                            if (may_be_aggregate(&src_ty, aliases)
                                || may_be_aggregate(&dst_ty, aliases))
                                && !copy_drops_tags(
                                    &src_ty, &dst_ty, aliases)
                                && !is_fresh(&v.kind)
                                && !guard_always_fails(
                                    v, frame, aliases)
                            {
                                self.emit_private_copy(
                                    &src_ty, &dst_ty, frame, ctx,
                                    aliases)?;
                            }
                        }
                        if paired_v && !paired_k {
                            // tag en rcx (emit_tag_for no depende del
                            // destino, que vive en la pila)
                            self.emit_tag_for(v, frame, aliases);
                            self.b.extend(&[0x51]); // push tag
                            self.b.extend(&[0x50]); // push valor: [val][tag][key][dst]
                            self.b.extend(&[0x48, 0x8B, 0x14, 0x24]); // rdx,[rsp]
                            self.b.extend(&[0x48, 0x8B, 0x4C, 0x24, 0x08]); // rcx,[rsp+8]
                            self.b.extend(&[0x48, 0x8B, 0x74, 0x24, 0x10]); // rsi,[rsp+16]
                            self.b.extend(&[0x48, 0x8B, 0x7C, 0x24, 0x18]); // rdi,[rsp+24]
                            self.call(&setter);
                            self.b.extend(&[0x48, 0x89, 0x44, 0x24, 0x18]); // [rsp+24]=rax
                            self.b.extend(&[0x48, 0x83, 0xC4, 0x18]); // add rsp, 24 (queda dst)
                        } else if paired_k {
                            // [val][vtag?][clave][ktag][dst]: ktag en r8
                            if paired_v {
                                self.emit_tag_for(v, frame, aliases);
                                self.b.extend(&[0x51]); // push vtag
                                self.b.extend(&[0x50]); // push valor: [val][vtag][clave][ktag][dst]
                                self.b.extend(&[0x48, 0x8B, 0x14, 0x24]); // rdx,[rsp]
                                self.b.extend(&[0x48, 0x8B, 0x4C, 0x24, 0x08]); // rcx,[rsp+8]
                                self.b.extend(&[0x48, 0x8B, 0x74, 0x24, 0x10]); // rsi,[rsp+16]
                                self.b.extend(&[0x4C, 0x8B, 0x44, 0x24, 0x18]); // r8,[rsp+24]
                                self.b.extend(&[0x48, 0x8B, 0x7C, 0x24, 0x20]); // rdi,[rsp+32]
                                self.call(&setter);
                                self.b.extend(&[0x48, 0x89, 0x44, 0x24, 0x20]); // [rsp+32]=rax
                                self.b.extend(&[0x48, 0x83, 0xC4, 0x20]); // add rsp, 32 (queda dst)
                            } else {
                                self.b.extend(&[0x50]); // push valor: [val][clave][ktag][dst]
                                self.b.extend(&[0x48, 0x8B, 0x14, 0x24]); // mov rdx,[rsp]
                                self.b.extend(&[0x48, 0x8B, 0x74, 0x24, 0x08]); // rsi,[rsp+8]
                                self.b.extend(&[0x4C, 0x8B, 0x44, 0x24, 0x10]); // r8,[rsp+16]
                                self.b.extend(&[0x48, 0x8B, 0x7C, 0x24, 0x18]); // rdi,[rsp+24]
                                self.call(&setter);
                                self.b.extend(&[0x48, 0x89, 0x44, 0x24, 0x18]); // [rsp+24]=rax
                                self.b.extend(&[0x48, 0x83, 0xC4, 0x18]); // add rsp, 24
                            }
                        } else {
                            self.b.extend(&[0x50]); // push valor: [val][key][dst]
                            self.b.extend(&[0x48, 0x8B, 0x14, 0x24]); // mov rdx,[rsp]
                            self.b.extend(&[0x48, 0x8B, 0x74, 0x24, 0x08]); // rsi,[rsp+8]
                            self.b.extend(&[0x48, 0x8B, 0x7C, 0x24, 0x10]); // rdi,[rsp+16]
                            self.call(&setter);
                            self.b.extend(&[0x48, 0x89, 0x44, 0x24, 0x10]); // [rsp+16]=rax
                            self.b.extend(&[0x48, 0x83, 0xC4, 0x10]); // add rsp, 16
                        }
                    }
                    self.b.extend(&[0x58]); // pop rax = dst
                }
                if let Some(fl) = &keyfail_l {
                    let keydone_l = self.label();
                    self.jmp(&keydone_l);
                    self.mark(fl);
                    self.emit_rt_unsupported(
                        "Real-form keys in a map whose key type has no form tag are not compiled yet",
                    );
                    self.mark(&keydone_l);
                }
                ctx.in_guard_lit = saved_in_guard_lit;
                ctx.in_walker_lit = saved_in_walker_lit;
                // el valor queda en rax; el cierre de emit() lo empuja
            }
            Kind::Call { f, args } => {
                let conc_name = self.conc_builtin_name(f);
                let lib_name = self.lib_builtin_name(f);
                let is_print = matches!(&f.kind, Kind::Var(nm) if nm == "print");
                if let Some(cn) = &conc_name {
                    self.emit_conc(cn, e, args, frame, ctx, aliases)?;
                } else if let Some(ln) = &lib_name {
                    self.emit_lib(ln, e, args, frame, ctx, aliases)?;
                } else if is_print && !ctx.user_print {
                    for (i, arg) in args.iter().enumerate() {
                        if i > 0 {
                            self.call("sp");
                        }
                        let map_get: Option<(&Node, &Node, Ty, Ty)> =
                            match &arg.kind {
                                Kind::Index { a, idx } => {
                                    match resolve(
                                        &eff_ty(a, frame, aliases),
                                        aliases,
                                    ) {
                                        Ty::Map(k, v, ..) => Some((
                                            a,
                                            idx,
                                            (*k).clone(),
                                            (*v).clone(),
                                        )),
                                        _ => None,
                                    }
                                }
                                _ => None,
                            };
                        if let Some((a, idx, kt, vt)) = map_get {
                            // T-0027: print(m[k]) directo conoce la
                            // presencia (rcx) y no pasa por el centinela
                            self.emit(a, frame, ctx, aliases)?;
                            self.emit(idx, frame, ctx, aliases)?;
                            self.emit_tag_for(idx, frame, aliases);
                            self.b.extend(&[0x51]); // push rcx = tag clave
                            self.b.extend(&[0x41, 0x58]); // pop r8 = tag clave
                            self.pop_rcx(); // clave
                            self.pop_rax(); // mapa
                            self.emit_map_get(
                                arg,
                                &kt,
                                elem_paired(&vt, aliases),
                                aliases,
                                true,
                            )?;
                            let absent_l = self.label();
                            let done_l = self.label();
                            self.b.extend(&[0x48, 0x85, 0xC9]); // test rcx, rcx
                            self.jcc(4, &absent_l); // je: clave ausente
                            self.b.extend(&[0x48, 0x89, 0xC7]); // mov rdi, rax
                            register_print_ty(self, &vt, aliases);
                            if elem_paired(&vt, aliases) {
                                // valor pareado: el tag viaja en r8
                                // (rcx lleva la presencia)
                                let int_l = self.label();
                                let fin_l = self.label();
                                if bool_scalar_mix(&vt, aliases) {
                                    // T-0028: tag del valor en r8
                                    // (3 = Bool); rcx lleva la
                                    // presencia de la clave
                                    let none_v = self.label();
                                    let bool_v = self.label();
                                    self.b.extend(&[0x49, 0x83, 0xF8, 0x02]); // cmp r8, 2
                                    self.jcc(4, &none_v); // je: ausente
                                    self.b.extend(&[0x49, 0x83, 0xF8, 0x03]); // cmp r8, 3
                                    self.jcc(4, &bool_v); // je: forma Bool
                                    self.b.extend(&[0x4D, 0x85, 0xC0]); // test r8, r8
                                    self.jcc(4, &int_l); // je: forma entera
                                    self.call("q_real_f");
                                    self.jmp(&fin_l);
                                    self.mark(&bool_v);
                                    self.call("q_bool");
                                    self.jmp(&fin_l);
                                    self.mark(&none_v);
                                    self.call("q_none");
                                    self.jmp(&fin_l);
                                    self.mark(&int_l);
                                    self.call("q_int");
                                    self.mark(&fin_l);
                                } else if let Some(base) = presence_strip(&vt, aliases) {
                                    let none_v = self.label();
                                    self.b.extend(&[0x49, 0x83, 0xF8, 0x02]); // cmp r8, 2
                                    self.jcc(4, &none_v); // je: ausente
                                    let pr = q_printer_for(&base, aliases);
                                    self.call(&pr);
                                    self.jmp(&fin_l);
                                    self.mark(&none_v);
                                    self.call("q_none");
                                    self.mark(&fin_l);
                                } else {
                                    self.b.extend(&[0x4D, 0x85, 0xC0]); // test r8, r8
                                    self.jcc(4, &int_l); // je: forma entera
                                    self.call("q_real_f");
                                    self.jmp(&fin_l);
                                    self.mark(&int_l);
                                    self.call("q_int");
                                    self.mark(&fin_l);
                                }
                            } else {
                                let pr = q_printer_for(&vt, aliases);
                                self.call(&pr);
                            }
                            self.jmp(&done_l);
                            self.mark(&absent_l);
                            self.call("q_none");
                            self.mark(&done_l);
                        } else if matches!(arg.kind, Kind::List { .. }) {
                            emit_print_literal(
                                self, arg, frame, ctx, aliases)?;
                        } else {
                            self.emit(arg, frame, ctx, aliases)?;
                            self.pop_rax();
                            self.b.extend(&[0x48, 0x89, 0xC7]); // mov rdi, rax
                            let arg_eff = eff_ty(arg, frame, aliases);
                            register_print_ty(self, &arg_eff, aliases);
                            let call_ret_tag = rcx_tagged(arg, frame, aliases);
                            if bool_scalar_mix(&arg_eff, aliases) {
                                // T-0028: el tag de forma (3 = Bool,
                                // 2 = ausente cuando admite `none`)
                                // despacha la impresora escalar
                                if let Some(toff) = var_tag_slot(arg, frame)
                                {
                                    self.load_rbp(toff, Reg::Rcx);
                                } else if cap_tagged_var(arg, frame)
                                    || paired_tag_read(arg, frame, aliases)
                                    || call_ret_tag
                                {
                                    // rcx ya lleva el tag tras emitir
                                } else if matches!(
                                    arg.kind,
                                    Kind::Lit(Lit::Bool(_))
                                ) {
                                    self.b.extend(&[0xB9, 0x03, 0x00, 0x00, 0x00]);
                                } else if matches!(
                                    arg.kind,
                                    Kind::Lit(Lit::Int(_))
                                ) {
                                    self.b.extend(&[0x31, 0xC9]); // xor ecx, ecx
                                } else if matches!(
                                    arg.kind,
                                    Kind::Lit(Lit::Float(_))
                                ) {
                                    self.b.extend(&[0xB9, 0x01, 0x00, 0x00, 0x00]);
                                } else {
                                    match form_of(arg, frame) {
                                        NumForm::Int => {
                                            self.b.extend(&[0x31, 0xC9])
                                        }
                                        NumForm::Float => {
                                            self.b.extend(&[0xB9, 0x01, 0x00, 0x00, 0x00])
                                        }
                                        NumForm::Unknown => {
                                            return Err(unsupported(
                                                arg,
                                                "printing a Bool | Int value without a form tag is not compiled yet",
                                            ));
                                        }
                                    }
                                }
                                let none_l = self.label();
                                let bool_l = self.label();
                                let int_l = self.label();
                                let done_l = self.label();
                                self.b.extend(&[0x48, 0x83, 0xF9, 0x02]); // cmp rcx, 2
                                self.jcc(4, &none_l); // je: ausente
                                self.b.extend(&[0x48, 0x83, 0xF9, 0x03]); // cmp rcx, 3
                                self.jcc(4, &bool_l); // je: forma Bool
                                self.b.extend(&[0x48, 0x85, 0xC9]); // test rcx, rcx
                                self.jcc(4, &int_l); // je: forma entera
                                self.call("q_real_f");
                                self.jmp(&done_l);
                                self.mark(&bool_l);
                                self.call("q_bool");
                                self.jmp(&done_l);
                                self.mark(&none_l);
                                self.call("q_none");
                                self.jmp(&done_l);
                                self.mark(&int_l);
                                self.call("q_int");
                                self.mark(&done_l);
                            } else if let Some(ptr_ty) =
                                mixed_real_ptr(&arg_eff, aliases)
                            {
                                if tagged_real(arg, frame, aliases).is_some()
                                    || call_ret_tag
                                    || matches!(
                                        form_of(arg, frame),
                                        NumForm::Int | NumForm::Float
                                    )
                                {
                                    self.emit_print_mixed_real(
                                        arg, frame, &ptr_ty, aliases,
                                    );
                                } else {
                                    let pr = q_printer_for(&arg_eff, aliases);
                                    self.call(&pr);
                                }
                            } else if call_ret_tag {
                                let int_l = self.label();
                                let done_l = self.label();
                                let none_l = self.label();
                                self.b.extend(&[0x48, 0x83, 0xF9, 0x02]); // cmp rcx, 2 = ausente
                                self.jcc(4, &none_l);
                                if let Some(base) = presence_strip(
                                    &eff_ty(arg, frame, aliases),
                                    aliases,
                                ) {
                                    let pr = q_printer_for(&base, aliases);
                                    self.call(&pr);
                                    self.jmp(&done_l);
                                }
                                self.b.extend(&[0x48, 0x85, 0xC9]); // test rcx, rcx
                                self.jcc(4, &int_l); // je: forma entera (tag)
                                self.call("q_real_f");
                                self.jmp(&done_l);
                                self.mark(&none_l);
                                self.call("q_none");
                                self.jmp(&done_l);
                                self.mark(&int_l);
                                self.call("q_int");
                                self.mark(&done_l);
                            } else if let Some(toff) =
                                tagged_real(arg, frame, aliases)
                            {
                                let int_l = self.label();
                                let done_l = self.label();
                                let none_l = self.label();
                                self.load_rbp(toff, Reg::Rcx);
                                self.b.extend(&[0x48, 0x83, 0xF9, 0x02]); // cmp rcx, 2 = ausente
                                self.jcc(4, &none_l);
                                if let Some(base) = presence_strip(
                                    &eff_ty(arg, frame, aliases),
                                    aliases,
                                ) {
                                    let pr = q_printer_for(&base, aliases);
                                    self.call(&pr);
                                    self.jmp(&done_l);
                                }
                                self.b.extend(&[0x48, 0x85, 0xC9]); // test rcx, rcx
                                self.jcc(4, &int_l); // je: forma entera (tag)
                                self.call("q_real_f");
                                self.jmp(&done_l);
                                self.mark(&none_l);
                                self.call("q_none");
                                self.jmp(&done_l);
                                self.mark(&int_l);
                                self.call("q_int");
                                self.mark(&done_l);
                            } else {
                            let pr = if is_real_ty(&arg_eff, aliases) {
                                match form_of(arg, frame) {
                                    NumForm::Float => "q_real_f".to_string(),
                                    NumForm::Int => "q_int".to_string(),
                                    NumForm::Unknown => {
                                        if !may_intform(arg, aliases) {
                                            "q_real_f".to_string()
                                        } else {
                                            q_printer_for(&arg_eff, aliases)
                                        }
                                    }
                                }
                            } else {
                                q_printer_for(&arg_eff, aliases)
                            };
                            self.call(&pr);
                            }
                        }
                    }
                    self.call("nl");
                    self.mov_rax_imm32(0); // print devuelve none
                } else {
                    // RFC 0004, 4: primero los punteros change (uno por
                    // parametro de firma change; 0 si la llamada no concede),
                    // luego los valores. El j-esimo puntero queda en
                    // [rbp + 16 + 8*np + 8j] para la escritura de regreso.
                    let param_tys = self.call_param_tys(f, aliases);
                    let mut nchg = 0;
                    for arg in args.iter() {
                        if arg.change_sig.get() {
                            nchg += 1;
                        }
                    }
                    let chg: Vec<(usize, &Node)> = args
                        .iter()
                        .enumerate()
                        .filter(|(_, a)| a.change_sig.get())
                        .map(|(i, a)| (i, a))
                        .collect();
                    // `change` etiquetado sobre una captura: el
                    // regreso escribe el tag en [ptr-8] y la region
                    // de tags de la captura no esta adyacente al
                    // payload. Se reserva un par temporal
                    // [tag][payload] en la pila, DEBAJO de la region
                    // de punteros (el disp del callee no lo cuenta),
                    // y al regreso se copia de vuelta a la captura
                    // (foto del espec: el exterior no se entera).
                    let chg_temps: Vec<usize> = chg
                        .iter()
                        .filter(|(ci, a)| {
                            a.change_arg.get()
                                && a.cap_idx.get() >= 0
                                && param_tys.get(*ci).map_or(false, |t| {
                                    tag_candidate(t, aliases)
                                })
                        })
                        .map(|(ci, _)| *ci)
                        .collect();
                    let temp_of = |ci: usize| -> Option<i32> {
                        chg_temps
                            .iter()
                            .position(|c| *c == ci)
                            .map(|k| k as i32)
                    };
                    if !chg_temps.is_empty() {
                        self.b.extend(&[0x48, 0x81, 0xEC]); // sub rsp, 16*npairs
                        self.b.extend(
                            &((16 * chg_temps.len()) as i32).to_le_bytes(),
                        );
                        for (k, &ci) in chg_temps.iter().enumerate() {
                            let arg = &args[ci];
                            let idx = arg.cap_idx.get() as usize;
                            let poff = (8 + 8 * idx) as i32;
                            self.load_rbp(frame.clos, Reg::Rax);
                            self.load_mem(Reg::Rax, Reg::Rax, poff);
                            let has_tag =
                                frame.cap_tags.contains_key(&idx);
                            if !has_tag {
                                self.emit_range_tag_rcx();
                            }
                            self.store_mem(
                                Reg::Rsp,
                                Reg::Rax,
                                (16 * k + 8) as i32,
                            );
                            if has_tag {
                                self.load_rbp(frame.clos, Reg::Rax);
                                self.load_mem(
                                    Reg::Rcx,
                                    Reg::Rax,
                                    cap_tag_off(idx, frame.ncap),
                                );
                            }
                            self.store_mem(
                                Reg::Rsp,
                                Reg::Rcx,
                                (16 * k) as i32,
                            );
                        }
                    }
                    for (rev_i, &(ci, arg)) in
                        chg.iter().rev().enumerate()
                    {
                        if arg.change_arg.get() {
                            // el regreso escribe el tag en [ptr-8]:
                            // solo vale con slot de tag adyacente
                            // (local/parametro); las capturas van por
                            // el par temporal de arriba y las vars
                            // sin slot saldrian con la forma vieja
                            // (falso)
                            let pt_tagged = param_tys
                                .get(ci)
                                .map_or(false, |t| {
                                    tag_candidate(t, aliases)
                                });
                            if pt_tagged
                                && arg.cap_idx.get() < 0
                                && var_tag_slot(arg, frame).is_none()
                            {
                                return Err(unsupported(
                                    arg,
                                    "change writeback of a tagged scalar is not compiled yet",
                                ));
                            }
                            if arg.slot.get() != -1 {
                                let off = arg.slot.get();
                                if (-128..=127).contains(&off) {
                                    self.b.extend(&[0x48, 0x8D, 0x45]); // lea rax,[rbp+d8]
                                    self.b.push(off as u8);
                                } else {
                                    self.b.extend(&[0x48, 0x8D, 0x85]); // lea rax,[rbp+d32]
                                    self.b.extend(&off.to_le_bytes());
                                }
                            } else if arg.cap_idx.get() >= 0 {
                                if let Some(k) = temp_of(ci) {
                                    // par temporal: el payload vive en
                                    // [rsp + 16k + 8 + 8*rev_i] (cada
                                    // puntero ya empujado bajo el par
                                    // desplaza rsp 8 mas)
                                    self.lea_mem(
                                        Reg::Rax,
                                        Reg::Rsp,
                                        16 * k + 8 + 8 * (rev_i as i32),
                                    );
                                } else {
                                    self.load_rbp(frame.clos, Reg::Rax);
                                    let off =
                                        (8 + 8 * arg.cap_idx.get()) as u8;
                                    self.b.extend(&[0x48, 0x8D, 0x40, off]); // lea rax,[rax+off]
                                }
                            } else {
                                return Err(internal("change sin slot"));
                            }
                            self.push_rax();
                        } else {
                            // firma change sin change en la llamada: sin vista
                            // (el valor se copia abajo; spec cpy)
                            self.mov_rax_imm32(0);
                            self.push_rax();
                        }
                    }
                    // valores de los argumentos (izq. a der.); los agregados de
                    // un change no concedido se copian (spec: cpy(av))
                    let tagged_args: Vec<bool> =
                        args.iter().enumerate().map(|(i, _)| {
                            param_tys
                                .get(i)
                                .map_or(false, |t| tag_candidate(t, aliases))
                        }).collect();
                    for (i, arg) in args.iter().enumerate() {
                        if arg.change_sig.get()
                            && !arg.change_arg.get()
                            && may_be_aggregate(&arg.ty(), aliases)
                        {
                            self.emit(arg, frame, ctx, aliases)?;
                            self.pop_rax();
                            let dst_ty = param_tys
                                .get(i)
                                .cloned()
                                .unwrap_or_else(|| arg.ty());
                            let src_ty = eff_ty(arg, frame, aliases);
                            if !guard_always_fails(arg, frame, aliases) {
                                self.emit_private_copy(
                                    &src_ty,
                                    &dst_ty,
                                    frame,
                                    ctx,
                                    aliases,
                                )?;
                            }
                            self.push_rax();
                        } else {
                            self.emit(arg, frame, ctx, aliases)?;
                            if is_aggregate(&arg.ty(), aliases) {
                                if let Some(pt) = param_tys.get(i) {
                                    if layout_differs(&eff_ty(arg, frame, aliases), pt, aliases)
                                        && !guard_always_fails(arg, frame, aliases)
                                    {
                                        self.pop_rax();
                                        let src_ty = eff_ty(arg, frame, aliases);
                                        self.emit_copy_to(
                                            &src_ty,
                                            pt,
                                            frame,
                                            ctx,
                                            aliases,
                                        )?;
                                        self.push_rax();
                                    }
                                }
                            }
                            if let Some(pt) = param_tys.get(i) {
                                if !ty_admits_none(pt, aliases)
                                    && ty_admits_none(
                                        &eff_ty(arg, frame, aliases),
                                        aliases,
                                    )
                                {
                                    // parametro sin `none`: un
                                    // `none` en vivo se imprimiria
                                    // `0` dentro del callee (el tag
                                    // puede viajar etiquetado y aun
                                    // asi nadie lo consulta para un
                                    // tipo plano)
                                    self.emit_tag_for(arg, frame, aliases);
                                    self.emit_tag_rc2_guard(
                                        "none values in a parameter whose type has no presence tag are not compiled yet",
                                        true,
                                    );
                                }
                            }
                            if tagged_args[i] {
                                // tag sobre el payload en la pila
                                self.emit_tag_for(arg, frame, aliases);
                                self.push_reg(Reg::Rcx);
                            }
                        }
                    }
                    // el cierre (o el codigo) en r10; el codigo en rax
                    self.emit(f, frame, ctx, aliases)?;
                    self.pop_rax(); // emit deja el valor en la pila
                    self.b.extend(&[0x49, 0x89, 0xC2]); // mov r10, rax
                    self.b.extend(&[0x48, 0x8B, 0x00]); // mov rax, [rax]
                    // profundidad de llamadas
                    self.b.extend(&[0x48, 0xB9]); // movabs rcx, DEPTH
                    self.b.extend(&DEPTH_ADDR.to_le_bytes());
                    self.b.extend(&[0x48, 0x8B, 0x11]); // mov rdx, [rcx]
                    self.b.extend(&[0x48, 0x83, 0xC2, 0x01]); // add rdx, 1
                    self.b.extend(&[0x48, 0x89, 0x11]); // mov [rcx], rdx
                    self.b.extend(&[0x48, 0x81, 0xFA]); // cmp rdx, 1000
                    self.b.extend(&1000i32.to_le_bytes());
                    let of = self.new_fail(
                        &format!("call stack overflow (line {})", e.line),
                        ctx.upto,
                    );
                    self.jcc(13, &of); // jae
                    self.b.extend(&[0xFF, 0xD0]); // call rax
                    self.b.push(0x51); // push rcx (tag de retorno)
                    // profundidad --
                    self.b.extend(&[0x48, 0xB9]);
                    self.b.extend(&DEPTH_ADDR.to_le_bytes());
                    self.b.extend(&[0x48, 0x83, 0x29, 0x01]); // sub qword [rcx],1
                    self.b.push(0x59); // pop rcx (tag de retorno)
                    // limpieza de la pila
                    let ntags =
                        tagged_args.iter().filter(|t| **t).count() as i32;
                    let n = args.len() as i32 + nchg as i32 + ntags;
                    if !chg_temps.is_empty() {
                        // copia de vuelta a las capturas: rsp aun
                        // apunta a la region de valores y los pares
                        // viven sobre ella (8*n + 16k); los push de
                        // rax (retorno) y rcx (su tag, que el
                        // consumidor lee tras la llamada) desplazan
                        // todo 16 mas
                        self.push_reg(Reg::Rcx);
                        self.push_rax();
                        for (k, &ci) in chg_temps.iter().enumerate() {
                            let arg = &args[ci];
                            let idx = arg.cap_idx.get() as usize;
                            let base = 8 * n + (16 * k) as i32 + 16;
                            self.load_mem(Reg::Rax, Reg::Rsp, base + 8);
                            self.load_rbp(frame.clos, Reg::Rcx);
                            self.store_mem(
                                Reg::Rcx,
                                Reg::Rax,
                                (8 + 8 * idx) as i32,
                            );
                            if frame.cap_tags.contains_key(&idx) {
                                self.load_mem(Reg::Rax, Reg::Rsp, base);
                                self.load_rbp(frame.clos, Reg::Rcx);
                                self.store_mem(
                                    Reg::Rcx,
                                    Reg::Rax,
                                    cap_tag_off(idx, frame.ncap),
                                );
                            }
                        }
                        self.pop_rax();
                        self.pop_reg(Reg::Rcx);
                        self.b.extend(&[0x48, 0x81, 0xC4]); // add rsp, 16*npairs
                        self.b.extend(
                            &((16 * chg_temps.len()) as i32).to_le_bytes(),
                        );
                    }
                    if n > 0 {
                        self.b.extend(&[0x48, 0x81, 0xC4]); // add rsp, imm32
                        self.b.extend(&(8 * n).to_le_bytes());
                    }
                }
            }
            Kind::Fnlit { .. } => {
                let caps = e.captures.borrow().clone().unwrap_or_default();
                let n = caps.len() as i64;
                heap_alloc(self, 8 + 16 * n);
                self.b.extend(&[0x48, 0xC7, 0x40, 0xF8, 6, 0, 0, 0]); // clase 6 en [rax-8]
                self.b.extend(&[0x48, 0x89, 0xC1]); // mov rcx, rax = objeto
                self.b.extend(&[0x48, 0xBA]); // movabs rdx, codigo
                self.abs.push((self.b.len(), format!("fn_{:x}", e as *const Node as usize)));
                self.b.extend(&[0u8; 8]);
                self.b.extend(&[0x48, 0x89, 0x11]); // mov [rcx], rdx
                let srcs = e.cap_src.borrow().clone().unwrap_or_default();
                let captags =
                    e.cap_tag.borrow().clone().unwrap_or_default();
                let ncap = caps.len();
                for (i, (kind, v)) in srcs.iter().enumerate() {
                    if *kind == 2 {
                        // T-0038: autocaptura; el slot aun no guarda
                        // el cierre. Vale 0 aqui y el Assign que
                        // declara lo parchea tras guardar (espejo de
                        // `_fill_caps` del espec).
                        self.mov_rax_imm32(0);
                    } else if *kind == 0 {
                        if *v == 0 {
                            // sin enlace: cargar [rbp+0] era garbage
                            // (SIGSEGV); rc 2 honesto, nunca crash
                            return Err(unsupported(
                                e,
                                "a captured name without a binding is not compiled yet",
                            ));
                        }
                        self.load_rbp(*v, Reg::Rax);
                    } else {
                        self.load_rbp(frame.clos, Reg::Rax);
                        let off = (8 + 8 * *v) as u8;
                        self.b.extend(&[0x48, 0x8B, 0x40, off]); // mov rax,[rax+off]
                    }
                    // agregado: la captura es copia en profundidad
                    // (foto al crear el closure, RFC 0004 3); el
                    // objeto vive en rcx y emit_copy lo pisa: se salva
                    let tcap = e
                        .cap_ty
                        .borrow()
                        .clone()
                        .unwrap_or_default()
                        .get(i)
                        .cloned();
                    if let Some(tcap) = tcap {
                        if may_be_aggregate(&tcap, aliases) {
                            self.b.push(0x51); // push rcx = objeto
                            self.emit_private_copy(
                                &tcap, &tcap, frame, ctx, aliases)?;
                            self.b.push(0x59); // pop rcx = objeto
                        }
                    }
                    let dst = 8 + 8 * i as i32;
                    if (-128..=127).contains(&dst) {
                        self.b.extend(&[0x48, 0x89, 0x41, dst as u8]); // mov [rcx+d8], rax
                    } else {
                        self.b.extend(&[0x48, 0x89, 0x81]);
                        self.b.extend(&dst.to_le_bytes());
                    }
                    // tag: slot de tag exterior o region de tags
                    let (toffs, _org) =
                        captags.get(i).copied().unwrap_or((0, 0));
                    let cls = e
                        .cap_ty
                        .borrow()
                        .clone()
                        .unwrap_or_default()
                        .get(i)
                        .map_or(0, |t| tag_class(t, aliases));
                    if toffs != 0 || cls != 0 {
                        match *kind {
                            0 => self.load_rbp(toffs, Reg::Rax),
                            _ => {
                                self.load_rbp(frame.clos, Reg::Rax);
                                let off = cap_tag_off(*v as usize, ncap);
                                if (-128..=127).contains(&off) {
                                    self.b.extend(&[0x48, 0x8B, 0x40, off as u8]);
                                } else {
                                    self.b.extend(&[0x48, 0x8B, 0x80]);
                                    self.b.extend(&off.to_le_bytes());
                                }
                            }
                        }
                        let dst = cap_tag_off(i, ncap);
                        if (-128..=127).contains(&dst) {
                            self.b.extend(&[0x48, 0x89, 0x41, dst as u8]);
                        } else {
                            self.b.extend(&[0x48, 0x89, 0x81]);
                            self.b.extend(&dst.to_le_bytes());
                        }
                    }
                }
                self.b.extend(&[0x48, 0x89, 0xC8]); // mov rax, rcx
            }
            Kind::If { cond, then, els, .. } => {
                // la condicion Bool-mezcla corre la guarda de fit
                // contra Bool al final de emit(cond) (rc 1 del
                // espec si el tag no es la forma Bool, T-0028)
                self.emit(cond, frame, ctx, aliases)?;
                self.pop_rax();
                self.test_rax();
                let l_else = self.label();
                let l_end = self.label();
                self.jcc(4, &l_else); // je
                for st in then.iter() {
                    self.emit_stmt(st, frame, true, ctx, aliases)?;
                }
                self.jmp(&l_end);
                self.mark(&l_else);
                if let Some(eb) = els {
                    for st in eb.iter() {
                        self.emit_stmt(st, frame, true, ctx, aliases)?;
                    }
                } else {
                    self.mov_rax_imm32(0);
                    self.push_rax();
                }
                self.mark(&l_end);
            }
            Kind::VarDecl { .. } | Kind::Assign { .. } | Kind::ExprStmt { .. }
            | Kind::Each { .. } | Kind::While { .. } | Kind::Loop { .. }
            | Kind::Cases { .. } | Kind::Return { .. } | Kind::Skip => {
                return Err(internal("sentencia en posicion de expresion"));
            }
            Kind::Stop => {
                return Err(internal("'stop' fuera de bucle en emit"));
            }
        }
        // guarda del contexto Check (seccion 6): valor en rax.
        // Bajo un literal con walker activo (in_walker_lit) la
        // guarda interior no se emite: el walker del exterior
        // chequea el arbol entero y atribuye el fallo al
        // literal completo, como fit_in del espec (NG2).
        let guard_now = if ctx.in_walker_lit {
            None
        } else {
            e.guard.borrow().clone()
        };
        if let Some(g) = guard_now {
            self.emit_guard(e, &g, frame, ctx, aliases)?;
            self.test_rax();
            match guard_msg(e, &g, aliases) {
                Ok(msg) => {
                    let fail = self.new_fail(&msg, ctx.upto);
                    self.jcc(4, &fail); // je: no pertenece
                }
                Err(_) => {
                    // T-0023b: valor no constante: el mensaje se arma en
                    // runtime (r9 = valor original, preservado por
                    // emit_fits). dup2(2,1) deja stderr donde escriben
                    // las impresoras; se restaura al salir.
                    let plan = match register_pushfail_printer(self, e, &g, aliases)
                        .map(GuardPrint::Label)
                        .or_else(|| {
                            let sty = guard_print_ty(e, aliases);
                            plan_guard_printer(self, e, frame, &sty, &g, aliases)
                        })
                    {
                        Some(pl) => pl,
                        None => {
                            let sty = guard_print_ty(e, aliases);
                            if !printable(&sty, aliases)
                                && union_members(&sty, aliases, false)
                                    .iter()
                                    .any(|m| {
                                        matches!(
                                            m,
                                            Ty::List(..)
                                                | Ty::Map(..)
                                                | Ty::Struct(_)
                                        )
                                    })
                            {
                                // garantizado Err: printable() es el
                                // mismo predicado que usa check_printable
                                return Err(check_printable(
                                    &sty, aliases, e,
                                )
                                .unwrap_err());
                            }
                            return Err(unsupported(
                                e,
                                "guard message needs a constant value",
                            ));
                        }
                    };
                    let dyn_l = self.label();
                    let end_l = self.label();
                    self.jcc(4, &dyn_l); // je: no pertenece
                    self.jmp(&end_l);
                    self.mark(&dyn_l);
                    let pre = self.str_blob(b"error: value ".to_vec());
                    self.mov_rsi_label(&pre);
                    self.mov_edx(13);
                    self.mov_edi(2);
                    self.mov_eax(1);
                    self.syscall();
                    self.b.extend(&[0x41, 0x55]); // push r13
                    self.mov_edi(1);
                    self.mov_eax(32); // dup(1)
                    self.syscall();
                    self.b.extend(&[0x49, 0x89, 0xC5]); // mov r13, rax
                    self.mov_edi(2);
                    self.b.extend(&[0xBE, 0x01, 0x00, 0x00, 0x00]); // mov esi, 1
                    self.mov_eax(33); // dup2(2, 1)
                    self.syscall();
                    let val_none_l = self.label();
                    let val_done_l = self.label();
                    self.b.extend(&[0x49, 0x83, 0xFA, 0x02]); // cmp r10, 2
                    self.jcc(5, &val_none_l); // jne: valor presente
                    let nol2 = self.str_blob(b"none".to_vec());
                    self.mov_rsi_label(&nol2);
                    self.mov_edx(4);
                    self.mov_edi(1);
                    self.mov_eax(1);
                    self.syscall();
                    self.jmp(&val_done_l);
                    self.mark(&val_none_l);
                    match &plan {
                        GuardPrint::Label(pr) => {
                            self.mov_rr(Reg::Rdi, Reg::R9);
                            self.call(pr);
                        }
                        GuardPrint::TaggedReal => {
                            // tag del candidato recomputado (tras
                            // los fits rcx ya no vale y cand_tag
                            // puede no haberse escrito si la guarda
                            // fallo antes de los fits): forma
                            // estatica, slot de la variable, o por
                            // rango sobre el payload
                            self.mov_rr(Reg::Rax, Reg::R9);
                            match form_of(e, frame) {
                                NumForm::Float => {
                                    self.b.extend(&[0xB9, 0x01, 0x00, 0x00, 0x00]); // mov ecx, 1
                                }
                                NumForm::Int => {
                                    self.b.extend(&[0x31, 0xC9]); // xor ecx, ecx
                                }
                                NumForm::Unknown => {
                                    if let Some(toff) = var_tag_slot(e, frame) {
                                        self.load_rbp(toff, Reg::Rcx);
                                    } else if rcx_tagged(e, frame, aliases) {
                                        // el tag verdadero viajo en
                                        // rcx a emit_fits_h: quedo en
                                        // cand_tag (aqui ya se piso)
                                        self.load_rbp(frame.cand_tag, Reg::Rcx);
                                    } else {
                                        let int_l = self.label();
                                        let done_l = self.label();
                                        self.jcc_intform(0, &int_l);
                                        self.b.extend(&[0xB9, 0x01, 0x00, 0x00, 0x00]); // mov ecx, 1
                                        self.jmp(&done_l);
                                        self.mark(&int_l);
                                        self.b.extend(&[0x31, 0xC9]); // xor ecx, ecx
                                        self.mark(&done_l);
                                    }
                                }
                            }
                            self.mov_rr(Reg::Rdi, Reg::R9);
                            self.call("q_real_t");
                        }
                        GuardPrint::TaggedBoolMix => {
                            // tag del candidato (como en TaggedReal)
                            // mas la forma Bool estatica (T-0028)
                            self.mov_rax_r9();
                            if matches!(e.kind, Kind::Lit(Lit::Bool(_))) {
                                self.b.extend(&[0xB9, 0x03, 0x00, 0x00, 0x00]); // mov ecx, 3
                            } else {
                                match form_of(e, frame) {
                                    NumForm::Float => {
                                        self.b.extend(&[0xB9, 0x01, 0x00, 0x00, 0x00])
                                    }
                                    NumForm::Int => {
                                        self.b.extend(&[0x31, 0xC9]) // xor ecx, ecx
                                    }
                                    NumForm::Unknown => {
                                        if let Some(toff) =
                                            var_tag_slot(e, frame)
                                        {
                                            self.load_rbp(toff, Reg::Rcx);
                                        } else if rcx_tagged(
                                            e, frame, aliases,
                                        ) || paired_tag_read(
                                            e, frame, aliases,
                                        ) || cap_tagged_var(e, frame)
                                        {
                                            self.load_rbp(frame.cand_tag, Reg::Rcx);
                                        } else if is_plain_bool_ty(
                                            &eff_ty(e, frame, aliases),
                                            aliases,
                                        ) {
                                            self.b.extend(&[0xB9, 0x03, 0x00, 0x00, 0x00])
                                        } else {
                                            let int_l = self.label();
                                            let done_l = self.label();
                                            self.jcc_intform(0, &int_l);
                                            self.b.extend(&[0xB9, 0x01, 0x00, 0x00, 0x00]);
                                            self.jmp(&done_l);
                                            self.mark(&int_l);
                                            self.b.extend(&[0x31, 0xC9]); // xor ecx, ecx
                                            self.mark(&done_l);
                                        }
                                    }
                                }
                            }
                            let none_l = self.label();
                            let bool_l = self.label();
                            let int_l = self.label();
                            let fin_l = self.label();
                            self.b.extend(&[0x48, 0x83, 0xF9, 0x02]); // cmp rcx, 2
                            self.jcc(4, &none_l); // je: ausente
                            self.b.extend(&[0x48, 0x83, 0xF9, 0x03]); // cmp rcx, 3
                            self.jcc(4, &bool_l); // je: forma Bool
                            self.b.extend(&[0x48, 0x85, 0xC9]); // test rcx, rcx
                            self.jcc(4, &int_l); // je: forma entera
                            self.mov_rr(Reg::Rdi, Reg::R9);
                            self.call("q_real_f");
                            self.jmp(&fin_l);
                            self.mark(&bool_l);
                            self.mov_rr(Reg::Rdi, Reg::R9);
                            self.call("q_bool");
                            self.jmp(&fin_l);
                            self.mark(&none_l);
                            self.mov_rr(Reg::Rdi, Reg::R9);
                            self.call("q_none");
                            self.jmp(&fin_l);
                            self.mark(&int_l);
                            self.mov_rr(Reg::Rdi, Reg::R9);
                            self.call("q_int");
                            self.mark(&fin_l);
                        }
                        GuardPrint::TaggedMixed { ptr_ty } => {
                            let pl = q_printer_nested(ptr_ty, aliases);
                            let ptr_l = self.label();
                            let sc_l = self.label();
                            let int_l = self.label();
                            let none_l = self.label();
                            let fin_l = self.label();
                            self.mov_rax_r9();
                            emit_ptr_class_jump(
                                self,
                                &ptr_l,
                                &sc_l,
                                matches!(
                                    resolve(ptr_ty, aliases),
                                    Ty::Struct(_)
                                ),
                            );
                            self.mark(&sc_l);
                            // tag del candidato: forma estatica, slot
                            // de la variable, cand_tag, o rango
                            match form_of(e, frame) {
                                NumForm::Float => {
                                    self.b.extend(&[0xB9, 0x01, 0x00, 0x00, 0x00]); // mov ecx, 1
                                }
                                NumForm::Int => {
                                    self.b.extend(&[0x31, 0xC9]); // xor ecx, ecx
                                }
                                NumForm::Unknown => {
                                    if let Some(toff) =
                                        var_tag_slot(e, frame)
                                    {
                                        self.load_rbp(toff, Reg::Rcx);
                                    } else if rcx_tagged(e, frame, aliases) {
                                        self.load_rbp(frame.cand_tag, Reg::Rcx);
                                    } else {
                                        let il = self.label();
                                        let dl = self.label();
                                        self.jcc_intform(0, &il);
                                        self.b.extend(&[0xB9, 0x01, 0x00, 0x00, 0x00]); // mov ecx, 1
                                        self.jmp(&dl);
                                        self.mark(&il);
                                        self.b.extend(&[0x31, 0xC9]); // xor ecx, ecx
                                        self.mark(&dl);
                                    }
                                }
                            }
                            self.b.extend(&[0x48, 0x83, 0xF9, 0x02]); // cmp rcx, 2
                            self.jcc(4, &none_l); // je: ausente
                            self.b.extend(&[0x48, 0x85, 0xC9]); // test rcx, rcx
                            self.jcc(4, &int_l); // je: forma entera
                            self.mov_rr(Reg::Rdi, Reg::R9);
                            self.call("q_real_f");
                            self.jmp(&fin_l);
                            self.mark(&int_l);
                            self.mov_rr(Reg::Rdi, Reg::R9);
                            self.call("q_int");
                            self.jmp(&fin_l);
                            self.mark(&none_l);
                            self.mov_rr(Reg::Rdi, Reg::R9);
                            self.call("q_none");
                            self.jmp(&fin_l);
                            self.mark(&ptr_l);
                            self.mov_rr(Reg::Rdi, Reg::R9);
                            self.call(&pl);
                            self.mark(&fin_l);
                        }
                        GuardPrint::Mixed { scalar, ptr_ty } => {
                            let pl = q_printer_nested(ptr_ty, aliases);
                            let ptr_l = self.label();
                            let fin_l = self.label();
                            let sc_l = self.label();
                            self.mov_rax_r9();
                            emit_ptr_class_jump(
                                self,
                                &ptr_l,
                                &sc_l,
                                matches!(
                                    resolve(ptr_ty, aliases),
                                    Ty::Struct(_)
                                ),
                            );
                            self.mark(&sc_l);
                            self.mov_rr(Reg::Rdi, Reg::R9);
                            self.call(scalar);
                            self.jmp(&fin_l);
                            self.mark(&ptr_l);
                            self.mov_rr(Reg::Rdi, Reg::R9);
                            self.call(&pl);
                            self.mark(&fin_l);
                        }
                    }
                    self.mark(&val_done_l);
                    self.b.extend(&[0x4C, 0x89, 0xEF]); // mov rdi, r13
                    self.b.extend(&[0xBE, 0x01, 0x00, 0x00, 0x00]); // mov esi, 1
                    self.mov_eax(33); // dup2(r13, 1)
                    self.syscall();
                    self.b.extend(&[0x4C, 0x89, 0xEF]); // mov rdi, r13
                    self.mov_eax(3); // close(r13)
                    self.syscall();
                    self.b.extend(&[0x41, 0x5D]); // pop r13
                    let suf = format!(
                        " does not fit {} (line {})\n",
                        tino_syntax::types::render(&g, aliases, true),
                        e.line
                    );
                    let sufl = self.str_blob(suf.clone().into_bytes());
                    self.mov_rsi_label(&sufl);
                    self.mov_edx(suf.len() as i32);
                    self.mov_edi(2);
                    self.mov_eax(1);
                    self.syscall();
                    self.mov_edi(1);
                    self.mov_eax(60); // exit(1)
                    self.syscall();
                    self.mark(&end_l);
                }
            }
            self.mov_rax_r9(); // valor original (emit_fits lo preserva)
        }
        // coercion Int -> Real del contexto (T-0003): si este nodo era
        // el destino esperado (cima de la pila) y su estatico es
        // entero, el valor queda como f64 en rax
        if matches!(ctx.expect.last(), Some((ptr, _)) if *ptr == e as *const Node as usize)
        {
            let (_, dest) = ctx.expect.pop().unwrap();
            if is_real_ty(&dest, aliases) && is_intlike_ty(&e.ty(), aliases) {
                self.emit_int_to_real();
            }
        }
        self.push_rax();
        Ok(())
    }

    /// Resuelve el camino de un objetivo de escritura (RFC 0004, 5) y
    /// deja en rax la DIRECCION del nodo hoja.
    fn emit_place(
        &mut self,
        root_slot: i32,
        root_ty: &Ty,
        path: &[tino_syntax::parser::TargetStep],
        frame: &Frame,
        ctx: &mut Ctx,
        aliases: &Aliases,
    ) -> Result<(), StaticError> {
        self.load_rbp(root_slot, Reg::Rax); // rax = valor de la raiz
        self.emit_path_from_root(path, root_ty, frame, ctx, aliases)
    }

    /// Resuelve la raiz de un camino (slot local o captura del
    /// cierre) y emite el camino hasta la direccion hoja en rax.
    fn emit_place_rooted(
        &mut self,
        st: &Node,
        path: &[tino_syntax::parser::TargetStep],
        frame: &Frame,
        ctx: &mut Ctx,
        aliases: &Aliases,
    ) -> Result<(), StaticError> {
        let root_ty = assign_dst_ty(st, frame);
        let off = st.slot.get();
        if off != -1 {
            return self.emit_place(off, &root_ty, path, frame, ctx, aliases);
        }
        if st.cap_idx.get() >= 0 {
            self.load_rbp(frame.clos, Reg::Rax);
            let o = 8 + 8 * st.cap_idx.get();
            if (-128..=127).contains(&o) {
                self.b.extend(&[0x48, 0x8B, 0x40, o as u8]);
            } else {
                self.b.extend(&[0x48, 0x8B, 0x80]);
                self.b.extend(&o.to_le_bytes());
            }
            return self.emit_path_from_root(
                path, &root_ty, frame, ctx, aliases,
            );
        }
        Err(internal("slot de camino sin asignar"))
    }

    /// Emite el camino de asignacion con la raiz ya en rax.
    fn emit_path_from_root(
        &mut self,
        path: &[tino_syntax::parser::TargetStep],
        root_ty: &Ty,
        frame: &Frame,
        ctx: &mut Ctx,
        aliases: &Aliases,
    ) -> Result<(), StaticError> {
        use tino_syntax::parser::TargetStep;
        let n = path.len();
        for (i, step) in path.iter().enumerate() {
            let leaf = i + 1 == n;
            match step {
                TargetStep::Field { off: offs, line, .. } => {
                    // base none (clave ausente en un paso de mapa):
                    // "field access needs a struct (line L)"
                    self.b.extend(&[0x48, 0x83, 0xF8, 0x00]); // cmp rax, 0
                    let failf = self.label();
                    let endf = self.label();
                    self.jcc(4, &failf); // je
                    let off = offs.get();
                    if leaf {
                        if (-128..=127).contains(&off) {
                            self.b.extend(&[0x48, 0x8D, 0x40, off as u8]);
                        } else {
                            self.b.extend(&[0x48, 0x8D, 0x80]);
                            self.b.extend(&off.to_le_bytes());
                        }
                    } else if (-128..=127).contains(&off) {
                        self.b.extend(&[0x48, 0x8B, 0x40, off as u8]);
                    } else {
                        self.b.extend(&[0x48, 0x8B, 0x80]);
                        self.b.extend(&off.to_le_bytes());
                    }
                    self.jmp(&endf);
                    self.mark(&failf);
                    self.b.extend(&[0xBA]); // mov edx, line
                    self.b.extend(&(*line as i32).to_le_bytes());
                    self.call("fail_field");
                    self.mark(&endf);
                }
                TargetStep::Index { idx, line, is_map, paired, .. } => {
                    // contenedor none: "only lists and maps can be
                    // indexed (line L)"
                    self.b.extend(&[0x48, 0x83, 0xF8, 0x00]); // cmp rax, 0
                    let failo = self.label();
                    let endo = self.label();
                    self.jcc(4, &failo); // je
                    if is_map.get() {
                        if leaf {
                            return Err(internal(
                                "paso de mapa hoja en emit_place",
                            ));
                        }
                        self.push_rax(); // contenedor
                        self.emit(idx, frame, ctx, aliases)?;
                        self.emit_tag_for(idx, frame, aliases);
                        self.b.extend(&[0x51]); // push rcx = tag clave
                        self.b.extend(&[0x41, 0x58]); // pop r8 = tag clave
                        self.pop_rcx(); // clave
                        self.pop_rax(); // mapa
                        // valor o none (0): el paso siguiente del
                        // camino dispara su guarda si la clave falta.
                        // La clave es la del mapa contenedor en este
                        // paso (idx.ty() miente en literales).
                        let cont_ty =
                            path_leaf_ty(root_ty, &path[..i], aliases);
                        let kt = match resolve(&cont_ty, aliases) {
                            Ty::Map(k2, ..) => (*k2).clone(),
                            _ => idx.ty(),
                        };
                        self.emit_map_get(
                            idx,
                            &kt,
                            paired.get(),
                            aliases,
                            false,
                        )?;
                    } else {
                        self.push_rax(); // contenedor
                        self.emit(idx, frame, ctx, aliases)?;
                        self.pop_rcx(); // indice
                        self.pop_rax(); // contenedor
                        let fail = self.label();
                        let pos = self.label();
                        let chk = self.label();
                        let end = self.label();
                        self.b.extend(&[0x48, 0x8B, 0x10]); // mov rdx,[rax]=n
                        self.b.extend(&[0x49, 0x89, 0xCA]); // r10 = idx
                        self.b.extend(&[0x48, 0x83, 0xF9, 0x00]); // cmp rcx,0
                        self.jcc(9, &pos); // jns
                        self.b.extend(&[0x49, 0x01, 0xD2]); // add r10, rdx
                        self.b.extend(&[0x49, 0x83, 0xFA, 0x00]); // cmp r10,0
                        self.jcc(12, &fail); // jl
                        self.jmp(&chk);
                        self.mark(&pos);
                        self.mark(&chk);
                        self.b.extend(&[0x49, 0x39, 0xD2]); // cmp r10, rdx
                        self.jcc(13, &fail); // jge
                        self.b.extend(&[0x49, 0xC1, 0xE2, if paired.get() { 0x04 } else { 0x03 }]); // shl r10,3|4
                        if leaf {
                            // lea rax,[rax+r10+8]
                            self.b.extend(&[0x4A, 0x8D, 0x44, 0x10, 0x08]);
                        } else {
                            self.b.extend(&[0x4E, 0x8D, 0x44, 0x10, 0x08]);
                            self.b.extend(&[0x4D, 0x8B, 0x00]); // mov r8,[r8]
                            self.b.extend(&[0x4C, 0x89, 0xC0]); // mov rax, r8
                        }
                        self.jmp(&end);
                        self.mark(&fail);
                        // rcx=idx y rdx=n siguen intactos en este camino
                        self.b.extend(&[0x48, 0x89, 0xCF]); // mov rdi, rcx
                        self.b.extend(&[0x48, 0x89, 0xD6]); // mov rsi, rdx
                        self.b.extend(&[0x48, 0xC7, 0xC2]); // mov edx, line
                        self.b.extend(&(*line as i32).to_le_bytes());
                        self.call("fail_index");
                        self.mark(&end);
                    }
                    self.jmp(&endo);
                    self.mark(&failo);
                    self.b.extend(&[0xBA]); // mov edx, line
                    self.b.extend(&(*line as i32).to_le_bytes());
                    self.call("fail_only");
                    self.mark(&endo);
                }
            }
        }
        Ok(())
    }

    /// Copia un valor agregado (RFC 0004, 3): rax = origen, rax = copia.
    /// Listas: largo en runtime; structs: campos estaticos. Los escalares,
    /// texto y atomos son inmutables: se reutilizan.
    fn emit_copy(
        &mut self,
        ty: &Ty,
        frame: &Frame,
        ctx: &mut Ctx,
        aliases: &Aliases,
    ) -> Result<(), StaticError> {
        self.emit_copy_to(ty, ty, frame, ctx, aliases)
    }

    /// Copia un agregado convirtiendo el layout entre el origen
    /// (`src_ty`, en rax) y el destino (`dst_ty`, en rax): con
    /// pareados distintos los tags se crean (origen plano: tag
    /// entero) o se descartan (destino plano). Mismo layout =
    /// copia palabra a palabra como hasta ahora.
    fn emit_copy_to(
        &mut self,
        src_ty: &Ty,
        dst_ty: &Ty,
        frame: &Frame,
        ctx: &mut Ctx,
        aliases: &Aliases,
    ) -> Result<(), StaticError> {
        let rt = resolve(src_ty, aliases);
        match rt {
            Ty::List(elem, ..) => {
                // ---- salvar r12-r15 (los usa el bucle) ----
                self.b.push(0x41); self.b.push(0x54); // push r12
                self.b.push(0x41); self.b.push(0x55); // push r13
                self.b.push(0x41); self.b.push(0x56); // push r14
                self.b.push(0x41); self.b.push(0x57); // push r15
                self.b.extend(&[0x50]); // push origen
                self.b.extend(&[0x48, 0x8B, 0x00]); // mov rax,[origen]
                self.b.extend(&[0x48, 0x89, 0xC2]); // mov rdx, rax = n
                // bytes = 8 + stride_dst*n (16 si el destino es pareado)
                let src_paired = elem_paired(&elem, aliases);
                let (dst_elem, dst_paired) =
                    dst_list_elem(dst_ty, &elem, aliases);
                // Pareado -> plano: la conversion ahora es en
                // runtime (ver el chequeo del tag en el bucle): un
                // elemento con tag 0 (entero/presente) cabe en el
                // layout plano tal cual; un `none` o una forma
                // flotante no tienen representacion fiel sin tag y
                // caen en el rc 2 honesto de runtime. Las guardas
                // de forma (cuando el contexto las trae) ya
                // rechazaron lo rechazable con el mensaje del
                // espec antes de copiar.
                let drop_tags = src_paired && !dst_paired;
                if !dst_paired && copy_intform_risk(&elem, &dst_elem, aliases) {
                    return Err(unsupported_plain(
                        "copying integer-form values into a list whose element type mixes Real with a pointer type is not compiled yet",
                    ));
                }
                self.b.extend(&[0x48, 0xC1, 0xE2, if dst_paired { 0x04 } else { 0x03 }]); // shl rdx,3|4
                self.b.extend(&[0x48, 0x83, 0xC2, 0x10]); // add rdx,16 (clase + largo)
                // alloc dinamico: rax = bytes -> rax = dst
                self.b.extend(&[0x48, 0xB9]); // movabs rcx, HEAP_PTR
                self.b.extend(&HEAP_PTR_ADDR.to_le_bytes());
                self.b.extend(&[0x4C, 0x8B, 0x01]); // mov r8,[rcx]
                self.b.extend(&[0x4D, 0x89, 0xC1]); // mov r9, r8
                self.b.extend(&[0x49, 0x01, 0xD1]); // add r9, rdx
                self.b.extend(&[0x4C, 0x89, 0x09]); // mov [rcx], r9
                self.b.extend(&[0x4C, 0x89, 0xC0]); // mov rax, r8 = dst
                self.b.extend(&[0x48, 0x83, 0xC0, 0x08]); // add rax, 8 (tras la clase)
                self.b.extend(&[0x48, 0xC7, 0x40, 0xF8, 2, 0, 0, 0]); // clase 2 en [rax-8]

                self.b.extend(&[0x50]); // push dst  (=[dst][origen])
                // r15 = dst, r14 = origen, r13 = n, r12 = i
                self.b.extend(&[0x4C, 0x8B, 0x3C, 0x24]); // mov r15,[rsp]=dst
                self.b.extend(&[0x4C, 0x8B, 0x74, 0x24, 0x08]); // r14=[rsp+8]
                self.b.extend(&[0x4D, 0x8B, 0x2E]); // mov r13,[r14] = n
                self.b.extend(&[0x4D, 0x31, 0xE4]); // xor r12,r12 = i=0
                // [r15] = n
                self.b.extend(&[0x4D, 0x89, 0x2F]); // mov [r15], r13
                let loop_l = self.label();
                let done = self.label();
                let drop_fail = if drop_tags {
                    Some(self.label())
                } else {
                    None
                };
                self.mark(&loop_l);
                self.b.extend(&[0x4D, 0x39, 0xEC]); // cmp r13, r12
                self.jcc(4, &done); // je (i == n)
                // valor = [r14 + 8 + stride_src*i]
                if src_paired {
                    self.b.extend(&[0x4D, 0x89, 0xE0]); // mov r8, r12
                    self.b.extend(&[0x49, 0xC1, 0xE0, 0x04]); // shl r8, 4
                    self.b.extend(&[0x4F, 0x8D, 0x44, 0x06, 0x08]); // lea r8,[r14+r8+8]
                    self.b.extend(&[0x4D, 0x8B, 0x58, 0x08]); // mov r11,[r8+8] (tag)
                    if let Some(fl) = &drop_fail {
                        // descarte de tags: solo el tag 0 (entero o
                        // presente) es fiel en el destino plano; el
                        // 3 (forma Bool) tambien si el destino es
                        // `Bool` pelon (mismo payload, T-0028); el 1
                        // (forma Real) si el destino es un mixto
                        // `Real | puntero`, cuyos bits ya viajan
                        // planos y se despachan por clase.
                        let ok_l = self.label();
                        self.b.extend(&[0x49, 0x83, 0xFB, 0x00]); // cmp r11, 0
                        self.jcc(4, &ok_l); // je: representable
                        if is_plain_bool_ty(&dst_elem, aliases) {
                            self.b.extend(&[0x49, 0x83, 0xFB, 0x03]); // cmp r11, 3
                            self.jcc(4, &ok_l); // je: forma Bool
                        }
                        if mixed_real_ptr(&dst_elem, aliases).is_some() {
                            self.b.extend(&[0x49, 0x83, 0xFB, 0x01]); // cmp r11, 1
                            self.jcc(4, &ok_l); // je: forma Real plana
                        }
                        self.jmp(fl);
                        self.mark(&ok_l);
                    }
                } else {
                    self.b.extend(&[0x4F, 0x8D, 0x44, 0xE6, 0x08]); // lea r8,[r14+r12*8+8]
                }
                self.b.extend(&[0x4D, 0x8B, 0x00]); // mov r8,[r8]
                // si el elemento es agregado, copiar
                if is_aggregate(&elem, aliases) {
                    self.b.extend(&[0x4C, 0x89, 0xC0]); // mov rax, r8
                    self.emit_copy_to(&elem, &dst_elem, frame, ctx, aliases)?;
                    self.b.extend(&[0x49, 0x89, 0xC0]); // mov r8, rax
                }
                // [dst + 8 + stride_dst*i] = valor (+ tag si pareada)
                if dst_paired {
                    self.b.extend(&[0x4D, 0x89, 0xE1]); // mov r9, r12
                    self.b.extend(&[0x49, 0xC1, 0xE1, 0x04]); // shl r9, 4
                    self.b.extend(&[0x4F, 0x8D, 0x4C, 0x0F, 0x08]); // lea r9,[r15+r9+8]
                } else {
                    self.b.extend(&[0x4F, 0x8D, 0x4C, 0xE7, 0x08]); // lea r9,[r15+r12*8+8]
                }
                self.b.extend(&[0x4D, 0x89, 0x01]); // mov [r9], r8
                if dst_paired {
                    if !src_paired {
                        // origen plano: tag entero, salvo un
                        // `Bool` pelon hacia un destino que
                        // distingue la forma Bool (tag 3, T-0028)
                        if is_plain_bool_ty(&elem, aliases)
                            && (bool_scalar_mix(&dst_elem, aliases)
                                || presence_union(&dst_elem, aliases))
                        {
                            self.b.extend(&[0x41, 0xBB, 0x03, 0x00, 0x00, 0x00]); // mov r11, 3
                        } else {
                            self.b.extend(&[0x4D, 0x31, 0xDB]); // xor r11, r11
                        }
                    }
                    self.b.extend(&[0x4D, 0x89, 0x59, 0x08]); // mov [r9+8], r11
                }
                self.b.extend(&[0x49, 0xFF, 0xC4]); // inc r12
                self.jmp(&loop_l);
                self.mark(&done);
                // rax = dst
                self.b.extend(&[0x4C, 0x89, 0xF8]); // mov rax, r15
                // restaurar: pop origen/dst (2) + r15..r12 (4)
                self.b.extend(&[0x48, 0x83, 0xC4, 0x10]); // add rsp,16
                self.b.push(0x41); self.b.push(0x5F); // pop r15
                self.b.push(0x41); self.b.push(0x5E); // pop r14
                self.b.push(0x41); self.b.push(0x5D); // pop r13
                self.b.push(0x41); self.b.push(0x5C); // pop r12
                if let Some(fl) = &drop_fail {
                    // el fallo sale del proceso: el camino feliz
                    // salta el bloque (la pila ya esta restaurada)
                    let end_l = self.label();
                    self.jmp(&end_l);
                    self.mark(fl);
                    self.emit_rt_unsupported(
                        "dropping element tags (presence or float form) in a list copy is not compiled yet",
                    );
                    self.mark(&end_l);
                }
                Ok(())
            }
            Ty::Struct(fields) => {
                let (layout, total) = struct_layout(&fields, aliases);
                if total == 0 {
                    return Ok(());
                }
                self.b.extend(&[0x50]); // push origen
                heap_alloc(self, total as i64); // rax = dst
                self.b.extend(&[0x48, 0xC7, 0x40, 0xF8, 4, 0, 0, 0]); // clase 4 en [rax-8]

                self.b.extend(&[0x50]); // push dst  (=[dst][origen])
                // palabra 0: el id nominal viaja con la copia
                self.b.extend(&[0x48, 0x8B, 0x44, 0x24, 0x08]); // mov rax,[rsp+8]
                self.b.extend(&[0x48, 0x8B, 0x00]); // mov rax,[rax]
                self.b.extend(&[0x48, 0x8B, 0x0C, 0x24]); // mov rcx,[rsp]
                self.b.extend(&[0x48, 0x89, 0x01]); // mov [rcx], rax
                let dst_fields = match resolve(dst_ty, aliases) {
                    Ty::Struct(f) => f,
                    _ => Vec::new(),
                };
                for (i, (_, ft)) in fields.iter().enumerate() {
                    if let Some((_, dft)) = dst_fields.get(i) {
                        if copy_intform_risk(ft, dft, aliases) {
                            return Err(unsupported_plain(
                                "copying integer-form values into a struct field whose type mixes Real with a pointer type is not compiled yet",
                            ));
                        }
                    }
                    let (off, paired) = layout[i];
                    // valor = [origen + off]
                    self.b.extend(&[0x48, 0x8B, 0x44, 0x24, 0x08]); // mov rax,[rsp+8]
                    if (-128..=127).contains(&off) {
                        self.b.extend(&[0x48, 0x8B, 0x40, off as u8]);
                    } else {
                        self.b.extend(&[0x48, 0x8B, 0x80]);
                        self.b.extend(&off.to_le_bytes());
                    }
                    if is_aggregate(ft, aliases) {
                        self.emit_copy(ft, frame, ctx, aliases)?;
                    }
                    // [dst + off] = rax
                    self.b.extend(&[0x48, 0x8B, 0x0C, 0x24]); // mov rcx,[rsp]
                    if (-128..=127).contains(&off) {
                        self.b.extend(&[0x48, 0x89, 0x41, off as u8]);
                    } else {
                        self.b.extend(&[0x48, 0x89, 0x81]);
                        self.b.extend(&off.to_le_bytes());
                    }
                    if paired {
                        // tag: [dst+off+8] = [origen+off+8]
                        self.load_mem(Reg::Rax, Reg::Rsp, 8);
                        self.load_mem(Reg::Rax, Reg::Rax, off + 8);
                        self.load_mem(Reg::Rcx, Reg::Rsp, 0);
                        self.store_mem(Reg::Rcx, Reg::Rax, off + 8);
                    }
                }
                self.b.extend(&[0x58]); // pop rax = dst
                self.b.extend(&[0x48, 0x83, 0xC4, 0x08]); // add rsp,8 (origen)
                Ok(())
            }
            Ty::Map(kty, vty, ..) => {
                // [next][cap][n][k0][v0]...: copia profunda como en
                // listas, con paso de 16 por par (24 si el valor va
                // pareado) y capacidad = largo.
                let src_paired_v = elem_paired(vty.as_ref(), aliases);
                let (dst_kty, dst_vty, dst_pk, dst_paired_v) = dst_map_elems(
                    dst_ty,
                    kty.as_ref(),
                    vty.as_ref(),
                    aliases,
                );
                let src_pk = map_key_paired(kty.as_ref(), aliases);
                let dst_pk = map_key_paired(&dst_kty, aliases)
                    && dst_pk;
                // Descartar tags (clave o valor): conversion en
                // runtime, como en listas. Solo el tag 0 (entero
                // o presente) cabe en el destino plano; el resto
                // cae en el rc 2 honesto de runtime (el bucle
                // chequea cada tag antes de descartarlo). La
                // direccion inversa (plano -> pareado) sintetiza
                // el tag entero en el bucle, como hasta ahora.
                let stride_src = map_stride(src_paired_v, src_pk);
                let stride_dst = map_stride(dst_paired_v, dst_pk);
                let drop_fail_v = if src_paired_v && !dst_paired_v {
                    Some(self.label())
                } else {
                    None
                };
                let drop_fail_k = if src_pk && !dst_pk {
                    Some(self.label())
                } else {
                    None
                };
                if !dst_paired_v
                    && copy_intform_risk(vty.as_ref(), &dst_vty, aliases)
                {
                    return Err(unsupported_plain(
                        "copying integer-form values into a map whose value type mixes Real with a pointer type is not compiled yet",
                    ));
                }
                if copy_intform_risk(kty.as_ref(), &dst_kty, aliases) {
                    return Err(unsupported_plain(
                        "copying integer-form values into a map whose key type mixes Real with a pointer type is not compiled yet",
                    ));
                }
                self.emit_resolve_map(Reg::Rax); // origen vigente
                // ---- salvar r12-r15 (los usa el bucle) ----
                self.b.push(0x41); self.b.push(0x54); // push r12
                self.b.push(0x41); self.b.push(0x55); // push r13
                self.b.push(0x41); self.b.push(0x56); // push r14
                self.b.push(0x41); self.b.push(0x57); // push r15
                self.b.extend(&[0x50]); // push origen
                self.b.extend(&[0x48, 0x8B, 0x40, 0x10]); // mov rax,[rax+16] = n
                self.b.extend(&[0x48, 0x89, 0xC2]); // mov rdx, rax = n
                // bytes = 24 + paso_dst*n
                emit_stride_i(self, Reg::Rdx, Reg::Rax, stride_dst);
                self.b.extend(&[0x48, 0x83, 0xC2, 0x20]); // add rdx, 32 (clase + cabecera)
                // alloc dinamico: rax = bytes -> rax = dst
                self.b.extend(&[0x48, 0xB9]); // movabs rcx, HEAP_PTR
                self.b.extend(&HEAP_PTR_ADDR.to_le_bytes());
                self.b.extend(&[0x4C, 0x8B, 0x01]); // mov r8,[rcx]
                self.b.extend(&[0x4D, 0x89, 0xC1]); // mov r9, r8
                self.b.extend(&[0x49, 0x01, 0xD1]); // add r9, rdx
                self.b.extend(&[0x4C, 0x89, 0x09]); // mov [rcx], r9
                self.b.extend(&[0x4C, 0x89, 0xC0]); // mov rax, r8 = dst
                self.b.extend(&[0x48, 0x83, 0xC0, 0x08]); // add rax, 8 (tras la clase)
                // clase Map con la forma del destino (5 | id<<8)
                let sid = self.map_shape_id(&dst_kty, &dst_vty, dst_pk, dst_paired_v, aliases);
                let cw5: i32 = 5 | ((sid as i32) << 8);
                self.b.extend(&[0x48, 0xC7, 0x40, 0xF8]);
                self.b.extend(&cw5.to_le_bytes());

                self.b.extend(&[0x50]); // push dst  (=[dst][origen])
                // r15 = dst, r14 = origen, r13 = n, r12 = i
                self.b.extend(&[0x4C, 0x8B, 0x3C, 0x24]); // mov r15,[rsp]=dst
                self.b.extend(&[0x4C, 0x8B, 0x74, 0x24, 0x08]); // r14=[rsp+8]
                self.b.extend(&[0x4D, 0x8B, 0x6E, 0x10]); // r13=[r14+16] = n
                self.b.extend(&[0x4D, 0x31, 0xE4]); // xor r12,r12 = i=0
                // [r15] = r15 (vigente); [r15+8] = n (cap); [r15+16] = n
                self.b.extend(&[0x4D, 0x89, 0x3F]); // mov [r15], r15
                self.b.extend(&[0x4D, 0x89, 0x6F, 0x08]); // mov [r15+8], r13
                self.b.extend(&[0x4D, 0x89, 0x6F, 0x10]); // mov [r15+16], r13
                let loop_l = self.label();
                let done = self.label();
                // direccion de celda en r8/r9: reg*16 + base + disp
                let celda = |a: &mut Asm,
                             dir_reg: &[u8],
                             base: &[u8],
                             disp: u8,
                             stride: i64| {
                    a.b.extend(dir_reg); // mov r?, r12
                    if stride == 32 {
                        a.b.extend(&[0x49, 0xC1, 0xE0 | (dir_reg[2] & 0x07), 0x05]); // shl r?, 5
                    } else if stride == 24 {
                        // r? = 24*i (16i + 8i, rax de scratch)
                        a.b.extend(&[0x4C, 0x89, 0xC0 | ((dir_reg[2] & 0x07) << 3)]); // mov rax, r?
                        a.b.extend(&[0x48, 0xC1, 0xE0, 0x03]); // shl rax, 3
                        a.b.extend(&[0x49, 0xC1, 0xE0 | (dir_reg[2] & 0x07), 0x04]); // shl r?, 4
                        a.b.extend(&[0x49, 0x01, 0xC0 | (dir_reg[2] & 0x07)]); // add r?, rax
                    } else {
                        a.b.extend(&[0x49, 0xC1, 0xE0 | (dir_reg[2] & 0x07), 0x04]); // shl r?, 4
                    }
                    a.b.extend(base); // add r?, r14/r15
                    a.b.extend(&[0x49, 0x83, 0xC0 | (dir_reg[2] & 0x07), disp]);
                };
                self.mark(&loop_l);
                self.b.extend(&[0x4D, 0x39, 0xEC]); // cmp r13, r12
                self.jcc(4, &done); // je (i == n)
                for (disp, cty, dty) in [
                    (24u8, kty.as_ref(), &dst_kty),
                    (32u8, vty.as_ref(), &dst_vty),
                ] {
                    // valor = [r14 + paso_src*i + disp] -> r8
                    celda(
                        self,
                        &[0x4D, 0x89, 0xE0], // mov r8, r12
                        &[0x4D, 0x01, 0xF0], // add r8, r14
                        disp,
                        stride_src,
                    );
                    self.b.extend(&[0x4D, 0x8B, 0x00]); // mov r8, [r8]
                    if is_aggregate(cty, aliases) {
                        self.b.extend(&[0x4C, 0x89, 0xC0]); // mov rax, r8
                        self.emit_copy_to(cty, dty, frame, ctx, aliases)?;
                        self.b.extend(&[0x49, 0x89, 0xC0]); // mov r8, rax
                    }
                    // [r15 + paso_dst*i + disp] = r8
                    celda(
                        self,
                        &[0x4D, 0x89, 0xE1], // mov r9, r12
                        &[0x4D, 0x01, 0xF9], // add r9, r15
                        disp,
                        stride_dst,
                    );
                    self.b.extend(&[0x4D, 0x89, 0x01]); // mov [r9], r8
                }
                for (src_dp, dst_dp, src_off, dst_off, drop_l, dst_elem, src_elem) in [
                    (
                        src_paired_v,
                        dst_paired_v,
                        40u8,
                        40u8,
                        &drop_fail_v,
                        &dst_vty,
                        vty.as_ref(),
                    ),
                    (
                        src_pk,
                        dst_pk,
                        if src_paired_v { 48u8 } else { 40u8 },
                        if dst_paired_v { 48u8 } else { 40u8 },
                        &drop_fail_k,
                        &dst_kty,
                        kty.as_ref(),
                    ),
                ] {
                    if src_dp || dst_dp {
                        // tag: [origen+off+paso_src*i] ->
                        // [dst+off+paso_dst*i] (origen plano: tag entero)
                        if src_dp {
                            celda(
                                self,
                                &[0x4D, 0x89, 0xE0], // mov r8, r12
                                &[0x4D, 0x01, 0xF0], // add r8, r14
                                src_off,
                                stride_src,
                            );
                            self.b.extend(&[0x4D, 0x8B, 0x00]); // mov r8, [r8]
                            if let Some(fl) = drop_l {
                                // descarte: solo el tag 0 cabe en
                                // el destino plano sin tag; el 3
                                // (forma Bool) tambien si el destino
                                // es `Bool` pelon (T-0028); el 1
                                // (forma Real) si el destino es un
                                // mixto `Real | puntero` plano.
                                let ok_l = self.label();
                                self.b.extend(&[
                                    0x49, 0x83, 0xF8, 0x00,
                                ]); // cmp r8, 0
                                self.jcc(4, &ok_l); // je: representable
                                if is_plain_bool_ty(dst_elem, aliases) {
                                    self.b.extend(&[
                                        0x49, 0x83, 0xF8, 0x03,
                                    ]); // cmp r8, 3
                                    self.jcc(4, &ok_l); // je: forma Bool
                                }
                                if mixed_real_ptr(dst_elem, aliases).is_some() {
                                    self.b.extend(&[
                                        0x49, 0x83, 0xF8, 0x01,
                                    ]); // cmp r8, 1
                                    self.jcc(4, &ok_l); // je: forma Real plana
                                }
                                self.jmp(fl);
                                self.mark(&ok_l);
                            }
                        } else if is_plain_bool_ty(src_elem, aliases)
                            && (bool_scalar_mix(dst_elem, aliases)
                                || presence_union(dst_elem, aliases))
                        {
                            // `Bool` pelon hacia un destino que
                            // distingue la forma Bool: tag 3 (T-0028)
                            self.b.extend(&[0x49, 0xC7, 0xC0, 0x03, 0x00, 0x00, 0x00]); // mov r8, 3
                        } else {
                            self.b.extend(&[0x4D, 0x31, 0xC0]); // xor r8, r8
                        }
                        if dst_dp {
                            celda(
                                self,
                                &[0x4D, 0x89, 0xE1], // mov r9, r12
                                &[0x4D, 0x01, 0xF9], // add r9, r15
                                dst_off,
                                stride_dst,
                            );
                            self.b.extend(&[0x4D, 0x89, 0x01]); // mov [r9], r8
                        }
                    }
                }
                self.b.extend(&[0x49, 0xFF, 0xC4]); // inc r12
                self.jmp(&loop_l);
                self.mark(&done);
                // rax = dst
                self.b.extend(&[0x4C, 0x89, 0xF8]); // mov rax, r15
                // restaurar: pop origen/dst (2) + r15..r12 (4)
                self.b.extend(&[0x48, 0x83, 0xC4, 0x10]); // add rsp,16
                self.b.push(0x41); self.b.push(0x5F); // pop r15
                self.b.push(0x41); self.b.push(0x5E); // pop r14
                self.b.push(0x41); self.b.push(0x5D); // pop r13
                self.b.push(0x41); self.b.push(0x5C); // pop r12
                if drop_fail_v.is_some() || drop_fail_k.is_some() {
                    let end_l = self.label();
                    self.jmp(&end_l);
                    if let Some(fl) = &drop_fail_v {
                        self.mark(fl);
                        self.emit_rt_unsupported(
                            "dropping value presence tags in a map copy is not compiled yet",
                        );
                    }
                    if let Some(fl) = &drop_fail_k {
                        self.mark(fl);
                        self.emit_rt_unsupported(
                            "copying maps whose key pairing differs is not compiled yet",
                        );
                    }
                    self.mark(&end_l);
                }
                Ok(())
            }
            _ => Ok(()), // escalar/texto/atomos: identidad
        }
    }

    /// Copia privada en las fronteras de valor (T-0034): como
    /// `emit_copy_to` sobre el valor en rax, pero un origen
    /// union con presencia centinela copia solo cuando el
    /// valor esta presente (el centinela 0 = ausente ya lo
    /// rechazo la guarda; sin centinela no hay despacho seguro
    /// y se mantiene la identidad de hoy).
    fn emit_private_copy(
        &mut self,
        src_ty: &Ty,
        dst_ty: &Ty,
        frame: &Frame,
        ctx: &mut Ctx,
        aliases: &Aliases,
    ) -> Result<(), StaticError> {
        if matches!(resolve(src_ty, aliases), Ty::Union(..))
            && sentinel_presence_ty(src_ty, aliases)
        {
            let members: Vec<Ty> = union_members(src_ty, aliases, false)
                .iter()
                .map(|m| resolve(m, aliases))
                .filter(|m| !matches!(m, Ty::None_))
                .collect();
            if members.len() == 1 && is_aggregate(&members[0], aliases) {
                let end_l = self.label();
                self.b.extend(&[0x48, 0x85, 0xC0]); // test rax, rax
                self.jcc(4, &end_l); // je: ausente (centinela)
                self.emit_copy_to(
                    &members[0], dst_ty, frame, ctx, aliases)?;
                self.mark(&end_l);
            }
            return Ok(());
        }
        self.emit_copy_to(src_ty, dst_ty, frame, ctx, aliases)
    }

    /// Emite una sentencia. Con `want_value` deja el valor en la pila.
    fn emit_stmt(
        &mut self,
        st: &Node,
        frame: &Frame,
        want_value: bool,
        ctx: &mut Ctx,
        aliases: &Aliases,
    ) -> Result<(), StaticError> {
        match &st.kind {
            Kind::VarDecl { ty: dty, init, .. } => {
                self.emit(init, frame, ctx, aliases)?;
                self.pop_rax();
                // RFC 0004, 3: valor agregado que no nacio fresco => copia
                // (o conversion de layout origen -> destino)
                // T-0034: la copia se decide por el destino
                // (una lectura `[Int]|none` no es agregado como
                // origen pero si como destino `[Int]`)
                let src_ty0 = eff_ty(init, frame, aliases);
                if (may_be_aggregate(&src_ty0, aliases)
                    || may_be_aggregate(dty, aliases))
                    && (!is_fresh(&init.kind)
                        || layout_differs(&init.ty(), dty, aliases))
                    && !guard_always_fails(init, frame, aliases)
                {
                    self.emit_private_copy(
                        &src_ty0,
                        dty,
                        frame,
                        ctx,
                        aliases,
                    )?;
                }
                let off = st.slot.get();
                if off == -1 {
                    return Err(internal("slot de declaracion sin asignar"));
                }
                self.store_rbp(off, Reg::Rax);
                if let Some(toff) = frame.tag_slots.get(&off).copied() {
                    self.emit_tag_for(init, frame, aliases);
                    self.store_rbp(toff, Reg::Rcx);
                }
                if want_value {
                    self.push_rax();
                }
            }
            Kind::Assign { path, init, .. } => {
                if path.is_empty() {
                    self.emit(init, frame, ctx, aliases)?;
                    self.pop_rax();
                    let dst_ty = assign_dst_ty(st, frame);
                    // T-0034: como en VarDecl, el destino manda
                    // (lecturas union `[Int]|none` hacia `[Int]`)
                    let src_ty0 = eff_ty(init, frame, aliases);
                    if (may_be_aggregate(&src_ty0, aliases)
                        || may_be_aggregate(&dst_ty, aliases))
                        && (!is_fresh(&init.kind)
                            || layout_differs(&init.ty(), &dst_ty, aliases))
                        && !guard_always_fails(init, frame, aliases)
                    {
                        self.emit_private_copy(
                            &src_ty0,
                            &dst_ty,
                            frame,
                            ctx,
                            aliases,
                        )?;
                    }
                    if st.slot.get() == -1 && st.cap_idx.get() >= 0 {
                        // escritura en la copia capturada del cierre
                        // (foto del espec: no sale al exterior)
                        let idx = st.cap_idx.get();
                        let has_tag =
                            frame.cap_tags.contains_key(&(idx as usize));
                        self.b.push(0x50); // push rax = valor
                        if has_tag {
                            self.emit_tag_for(init, frame, aliases);
                            self.b.push(0x51); // push rcx = tag
                        }
                        self.load_rbp(frame.clos, Reg::Rax);
                        if has_tag {
                            self.pop_rcx(); // tag
                        }
                        self.pop_reg(Reg::R10); // valor
                        let offv = 8 + 8 * idx;
                        if (-128..=127).contains(&offv) {
                            self.b.extend(&[0x4C, 0x89, 0x50, offv as u8]);
                        } else {
                            self.b.extend(&[0x4C, 0x89, 0x90]);
                            self.b.extend(&offv.to_le_bytes());
                        }
                        if has_tag {
                            let toff =
                                cap_tag_off(idx as usize, frame.ncap);
                            if (-128..=127).contains(&toff) {
                                self.b.extend(&[0x4C, 0x89, 0x48, toff as u8]);
                            } else {
                                self.b.extend(&[0x4C, 0x89, 0x88]);
                                self.b.extend(&toff.to_le_bytes());
                            }
                        }
                        self.b.extend(&[0x4C, 0x89, 0xD0]); // mov rax, r10
                        if want_value {
                            self.push_rax();
                        }
                    } else {
                    let off = st.slot.get();
                    if off == -1 {
                        return Err(internal("slot de asignacion sin asignar"));
                    }
                    self.store_rbp(off, Reg::Rax);
                    // T-0038: autocaptura (`_fill_caps` del espec):
                    // el cierre recien guardado se parchea a si
                    // mismo en las capturas fuente 2. rax aun es el
                    // puntero del objeto.
                    if matches!(init.kind, Kind::Fnlit { .. }) {
                        let srcs = init
                            .cap_src
                            .borrow()
                            .clone()
                            .unwrap_or_default();
                        for (i, (kind, _v)) in srcs.iter().enumerate() {
                            if *kind == 2 {
                                let coff = 8 + 8 * i as i32;
                                self.store_mem(Reg::Rax, Reg::Rax, coff);
                            }
                        }
                    }
                    if let Some(toff) = frame.tag_slots.get(&off).copied() {
                        self.emit_tag_for(init, frame, aliases);
                        self.store_rbp(toff, Reg::Rcx);
                    }
                    if want_value {
                        self.push_rax();
                    }
                    }
                } else if matches!(
                    path.last(),
                    Some(tino_syntax::parser::TargetStep::Index { is_map, .. })
                        if is_map.get()
                ) {
                    // m[clave] = valor: valor, luego contenedor, luego
                    // clave (RFC 0004, 5) y entra por q_mapset (sin
                    // direccion estable); el mapa puede realojarse.
                    // Con valor Real exacto el tag se captura tras
                    // emitir el valor (el camino pisa rcx).
                    let paired_step = matches!(
                        &path[path.len() - 1],
                        tino_syntax::parser::TargetStep::Index {
                            paired,
                            ..
                        } if paired.get()
                    );
                    let cont_ty = path_leaf_ty(
                        &assign_dst_ty(st, frame),
                        &path[..path.len() - 1],
                        aliases,
                    );
                    let ckt: Ty = match resolve(&cont_ty, aliases) {
                        Ty::Map(k2, ..) => (*k2).clone(),
                        _ => match &path[path.len() - 1] {
                            tino_syntax::parser::TargetStep::Index {
                                idx, ..
                            } => idx.ty(),
                            _ => Ty::Base("Int".into()),
                        },
                    };
                    let paired_k_step = map_key_paired(&ckt, aliases);
                    let cvt: Ty = match resolve(&cont_ty, aliases) {
                        Ty::Map(_, v2, ..) => (*v2).clone(),
                        _ => Ty::Base("Int".into()),
                    };
                    if !paired_step {
                        let dst_ty0 = path_leaf_ty(
                            &assign_dst_ty(st, frame),
                            path,
                            aliases,
                        );
                        if mixed_intform_risk(init, &dst_ty0, frame, aliases) {
                            return Err(unsupported(
                                st,
                                "integer-form values in a map whose value type mixes Real with a pointer type are not compiled yet",
                            ));
                        }
                        if let Some(
                            tino_syntax::parser::TargetStep::Index {
                                idx,
                                ..
                            },
                        ) = path.last()
                        {
                            let kt0 = idx.ty();
                            if mixed_intform_risk(idx, &kt0, frame, aliases) {
                                return Err(unsupported(
                                    st,
                                    "integer-form values as keys of a map whose key type mixes Real with a pointer type are not compiled yet",
                                ));
                            }
                        }
                    }
                    let map_pres_check = !paired_step
                        && !sentinel_presence_ty(
                            &path_leaf_ty(
                                &assign_dst_ty(st, frame),
                                path,
                                aliases,
                            ),
                            aliases,
                        )
                        && (ty_admits_none(
                            &eff_ty(init, frame, aliases),
                            aliases,
                        ) || ty_admits_none(
                            &init.src_ty_or_ty(),
                            aliases,
                        ));
                    if paired_step {
                        self.emit(init, frame, ctx, aliases)?;
                        self.pop_rax();
                        self.emit_tag_for(init, frame, aliases); // rcx = tag
                        self.b.extend(&[0x51]); // push tag
                        self.b.extend(&[0x50]); // push valor: [val][tag]
                    } else {
                        self.emit(init, frame, ctx, aliases)?;
                        if map_pres_check {
                            // valor plano sin presencia: un `none`
                            // en vivo daria rc 2 honesto en vez de
                            // imprimirse `0` (salida falsa)
                            self.pop_rax();
                            self.emit_tag_for(init, frame, aliases);
                            self.emit_tag_rc2_guard(
                                "none values in a map whose value type has no presence tag are not compiled yet",
                                true,
                            );
                            self.push_rax();
                        }
                    } // valor en pila
                    let np = path.len();
                    self.emit_place_rooted(
                        st,
                        &path[..np - 1],
                        frame,
                        ctx,
                        aliases,
                    )?;
                    let (idx_node, kt) = match &path[np - 1] {
                        tino_syntax::parser::TargetStep::Index { idx, .. } => {
                            ((**idx).clone(), ckt.clone())
                        }
                        _ => unreachable!(),
                    };
                    let setter = self.register_map_setter(
                        &kt,
                        &cvt,
                        paired_step,
                        paired_k_step,
                        &idx_node,
                        aliases,
                    )?;
                    self.b.extend(&[0x50]); // push mapa: [mapa][valor]
                    self.emit(&idx_node, frame, ctx, aliases)?; // [clave][mapa][valor]
                    if paired_k_step {
                        // tag de la clave tras emitirla: rcx, empujar
                        // sobre la pila: [ktag][clave][mapa][valor]
                        self.emit_tag_for(&idx_node, frame, aliases);
                        self.b.extend(&[0x51]); // push ktag
                    } else if !sentinel_presence_ty(&ckt, aliases)
                        && ty_admits_none(
                            &eff_ty(&idx_node, frame, aliases),
                            aliases,
                        )
                    {
                        // clave plana sin presencia: un `none`
                        // en vivo daria rc 2 honesto en vez de
                        // guardar una clave `0` falsa
                        self.emit_tag_for(&idx_node, frame, aliases);
                        self.emit_tag_rc2_guard(
                            "none keys in a map whose key type has no presence tag are not compiled yet",
                            true,
                        );
                    }
                    let dst_ty = path_leaf_ty(
                        &assign_dst_ty(st, frame),
                        path,
                        aliases,
                    );
                    let koff: u8 = if paired_k_step { 8 } else { 0 };
                    if is_aggregate(&init.ty(), aliases)
                        && (!is_fresh(&init.kind)
                            || layout_differs(&init.ty(), &dst_ty, aliases))
                        && !guard_always_fails(init, frame, aliases)
                    {
                        self.b.extend(&[0x48, 0x8B, 0x44, 0x24, 16 + koff]); // rax=[rsp+16|24]
                        self.emit_copy_to(
                            &init.ty(),
                            &dst_ty,
                            frame,
                            ctx,
                            aliases,
                        )?;
                        self.b.extend(&[0x48, 0x89, 0x44, 0x24, 16 + koff]); // [rsp+16|24]=rax
                    }
                    // offsets de pila segun (vtag, ktag):
                    // base sin ktag: clave[+0] mapa[+8] valor[+16]
                    // vtag[+24]; con ktag todo se desplaza 8.
                    let (vo_off, vt_off) = if paired_k_step {
                        (0x18u8, 0x20u8)
                    } else {
                        (0x10u8, 0x18u8)
                    };
                    // rdi = mapa, rsi = clave, rdx = valor (, rcx = tag)
                    self.b.extend(&[0x48, 0x8B, 0x7C, 0x24, 8 + koff]); // rdi,[rsp+8|16]
                    if paired_k_step {
                        self.b.extend(&[0x4C, 0x8B, 0x44, 0x24, 0x00]); // r8,[rsp] = ktag
                        self.b.extend(&[0x48, 0x8B, 0x74, 0x24, 0x08]); // rsi,[rsp+8] = clave
                    } else {
                        self.b.extend(&[0x48, 0x8B, 0x34, 0x24]); // mov rsi,[rsp]
                    }
                    self.b.extend(&[0x48, 0x8B, 0x54, 0x24, vo_off]); // rdx,[rsp+vo]
                    if paired_step {
                        self.b.extend(&[0x48, 0x8B, 0x4C, 0x24, vt_off]); // rcx,[rsp+vt]
                    }
                    self.call(&setter);
                    self.b.extend(&[
                        0x48,
                        0x83,
                        0xC4,
                        if paired_step && paired_k_step {
                            0x28
                        } else if paired_step || paired_k_step {
                            0x20
                        } else {
                            0x18
                        },
                    ]); // add rsp, 24|32|40
                    if want_value {
                        self.mov_rax_imm32(0);
                        self.push_rax();
                    }
                } else if leaf_step_paired(path) {
                    // xs[i] = v sobre lista pareada, o p.x = v sobre
                    // campo `Real` exacto de struct: payload en
                    // [dir] y tag en [dir+8]; el tag se captura
                    // antes del camino (emit_place no conserva rcx)
                    self.emit(init, frame, ctx, aliases)?;
                    self.pop_rax(); // valor
                    // T-0034: el valor guardado en la hoja no
                    // comparte heap con su fuente (como en la
                    // rama plana y en mapset, que ya copiaban).
                    {
                        let src_ty = eff_ty(init, frame, aliases);
                        let dst_ty = path_leaf_ty(
                            &assign_dst_ty(st, frame),
                            path,
                            aliases,
                        );
                        if (may_be_aggregate(&src_ty, aliases)
                            || may_be_aggregate(&dst_ty, aliases))
                            && !copy_drops_tags(
                                &src_ty, &dst_ty, aliases)
                            && !is_fresh(&init.kind)
                            && !guard_always_fails(init, frame, aliases)
                        {
                            self.emit_private_copy(
                                &src_ty, &dst_ty, frame, ctx, aliases)?;
                        }
                    }
                    self.emit_tag_for(init, frame, aliases); // rcx = tag
                    self.b.extend(&[0x50]); // push rax (valor)
                    self.b.extend(&[0x51]); // push rcx (tag): [rsp]=tag, [rsp+8]=valor
                    self.emit_place_rooted(st, path, frame, ctx, aliases)?; // rax = dir
                    self.b.extend(&[0x48, 0x8B, 0x4C, 0x24, 0x08]); // mov rcx,[rsp+8]
                    self.b.extend(&[0x48, 0x89, 0x08]); // mov [rax], rcx
                    self.b.extend(&[0x48, 0x8B, 0x0C, 0x24]); // mov rcx,[rsp]
                    self.b.extend(&[0x48, 0x89, 0x48, 0x08]); // mov [rax+8], rcx
                    self.b.extend(&[0x48, 0x83, 0xC4, 0x10]); // add rsp, 16
                    if want_value {
                        self.mov_rax_imm32(0);
                        self.push_rax();
                    }
                } else {
                    // RFC 0004, 5: valor, luego camino, luego escritura
                    let dst_ty0 = path_leaf_ty(
                        &assign_dst_ty(st, frame),
                        path,
                        aliases,
                    );
                    if mixed_intform_risk(init, &dst_ty0, frame, aliases) {
                        return Err(unsupported(
                            st,
                            "integer-form values in an unpaired list element or struct field whose type mixes Real with a pointer type are not compiled yet",
                        ));
                    }
                    self.emit(init, frame, ctx, aliases)?; // valor en pila
                    if !sentinel_presence_ty(&dst_ty0, aliases)
                        && (ty_admits_none(
                            &eff_ty(init, frame, aliases),
                            aliases,
                        ) || ty_admits_none(
                            &init.src_ty_or_ty(),
                            aliases,
                        ))
                    {
                        // slot plano sin tag de presencia: un
                        // `none` en vivo se imprimiria `0`
                        // (salida falsa); presente entra tal cual.
                        // El tag viene del slot de la var origen,
                        // de rcx etiquetado o del centinela; el
                        // respaldo por rango nunca da 2.
                        self.emit_tag_for(init, frame, aliases);
                        self.emit_tag_rc2_guard(
                            "none values in a container slot whose type has no presence tag are not compiled yet",
                            true,
                        );
                    }
                    self.emit_place_rooted(st, path, frame, ctx, aliases)?; // dir
                    self.pop_rcx(); // valor
                    let dst_ty = path_leaf_ty(
                        &assign_dst_ty(st, frame),
                        path,
                        aliases,
                    );
                    if is_aggregate(&init.ty(), aliases)
                        && (!is_fresh(&init.kind)
                            || layout_differs(&init.ty(), &dst_ty, aliases))
                        && !guard_always_fails(init, frame, aliases)
                    {
                        self.b.extend(&[0x50]); // push dir
                        self.b.extend(&[0x48, 0x89, 0xC8]); // mov rax, rcx
                        self.emit_copy_to(
                            &init.ty(),
                            &dst_ty,
                            frame,
                            ctx,
                            aliases,
                        )?;
                        self.pop_rcx(); // dir
                        self.b.extend(&[0x48, 0x89, 0x01]); // mov [rcx], rax
                    } else {
                        self.b.extend(&[0x48, 0x89, 0x08]); // mov [rax], rcx
                    }
                    if want_value {
                        self.mov_rax_imm32(0);
                        self.push_rax();
                    }
                }
            }
            Kind::ExprStmt { e } => {
                self.emit(e, frame, ctx, aliases)?;
                if !want_value {
                    self.pop_rax();
                }
            }
            Kind::Spawn { e } => {
                let (f, args) = match &e.kind {
                    Kind::Call { f, args } => (f, args),
                    _ => return Err(unsupported(st, "spawn requires a call")),
                };
                self.emit_spawn(e, f, args, frame, ctx, aliases)?;
                // el valor de la tarea se descarta (RFC 0007, seccion 1)
                self.mov_rax_imm32(0);
                if want_value {
                    self.push_rax();
                }
            }
            Kind::If { cond, then, els, .. } => {
                // la condicion Bool-mezcla corre la guarda de fit
                // contra Bool al final de emit(cond) (rc 1 del
                // espec si el tag no es la forma Bool, T-0028)
                self.emit(cond, frame, ctx, aliases)?;
                self.pop_rax();
                self.test_rax();
                let l_else = self.label();
                let l_end = self.label();
                self.jcc(4, &l_else); // je
                self.emit_block(then, frame, want_value, ctx, aliases)?;
                if want_value {
                    self.jmp(&l_end);
                    self.mark(&l_else);
                    if let Some(eb) = els {
                        self.emit_block(eb, frame, true, ctx, aliases)?;
                    } else {
                        self.mov_rax_imm32(0);
                        self.push_rax();
                    }
                    self.mark(&l_end);
                } else {
                    self.jmp(&l_end);
                    self.mark(&l_else);
                    if let Some(eb) = els {
                        self.emit_block(eb, frame, false, ctx, aliases)?;
                    }
                    self.mark(&l_end);
                }
            }
            Kind::Each { var: _, seq, body } => {
                let _ = st.slot.get();
                let var_slot = st.slot.get();
                if var_slot == -1 {
                    return Err(internal("slot de variable de bucle sin asignar"));
                }
                self.emit(seq, frame, ctx, aliases)?;
                self.pop_rax(); // rax = puntero de la secuencia
                // T-0031: lp1/lp2 (cursor/fin) son slots fijos de
                // todo `each`; salvar los del bucle envolvente en
                // la pila al entrar y restaurarlos al salir (la
                // salida siempre pasa por l_done: fin o `stop`).
                self.b.extend(&[0xFF, 0x75, frame.lp1 as u8]); // push [rbp+lp1]
                self.b.extend(&[0xFF, 0x75, frame.lp2 as u8]); // push [rbp+lp2]
                // listas: [len][e0]... (paso 8, base +8);
                // mapas: [cap][n][k0][v0]... (claves a +16, paso 16)
                let seq_eff = eff_ty(seq, frame, aliases);
                let paired_each = list_paired(&seq_eff, aliases);
                let es_mapa =
                    matches!(resolve(&seq_eff, aliases), Ty::Map(..));
                let paired_map = map_paired(&seq_eff, aliases);
                let paired_mapk = match resolve(&seq_eff, aliases) {
                    Ty::Map(k2, ..) => map_key_paired(&k2, aliases),
                    _ => false,
                };
                let map_stride_sz = map_stride(paired_map, paired_mapk);
                if es_mapa {
                    self.emit_resolve_map(Reg::Rax);
                    self.b.extend(&[0x48, 0x8B, 0x50, 0x10]); // mov rdx,[rax+16]
                    emit_stride_i(self, Reg::Rdx, Reg::Rcx, map_stride_sz);
                    self.b.extend(&[0x48, 0x01, 0xC2]); // add rdx, rax
                    self.b.extend(&[0x48, 0x83, 0xC2, 0x18]); // add rdx, 24
                    self.store_rbp(frame.lp2, Reg::Rdx);
                    self.b.extend(&[0x48, 0x83, 0xC0, 0x18]); // add rax, 24
                } else {
                    // fin = ptr + 8 + stride*len (16 si pareada)
                    self.b.extend(&[0x48, 0x8B, 0x10]); // mov rdx, [rax]
                    self.b.extend(&[0x48, 0xC1, 0xE2, if paired_each { 0x04 } else { 0x03 }]); // shl rdx, 3|4
                    self.b.extend(&[0x48, 0x01, 0xC2]); // add rdx, rax
                    self.b.extend(&[0x48, 0x83, 0xC2, 0x08]); // add rdx, 8
                    self.store_rbp(frame.lp2, Reg::Rdx);
                    // cursor = primer elemento (ptr + 8)
                    self.b.extend(&[0x48, 0x83, 0xC0, 0x08]); // add rax, 8
                }
                self.store_rbp(frame.lp1, Reg::Rax);
                let l_top = self.label();
                let l_done = self.label();
                self.mark(&l_top);
                self.load_rbp(frame.lp1, Reg::Rax);
                self.b.extend(&[0x48, 0x3B, 0x45]); // cmp rax, [rbp+d8] (lp2)
                self.b.push(frame.lp2 as u8);
                self.jcc(4, &l_done); // je
                self.b.extend(&[0x48, 0x8B, 0x08]); // mov rcx, [rax] = elem
                self.store_rbp(var_slot, Reg::Rcx);
                if paired_each {
                    if let Some(toff) =
                        frame.tag_slots.get(&var_slot).copied()
                    {
                        self.b.extend(&[0x48, 0x8B, 0x48, 0x08]); // mov rcx,[rax+8]
                        self.store_rbp(toff, Reg::Rcx);
                    }
                } else if es_mapa && paired_mapk {
                    if let Some(toff) =
                        frame.tag_slots.get(&var_slot).copied()
                    {
                        // ktag de la clave en [cursor+16|24]
                        self.load_mem(
                            Reg::Rcx,
                            Reg::Rax,
                            if paired_map { 24 } else { 16 },
                        );
                        self.store_rbp(toff, Reg::Rcx);
                    }
                }
                self.b.extend(&[0x48, 0x83, 0x45]); // add qword [rbp+d8], paso
                self.b.push(frame.lp1 as u8);
                self.b.push(if es_mapa {
                    map_stride_sz as u8
                } else if paired_each {
                    0x10
                } else {
                    0x08
                });
                let save = std::mem::take(&mut ctx.loops);
                ctx.loops.push((l_done.clone(), l_top.clone()));
                self.emit_block(body, frame, false, ctx, aliases)?;
                ctx.loops = save;
                self.jmp(&l_top);
                self.mark(&l_done);
                // T-0031: restaurar cursor/fin del bucle envolvente
                self.b.extend(&[0x8F, 0x45, frame.lp2 as u8]); // pop [rbp+lp2]
                self.b.extend(&[0x8F, 0x45, frame.lp1 as u8]); // pop [rbp+lp1]
            }
            Kind::While { cond, body } => {
                // como en `if`: la guarda contra Bool decide en
                // runtime (T-0028)
                let l_top = self.label();
                let l_done = self.label();
                self.mark(&l_top);
                self.emit(cond, frame, ctx, aliases)?;
                self.pop_rax();
                self.test_rax();
                self.jcc(4, &l_done); // je
                let save = std::mem::take(&mut ctx.loops);
                ctx.loops.push((l_done.clone(), l_top.clone()));
                self.emit_block(body, frame, false, ctx, aliases)?;
                ctx.loops = save;
                self.jmp(&l_top);
                self.mark(&l_done);
            }
            Kind::Loop { body } => {
                let l_top = self.label();
                let l_done = self.label();
                self.mark(&l_top);
                let save = std::mem::take(&mut ctx.loops);
                ctx.loops.push((l_done.clone(), l_top.clone()));
                self.emit_block(body, frame, false, ctx, aliases)?;
                ctx.loops = save;
                self.jmp(&l_top);
                self.mark(&l_done);
            }
            Kind::Cases { scrut, arms, other } => {
                self.emit(scrut, frame, ctx, aliases)?;
                self.pop_rax();
                // T-0038: slot dedicado (lp3), no el cursor de `each`
                self.store_rbp(frame.lp3, Reg::Rax);
                let l_end = self.label();
                let mut arm_labels: Vec<(String, &tino_syntax::parser::CaseArm)> =
                    Vec::new();
                for arm in arms.iter() {
                    arm_labels.push((self.label(), arm));
                }
                let ss = eq_shape_var(scrut, frame, aliases);
                for (lbl, arm) in arm_labels.iter() {
                    self.load_rbp(frame.lp3, Reg::Rax);
                    let pv = match &arm.pat.kind {
                        Kind::Lit(Lit::Int(v)) => Some(PatVal::Int(*v)),
                        Kind::Lit(Lit::Float(f)) => Some(PatVal::Real(*f)),
                        Kind::Lit(Lit::Bool(b)) => Some(PatVal::Bool(*b)),
                        Kind::Lit(Lit::Text(t)) => Some(PatVal::Text(t.clone())),
                        Kind::Lit(Lit::Bytes(bs)) => {
                            Some(PatVal::Bytes(bs.clone()))
                        }
                        Kind::Neg { a }
                            if matches!(&a.kind, Kind::Lit(Lit::Int(_))) =>
                        {
                            match &a.kind {
                                Kind::Lit(Lit::Int(u)) => Some(PatVal::Int(-*u)),
                                _ => None,
                            }
                        }
                        Kind::Var(nm) => Some(PatVal::Atom(nm.clone())),
                        _ => None,
                    };
                    let sty = arm
                        .pat
                        .guard
                        .borrow()
                        .clone()
                        .unwrap_or_else(|| eff_ty(scrut, frame, aliases));
                    // Guarda del patron (el chequeo la marca con
                    // el tipo del scrutinee cuando la interseccion
                    // es parcial): si el valor literal no cabe, el
                    // espec falla en runtime al evaluarlo (rc 1).
                    if arm.pat.guard.borrow().is_some() {
                        if let Some(v) = &pv {
                            let fits = match v {
                                PatVal::Atom(nm) => {
                                    let id = self.atom_id(nm) as i64;
                                    Some(atom_id_fits(id, nm, &sty, aliases, 0))
                                }
                                _ => pat_lit_fits(v, &sty, aliases, 0),
                            };
                            match fits {
                                Some(true) => {}
                                Some(false) => {
                                    self.emit_pat_dyn_fail(
                                        v, &sty, &arm.pat, aliases,
                                    );
                                    // emit_dyn_fail sale con 1: el
                                    // brazo no compara (y no debe ni
                                    // compilar la comparacion: p. ej.
                                    // un scrutinee Dyn daria rc 2)
                                    continue;
                                }
                                None => {
                                    return Err(unsupported(
                                        &arm.pat,
                                        "checking a case pattern against a where type is not compiled yet",
                                    ));
                                }
                            }
                        }
                    }
                    match &pv {
                        Some(PatVal::Int(v)) => {
                            // `true` viaja como 1: si el tipo admite
                            // Bool y (Int o Real), el payload crudo
                            // no discrimina la forma (rc 2 honesto,
                            // como `==` e imprimir Int | Bool). Sin
                            // Bool, la comparacion numerica por
                            // formas cubre Real y uniones numericas.
                            if ty_admits_form(&sty, aliases, "Bool", 0)
                                && (ty_admits_form(&sty, aliases, "Int", 0)
                                    || ty_admits_form(&sty, aliases, "Real", 0))
                            {
                                return Err(unsupported(
                                    &arm.pat,
                                    "matching an Int | Bool value against a number is not compiled yet",
                                ));
                            }
                            if ty_is_atom_type(&sty, aliases, 0)
                                || (ty_has_atom_leaf(&sty, aliases, 0)
                                    && (ty_admits_base(&sty, aliases, "Int", 0)
                                        || ty_admits_base(&sty, aliases, "Real", 0)
                                        || ty_admits_base(&sty, aliases, "Bool", 0)))
                            {
                                return Err(unsupported(
                                    &arm.pat,
                                    "matching an atom value against a number is not compiled yet",
                                ));
                            }
                            if is_exact_real(&sty, aliases) {
                                // dominio flotante, como el `==`
                                // del espec: float(a) == float(b)
                                self.movabs_rcx_imm(
                                    (*v as f64).to_bits() as i64,
                                );
                                self.emit_eq_shape(
                                    &arm.pat, &ss, &EqShape::Real, false,
                                )?;
                                self.test_rax();
                                self.jcc(5, lbl); // jne: igual
                            } else if ty_admits_form(&sty, aliases, "Real", 0) {
                                // union numerica: la forma en
                                // runtime decide el dominio; se
                                // prueban ambos (entero y flotante)
                                self.movabs_rcx_imm(*v);
                                self.emit_eq_shape(
                                    &arm.pat, &ss, &EqShape::Int, true,
                                )?;
                                self.test_rax();
                                self.jcc(5, lbl); // jne: igual
                                self.load_rbp(frame.lp3, Reg::Rax);
                                self.movabs_rcx_imm(
                                    (*v as f64).to_bits() as i64,
                                );
                                self.emit_eq_shape(
                                    &arm.pat, &ss, &EqShape::Real, false,
                                )?;
                                self.test_rax();
                                self.jcc(5, lbl); // jne: igual
                            } else {
                                self.movabs_rcx_imm(*v);
                                self.emit_eq_shape(
                                    &arm.pat, &ss, &EqShape::Int, true,
                                )?;
                                self.test_rax();
                                self.jcc(5, lbl); // jne: igual
                            }
                            continue;
                        }
                        Some(PatVal::Real(f)) => {
                            if (ty_admits_form(&sty, aliases, "Bool", 0)
                                && ty_admits_form(&sty, aliases, "Real", 0))
                                || (ty_has_atom_leaf(&sty, aliases, 0)
                                    && ty_admits_base(&sty, aliases, "Real", 0))
                            {
                                return Err(unsupported(
                                    &arm.pat,
                                    "matching a Bool | Real value against a number is not compiled yet",
                                ));
                            }
                            // igualdad numerica (forma entera del
                            // scrutinee incluida), como `==` de Real
                            self.movabs_rcx_imm(f.to_bits() as i64);
                            self.emit_eq_shape(
                                &arm.pat, &ss, &EqShape::Real, false,
                            )?;
                            self.test_rax();
                            self.jcc(5, lbl); // jne: igual
                            continue;
                        }
                        Some(PatVal::Bool(b)) => {
                            if ty_admits_form(&sty, aliases, "Bool", 0)
                                && ty_admits_form(&sty, aliases, "Int", 0)
                            {
                                return Err(unsupported(
                                    &arm.pat,
                                    "matching an Int | Bool value against true/false is not compiled yet",
                                ));
                            }
                            if ty_is_atom_type(&sty, aliases, 0)
                                || (ty_has_atom_leaf(&sty, aliases, 0)
                                    && ty_admits_base(&sty, aliases, "Bool", 0))
                            {
                                return Err(unsupported(
                                    &arm.pat,
                                    "matching an atom value against true/false is not compiled yet",
                                ));
                            }
                            if matches!(ss, EqShape::Dyn) {
                                return Err(unsupported(
                                    &arm.pat,
                                    "equality of values without a static shape is not compiled yet",
                                ));
                            }
                            self.movabs_rcx_imm(*b as i64);
                            // cae a la comparacion cruda comun
                        }
                        Some(PatVal::Text(t)) => {
                            let tl = self.text_blob(t);
                            self.mov_rcx_label(&tl);
                            self.b.extend(&[0x48, 0x83, 0xC1, 0x08]); // rcx = blob+8
                            self.emit_eq_shape(
                                &arm.pat, &ss, &EqShape::Text, true,
                            )?;
                            self.test_rax();
                            self.jcc(5, lbl); // jne: igual
                            continue;
                        }
                        Some(PatVal::Bytes(bs)) => {
                            let bl = self.bytes_blob(bs);
                            self.mov_rcx_label(&bl);
                            self.b.extend(&[0x48, 0x83, 0xC1, 0x08]); // rcx = blob+8
                            self.emit_eq_shape(
                                &arm.pat, &ss, &EqShape::Bytes, true,
                            )?;
                            self.test_rax();
                            self.jcc(5, lbl); // jne: igual
                            continue;
                        }
                        Some(PatVal::Atom(nm)) => {
                            // los atomos viajan como enteros: si el
                            // tipo admite bases escalares planas, el
                            // payload crudo no discrimina (rc 2, como
                            // el `==` contra una variante)
                            if ty_admits_base(&sty, aliases, "Int", 0)
                                || ty_admits_base(&sty, aliases, "Real", 0)
                                || ty_admits_base(&sty, aliases, "Bool", 0)
                            {
                                return Err(unsupported(
                                    &arm.pat,
                                    "matching a numeric value against a variant is not compiled yet",
                                ));
                            }
                            if matches!(ss, EqShape::Dyn) {
                                return Err(unsupported(
                                    &arm.pat,
                                    "equality of values without a static shape is not compiled yet",
                                ));
                            }
                            let id = self.atom_id(nm);
                            self.movabs_rcx_imm(id as i64);
                            // cae a la comparacion cruda comun
                        }
                        None => {
                            return Err(unsupported(
                                &arm.pat,
                                "case pattern must be an atom, integer, boolean, or text literal",
                            ));
                        }
                    }
                    self.cmp_rax_rcx();
                    self.jcc(4, lbl); // je
                }
                if let Some(ob) = other {
                    self.emit_block(ob, frame, want_value, ctx, aliases)?;
                    // sin el salto, el camino sin valor cae en
                    // cascada sobre los cuerpos de los brazos
                    self.jmp(&l_end);
                } else {
                    // inalcanzable: el chequeo garantiza cobertura
                    self.mov_rax_imm32(0);
                    if want_value {
                        self.push_rax();
                    }
                    self.jmp(&l_end);
                }
                for (lbl, arm) in arm_labels.iter() {
                    self.mark(lbl);
                    self.emit_block(&arm.body, frame, want_value, ctx, aliases)?;
                    self.jmp(&l_end);
                }
                self.mark(&l_end);
            }
            Kind::Return { e } => {
                self.emit(e, frame, ctx, aliases)?;
                self.pop_rax();
                // RFC 0004, 3: el retorno de un agregado es una copia
                // (T-0034: tambien si el valor puede traerlo via
                // una union, p. ej. una lectura de mapa)
                let dst_ty =
                    ctx.ret_ty.clone().unwrap_or_else(|| e.ty());
                let src_ty = eff_ty(e, frame, aliases);
                if (may_be_aggregate(&src_ty, aliases)
                    || may_be_aggregate(&dst_ty, aliases))
                    && !guard_always_fails(e, frame, aliases)
                {
                    self.emit_private_copy(
                        &src_ty,
                        &dst_ty,
                        frame,
                        ctx,
                        aliases,
                    )?;
                }
                if ctx.ret_tagged {
                    // el tag de retorno viaja en rcx junto al payload
                    self.emit_tag_for(e, frame, aliases);
                } else if let Some(rt) = ctx.ret_ty.clone() {
                    if !ty_admits_none(&rt, aliases)
                        && ty_admits_none(
                            &eff_ty(e, frame, aliases),
                            aliases,
                        )
                    {
                        // retorno plano sin tag: un `none` en
                        // vivo no tiene representacion fiel en
                        // el llamador (imprimiria `0`)
                        self.emit_tag_for(e, frame, aliases);
                        self.emit_tag_rc2_guard(
                            "none values in a return whose type has no presence tag are not compiled yet",
                            true,
                        );
                    }
                }
                let ep = ctx
                    .epilogue
                    .clone()
                    .ok_or_else(|| internal("'return' fuera de funcion"))?;
                self.jmp(&ep);
            }
            Kind::Stop | Kind::Skip => {
                let want_break = matches!(st.kind, Kind::Stop);
                let lbl = ctx
                    .loops
                    .last()
                    .map(|(b, c)| if want_break { b.clone() } else { c.clone() })
                    .ok_or_else(|| internal("bucle activa sin etiquetas"))?;
                self.jmp(&lbl);
            }
            _ => return Err(internal("sentencia desconocida en emit_stmt")),
        }
        Ok(())
    }

    fn emit_block(
        &mut self,
        stmts: &[Node],
        frame: &Frame,
        want_value: bool,
        ctx: &mut Ctx,
        aliases: &Aliases,
    ) -> Result<(), StaticError> {
        let n = stmts.len();
        for (i, st) in stmts.iter().enumerate() {
            let last = i + 1 == n;
            self.emit_stmt(st, frame, want_value && last, ctx, aliases)?;
        }
        if want_value && n == 0 {
            self.mov_rax_imm32(0);
            self.push_rax();
        }
        Ok(())
    }

    /// Igualdad por valor (== del espec): rax = a, rcx = b -> rax = 1/0.
    /// Despacha por la forma borrada de ambos tipos (eq_shape):
    /// Text/Bytes por contenido (r_eq_bytes), structs campo a campo
    /// y listas elemento a elemento, recursivo.
    /// Igualdad escalar con presencia dinamica: un operando
    /// `Real or none` ausente (tag 2) solo es igual a otro
    /// ausente; con ambos presentes manda la comparacion
    /// numerica habitual de `binop`. El literal `none` cuenta
    /// como ausente estatico (tag 2).
    /// Emite ambos operandos empujando payload y tag de cada uno:
    /// en la pila quedan [payload a][tag a][payload b][tag b].
    /// El literal `none` cuenta como ausente estatico (tag 2);
    /// sin tag dinamico se empuja 0 (presente).
    fn emit_operands_with_tags(
        &mut self,
        a: &Node,
        b: &Node,
        frame: &Frame,
        ctx: &mut Ctx,
        aliases: &Aliases,
    ) -> Result<(), StaticError> {
        for n in [a, b] {
            // emit() deja el payload empujado; aqui va el tag
            self.emit(n, frame, ctx, aliases)?;
            if matches!(&n.kind, Kind::Lit(Lit::None_)) {
                // none estatico: presente = ausente (tag 2)
                self.b.extend(&[0x48, 0xC7, 0xC1, 0x02, 0x00, 0x00, 0x00]); // mov rcx, 2
            } else if let Some(toff) = tagged_real(n, frame, aliases) {
                self.load_rbp(toff, Reg::Rcx);
            } else if ctx.in_pred && is_pred_var(n) {
                // variable del predicado: su tag de forma lo
                // dejo la guarda `where` en el slot reservado
                self.load_rbp(frame.pred_tag, Reg::Rcx);
            } else if !ctx.in_pred && presence_tagged_reg(n, frame, aliases) {
                // rcx ya lleva el tag (convencion rcx_tagged)
            } else if !ctx.in_pred
                && matches!(n.kind, Kind::Call { .. })
                && rcx_tagged(n, frame, aliases)
                && needs_form_tag(&eff_ty(n, frame, aliases), aliases)
            {
                // retorno/recv etiquetado: el tag viaja en rcx
            } else if matches!(n.kind, Kind::Lit(Lit::Bool(_)))
                || (!ctx.in_pred
                    && is_plain_bool_ty(&eff_ty(n, frame, aliases), aliases))
            {
                // forma Bool (tag 3): discriminacion Bool~Int en
                // la igualdad del espec (T-0028)
                self.b.extend(&[0xB9, 0x03, 0x00, 0x00, 0x00]); // mov ecx, 3
            } else if !ctx.in_pred && sentinel_operand(n, frame, aliases) {
                // puntero|none: presencia por centinela (0 = ausente)
                let pres_l = self.label();
                let done_l = self.label();
                self.b.extend(&[0x48, 0x85, 0xC0]); // test rax, rax
                self.jcc(5, &pres_l); // jne: presente
                self.b.extend(&[0xB9, 0x02, 0x00, 0x00, 0x00]); // mov ecx, 2
                self.jmp(&done_l);
                self.mark(&pres_l);
                self.b.extend(&[0x31, 0xC9]); // xor ecx, ecx
                self.mark(&done_l);
            } else {
                // sin tag dinamico: presente por construccion
                self.b.extend(&[0x48, 0x31, 0xC9]); // xor ecx, ecx
            }
            self.b.push(0x51); // push rcx = tag
        }
        Ok(())
    }

    /// Recoge los operandos de emit_operands_with_tags:
    /// rax = payload a, rcx = payload b, r9 = tag a, r8 = tag b.
    fn pop_operands_with_tags(&mut self) {
        self.pop_reg(Reg::R8); // tag b
        self.pop_rcx(); // payload b
        self.pop_reg(Reg::R9); // tag a
        self.pop_rax(); // payload a
    }

    fn emit_eq_presence(
        &mut self,
        e: &Node,
        op: &str,
        a: &Node,
        b: &Node,
        frame: &Frame,
        ctx: &mut Ctx,
        aliases: &Aliases,
    ) -> Result<(), StaticError> {
        self.emit_operands_with_tags(a, b, frame, ctx, aliases)?;
        self.pop_operands_with_tags();
        let a_present = self.label();
        let both_present = self.label();
        let unequal = self.label();
        let apply_l = self.label();
        let done = self.label();
        self.b.extend(&[0x49, 0x83, 0xF9, 0x02]); // cmp r9, 2
        self.jcc(5, &a_present); // jne: a presente
        self.b.extend(&[0x49, 0x83, 0xF8, 0x02]); // cmp r8, 2
        self.jcc(5, &unequal); // jne: b presente, a no -> distintos
        self.mov_rax_imm32(1); // ambos ausentes: iguales
        self.jmp(&apply_l);
        self.mark(&a_present);
        self.b.extend(&[0x49, 0x83, 0xF8, 0x02]); // cmp r8, 2
        self.jcc(4, &unequal); // je: b ausente, a presente -> distintos
        self.jmp(&both_present);
        self.mark(&unequal);
        self.mov_rax_imm32(0);
        self.mark(&apply_l);
        if op == "<>" {
            self.b.extend(&[0x48, 0x83, 0xF0, 0x01]); // xor rax, 1
        }
        self.jmp(&done);
        self.mark(&both_present);
        // T-0028: union Bool+escalar en algun lado: la igualdad
        // del espec discrimina Bool de Int/Real (tag 3 = Bool);
        // Bool solo iguala a Bool con el mismo payload; sin Bool
        // manda la comparacion numerica exacta habitual. El
        // resultado (0/1 en rax) entra por apply_l (invierte <>).
        let bool_mix = bool_scalar_mix(&eff_ty(a, frame, aliases), aliases)
            || bool_scalar_mix(&eff_ty(b, frame, aliases), aliases);
        if bool_mix {
            let ca = bool_mix_class(a, frame, aliases);
            let cb = bool_mix_class(b, frame, aliases);
            if ca == BoolMixClass::Other || cb == BoolMixClass::Other {
                self.jmp(&unequal);
            } else {
                // normaliza el tag de cada lado a su clase estatica
                match ca {
                    BoolMixClass::Bool => {
                        self.b.extend(&[0x49, 0xC7, 0xC1, 0x03, 0x00, 0x00, 0x00])
                    } // mov r9, 3
                    BoolMixClass::Int => {
                        self.b.extend(&[0x45, 0x31, 0xC9])
                    } // xor r9d, r9d
                    BoolMixClass::Real => {
                        self.b.extend(&[0x49, 0xC7, 0xC1, 0x01, 0x00, 0x00, 0x00])
                    } // mov r9, 1
                    _ => {}
                }
                match cb {
                    BoolMixClass::Bool => {
                        self.b.extend(&[0x49, 0xC7, 0xC0, 0x03, 0x00, 0x00, 0x00])
                    } // mov r8, 3
                    BoolMixClass::Int => {
                        self.b.extend(&[0x45, 0x31, 0xC0])
                    } // xor r8d, r8d
                    BoolMixClass::Real => {
                        self.b.extend(&[0x49, 0xC7, 0xC0, 0x01, 0x00, 0x00, 0x00])
                    } // mov r8, 1
                    _ => {}
                }
                let a_bool = self.label();
                let a_real = self.label();
                let mix_if = self.label();
                let ff_l = self.label();
                self.b.extend(&[0x49, 0x83, 0xF9, 0x03]); // cmp r9, 3
                self.jcc(4, &a_bool); // je: a es Bool
                self.b.extend(&[0x49, 0x83, 0xF8, 0x03]); // cmp r8, 3
                self.jcc(4, &unequal); // je: b Bool, a no -> distintos
                self.b.extend(&[0x49, 0x83, 0xF9, 0x01]); // cmp r9, 1
                self.jcc(4, &a_real); // je: a Real
                self.b.extend(&[0x49, 0x83, 0xF8, 0x01]); // cmp r8, 1
                self.jcc(4, &mix_if); // je: b Real, a entero
                // ambos enteros (Bool ya descartado en runtime)
                self.cmp_rax_rcx();
                self.setcc_al(4); // sete
                self.movzx_rax_al();
                self.jmp(&apply_l);
                self.mark(&mix_if); // a entero, b float
                self.emit_exact_mixed("==", false, &apply_l);
                self.mark(&a_real); // a float
                self.b.extend(&[0x49, 0x83, 0xF8, 0x01]); // cmp r8, 1
                self.jcc(4, &ff_l); // je: ambos float
                self.emit_exact_mixed("==", true, &apply_l);
                self.mark(&ff_l);
                self.b.extend(&[0x66, 0x48, 0x0F, 0x6E, 0xC0]); // movq xmm0, rax
                self.b.extend(&[0x66, 0x48, 0x0F, 0x6E, 0xC9]); // movq xmm1, rcx
                self.b.extend(&[0x66, 0x48, 0x0F, 0x2F, 0xC1]); // ucomisd xmm0, xmm1
                self.jcc(10, &unequal); // jp: NaN no iguala
                self.setcc_al(4); // sete
                self.movzx_rax_al();
                self.jmp(&apply_l);
                self.mark(&a_bool); // a Bool: exige b Bool y payload igual
                self.b.extend(&[0x49, 0x83, 0xF8, 0x03]); // cmp r8, 3
                self.jcc(5, &unequal); // jne: b no es Bool
                self.cmp_rax_rcx();
                self.setcc_al(4); // sete
                self.movzx_rax_al();
                self.jmp(&apply_l);
            }
            self.jmp(&done); // inalcanzable: todo camino entra por apply_l
            self.mark(&done);
        } else {
        // rax = a, rcx = b. Si un lado es lectura indexada
        // pareada, su forma manda por tag (r9/r8), no por rango:
        // la heuristica de rango confundiria el entero crudo
        // 9007199254740993 con bits f64. El resto delega.
        let a_idx =
            paired_tag_read(a, frame, aliases) || cap_tagged_var(a, frame);
        let b_idx =
            paired_tag_read(b, frame, aliases) || cap_tagged_var(b, frame);
        let (na, nb) = (
            num_kind_eff(&eff_ty(a, frame, aliases), aliases),
            num_kind_eff(&eff_ty(b, frame, aliases), aliases),
        );
        let numeric = (na == 1 || nb == 1) && na != 2 && nb != 2;
        if numeric {
            // Igualdad numerica del espec: con AMBAS formas
            // enteras manda la comparacion entera exacta (el
            // camino float perderia el bit bajo:
            // 9007199254740993 == 9007199254740992 es falso); con
            // alguna forma float rige la promocion a float.
            let fa = cmp_form(
                a,
                a_idx
                    || tagged_real(a, frame, aliases).is_some()
                    || (ctx.in_pred && is_pred_var(a)),
                frame,
                aliases,
            );
            let fb = cmp_form(
                b,
                b_idx
                    || tagged_real(b, frame, aliases).is_some()
                    || (ctx.in_pred && is_pred_var(b)),
                frame,
                aliases,
            );
            if matches!(fa, CmpForm::Int | CmpForm::Dyn)
                && matches!(fb, CmpForm::Int | CmpForm::Dyn)
            {
                let float_l = self.label();
                if matches!(fa, CmpForm::Dyn) {
                    self.b.extend(&[0x49, 0x83, 0xF9, 0x00]); // cmp r9, 0
                    self.jcc(5, &float_l); // jne: a float -> promocion
                }
                if matches!(fb, CmpForm::Dyn) {
                    self.b.extend(&[0x49, 0x83, 0xF8, 0x00]); // cmp r8, 0
                    self.jcc(5, &float_l); // jne: b float -> promocion
                }
                self.cmp_rax_rcx();
                self.setcc_al(if op == "<>" { 5 } else { 4 });
                self.movzx_rax_al();
                self.jmp(&done);
                self.mark(&float_l);
            }
        }
        if (a_idx || b_idx) && numeric {
            if a_idx {
                let int_l = self.label();
                let done_l = self.label();
                self.b.extend(&[0x49, 0x83, 0xF9, 0x00]); // cmp r9, 0
                self.jcc(4, &int_l); // je: forma entera (tag)
                self.b.extend(&[0x66, 0x48, 0x0F, 0x6E, 0xC0]); // movq xmm0, rax
                self.jmp(&done_l);
                self.mark(&int_l);
                self.b.extend(&[0xF2, 0x48, 0x0F, 0x2A, 0xC0]); // cvtsi2sd xmm0, rax
                self.mark(&done_l);
            } else {
                self.load_num_xmm0(a, frame, aliases);
            }
            if b_idx {
                let int_l = self.label();
                let done_l = self.label();
                self.b.extend(&[0x49, 0x83, 0xF8, 0x00]); // cmp r8, 0
                self.jcc(4, &int_l); // je: forma entera (tag)
                self.b.extend(&[0x66, 0x48, 0x0F, 0x6E, 0xC9]); // movq xmm1, rcx
                self.jmp(&done_l);
                self.mark(&int_l);
                self.b.extend(&[0xF2, 0x48, 0x0F, 0x2A, 0xC9]); // cvtsi2sd xmm1, rcx
                self.mark(&done_l);
            } else {
                self.load_num_xmm1(b, frame, aliases);
            }
            self.b.extend(&[0x66, 0x0F, 0x2F, 0xC1]); // ucomisd xmm0, xmm1
            let nan_l = self.label();
            self.jcc(10, &nan_l); // jp: NaN nunca igual
            self.setcc_al(if op == "<>" { 5 } else { 4 });
            self.movzx_rax_al();
            self.jmp(&done);
            self.mark(&nan_l);
            self.mov_rax_imm32(if op == "<>" { 1 } else { 0 });
        } else if matches!(&a.kind, Kind::Lit(Lit::None_))
            || matches!(&b.kind, Kind::Lit(Lit::None_))
        {
            // inalcanzable en runtime (el lado none siempre va
            // ausente); binop daria rc2 en compilacion (p. ej.
            // `z == none`), asi que no se delega
            self.jmp(&done);
        } else if numeric {
            self.emit_float_cmp(op, a, b, frame, aliases);
        } else if let Some((sa, sb)) =
            stripped_eq_shapes(a, b, frame, aliases)
        {
            self.emit_eq_shape(e, &sa, &sb, true)?;
        } else {
            self.binop(e, op, a, b, frame, ctx, aliases)?;
        }
        self.mark(&done);
        }
        Ok(())
    }

    /// Falla en runtime si un operando ausente (tag 2) entra en
    /// aritmetica u orden: mensajes del espec, rc 1. Al entrar:
    /// rax = payload a, rcx = payload b, r9 = tag a, r8 = tag b.
    /// Si pasa, los registros quedan intactos para el llamador.
    fn emit_absent_fail(
        &mut self,
        e: &Node,
        op: &str,
        a: &Node,
        b: &Node,
        ca: bool,
        cb: bool,
        frame: &Frame,
        aliases: &Aliases,
    ) {
        let ok_l = self.label();
        let fail_l = self.label();
        if ca {
            self.b.extend(&[0x49, 0x83, 0xF9, 0x02]); // cmp r9, 2
            self.jcc(4, &fail_l); // je: a ausente
        }
        if cb {
            self.b.extend(&[0x49, 0x83, 0xF8, 0x02]); // cmp r8, 2
            self.jcc(4, &fail_l); // je: b ausente
        }
        self.jmp(&ok_l);
        self.mark(&fail_l);
        self.b.push(0x50); // push rax (payload a)
        self.b.push(0x51); // push rcx (payload b)
        self.push_reg(Reg::R9); // tag a
        self.push_reg(Reg::R8); // tag b
        // pila: [rsp]=tb [rsp+8]=ta [rsp+16]=b [rsp+24]=a
        let arith = matches!(op, "+" | "-" | "*" | "/" | "%");
        let pre = if arith {
            format!("error: '{op}' needs numbers, got ")
        } else {
            "error: cannot compare ".to_string()
        };
        let prel = self.str_blob(pre.clone().into_bytes());
        self.mov_rsi_label(&prel);
        self.mov_edx(pre.len() as i32);
        self.mov_edi(2);
        self.mov_eax(1);
        self.syscall();
        self.b.extend(&[0x41, 0x55]); // push r13
        self.mov_edi(1);
        self.mov_eax(32); // dup(1)
        self.syscall();
        self.b.extend(&[0x49, 0x89, 0xC5]); // mov r13, rax
        self.mov_edi(2);
        self.b.extend(&[0xBE, 0x01, 0x00, 0x00, 0x00]); // mov esi, 1
        self.mov_eax(33); // dup2(2, 1)
        self.syscall();
        // pila: [rsp]=r13 [rsp+8]=tb [rsp+16]=ta [rsp+24]=b [rsp+32]=a
        self.emit_absent_operand(a, 32, 16, frame, aliases);
        let sep = if arith { " and " } else { " with " };
        let sepl = self.str_blob(sep.as_bytes().to_vec());
        self.mov_rsi_label(&sepl);
        self.mov_edx(sep.len() as i32);
        self.mov_edi(1);
        self.mov_eax(1);
        self.syscall();
        self.emit_absent_operand(b, 24, 8, frame, aliases);
        self.b.extend(&[0x4C, 0x89, 0xEF]); // mov rdi, r13
        self.b.extend(&[0xBE, 0x01, 0x00, 0x00, 0x00]); // mov esi, 1
        self.mov_eax(33); // dup2(r13, 1)
        self.syscall();
        self.b.extend(&[0x4C, 0x89, 0xEF]); // mov rdi, r13
        self.mov_eax(3); // close(r13)
        self.syscall();
        self.b.extend(&[0x41, 0x5D]); // pop r13
        let suf = format!(" (line {})\n", e.line);
        let sufl = self.str_blob(suf.clone().into_bytes());
        self.mov_rsi_label(&sufl);
        self.mov_edx(suf.len() as i32);
        self.mov_edi(2);
        self.mov_eax(1);
        self.syscall();
        self.mov_edi(1);
        self.mov_eax(60); // exit(1)
        self.syscall();
        self.b.push(0xCC); // int3 (inalcanzable)
        self.mark(&ok_l);
    }

    /// Escribe el nombre de tipo (espejo de `type_name` del
    /// espec) de un operando del fallo por ausencia: `none` si su
    /// tag ([rsp+tag_off]) es 2; si no, el nombre segun su tipo
    /// efectivo (la forma Real/Int la decide el tag).
    fn emit_absent_operand(
        &mut self,
        n: &Node,
        _payload_off: i32,
        tag_off: i32,
        frame: &Frame,
        aliases: &Aliases,
    ) {
        fn write_str(a: &mut Asm, txt: &str) {
            let l = a.str_blob(txt.as_bytes().to_vec());
            a.mov_rsi_label(&l);
            a.mov_edx(txt.len() as i32);
            a.mov_edi(1);
            a.mov_eax(1);
            a.syscall();
        }
        fn type_name_of_ty(t: &Ty, aliases: &Aliases) -> String {
            match resolve(t, aliases) {
                Ty::Base(b) => b.clone(),
                Ty::Range { .. } => "Int".to_string(),
                Ty::List(..) => "list".to_string(),
                Ty::Map(..) => "map".to_string(),
                Ty::Struct(_) => {
                    canonical_struct_name(t, aliases).unwrap_or_default()
                }
                Ty::Name(nm, ..) => nm.clone(),
                Ty::Where { base, .. } => type_name_of_ty(&base, aliases),
                Ty::None_ => "none".to_string(),
                Ty::Chan(..) => "chan".to_string(),
                _ => "?".to_string(),
            }
        }
        let none_l = self.label();
        let done_l = self.label();
        self.load_mem(Reg::Rcx, Reg::Rsp, tag_off); // tag
        self.b.extend(&[0x48, 0x83, 0xF9, 0x02]); // cmp rcx, 2
        self.jcc(4, &none_l); // je: ausente
        let eff = eff_ty(n, frame, aliases);
        if numeric_union_real(&eff, aliases) || is_real_ty(&eff, aliases) {
            let int_l = self.label();
            self.b.extend(&[0x48, 0x85, 0xC9]); // test rcx, rcx
            self.jcc(4, &int_l); // je: forma entera
            write_str(self, "Real");
            self.jmp(&done_l);
            self.mark(&int_l);
            write_str(self, "Int");
        } else {
            let base = presence_strip(&eff, aliases)
                .or_else(|| sentinel_strip(&eff, aliases))
                .unwrap_or(eff);
            let nm = type_name_of_ty(&base, aliases);
            write_str(self, &nm);
        }
        self.jmp(&done_l);
        self.mark(&none_l);
        write_str(self, "none");
        self.mark(&done_l);
    }

    /// Aritmetica/comparacion numerica con un operando pareado:
    /// los tags viajan en la pila (r9/r8 tras recoger) y mandan
    /// la decision de forma; sin puerta numerica se delega en
    /// binop tal cual (los mismos rc2 de hoy).
    fn emit_bin_tagged(
        &mut self,
        e: &Node,
        op: &str,
        a: &Node,
        b: &Node,
        frame: &Frame,
        ctx: &mut Ctx,
        aliases: &Aliases,
    ) -> Result<(), StaticError> {
        let (na, nb) = (
            num_kind_eff(&eff_ty(a, frame, aliases), aliases),
            num_kind_eff(&eff_ty(b, frame, aliases), aliases),
        );
        let numeric = (na == 1 || nb == 1) && na != 2 && nb != 2;
        self.emit_operands_with_tags(a, b, frame, ctx, aliases)?;
        self.pop_operands_with_tags();
        let ca = can_absent(a, frame, aliases);
        let cb = can_absent(b, frame, aliases);
        if ca || cb {
            self.emit_absent_fail(e, op, a, b, ca, cb, frame, aliases);
        }
        if !numeric {
            return self.binop(e, op, a, b, frame, ctx, aliases);
        }
        let ap = paired_tag_read(a, frame, aliases)
            || cap_tagged_var(a, frame)
            || tagged_real(a, frame, aliases).is_some()
            || (ctx.in_pred && is_pred_var(a));
        let bp = paired_tag_read(b, frame, aliases)
            || cap_tagged_var(b, frame)
            || tagged_real(b, frame, aliases).is_some()
            || (ctx.in_pred && is_pred_var(b));
        match op {
            "+" | "-" | "*" | "/" | "%" => {
                self.emit_float_arith(e, a, b, frame, op, ctx, aliases, ap, bp)
            }
            "<" | "<=" | ">" | ">=" => {
                self.emit_float_cmp_tagged(op, a, b, frame, aliases, ap, bp);
                Ok(())
            }
            _ => self.binop(e, op, a, b, frame, ctx, aliases),
        }
    }

    /// Orden con union Bool+escalar (T-0028): el espec ordena
    /// como Python (Bool cuenta como su payload 0/1); un `none`
    /// en runtime sale por el fallo de ausencia habitual.
    /// rax = a, rcx = b, tags en r9/r8 tras recoger operandos.
    fn emit_bool_mix_ord(
        &mut self,
        e: &Node,
        op: &str,
        a: &Node,
        b: &Node,
        frame: &Frame,
        ctx: &mut Ctx,
        aliases: &Aliases,
    ) -> Result<(), StaticError> {
        self.emit_operands_with_tags(a, b, frame, ctx, aliases)?;
        self.pop_operands_with_tags();
        let ca = can_absent(a, frame, aliases);
        let cb = can_absent(b, frame, aliases);
        if ca || cb {
            self.emit_absent_fail(e, op, a, b, ca, cb, frame, aliases);
        }
        // Normaliza: Bool/Int estatico -> tag 0 (entero); Real
        // estatico -> tag 1; Dyn conserva el suyo (1 = float,
        // 3/0 = entero a efectos de orden).
        let norm = |asm: &mut Asm, cls: BoolMixClass, reg9: bool| match cls {
            BoolMixClass::Bool | BoolMixClass::Int => {
                if reg9 {
                    asm.b.extend(&[0x45, 0x31, 0xC9]); // xor r9d, r9d
                } else {
                    asm.b.extend(&[0x45, 0x31, 0xC0]); // xor r8d, r8d
                }
            }
            BoolMixClass::Real => {
                if reg9 {
                    asm.b.extend(&[0x49, 0xC7, 0xC1, 0x01, 0x00, 0x00, 0x00]);
                } else {
                    asm.b.extend(&[0x49, 0xC7, 0xC0, 0x01, 0x00, 0x00, 0x00]);
                }
            }
            _ => {}
        };
        norm(self, bool_mix_class(a, frame, aliases), true);
        norm(self, bool_mix_class(b, frame, aliases), false);
        let fa = bool_mix_class(a, frame, aliases);
        let fb = bool_mix_class(b, frame, aliases);
        let form = |c: BoolMixClass| match c {
            BoolMixClass::Real => 1u8, // float
            BoolMixClass::Dyn => 2u8,  // por tag
            _ => 0u8,                  // entero (Bool/Int)
        };
        let (ka, kb) = (form(fa), form(fb));
        let done_l = self.label();
        let int_l = self.label();
        let ff_l = self.label();
        let if_l = self.label();
        let fi_l = self.label();
        match (ka, kb) {
            (0, 0) => self.jmp(&int_l),
            (1, 1) => self.jmp(&ff_l),
            (0, 1) => self.jmp(&if_l),
            (1, 0) => self.jmp(&fi_l),
            (2, 0) => {
                self.b.extend(&[0x49, 0x83, 0xF9, 0x01]); // cmp r9, 1
                self.jcc(4, &fi_l); // je: a float
                self.jmp(&int_l);
            }
            (0, 2) => {
                self.b.extend(&[0x49, 0x83, 0xF8, 0x01]); // cmp r8, 1
                self.jcc(4, &if_l); // je: b float
                self.jmp(&int_l);
            }
            (2, 1) => {
                self.b.extend(&[0x49, 0x83, 0xF9, 0x01]); // cmp r9, 1
                self.jcc(4, &ff_l); // je: a float
                self.jmp(&if_l);
            }
            (1, 2) => {
                self.b.extend(&[0x49, 0x83, 0xF8, 0x01]); // cmp r8, 1
                self.jcc(4, &ff_l); // je: b float
                self.jmp(&fi_l);
            }
            _ => {
                // (Dyn, Dyn)
                let a_int = self.label();
                self.b.extend(&[0x49, 0x83, 0xF9, 0x01]); // cmp r9, 1
                self.jcc(5, &a_int); // jne: a no float
                self.b.extend(&[0x49, 0x83, 0xF8, 0x01]); // cmp r8, 1
                self.jcc(4, &ff_l); // je: ambos float
                self.jmp(&fi_l);
                self.mark(&a_int);
                self.b.extend(&[0x49, 0x83, 0xF8, 0x01]); // cmp r8, 1
                self.jcc(4, &if_l); // je: b float
                self.jmp(&int_l);
            }
        }
        self.mark(&int_l);
        self.cmp_rax_rcx();
        let cc = match op {
            "<" => 12,
            "<=" => 14,
            ">" => 15,
            _ => 13,
        };
        self.setcc_al(cc);
        self.movzx_rax_al();
        self.jmp(&done_l);
        self.mark(&ff_l);
        self.b.extend(&[0x66, 0x48, 0x0F, 0x6E, 0xC0]); // movq xmm0, rax
        self.b.extend(&[0x66, 0x48, 0x0F, 0x6E, 0xC9]); // movq xmm1, rcx
        self.b.extend(&[0x66, 0x48, 0x0F, 0x2F, 0xC1]); // ucomisd xmm0, xmm1
        let nan_l = self.label();
        self.jcc(10, &nan_l); // jp: NaN no ordena (falso en el espec)
        let cc = match op {
            "<" => 2,
            "<=" => 6,
            ">" => 7,
            _ => 3,
        };
        self.setcc_al(cc);
        self.movzx_rax_al();
        self.jmp(&done_l);
        self.mark(&nan_l);
        self.mov_rax_imm32(0);
        self.jmp(&done_l);
        self.mark(&if_l); // a entero, b float
        self.emit_exact_mixed(op, false, &done_l);
        self.mark(&fi_l); // a float, b entero
        self.emit_exact_mixed(op, true, &done_l);
        self.mark(&done_l);
        Ok(())
    }

    /// Comparacion de formas mixtas escalar+puntero (T-0028):
    /// clasifica los payloads por rango (la misma
    /// discriminacion de la impresora mixta); clases distintas
    /// nunca iguales; misma clase, comparacion con las formas
    /// de esa clase. rax = a, rcx = b a la entrada y en las
    /// subcomparaciones; la pila queda balanceada en todo
    /// camino. Un lado pelon tiene clase fija: no se clasifica.
    fn emit_eq_mix(
        &mut self,
        e: &Node,
        sa: &EqShape,
        sb: &EqShape,
        top: bool,
    ) -> Result<(), StaticError> {
        let (sa_sc, sa_pt) = mix_parts(sa);
        let (sb_sc, sb_pt) = mix_parts(sb);
        let admit = |pt: &Option<EqShape>| {
            matches!(pt, Some(EqShape::Struct(..)))
        };
        let done_l = self.label();
        let a_sc = self.label();
        let a_pt = self.label();
        let b_sc_a = self.label(); // a escalar, b escalar
        let b_pt_a = self.label(); // a escalar, b puntero
        let b_sc_b = self.label(); // a puntero, b escalar
        let b_pt_b = self.label(); // a puntero, b puntero
        let both_sc = self.label();
        let both_pt = self.label();
        self.push_reg(Reg::Rcx); // b: [rsp]=b (rcx es scratch al clasificar)
        if sa_sc.is_some() && sa_pt.is_some() {
            emit_ptr_class_jump(self, &a_pt, &a_sc, admit(&sa_pt));
        } else if sa_sc.is_some() {
            self.jmp(&a_sc);
        } else {
            self.jmp(&a_pt);
        }
        self.mark(&a_sc);
        self.push_rax(); // a: [rsp]=a, [rsp+8]=b
        self.load_mem(Reg::Rax, Reg::Rsp, 8); // b
        if sb_sc.is_some() && sb_pt.is_some() {
            emit_ptr_class_jump(self, &b_pt_a, &b_sc_a, admit(&sb_pt));
        } else if sb_sc.is_some() {
            self.jmp(&b_sc_a);
        } else {
            self.jmp(&b_pt_a);
        }
        self.mark(&b_sc_a);
        self.load_mem(Reg::Rax, Reg::Rsp, 0); // a
        self.load_mem(Reg::Rcx, Reg::Rsp, 8); // b
        self.b.extend(&[0x48, 0x83, 0xC4, 0x10]); // add rsp, 16
        self.jmp(&both_sc);
        self.mark(&b_pt_a);
        self.b.extend(&[0x48, 0x83, 0xC4, 0x10]);
        self.mov_rax_imm32(0);
        self.jmp(&done_l);
        self.mark(&a_pt);
        self.push_rax();
        self.load_mem(Reg::Rax, Reg::Rsp, 8);
        if sb_sc.is_some() && sb_pt.is_some() {
            emit_ptr_class_jump(self, &b_pt_b, &b_sc_b, admit(&sb_pt));
        } else if sb_sc.is_some() {
            self.jmp(&b_sc_b);
        } else {
            self.jmp(&b_pt_b);
        }
        self.mark(&b_pt_b);
        self.load_mem(Reg::Rax, Reg::Rsp, 0);
        self.load_mem(Reg::Rcx, Reg::Rsp, 8);
        self.b.extend(&[0x48, 0x83, 0xC4, 0x10]);
        self.jmp(&both_pt);
        self.mark(&b_sc_b);
        self.b.extend(&[0x48, 0x83, 0xC4, 0x10]);
        self.mov_rax_imm32(0);
        self.jmp(&done_l);
        self.mark(&both_sc);
        match (&sa_sc, &sb_sc) {
            (Some(x), Some(y)) => {
                let (x, y) = (x.clone(), y.clone());
                self.emit_eq_shape(e, &x, &y, top)?;
            }
            _ => {
                // inalcanzable por el enrutado de clases
                self.mov_rax_imm32(0);
            }
        }
        self.jmp(&done_l);
        self.mark(&both_pt);
        match (&sa_pt, &sb_pt) {
            (Some(x), Some(y)) => {
                let (x, y) = (x.clone(), y.clone());
                self.emit_eq_shape(e, &x, &y, top)?;
            }
            _ => {
                self.mov_rax_imm32(0);
            }
        }
        self.mark(&done_l);
        Ok(())
    }

    /// Registra (si falta) el helper de igualdad del ctor.
    fn register_struct_eq(
        &mut self,
        name: String,
        fields: Vec<(String, Ty)>,
    ) {
        if !self.struct_eqs.iter().any(|(n, _)| *n == name) {
            self.struct_eqs.push((name, fields));
        }
    }

    /// T-0028 etapa D1: ¿ambos tipos admiten la igualdad
    /// dinamica por clase de payload (`q_dyn_eq`)? Registra los
    /// helpers de los structs recorridos.
    fn dyn_eq_ok(
        &mut self,
        ta: &Ty,
        tb: &Ty,
        aliases: &Aliases,
    ) -> bool {
        dyn_eq_ty_ok(self, ta, false, true, aliases, 0)
            && dyn_eq_ty_ok(self, tb, false, true, aliases, 0)
    }

    /// Igualdad dinamica: rax = a, rcx = b -> rax = 1/0 con la
    /// semántica de contenedor (Python) en cada nivel; la
    /// puerta `dyn_eq_ok` garantiza que en la raiz no hay hoja
    /// `Bool`/`Real` pelona que exija la regla estricta.
    fn emit_eq_dyn(&mut self) {
        self.mov_rr(Reg::Rdi, Reg::Rax);
        self.mov_rr(Reg::Rsi, Reg::Rcx);
        self.call("q_dyn_eq");
    }

    fn emit_eq_values(
        &mut self,
        e: &Node,
        a: &Node,
        b: &Node,
        frame: &Frame,
        aliases: &Aliases,
    ) -> Result<(), StaticError> {
        let sa = eq_shape_var(a, frame, aliases);
        let sb = eq_shape_var(b, frame, aliases);
        // Misma variable agregada en ambos lados: mismo objeto,
        // iguales para el espec (identidad de objetos) aun con
        // NaN dentro o sin forma estatica (T-0028). Solo
        // agregados: un escalar Real NaN contra si mismo es
        // falso en el espec (`_eq` numerico, sin atajo).
        if matches!((&a.kind, &b.kind), (Kind::Var(x), Kind::Var(y)) if x == y)
            && a.slot.get() != -1
            && a.slot.get() == b.slot.get()
        {
            let agg = |t: &Ty| match resolve(t, aliases) {
                Ty::List(..) | Ty::Map(..) | Ty::Struct(..) => true,
                Ty::Union(..) => union_members(t, aliases, false)
                    .iter()
                    .all(|m| {
                        matches!(
                            resolve(m, aliases),
                            Ty::List(..) | Ty::Map(..) | Ty::Struct(..)
                        )
                    }),
                _ => false,
            };
            if agg(&a.ty()) {
                self.mov_rax_imm32(1);
                return Ok(());
            }
        }
        // T-0028 (PN8, alcance literal): con alguna forma `Dyn`
        // en juego, dos literales lista/mapa comparan por
        // posicion con las formas estaticas de cada elemento
        // (como las impresoras por literal) cuando la forma de
        // cada hoja es cerrable. En el resto, la igualdad
        // dinamica por clase de payload (etapa D1: palabra de
        // clase + formas de mapa) si el tipo lo admite; sin eso,
        // el rc 2 honesto de emit_eq_shape.
        if shape_contains_dyn(&sa) || shape_contains_dyn(&sb) {
            let both_lits = matches!(
                (&a.kind, &b.kind),
                (Kind::List { .. }, Kind::List { .. })
                    | (Kind::Map { .. }, Kind::Map { .. })
            );
            if both_lits && lit_eq_closable(a, b, frame, aliases) {
                return self.emit_lit_eq(e, a, b, frame, aliases);
            }
            let (ta, tb) = (
                eff_ty(a, frame, aliases),
                eff_ty(b, frame, aliases),
            );
            if self.dyn_eq_ok(&ta, &tb, aliases) {
                self.emit_eq_dyn();
                return Ok(());
            }
        }
        self.emit_eq_shape(e, &sa, &sb, true)
    }

    /// T-0028 (PN8, alcance literal): compara dos valores ya
    /// evaluados (rax = a, rcx = b -> rax = 1/0) cuando AMBOS
    /// nodos son literales lista/mapa. Recurre por posicion:
    /// en cada hoja decide `emit_eq_shape` con las formas de los
    /// subnodos (disjuntas => nunca iguales, alli mismo); los
    /// tags de presencia salen de la lista/mapa padre como en
    /// los brazos List/Map de `emit_eq_shape`. Sin forma
    /// cerrable en alguna hoja (elemento dinamico, mapa pareado,
    /// claves no constantes o duplicadas): rc 2 honesto.
    /// Pila balanceada en todos los caminos.
    fn emit_lit_eq(
        &mut self,
        e: &Node,
        a: &Node,
        b: &Node,
        frame: &Frame,
        aliases: &Aliases,
    ) -> Result<(), StaticError> {
        match (&a.kind, &b.kind) {
            (Kind::List { elems: ea }, Kind::List { elems: eb }) => {
                if ea.len() != eb.len() {
                    // los operandos ya se evaluaron (efectos) y el
                    // largo del literal es el largo en runtime
                    self.mov_rax_imm32(0);
                    return Ok(());
                }
                let pa = list_paired(&a.ty(), aliases);
                let pb = list_paired(&b.ty(), aliases);
                let false_l = self.label();
                let end_l = self.label();
                self.push_rax(); // a
                self.push_reg(Reg::Rcx); // b: [rsp]=b, [rsp+8]=a
                for i in 0..ea.len() {
                    let (x, y) = (&ea[i], &eb[i]);
                    let offa = (if pa { 8 + 16 * i } else { 8 + 8 * i }) as i32;
                    let offb = (if pb { 8 + 16 * i } else { 8 + 8 * i }) as i32;
                    let sa = eq_shape_var(x, frame, aliases);
                    let sb = eq_shape_var(y, frame, aliases);
                    if matches!(sa, EqShape::Pres(_)) {
                        if pa {
                            self.load_mem(Reg::R10, Reg::Rsp, 8);
                            self.load_mem(Reg::R8, Reg::R10, offa + 8);
                        } else {
                            self.b.extend(&[0x45, 0x31, 0xC0]); // xor r8d, r8d
                        }
                    }
                    if matches!(sb, EqShape::Pres(_)) {
                        if pb {
                            self.load_mem(Reg::R10, Reg::Rsp, 0);
                            self.load_mem(Reg::R9, Reg::R10, offb + 8);
                        } else {
                            self.b.extend(&[0x45, 0x31, 0xC9]); // xor r9d, r9d
                        }
                    }
                    self.load_mem(Reg::Rax, Reg::Rsp, 8);
                    self.load_mem(Reg::Rax, Reg::Rax, offa);
                    self.load_mem(Reg::Rcx, Reg::Rsp, 0);
                    self.load_mem(Reg::Rcx, Reg::Rcx, offb);
                    self.emit_lit_eq(e, x, y, frame, aliases)?;
                    self.test_rax();
                    self.jcc(4, &false_l); // je: elemento distinto
                }
                self.pop_rcx(); // b
                self.pop_rax(); // a
                self.mov_rax_imm32(1);
                self.jmp(&end_l);
                self.mark(&false_l);
                self.pop_rcx();
                self.pop_rax();
                self.mov_rax_imm32(0);
                self.mark(&end_l);
                Ok(())
            }
            (Kind::Map { pairs: pa }, Kind::Map { pairs: pb }) => {
                // Claves constantes, sin duplicados por lado y
                // mismo conjunto: el emparejado posicional por
                // clave es exacto (el constructor deduplica por
                // clave via q_mapset). Pareados: rc 2 honesto.
                let bail = || {
                    unsupported(
                        e,
                        "equality of values without a static shape is not compiled yet",
                    )
                };
                // etapa D1: si el tipo admite la igualdad por
                // clase, los bail de esta brazo caen a q_dyn_eq
                let dyn_ok = self.dyn_eq_ok(
                    &eff_ty(a, frame, aliases),
                    &eff_ty(b, frame, aliases),
                    aliases,
                );
                let key_fmts = |pairs: &Vec<(Node, Node)>| {
                    let mut seen = std::collections::HashSet::new();
                    let mut out: Vec<String> = Vec::new();
                    for (k, _) in pairs {
                        match const_eval(k).map(|v| v.fmt()) {
                            Some(f) if seen.insert(f.clone()) => out.push(f),
                            _ => return None,
                        }
                    }
                    Some(out)
                };
                let (fa, fb) = match (key_fmts(pa), key_fmts(pb)) {
                    (Some(fa), Some(fb)) => (fa, fb),
                    _ => {
                        if dyn_ok {
                            self.emit_eq_dyn();
                            return Ok(());
                        }
                        return Err(bail());
                    }
                };
                let kt_a = match resolve(&a.ty(), aliases) {
                    Ty::Map(k, ..) => (*k).clone(),
                    _ => {
                        if dyn_ok {
                            self.emit_eq_dyn();
                            return Ok(());
                        }
                        return Err(bail());
                    }
                };
                let kt_b = match resolve(&b.ty(), aliases) {
                    Ty::Map(k, ..) => (*k).clone(),
                    _ => {
                        if dyn_ok {
                            self.emit_eq_dyn();
                            return Ok(());
                        }
                        return Err(bail());
                    }
                };
                if map_paired(&a.ty(), aliases)
                    || map_key_paired(&kt_a, aliases)
                    || map_paired(&b.ty(), aliases)
                    || map_key_paired(&kt_b, aliases)
                {
                    if dyn_ok {
                        self.emit_eq_dyn();
                        return Ok(());
                    }
                    return Err(bail());
                }
                if pa.len() != pb.len()
                    || fa.iter().any(|f| !fb.contains(f))
                {
                    // sin duplicados: largo/conjunto distintos de
                    // claves constantes => mapas distintos (los
                    // operandos ya se evaluaron)
                    self.mov_rax_imm32(0);
                    return Ok(());
                }
                // permutacion: indice j en b de la clave i de a
                let perm: Vec<usize> = fa
                    .iter()
                    .map(|f| fb.iter().position(|g| g == f).unwrap())
                    .collect();
                // Sin resolve_map: el literal recien construido ya
                // viaja como cabeza vigente en rax/rcx (y el scratch
                // de resolve(Rcx) es rax: lo destruiria).
                let false_l = self.label();
                let end_l = self.label();
                self.load_mem(Reg::R10, Reg::Rax, 16); // n a
                self.load_mem(Reg::R11, Reg::Rcx, 16); // n b
                self.cmp_rr(Reg::R10, Reg::R11);
                self.jcc(5, &false_l); // jne: largos distintos
                self.push_rax(); // a
                self.push_reg(Reg::Rcx); // b: [rsp]=b, [rsp+8]=a
                for (i, (ka, va)) in pa.iter().enumerate() {
                    let _ = ka;
                    let (_, vb) = &pb[perm[i]];
                    let offa = (32 + 16 * i) as i32; // entrada+valor
                    let offb = (32 + 16 * perm[i]) as i32;
                    let sa = eq_shape_var(va, frame, aliases);
                    let sb = eq_shape_var(vb, frame, aliases);
                    if matches!(sa, EqShape::Pres(_)) {
                        // mapa plano: sin vtag (centinela en la
                        // comparacion Pres, como en el brazo Map)
                        self.b.extend(&[0x45, 0x31, 0xC0]); // xor r8d, r8d
                    }
                    if matches!(sb, EqShape::Pres(_)) {
                        self.b.extend(&[0x45, 0x31, 0xC9]); // xor r9d, r9d
                    }
                    self.load_mem(Reg::Rax, Reg::Rsp, 8);
                    self.load_mem(Reg::Rax, Reg::Rax, offa);
                    self.load_mem(Reg::Rcx, Reg::Rsp, 0);
                    self.load_mem(Reg::Rcx, Reg::Rcx, offb);
                    self.emit_lit_eq(e, va, vb, frame, aliases)?;
                    self.test_rax();
                    self.jcc(4, &false_l); // je: valor distinto
                }
                self.pop_rcx(); // b
                self.pop_rax(); // a
                self.mov_rax_imm32(1);
                self.jmp(&end_l);
                self.mark(&false_l);
                self.pop_rcx();
                self.pop_rax();
                self.mov_rax_imm32(0);
                self.mark(&end_l);
                Ok(())
            }
            _ => {
                let sa = eq_shape_var(a, frame, aliases);
                let sb = eq_shape_var(b, frame, aliases);
                if matches!(sa, EqShape::Dyn) || matches!(sb, EqShape::Dyn) {
                    // hoja dinamica dentro de contenedores: la
                    // igualdad por clase decide (etapa D1)
                    let (ta, tb) = (
                        eff_ty(a, frame, aliases),
                        eff_ty(b, frame, aliases),
                    );
                    if self.dyn_eq_ok(&ta, &tb, aliases) {
                        self.emit_eq_dyn();
                        return Ok(());
                    }
                    return Err(unsupported(
                        e,
                        "equality of values without a static shape is not compiled yet",
                    ));
                }
                self.emit_eq_shape(e, &sa, &sb, false)
            }
        }
    }

    /// Emite la comparacion de dos valores cuyas formas son sa y sb
    /// (rax = a, rcx = b -> rax = 1/0). Los operandos en recorrido
    /// viven en la pila (slots [b][a] en structs, [i][b][a] en
    /// listas) y cada nivel los retira en todos los caminos.
    fn emit_eq_shape(
        &mut self,
        e: &Node,
        sa: &EqShape,
        sb: &EqShape,
        top: bool,
    ) -> Result<(), StaticError> {
        if matches!(sa, EqShape::Dyn) || matches!(sb, EqShape::Dyn) {
            // Sin forma estatica en un lado no hay comparacion
            // honesta posible (sin tag en el valor): rc 2.
            return Err(unsupported(
                e,
                "equality of values without a static shape is not compiled yet",
            ));
        }
        // Presencia en contenedor: r8 = tag del lado de sa, r9 =
        // del de sb (2 = ausente), cargados por el brazo
        // contenedor (o el setter/get de claves). Ausente contra
        // ausente: iguales; contra presente: distintos; ambos
        // presentes: comparan las formas base.
        if matches!(sa, EqShape::Pres(_)) || matches!(sb, EqShape::Pres(_)) {
            let pa = matches!(sa, EqShape::Pres(_));
            let pb = matches!(sb, EqShape::Pres(_));
            let (ia, ib) = (pres_unwrap(sa), pres_unwrap(sb));
            // Base puntero en contenedor sin parear (centinela):
            // el payload 0 ES la ausencia (sin tag que la diga)
            let ptr_a = matches!(
                ia,
                EqShape::Text
                    | EqShape::Bytes
                    | EqShape::Atom
                    | EqShape::List(..)
                    | EqShape::Map(..)
                    | EqShape::Struct(..)
            );
            let ptr_b = matches!(
                ib,
                EqShape::Text
                    | EqShape::Bytes
                    | EqShape::Atom
                    | EqShape::List(..)
                    | EqShape::Map(..)
                    | EqShape::Struct(..)
            );
            let done_l = self.label();
            let rec_l = self.label();
            let a_abs_l = self.label();
            let b_abs_l = self.label();
            if pa {
                self.b.extend(&[0x49, 0x83, 0xF8, 0x02]); // cmp r8, 2
                self.jcc(4, &a_abs_l); // je: a ausente
            }
            if ptr_a {
                self.b.extend(&[0x48, 0x85, 0xC0]); // test rax, rax
                self.jcc(4, &a_abs_l); // je: a ausente (centinela)
            }
            if pb {
                self.b.extend(&[0x49, 0x83, 0xF9, 0x02]); // cmp r9, 2
                self.jcc(4, &b_abs_l); // je: b ausente
            }
            if ptr_b {
                self.b.extend(&[0x48, 0x85, 0xC9]); // test rcx, rcx
                self.jcc(4, &b_abs_l); // je: b ausente (centinela)
            }
            self.jmp(&rec_l);
            self.mark(&a_abs_l);
            // a ausente: igual solo si b tambien lo esta
            let both_l = self.label();
            if pb {
                self.b.extend(&[0x49, 0x83, 0xF9, 0x02]); // cmp r9, 2
                self.jcc(4, &both_l); // je: ambos ausentes
            }
            if ptr_b {
                self.b.extend(&[0x48, 0x85, 0xC9]); // test rcx, rcx
                self.jcc(4, &both_l); // je: ambos ausentes
            }
            self.mov_rax_imm32(0);
            self.jmp(&done_l);
            self.mark(&both_l);
            self.mov_rax_imm32(1);
            self.jmp(&done_l);
            self.mark(&b_abs_l);
            self.mov_rax_imm32(0);
            self.jmp(&done_l);
            self.mark(&rec_l);
            self.emit_eq_shape(e, ia, ib, top)?;
            self.mark(&done_l);
            return Ok(());
        }
        if matches!(sa, EqShape::Mix(..)) || matches!(sb, EqShape::Mix(..)) {
            return self.emit_eq_mix(e, sa, sb, top);
        }
        if top
            && matches!(
                (sa, sb),
                (EqShape::Int, EqShape::Bool)
                    | (EqShape::Bool, EqShape::Int)
                    | (EqShape::Real, EqShape::Bool)
                    | (EqShape::Bool, EqShape::Real)
            )
        {
            // _eq del espec en la raiz: Bool contra un no-Bool
            // nunca es igual (dentro de contenedores manda el
            // == de Python, donde True == 1)
            self.mov_rax_imm32(0);
            return Ok(());
        }
        if sa != sb && merge_numeric_shapes(sa, sb).is_none() {
            // Formas incompatibles: nunca iguales (como _eq del
            // espec). Las compatibles en Int~Real se comparan por
            // pares, cada lado con su layout (plano o pareado).
            self.mov_rax_imm32(0);
            return Ok(());
        }
        match (sa, sb) {
            // Never no tiene valores: la rama es inalcanzable (el
            // bucle de la lista vacia ni siquiera entra).
            (EqShape::Never, EqShape::Never) => {
                self.mov_rax_imm32(1);
            }
            (EqShape::Int, EqShape::Int)
            | (EqShape::Bool, EqShape::Bool)
            | (EqShape::Int, EqShape::Bool)
            | (EqShape::Bool, EqShape::Int)
            | (EqShape::Atom, EqShape::Atom)
            | (EqShape::None, EqShape::None) => {
                self.cmp_rax_rcx();
                self.setcc_al(4); // sete
                self.movzx_rax_al();
            }
            (EqShape::Real, EqShape::Real)
            | (EqShape::Real, EqShape::Int)
            | (EqShape::Int, EqShape::Real)
            | (EqShape::Real, EqShape::Bool)
            | (EqShape::Bool, EqShape::Real) => {
                // Igualdad numerica: en cada lado, la forma entera
                // cruda se convierte y los bits f64 van tal cual;
                // NaN nunca es igual (como el espec).
                let false_l = self.label();
                let done_l = self.label();
                let same_l = self.label();
                // Atajo de identidad (como el atajo de
                // PyObject_RichCompareBool del espec): bits
                // identicos son iguales incluso con NaN
                self.cmp_rax_rcx();
                self.jcc(4, &same_l); // je: mismos bits
                let ai = self.label();
                self.jcc_intform(0, &ai);
                self.b.extend(&[0x66, 0x48, 0x0F, 0x6E, 0xC0]); // movq xmm0, rax
                let ad = self.label();
                self.jmp(&ad);
                self.mark(&ai);
                self.b.extend(&[0xF2, 0x48, 0x0F, 0x2A, 0xC0]); // cvtsi2sd xmm0, rax
                self.mark(&ad);
                let bi = self.label();
                self.jcc_intform(1, &bi);
                self.b.extend(&[0x66, 0x48, 0x0F, 0x6E, 0xC9]); // movq xmm1, rcx
                let bd = self.label();
                self.jmp(&bd);
                self.mark(&bi);
                self.b.extend(&[0xF2, 0x48, 0x0F, 0x2A, 0xC9]); // cvtsi2sd xmm1, rcx
                self.mark(&bd);
                self.b.extend(&[0x66, 0x0F, 0x2F, 0xC1]); // ucomisd xmm0, xmm1
                self.jcc(10, &false_l); // jp: NaN
                self.setcc_al(4); // sete
                self.movzx_rax_al();
                self.jmp(&done_l);
                self.mark(&false_l);
                self.mov_rax_imm32(0);
                self.jmp(&done_l);
                self.mark(&same_l);
                self.mov_rax_imm32(1);
                self.mark(&done_l);
            }
            (EqShape::Text, EqShape::Text)
            | (EqShape::Bytes, EqShape::Bytes) => {
                self.mov_rdi_rax();
                self.b.extend(&[0x48, 0x89, 0xCE]); // mov rsi, rcx
                self.call("r_eq_bytes");
            }
            (EqShape::Struct(_, fa), EqShape::Struct(_, fb)) => {
                if fa.len() != fb.len() {
                    // aridades distintas: nunca iguales
                    self.mov_rax_imm32(0);
                    return Ok(());
                }
                let false_l = self.label();
                let end_l = self.label();
                self.push_rax(); // a
                self.push_reg(Reg::Rcx); // b: [rsp]=b, [rsp+8]=a
                // T-0030: la identidad nominal la decide la
                // palabra 0 en runtime, no el flujo estatico;
                // distinto constructor => nunca iguales aunque
                // los campos coincidan
                self.load_mem(Reg::Rax, Reg::Rsp, 8);
                self.load_mem(Reg::Rax, Reg::Rax, 0);
                self.load_mem(Reg::Rcx, Reg::Rsp, 0);
                self.load_mem(Reg::Rcx, Reg::Rcx, 0);
                self.cmp_rr(Reg::Rax, Reg::Rcx);
                self.jcc(5, &false_l); // jne: otro constructor
                let mut offa: i32 = 8;
                let mut offb: i32 = 8;
                for ((_, fsa, pa), (_, fsb, pb)) in
                    fa.iter().zip(fb.iter())
                {
                    let (oa, ob) = (offa, offb);
                    offa += if *pa { 16 } else { 8 };
                    offb += if *pb { 16 } else { 8 };
                    if matches!(fsa, EqShape::Pres(_))
                        || matches!(fsb, EqShape::Pres(_))
                    {
                        // presencia: r8/r9 = tags de campo (ausente
                        // si el campo no va pareado); la comparacion
                        // la resuelve el brazo Pres de emit_eq_shape
                        if *pa {
                            self.load_mem(Reg::Rax, Reg::Rsp, 8);
                            self.load_mem(Reg::R8, Reg::Rax, oa + 8);
                        } else {
                            self.b.extend(&[0x45, 0x31, 0xC0]); // xor r8d, r8d
                        }
                        if *pb {
                            self.load_mem(Reg::Rax, Reg::Rsp, 0);
                            self.load_mem(Reg::R9, Reg::Rax, ob + 8);
                        } else {
                            self.b.extend(&[0x45, 0x31, 0xC9]); // xor r9d, r9d
                        }
                        self.load_mem(Reg::Rax, Reg::Rsp, 8);
                        self.load_mem(Reg::Rax, Reg::Rax, oa);
                        self.load_mem(Reg::Rcx, Reg::Rsp, 0);
                        self.load_mem(Reg::Rcx, Reg::Rcx, ob);
                        self.emit_eq_shape(e, fsa, fsb, false)?;
                    } else if *pa && *pb {
                        // tags primero: r8 = tag a, r9 = tag b; la
                        // conversion numerica va por tag, no por rango
                        self.load_mem(Reg::Rax, Reg::Rsp, 8);
                        self.load_mem(Reg::R8, Reg::Rax, oa + 8);
                        self.load_mem(Reg::Rax, Reg::Rsp, 0);
                        self.load_mem(Reg::R9, Reg::Rax, ob + 8);
                        self.load_mem(Reg::Rax, Reg::Rsp, 8);
                        self.load_mem(Reg::Rax, Reg::Rax, oa);
                        self.load_mem(Reg::Rcx, Reg::Rsp, 0);
                        self.load_mem(Reg::Rcx, Reg::Rcx, ob);
                        let ia = self.label();
                        let da = self.label();
                        self.b.extend(&[0x49, 0x83, 0xF8, 0x00]); // cmp r8, 0
                        self.jcc(4, &ia); // je: forma entera
                        self.b.extend(&[0x66, 0x48, 0x0F, 0x6E, 0xC0]); // movq xmm0, rax
                        self.jmp(&da);
                        self.mark(&ia);
                        self.b.extend(&[0xF2, 0x48, 0x0F, 0x2A, 0xC0]); // cvtsi2sd xmm0, rax
                        self.mark(&da);
                        let ib = self.label();
                        let db = self.label();
                        self.b.extend(&[0x49, 0x83, 0xF9, 0x00]); // cmp r9, 0
                        self.jcc(4, &ib); // je: forma entera
                        self.b.extend(&[0x66, 0x48, 0x0F, 0x6E, 0xC9]); // movq xmm1, rcx
                        self.jmp(&db);
                        self.mark(&ib);
                        self.b.extend(&[0xF2, 0x48, 0x0F, 0x2A, 0xC9]); // cvtsi2sd xmm1, rcx
                        self.mark(&db);
                        self.b.extend(&[0x66, 0x0F, 0x2F, 0xC1]); // ucomisd xmm0, xmm1
                        self.jcc(10, &false_l); // jp: NaN no es igual
                        self.setcc_al(4); // sete
                        self.movzx_rax_al();
                    } else {
                        self.load_mem(Reg::Rax, Reg::Rsp, 8);
                        self.load_mem(Reg::Rax, Reg::Rax, oa);
                        self.load_mem(Reg::Rcx, Reg::Rsp, 0);
                        self.load_mem(Reg::Rcx, Reg::Rcx, ob);
                        self.emit_eq_shape(e, fsa, fsb, false)?;
                    }
                    self.test_rax();
                    self.jcc(4, &false_l); // je: campo distinto
                }
                self.pop_rcx(); // b
                self.pop_rax(); // a
                self.mov_rax_imm32(1);
                self.jmp(&end_l);
                self.mark(&false_l);
                self.pop_rcx();
                self.pop_rax();
                self.mov_rax_imm32(0);
                self.mark(&end_l);
            }
            (EqShape::List(ea, pa), EqShape::List(eb, pb)) => {
                // cada lado con su paso: pareada [Real] exacta con
                // paso 16 y payload en +8; plana con paso 8
                let (ea, eb) = (ea.as_ref(), eb.as_ref());
                let (pa, pb) = (*pa, *pb);
                let false_l = self.label();
                let true_l = self.label();
                let end_l = self.label();
                let loop_l = self.label();
                self.push_rax(); // a
                self.push_reg(Reg::Rcx); // b
                self.mov_rax_imm32(0);
                self.push_rax(); // i: [rsp]=i, [rsp+8]=b, [rsp+16]=a
                self.load_mem(Reg::Rax, Reg::Rsp, 16);
                self.load_mem(Reg::Rax, Reg::Rax, 0); // len a
                self.load_mem(Reg::Rcx, Reg::Rsp, 8);
                self.load_mem(Reg::Rcx, Reg::Rcx, 0); // len b
                self.cmp_rr(Reg::Rax, Reg::Rcx);
                self.jcc(5, &false_l); // jne: longitudes distintas
                self.mark(&loop_l);
                self.load_mem(Reg::Rax, Reg::Rsp, 0); // i
                self.load_mem(Reg::Rcx, Reg::Rsp, 16);
                self.load_mem(Reg::Rcx, Reg::Rcx, 0); // len a
                self.cmp_rr(Reg::Rax, Reg::Rcx);
                self.jcc(3, &true_l); // jae: i >= len
                self.load_mem(Reg::Rax, Reg::Rsp, 16);
                self.load_mem(Reg::Rdx, Reg::Rsp, 0);
                if pa {
                    self.b.extend(&[0x48, 0xC1, 0xE2, 0x04]); // shl rdx, 4
                } else {
                    self.add_ri32(Reg::Rdx, 1);
                    self.b.extend(&[0x48, 0xC1, 0xE2, 0x03]); // shl rdx, 3
                }
                self.add_rr(Reg::Rax, Reg::Rdx);
                if matches!(ea, EqShape::Pres(_)) {
                    if pa {
                        self.load_mem(Reg::R8, Reg::Rax, 0);
                    } else {
                        self.b.extend(&[0x45, 0x31, 0xC0]); // xor r8d, r8d
                    }
                }
                self.load_mem(Reg::Rax, Reg::Rax, if pa { 8 } else { 0 }); // elem a
                self.load_mem(Reg::Rcx, Reg::Rsp, 8);
                self.load_mem(Reg::Rdx, Reg::Rsp, 0);
                if pb {
                    self.b.extend(&[0x48, 0xC1, 0xE2, 0x04]); // shl rdx, 4
                } else {
                    self.add_ri32(Reg::Rdx, 1);
                    self.b.extend(&[0x48, 0xC1, 0xE2, 0x03]); // shl rdx, 3
                }
                self.add_rr(Reg::Rcx, Reg::Rdx);
                if matches!(eb, EqShape::Pres(_)) {
                    if pb {
                        self.load_mem(Reg::R9, Reg::Rcx, 0);
                    } else {
                        self.b.extend(&[0x45, 0x31, 0xC9]); // xor r9d, r9d
                    }
                }
                self.load_mem(Reg::Rcx, Reg::Rcx, if pb { 8 } else { 0 }); // elem b
                self.emit_eq_shape(e, ea, eb, false)?;
                self.test_rax();
                self.jcc(4, &false_l); // je: elemento distinto
                self.load_mem(Reg::Rax, Reg::Rsp, 0);
                self.add_ri32(Reg::Rax, 1);
                self.store_mem(Reg::Rsp, Reg::Rax, 0);
                self.jmp(&loop_l);
                self.mark(&true_l);
                self.pop_rax();
                self.pop_rax();
                self.pop_rax();
                self.mov_rax_imm32(1);
                self.jmp(&end_l);
                self.mark(&false_l);
                self.pop_rax();
                self.pop_rax();
                self.pop_rax();
                self.mov_rax_imm32(0);
                self.mark(&end_l);
            }
            (EqShape::Map(ka, va, pva, pka), EqShape::Map(kb, vb, pvb, pkb)) => {
                let (ka, kb, va, vb) = (
                    ka.as_ref(),
                    kb.as_ref(),
                    va.as_ref(),
                    vb.as_ref(),
                );
                let (pva, pvb) = (*pva, *pvb);
                let stride_a = map_stride(pva, *pka);
                let stride_b = map_stride(pvb, *pkb);
                // a y b en (rax, rcx): se resuelven los reenvios y se
                // comparan largos y, para cada clave de a, el valor en
                // b. Pila: [b][a], luego [i][b][a] y [j][ka][i][b][a].
                let false2_l = self.label();
                let loop_i = self.label();
                let loop_j = self.label();
                let found_j = self.label();
                let false5_l = self.label();
                let true3_l = self.label();
                let end_l = self.label();
                self.push_rax(); // a
                self.push_reg(Reg::Rcx); // b: [rsp]=b, [rsp+8]=a
                self.load_mem(Reg::Rax, Reg::Rsp, 8); // a
                self.emit_resolve_map(Reg::Rax);
                self.store_mem(Reg::Rsp, Reg::Rax, 8); // a vigente
                self.load_mem(Reg::Rcx, Reg::Rsp, 0); // b
                self.emit_resolve_map(Reg::Rcx);
                self.store_mem(Reg::Rsp, Reg::Rcx, 0); // b vigente
                self.load_mem(Reg::Rax, Reg::Rsp, 8); // a
                self.load_mem(Reg::Rcx, Reg::Rsp, 0); // b
                self.load_mem(Reg::Rax, Reg::Rax, 16); // n_a
                self.load_mem(Reg::Rcx, Reg::Rcx, 16); // n_b
                self.cmp_rax_rcx();
                self.jcc(5, &false2_l); // jne: largos distintos
                self.mov_rax_imm32(0);
                self.push_rax(); // i=0: [i][b][a]
                self.mark(&loop_i);
                self.load_mem(Reg::Rax, Reg::Rsp, 0); // i
                self.load_mem(Reg::Rcx, Reg::Rsp, 8); // b
                self.load_mem(Reg::Rcx, Reg::Rcx, 16); // n_b
                self.cmp_rax_rcx();
                self.jcc(3, &true3_l); // jae: i == n (todos casaron)
                // ka = [a + 24 + paso*i] -> rax; push ka
                self.load_mem(Reg::Rax, Reg::Rsp, 0); // i
                emit_stride_i(self, Reg::Rax, Reg::R8, stride_a); // rax = paso*indice
                self.load_mem(Reg::Rcx, Reg::Rsp, 16); // a
                self.b.extend(&[0x48, 0x01, 0xC8]); // add rax, rcx
                self.b.extend(&[0x48, 0x83, 0xC0, 0x18]); // add rax, 24
                self.b.extend(&[0x48, 0x8B, 0x00]); // mov rax, [rax]
                self.push_rax(); // ka: [ka][i][b][a]
                self.mov_rax_imm32(0);
                self.push_rax(); // j=0: [j][ka][i][b][a]
                self.mark(&loop_j);
                self.load_mem(Reg::Rax, Reg::Rsp, 0); // j
                self.load_mem(Reg::Rcx, Reg::Rsp, 24); // b
                self.load_mem(Reg::Rcx, Reg::Rcx, 16); // n_b
                self.cmp_rax_rcx();
                self.jcc(3, &false5_l); // jae: clave no encontrada
                // kb = [b + 24 + paso*j] en rax; rcx = ka ([rsp+8])
                self.load_mem(Reg::Rax, Reg::Rsp, 0); // j
                emit_stride_i(self, Reg::Rax, Reg::R8, stride_b); // rax = paso*indice
                self.load_mem(Reg::Rcx, Reg::Rsp, 24); // b
                self.b.extend(&[0x48, 0x01, 0xC8]); // add rax, rcx
                self.b.extend(&[0x48, 0x83, 0xC0, 0x18]); // add rax, 24
                if matches!(kb, EqShape::Pres(_)) && *pkb {
                    self.load_mem(
                        Reg::R9,
                        Reg::Rax,
                        if pvb { 24 } else { 16 },
                    );
                }
                self.b.extend(&[0x48, 0x8B, 0x00]); // mov rax, [rax]
                self.load_mem(Reg::Rcx, Reg::Rsp, 8); // ka
                if matches!(ka, EqShape::Pres(_)) {
                    if *pka {
                        // r8 = ktag de la entrada i de a ([rsp+16]=i,
                        // [rsp+32]=a en [j][ka][i][b][a])
                        self.load_mem(Reg::R10, Reg::Rsp, 16);
                        emit_stride_i(self, Reg::R10, Reg::R11, stride_a);
                        self.load_mem(Reg::R11, Reg::Rsp, 32);
                        self.add_rr(Reg::R10, Reg::R11);
                        self.add_ri32(Reg::R10, 24);
                        self.load_mem(
                            Reg::R8,
                            Reg::R10,
                            if pva { 24 } else { 16 },
                        );
                    } else {
                        self.b.extend(&[0x45, 0x31, 0xC0]); // xor r8d, r8d
                    }
                }
                self.emit_eq_shape(e, ka, kb, false)?;
                self.test_rax();
                self.jcc(5, &found_j); // jne: claves iguales
                self.b.extend(&[0x48, 0xFF, 0x04, 0x24]); // inc qword [rsp]
                self.jmp(&loop_j);
                self.mark(&found_j);
                // vb -> rcx: [b + 32 + paso*j]
                self.load_mem(Reg::Rax, Reg::Rsp, 0); // j
                emit_stride_i(self, Reg::Rax, Reg::R8, stride_b); // rax = paso*indice
                self.load_mem(Reg::Rcx, Reg::Rsp, 24); // b
                self.b.extend(&[0x48, 0x01, 0xC8]); // add rax, rcx
                self.b.extend(&[0x48, 0x83, 0xC0, 0x20]); // add rax, 32
                self.b.extend(&[0x48, 0x8B, 0x00]); // mov rax, [rax]
                self.b.extend(&[0x48, 0x89, 0xC1]); // mov rcx, rax = vb
                // va -> rax: [a + 32 + paso*i]; a en [rsp+32], i en [rsp+16]
                self.load_mem(Reg::Rax, Reg::Rsp, 16); // i
                emit_stride_i(self, Reg::Rax, Reg::R8, stride_a); // rax = paso*indice
                self.b.extend(&[0x48, 0x8B, 0x54, 0x24, 0x20]); // mov rdx,[rsp+32]
                self.b.extend(&[0x48, 0x01, 0xD0]); // add rax, rdx
                self.b.extend(&[0x48, 0x83, 0xC0, 0x20]); // add rax, 32
                self.b.extend(&[0x48, 0x8B, 0x00]); // mov rax, [rax]
                if matches!(va, EqShape::Pres(_)) || matches!(vb, EqShape::Pres(_)) {
                    // pila: [j][ka][i][b][a]; vtag en entrada+16
                    if matches!(va, EqShape::Pres(_)) {
                        if pva {
                            self.load_mem(Reg::R10, Reg::Rsp, 16);
                            emit_stride_i(self, Reg::R10, Reg::R11, stride_a);
                            self.load_mem(Reg::R11, Reg::Rsp, 32);
                            self.add_rr(Reg::R10, Reg::R11);
                            self.add_ri32(Reg::R10, 24);
                            self.load_mem(Reg::R8, Reg::R10, 16);
                        } else {
                            self.b.extend(&[0x45, 0x31, 0xC0]); // xor r8d, r8d
                        }
                    }
                    if matches!(vb, EqShape::Pres(_)) {
                        if pvb {
                            self.load_mem(Reg::R10, Reg::Rsp, 0);
                            emit_stride_i(self, Reg::R10, Reg::R11, stride_b);
                            self.load_mem(Reg::R11, Reg::Rsp, 24);
                            self.add_rr(Reg::R10, Reg::R11);
                            self.add_ri32(Reg::R10, 24);
                            self.load_mem(Reg::R9, Reg::R10, 16);
                        } else {
                            self.b.extend(&[0x45, 0x31, 0xC9]); // xor r9d, r9d
                        }
                    }
                }
                self.emit_eq_shape(e, va, vb, false)?;
                self.test_rax();
                self.jcc(4, &false5_l); // je: valores distintos
                self.b.extend(&[0x48, 0x83, 0xC4, 0x10]); // add rsp, 16 (j, ka)
                self.b.extend(&[0x48, 0xFF, 0x04, 0x24]); // inc qword [rsp] = i
                self.jmp(&loop_i);
                self.mark(&false5_l);
                self.b.extend(&[0x48, 0x83, 0xC4, 0x28]); // add rsp, 40
                self.mov_rax_imm32(0);
                self.jmp(&end_l);
                self.mark(&true3_l);
                self.b.extend(&[0x48, 0x83, 0xC4, 0x18]); // add rsp, 24
                self.mov_rax_imm32(1);
                self.jmp(&end_l);
                self.mark(&false2_l);
                self.pop_reg(Reg::Rcx); // b
                self.pop_rax(); // a
                self.mov_rax_imm32(0);
                self.mark(&end_l);
            }
            _ => {
                // incompatibles ya filtrados arriba (merge None);
                // structs de nombre distinto caen aqui tambien
                self.mov_rax_imm32(0);
            }
        }
        Ok(())
    }

    fn binop(
        &mut self,
        e: &Node,
        op: &str,
        a: &Node,
        b: &Node,
        frame: &Frame,
        ctx: &mut Ctx,
        aliases: &Aliases,
    ) -> Result<(), StaticError> {
        match op {
            "and" => self.b.extend(&[0x48, 0x21, 0xC8]), // and rax, rcx
            "or" => self.b.extend(&[0x48, 0x09, 0xC8]),  // or rax, rcx
            "==" | "<>" => {
                let (sha, shb) = (
                    eq_shape_var(a, frame, aliases),
                    eq_shape_var(b, frame, aliases),
                );
                if matches!(sha, EqShape::Mix(..))
                    || matches!(shb, EqShape::Mix(..))
                    || ((shape_contains_dyn(&sha)
                        || shape_contains_dyn(&shb))
                        && self.dyn_eq_ok(
                            &eff_ty(a, frame, aliases),
                            &eff_ty(b, frame, aliases),
                            aliases,
                        ))
                {
                    self.emit_eq_values(e, a, b, frame, aliases)?;
                    if op == "<>" {
                        self.b.extend(&[0x48, 0x83, 0xF0, 0x01]); // xor rax, 1
                    }
                    return Ok(());
                }
                let ta = resolve(&a.ty(), aliases);
                let tb = resolve(&b.ty(), aliases);
                let especial = |t: &Ty| {
                    matches!(t, Ty::Base(b) if b == "Text" || b == "Bytes")
                        || matches!(t, Ty::Struct(_) | Ty::List(_, ..) | Ty::Map(..))
                };
                if especial(&ta) || especial(&tb) {
                    self.emit_eq_values(e, a, b, frame, aliases)?;
                    if op == "<>" {
                        self.b.extend(&[0x48, 0x83, 0xF0, 0x01]); // xor rax, 1
                    }
                    return Ok(());
                }
                let (na, nb) =
                    (num_kind(&a.ty(), aliases), num_kind(&b.ty(), aliases));
                if (na == 1 || nb == 1) && na != 2 && nb != 2 {
                    self.emit_float_cmp(op, a, b, frame, aliases);
                    return Ok(());
                }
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
                let (na, nb) =
                    (num_kind(&a.ty(), aliases), num_kind(&b.ty(), aliases));
                if (na == 1 || nb == 1) && na != 2 && nb != 2 {
                    self.emit_float_cmp(op, a, b, frame, aliases);
                    return Ok(());
                }
                let base_de = |t: &Ty| match resolve(t, aliases) {
                    Ty::Base(b) => Some(b),
                    _ => None,
                };
                let (ba, bb) = (base_de(&a.ty()), base_de(&b.ty()));
                if (ba.as_deref() == Some("Text") && bb.as_deref() == Some("Text"))
                    || (ba.as_deref() == Some("Bytes") && bb.as_deref() == Some("Bytes"))
                {
                    // rax = a, rcx = b: contraste lexicografico
                    self.mov_rr(Reg::Rdi, Reg::Rax);
                    self.mov_rr(Reg::Rsi, Reg::Rcx);
                    self.call("q_text_cmp");
                    self.b.extend(&[0x48, 0x85, 0xC0]); // test rax, rax
                    let cc = match op {
                        "<" => 12,
                        "<=" => 14,
                        ">" => 15,
                        _ => 13,
                    };
                    self.setcc_al(cc);
                    self.movzx_rax_al();
                    return Ok(());
                }
                let ka = cmp_kind(&a.ty(), aliases);
                let kb = cmp_kind(&b.ty(), aliases);
                if !((ka == 0 && kb == 0) || (ka == 1 && kb == 1)) {
                    return Err(unsupported(
                        e,
                        "ordering comparison of Bool/Text/Bytes is not compiled yet",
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
                if op == "+"
                    && matches!(resolve(&a.ty(), aliases), Ty::Base(b) if b == "Text")
                {
                    // rax = a, rcx = b (convencion de binop): el nuevo
                    // Text queda en rax
                    self.b.extend(&[0x48, 0x89, 0xC7]); // mov rdi, rax
                    self.b.extend(&[0x48, 0x89, 0xCE]); // mov rsi, rcx
                    self.call("q_text_cat");
                    return Ok(());
                }
                if matches!(resolve(&a.ty(), aliases), Ty::Base(b) if b == "Text") {
                    return Err(unsupported(
                        e,
                        "Text concatenation is not compiled yet (no heap)",
                    ));
                }
                {
                    let (na, nb) = (
                        num_kind(&a.ty(), aliases),
                        num_kind(&b.ty(), aliases),
                    );
                    if (na == 1 || nb == 1) && na != 2 && nb != 2 {
                        self.emit_float_arith(
                            e, a, b, frame, op, ctx, aliases, false, false,
                        )?;
                        return Ok(());
                    }
                }
                if matches!(op, "/" | "%") {
                    self.test_rcx();
                    let fail = self.new_fail(
                        &format!("division by zero (line {})", e.line),
                        ctx.upto,
                    );
                    self.jcc(4, &fail); // je: divisor 0
                }
                let ofail = if op == "/" {
                    let sa = choose_size(&a.ty(), aliases);
                    let sb = choose_size(&b.ty(), aliases);
                    if sa.4 && sb.4 {
                        None // sin signo: MIN/-1 no aplica
                    } else {
                        let sn = self.int_size_name(a, b, aliases);
                        Some(self.new_fail(
                            &format!(
                                "overflow: {} / -1 does not fit {} (line {})",
                                i64::MIN, sn, e.line
                            ),
                            ctx.upto,
                        ))
                    }
                } else {
                    None
                };
                // T-0035: si la guarda de tamaño va a fallar con
                // mensaje en runtime (algun operando no constante),
                // se apilan a (rax) y b (rcx) antes del op; el bloque
                // de fallo los lee de la pila y el camino feliz los
                // descarta en emit_size_guard. [rsp] = b, [rsp+8] = a.
                {
                    let sa0 = choose_size(&a.ty(), aliases);
                    let sb0 = choose_size(&b.ty(), aliases);
                    let runtime0 = !(sa0.0.max(sb0.0) == 64 && sa0.4 && sb0.4)
                        && (const_eval(a).is_none() || const_eval(b).is_none());
                    if runtime0 {
                        self.b.extend(&[0x50, 0x51]); // push rax (a), push rcx (b)
                    }
                }
                match op {
                    "+" => self.b.extend(&[0x48, 0x01, 0xC8]), // add
                    "-" => self.b.extend(&[0x48, 0x29, 0xC8]), // sub
                    "*" => self.b.extend(&[0x48, 0x0F, 0xAF, 0xC1]), // imul
                    "/" => self.emit_idiv(false, &ofail),
                    _ => self.emit_idiv(true, &None),
                }
                self.emit_size_guard(e, a, b, ctx, aliases)?;
            }
            _ => return Err(unsupported(e, &format!("operator '{op}' not compiled"))),
        }
        Ok(())
    }

    /// rax (a) -> xmm0 como flotante: bits si Real, conversion si Int.
    fn load_num_xmm0(&mut self, n: &Node, frame: &Frame, aliases: &Aliases) {
        if let Some(toff) = tagged_real(n, frame, aliases) {
            let int_l = self.label();
            let done_l = self.label();
            self.load_rbp(toff, Reg::R10);
            self.b.extend(&[0x4D, 0x85, 0xD2]); // test r10, r10
            self.jcc(4, &int_l); // je: forma entera (tag)
            self.b.extend(&[0x66, 0x48, 0x0F, 0x6E, 0xC0]); // movq xmm0, rax
            self.jmp(&done_l);
            self.mark(&int_l);
            self.b.extend(&[0xF2, 0x48, 0x0F, 0x2A, 0xC0]); // cvtsi2sd xmm0, rax
            self.mark(&done_l);
            return;
        }
        if is_real_ty(&n.ty(), aliases) {
            match form_of(n, frame) {
                NumForm::Float => {
                    self.b.extend(&[0x66, 0x48, 0x0F, 0x6E, 0xC0]); // movq xmm0, rax
                }
                NumForm::Int => {
                    self.b.extend(&[0xF2, 0x48, 0x0F, 0x2A, 0xC0]); // cvtsi2sd xmm0, rax
                }
                NumForm::Unknown => {
                    if may_intform(n, aliases) {
                        // forma entera cruda -> conversion; bits f64 -> tal cual
                        let int_l = self.label();
                        let done_l = self.label();
                        self.jcc_intform(0, &int_l);
                        self.b.extend(&[0x66, 0x48, 0x0F, 0x6E, 0xC0]); // movq xmm0, rax
                        self.jmp(&done_l);
                        self.mark(&int_l);
                        self.b.extend(&[0xF2, 0x48, 0x0F, 0x2A, 0xC0]); // cvtsi2sd xmm0, rax
                        self.mark(&done_l);
                    } else {
                        self.b.extend(&[0x66, 0x48, 0x0F, 0x6E, 0xC0]); // movq xmm0, rax
                    }
                }
            }
        } else {
            self.b.extend(&[0xF2, 0x48, 0x0F, 0x2A, 0xC0]); // cvtsi2sd xmm0, rax
        }
    }

    /// rcx (b) -> xmm1 como flotante.
    fn load_num_xmm1(&mut self, n: &Node, frame: &Frame, aliases: &Aliases) {
        if let Some(toff) = tagged_real(n, frame, aliases) {
            let int_l = self.label();
            let done_l = self.label();
            self.load_rbp(toff, Reg::R10);
            self.b.extend(&[0x4D, 0x85, 0xD2]); // test r10, r10
            self.jcc(4, &int_l); // je: forma entera (tag)
            self.b.extend(&[0x66, 0x48, 0x0F, 0x6E, 0xC9]); // movq xmm1, rcx
            self.jmp(&done_l);
            self.mark(&int_l);
            self.b.extend(&[0xF2, 0x48, 0x0F, 0x2A, 0xC9]); // cvtsi2sd xmm1, rcx
            self.mark(&done_l);
            return;
        }
        if is_real_ty(&n.ty(), aliases) {
            match form_of(n, frame) {
                NumForm::Float => {
                    self.b.extend(&[0x66, 0x48, 0x0F, 0x6E, 0xC9]); // movq xmm1, rcx
                }
                NumForm::Int => {
                    self.b.extend(&[0xF2, 0x48, 0x0F, 0x2A, 0xC9]); // cvtsi2sd xmm1, rcx
                }
                NumForm::Unknown => {
                    if may_intform(n, aliases) {
                        // forma entera cruda -> conversion; bits f64 -> tal cual
                        let int_l = self.label();
                        let done_l = self.label();
                        self.jcc_intform(1, &int_l);
                        self.b.extend(&[0x66, 0x48, 0x0F, 0x6E, 0xC9]); // movq xmm1, rcx
                        self.jmp(&done_l);
                        self.mark(&int_l);
                        self.b.extend(&[0xF2, 0x48, 0x0F, 0x2A, 0xC9]); // cvtsi2sd xmm1, rcx
                        self.mark(&done_l);
                    } else {
                        self.b.extend(&[0x66, 0x48, 0x0F, 0x6E, 0xC9]); // movq xmm1, rcx
                    }
                }
            }
        } else {
            self.b.extend(&[0xF2, 0x48, 0x0F, 0x2A, 0xC9]); // cvtsi2sd xmm1, rcx
        }
    }

    /// Como load_num_xmm0, pero si el operando va pareado su
    /// conversion manda el tag en r9 (carrier de Bin con tags).
    fn load_num_xmm0t(
        &mut self,
        n: &Node,
        frame: &Frame,
        aliases: &Aliases,
        paired: bool,
    ) {
        if !paired {
            self.load_num_xmm0(n, frame, aliases);
            return;
        }
        let int_l = self.label();
        let done_l = self.label();
        self.b.extend(&[0x49, 0x83, 0xF9, 0x00]); // cmp r9, 0
        self.jcc(4, &int_l); // je: forma entera (tag)
        self.b.extend(&[0x66, 0x48, 0x0F, 0x6E, 0xC0]); // movq xmm0, rax
        self.jmp(&done_l);
        self.mark(&int_l);
        self.b.extend(&[0xF2, 0x48, 0x0F, 0x2A, 0xC0]); // cvtsi2sd xmm0, rax
        self.mark(&done_l);
    }

    /// Como load_num_xmm1, pero si el operando va pareado su
    /// conversion manda el tag en r8 (carrier de Bin con tags).
    fn load_num_xmm1t(
        &mut self,
        n: &Node,
        frame: &Frame,
        aliases: &Aliases,
        paired: bool,
    ) {
        if !paired {
            self.load_num_xmm1(n, frame, aliases);
            return;
        }
        let int_l = self.label();
        let done_l = self.label();
        self.b.extend(&[0x49, 0x83, 0xF8, 0x00]); // cmp r8, 0
        self.jcc(4, &int_l); // je: forma entera (tag)
        self.b.extend(&[0x66, 0x48, 0x0F, 0x6E, 0xC9]); // movq xmm1, rcx
        self.jmp(&done_l);
        self.mark(&int_l);
        self.b.extend(&[0xF2, 0x48, 0x0F, 0x2A, 0xC9]); // cvtsi2sd xmm1, rcx
        self.mark(&done_l);
    }

    /// Comparacion numerica con al menos un operando Real: ucomisd y
    /// setcc; con NaN toda comparacion es falsa (como en el espec).
    fn emit_float_cmp(&mut self, op: &str, a: &Node, b: &Node, frame: &Frame, aliases: &Aliases) {
        self.load_num_xmm0(a, frame, aliases);
        self.load_num_xmm1(b, frame, aliases);
        self.b.extend(&[0x66, 0x0F, 0x2F, 0xC1]); // ucomisd xmm0, xmm1
        let nan_l = self.label();
        let end_l = self.label();
        self.jcc(10, &nan_l); // jp: NaN
        let cc = match op {
            "==" => 4,  // je
            "<>" => 5,  // jne
            "<" => 2,   // jb
            "<=" => 6,  // jbe
            ">" => 7,   // ja
            _ => 3,     // >=: jae
        };
        self.setcc_al(cc);
        self.movzx_rax_al();
        self.jmp(&end_l);
        self.mark(&nan_l);
        self.mov_rax_imm32(if op == "<>" { 1 } else { 0 });
        self.mark(&end_l);
    }

    /// Como emit_float_cmp, pero la conversion de cada lado
    /// pareado manda su tag (r9/r8) en vez de la heuristica.
    fn emit_float_cmp_tagged(
        &mut self,
        op: &str,
        a: &Node,
        b: &Node,
        frame: &Frame,
        aliases: &Aliases,
        a_paired: bool,
        b_paired: bool,
    ) {
        let fa = cmp_form(a, a_paired, frame, aliases);
        let fb = cmp_form(b, b_paired, frame, aliases);
        if fa == CmpForm::Amb || fb == CmpForm::Amb {
            // Sin forma conocida en algun lado (Bin/Call sin
            // forma estatica): conversion por tag/rango y
            // ucomisd, como hasta ahora.
            self.load_num_xmm0t(a, frame, aliases, a_paired);
            self.load_num_xmm1t(b, frame, aliases, b_paired);
            self.b.extend(&[0x66, 0x0F, 0x2F, 0xC1]); // ucomisd xmm0, xmm1
            let nan_l = self.label();
            let end_l = self.label();
            self.jcc(10, &nan_l); // jp: NaN
            let cc = match op {
                "==" => 4,  // je
                "<>" => 5,  // jne
                "<" => 2,   // jb
                "<=" => 6,  // jbe
                ">" => 7,   // ja
                _ => 3,     // >=: jae
            };
            self.setcc_al(cc);
            self.movzx_rax_al();
            self.jmp(&end_l);
            self.mark(&nan_l);
            self.mov_rax_imm32(if op == "<>" { 1 } else { 0 });
            self.mark(&end_l);
            return;
        }
        // Comparacion EXACTA del espec (como la del interprete):
        // ambas formas enteras comparan como enteros; la mezcla
        // entero/float compara sin redondear el entero
        // (9007199254740993 > 9007199254740992.0 es true); ambas
        // float, ucomisd. rax = a, rcx = b, tags en r9/r8.
        let done_l = self.label();
        let int_l = self.label();
        let ff_l = self.label();
        let if_l = self.label();
        let fi_l = self.label();
        let a_float_l = self.label();
        match (fa, fb) {
            (CmpForm::Int, CmpForm::Int) => self.jmp(&int_l),
            (CmpForm::Float, CmpForm::Float) => self.jmp(&ff_l),
            (CmpForm::Int, CmpForm::Float) => self.jmp(&if_l),
            (CmpForm::Float, CmpForm::Int) => self.jmp(&fi_l),
            (CmpForm::Dyn, CmpForm::Int) => {
                self.b.extend(&[0x49, 0x83, 0xF9, 0x00]); // cmp r9, 0
                self.jcc(4, &int_l); // je: a entera
                self.jmp(&fi_l); // a float, b entera
            }
            (CmpForm::Int, CmpForm::Dyn) => {
                self.b.extend(&[0x49, 0x83, 0xF8, 0x00]); // cmp r8, 0
                self.jcc(4, &int_l); // je: b entera
                self.jmp(&if_l); // a entera, b float
            }
            (CmpForm::Dyn, CmpForm::Float) => {
                self.b.extend(&[0x49, 0x83, 0xF9, 0x00]); // cmp r9, 0
                self.jcc(4, &if_l); // je: a entera
                self.jmp(&ff_l);
            }
            (CmpForm::Float, CmpForm::Dyn) => {
                self.b.extend(&[0x49, 0x83, 0xF8, 0x00]); // cmp r8, 0
                self.jcc(4, &fi_l); // je: b entera
                self.jmp(&ff_l);
            }
            (CmpForm::Dyn, CmpForm::Dyn) => {
                self.b.extend(&[0x49, 0x83, 0xF9, 0x00]); // cmp r9, 0
                self.jcc(5, &a_float_l); // jne: a float
                self.b.extend(&[0x49, 0x83, 0xF8, 0x00]); // cmp r8, 0
                self.jcc(4, &int_l); // je: ambas enteras
                self.jmp(&if_l);
                self.mark(&a_float_l);
                self.b.extend(&[0x49, 0x83, 0xF8, 0x00]); // cmp r8, 0
                self.jcc(4, &fi_l); // je: b entera
                self.jmp(&ff_l);
            }
            _ => unreachable!(),
        }
        self.mark(&int_l);
        self.cmp_rax_rcx();
        let cc = match op {
            "<" => 12,  // jl
            "<=" => 14, // jle
            ">" => 15,  // jg
            ">=" => 13, // jge
            "<>" => 5,  // jne
            _ => 4,     // ==: je
        };
        self.setcc_al(cc);
        self.movzx_rax_al();
        self.jmp(&done_l);
        self.mark(&ff_l);
        self.b.extend(&[0x66, 0x48, 0x0F, 0x6E, 0xC0]); // movq xmm0, rax
        self.b.extend(&[0x66, 0x48, 0x0F, 0x6E, 0xC9]); // movq xmm1, rcx
        self.b.extend(&[0x66, 0x0F, 0x2F, 0xC1]); // ucomisd xmm0, xmm1
        let nan_l = self.label();
        self.jcc(10, &nan_l); // jp: NaN
        let cc = match op {
            "<" => 2,  // jb
            "<=" => 6, // jbe
            ">" => 7,  // ja
            ">=" => 3, // jae
            "<>" => 5, // jne
            _ => 4,    // ==: je
        };
        self.setcc_al(cc);
        self.movzx_rax_al();
        self.jmp(&done_l);
        self.mark(&nan_l);
        self.mov_rax_imm32(if op == "<>" { 1 } else { 0 });
        self.jmp(&done_l);
        self.mark(&if_l); // a entera (rax), b float (bits en rcx)
        self.emit_exact_mixed(op, false, &done_l);
        self.mark(&fi_l); // a float (bits en rax), b entera (rcx)
        self.emit_exact_mixed(op, true, &done_l);
        self.mark(&done_l);
    }

    /// Mezcla exacta entero/float: deja rax = entero (normaliza)
    /// y xmm1 = bits del float, decide la relacion exacta
    /// entero-vs-float (sin redondear el entero) y salta a
    /// `done` con rax = (a OP b). `float_is_a`: el float era
    /// el operando a (sus bits venian en rax, el entero en rcx).
    fn emit_exact_mixed(&mut self, op: &str, float_is_a: bool, done: &str) {
        if float_is_a {
            self.b.extend(&[0x66, 0x48, 0x0F, 0x6E, 0xC8]); // movq xmm1, rax
            self.b.extend(&[0x48, 0x89, 0xC8]); // mov rax, rcx
        } else {
            self.b.extend(&[0x66, 0x48, 0x0F, 0x6E, 0xC9]); // movq xmm1, rcx
        }
        // Relacion ganadora por bloque (entero vs float); con el
        // float a la izquierda, lt/gt se leen al reves.
        let (w_lt, w_eq, w_gt) = match (op, float_is_a) {
            ("<", false) | (">", true) => (true, false, false),
            ("<", true) | (">", false) => (false, false, true),
            ("<=", false) | (">=", true) => (true, true, false),
            ("<=", true) | (">=", false) => (false, true, true),
            ("==", _) => (false, true, false),
            _ => (true, true, true), // <>: siempre verdadero
        };
        let lt_l = self.label();
        let gt_l = self.label();
        let nan_l = self.label();
        self.b.extend(&[0x66, 0x0F, 0x2F, 0xC9]); // ucomisd xmm1, xmm1
        self.jcc(10, &nan_l); // jp: NaN
        // d >= 2^63: el entero (<= 2^63-1) siempre es menor.
        self.b.extend(&[0x49, 0xBB]); // mov r11, imm64 (bits 2^63)
        self.b.extend(&[0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xE0, 0x43]);
        self.b.extend(&[0x66, 0x49, 0x0F, 0x6E, 0xC3]); // movq xmm0, r11
        self.b.extend(&[0x66, 0x0F, 0x2F, 0xC8]); // ucomisd xmm1, xmm0
        self.jcc(3, &lt_l); // jae: d >= 2^63
        // d < -2^63: el entero siempre es mayor.
        self.b.extend(&[0x49, 0xBB]); // mov r11, imm64 (bits -2^63)
        self.b.extend(&[0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xE0, 0xC3]);
        self.b.extend(&[0x66, 0x49, 0x0F, 0x6E, 0xC3]); // movq xmm0, r11
        self.b.extend(&[0x66, 0x0F, 0x2F, 0xC8]); // ucomisd xmm1, xmm0
        self.jcc(2, &gt_l); // jb: d < -2^63
        // En rango: truncar es exacto (d == -2^63 cabe).
        self.b.extend(&[0xF2, 0x4C, 0x0F, 0x2C, 0xD1]); // cvttsd2si r10, xmm1
        self.b.extend(&[0x4C, 0x39, 0xD0]); // cmp rax, r10
        self.jcc(12, &lt_l); // jl: entero < trunc(d)
        self.jcc(15, &gt_l); // jg: entero > trunc(d)
        // Al truncar empatan: decide la fraccion. Si d tiene
        // fraccion, |d| < 2^53 y (double)entero es exacto.
        self.b.extend(&[0xF2, 0x48, 0x0F, 0x2A, 0xC0]); // cvtsi2sd xmm0, rax
        self.b.extend(&[0x66, 0x0F, 0x2F, 0xC1]); // ucomisd xmm0, xmm1
        self.jcc(2, &lt_l); // jb: (double)entero < d
        self.jcc(7, &gt_l); // ja: (double)entero > d
        self.mov_rax_imm32(if w_eq { 1 } else { 0 });
        self.jmp(done);
        self.mark(&lt_l);
        self.mov_rax_imm32(if w_lt { 1 } else { 0 });
        self.jmp(done);
        self.mark(&gt_l);
        self.mov_rax_imm32(if w_gt { 1 } else { 0 });
        self.jmp(done);
        self.mark(&nan_l);
        self.mov_rax_imm32(if op == "<>" { 1 } else { 0 });
        self.jmp(done);
    }
    /// Aritmetica Real: SSE2 (y roundsd SSE4.1 para %). La division por
    /// cero da inf/nan por IEEE, como el espec; % por cero es error.
    fn emit_float_arith(
        &mut self,
        e: &Node,
        a: &Node,
        b: &Node,
        frame: &Frame,
        op: &str,
        ctx: &mut Ctx,
        aliases: &Aliases,
        a_paired: bool,
        b_paired: bool,
    ) -> Result<(), StaticError> {
        // Ambos con forma entera cruda (Int en contexto Real): la
        // operacion es entera y el resultado conserva la forma
        // entera, como el espec (`x: Real = 2; x + 0` imprime `2`).
        let float_l = self.label();
        let done_l = self.label();
        let fa = form_of(a, frame);
        let fb = form_of(b, frame);
        let both_int = fa == NumForm::Int && fb == NumForm::Int;
        let any_float = fa == NumForm::Float || fb == NumForm::Float;
        if both_int
            || (!any_float && may_intform(a, aliases) && may_intform(b, aliases))
        {
            if !both_int {
                let a_int = self.label();
                let int_l = self.label();
                if a_paired {
                    // forma dinamica por tag (r9), no por rango
                    self.b.extend(&[0x49, 0x83, 0xF9, 0x00]); // cmp r9, 0
                    self.jcc(4, &a_int); // je: forma entera
                } else {
                    self.emit_jump_if_intform(a, frame, 0, &a_int, aliases);
                }
                self.jmp(&float_l);
                self.mark(&a_int);
                if b_paired {
                    self.b.extend(&[0x49, 0x83, 0xF8, 0x00]); // cmp r8, 0
                    self.jcc(4, &int_l); // je: forma entera
                } else {
                    self.emit_jump_if_intform(b, frame, 1, &int_l, aliases);
                }
                self.jmp(&float_l);
                self.mark(&int_l);
            }
        match op {
            "+" => self.b.extend(&[0x48, 0x01, 0xC8]), // add rax, rcx
            "-" => self.b.extend(&[0x48, 0x29, 0xC8]), // sub rax, rcx
            "*" => self.b.extend(&[0x48, 0x0F, 0xAF, 0xC1]), // imul rax, rcx
            "/" | "%" => {
                self.b.extend(&[0x48, 0x85, 0xC9]); // test rcx, rcx
                let fail = self.new_fail(
                    &format!("division by zero (line {})", e.line),
                    ctx.upto,
                );
                self.jcc(4, &fail); // je: divisor cero (como Int)
                let ofail2 = if op == "/" {
                    let sn = self.int_size_name(a, b, aliases);
                    Some(self.new_fail(
                        &format!(
                            "overflow: {} / -1 does not fit {} (line {})",
                            i64::MIN, sn, e.line
                        ),
                        ctx.upto,
                    ))
                } else {
                    None
                };
                self.emit_idiv(op == "%", &ofail2);
            }
            _ => return Err(unsupported(e, "Real arithmetic not compiled")),
        }
            self.b.extend(&[0x31, 0xC9]); // xor ecx, ecx (tag entero)
            self.jmp(&done_l);
            self.mark(&float_l);
        }
        self.load_num_xmm0t(a, frame, aliases, a_paired);
        self.load_num_xmm1t(b, frame, aliases, b_paired);
        match op {
            "+" => self.b.extend(&[0xF2, 0x0F, 0x58, 0xC1]), // addsd xmm0, xmm1
            "-" => self.b.extend(&[0xF2, 0x0F, 0x5C, 0xC1]), // subsd xmm0, xmm1
            "*" => self.b.extend(&[0xF2, 0x0F, 0x59, 0xC1]), // mulsd xmm0, xmm1
            "/" => self.b.extend(&[0xF2, 0x0F, 0x5E, 0xC1]), // divsd xmm0, xmm1
            "%" => {
                // b == 0 (y no NaN) -> division by zero
                self.b.extend(&[0x66, 0x0F, 0x57, 0xD2]); // xorpd xmm2, xmm2
                self.b.extend(&[0x66, 0x0F, 0x2F, 0xCA]); // ucomisd xmm1, xmm2
                let nz = self.label();
                self.jcc(10, &nz); // jp: NaN no es cero
                let fail = self.new_fail(
                    &format!("division by zero (line {})", e.line),
                    ctx.upto,
                );
                self.jcc(4, &fail); // je: divisor cero
                self.mark(&nz);
                // fmod exacto con FPREM (x87): apila a y b ya
                // convertidos a flotante en xmm0/xmm1, repite hasta
                // completar (C2), y guarda el resto donde estaba b
                self.b.extend(&[0x66, 0x48, 0x0F, 0x7E, 0xC0]); // movq rax, xmm0
                self.b.extend(&[0x66, 0x48, 0x0F, 0x7E, 0xC9]); // movq rcx, xmm1
                self.b.extend(&[0x50]); // push rax (a)
                self.b.extend(&[0x51]); // push rcx (b)
                self.b.extend(&[0xDD, 0x04, 0x24]); // fld qword [rsp] (b)
                self.b.extend(&[0xDD, 0x44, 0x24, 0x08]); // fld qword [rsp+8] (a)
                let floop = self.label();
                self.mark(&floop);
                self.b.extend(&[0xD9, 0xF8]); // fprem
                self.b.extend(&[0x9B]); // fwait
                self.b.extend(&[0xDF, 0xE0]); // fnstsw ax
                self.b.extend(&[0xF6, 0xC4, 0x04]); // test ah, 4 (C2: incompleto)
                self.jcc(5, &floop); // jne: repetir
                self.b.extend(&[0xDD, 0x1C, 0x24]); // fstp qword [rsp]
                self.b.extend(&[0x58]); // pop rax (resto)
                self.b.extend(&[0x48, 0x83, 0xC4, 0x08]); // add rsp, 8
                self.b.extend(&[0x66, 0x48, 0x0F, 0x6E, 0xC0]); // movq xmm0, rax
                // modulo estilo Python: si r != 0 y los signos de r y b
                // difieren, r += b
                let done = self.label();
                let adj = self.label();
                let zero_l = self.label();
                self.b.extend(&[0x66, 0x0F, 0x57, 0xD2]); // xorpd xmm2, xmm2
                self.b.extend(&[0x66, 0x0F, 0x2F, 0xC2]); // ucomisd xmm0, xmm2
                self.jcc(10, &adj); // jp: NaN -> ajustar (da NaN)
                self.jcc(4, &zero_l); // je: r == 0
                self.mark(&adj);
                self.b.extend(&[0x66, 0x48, 0x0F, 0x6E, 0xC9]); // movq rcx, xmm1
                self.b.extend(&[0x48, 0x31, 0xC8]); // xor rax, rcx
                self.jcc(9, &done); // jns: mismos signos
                self.b.extend(&[0xF2, 0x0F, 0x58, 0xC1]); // addsd xmm0, xmm1
                self.jmp(&done);
                self.mark(&zero_l);
                // r == 0: el signo es el del divisor (como CPython)
                self.b.extend(&[0x66, 0x48, 0x0F, 0x7E, 0xC8]); // movq rax, xmm1
                self.movabs_rcx_imm(i64::MIN);
                self.b.extend(&[0x48, 0x21, 0xC8]); // and rax, rcx
                self.b.extend(&[0x66, 0x48, 0x0F, 0x6E, 0xC0]); // movq xmm0, rax
                self.mark(&done);
            }
            _ => return Err(unsupported(e, "Real arithmetic not compiled")),
        }
        self.b.extend(&[0x66, 0x48, 0x0F, 0x7E, 0xC0]); // movq rax, xmm0
        self.b.extend(&[0xB9, 0x01, 0x00, 0x00, 0x00]); // mov ecx, 1 (tag flotante)
        self.mark(&done_l);
        Ok(())
    }

    fn emit_idiv(&mut self, modulo: bool, ofail: &Option<String>) {
        // MIN % -1 = 0 (cabe, sin pasar por idiv que trappea);
        // MIN / -1 desborda Int64: el espec lo atrapa con su
        // mensaje de overflow (los operandos son exactos en
        // este punto: MIN y -1), nunca envoltura silenciosa.
        let normal = self.label();
        let end = self.label();
        self.movabs_r10_imm(i64::MIN);
        self.b.extend(&[0x4C, 0x39, 0xD0]); // cmp rax, r10
        self.jcc(5, &normal); // jne -> comun
        self.b.extend(&[0x48, 0x83, 0xF9, 0xFF]); // cmp rcx, -1
        self.jcc(5, &normal); // jne -> comun
        if modulo {
            self.xor_rax(); // MIN % -1 = 0
        } else if let Some(f) = ofail {
            self.jmp(f);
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

    /// Nombre del tamaño entero para mensajes de overflow
    /// (misma tabla que `size_fail`).
    fn int_size_name(&self, a: &Node, b: &Node, aliases: &Aliases) -> String {
        let sa = choose_size(&a.ty(), aliases);
        let sb = choose_size(&b.ty(), aliases);
        let bits = sa.0.max(sb.0);
        if sa.4 && sb.4 {
            match bits {
                8 => "UInt8".to_string(),
                16 => "UInt16".to_string(),
                32 => "UInt32".to_string(),
                _ => "UInt64".to_string(),
            }
        } else {
            match bits {
                8 => "Int8".to_string(),
                16 => "Int16".to_string(),
                32 => "Int32".to_string(),
                _ => "Int64".to_string(),
            }
        }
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
                let fail = self.ovf_fail(e, a, b, ctx, aliases)?;
                self.jcc(0, &fail); // jo: desborde de la ALU
                self.pop_ovf_operands(a, b, aliases);
            }
            // u64: el rango cubre todo patron de bits; limites evitados
            return Ok(());
        }
        let (lo, hi) = if unsigned {
            (0, (1i64 << bits) - 1)
        } else {
            (-(1i64 << (bits - 1)), (1i64 << (bits - 1)) - 1)
        };
        let fail = self.ovf_fail(e, a, b, ctx, aliases)?;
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
        self.pop_ovf_operands(a, b, aliases);
        Ok(())
    }

    /// T-0035: ¿el mensaje de overflow de este binop necesita
    /// formateo en runtime? (la guarda no es u64 y algun operando
    /// no es constante). Debe coincidir con el calculo de pushes
    /// en `binop`.
    fn ovf_runtime(&self, a: &Node, b: &Node, aliases: &Aliases) -> bool {
        let sa = choose_size(&a.ty(), aliases);
        let sb = choose_size(&b.ty(), aliases);
        !(sa.0.max(sb.0) == 64 && sa.4 && sb.4)
            && (const_eval(a).is_none() || const_eval(b).is_none())
    }

    /// Descarta las copias apiladas de a/b (camino sin overflow).
    fn pop_ovf_operands(&mut self, a: &Node, b: &Node, aliases: &Aliases) {
        if self.ovf_runtime(a, b, aliases) {
            self.b.push(0x59); // pop rcx (copia de b)
            self.b.extend(&[0x48, 0x83, 0xC4, 0x08]); // add rsp, 8 (copia de a)
        }
    }

    /// Etiqueta del fallo de overflow de un binop: runtime
    /// (operandos formateados al fallar) si algun operando no es
    /// constante; constante en caso contrario (exacto y barato).
    fn ovf_fail(
        &mut self,
        e: &Node,
        a: &Node,
        b: &Node,
        ctx: &mut Ctx,
        aliases: &Aliases,
    ) -> Result<String, StaticError> {
        if self.ovf_runtime(a, b, aliases) {
            let op = match &e.kind {
                Kind::Bin { op, .. } => op.clone(),
                _ => "+".into(),
            };
            let sn = self.int_size_name(a, b, aliases);
            Ok(self.new_fail_ovf(&op, &sn, e.line))
        } else {
            let msg = self.size_fail(e, a, b, aliases)?;
            Ok(self.new_fail(&msg, ctx.upto))
        }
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

    /// Guarda de pertenencia con el valor en rax: como emit_fits, pero
    /// un handle Shared/Permit no es valido por construccion frente a
    /// otro handle: manda el tipo del valor guardado en el bloque
    /// (fit_in del espec). Si el elemento origen esta contenido en el
    /// destino, pasa; si son disjuntos en ambos sentidos, no pasa; en
    /// el resto se desreferencia el bloque y se prueba el valor.
    /// ¿El tipo admite el valor `none` segun `fit_in` del espec
    /// (Any/none/uniones e intersecciones recursivas)?
    fn ty_admits_none(t: &Ty, aliases: &Aliases) -> bool {
        match resolve(t, aliases) {
            Ty::Any | Ty::None_ => true,
            Ty::Union(a, b) => {
                Self::ty_admits_none(&a, aliases)
                    || Self::ty_admits_none(&b, aliases)
            }
            Ty::Inter(a, b) => {
                Self::ty_admits_none(&a, aliases)
                    && Self::ty_admits_none(&b, aliases)
            }
            Ty::Where { base, .. } => Self::ty_admits_none(&base, aliases),
            _ => false,
        }
    }

    /// Fallo honesto en runtime (rc 2): escribe el mensaje de
    /// "does not support this yet" en stderr y sale con 2. Para
    /// conversiones cuyo valor en vivo no cabe en el layout
    /// destino plano (presencia/forma sin tag que la represente):
    /// no hay salida falsa; el destino se construye en temporal
    /// y todavia nada visible fallo.
    fn emit_rt_unsupported(&mut self, msg: &str) {
        let txt = format!("error: the compiler does not support this yet: {msg}\n");
        let lab = self.str_blob(txt.clone().into_bytes());
        self.mov_rsi_label(&lab);
        self.mov_edx(txt.len() as i32);
        self.mov_edi(2);
        self.mov_eax(1);
        self.syscall();
        self.mov_edi(2);
        self.mov_eax(60); // exit(2)
        self.syscall();
    }

    /// Chequeo de tag en rcx: si cumple la condicion (==2 cuando
    /// `eq2`, !=0 en caso contrario) emite el fallo honesto rc 2.
    /// El bloque de fallo nunca retorna (exit), asi que el estado
    /// de la pila al saltar a el es irrelevante.
    fn emit_tag_rc2_guard(&mut self, msg: &str, eq2: bool) {
        let fail_l = self.label();
        let ok_l = self.label();
        // cmp rcx, imm
        self.b.extend(&[0x48, 0x83, 0xF9, if eq2 { 2 } else { 0 }]);
        self.jcc(if eq2 { 4 } else { 5 }, &fail_l); // je / jne
        self.jmp(&ok_l);
        self.mark(&fail_l);
        self.emit_rt_unsupported(msg);
        self.mark(&ok_l);
    }

    /// Mensaje dinamico de guarda fallida: r9 = valor a
    /// renderizar con `printer`; escribe
    /// `error: value <v> does not fit <dest> (line N)` en
    /// stderr y sale con 1. Espejo del epilogo de `emit`
    /// (dup2 de stderr sobre stdout para las impresoras).
    fn emit_dyn_fail(
        &mut self,
        printer: &str,
        dest: &Ty,
        line: usize,
        aliases: &Aliases,
    ) {
        let pre = self.str_blob(b"error: value ".to_vec());
        self.mov_rsi_label(&pre);
        self.mov_edx(13);
        self.mov_edi(2);
        self.mov_eax(1);
        self.syscall();
        self.b.extend(&[0x41, 0x55]); // push r13
        self.mov_edi(1);
        self.mov_eax(32); // dup(1)
        self.syscall();
        self.b.extend(&[0x49, 0x89, 0xC5]); // mov r13, rax
        self.mov_edi(2);
        self.b.extend(&[0xBE, 0x01, 0x00, 0x00, 0x00]); // mov esi, 1
        self.mov_eax(33); // dup2(2, 1)
        self.syscall();
        self.mov_rr(Reg::Rdi, Reg::R9);
        self.call(printer);
        self.b.extend(&[0x4C, 0x89, 0xEF]); // mov rdi, r13
        self.b.extend(&[0xBE, 0x01, 0x00, 0x00, 0x00]); // mov esi, 1
        self.mov_eax(33); // dup2(r13, 1)
        self.syscall();
        self.b.extend(&[0x4C, 0x89, 0xEF]); // mov rdi, r13
        self.mov_eax(3); // close(r13)
        self.syscall();
        self.b.extend(&[0x41, 0x5D]); // pop r13
        let suf = format!(
            " does not fit {} (line {})\n",
            tino_syntax::types::render(dest, aliases, true),
            line
        );
        let sufl = self.str_blob(suf.clone().into_bytes());
        self.mov_rsi_label(&sufl);
        self.mov_edx(suf.len() as i32);
        self.mov_edi(2);
        self.mov_eax(1);
        self.syscall();
        self.mov_edi(1);
        self.mov_eax(60); // exit(1)
        self.syscall();
    }

    /// ¿El tipo puede portar la forma flotante de un `Real`
    /// (exacto o union numerica con `Real`), tambien anidada en
    /// un contenedor? Acotado en profundidad.
    /// ¿El nodo (o un literal anidado dentro de el) puede traer
    /// un `none` vivo no literal (variable/lectura de presencia)?
    /// Para clasificar guardas de literales pareados hacia
    /// destinos planos: la copia de conversion los chequea en
    /// runtime por tag; la guarda del literal no debe rechazarlos
    /// rc 1 (el espec los acepta e imprime el `none`).
    /// Falla runtime de la guarda de un patron de `cases`: el
    /// valor literal no cabe en el tipo del scrutinee (el espec
    /// marca `guard` con subset3 "unknown" y `eval_node` lo
    /// aplica al evaluar el patron). Carga el valor en r9 y
    /// delega en `emit_dyn_fail` (sale con 1).
    fn emit_pat_dyn_fail(
        &mut self,
        v: &PatVal,
        guard_ty: &Ty,
        pat: &Node,
        aliases: &Aliases,
    ) {
        let pty = match v {
            PatVal::Int(_) => Ty::Base("Int".to_string()),
            PatVal::Real(_) => Ty::Base("Real".to_string()),
            PatVal::Bool(_) => Ty::Base("Bool".to_string()),
            PatVal::Text(_) => Ty::Base("Text".to_string()),
            PatVal::Bytes(_) => Ty::Base("Bytes".to_string()),
            PatVal::Atom(n) => Ty::Name(n.clone(), pat.line, pat.col),
        };
        match v {
            PatVal::Int(i) => self.movabs_r9_imm(*i),
            PatVal::Real(f) => self.movabs_r9_imm(f.to_bits() as i64),
            PatVal::Bool(b) => self.movabs_r9_imm(*b as i64),
            PatVal::Atom(n) => {
                let id = self.atom_id(n) as i64;
                self.movabs_r9_imm(id);
            }
            PatVal::Text(t) => {
                let tl = self.text_blob(t);
                self.mov_r9_label(&tl);
                self.b.extend(&[0x49, 0x83, 0xC1, 0x08]); // r9 = blob+8
            }
            PatVal::Bytes(bs) => {
                let bl = self.bytes_blob(bs);
                self.mov_r9_label(&bl);
                self.b.extend(&[0x49, 0x83, 0xC1, 0x08]); // r9 = blob+8
            }
        }
        register_print_ty(self, &pty, aliases);
        // el valor del patron Real es definitivamente flotante:
        // q_real_f (q_real discriminaria los bits de 0.0 como 0)
        let printer = match v {
            PatVal::Real(_) => "q_real_f".to_string(),
            _ => q_printer_for(&pty, aliases),
        };
        self.emit_dyn_fail(&printer, guard_ty, pat.line, aliases);
    }

    fn lit_presence_risk(
        n: &Node,
        frame: &Frame,
        aliases: &Aliases,
        depth: usize,
    ) -> bool {
        if depth > 8 {
            return false;
        }
        let direct = !matches!(n.kind, Kind::Lit(_))
            && (ty_admits_none(&n.src_ty_or_ty(), aliases)
                || ty_admits_none(&n.ty(), aliases)
                || ty_admits_none(&eff_ty(n, frame, aliases), aliases));
        if direct {
            return true;
        }
        match &n.kind {
            Kind::List { elems } => elems
                .iter()
                .any(|x| Self::lit_presence_risk(x, frame, aliases, depth + 1)),
            Kind::Map { pairs } => pairs.iter().any(|(_, v)| {
                Self::lit_presence_risk(v, frame, aliases, depth + 1)
            }),
            _ => false,
        }
    }

    fn real_bearing(t: &Ty, aliases: &Aliases, depth: usize) -> bool {
        if depth > 3 {
            return false;
        }
        if is_exact_real(t, aliases) || numeric_union_real(t, aliases) {
            return true;
        }
        match resolve(t, aliases) {
            Ty::List(et, ..) => Self::real_bearing(&et, aliases, depth + 1),
            Ty::Map(_, vt, ..) => {
                Self::real_bearing(&vt, aliases, depth + 1)
            }
            _ => false,
        }
    }

    fn emit_guard(
        &mut self,
        e: &Node,
        g: &Ty,
        frame: &Frame,
        ctx: &mut Ctx,
        aliases: &Aliases,
    ) -> Result<(), StaticError> {
        // Valor ausente contra un destino sin `none`: no
        // pertenece (fit_in del espec es False; rc 1). El literal
        // `none` lo decide en estatico; una lectura etiquetada,
        // por su tag en rcx (2 = ausente).
        let absent_end = self.label();
        self.b.extend(&[0x41, 0x31, 0xD2]); // xor r10d, r10d (marcador de ausencia)
        if !Self::ty_admits_none(g, aliases) {
            if matches!(e.kind, Kind::Lit(Lit::None_)) {
                self.mov_r9_rax();
                self.mov_rax_imm32(0);
                return Ok(());
            }
            if !ctx.in_pred && presence_tagged_reg(e, frame, aliases) {
                let present_l = self.label();
                self.b.extend(&[0x48, 0x83, 0xF9, 0x02]); // cmp rcx, 2
                self.jcc(5, &present_l); // jne: presente
                self.mov_r9_rax();
                self.mov_rax_imm32(0);
                self.b.extend(&[0x41, 0xBA, 0x02, 0x00, 0x00, 0x00]); // mov r10d, 2
                self.jmp(&absent_end);
                self.mark(&present_l);
            }
        }
        fn cap_elem(t: &Ty) -> Option<Ty> {
            match t {
                Ty::Shared(el, ..) | Ty::Permit(el, ..) => Some((**el).clone()),
                _ => None,
            }
        }
        fn chan_elem(t: &Ty) -> Option<Ty> {
            match t {
                Ty::Chan(el, ..) => Some((**el).clone()),
                _ => None,
            }
        }
        let src_t = resolve(&e.src_ty_or_ty(), aliases);
        let layout_t = resolve(&e.ty(), aliases);
        if !ctx.in_pred
            && !Self::ty_admits_none(g, aliases)
            && sentinel_presence_ty(
                &eff_ty(e, frame, aliases),
                aliases,
            )
        {
            // el centinela 0 ES el ausente en este layout: sin
            // tag en rcx que lo diga, manda el propio valor
            let present_l = self.label();
            self.b.extend(&[0x48, 0x85, 0xC0]); // test rax, rax
            self.jcc(5, &present_l); // jne: presente
            self.mov_r9_rax();
            self.mov_rax_imm32(0);
            self.b.extend(&[0x41, 0xBA, 0x02, 0x00, 0x00, 0x00]); // mov r10d, 2
            self.jmp(&absent_end);
            self.mark(&present_l);
        }
        let dst_t = resolve(g, aliases);
        if let (Some(se), Some(ge)) = (chan_elem(&src_t), chan_elem(&dst_t)) {
            // T-0032: con elemento origen `Any` el `Yes` de
            // `includes` no basta; la cola manda (caminata).
            if subset3(&se, &ge, aliases) == Trit::Yes
                && !matches!(resolve(&se, aliases), Ty::Any)
            {
                self.mov_r9_rax();
                self.mov_rax_imm32(1);
                return Ok(());
            }
            if subset3(&se, &ge, aliases) == Trit::No
                && subset3(&ge, &se, aliases) == Trit::No
            {
                // Elemento disjunto en ambos sentidos: solo pasa con
                // la cola vacia (canal[0]=cap [8]=len [16]=head
                // [24]=queue [64]=alloc [72]=tags o 0).
                self.mov_r9_rax(); // r9 = canal (lo restaura el llamador)
                self.load_mem(Reg::Rax, Reg::R9, 8); // len
                let empty_l = self.label();
                let end_l = self.label();
                self.test_rax();
                self.jcc(4, &empty_l); // je: cola vacia -> pasa
                self.mov_rax_imm32(0);
                self.jmp(&end_l);
                self.mark(&empty_l);
                self.mov_rax_imm32(1);
                self.mark(&end_l);
                return Ok(());
            }
            // Recorrer lo encolado contra el elemento destino:
            // [rsp]=i, [rsp+8]=canal (sin tocar rbp ni el marco).
            let loop_l = self.label();
            let true_l = self.label();
            let false_l = self.label();
            let end_l = self.label();
            self.mov_r9_rax();
            self.push_reg(Reg::R9); // canal
            self.mov_rax_imm32(0);
            self.push_rax(); // i = 0
            self.mark(&loop_l);
            self.load_mem(Reg::Rcx, Reg::Rsp, 8);
            self.load_mem(Reg::Rcx, Reg::Rcx, 8); // len
            self.load_mem(Reg::Rax, Reg::Rsp, 0); // i
            self.cmp_rr(Reg::Rax, Reg::Rcx);
            self.jcc(3, &true_l); // jae: i >= len
            // idx = (head + i) % alloc; rax = queue[idx]
            self.load_mem(Reg::Rax, Reg::Rsp, 8);
            self.load_mem(Reg::Rdx, Reg::Rax, 16); // head
            self.load_mem(Reg::Rax, Reg::Rsp, 0); // i
            self.add_rr(Reg::Rdx, Reg::Rax);
            self.mov_rr(Reg::Rax, Reg::Rdx);
            self.mov_ri32(Reg::Rdx, 0);
            self.load_mem(Reg::Rcx, Reg::Rsp, 8);
            self.load_mem(Reg::Rcx, Reg::Rcx, 64); // alloc
            self.b.extend(&[0x48, 0xF7, 0xF1]); // div rcx: resto en rdx
            self.b.extend(&[0x48, 0xC1, 0xE2, 0x03]); // shl rdx, 3
            self.load_mem(Reg::Rax, Reg::Rsp, 8);
            self.load_mem(Reg::Rcx, Reg::Rax, 24); // queue
            self.add_rr(Reg::Rcx, Reg::Rdx);
            self.load_mem(Reg::Rax, Reg::Rcx, 0); // valor encolado
            // tag real si el canal lleva cola de tags ([72]);
            // si no, por rango como siempre (rdx = idx*8 aun)
            let range_l = self.label();
            let tag_done = self.label();
            self.load_mem(Reg::Rcx, Reg::Rsp, 8);
            self.load_mem(Reg::Rcx, Reg::Rcx, 72);
            self.test_rr(Reg::Rcx, Reg::Rcx);
            self.jcc(4, &range_l); // je: sin cola de tags
            self.add_rr(Reg::Rcx, Reg::Rdx);
            self.load_mem(Reg::Rcx, Reg::Rcx, 0);
            self.jmp(&tag_done);
            self.mark(&range_l);
            self.emit_range_tag_rcx();
            self.mark(&tag_done);
            if matches!(resolve(&se, aliases), Ty::Any) {
                // T-0032: sin elemento origen concreto, un
                // escalar encolado contra un destino puntero
                // haria leer el heap por las ramas contenedor
                // de emit_fits_h (segfault): corte por clase
                // de puntero antes de entrar. El tag del valor
                // (en rcx, que emit_fits_h espera) se aparta en
                // la pila porque el chequeo usa rcx de scratch.
                // Destino escalar: la pista mezclada `Int|Text`
                // fuerza la discriminacion por clase (erased_mix)
                // en lugar del "pertenece" por construccion.
                let ge_r = resolve(&ge, aliases);
                let ge_ptr = matches!(
                    &ge_r,
                    Ty::Base(b) if matches!(b.as_str(), "Text" | "Bytes")
                ) || matches!(
                    &ge_r,
                    Ty::List(..) | Ty::Map(..) | Ty::Struct(..)
                        | Ty::Chan(..) | Ty::Shared(..)
                        | Ty::Permit(..) | Ty::Func(..)
                );
                if ge_ptr {
                    let ptr_l = self.label();
                    let notptr_l = self.label();
                    let cont_l = self.label();
                    self.push_reg(Reg::Rcx); // tag del valor
                    emit_ptr_class_jump(self, &ptr_l, &notptr_l, false);
                    self.mark(&ptr_l);
                    self.pop_reg(Reg::Rcx);
                    self.jmp(&cont_l);
                    self.mark(&notptr_l);
                    self.pop_reg(Reg::Rcx);
                    self.jmp(&false_l);
                    self.mark(&cont_l);
                }
                let mix_hint = Ty::union(
                    Ty::Base("Int".to_string()),
                    Ty::Base("Text".to_string()),
                );
                self.emit_fits_h(
                    Reg::Rax, &ge, Some(&mix_hint), Some(&se),
                    frame, ctx, aliases)?;
            } else {
                self.emit_fits_h(Reg::Rax, &ge, Some(&se), Some(&se), frame, ctx, aliases)?;
            }
            self.test_rax();
            self.jcc(4, &false_l); // je: no pertenece
            self.load_mem(Reg::Rax, Reg::Rsp, 0);
            self.add_ri32(Reg::Rax, 1);
            self.store_mem(Reg::Rsp, Reg::Rax, 0);
            self.jmp(&loop_l);
            self.mark(&true_l);
            self.pop_rax(); // i
            self.pop_reg(Reg::R9); // canal original
            self.mov_rax_imm32(1);
            self.jmp(&end_l);
            self.mark(&false_l);
            self.pop_rax();
            self.pop_reg(Reg::R9);
            self.mov_rax_imm32(0);
            self.mark(&end_l);
            return Ok(());
        }
        if let (Some(se), Some(ge)) = (cap_elem(&src_t), cap_elem(&dst_t)) {
            if subset3(&se, &ge, aliases) == Trit::Yes {
                self.mov_r9_rax();
                self.mov_rax_imm32(1);
                return Ok(());
            }
            if subset3(&se, &ge, aliases) == Trit::No
                && subset3(&ge, &se, aliases) == Trit::No
            {
                self.mov_r9_rax();
                self.mov_rax_imm32(0);
                return Ok(());
            }
            self.mov_r9_rax(); // handle original
            self.push_reg(Reg::R9);
            self.load_mem(Reg::Rax, Reg::R9, 0); // bloque
            self.load_mem(Reg::Rax, Reg::Rax, 0); // valor guardado
            self.emit_range_tag_rcx();
            let r = self.emit_fits_h(Reg::Rax, &ge, Some(&se), Some(&se), frame, ctx, aliases);
            self.pop_reg(Reg::R9); // restaura el handle en r9
            return r;
        }
        if guard_force_fail(e, g, frame, aliases) {
            // Valor constante disjunto o push con elemento disjunto:
            // la pertenencia falla siempre (rc 1 como el espec); el
            // mensaje sale por la via constante o por la impresora
            // de fallo de push, segun el caso. El `absent_end` se
            // marca aqui: el prologo de ausencia ya salto a el.
            self.mov_r9_rax();
            self.mov_rax_imm32(0);
            self.mark(&absent_end);
            return Ok(());
        }
        // rcx = tag de forma del candidato (lo apartan y
        // consumen los predicados `where` via cand_tag/pred_tag)
        self.emit_tag_for(e, frame, aliases);
        // La pista de layout del heap: en lecturas (variable,
        // indice, campo) el valor vive con el layout del tipo
        // declarado, no con el ensanchado del checker
        // (`[Bool|none]` ensancha a `[Bool]` y el walker leeria
        // el heap pareado a paso plano, dejando pasar un
        // `none` hacia `[Bool]`).
        let eff_t = eff_ty(e, frame, aliases);
        let hint_t = if matches!(
            e.kind,
            Kind::Var(_) | Kind::Index { .. } | Kind::Field { .. }
        ) {
            &eff_t
        } else {
            &src_t
        };
        let r = self.emit_fits_h(
            Reg::Rax, g, Some(hint_t), Some(&layout_t), frame, ctx, aliases,
        );
        self.mark(&absent_end);
        r
    }

    /// Como emit_fits, con el tipo estatico del valor como pista
    /// (`hint`): si el origen es una union con ramas de la otra clase
    /// de representacion (escalar/puntero), la pertenencia a un tipo
    /// base se discrimina por clase (T-0023). Sin pista (o sin mezcla
    /// de clases) manda la construccion: base = siempre 1, como antes.
    /// Los enteros >= 0x400000 fingen puntero a esa clase: es el precio
    /// de no llevar tags (la misma limitacion que T-0002).
    #[allow(clippy::too_many_arguments)]
    fn emit_fits_h(
        &mut self,
        src: Reg,
        t: &Ty,
        hint: Option<&Ty>,
        layout: Option<&Ty>,
        frame: &Frame,
        ctx: &mut Ctx,
        aliases: &Aliases,
    ) -> Result<(), StaticError> {
        let t = resolve(t, aliases);
        match src {
            Reg::R9 => {}
            Reg::Rax => self.mov_r9_rax(),
            _ => return Err(internal("emit_fits: registro no soportado")),
        }
        // El tag de forma del candidato (en rcx por convencion
        // de los llamadores) se aparta aqui: los brazos que
        // recursan sobre el mismo valor lo restauran desde el
        // slot antes de cada llamada; el brazo Where lo copia
        // a pred_tag para evaluar el predicado.
        self.store_rbp(frame.cand_tag, Reg::Rcx);
        // Clase estatica del valor incompatible con el destino
        // (`m: [Text: Real] = []`): fit_in del espec es False por
        // clase; sin esto el recorrido lee el heap con la forma
        // ajena (lista de 8 bytes como mapa) y se cae.
        let layout_mismatch = match (&t, layout) {
            (Ty::List(..), Some(l)) => {
                definite_other_container(l, aliases, true)
            }
            (Ty::Map(..), Some(l)) => {
                definite_other_container(l, aliases, false)
            }
            _ => false,
        };
        if layout_mismatch {
            self.mov_rax_imm32(0);
            return Ok(());
        }
        let false_l = self.label();
        let end_l = self.label();
        // Forma del candidato (tag en rcx, apartado en cand_tag):
        // un valor float-form (1) o ausente (2) nunca pertenece a
        // Int/Bool/Text/Bytes ni a tipos puntero (lista, mapa,
        // struct, canal, handles, funcion); un ausente tampoco a
        // Real. Sin estos cortes los brazos base daban
        // "pertenece" por construccion y un 1.5 cabia en un Int
        // o en un [Bool] (salida falsa; fit_in del espec decide
        // por forma). Un puntero legitimo nunca lleva tag 1/2:
        // el de los valores sin slot es por rango ( heap < 2^53).
        let reject_float = matches!(
            &t,
            Ty::Base(b) if matches!(b.as_str(), "Int" | "Bool" | "Text" | "Bytes")
        ) || matches!(
            &t,
            Ty::List(..)
                | Ty::Map(..)
                | Ty::Struct(..)
                | Ty::Chan(..)
                | Ty::Shared(..)
                | Ty::Permit(..)
                | Ty::Func(..)
        );
        let reject_absent =
            reject_float || matches!(&t, Ty::Base(b) if b == "Real");
        let done_l = self.label();
        if reject_float || reject_absent {
            let ok_l = self.label();
            let fail_l = self.label();
            if reject_float {
                self.b.extend(&[0x48, 0x83, 0xF9, 0x01]); // cmp rcx, 1
                self.jcc(4, &fail_l); // je: forma flotante
            }
            // El ausente cabe en Int (quirk de widen del espec:
            // `x: Int = v` y `[Int|none] -> [Int]` aceptan el
            // `none` vivo); en Bool/Text/Bytes/punteros/Real no.
            let absent_ok =
                matches!(&t, Ty::Base(b) if b == "Int");
            if !absent_ok {
                self.b.extend(&[0x48, 0x83, 0xF9, 0x02]); // cmp rcx, 2
                self.jcc(4, &fail_l); // je: ausente
            }
            self.jmp(&ok_l);
            self.mark(&fail_l);
            self.mov_rax_imm32(0);
            self.jmp(&done_l);
            self.mark(&ok_l);
        }
        match &t {
            Ty::Any => self.mov_rax_imm32(1),
            Ty::Never => self.mov_rax_imm32(0),
            Ty::Range { lo, hi, closed } => {
                // fit_in del espec: un float entero convierte
                // (2.0 cabe en 0..10 y el valor guardado sigue
                // siendo 2.0); un ausente (tag 2) nunca pertenece.
                let int_l = self.label();
                let cmps_l = self.label();
                self.b.extend(&[0x48, 0x83, 0xF9, 0x02]); // cmp rcx, 2
                self.jcc(4, &false_l); // je: ausente
                self.b.extend(&[0x48, 0x83, 0xF9, 0x03]); // cmp rcx, 3
                self.jcc(4, &false_l); // je: forma Bool (T-0028)
                self.b.extend(&[0x48, 0x83, 0xF9, 0x01]); // cmp rcx, 1
                self.jcc(5, &int_l); // jne: forma entera
                self.mov_rax_r9();
                self.b.extend(&[0x66, 0x48, 0x0F, 0x6E, 0xC0]); // movq xmm0, rax
                self.b.extend(&[0xF2, 0x48, 0x0F, 0x2C, 0xC0]); // cvttsd2si rax, xmm0
                self.b.extend(&[0xF2, 0x48, 0x0F, 0x2A, 0xC8]); // cvtsi2sd xmm1, rax
                self.b.extend(&[0x66, 0x0F, 0x2F, 0xC1]); // comisd xmm0, xmm1
                self.jcc(10, &false_l); // jp: NaN no convierte
                self.jcc(5, &false_l); // jne: no es entero exacto
                self.jmp(&cmps_l);
                self.mark(&int_l);
                self.mov_rax_r9();
                self.mark(&cmps_l);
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
            Ty::Base(b) if b == "Real" => {
                // pertenece todo numeral (entero o float); un puntero
                // a la imagen [<BASE..heap) no. Los bits de un float
                // normal quedan sobre el heap; los de un subnormal
                // bajo BASE (residual sin tags, T-0002). Un tag
                // flotante manda sobre la clase: un puntero
                // legitimo nunca lleva tag 1.
                let bool_l = self.label();
                let fin_l = self.label();
                self.b.extend(&[0x48, 0x83, 0xF9, 0x03]); // cmp rcx, 3
                self.jcc(4, &bool_l); // je: forma Bool (T-0028): no es Real
                let ok_l = self.label();
                let ptr_l = self.label();
                self.b.extend(&[0x48, 0x83, 0xF9, 0x01]); // cmp rcx, 1
                self.jcc(4, &ok_l); // je: forma flotante etiquetada
                self.mov_rax_r9();
                // puntero legitimo (rodata o heap asignado) no
                // es numeral; el resto (escalar chico o entero
                // grande sobre el heap) si pertenece
                emit_ptr_class_jump(self, &ptr_l, &ok_l, false);
                self.mark(&ptr_l);
                self.mov_rax_imm32(0);
                self.jmp(&end_l);
                self.mark(&ok_l);
                self.mov_rax_imm32(1);
                self.mark(&end_l);
                self.jmp(&fin_l);
                self.mark(&bool_l);
                self.mov_rax_imm32(0);
                self.mark(&fin_l);
            }
            Ty::Base(b) if b == "Int" || b == "Bool" || b == "Text"
                || b == "Bytes" => {
                // T-0023: discriminacion por clase solo con pista de
                // union mezclada (escalar <-> puntero). Bool/Real
                // comparten clase con Int: sin discriminador posible.
                // Pista exacta Bool <-> Int: el tipo estatico del
                // origen ya decide (un Bool no es un Int); la guarda
                // falla siempre, como el espec (rc 1).
                let hint_es = |nom: &str| {
                    matches!(hint, Some(h)
                        if matches!(resolve(h, aliases), Ty::Base(ref hb) if hb == nom))
                };
                if (b.as_str() == "Int" && hint_es("Bool"))
                    || (b.as_str() == "Bool" && hint_es("Int"))
                {
                    self.mov_rax_imm32(0);
                } else if b.as_str() == "Bool" {
                // T-0028: tag 3 = forma Bool (cabe siempre); con
                // pista Bool+escalar un tag 0 es Int (no cabe);
                // sin pista decide el payload 0/1 como hasta ahora
                let fits_l = self.label();
                let pay_l = self.label();
                self.load_rbp(frame.cand_tag, Reg::Rcx);
                self.b.extend(&[0x48, 0x83, 0xF9, 0x03]); // cmp rcx, 3
                self.jcc(4, &fits_l); // je: forma Bool
                if hint.map_or(false, |h| bool_scalar_mix(h, aliases)) {
                    self.mov_rax_imm32(0);
                    self.jmp(&end_l);
                }
                self.jmp(&pay_l);
                self.mark(&fits_l);
                self.mov_rax_imm32(1);
                self.jmp(&end_l);
                self.mark(&pay_l);
                // el pre-chequeo ya descarto float/ausente: quedan
                // los payloads 0/1 (un Int 5 etiquetado entero no
                // es un Bool; fit_in exige bool de verdad)
                let f_l = self.label();
                self.mov_rax_r9();
                self.cmp_rax_imm(0);
                self.jcc(12, &f_l); // jl: negativo
                self.cmp_rax_imm(1);
                self.jcc(15, &f_l); // jg: mayor que true
                self.mov_rax_imm32(1);
                self.jmp(&end_l);
                self.mark(&f_l);
                self.mov_rax_imm32(0);
                self.mark(&end_l);
                } else {
                if matches!(b.as_str(), "Int" | "Text" | "Bytes") {
                    // T-0028: un candidato con tag 3 es Bool; no
                    // pertenece a Int/Text/Bytes aunque el payload
                    // sea 0/1 (fit_in del espec por forma)
                    let notbool_l = self.label();
                    self.load_rbp(frame.cand_tag, Reg::Rcx);
                    self.b.extend(&[0x48, 0x83, 0xF9, 0x03]); // cmp rcx, 3
                    self.jcc(5, &notbool_l); // jne: no es Bool
                    self.mov_rax_imm32(0);
                    self.jmp(&end_l);
                    self.mark(&notbool_l);
                }
                let want_ptr = matches!(b.as_str(), "Text" | "Bytes");
                let mixed = hint.map(|h| {
                    erased_mix(h, aliases, want_ptr)
                }).unwrap_or(false);
                // clase dinamica exacta (T-0028 etapa C): si la
                // pista admite punteros de otra clase, el rango de
                // puntero no basta (`[1]` no es un Text aunque sea
                // puntero): hay que leer la palabra de clase
                let want_cls: u8 = match b.as_str() {
                    "Text" => 1,
                    "Bytes" => 3,
                    _ => 0,
                };
                let class_check = want_cls != 0
                    && hint.map(|h| hint_other_class(h, aliases, want_cls))
                        .unwrap_or(false);
                if (mixed || class_check) && matches!(b.as_str(), "Int" | "Text" | "Bytes") {
                    // clase por rangos de puntero (no solo >= BASE):
                    // un entero etiquetado >= 2^53 no es un puntero
                    // valido y debe caber en Int; uno chico en la
                    // imagen no debe colar como Text
                    let admit_stack = hint
                        .map(|h| {
                            union_members(h, aliases, false)
                                .iter()
                                .any(|m| {
                                    matches!(
                                        resolve(m, aliases),
                                        Ty::Struct(_)
                                    )
                                })
                        })
                        .unwrap_or(false);
                    let ptr_l = self.label();
                    let sc_l = self.label();
                    self.mov_rax_r9();
                    emit_ptr_class_jump(self, &ptr_l, &sc_l, admit_stack);
                    self.mark(&sc_l);
                    self.mov_rax_imm32(if want_ptr { 0 } else { 1 });
                    self.jmp(&end_l);
                    self.mark(&ptr_l);
                    if class_check {
                        let okc_l = self.label();
                        self.cmp_rax_imm(STACK_FLOOR as i64);
                        self.jcc(3, &sc_l); // jae: struct de pila -> no es Text/Bytes
                        self.b.extend(&[0x48, 0x8B, 0x48, 0xF8]); // mov rcx, [rax-8] (clase)
                        self.b.extend(&[0x48, 0x81, 0xE1, 0xFF, 0x00, 0x00, 0x00]); // and rcx, 0xFF
                        self.b.extend(&[0x48, 0x83, 0xF9, want_cls]); // cmp rcx, clase destino
                        self.jcc(4, &okc_l); // je: clase destino
                        self.jmp(&sc_l); // otra clase: no pertenece
                        self.mark(&okc_l);
                        self.mov_rax_imm32(1);
                    } else {
                        self.mov_rax_imm32(if want_ptr { 1 } else { 0 });
                    }
                    self.mark(&end_l);
                } else {
                    self.mov_rax_imm32(1)
                }
                }
                // convergencia del brazo (rax = pertenece): las
                // rutas que saltan a `end_l` aterrizan aqui
                self.mark(&end_l);
            }
            Ty::None_ => {
                // solo el centinela (payload 0) con tag no
                // flotante: un 0.0 (tag 1, bits 0) no es none
                let f_l = self.label();
                self.b.extend(&[0x48, 0x83, 0xF9, 0x01]); // cmp rcx, 1
                self.jcc(4, &f_l); // je: forma flotante
                self.mov_rax_r9();
                self.cmp_rax_imm(0);
                self.jcc(5, &f_l); // jne: no es el centinela
                self.mov_rax_imm32(1);
                self.jmp(&end_l);
                self.mark(&f_l);
                self.mov_rax_imm32(0);
                self.mark(&end_l);
            }
            // Chan/Shared/Permit (RFC 0007): el valor nace de su unico
            // constructor (channel/shared/permit) ya chequeado; como en
            // Base, la pertenencia se da por construccion
            Ty::Chan(_, ..) | Ty::Shared(_, ..) | Ty::Permit(_, ..) | Ty::Func(..) => {
                let mixed = hint.map(|h| erased_mix(h, aliases, true))
                    .unwrap_or(false);
                let want_cls: u8 = match &t {
                    Ty::Func(..) => 6,
                    Ty::Chan(..) => 7,
                    _ => 0,
                };
                let class_check = want_cls != 0
                    && hint.map(|h| hint_other_class(h, aliases, want_cls))
                        .unwrap_or(false);
                if mixed || class_check {
                    let ok_l = self.label();
                    self.mov_rax_r9();
                    emit_ptr_class_jump(self, &ok_l, &false_l, false);
                    self.mark(&ok_l);
                    if class_check {
                        let okc_l = self.label();
                        self.b.extend(&[0x48, 0x8B, 0x48, 0xF8]); // mov rcx, [rax-8] (clase)
                        self.b.extend(&[0x48, 0x81, 0xE1, 0xFF, 0x00, 0x00, 0x00]); // and rcx, 0xFF
                        self.b.extend(&[0x48, 0x83, 0xF9, want_cls]); // cmp rcx, clase destino
                        self.jcc(4, &okc_l); // je: clase destino
                        self.mov_rax_imm32(0);
                        self.jmp(&end_l);
                        self.mark(&okc_l);
                    }
                    self.mov_rax_imm32(1);
                    self.jmp(&end_l);
                    self.mark(&false_l);
                    self.mov_rax_imm32(0);
                    self.mark(&end_l);
                } else {
                    self.mov_rax_imm32(1)
                }
            }
            Ty::Union(x, y) => {
                let try_b = self.label();
                self.emit_fits_h(Reg::R9, x, hint, layout, frame, ctx, aliases)?;
                self.test_rax();
                self.jcc(4, &try_b); // je: probar la otra rama
                self.jmp(&end_l);
                self.mark(&try_b);
                self.load_rbp(frame.cand_tag, Reg::Rcx);
                self.emit_fits_h(Reg::R9, y, hint, layout, frame, ctx, aliases)?;
                self.test_rax();
                self.jcc(4, &false_l);
                self.jmp(&end_l);
                self.mark(&false_l);
                self.mov_rax_imm32(0);
                self.mark(&end_l);
            }
            Ty::Inter(x, y) => {
                self.emit_fits_h(Reg::R9, x, hint, layout, frame, ctx, aliases)?;
                self.test_rax();
                self.jcc(4, &false_l);
                self.load_rbp(frame.cand_tag, Reg::Rcx);
                self.emit_fits_h(Reg::R9, y, hint, layout, frame, ctx, aliases)?;
                self.test_rax();
                self.jcc(4, &false_l);
                self.mov_rax_imm32(1);
                self.jmp(&end_l);
                self.mark(&false_l);
                self.mov_rax_imm32(0);
                self.mark(&end_l);
            }
            Ty::Where { base, pred, .. } => {
                // El tag del candidato va a su slot ANTES del
                // fits base (que puede pisar cand_tag con tags
                // de elementos); el predicado lo lee de ahi.
                self.load_rbp(frame.cand_tag, Reg::Rax);
                self.store_rbp(frame.pred_tag, Reg::Rax);
                self.emit_fits_h(Reg::R9, base, hint, layout, frame, ctx, aliases)?;
                self.test_rax();
                self.jcc(4, &false_l);
                self.store_rbp(frame.pred, Reg::R9);
                let saved = ctx.in_pred;
                ctx.in_pred = true;
                // El candidato vive en r9 durante todo el
                // guard: un predicado por la ruta etiquetada lo
                // pisaria (pop_operands_with_tags usa r9/r8). El
                // slot del tag se preserva igual: un `in` dentro
                // del predicado podria pisarlo con su candidato.
                self.b.extend(&[0xFF, 0xB5]); // push [pred_tag] (disp32)
                self.b.extend(&frame.pred_tag.to_le_bytes());
                self.b.extend(&[0x41, 0x51]); // push r9
                let r = self.emit(pred, frame, ctx, aliases);
                ctx.in_pred = saved;
                r?;
                self.pop_rax(); // resultado del predicado
                self.b.extend(&[0x41, 0x59]); // pop r9 (candidato)
                self.mov_rr(Reg::R10, Reg::Rax);
                self.pop_rax(); // tag guardado
                self.store_rbp(frame.pred_tag, Reg::Rax);
                self.mov_rr(Reg::Rax, Reg::R10);
                self.test_rax();
                self.jcc(4, &false_l);
                self.mov_rax_imm32(1);
                self.jmp(&end_l);
                self.mark(&false_l);
                self.mov_rax_imm32(0);
                self.mark(&end_l);
            }
            Ty::List(elem, ..) => {
                // valor nulo (none vivo de una union `T | none`):
                // no es una lista; la rama `none` lo cubre
                let nz_l = self.label();
                self.mov_rax_r9();
                self.test_rax();
                self.jcc(5, &nz_l); // jne: hay puntero
                self.mov_rax_imm32(0);
                self.jmp(&end_l);
                self.mark(&nz_l);
                // clase dinamica (T-0028 etapa C): sin pista de
                // layout concluyente, un puntero ajeno se lee como
                // [len][e0..] y la pertenencia sale falsa
                if hint.map(|h| hint_other_class(h, aliases, 2)).unwrap_or(false) {
                    let bad_l = self.label();
                    let okc_l = self.label();
                    self.mov_rax_r9();
                    self.cmp_rax_imm(STACK_FLOOR as i64);
                    self.jcc(3, &bad_l); // jae: pila -> no es lista
                    self.b.extend(&[0x48, 0x8B, 0x48, 0xF8]); // mov rcx, [rax-8] (clase)
                    self.b.extend(&[0x48, 0x81, 0xE1, 0xFF, 0x00, 0x00, 0x00]); // and rcx, 0xFF
                    self.b.extend(&[0x48, 0x83, 0xF9, 2]); // cmp rcx, clase destino
                    self.jcc(4, &okc_l); // je: clase List
                    self.mark(&bad_l);
                    self.mov_rax_imm32(0);
                    self.jmp(&end_l);
                    self.mark(&okc_l);
                }
                // T-0023: recorrer [len][e0..] probando cada elemento
                // contra elem. [rsp]=i, [rsp+8]=ptr (r9 se restaura al
                // salir: el contrato de emit_fits preserva R9).
                let loop_l = self.label();
                let true_l = self.label();
                let false_l = self.label();
                self.push_reg(Reg::R9); // ptr
                self.mov_rax_imm32(0);
                self.push_rax(); // i = 0
                self.mark(&loop_l);
                self.load_mem(Reg::Rcx, Reg::Rsp, 8);
                self.load_mem(Reg::Rcx, Reg::Rcx, 0); // len
                self.load_mem(Reg::Rax, Reg::Rsp, 0); // i
                self.cmp_rr(Reg::Rax, Reg::Rcx);
                self.jcc(3, &true_l); // jae: i >= len -> pertenece
                self.load_mem(Reg::Rcx, Reg::Rsp, 8); // ptr
                self.load_mem(Reg::Rax, Reg::Rsp, 0); // i
                // paso segun el layout real del valor (pareada si
                // el elemento es Real exacto: se saltan los tags)
                // El heap del candidato sigue el layout de su
                // tipo origen (una variable/lamada pareada), no
                // el destino plano: fuera de un literal en
                // construccion (in_guard_lit), la pista manda.
                // Dentro del literal el heap ya va en layout
                // destino y manda layout.
                let paired_walk = layout
                    .map(|l| list_paired(l, aliases))
                    .unwrap_or(false)
                    || (!ctx.in_guard_lit
                        && hint.map_or(false, |h| {
                            list_paired(h, aliases)
                        }));
                self.b.extend(&[0x48, 0xC1, 0xE0, if paired_walk { 0x04 } else { 0x03 }]); // shl rax, 3|4
                self.add_rr(Reg::Rcx, Reg::Rax);
                self.load_mem(Reg::Rax, Reg::Rcx, 8); // elemento i
                if paired_walk && is_int_target(elem, aliases) {
                    // con tag flotante el elemento no es Int: el
                    // tag va tras el payload ([rcx+16]); el
                    // ausente (2) si cabe en Int (quirk) y lo
                    // decide la recursion escalar
                    self.b.extend(&[0x48, 0x83, 0x79, 0x10, 0x01]); // cmp qword [rcx+16], 1
                    self.jcc(4, &false_l); // je: forma flotante
                }
                if paired_walk {
                    self.load_mem(Reg::Rcx, Reg::Rcx, 16); // tag del elemento
                } else {
                    self.emit_range_tag_rcx();
                }
                let eh = hint.and_then(|h| list_elem_hint(h, aliases));
                let lh = layout.and_then(|h| list_elem_hint(h, aliases));
                self.emit_fits_h(
                    Reg::Rax, elem, eh.as_ref(), lh.as_ref(), frame, ctx,
                    aliases,
                )?;
                self.test_rax();
                self.jcc(4, &false_l); // je: un elemento no pertenece
                self.load_mem(Reg::Rax, Reg::Rsp, 0);
                self.add_ri32(Reg::Rax, 1);
                self.store_mem(Reg::Rsp, Reg::Rax, 0);
                self.jmp(&loop_l);
                self.mark(&true_l);
                self.pop_rax(); // i
                self.pop_reg(Reg::R9); // ptr original
                self.mov_rax_imm32(1);
                self.jmp(&end_l);
                self.mark(&false_l);
                self.pop_rax();
                self.pop_reg(Reg::R9);
                self.mov_rax_imm32(0);
                self.mark(&end_l);
            }
            Ty::Map(k, v, ..) => {
                // valor nulo (none vivo): no es un mapa (ver List)
                let nz_l = self.label();
                self.mov_rax_r9();
                self.test_rax();
                self.jcc(5, &nz_l); // jne: hay puntero
                self.mov_rax_imm32(0);
                self.jmp(&end_l);
                self.mark(&nz_l);
                // clase dinamica (T-0028 etapa C): como en List
                if hint.map(|h| hint_other_class(h, aliases, 5)).unwrap_or(false) {
                    let bad_l = self.label();
                    let okc_l = self.label();
                    self.mov_rax_r9();
                    self.cmp_rax_imm(STACK_FLOOR as i64);
                    self.jcc(3, &bad_l); // jae: pila -> no es mapa
                    self.b.extend(&[0x48, 0x8B, 0x48, 0xF8]); // mov rcx, [rax-8] (clase)
                    self.b.extend(&[0x48, 0x81, 0xE1, 0xFF, 0x00, 0x00, 0x00]); // and rcx, 0xFF
                    self.b.extend(&[0x48, 0x83, 0xF9, 5]); // cmp rcx, clase destino
                    self.jcc(4, &okc_l); // je: clase Map
                    self.mark(&bad_l);
                    self.mov_rax_imm32(0);
                    self.jmp(&end_l);
                    self.mark(&okc_l);
                }
                // pertenencia par a par: clave contra k, valor
                // contra v (como List, con paso de 16 por par, o 24
                // si el valor va pareado segun el layout real;
                // la clave pareada llega en r9? no: se lee del
                // layout).
                let paired_walk = layout
                    .map(|l| map_paired(l, aliases))
                    .unwrap_or(false)
                    || (!ctx.in_guard_lit
                        && hint.map_or(false, |h| {
                            map_paired(h, aliases)
                        }));
                let paired_walk_k = layout
                    .map(|l| match resolve(l, aliases) {
                        Ty::Map(k2, ..) => map_key_paired(&k2, aliases),
                        _ => false,
                    })
                    .unwrap_or(false)
                    || (!ctx.in_guard_lit
                        && hint.map_or(false, |h| {
                            match resolve(h, aliases) {
                                Ty::Map(k2, ..) => {
                                    map_key_paired(&k2, aliases)
                                }
                                _ => false,
                            }
                        }));
                let stride_walk = map_stride(paired_walk, paired_walk_k);
                let key_layout = layout.and_then(|l| {
                    match resolve(l, aliases) {
                        Ty::Map(k2, _, ..) => Some((*k2).clone()),
                        _ => None,
                    }
                });
                let val_layout = layout.and_then(|l| {
                    match resolve(l, aliases) {
                        Ty::Map(_, v2, ..) => Some((*v2).clone()),
                        _ => None,
                    }
                });
                // pistas clave/valor como en List: sin ellas el
                // brazo Base no discrimina el centinela 0 de un
                // `Text | none` contra un destino `Text` pelon
                let key_hint = hint.and_then(|h| {
                    match resolve(h, aliases) {
                        Ty::Map(k2, ..) => Some((*k2).clone()),
                        _ => None,
                    }
                });
                let val_hint = hint.and_then(|h| {
                    match resolve(h, aliases) {
                        Ty::Map(_, v2, ..) => Some((*v2).clone()),
                        _ => None,
                    }
                });
                self.emit_resolve_map(Reg::R9); // mapa vigente
                let loop_l = self.label();
                let true_l = self.label();
                let false_l = self.label();
                self.push_reg(Reg::R9); // ptr
                self.mov_rax_imm32(0);
                self.push_rax(); // i = 0
                self.mark(&loop_l);
                self.load_mem(Reg::Rcx, Reg::Rsp, 8);
                self.load_mem(Reg::Rcx, Reg::Rcx, 16); // n = [ptr+16]
                self.load_mem(Reg::Rax, Reg::Rsp, 0); // i
                self.cmp_rr(Reg::Rax, Reg::Rcx);
                self.jcc(3, &true_l); // jae: i >= n -> pertenece
                for (disp, ct, cl, ch) in [
                    (24i32, &**k, key_layout.as_ref(), key_hint.as_ref()),
                    (32i32, &**v, val_layout.as_ref(), val_hint.as_ref()),
                ] {
                    // [ptr + disp + paso*i] -> rax
                    self.load_mem(Reg::Rax, Reg::Rsp, 0); // i
                    emit_stride_i(self, Reg::Rax, Reg::Rcx, stride_walk);
                    self.load_mem(Reg::Rcx, Reg::Rsp, 8); // ptr
                    self.b.extend(&[0x48, 0x01, 0xC8]); // add rax, rcx
                    self.b.extend(&[0x48, 0x83, 0xC0, disp as u8]);
                    if disp == 32
                        && paired_walk
                        && is_int_target(ct, aliases)
                    {
                        // valor con tag flotante no es Int (el
                        // ausente cabe en Int: decide la recursion)
                        self.b.extend(&[0x48, 0x83, 0x78, 0x08, 0x01]); // cmp qword [rax+8], 1
                        self.jcc(4, &false_l); // je: forma flotante
                    }
                    let mut key_skip_l: Option<String> = None;
                    if disp == 24 && paired_walk_k {
                        // ktag a +16|24 desde el slot de la clave
                        let kt_off: i32 = if paired_walk { 24 } else { 16 };
                        if is_int_target(ct, aliases) {
                            // clave con tag flotante no es Int
                            self.b.extend(&[0x48, 0x83, 0x78, kt_off as u8, 0x01]); // cmp qword [rax+kt], 1
                            self.jcc(4, &false_l); // je: forma flotante
                        }
                        self.b.extend(&[0x48, 0x8B, 0x48, kt_off as u8]); // mov rcx,[rax+kt]
                        // clave ausente: en el espec la clave
                        // `none` cabe en cualquier destino plano
                        // (se imprime tal cual); no se recursa
                        let sk = self.label();
                        self.b.extend(&[0x48, 0x83, 0xF9, 0x02]); // cmp rcx, 2
                        self.jcc(4, &sk); // je: clave ausente
                        key_skip_l = Some(sk);
                    } else if paired_walk && disp == 32 {
                        self.load_mem(Reg::Rcx, Reg::Rax, 8); // tag del valor
                    }
                    self.b.extend(&[0x48, 0x8B, 0x00]); // mov rax, [rax]
                    if !(paired_walk && disp == 32)
                        && !(disp == 24 && paired_walk_k)
                    {
                        self.emit_range_tag_rcx();
                    }
                    let ct: &Ty = ct;
                    self.emit_fits_h(
                        Reg::Rax,
                        ct,
                        ch,
                        cl,
                        frame,
                        ctx,
                        aliases,
                    )?;
                    self.test_rax();
                    self.jcc(4, &false_l); // je: par no pertenece
                    if let Some(sk) = &key_skip_l {
                        self.mark(sk);
                    }
                }
                self.load_mem(Reg::Rax, Reg::Rsp, 0);
                self.add_ri32(Reg::Rax, 1);
                self.store_mem(Reg::Rsp, Reg::Rax, 0);
                self.jmp(&loop_l);
                self.mark(&true_l);
                self.pop_rax(); // i
                self.pop_reg(Reg::R9); // ptr original
                self.mov_rax_imm32(1);
                self.jmp(&end_l);
                self.mark(&false_l);
                self.pop_rax();
                self.pop_reg(Reg::R9);
                self.mov_rax_imm32(0);
                self.mark(&end_l);
            }
            Ty::Struct(tfields) => {
                // pista de layout no-struct: la clase no casa
                // (fit_in False); sin pista, el layout destino.
                // Esto va antes que cualquier salto a `end_l`:
                // los retornos tempranos no la dejan marcada.
                let src_fields = match layout {
                    Some(l) => struct_fields_of_ty(l, aliases),
                    None => Some(tfields.clone()),
                };
                let src_fields = match src_fields {
                    Some(f) => f,
                    None => {
                        self.mov_rax_imm32(0);
                        self.jmp(&done_l);
                        Vec::new()
                    }
                };
                if src_fields.len() != tfields.len() {
                    // aridades distintas: nunca pertenece
                    self.mov_rax_imm32(0);
                    self.jmp(&done_l);
                }
                // valor nulo (none vivo de una union): no es struct
                let nz_l = self.label();
                self.mov_rax_r9();
                self.test_rax();
                self.jcc(5, &nz_l); // jne: hay puntero
                self.mov_rax_imm32(0);
                self.jmp(&end_l);
                self.mark(&nz_l);
                // clase: un escalar chico no es un struct (la
                // pista de layout puede mentir cuando el literal
                // se re-tipa al declarado: `[P] = [1]`; sin este
                // chequeo el id se lee de la direccion 1)
                let ptr_l = self.label();
                let sc_l = self.label();
                self.mov_rax_r9();
                // el despacho por clase admite la pila (los
                // structs pueden vivir en slots)
                emit_ptr_class_jump(self, &ptr_l, &sc_l, true);
                self.mark(&sc_l);
                self.mov_rax_imm32(0);
                self.jmp(&end_l);
                self.mark(&ptr_l);
                // clase dinamica (T-0028 etapa C): el id nominal
                // de una palabra ajena (el len de una lista) puede
                // colar por coincidencia; en heap la clase manda
                if hint.map(|h| hint_other_class(h, aliases, 4)).unwrap_or(false) {
                    let okc_l = self.label();
                    self.cmp_rax_imm(STACK_FLOOR as i64);
                    self.jcc(3, &okc_l); // jae: struct en pila, manda el id
                    self.b.extend(&[0x48, 0x8B, 0x48, 0xF8]); // mov rcx, [rax-8] (clase)
                    self.b.extend(&[0x48, 0x81, 0xE1, 0xFF, 0x00, 0x00, 0x00]); // and rcx, 0xFF
                    self.b.extend(&[0x48, 0x83, 0xF9, 4]); // cmp rcx, clase destino
                    self.jcc(4, &okc_l); // je: clase Struct
                    self.mov_rax_imm32(0);
                    self.jmp(&end_l);
                    self.mark(&okc_l);
                }
                // identidad nominal: la palabra 0 debe ser el id
                // de un constructor con esta misma forma (una
                // lista/mapa/otro struct no cuela por el hueco de
                // clase, T-0002). Sin grupo (struct anonimo sin
                // alias) no hay ids que exigir.
                let tkey = ty_key(
                    &Ty::Struct(tfields.clone()),
                    aliases,
                    &mut std::collections::HashSet::new(),
                );
                let mut group_ids: Vec<i64> = Vec::new();
                let mut alias_names: Vec<String> =
                    aliases.keys().cloned().collect();
                alias_names.sort();
                for n in &alias_names {
                    let nt = Ty::Name(n.clone(), 0, 0);
                    if matches!(resolve(&nt, aliases), Ty::Struct(_))
                        && ty_key(
                            &nt,
                            aliases,
                            &mut std::collections::HashSet::new(),
                        ) == tkey
                    {
                        group_ids.push(self.ctor_id(n));
                    }
                }
                if !group_ids.is_empty() {
                    let id_ok = self.label();
                    self.load_mem(Reg::Rax, Reg::R9, 0); // id nominal
                    for id in &group_ids {
                        self.b.extend(&[0x48, 0x3D]); // cmp rax, id
                        self.b.extend(&(*id as i32).to_le_bytes());
                        self.jcc(4, &id_ok); // je: constructor del grupo
                    }
                    self.mov_rax_imm32(0);
                    self.jmp(&end_l);
                    self.mark(&id_ok);
                }
                let (src_layout, _) = struct_layout(&src_fields, aliases);
                let f_l = self.label();
                self.push_reg(Reg::R9); // ptr
                for (i, (_, ft)) in tfields.iter().enumerate() {
                    let (off, paired) = src_layout
                        .get(i)
                        .copied()
                        .unwrap_or((8 + 8 * i as i32, false));
                    self.load_mem(Reg::Rax, Reg::Rsp, 0); // ptr
                    if paired && is_int_target(ft, aliases) {
                        // tag flotante en el campo: no es Int
                        if (-128..=127).contains(&(off + 8)) {
                            self.b.extend(&[0x48, 0x83, 0x78, (off + 8) as u8, 0x00]); // cmp qword [rax+off+8], 0
                        } else {
                            self.b.extend(&[0x48, 0x83, 0xB8]); // cmp qword [rax+off32], 0
                            self.b.extend(&(off + 8).to_le_bytes());
                            self.b.push(0x00);
                        }
                        self.jcc(5, &f_l); // jne: forma flotante
                    }
                    if paired {
                        self.load_mem(Reg::Rcx, Reg::Rax, off + 8); // tag del campo
                    }
                    if (-128..=127).contains(&off) {
                        self.b.extend(&[0x48, 0x8B, 0x40, off as u8]); // mov rax,[rax+off]
                    } else {
                        self.b.extend(&[0x48, 0x8B, 0x80]); // mov rax,[rax+off32]
                        self.b.extend(&off.to_le_bytes());
                    }
                    if !paired {
                        self.emit_range_tag_rcx();
                    }
                    let fh = src_fields
                        .get(i)
                        .map(|(_, t)| t.clone());
                    self.emit_fits_h(
                        Reg::Rax,
                        ft,
                        fh.as_ref(),
                        fh.as_ref(),
                        frame,
                        ctx,
                        aliases,
                    )?;
                    self.test_rax();
                    self.jcc(4, &f_l); // je: campo no pertenece
                }
                self.pop_reg(Reg::R9); // ptr original
                self.mov_rax_imm32(1);
                self.jmp(&end_l);
                self.mark(&f_l);
                self.pop_reg(Reg::R9);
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
        self.mark(&done_l);
        Ok(())
    }
}

/// Forma borrada de un tipo para la igualdad por contenido: los
/// operadores ==/<> despachan por forma estatica (los valores no
/// llevan tag). Una union cuyas ramas comparten forma colapsa a esa
/// forma ([[1,2],[3]] tambien compara); el resto es Dyn y se rechaza
/// en compilacion en vez de comparar punteros a ciegas.
#[derive(Clone, PartialEq)]
enum EqShape {
    Int,
    Real,
    Bool,
    Text,
    Bytes,
    Atom,
    None,
    Never,
    /// (elemento, lista pareada [Real] exacta)
    List(Box<EqShape>, bool),
    /// (clave, valor, valor pareado [Real] exacto, clave pareada)
    Map(Box<EqShape>, Box<EqShape>, bool, bool),
    /// (nombre, forma, campo pareado [Real exacto])
    Struct(String, Vec<(String, EqShape, bool)>),
    /// Presencia en contenedor (`T | none` como elemento, clave o
    /// campo): el tag pareado vale 2 = ausente; presente compara
    /// como la forma base. Solo a profundidad > 0 (los escalares
    /// van por la ruta etiquetada de emit_eq).
    Pres(Box<EqShape>),
    /// Union mixta escalar+puntero despachable por clase (la
    /// misma discriminacion por rangos de la impresora mixta):
    /// (clase escalar, forma de la rama puntero). En runtime: si
    /// ambos payloads son de la clase escalar comparan como
    /// escalares (crudo, o numerico si alguna rama es `Real`);
    /// si ambos son puntero, recursa con las formas puntero; si
    /// difieren, distintos. Mismo agujero de rangos que la
    /// impresora: un entero con bits en rango de heap/codigo
    /// finge puntero (limitacion T-0029).
    Mix(Box<EqShape>, Box<EqShape>),
    Dyn,
}

/// Partes (escalar, puntero) de una forma para la comparacion
/// mixta: un lado `Mix` aporta ambas; un escalar pelon solo la
/// escalar; un puntero pelon solo la puntero.
fn mix_parts(s: &EqShape) -> (Option<EqShape>, Option<EqShape>) {
    match s {
        EqShape::Mix(sc, pt) => (Some((**sc).clone()), Some((**pt).clone())),
        EqShape::Int
        | EqShape::Bool
        | EqShape::Real
        | EqShape::None
        | EqShape::Atom
        | EqShape::Never => (Some(s.clone()), None),
        _ => (None, Some(s.clone())),
    }
}

/// Nombre nominal de un tipo struct: el primer nombre de la
/// cadena de alias, tal como lo escribio el programa (`R = P`
/// construye "R", distinto de "P" para la igualdad del espec).
fn nominal_struct_name(t: &Ty, aliases: &Aliases) -> Option<String> {
    let mut cur = t.clone();
    let mut seen: Vec<String> = Vec::new();
    loop {
        match cur {
            Ty::Name(n, _, _) => {
                if seen.contains(&n) {
                    return Some(n);
                }
                seen.push(n.clone());
                cur = aliases.get(&n)?.clone();
            }
            Ty::Struct(_) => {
                return seen.first().cloned();
            }
            _ => return None,
        }
    }
}

/// Union de listas (PN5): si todos los miembros son listas con
/// el mismo pareado de elemento, fusiona a una sola forma
/// `List` cuyo elemento es la union de los elementos. Ambos
/// operandos son listas en runtime (la union estatica lo
/// garantiza), asi que la recursion por lista es sana; el
/// elemento fusionado compara por su propia forma (p. ej.
/// Mix Int|Text). Strides distintos o elemento sin forma: None.
fn merged_list_eq_shape(
    t: &Ty,
    aliases: &Aliases,
    depth: usize,
) -> Option<EqShape> {
    fn flatten(t: &Ty, aliases: &Aliases, out: &mut Vec<Ty>, d: usize) {
        if d > 64 {
            return;
        }
        match resolve(t, aliases) {
            Ty::Union(a, b) => {
                flatten(&a, aliases, out, d + 1);
                flatten(&b, aliases, out, d + 1);
            }
            Ty::Where { base, .. } => flatten(&base, aliases, out, d + 1),
            other => out.push(other),
        }
    }
    let mut members = Vec::new();
    flatten(t, aliases, &mut members, 0);
    if members.is_empty() {
        return None;
    }
    let mut elem_tys: Vec<Ty> = Vec::new();
    let mut paired: Option<bool> = None;
    for m in &members {
        match m {
            Ty::List(e, ..) => {
                let pr = elem_paired(e, aliases);
                match paired {
                    None => paired = Some(pr),
                    Some(p) if p == pr => {}
                    _ => return None,
                }
                elem_tys.push((**e).clone());
            }
            _ => return None,
        }
    }
    let mut it = elem_tys.into_iter();
    let first = it.next()?;
    let merged = it.fold(first, |a, b| Ty::union(a, b));
    let elem = eq_shape(&merged, aliases, depth + 1);
    if matches!(elem, EqShape::Dyn) {
        return None;
    }
    Some(EqShape::List(Box::new(elem), paired.unwrap_or(false)))
}

/// Union de mapas (analogo PN5): si todos los miembros son
/// mapas con el mismo pareado de clave y valor (mismo stride),
/// fusiona a una sola forma `Map` con clave y valor unificados.
/// Ambos operandos son mapas en runtime (la union estatica lo
/// garantiza) y el stride comun permite recorrer las entradas
/// con la forma fusionada; strides distintos (U1) quedan Dyn.
fn merged_map_eq_shape(
    t: &Ty,
    aliases: &Aliases,
    depth: usize,
) -> Option<EqShape> {
    fn flatten(t: &Ty, aliases: &Aliases, out: &mut Vec<Ty>, d: usize) {
        if d > 64 {
            return;
        }
        match resolve(t, aliases) {
            Ty::Union(a, b) => {
                flatten(&a, aliases, out, d + 1);
                flatten(&b, aliases, out, d + 1);
            }
            Ty::Where { base, .. } => flatten(&base, aliases, out, d + 1),
            other => out.push(other),
        }
    }
    let mut members = Vec::new();
    flatten(t, aliases, &mut members, 0);
    if members.is_empty() {
        return None;
    }
    let mut key_tys: Vec<Ty> = Vec::new();
    let mut val_tys: Vec<Ty> = Vec::new();
    let mut flags: Option<(bool, bool)> = None;
    for m in &members {
        match m {
            Ty::Map(k, v, ..) => {
                let fl = (elem_paired(v, aliases), map_key_paired(k, aliases));
                match flags {
                    None => flags = Some(fl),
                    Some(f) if f == fl => {}
                    _ => return None,
                }
                key_tys.push((**k).clone());
                val_tys.push((**v).clone());
            }
            _ => return None,
        }
    }
    let fold_union = |tys: Vec<Ty>| -> Option<Ty> {
        let mut it = tys.into_iter();
        let first = it.next()?;
        Some(it.fold(first, |a, b| Ty::union(a, b)))
    };
    let ks = eq_shape(&fold_union(key_tys)?, aliases, depth + 1);
    let vs = eq_shape(&fold_union(val_tys)?, aliases, depth + 1);
    if matches!(ks, EqShape::Dyn) || matches!(vs, EqShape::Dyn) {
        return None;
    }
    let (vp, kp) = flags.unwrap_or((false, false));
    Some(EqShape::Map(Box::new(ks), Box::new(vs), vp, kp))
}

fn eq_shape(t: &Ty, aliases: &Aliases, depth: usize) -> EqShape {
    if depth > 200 {
        return EqShape::Dyn;
    }
    // Via nominal: `P` y `Q` con los mismos campos son struct
    // distintos para la igualdad del espec.
    if let Ty::Name(..) = t {
        if let Ty::Struct(fields) = resolve(t, aliases) {
            if let Some(name) = nominal_struct_name(t, aliases) {
                return EqShape::Struct(
                    name,
                    fields
                        .into_iter()
                        .map(|(n, ft)| {
                            (n, eq_shape(&ft, aliases, depth + 1), field_paired(&ft, aliases))
                        })
                        .collect(),
                );
            }
        }
    }
    match resolve(t, aliases) {
        Ty::Range { .. } => EqShape::Int,
        Ty::Base(b) => match b.as_str() {
            "Int" => EqShape::Int,
            "Real" => EqShape::Real,
            "Bool" => EqShape::Bool,
            "Text" => EqShape::Text,
            "Bytes" => EqShape::Bytes,
            _ => EqShape::Dyn,
        },
        Ty::Name(..) => EqShape::Atom, // resolve no despliega atomos
        Ty::None_ => EqShape::None,
        Ty::Never => EqShape::Never,
        Ty::List(e, ..) => EqShape::List(
            Box::new(eq_shape(&e, aliases, depth + 1)),
            elem_paired(&e, aliases),
        ),
        Ty::Map(k, v, ..) => EqShape::Map(
            Box::new(eq_shape(&k, aliases, depth + 1)),
            Box::new(eq_shape(&v, aliases, depth + 1)),
            elem_paired(&v, aliases),
            map_key_paired(&k, aliases),
        ),
        Ty::Struct(fields) => {
            // El nombre canonico forma parte de la forma: structs
            // de distinto nombre nunca son iguales (como el espec),
            // aunque compartan campos.
            let name = canonical_struct_name(
                &Ty::Struct(fields.clone()),
                aliases,
            )
            .unwrap_or_default();
            EqShape::Struct(
                name,
                fields
                    .into_iter()
                    .map(|(n, ft)| (n, eq_shape(&ft, aliases, depth + 1), field_paired(&ft, aliases)))
                    .collect(),
            )
        }
        Ty::Where { base, .. } => eq_shape(&base, aliases, depth + 1),
        Ty::Union(a, b) | Ty::Inter(a, b) => {
            let sa = eq_shape(&a, aliases, depth + 1);
            let sb = eq_shape(&b, aliases, depth + 1);
            if sa == sb {
                sa
            } else if matches!(
                (&sa, &sb),
                (EqShape::Int, EqShape::Real) | (EqShape::Real, EqShape::Int)
            ) {
                // Int | Real: igualdad numerica discriminada por valor
                EqShape::Real
            } else if matches!(
                (&sa, &sb),
                (EqShape::Int, EqShape::Bool) | (EqShape::Bool, EqShape::Int)
            ) {
                // Int | Bool dentro de un contenedor: el espec
                // compara como Python (True == 1): el payload
                // crudo decide (True viaja como 1)
                EqShape::Int
            } else if matches!(
                (&sa, &sb),
                (EqShape::Bool, EqShape::Real) | (EqShape::Real, EqShape::Bool)
            ) {
                EqShape::Real
            } else if depth > 0
                && matches!(sa, EqShape::None)
                && !matches!(sb, EqShape::Dyn)
            {
                // T | none dentro de un contenedor: la presencia
                // la decide el tag pareado del elemento
                EqShape::Pres(Box::new(sb))
            } else if depth > 0
                && matches!(sb, EqShape::None)
                && !matches!(sa, EqShape::Dyn)
            {
                EqShape::Pres(Box::new(sa))
            } else if let Some((label, ptr_ty)) =
                mixed_dispatch(t, aliases)
            {
                // Union escalar+puntero de una sola clase
                // escalar (T-0028): comparacion por clase en
                // runtime, como la impresora mixta.
                let scalar = match label.as_str() {
                    "q_int" => EqShape::Int,
                    "q_bool" => EqShape::Bool,
                    "q_real_f" => EqShape::Real,
                    "q_none" => EqShape::None,
                    "q_atom" => EqShape::Atom,
                    _ => EqShape::Dyn,
                };
                let ptr = eq_shape(&ptr_ty, aliases, depth + 1);
                if matches!(scalar, EqShape::Dyn)
                    || matches!(ptr, EqShape::Dyn)
                {
                    EqShape::Dyn
                } else {
                    EqShape::Mix(Box::new(scalar), Box::new(ptr))
                }
            } else if matches!(resolve(t, aliases), Ty::Union(..)) {
                // Union de listas heterogeneas (PN5) o de mapas
                // del mismo stride: fusion a una sola forma si
                // strides y componentes fusionados son cerrables.
                match merged_list_eq_shape(t, aliases, depth)
                    .or_else(|| merged_map_eq_shape(t, aliases, depth))
                {
                    Some(m) => m,
                    None => EqShape::Dyn,
                }
            } else {
                EqShape::Dyn
            }
        }
        _ => EqShape::Dyn,
    }
}

/// Forma de igualdad de un operando: la del tipo estatico.
/// Desde T-0030 la identidad nominal la lleva la palabra 0 del
/// valor en runtime (id del constructor que lo construyo), asi
/// que el seguimiento estatico de `ctor_names` solo afina la
/// compatibilidad de formas; la comparacion decide por id.
/// ¿La forma contiene `Dyn` en algun nivel? (dispara el alcance
/// literal de la igualdad, T-0028 PN8).
fn shape_contains_dyn(s: &EqShape) -> bool {
    match s {
        EqShape::Dyn => true,
        EqShape::List(x, _) => shape_contains_dyn(x),
        EqShape::Map(k, v, _, _) => {
            shape_contains_dyn(k) || shape_contains_dyn(v)
        }
        EqShape::Struct(_, fs) => {
            fs.iter().any(|(_, f, _)| shape_contains_dyn(f))
        }
        EqShape::Pres(x) => shape_contains_dyn(x),
        EqShape::Mix(x, y) => shape_contains_dyn(x) || shape_contains_dyn(y),
        _ => false,
    }
}

/// Valor literal de un patron de `cases`, para decidir en
/// compilacion si cabe en el tipo del scrutinee (guarda del
/// espec: `fit_in` estatico sobre literales).
enum PatVal {
    Int(i64),
    Real(f64),
    Bool(bool),
    Text(String),
    Bytes(Vec<u8>),
    Atom(String),
}

/// ¿El tipo admite la forma en su nivel superior? (`Int` incluye
/// rangos; `Any` admite todo.) Lo usan las compuertas de forma
/// de los patrones de `cases`.
fn ty_admits_form(t: &Ty, aliases: &Aliases, form: &str, depth: usize) -> bool {
    if depth > 64 {
        return false;
    }
    match resolve(t, aliases) {
        Ty::Any => true,
        Ty::Base(b) => b == form,
        Ty::Range { .. } => form == "Int",
        Ty::Union(a, b) | Ty::Inter(a, b) => {
            ty_admits_form(&a, aliases, form, depth + 1)
                || ty_admits_form(&b, aliases, form, depth + 1)
        }
        Ty::Where { base, .. } => ty_admits_form(&base, aliases, form, depth + 1),
        _ => false,
    }
}

/// Espejo estatico de `fit_in` del espec para valores literales
/// de patron. `None` = indecidible (predicado `where` fuera del
/// subconjunto evaluable).
fn pat_lit_fits(v: &PatVal, t: &Ty, aliases: &Aliases, depth: usize) -> Option<bool> {
    if depth > 64 {
        return Some(false);
    }
    match resolve(t, aliases) {
        Ty::Any => Some(true),
        Ty::Base(b) => Some(match (b.as_str(), v) {
            ("Any", _) => true,
            ("Int", PatVal::Int(_)) => true,
            ("Real", PatVal::Int(_) | PatVal::Real(_)) => true,
            ("Bool", PatVal::Bool(_)) => true,
            ("Text", PatVal::Text(_)) => true,
            ("Bytes", PatVal::Bytes(_)) => true,
            _ => false,
        }),
        Ty::Range { lo, hi, closed } => Some(match v {
            PatVal::Int(i) => {
                if closed {
                    lo <= *i && *i <= hi
                } else {
                    lo <= *i && *i < hi
                }
            }
            PatVal::Real(f) => {
                f.is_finite()
                    && f.fract() == 0.0
                    && if closed {
                        *f >= lo as f64 && *f <= hi as f64
                    } else {
                        *f >= lo as f64 && *f < hi as f64
                    }
            }
            _ => false,
        }),
        Ty::Union(a, b) => {
            let x = pat_lit_fits(v, &a, aliases, depth + 1);
            let y = pat_lit_fits(v, &b, aliases, depth + 1);
            match (x, y) {
                (Some(true), _) | (_, Some(true)) => Some(true),
                (Some(false), Some(false)) => Some(false),
                _ => None,
            }
        }
        Ty::Inter(a, b) => {
            let x = pat_lit_fits(v, &a, aliases, depth + 1);
            let y = pat_lit_fits(v, &b, aliases, depth + 1);
            match (x, y) {
                (Some(false), _) | (_, Some(false)) => Some(false),
                (Some(true), Some(true)) => Some(true),
                _ => None,
            }
        }
        Ty::Name(n, _, _) => Some(matches!(v, PatVal::Atom(s) if s == &n)),
        Ty::Where { var, base, pred } => match pat_lit_fits(v, &base, aliases, depth + 1) {
            Some(false) => Some(false),
            other => match eval_pred_const(&pred, &var, v) {
                Some(p) => Some(other.unwrap_or(true) && p),
                None => None,
            },
        },
        _ => Some(false),
    }
}

/// ¿Admite el tipo la base en su nivel superior (sin contar
/// rangos)? Para las compuertas de forma de patrones atomicos:
/// un tipo de variantes se representa con rangos de un punto,
/// no con bases escalares.
fn ty_admits_base(t: &Ty, aliases: &Aliases, form: &str, depth: usize) -> bool {
    if depth > 64 {
        return false;
    }
    match resolve(t, aliases) {
        Ty::Base(b) => b == form,
        Ty::Union(a, b) | Ty::Inter(a, b) => {
            ty_admits_base(&a, aliases, form, depth + 1)
                || ty_admits_base(&b, aliases, form, depth + 1)
        }
        Ty::Where { base, .. } => ty_admits_base(&base, aliases, form, depth + 1),
        _ => false,
    }
}

/// ¿La expansion de un alias es un tipo de variantes (union de
/// nombres de variante o de rangos de un punto)? Solo se invoca
/// tras desplegar un nombre: un rango singleton suelto puede ser
/// un entero literal (`x = 9` infiere 9..9), no un atomo.
fn ty_atom_expansion(t: &Ty, aliases: &Aliases, depth: usize) -> bool {
    if depth > 64 {
        return false;
    }
    match resolve(t, aliases) {
        Ty::Range { lo, hi, .. } => lo == hi,
        Ty::Name(..) => true,
        Ty::Union(a, b) | Ty::Inter(a, b) => {
            ty_atom_expansion(&a, aliases, depth + 1)
                && ty_atom_expansion(&b, aliases, depth + 1)
        }
        Ty::Where { base, .. } => ty_atom_expansion(&base, aliases, depth + 1),
        _ => false,
    }
}

/// ¿El tipo es un tipo de variantes con nombre (alias a una
/// expansion de variantes, o un nombre de variante suelto)? Sus
/// valores viajan como enteros 0..n.
fn ty_is_atom_type(t: &Ty, aliases: &Aliases, depth: usize) -> bool {
    if depth > 64 {
        return false;
    }
    match t {
        Ty::Name(n, _, _) => {
            if !aliases.contains_key(n) {
                return true;
            }
            let inner = resolve(t, aliases);
            ty_atom_expansion(&inner, aliases, depth + 1)
        }
        Ty::Where { base, .. } => ty_is_atom_type(base, aliases, depth + 1),
        _ => false,
    }
}

/// ¿El tipo tiene alguna hoja que es un tipo de variantes con
/// nombre? (p. ej. `Int | Color`): los ids de variante pueden
/// colisionar con payloads escalares planos de otras ramas.
fn ty_has_atom_leaf(t: &Ty, aliases: &Aliases, depth: usize) -> bool {
    if depth > 64 {
        return false;
    }
    match t {
        Ty::Name(..) => ty_is_atom_type(t, aliases, 0),
        Ty::Union(a, b) | Ty::Inter(a, b) => {
            ty_has_atom_leaf(a, aliases, depth + 1)
                || ty_has_atom_leaf(b, aliases, depth + 1)
        }
        Ty::Where { base, .. } => ty_has_atom_leaf(base, aliases, depth + 1),
        _ => false,
    }
}

/// `fit_in` del espec para un patron atomico: el id del atomo
/// cae en algun rango de un punto del tipo (los tipos de
/// variantes se palian como tales) o el nombre coincide.
fn atom_id_fits(id: i64, name: &str, t: &Ty, aliases: &Aliases, depth: usize) -> bool {
    if depth > 64 {
        return false;
    }
    match resolve(t, aliases) {
        Ty::Any => true,
        Ty::Name(n, _, _) => n == name,
        Ty::Range { lo, hi, closed } => {
            if closed {
                lo <= id && id <= hi
            } else {
                lo <= id && id < hi
            }
        }
        Ty::Union(a, b) => {
            atom_id_fits(id, name, &a, aliases, depth + 1)
                || atom_id_fits(id, name, &b, aliases, depth + 1)
        }
        Ty::Inter(a, b) => {
            atom_id_fits(id, name, &a, aliases, depth + 1)
                && atom_id_fits(id, name, &b, aliases, depth + 1)
        }
        Ty::Where { base, .. } => atom_id_fits(id, name, &base, aliases, depth + 1),
        _ => false,
    }
}

enum CV {
    I(i64),
    F(f64),
    B(bool),
    S(String),
}

fn cv_binop(op: &str, x: &CV, y: &CV) -> Option<CV> {
    let num = |c: &CV| match c {
        CV::I(i) => Some((*i as f64, Some(*i))),
        CV::F(f) => Some((*f, None)),
        _ => None,
    };
    match op {
        "and" => match (x, y) {
            (CV::B(a), CV::B(b)) => Some(CV::B(*a && *b)),
            _ => None,
        },
        "or" => match (x, y) {
            (CV::B(a), CV::B(b)) => Some(CV::B(*a || *b)),
            _ => None,
        },
        "==" | "<>" => {
            let eq = match (x, y) {
                (CV::B(a), CV::B(b)) => *a == *b,
                (CV::S(a), CV::S(b)) => a == b,
                _ => match (num(x), num(y)) {
                    (Some((fa, _)), Some((fb, _))) => fa == fb,
                    _ => return None,
                },
            };
            Some(CV::B(if op == "==" { eq } else { !eq }))
        }
        "<" | ">" | "<=" | ">=" => {
            let (fa, _) = num(x)?;
            let (fb, _) = num(y)?;
            Some(CV::B(match op {
                "<" => fa < fb,
                ">" => fa > fb,
                "<=" => fa <= fb,
                _ => fa >= fb,
            }))
        }
        "+" | "-" | "*" | "/" | "%" => {
            if let (CV::I(a), CV::I(b)) = (x, y) {
                let r = match op {
                    "+" => a.checked_add(*b),
                    "-" => a.checked_sub(*b),
                    "*" => a.checked_mul(*b),
                    "/" => {
                        if *b == 0 {
                            None
                        } else {
                            a.checked_div(*b)
                        }
                    }
                    _ => {
                        if *b == 0 {
                            None
                        } else {
                            a.checked_rem(*b)
                        }
                    }
                };
                return r.map(CV::I);
            }
            let (fa, _) = num(x)?;
            let (fb, _) = num(y)?;
            Some(CV::F(match op {
                "+" => fa + fb,
                "-" => fa - fb,
                "*" => fa * fb,
                "/" => fa / fb,
                _ => fa % fb,
            }))
        }
        _ => None,
    }
}

fn eval_cv(n: &Node, var: &str, v: &PatVal) -> Option<CV> {
    match &n.kind {
        Kind::Lit(Lit::Int(i)) => Some(CV::I(*i)),
        Kind::Lit(Lit::Float(f)) => Some(CV::F(*f)),
        Kind::Lit(Lit::Bool(b)) => Some(CV::B(*b)),
        Kind::Lit(Lit::Text(s)) => Some(CV::S(s.clone())),
        Kind::Var(nm) if nm == var => match v {
            PatVal::Int(i) => Some(CV::I(*i)),
            PatVal::Real(f) => Some(CV::F(*f)),
            PatVal::Bool(b) => Some(CV::B(*b)),
            PatVal::Text(s) => Some(CV::S(s.clone())),
            _ => None,
        },
        Kind::Neg { a } => match eval_cv(a, var, v)? {
            CV::I(i) => i.checked_neg().map(CV::I),
            CV::F(f) => Some(CV::F(-f)),
            _ => None,
        },
        Kind::Un { a } => match eval_cv(a, var, v)? {
            CV::B(b) => Some(CV::B(!b)),
            _ => None,
        },
        Kind::Bin { op, a, b } => {
            let x = eval_cv(a, var, v)?;
            let y = eval_cv(b, var, v)?;
            cv_binop(op, &x, &y)
        }
        _ => None,
    }
}

/// Evalua el predicado de un `where` sobre el valor literal del
/// patron (solo el subconjunto directo: literales, la variable,
/// negacion, `not` y operadores binarios escalares).
fn eval_pred_const(pred: &Node, var: &str, v: &PatVal) -> Option<bool> {
    match eval_cv(pred, var, v) {
        Some(CV::B(b)) => Some(b),
        _ => None,
    }
}

/// T-0028 etapa D1: ¿el tipo admite la igualdad dinamica por
/// clase de payload? `paired_slot`: el valor viaja en un slot
/// con tag de forma (clave/valor pareado de mapa, campo pareado
/// de struct), donde `Real` y la ausencia se leen del tag.
/// `top`: posicion raiz (una hoja `Bool` pelona exige la regla
/// estricta de `_eq`, que las rutas etiquetadas ya atienden).
/// Las listas pareadas se rechazan: su paso no viaja en el
/// objeto (los mapas si, en la palabra de clase).
fn dyn_eq_ty_ok(
    a: &mut Asm,
    t: &Ty,
    paired_slot: bool,
    top: bool,
    aliases: &Aliases,
    depth: usize,
) -> bool {
    if depth > 32 {
        return false;
    }
    // Struct nominal: la identidad es el nombre escrito (el id
    // de la palabra 0 viaja con el valor, T-0030).
    if matches!(t, Ty::Name(..)) {
        if let Ty::Struct(fields) = resolve(t, aliases) {
            if let Some(name) = nominal_struct_name(t, aliases) {
                let fields = fields.clone();
                let ok = fields.iter().all(|(_, ft)| {
                    dyn_eq_ty_ok(
                        a,
                        ft,
                        field_paired(ft, aliases),
                        false,
                        aliases,
                        depth + 1,
                    )
                });
                if ok {
                    a.register_struct_eq(name, fields);
                }
                return ok;
            }
            return false;
        }
    }
    match resolve(t, aliases) {
        Ty::Union(x, y) | Ty::Inter(x, y) => {
            dyn_eq_ty_ok(a, &x, paired_slot, top, aliases, depth + 1)
                && dyn_eq_ty_ok(a, &y, paired_slot, top, aliases, depth + 1)
        }
        Ty::Where { base, .. } => {
            dyn_eq_ty_ok(a, &base, paired_slot, top, aliases, depth + 1)
        }
        Ty::Base(b) => match b.as_str() {
            "Int" | "Text" | "Bytes" => true,
            "Bool" => !top,
            "Real" => paired_slot,
            _ => false,
        },
        Ty::Range { .. } | Ty::Never => true,
        Ty::None_ => paired_slot,
        Ty::List(e, ..) => {
            !elem_paired(&e, aliases)
                && dyn_eq_ty_ok(a, &e, false, false, aliases, depth + 1)
        }
        Ty::Map(k, v, ..) => {
            dyn_eq_ty_ok(
                a,
                &k,
                map_key_paired(&k, aliases),
                false,
                aliases,
                depth + 1,
            ) && dyn_eq_ty_ok(
                a,
                &v,
                elem_paired(&v, aliases),
                false,
                aliases,
                depth + 1,
            )
        }
        Ty::Struct(fields) => {
            let fields = fields.clone();
            let ok = fields.iter().all(|(_, ft)| {
                dyn_eq_ty_ok(
                    a,
                    ft,
                    field_paired(ft, aliases),
                    false,
                    aliases,
                    depth + 1,
                )
            });
            if ok {
                match canonical_struct_name(
                    &Ty::Struct(fields.clone()),
                    aliases,
                ) {
                    Some(name) => a.register_struct_eq(name, fields),
                    None => return false,
                }
            }
            ok
        }
        _ => false,
    }
}

/// Espejo compile-time de los bail de `emit_lit_eq`: dos
/// literales comparan por posicion si cada hoja cierra sin
/// forma `Dyn` (las disyunciones de largo/claves constantes que
/// `emit_lit_eq` resuelve con `0` cuentan como cerrables).
fn lit_eq_closable(
    a: &Node,
    b: &Node,
    frame: &Frame,
    aliases: &Aliases,
) -> bool {
    match (&a.kind, &b.kind) {
        (Kind::List { elems: ea }, Kind::List { elems: eb }) => {
            if ea.len() != eb.len() {
                return true;
            }
            ea.iter()
                .zip(eb.iter())
                .all(|(x, y)| lit_eq_closable(x, y, frame, aliases))
        }
        (Kind::Map { pairs: pa }, Kind::Map { pairs: pb }) => {
            let key_fmts = |pairs: &Vec<(Node, Node)>| {
                let mut seen = std::collections::HashSet::new();
                let mut out: Vec<String> = Vec::new();
                for (k, _) in pairs {
                    match const_eval(k).map(|v| v.fmt()) {
                        Some(f) if seen.insert(f.clone()) => {
                            out.push(f)
                        }
                        _ => return None,
                    }
                }
                Some(out)
            };
            let (fa, fb) = match (key_fmts(pa), key_fmts(pb)) {
                (Some(fa), Some(fb)) => (fa, fb),
                _ => return false,
            };
            let kt_a = match resolve(&a.ty(), aliases) {
                Ty::Map(k, ..) => (*k).clone(),
                _ => return false,
            };
            let kt_b = match resolve(&b.ty(), aliases) {
                Ty::Map(k, ..) => (*k).clone(),
                _ => return false,
            };
            if map_paired(&a.ty(), aliases)
                || map_key_paired(&kt_a, aliases)
                || map_paired(&b.ty(), aliases)
                || map_key_paired(&kt_b, aliases)
            {
                return false;
            }
            if pa.len() != pb.len()
                || fa.iter().any(|f| !fb.contains(f))
            {
                return true;
            }
            let perm: Vec<usize> = fa
                .iter()
                .map(|f| fb.iter().position(|g| g == f).unwrap())
                .collect();
            pa.iter()
                .enumerate()
                .all(|(i, (_, va))| {
                    lit_eq_closable(va, &pb[perm[i]].1, frame, aliases)
                })
        }
        _ => {
            !shape_contains_dyn(&eq_shape_var(a, frame, aliases))
                && !shape_contains_dyn(&eq_shape_var(b, frame, aliases))
        }
    }
}

fn eq_shape_var(n: &Node, frame: &Frame, aliases: &Aliases) -> EqShape {
    let sh = eq_shape(&eff_ty(n, frame, aliases), aliases, 0);
    if let Kind::Var(_) = &n.kind {
        if let EqShape::Struct(_, fields) = &sh {
            if let Some(cn) = frame.ctor_names.get(&n.slot.get()) {
                return EqShape::Struct(cn.clone(), fields.clone());
            }
        }
    }
    sh
}

/// ¿El tipo `hint` (una union, tipicamente) contiene ramas de la
/// clase contraria a la buscada? Clase escalar: Int/Bool/rangos/
/// none/atomos. Clase puntero: Text/Bytes/listas/mapas/structs/
/// handles/funciones. `want_ptr` = la clase del tipo destino.
/// Tipo de elemento del hint para la guarda de lista: si el hint es
/// una union de listas, union de sus elementos (T-0023).
fn list_elem_hint(hint: &Ty, aliases: &Aliases) -> Option<Ty> {
    fn walk(t: &Ty, aliases: &Aliases, acc: &mut Option<Ty>, depth: usize) {
        if depth > 64 {
            return;
        }
        match resolve(t, aliases) {
            Ty::Union(a, b) | Ty::Inter(a, b) => {
                walk(&a, aliases, acc, depth + 1);
                walk(&b, aliases, acc, depth + 1);
            }
            Ty::List(se, ..) => {
                *acc = Some(match acc.take() {
                    None => (*se).clone(),
                    Some(prev) => Ty::union(prev, (*se).clone()),
                });
            }
            Ty::Where { base, .. } => walk(&base, aliases, acc, depth + 1),
            _ => {}
        }
    }
    let mut acc = None;
    walk(hint, aliases, &mut acc, 0);
    acc
}

/// ¿La pista de origen admite un valor puntero de clase
/// distinta de `want` (o un `Any`)? En ese caso el fit debe
/// leer la palabra de clase `[ptr-8]` del candidato: sin el
/// chequeo, una lista de `Text | [Int]` colaba como `Text`
/// (T-0028 etapa C). Clases: 1 Text, 2 List, 3 Bytes,
/// 4 Struct, 5 Map, 6 Closure, 7 Chan; 0 comodin (Any/handles).
fn hint_other_class(h: &Ty, aliases: &Aliases, want: u8) -> bool {
    fn cls(t: &Ty, aliases: &Aliases, depth: usize) -> Option<u8> {
        if depth > 32 {
            return None;
        }
        match resolve(t, aliases) {
            Ty::Base(b) if b == "Text" => Some(1),
            Ty::Base(b) if b == "Bytes" => Some(3),
            Ty::List(..) => Some(2),
            Ty::Struct(_) => Some(4),
            Ty::Map(..) => Some(5),
            Ty::Func(..) => Some(6),
            Ty::Chan(..) => Some(7),
            Ty::Any | Ty::Shared(..) | Ty::Permit(..) => Some(0),
            Ty::Where { base, .. } => cls(&base, aliases, depth + 1),
            _ => None,
        }
    }
    union_members(h, aliases, false)
        .iter()
        .any(|m| matches!(cls(m, aliases, 0), Some(c) if c != want))
        || matches!(cls(h, aliases, 0), Some(c) if c != want)
}

fn erased_mix(hint: &Ty, aliases: &Aliases, want_ptr: bool) -> bool {
    fn has(t: &Ty, aliases: &Aliases, want_ptr_t: bool, depth: usize) -> bool {
        if depth > 64 {
            return false;
        }
        match resolve(t, aliases) {
            Ty::Union(a, b) | Ty::Inter(a, b) => {
                has(&a, aliases, want_ptr_t, depth + 1)
                    || has(&b, aliases, want_ptr_t, depth + 1)
            }
            Ty::Where { base, .. } => has(&base, aliases, want_ptr_t, depth + 1),
            Ty::Base(b) => {
                matches!(b.as_str(), "Text" | "Bytes") == want_ptr_t
            }
            Ty::Range { .. } | Ty::Never | Ty::None_ => !want_ptr_t,
            Ty::Name(..) => !want_ptr_t, // atomo: escalar
            _ => want_ptr_t,
        }
    }
    // discrimina si el hint puede traer valores de la clase opuesta
    // (p.ej. origen [Text] contra destino [Int] en una guarda de lista)
    has(hint, aliases, !want_ptr, 0)
}

/// Despacho por clase para un tipo union mixto: (etiqueta escalar,
/// tipo de la unica rama puntero). None si no hay mezcla utilizable
/// (mas de una rama puntero, Any, Real sin impremir todavia...).

/// ¿La union (desplegada) contiene una rama Real? Las impresoras
/// mixtas despachan por clase escalar/puntero y los bits de un Real
/// fingen puntero: sin tags no hay despacho honesto para ellas.

fn mix_clean(key: &str) -> String {
    key.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

fn mix_name(pt: &Ty, scalar: &str, aliases: &Aliases) -> String {
    let mut seen = std::collections::HashSet::new();
    let key = format!("{}_{}", ty_key(pt, aliases, &mut seen), scalar);
    format!("q_mixlist_{}", mix_clean(&key))
}

/// `T or none` tiene su propia impresora (q_opt_*, centinela 0):
/// las rutas mixtas no la secuestran.
fn is_or_none(t: &Ty, aliases: &Aliases) -> bool {
    match resolve(t, aliases) {
        Ty::Union(a, b) => {
            union_none_other(&a, &b).is_some()
                || union_none_other_flat(t, aliases).is_some()
        }
        _ => false,
    }
}

/// Etiqueta de la impresora mixta de lista si el elemento es una
/// union escalar+puntero imprimible por despacho de clase.
fn mix_list_label(e: &Ty, aliases: &Aliases) -> Option<String> {
    if numeric_union_real(e, aliases) || is_or_none(e, aliases) {
        return None;
    }
    mixed_dispatch(e, aliases).map(|(scalar, pt)| mix_name(&pt, &scalar, aliases))
}

/// Etiqueta de la impresora de escalar mixto si `t` es una union
/// escalar+puntero imprimible por despacho de clase.
fn mix_scalar_label(t: &Ty, aliases: &Aliases) -> Option<String> {
    if numeric_union_real(t, aliases) || is_or_none(t, aliases) {
        return None;
    }
    mixed_dispatch(t, aliases).map(|(scalar, pt)| {
        let mut seen = std::collections::HashSet::new();
        let key = ty_key(&pt, aliases, &mut seen);
        format!("q_mixscalar_{}_{}", mix_clean(&key), scalar)
    })
}

fn mix_printable_codegen(t: &Ty, aliases: &Aliases) -> bool {
    mix_scalar_label(t, aliases).is_some()
}

/// ¿Todos los miembros de la union son structs? La impresion
/// despacha por el id nominal (palabra 0): cada valor cae en
/// el cuerpo de su constructor (`p_st_any`). Espejo en checker.
fn union_all_structs(t: &Ty, aliases: &Aliases) -> bool {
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

fn mixed_dispatch(t: &Ty, aliases: &Aliases) -> Option<(String, Ty)> {
    fn flatten(t: &Ty, aliases: &Aliases, out: &mut Vec<Ty>, depth: usize) {
        if depth > 64 {
            return;
        }
        match resolve(t, aliases) {
            Ty::Union(a, b) | Ty::Inter(a, b) => {
                flatten(&a, aliases, out, depth + 1);
                flatten(&b, aliases, out, depth + 1);
            }
            Ty::Where { base, .. } => flatten(&base, aliases, out, depth + 1),
            other => out.push(other),
        }
    }
    let mut branches = Vec::new();
    flatten(t, aliases, &mut branches, 0);
    let mut ptr_branch: Option<Ty> = None;
    let mut scalar_labels: std::collections::HashSet<String> =
        std::collections::HashSet::new();
    for b in &branches {
        match b {
            Ty::Base(n) if n == "Text" || n == "Bytes" => {
                if ptr_branch.is_some() {
                    return None;
                }
                ptr_branch = Some(b.clone());
            }
            Ty::Base(n) if n == "Int" => {
                scalar_labels.insert("q_int".into());
            }
            Ty::Base(n) if n == "Bool" => {
                scalar_labels.insert("q_bool".into());
            }
            Ty::Base(n) if n == "Real" => {
                // en los mixtos contenedores el valor viaja plano
                // en bits f64; los escalares con slot de tag
                // despachan por forma en los sitios de impresion
                scalar_labels.insert("q_real_f".into());
            }
            Ty::Base(_) => return None,
            Ty::Range { .. } => {
                scalar_labels.insert("q_int".into());
            }
            Ty::None_ => {
                scalar_labels.insert("q_none".into());
            }
            Ty::Never => {}
            Ty::Name(..) => {
                scalar_labels.insert("q_atom".into());
            }
            Ty::Any => return None,
            _ => {
                if ptr_branch.is_some() {
                    return None;
                }
                ptr_branch = Some(b.clone());
            }
        }
    }
    let pt = ptr_branch?;
    if !printable(&pt, aliases) || scalar_labels.is_empty() {
        return None;
    }
    // Una sola clase escalar: con dos etiquetas (Int|Bool,
    // Int|Real|Text) el despacho por clase no distingue el
    // valor; elegir una miente (imprimia true como 1). Esos
    // casos quedan en rc 2 honesto por las compuertas.
    if scalar_labels.len() != 1 {
        return None;
    }
    let label = scalar_labels.into_iter().next().unwrap();
    Some((label, pt))
}

/// Registra (si falta) la impresora de lista mixta y devuelve su etiqueta.
fn register_mix_printer(a: &mut Asm, ptr_elem: &Ty, scalar: &str, aliases: &Aliases) -> String {
    register_print_ty(a, ptr_elem, aliases);
    let name = mix_name(ptr_elem, scalar, aliases);
    if !a.mix_printers.iter().any(|(n, _, _)| *n == name) {
        a.mix_printers.push((name.clone(), ptr_elem.clone(), scalar.to_string()));
    }
    name
}

/// q_mixlist_*: como la impresora de listas pero cada elemento se
/// despacho por clase (>= BASE puntero, < BASE escalar). Solo q_ (sin
/// salto): se usa dentro del mensaje de guarda dinamico.
fn emit_mix_list_printer(a: &mut Asm, name: &str, ptr_elem: &Ty, scalar: &str, aliases: &Aliases) {
    register_print_ty(a, ptr_elem, aliases);
    // si la rama puntero es una lista de union mixta, se imprime con
    // su propia impresora mixta (recursion acotada por la dedup)
    let el = match resolve(ptr_elem, aliases) {
        Ty::List(pe, ..) => match mixed_dispatch(&pe, aliases) {
            Some((s2, pt2)) => register_mix_printer(a, &pt2, &s2, aliases),
            None => q_printer_nested(ptr_elem, aliases),
        },
        _ => q_printer_nested(ptr_elem, aliases),
    };
    a.mark(name);
    a.push_reg(Reg::Rbx);
    a.push_reg(Reg::R12);
    a.push_reg(Reg::R13);
    a.push_reg(Reg::R14);
    a.b.extend(&[0x48, 0x89, 0xFB]); // mov rbx, rdi
    a.b.extend(&[0x4C, 0x8B, 0x27]); // mov r12, [rdi] = len
    a.b.extend(&[0x48, 0x83, 0xC3, 0x08]); // add rbx, 8
    a.b.extend(&[0x49, 0x89, 0xDD]); // mov r13, rbx (inicio)
    a.b.extend(&[0x4E, 0x8D, 0x24, 0xE3]); // lea r12, [rbx+r12*8]
    a.b.extend(&[0xB1, 0x5B]); // mov cl, '['
    emit_write_byte(a);
    let lp_loop = a.label();
    let lp_done = a.label();
    let lp_first = a.label();
    a.mark(&lp_loop);
    a.b.extend(&[0x4C, 0x39, 0xE3]); // cmp rbx, r12
    a.jcc(3, &lp_done); // jae
    a.b.extend(&[0x4C, 0x39, 0xEB]); // cmp rbx, r13
    a.jcc(4, &lp_first); // je: primero, sin separador
    a.b.extend(&[0xB1, 0x2C]); // mov cl, ','
    emit_write_byte(a);
    a.b.extend(&[0xB1, 0x20]); // mov cl, ' '
    emit_write_byte(a);
    a.mark(&lp_first);
    a.b.extend(&[0x48, 0x8B, 0x3B]); // mov rdi, [rbx]
    a.b.extend(&[0x48, 0x89, 0xF8]); // mov rax, rdi
    a.push_reg(Reg::Rbx);
    a.push_reg(Reg::R12);
    a.push_reg(Reg::R13);
    a.push_reg(Reg::R14);
    let cptr = a.label();
    let cfin = a.label();
    let csc = a.label();
    emit_ptr_class_jump(
        a,
        &cptr,
        &csc,
        matches!(resolve(ptr_elem, aliases), Ty::Struct(_)),
    );
    a.mark(&csc);
    a.call(scalar);
    a.jmp(&cfin);
    a.mark(&cptr);
    a.call(&el);
    a.mark(&cfin);
    a.pop_reg(Reg::R14);
    a.pop_reg(Reg::R13);
    a.pop_reg(Reg::R12);
    a.pop_reg(Reg::Rbx);
    a.b.extend(&[0x48, 0x83, 0xC3, 0x08]); // add rbx, 8
    a.jmp(&lp_loop);
    a.mark(&lp_done);
    a.b.extend(&[0xB1, 0x5D]); // mov cl, ']'
    emit_write_byte(a);
    a.pop_reg(Reg::R14);
    a.pop_reg(Reg::R13);
    a.pop_reg(Reg::R12);
    a.pop_reg(Reg::Rbx);
    a.b.push(0xC3); // ret
}


/// q_pushfail_<resta>_<ultimo>: rdi = lista [len][e0..]; imprime la
/// lista con la impresora `rest` por elemento salvo el ultimo, que
/// va con `last` (0x51..: solo q_, sin salto, como las mixtas).
/// Estado: rbx = cursor, r12 = fin, r13 = inicio, r14 = indice,
/// [rsp] = len-1.
fn emit_pushfail_printer(a: &mut Asm, name: &str, rest: &str, last: &str, paired: bool) {
    a.mark(name);
    a.push_reg(Reg::Rbx);
    a.push_reg(Reg::R12);
    a.push_reg(Reg::R13);
    a.push_reg(Reg::R14);
    a.b.extend(&[0x48, 0x89, 0xFB]); // mov rbx, rdi
    a.b.extend(&[0x4C, 0x8B, 0x27]); // mov r12, [rdi] = len
    a.b.extend(&[0x4C, 0x89, 0xE0]); // mov rax, r12
    a.b.extend(&[0x48, 0xFF, 0xC8]); // dec rax = len-1
    a.b.push(0x50); // push rax: umbral del ultimo
    a.mov_rax_imm32(0);
    a.b.extend(&[0x49, 0x89, 0xC6]); // mov r14, rax = i
    a.b.extend(&[0x48, 0x83, 0xC3, 0x08]); // add rbx, 8
    a.b.extend(&[0x49, 0x89, 0xDD]); // mov r13, rbx (inicio)
    if paired {
        a.b.extend(&[0x49, 0xC1, 0xE4, 0x04]); // shl r12, 4
        a.b.extend(&[0x4E, 0x8D, 0x24, 0x23]); // lea r12, [rbx+r12] (fin)
    } else {
        a.b.extend(&[0x4E, 0x8D, 0x24, 0xE3]); // lea r12, [rbx+r12*8] (fin)
    }
    a.b.extend(&[0xB1, 0x5B]); // mov cl, '['
    emit_write_byte(a);
    let lp_loop = a.label();
    let lp_done = a.label();
    let lp_first = a.label();
    let lp_last = a.label();
    let lp_next = a.label();
    a.mark(&lp_loop);
    a.b.extend(&[0x4C, 0x39, 0xE3]); // cmp rbx, r12
    a.jcc(3, &lp_done); // jae
    a.b.extend(&[0x4C, 0x39, 0xEB]); // cmp rbx, r13
    a.jcc(4, &lp_first); // je: primero, sin separador
    a.b.extend(&[0xB1, 0x2C]); // mov cl, ','
    emit_write_byte(a);
    a.b.extend(&[0xB1, 0x20]); // mov cl, ' '
    emit_write_byte(a);
    a.mark(&lp_first);
    a.b.extend(&[0x48, 0x8B, 0x3B]); // mov rdi, [rbx]
    a.b.extend(&[0x4C, 0x89, 0xF0]); // mov rax, r14 = i
    a.b.extend(&[0x48, 0x3B, 0x04, 0x24]); // cmp rax, [rsp] = len-1
    a.jcc(4, &lp_last); // je: es el ultimo (el anadido por push)
    if paired {
        // elemento existente de lista pareada: despacho por tag
        // (0 = Int, 1 = Real, 2 = ausente, 3 = Bool; T-0028)
        a.b.extend(&[0x48, 0x8B, 0x43, 0x08]); // mov rax,[rbx+8]
        let pf_int = a.label();
        let pf_real = a.label();
        let pf_bool = a.label();
        let pf_none = a.label();
        let pf_done = a.label();
        a.b.extend(&[0x48, 0x83, 0xF8, 0x03]); // cmp rax, 3
        a.jcc(4, &pf_bool); // je: forma Bool
        a.b.extend(&[0x48, 0x83, 0xF8, 0x02]); // cmp rax, 2
        a.jcc(4, &pf_none); // je: ausente
        a.b.extend(&[0x48, 0x85, 0xC0]); // test rax,rax
        a.jcc(4, &pf_int); // je: forma entera
        a.jmp(&pf_real);
        macro_rules! pf_call {
            ($lbl:expr, $q:expr) => {
                a.mark($lbl);
                a.push_reg(Reg::Rbx);
                a.push_reg(Reg::R12);
                a.push_reg(Reg::R13);
                a.push_reg(Reg::R14);
                a.call($q);
                a.pop_reg(Reg::R14);
                a.pop_reg(Reg::R13);
                a.pop_reg(Reg::R12);
                a.pop_reg(Reg::Rbx);
                a.jmp(&pf_done);
            };
        }
        pf_call!(&pf_real, "q_real_f");
        pf_call!(&pf_bool, "q_bool");
        pf_call!(&pf_none, "q_none");
        pf_call!(&pf_int, "q_int");
        a.mark(&pf_done);
    } else {
        a.call(rest);
    }
    a.jmp(&lp_next);
    a.mark(&lp_last);
    a.call(last);
    a.mark(&lp_next);
    a.b.extend(&[0x49, 0xFF, 0xC6]); // inc r14
    if paired {
        a.b.extend(&[0x48, 0x83, 0xC3, 0x10]); // add rbx, 16
    } else {
        a.b.extend(&[0x48, 0x83, 0xC3, 0x08]); // add rbx, 8
    }
    a.jmp(&lp_loop);
    a.mark(&lp_done);
    a.b.extend(&[0xB1, 0x5D]); // mov cl, ']'
    emit_write_byte(a);
    a.b.extend(&[0x48, 0x83, 0xC4, 0x08]); // add rsp, 8 (umbral)
    a.b.push(0x41); a.b.push(0x5E); // pop r14
    a.b.push(0x41); a.b.push(0x5D); // pop r13
    a.b.push(0x41); a.b.push(0x5C); // pop r12
    a.b.push(0x5B); // pop rbx
    a.b.push(0xC3); // ret
}


/// q_mixscalar_<pt>_<scalar>: rdi = valor de una union
/// escalar+puntero; despacha por clase (como la guarda dinamica)
/// y sale en cola a la impresora que toca.
fn emit_mix_scalar_printer(
    a: &mut Asm,
    name: &str,
    scalar: &str,
    pt: &Ty,
    aliases: &Aliases,
) {
    register_print_ty(a, pt, aliases);
    a.mark(name);
    a.mov_rr(Reg::Rax, Reg::Rdi);
    let ptr_l = a.label();
    let sc_l = a.label();
    emit_ptr_class_jump(
        a,
        &ptr_l,
        &sc_l,
        matches!(resolve(pt, aliases), Ty::Struct(_)),
    );
    a.mark(&sc_l);
    a.jmp(scalar);
    a.mark(&ptr_l);
    let pl = q_printer_nested(pt, aliases);
    a.jmp(&pl);
}

/// Salta a `ptr_l` si rax es un puntero valido (rodata/heap del
/// propio binario) y a `scalar_l` si no. Nunca dereferencia: acota el
/// despacho por clase de los mensajes de guarda (T-0023) para que un
/// entero grande (que finge puntero ante la guarda) no crashee al
/// imprimirse como texto.
fn emit_ptr_class_jump(
    a: &mut Asm,
    ptr_l: &str,
    scalar_l: &str,
    admit_stack: bool,
) {
    a.cmp_rax_imm(BASE as i64);
    a.jcc(12, scalar_l); // jl: < BASE (o negativo) -> escalar
    a.movabs_r64(Reg::Rcx, 0); // .rodata_lo via relocacion absoluta
    let pos = a.here() - 8;
    a.abs.push((pos, ".rodata_lo".into()));
    a.cmp_rr(Reg::Rax, Reg::Rcx);
    a.jcc(2, scalar_l); // jb: dentro del codigo -> escalar
    a.movabs_r64(Reg::Rcx, 0); // .etext via relocacion absoluta
    let pos = a.here() - 8;
    a.abs.push((pos, ".etext".into()));
    a.cmp_rr(Reg::Rax, Reg::Rcx);
    a.jcc(6, ptr_l); // jbe: dentro de rodata/atos -> puntero
    a.cmp_rax_imm(HEAP_START as i64);
    a.jcc(2, scalar_l); // jb: hueco sin mapear entre segmentos
    // heap vivo: solo por debajo del bump pointer actual (un
    // entero grande por encima del heap asignado es escalar)
    a.movabs_r64(Reg::Rcx, HEAP_PTR_ADDR);
    a.b.extend(&[0x48, 0x8B, 0x09]); // mov rcx, [rcx]
    a.cmp_rr(Reg::Rax, Reg::Rcx);
    a.jcc(2, ptr_l); // jb: dentro del heap asignado
    if admit_stack {
        // la rama puntero es struct: sus valores pueden vivir
        // en la pila (slot de ctor), no solo en el heap
        a.cmp_rax_imm(STACK_FLOOR as i64);
        a.jcc(3, ptr_l); // jae: zona de pila -> puntero
    }
    a.jmp(scalar_l);
}

/// Plan de impresion para el mensaje de guarda dinamico.
enum GuardPrint {
    Label(String),
    Mixed { scalar: String, ptr_ty: Ty },
    TaggedReal,
    TaggedMixed { ptr_ty: Ty },
    /// Candidato `Bool`+escalar: el mensaje despacha por el tag
    /// de forma (3 = Bool, 2 = ausente, 1 = Real, 0 = Int), T-0028
    TaggedBoolMix,
}

/// Si `t` es una union de listas (o una lista), [union de elementos].
fn all_list_elem_union(t: &Ty, aliases: &Aliases) -> Option<Ty> {
    fn walk(t: &Ty, aliases: &Aliases, acc: &mut Option<Ty>, depth: usize) -> bool {
        if depth > 64 {
            return false;
        }
        match resolve(t, aliases) {
            Ty::Union(a, b) | Ty::Inter(a, b) => {
                walk(&a, aliases, acc, depth + 1) && walk(&b, aliases, acc, depth + 1)
            }
            Ty::List(se, ..) => {
                *acc = Some(match acc.take() {
                    None => (*se).clone(),
                    Some(prev) => Ty::union(prev, (*se).clone()),
                });
                true
            }
            Ty::Where { base, .. } => walk(&base, aliases, acc, depth + 1),
            _ => false,
        }
    }
    let mut acc = None;
    if walk(t, aliases, &mut acc, 0) {
        acc.map(|e| Ty::List(Box::new(e), 0, 0))
    } else {
        None
    }
}

/// Tipo para imprimir el candidato en el mensaje de la guarda:
/// el tipo propio del nodo manda cuando es Real (o union
/// numerica con Real), porque `src_ty` puede venir injertado
/// contra el destino por `retype_to` (`Int | none` para un
/// `m["a"]` Real asignado a un Int) y elegiria la impresora
/// entera, imprimiendo los bits del f64. En el resto de los
/// casos manda `src_ty` (los literales se reescriben al tipo
/// de construccion en `ty`).
fn guard_print_ty(e: &Node, aliases: &Aliases) -> Ty {
    let ty = e.ty();
    if is_exact_real(&ty, aliases) || numeric_union_real(&ty, aliases) {
        ty
    } else {
        e.src_ty_or_ty()
    }
}

fn plan_guard_printer(a: &mut Asm, e: &Node, frame: &Frame, src: &Ty, dst: &Ty, aliases: &Aliases) -> Option<GuardPrint> {
    let mut src_r = resolve(src, aliases);
    // `T or none` se imprime con la impresora de T (el centinela 0
    // solo llega al mensaje si la guarda falla, caso inalcanzable
    // aca: fits en T por bits o lo rechaza el chequeo estatico)
    fn strip_none_plan(t: &Ty, aliases: &Aliases) -> Ty {
        match resolve(t, aliases) {
            Ty::Union(ua, ub) => match union_none_other(&ua, &ub) {
                Some(o) => o.clone(),
                None => t.clone(),
            },
            _ => t.clone(),
        }
    }
    // La forma ensanchada del nodo (`Text | Int` de un declarado
    // `Text | none`) puede no tener impresor aunque el tipo del
    // binder si: en lecturas manda el declarado (como en print)
    let es_lectura = matches!(
        e.kind,
        Kind::Var(_) | Kind::Index { .. } | Kind::Field { .. }
    );
    if es_lectura || !printable(&strip_none_plan(&src_r, aliases), aliases) {
        let alt = eff_ty(e, frame, aliases);
        if printable(&strip_none_plan(&alt, aliases), aliases) {
            src_r = resolve(&alt, aliases);
        }
    }
    let src_eff: Ty = strip_none_plan(&src_r, aliases);
    let src = &src_eff;
    let dst_r = resolve(dst, aliases);
    if let (Ty::List(se, ..), Ty::List(..)) = (&src_r, &dst_r) {
        // Lista literal construida sin parear (layout del destino):
        // el heap no guarda tags de forma y la impresora del tipo
        // discrimina por rango (imprime `[0]` por `[0.0]`). Si
        // algun elemento tiene forma estatica conocida, los
        // elementos se imprimen con la impresora de su forma.
        if let Kind::List { elems } = &e.kind {
            if !elems.is_empty() && !list_paired(&e.ty(), aliases) {
                let mut labels: Vec<String> = Vec::new();
                let mut any_known = false;
                for el in elems.iter() {
                    match form_of(el, frame) {
                        NumForm::Float => {
                            any_known = true;
                            labels.push("q_real_f".to_string());
                        }
                        NumForm::Int => {
                            any_known = true;
                            labels.push("q_int".to_string());
                        }
                        NumForm::Unknown => {
                            let et = el.src_ty_or_ty();
                            register_print_ty(a, &et, aliases);
                            labels.push(q_printer_nested(&et, aliases));
                        }
                    }
                }
                if any_known {
                    let label = register_lit_list_printer(a, labels);
                    return Some(GuardPrint::Label(label));
                }
            }
        }
        if let Some((scalar, pt)) = mixed_dispatch(se, aliases) {
            let label = register_mix_printer(a, &pt, &scalar, aliases);
            return Some(GuardPrint::Label(label));
        }
        // union de listas: la rama es [union de elementos] y adentro
        // despacha la impresora mixta recursiva
        if let Some(pt) = all_list_elem_union(se, aliases) {
            let label = register_mix_printer(a, &pt, "q_int", aliases);
            return Some(GuardPrint::Label(label));
        }
    }
    if bool_scalar_mix(src, aliases) {
        // T-0028: el valor del mensaje se despacha por el tag
        // del candidato (un `true` no se imprime `1`)
        return Some(GuardPrint::TaggedBoolMix);
    }
    if is_exact_real(src, aliases)
        || numeric_union_real(src, aliases)
        || matches!(resolve(src, aliases), Ty::Range { .. })
    {
        // Real exacto o union numerica con Real (el widening del
        // checker da Int | Real para lecturas de mapas/listas):
        // el mensaje discrimina por el tag del candidato, no por
        // rango (un 0.0 es flotante aunque sus bits sean el
        // entero 0; un entero >= 2^53 no es float)
        return Some(GuardPrint::TaggedReal);
    }
    if let Some(pt) = mixed_real_ptr(src, aliases) {
        // `Real | Text` con tag disponible en el candidato: el
        // mensaje despacha la rama puntero por clase y la
        // escalar por el tag de forma (un entero no es un
        // double subnormal)
        register_print_ty(a, &pt, aliases);
        return Some(GuardPrint::TaggedMixed { ptr_ty: pt });
    }
    if printable(src, aliases) {
        register_print_ty(a, src, aliases);
        return Some(GuardPrint::Label(q_printer_for(src, aliases)));
    }
    if let Some((scalar, pt)) = mixed_dispatch(src, aliases) {
        register_print_ty(a, &pt, aliases);
        return Some(GuardPrint::Mixed { scalar, ptr_ty: pt });
    }
    // Fallback al impresor del destino solo si el origen es una
    // union de escalares (p. ej. Bool ensanchado a Bool | Int): el
    // valor presente es escalar de la clase del destino. Con
    // contenedores en el origen imprimiria el crudo del puntero.
    if printable(dst, aliases)
        && union_members(src, aliases, false).iter().all(|m| {
            matches!(
                m,
                Ty::Base(_) | Ty::Range { .. } | Ty::None_ | Ty::Name(..)
            )
        })
    {
        register_print_ty(a, dst, aliases);
        return Some(GuardPrint::Label(q_printer_for(dst, aliases)));
    }
    None
}

/// ¿El tipo (desplegado) es Real? `T or none` cuenta como T.
/// `Real` exacto (sin uniones): el elemento de una lista pareada.
/// ¿El ultimo paso del camino escribe un valor pareado
/// (elemento de lista `[Real]` exacta o campo `Real` exacto de
/// struct)? (T-0026)
fn leaf_step_paired(path: &[tino_syntax::parser::TargetStep]) -> bool {
    use tino_syntax::parser::TargetStep;
    match path.last() {
        Some(TargetStep::Index { paired, .. }) => paired.get(),
        Some(TargetStep::Field { paired, .. }) => paired.get(),
        _ => false,
    }
}

/// ¿El layout estatico `l` es definitivamente de otra clase que
/// el contenedor buscado (lista si `want_list`, mapa si no)?
/// Solo clases definidas deciden: uniones, inter, any y never
/// no (el recorrido habitual sigue mandando).
/// Campos del primer miembro struct de `t` (tras desenvolver
/// uniones e `Where`): el layout real de un valor cuya pista de
/// tipo es una union con rama struct.
fn struct_fields_of_ty(
    t: &Ty,
    aliases: &Aliases,
) -> Option<Vec<(String, Ty)>> {
    match resolve(t, aliases) {
        Ty::Struct(f) => Some(f),
        Ty::Union(a, b) | Ty::Inter(a, b) => struct_fields_of_ty(&a, aliases)
            .or_else(|| struct_fields_of_ty(&b, aliases)),
        Ty::Where { base, .. } => struct_fields_of_ty(&base, aliases),
        _ => None,
    }
}

fn definite_other_container(l: &Ty, aliases: &Aliases, want_list: bool) -> bool {
    match resolve(l, aliases) {
        Ty::List(..) => !want_list,
        Ty::Map(..) => want_list,
        Ty::Where { base, .. } => {
            definite_other_container(&base, aliases, want_list)
        }
        Ty::Union(..) | Ty::Inter(..) | Ty::Any | Ty::Never => false,
        _ => true,
    }
}

/// `Real or none` exacto: el unico escalar con presencia
/// dinamica (tag 2 = clave ausente en un mapa pareado).
fn is_real_or_none_ty(t: &Ty, aliases: &Aliases) -> bool {
    match resolve(t, aliases) {
        Ty::Union(a, b) => match union_none_other(&a, &b) {
            Some(o) => is_exact_real(&o, aliases),
            None => false,
        },
        Ty::Where { base, .. } => is_real_or_none_ty(&base, aliases),
        _ => false,
    }
}

/// ¿La emision del nodo deja su tag en rcx (convencion
/// rcx_tagged)? Variables con slot de tag y lecturas indexadas
/// pareadas (lista [Real] / valor de mapa [K: Real] exacto).
fn presence_tagged_reg(n: &Node, frame: &Frame, aliases: &Aliases) -> bool {
    match &n.kind {
        Kind::Var(_) => {
            (n.slot.get() != -1
                && frame.tag_slots.contains_key(&n.slot.get()))
                || (n.cap_idx.get() >= 0
                    && frame
                        .cap_tags
                        .contains_key(&(n.cap_idx.get() as usize)))
        }
        Kind::Index { a, .. } => {
            list_paired(&eff_ty(a, frame, aliases), aliases)
                || map_paired(&eff_ty(a, frame, aliases), aliases)
                || matches!(
                    resolve(&eff_ty(a, frame, aliases), aliases),
                    Ty::Map(..)
                )
        }
        Kind::Field { a, name } => {
            match resolve(&eff_ty(a, frame, aliases), aliases) {
                Ty::Struct(fields) => fields
                    .iter()
                    .find(|(f, _)| f == name)
                    .map(|(_, ft)| field_paired(ft, aliases))
                    .unwrap_or(false),
                _ => false,
            }
        }
        // llamada con retorno de presencia: su tag viaja en rcx
        Kind::Call { .. } => presence_union(&n.ty(), aliases),
        _ => false,
    }
}

/// ¿El operando puede valer `none` en runtime (literal o union
/// de presencia segun su tipo efectivo)?
fn can_absent(n: &Node, frame: &Frame, aliases: &Aliases) -> bool {
    matches!(n.kind, Kind::Lit(Lit::None_))
        || union_has_none(&eff_ty(n, frame, aliases), aliases)
}

/// Union con `none` donde todo miembro no-`none` es clase puntero:
/// el payload 0 es exactamente `none` (centinela honesto).
fn sentinel_presence_ty(t: &Ty, aliases: &Aliases) -> bool {
    if !union_has_none(t, aliases) {
        return false;
    }
    fn members(t: &Ty, aliases: &Aliases) -> bool {
        match resolve(t, aliases) {
            Ty::Union(a, b) | Ty::Inter(a, b) => {
                members(&a, aliases) && members(&b, aliases)
            }
            Ty::Where { base, .. } => members(&base, aliases),
            Ty::None_ => true,
            Ty::Base(b) => !matches!(b.as_str(), "Int" | "Bool" | "Real"),
            Ty::Range { .. } => false,
            _ => true,
        }
    }
    members(t, aliases)
}

/// Base no-`none` de una union centinela (para formas de
/// igualdad): miembros no-`none` unidos, sin duplicados.
fn sentinel_strip(t: &Ty, aliases: &Aliases) -> Option<Ty> {
    if !sentinel_presence_ty(t, aliases) {
        return None;
    }
    fn collect(t: &Ty, aliases: &Aliases, out: &mut Vec<Ty>) {
        match resolve(t, aliases) {
            Ty::Union(a, b) | Ty::Inter(a, b) => {
                collect(&a, aliases, out);
                collect(&b, aliases, out);
            }
            Ty::None_ => {}
            _ => {
                if !out.iter().any(|x| x == t) {
                    out.push(t.clone());
                }
            }
        }
    }
    let mut ms = Vec::new();
    collect(t, aliases, &mut ms);
    ms.into_iter().reduce(Ty::union)
}

/// Formas de igualdad de dos operandos ya presentes: las de sus
/// bases sin `none` (si alguno puede estar ausente). `Dyn` en
/// algun lado -> None (delega en la via habitual).
fn stripped_eq_shapes(
    a: &Node,
    b: &Node,
    frame: &Frame,
    aliases: &Aliases,
) -> Option<(EqShape, EqShape)> {
    if !can_absent(a, frame, aliases) && !can_absent(b, frame, aliases) {
        return None;
    }
    let base = |n: &Node| {
        let e = eff_ty(n, frame, aliases);
        presence_strip(&e, aliases)
            .or_else(|| sentinel_strip(&e, aliases))
            .or_else(|| strip_none_fold(&e, aliases))
            .unwrap_or(e)
    };
    let sa = eq_shape(&base(a), aliases, 0);
    let sb = eq_shape(&base(b), aliases, 0);
    if matches!(sa, EqShape::Dyn) || matches!(sb, EqShape::Dyn) {
        None
    } else {
        Some((sa, sb))
    }
}

/// Operando sin tag en memoria cuya presencia se lee del
/// payload por centinela (puntero|none).
fn sentinel_operand(n: &Node, frame: &Frame, aliases: &Aliases) -> bool {
    !presence_tagged_reg(n, frame, aliases)
        && sentinel_presence_ty(&eff_ty(n, frame, aliases), aliases)
}

/// Lectura pareada (indexada o campo de struct) con el tag en
/// rcx tras emitirla, sin slot de variable detras: en igualdad
/// manda el tag dinamico, no la heuristica por rango.
fn paired_tag_read(n: &Node, frame: &Frame, aliases: &Aliases) -> bool {
    matches!(n.kind, Kind::Index { .. } | Kind::Field { .. })
        && presence_tagged_reg(n, frame, aliases)
}

/// Variable capturada con tag (forma o presencia) en la region
/// de tags del cierre: su lectura deja el tag en rcx.
fn cap_tagged_var(n: &Node, frame: &Frame) -> bool {
    matches!(n.kind, Kind::Var(_))
        && n.cap_idx.get() >= 0
        && frame.cap_tags.contains_key(&(n.cap_idx.get() as usize))
}

fn is_exact_real(t: &Ty, aliases: &Aliases) -> bool {
    match resolve(t, aliases) {
        Ty::Base(b) => b == "Real",
        Ty::Where { base, .. } => is_exact_real(&base, aliases),
        _ => false,
    }
}

/// Lista de `Real` exacto: en el heap va pareada (payload, tag)
/// por elemento (T-0026 fase 1, contenedores).
/// ¿El layout en heap difiere entre origen y destino (pareado
/// vs plano en algun nivel)? Fuerza copia con conversion.
fn layout_differs(a: &Ty, b: &Ty, aliases: &Aliases) -> bool {
    match (resolve(a, aliases), resolve(b, aliases)) {
        (Ty::List(e1, ..), Ty::List(e2, ..)) => {
            elem_paired(&e1, aliases) != elem_paired(&e2, aliases)
                || layout_differs(&e1, &e2, aliases)
        }
        (Ty::Map(k1, v1, ..), Ty::Map(k2, v2, ..)) => {
            map_key_paired(&k1, aliases) != map_key_paired(&k2, aliases)
                || layout_differs(&k1, &k2, aliases)
                || elem_paired(&v1, aliases) != elem_paired(&v2, aliases)
                || layout_differs(&v1, &v2, aliases)
        }
        (Ty::Struct(f1), Ty::Struct(f2)) => {
            f1.len() != f2.len()
                || f1.iter().zip(f2.iter()).any(|((_, t1), (_, t2))| {
                    field_paired(t1, aliases) != field_paired(t2, aliases)
                        || layout_differs(t1, t2, aliases)
                })
        }
        _ => elem_paired(a, aliases) != elem_paired(b, aliases),
    }
}

/// Elemento destino y pareado destino de una copia de lista.
fn dst_list_elem(
    dst: &Ty,
    src_elem: &Ty,
    aliases: &Aliases,
) -> (Ty, bool) {
    match resolve(dst, aliases) {
        Ty::List(e, ..) => {
            let p = elem_paired(&e, aliases);
            ((*e).clone(), p)
        }
        Ty::Union(..) | Ty::Inter(..) => match union_list_elem(dst, aliases) {
            Some(e) => {
                let p = elem_paired(&e, aliases)
                    && union_lists_all_paired(dst, aliases);
                (e, p)
            }
            None => (src_elem.clone(), false),
        },
        _ => (src_elem.clone(), false),
    }
}

/// Clave/valor destinos y pareado destino de una copia de mapa.
fn dst_map_elems(
    dst: &Ty,
    src_k: &Ty,
    src_v: &Ty,
    aliases: &Aliases,
) -> (Ty, Ty, bool, bool) {
    match resolve(dst, aliases) {
        Ty::Map(k, v, ..) => {
            let p = elem_paired(&v, aliases);
            let pk = map_key_paired(&k, aliases);
            ((*k).clone(), (*v).clone(), pk, p)
        }
        _ => (
            src_k.clone(),
            src_v.clone(),
            map_key_paired(src_k, aliases),
            elem_paired(src_v, aliases),
        ),
    }
}

/// Tipo hoja de un destino por camino (para copias con conversion).
fn path_leaf_ty(
    root: &Ty,
    path: &[tino_syntax::parser::TargetStep],
    aliases: &Aliases,
) -> Ty {
    use tino_syntax::parser::TargetStep;
    let mut t = root.clone();
    for step in path {
        t = match resolve(&t, aliases) {
            Ty::Struct(fields) => match step {
                TargetStep::Field { name, .. } => fields
                    .iter()
                    .find(|(f, _)| f == name)
                    .map(|(_, ft)| ft.clone())
                    .unwrap_or(Ty::None_),
                _ => Ty::None_,
            },
            Ty::List(e, ..) => match step {
                TargetStep::Index { .. } => (*e).clone(),
                _ => Ty::None_,
            },
            Ty::Map(_, v, ..) => match step {
                TargetStep::Index { .. } => (*v).clone(),
                _ => Ty::None_,
            },
            _ => Ty::None_,
        };
    }
    t
}

/// Tipo destino de una asignacion: el declarado de la variable
/// raiz (slot local o captura), para copiar con conversion.
fn assign_dst_ty(st: &Node, frame: &Frame) -> Ty {
    if st.slot.get() != -1 {
        if let Some(t) = frame.var_tys.get(&st.slot.get()) {
            return t.clone();
        }
    } else if st.cap_idx.get() >= 0 {
        if let Some(t) = frame.cap_tys.get(&(st.cap_idx.get() as usize)) {
            return t.clone();
        }
    }
    st.ty()
}

/// Destino de la guarda que solo admite formas enteras (Int/rango).
fn is_int_target(t: &Ty, aliases: &Aliases) -> bool {
    match resolve(t, aliases) {
        Ty::Base(b) => b == "Int",
        Ty::Range { .. } => true,
        _ => false,
    }
}

/// ¿La union contiene `none` en alguna rama (recursivo)?
/// Union con rama `none` sobre escalares planos (Int/Bool/Real/
/// rango, tambien el tipo `none` solo): sus valores viajan con tag
/// de presencia (clase 2: 2 = ausente) en variables, parametros,
/// retornos, campos y elementos (T-0027 fase 2). `Bool` con `Real`
/// queda fuera: sin despacho de forma honesto posible.
fn presence_union(t: &Ty, aliases: &Aliases) -> bool {
    fn members(
        t: &Ty,
        aliases: &Aliases,
        has_none: &mut bool,
        has_bool: &mut bool,
        has_real: &mut bool,
    ) -> bool {
        match resolve(t, aliases) {
            Ty::Union(a, b) | Ty::Inter(a, b) => {
                members(&a, aliases, has_none, has_bool, has_real)
                    && members(&b, aliases, has_none, has_bool, has_real)
            }
            Ty::Where { base, .. } => {
                members(&base, aliases, has_none, has_bool, has_real)
            }
            Ty::Base(b) if b == "Int" => true,
            Ty::Base(b) if b == "Bool" => {
                *has_bool = true;
                true
            }
            Ty::Base(b) if b == "Real" => {
                *has_real = true;
                true
            }
            Ty::Range { .. } => true,
            Ty::None_ => {
                *has_none = true;
                true
            }
            _ => false,
        }
    }
    let (mut hn, mut hb, mut hr) = (false, false, false);
    members(t, aliases, &mut hn, &mut hb, &mut hr) && hn && !(hb && hr)
}

/// Base imprimible de una union de presencia sin forma numerica
/// (`Int | none` -> `Int`, `Bool | none` -> `Bool`): presente se
/// imprime con la impresora de la base. Un solo miembro no-`none`
/// (si no, sin despacho honesto: None). Con `Real` manda la forma.
fn presence_strip(t: &Ty, aliases: &Aliases) -> Option<Ty> {
    if matches!(resolve(t, aliases), Ty::None_) {
        return Some(Ty::None_);
    }
    if !presence_union(t, aliases)
        || numeric_union_real(t, aliases)
        || is_exact_real(t, aliases)
    {
        return None;
    }
    fn collect(t: &Ty, aliases: &Aliases, out: &mut Vec<Ty>) {
        match resolve(t, aliases) {
            Ty::Union(a, b) | Ty::Inter(a, b) => {
                collect(&a, aliases, out);
                collect(&b, aliases, out);
            }
            Ty::None_ => {}
            _ => {
                if !out.iter().any(|x| x == t) {
                    out.push(t.clone());
                }
            }
        }
    }
    let mut ms = Vec::new();
    collect(t, aliases, &mut ms);
    if ms.len() == 1 {
        Some(ms.into_iter().next().unwrap())
    } else {
        None
    }
}

/// Como `presence_strip` pero pliega varios miembros no-`none`
/// en una union (p. ej. `(Int | none) | Text` -> `Int | Text`):
/// para las formas de igualdad una vez despachada la presencia
/// por tag. Sin `none` devuelve el tipo plegado tal cual.
fn strip_none_fold(t: &Ty, aliases: &Aliases) -> Option<Ty> {
    fn collect(
        t: &Ty,
        aliases: &Aliases,
        out: &mut Vec<Ty>,
        depth: usize,
    ) {
        if depth > 64 {
            return;
        }
        match resolve(t, aliases) {
            Ty::Union(a, b) | Ty::Inter(a, b) => {
                collect(&a, aliases, out, depth + 1);
                collect(&b, aliases, out, depth + 1);
            }
            Ty::Where { base, .. } => collect(&base, aliases, out, depth + 1),
            Ty::None_ => {}
            other => {
                if !out.iter().any(|x| x == &other) {
                    out.push(other);
                }
            }
        }
    }
    let mut ms = Vec::new();
    collect(t, aliases, &mut ms, 0);
    let mut it = ms.into_iter();
    let first = it.next()?;
    Some(it.fold(first, |acc, x| Ty::union(acc, x)))
}

fn union_has_none(t: &Ty, aliases: &Aliases) -> bool {
    match resolve(t, aliases) {
        Ty::None_ => true,
        Ty::Union(a, b) | Ty::Inter(a, b) => {
            union_has_none(&a, aliases) || union_has_none(&b, aliases)
        }
        Ty::Where { base, .. } => union_has_none(&base, aliases),
        _ => false,
    }
}

/// Union numerica con Real y sin `none` (`Int | Real`): sus
/// valores llevan tag de forma (T-0026, frente de uniones).
fn numeric_union_no_none(t: &Ty, aliases: &Aliases) -> bool {
    numeric_union_real(t, aliases) && !union_has_none(t, aliases)
}

/// Elemento de lista o valor de mapa que viaja pareado
/// (payload, tag): `Real` exacto, union numerica con Real
/// (`Int | Real`, tambien con rama `none`: tags 0/1/2) o union
/// de presencia (`Int | none`, `Bool | none`: tags 0/2).
fn elem_paired(t: &Ty, aliases: &Aliases) -> bool {
    is_exact_real(t, aliases)
        || numeric_union_real(t, aliases)
        || presence_union(t, aliases)
        || bool_scalar_mix(t, aliases)
}

/// Campo de struct pareado: `Real` exacto, union numerica con
/// Real sin `none`, o union de presencia.
fn field_paired(t: &Ty, aliases: &Aliases) -> bool {
    is_exact_real(t, aliases)
        || numeric_union_no_none(t, aliases)
        || presence_union(t, aliases)
        || bool_scalar_mix(t, aliases)
}

/// Union escalar con `Bool` y algun numerico (`Int`, rango o
/// `Real`), sin miembros puntero: el payload 0/1 del Bool es
/// indistinguible del Int sin tag. La forma Bool viaja con el
/// tag 3 (0 = entero, 1 = Real, 2 = ausente, 3 = Bool) en slots,
/// contenedores pareados y retornos etiquetados (T-0028).
fn bool_scalar_mix(t: &Ty, aliases: &Aliases) -> bool {
    let mut has_bool = false;
    let mut has_num = false;
    for m in union_members(t, aliases, false) {
        match resolve(&m, aliases) {
            Ty::Base(ref b) if b.as_str() == "Bool" => has_bool = true,
            Ty::Base(ref b) if matches!(b.as_str(), "Int" | "Real") => {
                has_num = true
            }
            Ty::Range { .. } => has_num = true,
            Ty::None_ => {}
            _ => return false,
        }
    }
    has_bool && has_num
}

/// ¿El tipo (desplegado) es `Bool` pelon (sin union)?
fn is_plain_bool_ty(t: &Ty, aliases: &Aliases) -> bool {
    matches!(resolve(t, aliases), Ty::Base(ref b) if b.as_str() == "Bool")
}


/// Rama puntero de una union mixta con `Real` (`Real | Text`,
/// `Real | [Int]`, ...): exactamente una rama puntero y `Real`
/// como unico miembro escalar. Sin `printable` a proposito:
/// `needs_form_tag` cuelga de rutas (binder, comparaciones)
/// donde imprimir no corresponde y la recursion de alias
/// seria un problema.
fn mixed_real_ptr(t: &Ty, aliases: &Aliases) -> Option<Ty> {
    let mut ptr_ty: Option<Ty> = None;
    let mut has_real = false;
    let mut other_scalar = false;
    for m in union_members(t, aliases, false) {
        match &m {
            Ty::Base(b) if b == "Real" => has_real = true,
            Ty::Base(b) if b == "Text" || b == "Bytes" => {
                if ptr_ty.is_some() {
                    return None;
                }
                ptr_ty = Some(m.clone());
            }
            Ty::Base(b) if b == "Int" || b == "Bool" => other_scalar = true,
            Ty::Base(_) => return None,
            Ty::Range { .. } | Ty::None_ | Ty::Name(..) => other_scalar = true,
            Ty::Never => {}
            Ty::Any => return None,
            _ => {
                if ptr_ty.is_some() {
                    return None;
                }
                ptr_ty = Some(m.clone());
            }
        }
    }
    if has_real && !other_scalar {
        ptr_ty
    } else {
        None
    }
}

/// Tipo que viaja siempre como puntero (nunca como escalar):
/// el despacho por clase lo distingue sin tag.
fn ty_definitely_pointer(t: &Ty, aliases: &Aliases) -> bool {
    match resolve(t, aliases) {
        Ty::Base(b) => matches!(b.as_str(), "Text" | "Bytes"),
        Ty::List(..)
        | Ty::Map(..)
        | Ty::Struct(_)
        | Ty::Chan(..)
        | Ty::Shared(..)
        | Ty::Permit(..)
        | Ty::Func(..) => true,
        _ => false,
    }
}

/// Guardar `v` en un hueco plano (elemento de lista/mapa sin
/// parear, campo sin parear) de tipo mixto con `Real` pierde la
/// forma: un entero disfrazado de `Real` se imprimiria con
/// `q_real_f` (basura subnormal). Solo es seguro si la forma
/// estatica es flotante o el valor es siempre puntero. Las
/// guardas que siempre fallan eximen (el rc 1 manda).
fn mixed_intform_risk(
    v: &Node,
    dst_ty: &Ty,
    frame: &Frame,
    aliases: &Aliases,
) -> bool {
    if mixed_real_ptr(dst_ty, aliases).is_none()
        || guard_always_fails(v, frame, aliases)
    {
        return false;
    }
    match form_of(v, frame) {
        NumForm::Int => true,
        NumForm::Float => false,
        NumForm::Unknown => {
            if matches!(v.kind, Kind::Lit(Lit::None_)) {
                return false;
            }
            !ty_definitely_pointer(&eff_ty(v, frame, aliases), aliases)
        }
    }
}

/// ¿La copia de un valor `src` a un hueco mixto plano con
/// `Real` pierde la forma entera? Mismo tipo: no (ya viajaba
/// plano y seguro). Fuente escalar numerica o union con rama
/// escalar: si (el tag, si lo llevaba, se descarta).
fn copy_intform_risk(src: &Ty, dst: &Ty, aliases: &Aliases) -> bool {
    if mixed_real_ptr(dst, aliases).is_none() {
        return false;
    }
    if print_sig_key_of(src, aliases) == print_sig_key_of(dst, aliases) {
        return false;
    }
    // El riesgo es un valor de forma entera (tag 0) o ausente
    // copiado plano: la impresora mixta lo leeria como bits
    // flotantes. Un origen solo-`Real` no lo porta (todo bit
    // escalar es un f64), asi que bajar sus tags es fiel
    // (T-0028).
    union_members(src, aliases, false).iter().any(|m| {
        matches!(m, Ty::Base(b) if matches!(b.as_str(), "Int" | "Bool"))
            || matches!(m, Ty::Range { .. } | Ty::None_ | Ty::Name(..))
    })
}

/// Escalar local/parametro/retorno que lleva slot de tag:
/// `Real` (incluido `Real or none`), union numerica con Real,
/// union de presencia escalar o union mixta con `Real`
/// (`Real | Text`: el tag separa la forma entera del flotante;
/// la rama puntero se despacha por clase al imprimir).
fn needs_form_tag(t: &Ty, aliases: &Aliases) -> bool {
    is_real_ty(t, aliases)
        || numeric_union_real(t, aliases)
        || presence_union(t, aliases)
        || mixed_real_ptr(t, aliases).is_some()
        || bool_scalar_mix(t, aliases)
}

/// Candidato a slot de tag en locales/parametros: lo de
/// `needs_form_tag` mas el escalar plano (Int/Bool/rango y
/// uniones suyas), porque un `none` en runtime puede llegar a
/// una variable `Int` sin guarda (el espec lo deja pasar y lo
/// imprime `none`; T-0027 f.2). Alinear en emisor y binder.
fn tag_candidate(t: &Ty, aliases: &Aliases) -> bool {
    if needs_form_tag(t, aliases) {
        return true;
    }
    fn members(t: &Ty, aliases: &Aliases) -> bool {
        match resolve(t, aliases) {
            Ty::Union(a, b) | Ty::Inter(a, b) => {
                members(&a, aliases) && members(&b, aliases)
            }
            Ty::Where { base, .. } => members(&base, aliases),
            Ty::Base(b) => matches!(b.as_str(), "Int" | "Bool"),
            Ty::Range { .. } => true,
            _ => false,
        }
    }
    members(t, aliases)
}

/// Tipo efectivo en el binder (sin marco aun): el declarado de la
/// variable si se conoce; el elemento declarado si es indexacion.
/// Union de dos tipos sin miembros duplicados (las pasadas
/// del binder unen el tipo ya unido: `T | none` reunido consigo
/// mismo duplicaria el `none` y romperia las impresoras opt)
fn union_dedup(a: Ty, b: Ty, aliases: &Aliases) -> Ty {
    let mut out: Vec<Ty> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for m in union_members(&a, aliases, false)
        .into_iter()
        .chain(union_members(&b, aliases, false))
    {
        if seen.insert(print_sig_key_of(&m, aliases)) {
            out.push(m);
        }
    }
    out.into_iter().reduce(Ty::union).unwrap_or(a)
}

fn binder_eff_ty(n: &Node, b: &Binder) -> Ty {
    match &n.kind {
        Kind::Var(name) => match b.lookup(name) {
            Some(Binding::Slot(off)) => b
                .var_tys
                .get(&off)
                .cloned()
                .unwrap_or_else(|| n.ty()),
            Some(Binding::Cap(i)) => b
                .cap_tys
                .get(&(i as usize))
                .cloned()
                .unwrap_or_else(|| n.ty()),
            None => n.ty(),
        },
        Kind::Index { a, .. } => {
            let ct = binder_eff_ty(a, b);
            match resolve(&ct, &b.aliases) {
                Ty::List(e, ..) => (*e).clone(),
                Ty::Map(_, v, ..) => Ty::union((*v).clone(), Ty::None_),
                _ => n.ty(),
            }
        }
        Kind::Field { a, name } => {
            let ct = binder_eff_ty(a, b);
            match resolve(&ct, &b.aliases) {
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

fn list_paired(t: &Ty, aliases: &Aliases) -> bool {
    match resolve(t, aliases) {
        Ty::List(e, ..) => elem_paired(&e, aliases),
        _ => false,
    }
}

/// Mapa de valor `Real` exacto: va pareado (clave, payload, tag)
/// con paso 24 por entrada (T-0026 fase 1, contenedores).
fn map_paired(t: &Ty, aliases: &Aliases) -> bool {
    match resolve(t, aliases) {
        Ty::Map(_, v, ..) => elem_paired(&v, aliases),
        _ => false,
    }
}

/// Clave de mapa pareada: Real exacto o union numerica con Real
/// sin `none` (la presencia en claves sigue rc 2: residual 9).
/// Entrada: [clave][valor]([tag_valor])([tag_clave]).
/// Base no-`none` de una clave de presencia (`T | none`): los
/// miembros no-`none` replegados en union. `None` si la clave no
/// admite `none` o no tiene otro miembro. Cubre bases escalares
/// y puntero (el tag de ausencia viaja pareado en la entrada).
fn presence_key_base(t: &Ty, aliases: &Aliases) -> Option<Ty> {
    fn collect(
        t: &Ty,
        aliases: &Aliases,
        has_none: &mut bool,
        out: &mut Vec<Ty>,
        depth: usize,
    ) {
        if depth > 64 {
            return;
        }
        match resolve(t, aliases) {
            Ty::Union(a, b) | Ty::Inter(a, b) => {
                collect(&a, aliases, has_none, out, depth + 1);
                collect(&b, aliases, has_none, out, depth + 1);
            }
            Ty::Where { base, .. } => {
                collect(&base, aliases, has_none, out, depth + 1)
            }
            Ty::None_ => *has_none = true,
            other => {
                if !out.iter().any(|x| x == &other) {
                    out.push(other);
                }
            }
        }
    }
    let (mut hn, mut out) = (false, Vec::new());
    collect(t, aliases, &mut hn, &mut out, 0);
    if !hn || out.is_empty() {
        return None;
    }
    let mut it = out.into_iter();
    let first = it.next().unwrap();
    Some(it.fold(first, |acc, x| Ty::union(acc, x)))
}

/// Forma de igualdad de una clave de mapa: la presencia va como
/// `Pres` (su tag viaja en la entrada pareada); el resto, la
/// forma estatica habitual a profundidad 0.
fn key_shape(kt: &Ty, aliases: &Aliases) -> EqShape {
    if let Some(base) = presence_key_base(kt, aliases) {
        let inner = eq_shape(&base, aliases, 1);
        if matches!(inner, EqShape::Dyn) {
            return EqShape::Dyn;
        }
        return EqShape::Pres(Box::new(inner));
    }
    eq_shape(kt, aliases, 0)
}

fn map_key_paired(kt: &Ty, aliases: &Aliases) -> bool {
    ((is_exact_real(kt, aliases) || numeric_union_real(kt, aliases))
        && !ty_admits_none(kt, aliases))
        || presence_key_base(kt, aliases).is_some()
}

/// Paso de entrada de mapa segun pareados (16/24/32).
fn map_stride(paired_v: bool, paired_k: bool) -> i64 {
    16 + if paired_v { 8 } else { 0 } + if paired_k { 8 } else { 0 }
}

/// reg = reg * stride (16/24/32), con tmp de scratch.
fn emit_stride_i(a: &mut Asm, reg: Reg, tmp: Reg, stride: i64) {
    fn shl(a: &mut Asm, reg: Reg, imm: u8) {
        a.b.push(rex(reg, reg));
        a.b.extend(&[0xC1, 0xE0 | code(reg), imm]);
    }
    match stride {
        32 => shl(a, reg, 5),
        24 => {
            a.mov_rr(tmp, reg);
            shl(a, tmp, 3);
            shl(a, reg, 4);
            a.add_rr(reg, tmp);
        }
        _ => shl(a, reg, 4),
    }
}

fn is_real_ty(t: &Ty, aliases: &Aliases) -> bool {
    match resolve(t, aliases) {
        Ty::Base(b) if b == "Real" => true,
        Ty::Where { base, .. } => is_real_ty(&base, aliases),
        Ty::Union(a, b) => match union_none_other(&a, &b) {
            Some(o) => is_real_ty(o, aliases),
            None => false,
        },
        _ => false,
    }
}

/// ¿El tipo (desplegado) es entero (Int o rango)? `T or none` cuenta.
fn is_intlike_ty(t: &Ty, aliases: &Aliases) -> bool {
    match resolve(t, aliases) {
        Ty::Base(b) if b == "Int" => true,
        Ty::Range { .. } => true,
        Ty::Where { base, .. } => is_intlike_ty(&base, aliases),
        Ty::Union(a, b) => match union_none_other(&a, &b) {
            Some(o) => is_intlike_ty(o, aliases),
            None => false,
        },
        _ => false,
    }
}

/// Forma numerica de un valor en tiempo de ejecucion: el espec
/// conserva la forma del valor que se asigno (un `2` guardado en un
/// `Real` sigue siendo entero al imprimir). Sin tags en runtime, el
/// compilador rastrea la forma estaticamente por variable y por
/// retorno de funcion (T-0026); `Unknown` conserva la discriminacion
/// por rango heredada (`jcc_intform`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum NumForm {
    Int,
    Float,
    Unknown,
}

impl NumForm {
    fn join(self, other: NumForm) -> NumForm {
        if self == other {
            self
        } else {
            NumForm::Unknown
        }
    }
}

fn num_form(n: &Node, vf: &HashMap<i32, NumForm>) -> NumForm {
    FN_FORMS.with(|ff| {
        let ff = ff.borrow();
        num_form_in(n, vf, &ff)
    })
}

fn num_form_in(
    n: &Node,
    vf: &HashMap<i32, NumForm>,
    ff: &HashMap<String, NumForm>,
) -> NumForm {
    match &n.kind {
        Kind::Lit(Lit::Int(_)) => NumForm::Int,
        Kind::Lit(Lit::Float(_)) => NumForm::Float,
        Kind::Var(_) => {
            let slot = n.slot.get();
            if slot != -1 {
                vf.get(&slot).copied().unwrap_or(NumForm::Unknown)
            } else {
                NumForm::Unknown
            }
        }
        Kind::Neg { a } => num_form_in(a, vf, ff),
        Kind::Bin { op, a, b }
            if matches!(op.as_str(), "+" | "-" | "*" | "/" | "%") =>
        {
            let fa = num_form_in(a, vf, ff);
            let fb = num_form_in(b, vf, ff);
            if fa == NumForm::Float || fb == NumForm::Float {
                NumForm::Float
            } else if fa == NumForm::Int && fb == NumForm::Int {
                NumForm::Int
            } else {
                NumForm::Unknown
            }
        }
        Kind::Call { f, .. } => {
            if let Kind::Var(name) = &f.kind {
                ff.get(name).copied().unwrap_or(NumForm::Unknown)
            } else {
                NumForm::Unknown
            }
        }
        _ => NumForm::Unknown,
    }
}

fn form_of(n: &Node, frame: &Frame) -> NumForm {
    num_form(n, &frame.forms)
}

/// Slot de tag de una variable local con tag (None si no lleva).
fn var_tag_slot(n: &Node, frame: &Frame) -> Option<i32> {
    match &n.kind {
        Kind::Var(_) => {
            let slot = n.slot.get();
            if slot != -1 {
                frame.tag_slots.get(&slot).copied()
            } else {
                None
            }
        }
        // la negacion conserva la forma: el tag del operando vale
        // para el resultado (la variable no se toca al negar)
        Kind::Neg { a } => var_tag_slot(a, frame),
        _ => None,
    }
}

/// ¿Es la variable del predicado `where` en curso? En un
/// predicado, `emit(Var)` carga siempre el candidato desde
/// el slot pred (ver Kind::Var), asi que cualquier variable
/// desnuda (o negada) es la variable del predicado.
fn is_pred_var(n: &Node) -> bool {
    match &n.kind {
        Kind::Var(_) => true,
        Kind::Neg { a } => is_pred_var(a),
        _ => false,
    }
}

/// El tag de forma de `n` queda en rcx tras emitirlo (fase 1):
/// retorno de llamada `Real` sin guarda, o negacion de uno asi
/// (la negacion conserva la forma y restaura rcx al salir).
fn rcx_tagged(n: &Node, frame: &Frame, aliases: &Aliases) -> bool {
    match &n.kind {
        Kind::Var(_) => {
            // captura con tag: su lectura lo deja en rcx
            n.cap_idx.get() >= 0
                && frame
                    .cap_tags
                    .contains_key(&(n.cap_idx.get() as usize))
        }
        Kind::Call { f, args } => {
            // el recv de un canal con presencia lleva el tipo base
            // (Int) en ty(): la presencia solo se ve en el elemento
            // del canal; el tag de rcx tambien vale ahi
            let recv_tagged = matches!(&f.kind, Kind::Var(nm) if nm == "recv")
                && args.first().map_or(false, |a| {
                    matches!(
                        resolve(&eff_ty(a, frame, aliases), aliases),
                        Ty::Chan(el, ..) if needs_form_tag(&el, aliases)
                    )
                });
            // Retorno de presencia: el tag de ausencia (2) viaja
            // en rcx desde la llamada y manda tambien con guarda
            // adjunta: emit_guard normaliza con emit_tag_for
            // antes de apartar cand_tag, y recomputarlo por rango
            // perdia la ausencia (g: Int | none = f() imprimia 0)
            let pres_ret = presence_union(&n.ty(), aliases);
            (pres_ret
                || needs_form_tag(&guard_print_ty(n, aliases), aliases)
                || recv_tagged)
                && (pres_ret || n.guard.borrow().is_none())
        }
        Kind::Neg { a } => rcx_tagged(a, frame, aliases),
        Kind::Bin { op, .. } => {
            matches!(op.as_str(), "+" | "-" | "*" | "/" | "%")
                && is_real_ty(&n.ty(), aliases)
        }
        Kind::Index { a, .. } => {
            list_paired(&eff_ty(a, frame, aliases), aliases)
                || map_paired(&eff_ty(a, frame, aliases), aliases)
                || matches!(
                    resolve(&eff_ty(a, frame, aliases), aliases),
                    Ty::Map(..)
                )
        }
        Kind::Field { a, name } => {
            match resolve(&eff_ty(a, frame, aliases), aliases) {
                Ty::Struct(fields) => fields
                    .iter()
                    .find(|(f, _)| f == name)
                    .map(|(_, ft)| field_paired(ft, aliases))
                    .unwrap_or(false),
                _ => false,
            }
        }
        _ => false,
    }
}

/// Tipo efectivo de despacho para una lectura: el declarado de la
/// variable (frame), no el ensanchado del checker (`Bool | none`,
/// no `Bool | Int`). Para el resto de nodos, su tipo estatico.
fn eff_ty(n: &Node, frame: &Frame, aliases: &Aliases) -> Ty {
    if matches!(n.kind, Kind::Var(_)) {
        if n.slot.get() != -1 {
            if let Some(t) = frame.var_tys.get(&n.slot.get()) {
                return t.clone();
            }
        } else if n.cap_idx.get() >= 0 {
            if let Some(t) = frame.cap_tys.get(&(n.cap_idx.get() as usize)) {
                return t.clone();
            }
        }
    }
    if let Kind::Index { a, .. } = &n.kind {
        // el elemento declarado del contenedor, no el ensanchado
        // del checker (`[Int | none][i]` -> `Int | none`)
        let ct = eff_ty(a, frame, aliases);
        return match resolve(&ct, aliases) {
            Ty::List(e, ..) => (*e).clone(),
            Ty::Map(_, v, ..) => Ty::union((*v).clone(), Ty::None_),
            _ => n.ty(),
        };
    }
    if let Kind::Field { a, name } = &n.kind {
        // el tipo declarado del campo, no el ensanchado del
        // checker (`[Int | none: Text]` de `p.m` no es `[Int: Text]`)
        let ct = eff_ty(a, frame, aliases);
        return match resolve(&ct, aliases) {
            Ty::Struct(fs) => fs
                .iter()
                .find(|(f, _)| f == name)
                .map(|(_, ft)| ft.clone())
                .unwrap_or_else(|| n.ty()),
            _ => n.ty(),
        };
    }
    n.ty()
}

/// Tag en memoria si `n` es una variable local etiquetada.
fn tagged_real(n: &Node, frame: &Frame, aliases: &Aliases) -> Option<i32> {
    if needs_form_tag(&eff_ty(n, frame, aliases), aliases) {
        var_tag_slot(n, frame)
    } else {
        None
    }
}

/// Clase numerica estatica: 0 entero, 1 real, 2 otro.
/// ¿Puede el valor de `n` tener forma entera cruda en tiempo de
/// ejecucion? (un Int dentro de un contexto Real; ver jcc_intform).
/// Los literales float y las expresiones puramente flotantes tienen
/// siempre bits f64: discriminar ahi romperia, p. ej., `print(0.0)`
/// (sus bits son el entero 0) o `x + 0.0` con x entera (debe dar
/// flotante). Conservador en el resto: true.
fn may_intform(n: &Node, aliases: &Aliases) -> bool {
    match &n.kind {
        Kind::Lit(Lit::Float(_)) => false,
        Kind::Lit(_) => true,
        Kind::Var(_) | Kind::Call { .. } | Kind::Index { .. }
        | Kind::Field { .. } => {
            let t = n.ty();
            is_intlike_ty(&t, aliases) || is_real_ty(&t, aliases)
        }
        Kind::Neg { a } => may_intform(a, aliases),
        Kind::Bin { op, a, b } => {
            matches!(op.as_str(), "+" | "-" | "*" | "/" | "%")
                && may_intform(a, aliases)
                && may_intform(b, aliases)
        }
        _ => true,
    }
}

/// Fusion de dos formas compatibles numericamente (Int ~ Real en
/// cualquier anidacion): el espec compara por valor numerico en
/// profundidad (`[1] == [1.0]`, `{"a": 1} == {"a": 1.0}` son true).
fn pres_unwrap(s: &EqShape) -> &EqShape {
    match s {
        EqShape::Pres(i) => i,
        _ => s,
    }
}

fn merge_numeric_shapes(sa: &EqShape, sb: &EqShape) -> Option<EqShape> {
    if sa == sb {
        return Some(sa.clone());
    }
    // Comparacion mixta por clase (T-0028): si algun lado es
    // Mix, la compatibilidad siempre es posible en runtime
    // (emit_eq_mix despacha por clase y cada subcomparacion
    // reaplica su propia compuerta); aca solo se señala Some.
    if matches!(sa, EqShape::Mix(..)) || matches!(sb, EqShape::Mix(..)) {
        let (sa_sc, sa_pt) = mix_parts(sa);
        let (sb_sc, sb_pt) = mix_parts(sb);
        let sc = match (&sa_sc, &sb_sc) {
            (Some(a), Some(b)) => {
                merge_numeric_shapes(a, b).or_else(|| Some(a.clone()))
            }
            (Some(a), None) => Some(a.clone()),
            (None, Some(b)) => Some(b.clone()),
            (None, None) => None,
        };
        let pt = match (&sa_pt, &sb_pt) {
            (Some(a), Some(b)) => {
                merge_numeric_shapes(a, b).or_else(|| Some(a.clone()))
            }
            (Some(a), None) => Some(a.clone()),
            (None, Some(b)) => Some(b.clone()),
            (None, None) => None,
        };
        return Some(match (sc, pt) {
            (Some(sc), Some(pt)) => {
                EqShape::Mix(Box::new(sc), Box::new(pt))
            }
            (Some(sc), None) => sc,
            (None, Some(pt)) => pt,
            (None, None) => sa.clone(),
        });
    }
    // Presencia contra forma pelona: compatibilidad por la base
    // (la presencia la decide el tag en los brazos contenedores)
    let (sa, sb) = (pres_unwrap(sa), pres_unwrap(sb));
    if sa == sb {
        return Some(sa.clone());
    }
    match (sa, sb) {
        (EqShape::Int, EqShape::Real) | (EqShape::Real, EqShape::Int) => {
            Some(EqShape::Real)
        }
        (EqShape::Int, EqShape::Bool) | (EqShape::Bool, EqShape::Int) => {
            // True == 1 en el espec (como Python): el payload
            // crudo decide (True viaja como 1)
            Some(EqShape::Int)
        }
        (EqShape::Bool, EqShape::Real) | (EqShape::Real, EqShape::Bool) => {
            Some(EqShape::Real)
        }
        (EqShape::List(a, pa), EqShape::List(b, pb)) => {
            // la bandera fusionada solo decide compatibilidad: la
            // comparacion usa el layout de cada lado (emit_eq_shape)
            merge_numeric_shapes(a, b)
                .map(|m| EqShape::List(Box::new(m), *pa && *pb))
        }
        (EqShape::Map(ka, va, pva, pka), EqShape::Map(kb, vb, pvb, pkb)) => {
            Some(EqShape::Map(
                Box::new(merge_numeric_shapes(ka, kb)?),
                Box::new(merge_numeric_shapes(va, vb)?),
                *pva && *pvb,
                *pka && *pkb,
            ))
        }
        (EqShape::Struct(na, fa), EqShape::Struct(_, fb))
            if fa.len() == fb.len() =>
        {
            let mut out = Vec::new();
            for ((na, ta, pa), (nb, tb, _)) in fa.iter().zip(fb.iter()) {
                if na != nb {
                    return None;
                }
                out.push((
                    na.clone(),
                    merge_numeric_shapes(ta, tb)?,
                    *pa,
                ));
            }
            Some(EqShape::Struct(na.clone(), out))
        }
        _ => None,
    }
}

fn num_kind(t: &Ty, aliases: &Aliases) -> u8 {
    if is_real_ty(t, aliases) {
        1
    } else if is_intlike_ty(t, aliases) {
        0
    } else {
        2
    }
}

/// Como `num_kind`, pero una union numerica con `Real` (p. ej.
/// `Int | Real`) cuenta como clase real a efectos de comparar:
/// sus variables llevan tag de forma y la ruta etiquetada las
/// trata como numericas.
fn num_kind_eff(t: &Ty, aliases: &Aliases) -> u8 {
    if numeric_union_real(t, aliases) {
        1
    } else {
        num_kind(t, aliases)
    }
}

/// Forma de un operando de comparacion: entera o float estatica,
/// dinamica por tag (r9/r8 en la ruta etiquetada) o ambigua (el
/// llamador cae al comportamiento por rango).
#[derive(Clone, Copy, PartialEq)]
enum CmpForm {
    Int,
    Float,
    Dyn,
    Amb,
}

fn cmp_form(
    n: &Node,
    dyn_tag: bool,
    frame: &Frame,
    aliases: &Aliases,
) -> CmpForm {
    if dyn_tag {
        return CmpForm::Dyn;
    }
    match &n.kind {
        Kind::Lit(Lit::Float(_)) => return CmpForm::Float,
        Kind::Lit(Lit::Int(_)) | Kind::Lit(Lit::Bool(_)) => {
            return CmpForm::Int
        }
        _ => {}
    }
    let et = eff_ty(n, frame, aliases);
    if is_intlike_ty(&et, aliases) {
        return CmpForm::Int;
    }
    if num_kind_eff(&et, aliases) != 2 {
        match form_of(n, frame) {
            NumForm::Int => return CmpForm::Int,
            NumForm::Float => return CmpForm::Float,
            NumForm::Unknown => {}
        }
    }
    CmpForm::Amb
}

/// Clase de un operando frente a una union `Bool`+numerico
/// (T-0028): `Bool`/`Int`/`Real` estaticas, `Dyn` (el tag en
/// r9/r8 decide: 3 = Bool, 1 = Real, 0 = Int), `Other` (puntero
/// u otro: nunca igual a un escalar Bool-mix; para orden, rc 2)
/// o `Amb` (sin forma resoluble: el llamador no enruta aqui).
#[derive(Clone, Copy, PartialEq)]
enum BoolMixClass {
    Bool,
    Int,
    Real,
    Dyn,
    Other,
    Amb,
}

fn bool_mix_class(
    n: &Node,
    frame: &Frame,
    aliases: &Aliases,
) -> BoolMixClass {
    let eff = eff_ty(n, frame, aliases);
    if bool_scalar_mix(&eff, aliases) {
        return BoolMixClass::Dyn;
    }
    if is_plain_bool_ty(&eff, aliases) {
        return BoolMixClass::Bool;
    }
    let trusted = var_tag_slot(n, frame).is_some()
        || paired_tag_read(n, frame, aliases)
        || cap_tagged_var(n, frame)
        || rcx_tagged(n, frame, aliases);
    if is_real_ty(&eff, aliases) {
        return match form_of(n, frame) {
            NumForm::Float => BoolMixClass::Real,
            NumForm::Int => BoolMixClass::Int,
            NumForm::Unknown => {
                if trusted {
                    BoolMixClass::Dyn
                } else {
                    BoolMixClass::Amb
                }
            }
        };
    }
    if is_intlike_ty(&eff, aliases) {
        return match form_of(n, frame) {
            NumForm::Float => BoolMixClass::Real,
            NumForm::Int => BoolMixClass::Int,
            NumForm::Unknown => {
                if trusted {
                    BoolMixClass::Dyn
                } else {
                    BoolMixClass::Int
                }
            }
        };
    }
    BoolMixClass::Other
}

/// ¿La igualdad `a == b` va por la ruta Bool-mix (tag 3)? Algun
/// lado es union Bool+escalar y ambos tienen clase resoluble.
fn bool_mix_eq_route(
    a: &Node,
    b: &Node,
    frame: &Frame,
    aliases: &Aliases,
) -> bool {
    (bool_scalar_mix(&eff_ty(a, frame, aliases), aliases)
        || bool_scalar_mix(&eff_ty(b, frame, aliases), aliases))
        && bool_mix_class(a, frame, aliases) != BoolMixClass::Amb
        && bool_mix_class(b, frame, aliases) != BoolMixClass::Amb
}

/// ¿El orden `a < b` va por la ruta Bool-mix? Sin clase `Other`.
fn bool_mix_ord_route(
    a: &Node,
    b: &Node,
    frame: &Frame,
    aliases: &Aliases,
) -> bool {
    (bool_scalar_mix(&eff_ty(a, frame, aliases), aliases)
        || bool_scalar_mix(&eff_ty(b, frame, aliases), aliases))
        && matches!(
            bool_mix_class(a, frame, aliases),
            BoolMixClass::Bool
                | BoolMixClass::Int
                | BoolMixClass::Real
                | BoolMixClass::Dyn
        )
        && matches!(
            bool_mix_class(b, frame, aliases),
            BoolMixClass::Bool
                | BoolMixClass::Int
                | BoolMixClass::Real
                | BoolMixClass::Dyn
        )
}

fn cmp_kind(t: &Ty, aliases: &Aliases) -> u8 {
    match resolve(t, aliases) {
        Ty::Range { .. } => 0,
        Ty::Base(b) if b == "Int" => 0,
        Ty::Base(b) if b == "Bool" => 1,
        Ty::Name(..) => 2,
        Ty::None_ => 4,
        _ => 3,
    }
}

/// Layout de un struct en memoria: (offset, pareado) por campo y
/// total en bytes. Palabra 0: id nominal del constructor
/// (T-0030); los campos siguen. Campo `Real` exacto: (payload,
/// tag), 16 bytes; el resto, 8 (T-0026 fase 1, contenedores).
fn struct_layout(
    fields: &[(String, Ty)],
    aliases: &Aliases,
) -> (Vec<(i32, bool)>, i32) {
    let mut out = Vec::with_capacity(fields.len());
    let mut off = 8; // palabra 0: id nominal del constructor
    for (_, ft) in fields {
        let paired = field_paired(ft, aliases);
        out.push((off, paired));
        off += if paired { 16 } else { 8 };
    }
    (out, off)
}

/// Layout del struct de `t` (vacio si no es struct).
fn layout_of_ty(t: &Ty, aliases: &Aliases) -> (Vec<(i32, bool)>, i32) {
    match resolve(t, aliases) {
        Ty::Struct(fields) => struct_layout(&fields, aliases),
        _ => (Vec::new(), 0),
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


/// Disjuncion segura entre un valor constante y un tipo, a efectos de
/// forzar el fallo de la guarda: solo los cruces escalar Bool<->Int/
/// Real y Real<->Int/Bool (recursivamente en listas, mapas y campos
/// de struct) fuerzan; todo lo demas camina la guarda habitual.
fn value_disjoint(v: &Value, t: &Ty, aliases: &Aliases) -> bool {
    match (v, &resolve(t, aliases)) {
        (Value::Bool(_), Ty::Base(b)) => {
            matches!(b.as_str(), "Int" | "Real" | "Text" | "Bytes")
        }
        (Value::Bool(_), Ty::Range { .. }) => true,
        (Value::Int(_), Ty::Base(b)) => b == "Bool",
        (Value::Real(_), Ty::Base(b)) => {
            matches!(b.as_str(), "Int" | "Bool" | "Text" | "Bytes")
        }
        (Value::Real(f), Ty::Range { lo, hi, .. }) => {
            // disjunto si no es entero exacto o sale del rango
            // (bordes conservadores: el igual cae a la guarda)
            f.fract() != 0.0 || *f < *lo as f64 || *f > *hi as f64
        }
        (Value::Int(i), Ty::Range { lo, hi, .. }) => i < lo || i > hi,
        (Value::NoneVal, t) => {
            !(ty_admits_none(t, aliases)
                || matches!(resolve(t, aliases), Ty::Any))
        }
        (Value::List(xs), Ty::List(e, ..)) => {
            xs.iter().any(|x| value_disjoint(x, e, aliases))
        }
        (Value::Map(ps), Ty::Map(k, val, ..)) => ps.iter().any(|(pk, pv)| {
            value_disjoint(pk, k, aliases) || value_disjoint(pv, val, aliases)
        }),
        (Value::Struct(_, fs), Ty::Struct(ts)) => fs.iter().any(|(n, fv)| {
            ts.iter()
                .find(|(tn, _)| tn == n)
                .map(|(_, ft)| value_disjoint(fv, ft, aliases))
                .unwrap_or(false)
        }),
        (v, Ty::Union(a, b)) => {
            value_disjoint(v, a, aliases) && value_disjoint(v, b, aliases)
        }
        (v, Ty::Inter(a, b)) => {
            value_disjoint(v, a, aliases) || value_disjoint(v, b, aliases)
        }
        (v, Ty::Where { base, .. }) => value_disjoint(v, base, aliases),
        _ => false,
    }
}

/// Partes de un `push` cuyo elemento anadido es disjunto con el
/// elemento del tipo guarda: (elemento de la lista origen, tipo del
/// valor anadido).
fn push_fail_parts(e: &Node, g: &Ty, aliases: &Aliases) -> Option<(Ty, Ty)> {
    if !e.lib_push.get() {
        return None;
    }
    let args = match &e.kind {
        Kind::Call { args, .. } if args.len() == 2 => args,
        _ => return None,
    };
    let ge = match resolve(g, aliases) {
        Ty::List(x, ..) => (*x).clone(),
        _ => return None,
    };
    let elem0 = match resolve(&args[0].ty(), aliases) {
        Ty::List(x, ..) => (*x).clone(),
        _ => return None,
    };
    let tv = args[1].ty();
    if subset3(&tv, &ge, aliases) == Trit::No
        && subset3(&ge, &tv, aliases) == Trit::No
    {
        Some((elem0, tv))
    } else {
        None
    }
}

/// ¿Un valor de forma flotante pertenece jamas a `t`? (fit_in del
/// espec: el float solo cabe en Real, en un rango si es entero
/// exacto, o en Any). Para escalares no numericos y todo tipo
/// puntero la respuesta es no, vengan de donde vengan.
fn float_never_fits(t: &Ty, aliases: &Aliases) -> bool {
    match resolve(t, aliases) {
        Ty::Base(b) => matches!(b.as_str(), "Int" | "Bool" | "Text" | "Bytes"),
        Ty::List(..)
        | Ty::Map(..)
        | Ty::Struct(..)
        | Ty::Chan(..)
        | Ty::Shared(..)
        | Ty::Permit(..)
        | Ty::Func(..)
        | Ty::None_
        | Ty::Never => true,
        Ty::Union(a, b) => {
            float_never_fits(&a, aliases) && float_never_fits(&b, aliases)
        }
        Ty::Inter(a, b) => {
            float_never_fits(&a, aliases) || float_never_fits(&b, aliases)
        }
        Ty::Where { base, .. } => float_never_fits(&base, aliases),
        _ => false,
    }
}

/// Literal con un elemento/clave/valor/campo de forma flotante
/// estatica contra un destino que nunca la admite: el builder
/// guarda sin tags en los layouts no pareados y el recorrido de
/// la guarda solo veria el payload, asi que un 0.0 cabria en un
/// [Bool] (salida falsa). La pertenencia falla siempre (rc 1).
fn literal_float_disjoint(
    e: &Node,
    g: &Ty,
    frame: &Frame,
    aliases: &Aliases,
) -> bool {
    if form_of(e, frame) == NumForm::Float && float_never_fits(g, aliases) {
        return true;
    }
    match (&e.kind, resolve(g, aliases)) {
        (Kind::List { elems }, Ty::List(et, ..)) => elems
            .iter()
            .any(|x| literal_float_disjoint(x, &et, frame, aliases)),
        (Kind::Map { pairs }, Ty::Map(kt, vt, ..)) => pairs.iter().any(|(k, v)| {
            literal_float_disjoint(k, &kt, frame, aliases)
                || literal_float_disjoint(v, &vt, frame, aliases)
        }),
        (Kind::Ctor { args, .. }, Ty::Struct(fields)) => args.iter().any(|a| {
            fields
                .iter()
                .find(|(n, _)| n == &a.name)
                .map(|(_, ft)| literal_float_disjoint(&a.v, ft, frame, aliases))
                .unwrap_or(false)
        }),
        (_, Ty::Union(a, b)) => {
            literal_float_disjoint(e, &a, frame, aliases)
                && literal_float_disjoint(e, &b, frame, aliases)
        }
        (_, Ty::Inter(a, b)) => {
            literal_float_disjoint(e, &a, frame, aliases)
                || literal_float_disjoint(e, &b, frame, aliases)
        }
        (_, Ty::Where { base, .. }) => literal_float_disjoint(e, &base, frame, aliases),
        _ => false,
    }
}

/// ¿La guarda de `e` contra `g` debe fallar siempre? Valor constante
/// disjunto con `g`, literal con forma flotante disjunta, o
/// `push` con el valor anadido disjunto.
/// ¿La guarda del nodo rechaza siempre el valor (constante
/// disjunta o literal con elemento disjunto)? En ese caso la
/// copia/conversion que los sitios de emision hacen tras la
/// guarda es inalcanzable en runtime (la guarda falla con rc 1
/// antes): saltarla conserva el rc 1 exacto del espec en vez de
/// disparar una compuerta rc 2 de representacion sobre un valor
/// que nunca llega a almacenarse.
fn guard_always_fails(e: &Node, frame: &Frame, aliases: &Aliases) -> bool {
    match e.guard.borrow().clone() {
        Some(g) => guard_force_fail(e, &g, frame, aliases),
        None => false,
    }
}

fn guard_force_fail(e: &Node, g: &Ty, frame: &Frame, aliases: &Aliases) -> bool {
    if let Some(v) = const_eval(e) {
        return value_disjoint(&v, g, aliases);
    }
    literal_float_disjoint(e, g, frame, aliases)
        || push_fail_parts(e, g, aliases).is_some()
}

/// Registra (si falta) la impresora del mensaje de guarda de un push
/// disjunto y devuelve su etiqueta: la lista nueva se imprime con la
/// impresora del elemento origen salvo el ultimo elemento, que lleva
/// la del valor anadido (como formatea el espec el valor real).
fn register_pushfail_printer(
    a: &mut Asm,
    e: &Node,
    g: &Ty,
    aliases: &Aliases,
) -> Option<String> {
    let (elem0, tv) = push_fail_parts(e, g, aliases)?;
    if !printable(&elem0, aliases) || !printable(&tv, aliases) {
        return None;
    }
    let rest = q_printer_nested(&elem0, aliases);
    let last = q_printer_nested(&tv, aliases);
    register_print_ty(a, &elem0, aliases);
    register_print_ty(a, &tv, aliases);
    let clean = |s: &str| {
        s.chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect::<String>()
    };
    // el layout que se imprime es el que el `push` produjo:
    // pareado si el resultado quedo ensanchado a forma pareada
    // (`Int | Bool`, T-0028) o si la fuente lo era y el
    // resultado no es un mixto plano `Real | puntero` (caso
    // estrecho: la fuente se convierte bajando tags).
    let res_paired = list_paired(&e.ty(), aliases);
    let src_paired = match &e.kind {
        Kind::Call { args, .. } if args.len() == 2 => {
            list_paired(&args[0].ty(), aliases)
        }
        _ => false,
    };
    let narrow = src_paired
        && !res_paired
        && match resolve(&e.ty(), aliases) {
            Ty::List(et, ..) => mixed_real_ptr(&et, aliases).is_some(),
            _ => false,
        };
    let paired = res_paired || (src_paired && !narrow);
    let name = if paired {
        format!("q_pushfailp_{}_{}", clean(&rest), clean(&last))
    } else {
        format!("q_pushfail_{}_{}", clean(&rest), clean(&last))
    };
    if !a.pushfail_printers.iter().any(|(n, _, _, _)| *n == name) {
        a.pushfail_printers.push((name.clone(), rest, last, paired));
    }
    Some(name)
}

fn guard_msg(e: &Node, g: &Ty, aliases: &Aliases) -> Result<String, StaticError> {
    let v = match const_eval(e) {
        // Var con tipo Name que es alias (struct): const_eval lo
        // confunde con un atomo; el valor va por la via dinamica
        Some(Value::Atom(n)) if aliases.contains_key(&n) => {
            return Err(unsupported(
                e,
                "guard message needs a constant value",
            ))
        }
        Some(v) => v.fmt(),
        None => {
            // El fmt del espec para estos handles es fijo.
            match resolve(g, aliases) {
                Ty::Chan(_, ..) => "<channel>".to_string(),
                Ty::Shared(_, ..) | Ty::Permit(_, ..) => "<shared>".to_string(),
                Ty::Func(..) => "?".to_string(),
                _ => {
                    return Err(unsupported(
                        e,
                        "guard message needs a constant value",
                    ))
                }
            }
        }
    };
    Ok(format!(
        "value {v} does not fit {} (line {})",
        tino_syntax::types::render(g, aliases, true),
        e.line
    ))
}

/// ¿El tipo admite `none` (miembro `None_` en la union, tras
/// desenvolver alias, `Where` e `Inter`)?
fn ty_admits_none(t: &Ty, aliases: &Aliases) -> bool {
    match resolve(t, aliases) {
        Ty::None_ => true,
        Ty::Union(a, b) => {
            ty_admits_none(&a, aliases) || ty_admits_none(&b, aliases)
        }
        Ty::Inter(a, b) => {
            ty_admits_none(&a, aliases) && ty_admits_none(&b, aliases)
        }
        Ty::Where { base, .. } => ty_admits_none(&base, aliases),
        _ => false,
    }
}

/// Como `unsupported` pero sin nodo (errores en caminos de copia
/// sin nodo a mano): el CLI lo reporta igual, en rc 2.
fn unsupported_plain(what: &str) -> StaticError {
    StaticError {
        file: None,
        msg: format!("the compiler does not support this yet: {what}"),
        line: 1,
        col: 1,
        length: 1,
        note: Some(
            "the reference interpreter (spec/) already implements it; \
             the compiler catches up in the next step"
                .to_string(),
        ),
        help: None,
    }
}

fn unsupported(e: &Node, what: &str) -> StaticError {
    StaticError {
        file: None,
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
            Lit::Bytes(b) => Some(Value::Bytes(b.clone())),
            Lit::Float(f) => Some(Value::Real(*f)),
            Lit::None_ => Some(Value::NoneVal),
        },
        Kind::List { elems } => {
            let mut out = Vec::new();
            for x in elems {
                out.push(const_eval(x)?);
            }
            Some(Value::List(out))
        }
        Kind::Map { pairs } => {
            // espejo del dict del espec: llave repetida reemplaza el
            // valor y conserva la primera posicion
            let mut out: Vec<(Value, Value)> = Vec::new();
            for (kx, vx) in pairs {
                let k = const_eval(kx)?;
                let v = const_eval(vx)?;
                if let Some(slot) = out.iter_mut().find(|(ok, _)| ok.fmt() == k.fmt()) {
                    slot.1 = v;
                } else {
                    out.push((k, v));
                }
            }
            Some(Value::Map(out))
        }
        Kind::Ctor { name, args } => {
            let mut out = Vec::new();
            for a in args {
                out.push((a.name.clone(), const_eval(&a.v)?));
            }
            Some(Value::Struct(name.clone(), out))
        }
        Kind::Var(_) => match e.ty.borrow().clone()? {
            Ty::Name(n, _, _) => Some(Value::Atom(n)),
            _ => None,
        },
        Kind::Neg { a } => match const_eval(a)? {
            Value::Int(v) => Some(Value::Int(v.wrapping_neg())),
            Value::Real(f) => Some(Value::Real(-f)),
            _ => None,
        },
        Kind::Bin { op, a, b } => {
            let x = const_eval(a)?;
            let y = const_eval(b)?;
            let num = |v: &Value| match v {
                Value::Int(i) => Some((*i as f64, false)),
                Value::Real(f) => Some((*f, true)),
                _ => None,
            };
            if let (Some((xf, xr)), Some((yf, yr))) = (num(&x), num(&y)) {
                if xr || yr {
                    return Some(match op.as_str() {
                        "+" => Value::Real(xf + yf),
                        "-" => Value::Real(xf - yf),
                        "*" => Value::Real(xf * yf),
                        "/" => Value::Real(xf / yf),
                        "%" => {
                            let mut r = xf % yf;
                            if r != 0.0 && (r < 0.0) != (yf < 0.0) {
                                r += yf;
                            }
                            Value::Real(r)
                        }
                        "==" => Value::Bool(xf == yf),
                        "<>" => Value::Bool(xf != yf),
                        "<" => Value::Bool(xf < yf),
                        "<=" => Value::Bool(xf <= yf),
                        ">" => Value::Bool(xf > yf),
                        ">=" => Value::Bool(xf >= yf),
                        _ => return None,
                    });
                }
            }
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
                ("+", Value::Text(p), Value::Text(q)) => {
                    Some(Value::Text(format!("{p}{q}")))
                }
                _ => None,
            }
        }
        Kind::Call { args, .. } if e.lib_push.get() && args.len() == 2 => {
            match const_eval(&args[0])? {
                Value::List(mut xs) => {
                    xs.push(const_eval(&args[1])?);
                    Some(Value::List(xs))
                }
                _ => None,
            }
        }
        Kind::Index { a, idx } => {
            let base = const_eval(a)?;
            let iv = const_eval(idx)?;
            match (base, iv) {
                (Value::List(xs), Value::Int(i)) => {
                    let n = xs.len() as i64;
                    let real = if i < 0 { i + n } else { i };
                    if (0..n).contains(&real) {
                        Some(xs[real as usize].clone())
                    } else {
                        None
                    }
                }
                (Value::Map(ps), k) => Some(
                    ps.iter()
                        .find(|(ok, _)| ok.fmt() == k.fmt())
                        .map(|(_, v)| v.clone())
                        .unwrap_or(Value::NoneVal),
                ),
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

// --------------------------------------------------------------- RFC 0007
// Runtime de concurrencia: scheduler FIFO cooperativo (tareas con pila
// propia via mmap, cambio de contexto en los bloqueos) y canales.
// Convenciones de objetos (heap):
//   Chan:   [0]=cap [8]=len [16]=head [24]=queue(ptr alloc slots)
//           [32]=send_head [40]=send_tail [48]=recv_head [56]=recv_tail
//           [64]=alloc (slots reservados; la cola crece perezosa)
//           [32]=send_head [40]=send_tail [48]=recv_head [56]=recv_tail
//   Cap:    [0]=block(ptr) ; Block: [0]=valor
//   Task:   [0]=tid [8]=state(0 listo,1 corriendo,2 bloqueado,3 hecho)
//           [16]=rsp guardado [24]=depth [32]=block_line [40]=result
//           [48]=pending [56]=wait_next [64]=all_next [72]=stack_base
//           [80]=clos [88]=nargs [96]=change_mask [112]=spawn_line
//           [120..]=argumentos en linea

impl Asm {
    /// mov dst, src (64 bits)
    fn mov_rr(&mut self, dst: Reg, src: Reg) {
        self.b.push(rex(src, dst));
        self.b.push(0x89);
        self.b.push(0xC0 | (code(src) << 3) | code(dst));
    }
    /// add dst, src
    fn add_rr(&mut self, dst: Reg, src: Reg) {
        self.b.push(rex(src, dst));
        self.b.push(0x01);
        self.b.push(0xC0 | (code(src) << 3) | code(dst));
    }
    /// sub dst, src
    fn sub_rr(&mut self, dst: Reg, src: Reg) {
        self.b.push(rex(src, dst));
        self.b.push(0x29);
        self.b.push(0xC0 | (code(src) << 3) | code(dst));
    }
    /// cmp a, b
    fn cmp_rr(&mut self, a: Reg, b: Reg) {
        self.b.push(rex(b, a));
        self.b.push(0x39);
        self.b.push(0xC0 | (code(b) << 3) | code(a));
    }
    /// test a, b
    fn test_rr(&mut self, a: Reg, b: Reg) {
        self.b.push(rex(b, a));
        self.b.push(0x85);
        self.b.push(0xC0 | (code(b) << 3) | code(a));
    }
    /// mov dst, imm32 (signo extendido)
    fn mov_ri32(&mut self, dst: Reg, v: i32) {
        self.b.push(rex(Reg::Rax, dst));
        self.b.push(0xC7);
        self.b.push(0xC0 | code(dst));
        self.b.extend(&v.to_le_bytes());
    }
    /// movabs dst, imm64
    fn movabs_r64(&mut self, dst: Reg, v: u64) {
        self.b.push(rex(Reg::Rax, dst));
        self.b.push(0xB8 + code(dst));
        self.b.extend(&v.to_le_bytes());
    }
    fn alu_ri32(&mut self, dst: Reg, ext: u8, v: i32) {
        self.b.push(rex(Reg::Rax, dst));
        if (-128..=127).contains(&v) {
            self.b.push(0x83);
            self.b.push(0xC0 | (ext << 3) | code(dst));
            self.b.push(v as u8);
        } else {
            self.b.push(0x81);
            self.b.push(0xC0 | (ext << 3) | code(dst));
            self.b.extend(&v.to_le_bytes());
        }
    }
    /// add dst, imm
    fn add_ri32(&mut self, dst: Reg, v: i32) {
        self.alu_ri32(dst, 0, v);
    }
    /// and dst, imm
    fn and_ri32(&mut self, dst: Reg, v: i32) {
        self.alu_ri32(dst, 4, v);
    }
    /// cmp dst, imm
    fn cmp_ri32(&mut self, dst: Reg, v: i32) {
        self.alu_ri32(dst, 7, v);
    }
    fn modrm_mem(&mut self, reg: Reg, base: Reg, off: i32) {
        let rm = code(base);
        let need_sib = rm == 4; // rsp
        if off == 0 && rm != 5 && !need_sib {
            self.b.push((code(reg) << 3) | rm);
        } else if (-128..=127).contains(&off) {
            self.b.push(0x40 | (code(reg) << 3) | rm);
            if need_sib {
                self.b.push(0x24);
            }
            self.b.push(off as u8);
        } else {
            self.b.push(0x80 | (code(reg) << 3) | rm);
            if need_sib {
                self.b.push(0x24);
            }
            self.b.extend(&off.to_le_bytes());
        }
    }
    /// mov dst, [base+off]
    fn load_mem(&mut self, dst: Reg, base: Reg, off: i32) {
        self.b.push(rex(dst, base));
        self.b.push(0x8B);
        self.modrm_mem(dst, base, off);
    }
    /// mov [base+off], src
    fn store_mem(&mut self, base: Reg, src: Reg, off: i32) {
        self.b.push(rex(src, base));
        self.b.push(0x89);
        self.modrm_mem(src, base, off);
    }
    /// lea dst, [base+off]
    fn lea_mem(&mut self, dst: Reg, base: Reg, off: i32) {
        self.b.push(rex(dst, base));
        self.b.push(0x8D);
        self.modrm_mem(dst, base, off);
    }
    fn push_reg(&mut self, r: Reg) {
        if (r as u8) >= 8 {
            self.b.push(0x41);
        }
        self.b.push(0x50 + code(r));
    }
    fn pop_reg(&mut self, r: Reg) {
        if (r as u8) >= 8 {
            self.b.push(0x41);
        }
        self.b.push(0x58 + code(r));
    }
    /// Carga una global del segmento RW en dst (usa r10 de scratch).
    fn load_global(&mut self, dst: Reg, addr: u64) {
        self.movabs_r64(Reg::R10, addr);
        self.load_mem(dst, Reg::R10, 0);
    }
    /// Guarda src en una global del segmento RW (usa r10 de scratch).
    fn store_global(&mut self, addr: u64, src: Reg) {
        self.movabs_r64(Reg::R10, addr);
        self.store_mem(Reg::R10, src, 0);
    }

    /// Nombre de builtin de concurrencia si `f` lo denota (palabra de
    /// biblioteca no sombreada por el usuario ni por una variable local).
    fn conc_builtin_name(&self, f: &Node) -> Option<String> {
        let name = match &f.kind {
            Kind::Var(n) => n.clone(),
            _ => return None,
        };
        if f.slot.get() != -1 || f.cap_idx.get() >= 0 {
            return None;
        }
        if self.user_funcs.contains(&name) || self.atom_map.contains_key(&name) {
            return None;
        }
        match name.as_str() {
            "channel" | "send" | "recv" | "shared" | "permit" | "reclaim"
            | "get" | "set" => Some(name),
            _ => None,
        }
    }

    /// Como conc_builtin_name pero para la biblioteca general
    /// (RFC 0008): push/read/save/text sin sombrear.
    fn lib_builtin_name(&self, f: &Node) -> Option<String> {
        let name = match &f.kind {
            Kind::Var(n) => n.clone(),
            _ => return None,
        };
        if f.slot.get() != -1 || f.cap_idx.get() >= 0 {
            return None;
        }
        if self.user_funcs.contains(&name) || self.atom_map.contains_key(&name) {
            return None;
        }
        match name.as_str() {
            "push" | "read" | "save" | "text" => Some(name),
            _ => None,
        }
    }

    /// Emite una llamada abuiltin de concurrencia; deja el resultado en rax.
    fn emit_conc(
        &mut self,
        name: &str,
        e: &Node,
        args: &[Node],
        frame: &Frame,
        ctx: &mut Ctx,
        aliases: &Aliases,
    ) -> Result<(), StaticError> {
        let arity = |want: usize, a: &mut Asm| -> Result<(), StaticError> {
            if args.len() != want {
                return Err(internal("conc builtin: arity"));
            }
            let _ = a;
            Ok(())
        };
        match name {
            "channel" => {
                arity(1, self)?;
                self.emit(&args[0], frame, ctx, aliases)?;
                self.pop_rax();
                let fail = self.new_fail(
                    &format!("channel capacity (line {})", e.line),
                    ctx.upto,
                );
                self.b.extend(&[0x48, 0x83, 0xF8, 0x00]); // cmp rax, 0
                self.jcc(12, &fail); // jl: capacidad negativa
                self.mov_rdi_rax();
                // todo canal lleva cola de tags: el tipo del nodo
                // channel() es Chan(Any) y el destino (declarado,
                // inferido, parametro o retorno) no siempre se ve
                // aqui; el coste es un array de alloc*8 bytes.
                self.call("r_chan_new_t");
            }
            "send" => {
                arity(2, self)?;
                self.emit(&args[0], frame, ctx, aliases)?;
                self.emit(&args[1], frame, ctx, aliases)?;
                self.pop_reg(Reg::Rsi); // valor
                self.pop_reg(Reg::Rdi); // canal
                self.mov_ri32(Reg::Rdx, e.line as i32);
                // el tag viaja en rcx (la rutina lo lee solo si el
                // canal lleva cola de tags)
                self.emit_tag_for(&args[1], frame, aliases);
                self.call("r_chan_send");
            }
            "recv" => {
                arity(1, self)?;
                self.emit(&args[0], frame, ctx, aliases)?;
                self.pop_reg(Reg::Rdi);
                self.mov_ri32(Reg::Rsi, e.line as i32);
                self.call("r_chan_recv");
            }
            "shared" => {
                arity(1, self)?;
                self.emit(&args[0], frame, ctx, aliases)?;
                self.pop_rax();
                if is_aggregate(&args[0].ty(), aliases) {
                    self.emit_copy(&args[0].ty(), frame, ctx, aliases)?;
                }
                self.push_rax(); // valor inicial
                heap_alloc(self, 8); // bloque
                self.mov_rr(Reg::Rcx, Reg::Rax);
                self.pop_rax(); // valor
                self.store_mem(Reg::Rcx, Reg::Rax, 0);
                self.mov_rr(Reg::Rax, Reg::Rcx);
                self.push_rax(); // bloque (en rcx)
                heap_alloc(self, 8); // capacidad
                self.mov_rr(Reg::Rcx, Reg::Rax);
                self.pop_rax(); // bloque
                self.store_mem(Reg::Rcx, Reg::Rax, 0);
                self.mov_rr(Reg::Rax, Reg::Rcx);
            }
            "permit" | "reclaim" => {
                arity(1, self)?;
                self.emit(&args[0], frame, ctx, aliases)?;
                self.pop_rax(); // la misma capacidad
            }
            "get" => {
                arity(1, self)?;
                self.emit(&args[0], frame, ctx, aliases)?;
                self.pop_rax(); // capacidad
                self.b.extend(&[0x48, 0x8B, 0x00]); // mov rax,[rax] bloque
                self.b.extend(&[0x48, 0x8B, 0x00]); // mov rax,[rax] valor
                if is_aggregate(&e.ty(), aliases) {
                    self.emit_copy(&e.ty(), frame, ctx, aliases)?;
                }
            }
            "set" => {
                arity(2, self)?;
                self.emit(&args[0], frame, ctx, aliases)?;
                self.emit(&args[1], frame, ctx, aliases)?;
                if is_aggregate(&args[1].ty(), aliases) {
                    self.pop_rax();
                    self.emit_copy(&args[1].ty(), frame, ctx, aliases)?;
                    self.push_rax();
                }
                self.pop_reg(Reg::Rcx); // valor
                self.pop_rax(); // capacidad
                self.b.extend(&[0x48, 0x8B, 0x00]); // mov rax,[rax] bloque
                self.store_mem(Reg::Rax, Reg::Rcx, 0);
                self.mov_rax_imm32(0);
            }
            _ => return Err(internal("conc builtin desconocido")),
        }
        Ok(())
    }

    /// Emite un `spawn f(args)`: el callee y los argumentos se evaluan en
    /// el llamador (como en spec) y se crea la tarea con r_task_create.
    /// Tipos de parametro del callee de una llamada (para etiquetar
    /// los argumentos `Real` al marshalar): la firma registrada de
    /// la funcion o el tipo `Func` del valor callee.
    fn call_param_tys(&self, f: &Node, aliases: &Aliases) -> Vec<Ty> {
        if let Kind::Var(name) = &f.kind {
            if let Some(ps) = self.fn_param_tys.get(name) {
                return ps.clone();
            }
        }
        match resolve(&f.ty(), aliases) {
            Ty::Func(ps, _) => ps.clone(),
            _ => Vec::new(),
        }
    }

    fn emit_spawn(
        &mut self,
        call: &Node,
        f: &Node,
        args: &[Node],
        frame: &Frame,
        ctx: &mut Ctx,
        aliases: &Aliases,
    ) -> Result<(), StaticError> {
        // El arreglo de argumentos de la tarea lleva una mascara de
        // tags y una region de tags tras los payloads
        // ([tag_mask][payload0..][tag0..]), como el cierre fnlit:
        // el trampolin empuja payload+tag por parametro etiquetado
        // (T-0026: spawn con Real ya no es rc 2).
        let param_tys = self.call_param_tys(f, aliases);
        let n = args.len();
        let mut tag_mask: u64 = 0;
        for (i, t) in param_tys.iter().enumerate() {
            if tag_candidate(t, aliases) && i < 64 {
                tag_mask |= 1u64 << i;
            }
        }
        self.emit(f, frame, ctx, aliases)?; // cierre en la pila
        heap_alloc(self, (8 * (2 * n + 1)) as i64);
        self.push_rax(); // arreglo de argumentos; pila: [array, clos]
        self.load_mem(Reg::Rcx, Reg::Rsp, 0); // array
        self.movabs_r64(Reg::Rax, tag_mask);
        self.store_mem(Reg::Rcx, Reg::Rax, 0); // [array] = tag_mask
        for (i, arg) in args.iter().enumerate() {
            let tagged = param_tys
                .get(i)
                .map_or(false, |t| tag_candidate(t, aliases));
            self.emit(arg, frame, ctx, aliases)?;
            let pty = param_tys.get(i).cloned();
            if is_aggregate(&arg.ty(), aliases)
                && (arg.change_sig.get()
                    || pty.as_ref().map_or(false, |pt| {
                        layout_differs(&arg.ty(), pt, aliases)
                    }))
                && !guard_always_fails(arg, frame, aliases)
            {
                // firma change sin concesion en spawn: copia (spec
                // cpy); y conversion de layout al tipo del parametro
                self.pop_rax();
                let dst = pty.unwrap_or_else(|| arg.ty());
                self.emit_copy_to(&arg.ty(), &dst, frame, ctx, aliases)?;
                self.load_mem(Reg::Rcx, Reg::Rsp, 0); // array
                self.store_mem(
                    Reg::Rcx,
                    Reg::Rax,
                    (8 + 8 * i) as i32,
                ); // [array+8+8i] = copia/convertida
                continue;
            }
            self.pop_rax(); // val (rcx conserva el tag de emit)
            if tagged {
                self.emit_tag_for(arg, frame, aliases);
                self.push_reg(Reg::Rcx); // [tag][array][clos]
            }
            let arr_off = if tagged { 8 } else { 0 };
            self.load_mem(Reg::Rdx, Reg::Rsp, arr_off); // array
            self.store_mem(Reg::Rdx, Reg::Rax, (8 + 8 * i) as i32);
            if tagged {
                self.pop_reg(Reg::Rcx); // tag
                self.store_mem(
                    Reg::Rdx,
                    Reg::Rcx,
                    (8 + 8 * n + 8 * i) as i32,
                );
            }
        }
        self.load_mem(Reg::Rdi, Reg::Rsp, 8); // clos
        self.load_mem(Reg::Rsi, Reg::Rsp, 0); // array
        self.b.extend(&[0x48, 0x83, 0xC4, 0x10]); // add rsp, 16
        self.mov_ri32(Reg::Rdx, n as i32);
        let mut mask: u64 = 0;
        for (i, a) in args.iter().enumerate() {
            if a.change_sig.get() && i < 64 {
                mask |= 1u64 << i;
            }
        }
        self.movabs_r64(Reg::Rcx, mask);
        self.mov_ri32(Reg::R8, 1); // depth inicial de la tarea (spec)
        self.mov_ri32(Reg::R9, call.line as i32);
        self.call("r_task_create");
        Ok(())
    }

    /// Emite una llamada a la biblioteca general (RFC 0008); el
    /// resultado queda en rax, como en emit_conc. Los fallos de E/S
    /// salen por r_fail_io con la ruta real (nunca un valor falso).
    fn emit_lib(
        &mut self,
        name: &str,
        e: &Node,
        args: &[Node],
        frame: &Frame,
        ctx: &mut Ctx,
        aliases: &Aliases,
    ) -> Result<(), StaticError> {
        match name {
            "push" => {
                // el layout lo manda el tipo resultado: si el
                // argumento ensancha el elemento a forma pareada
                // (`push([1], true)`) la fuente se convierte
                // subiendo tags; si la fuente era pareada y el
                // resultado es un mixto plano `Real | puntero`
                // (`push([2.5], "x")`) se convierte bajandolos
                // (los bits del Real ya viajan planos, T-0028)
                let src_lt = eff_ty(&args[0], frame, aliases);
                let src_paired = list_paired(&src_lt, aliases);
                let res_ty = e.ty();
                let res_paired = list_paired(&res_ty, aliases);
                let widen_to_paired = res_paired && !src_paired;
                let narrow_to_plain = src_paired
                    && !res_paired
                    && match resolve(&res_ty, aliases) {
                        Ty::List(et, ..) => {
                            mixed_real_ptr(&et, aliases).is_some()
                        }
                        _ => false,
                    };
                if widen_to_paired || (src_paired && !narrow_to_plain) {
                    // pareada: rdi = lista, rsi = payload,
                    // rdx = tag
                    self.emit(&args[0], frame, ctx, aliases)?;
                    self.pop_rax();
                    // T-0034: el resultado no comparte heap ni con
                    // la lista ni con el valor del llamante
                    {
                        let t0 = eff_ty(&args[0], frame, aliases);
                        let conv_dst = if widen_to_paired {
                            e.ty()
                        } else {
                            t0.clone()
                        };
                        if may_be_aggregate(&t0, aliases)
                            && (!is_fresh(&args[0].kind) || widen_to_paired)
                            && !guard_always_fails(&args[0], frame, aliases)
                        {
                            self.emit_private_copy(
                                &t0, &conv_dst, frame, ctx, aliases)?;
                        }
                    }
                    self.push_rax();
                    self.emit(&args[1], frame, ctx, aliases)?;
                    self.pop_rax(); // valor
                    {
                        let rt = e.ty();
                        let dst = match resolve(&rt, aliases) {
                            Ty::List(et, ..) => (*et).clone(),
                            _ => eff_ty(&args[1], frame, aliases),
                        };
                        let t1 = eff_ty(&args[1], frame, aliases);
                        if (may_be_aggregate(&t1, aliases)
                            || may_be_aggregate(&dst, aliases))
                            && !is_fresh(&args[1].kind)
                            && !guard_always_fails(&args[1], frame, aliases)
                        {
                            self.emit_private_copy(
                                &t1, &dst, frame, ctx, aliases)?;
                        }
                    }
                    self.emit_tag_for(&args[1], frame, aliases); // rcx = tag
                    self.b.extend(&[0x48, 0x89, 0xC6]); // mov rsi, rax
                    self.b.extend(&[0x48, 0x89, 0xCA]); // mov rdx, rcx
                    self.pop_reg(Reg::Rdi); // lista
                    self.call("r_list_push_real"); // rax = lista nueva
                } else {
                    self.emit(&args[0], frame, ctx, aliases)?;
                    self.pop_rax();
                    // T-0034: el resultado no comparte heap ni con
                    // la lista ni con el valor del llamante; en el
                    // caso estrecho la copia convierte al layout
                    // plano del resultado (T-0028)
                    {
                        let t0 = eff_ty(&args[0], frame, aliases);
                        let conv_dst = if narrow_to_plain {
                            e.ty()
                        } else {
                            t0.clone()
                        };
                        if may_be_aggregate(&t0, aliases)
                            && (!is_fresh(&args[0].kind) || narrow_to_plain)
                            && !guard_always_fails(&args[0], frame, aliases)
                        {
                            self.emit_private_copy(
                                &t0, &conv_dst, frame, ctx, aliases)?;
                        }
                    }
                    self.push_rax();
                    self.emit(&args[1], frame, ctx, aliases)?;
                    self.pop_rax();
                    {
                        let t0 = eff_ty(&args[0], frame, aliases);
                        let dst = if narrow_to_plain {
                            match resolve(&e.ty(), aliases) {
                                Ty::List(et, ..) => (*et).clone(),
                                _ => eff_ty(&args[1], frame, aliases),
                            }
                        } else {
                            match resolve(&t0, aliases) {
                                Ty::List(et, ..) => (*et).clone(),
                                _ => eff_ty(&args[1], frame, aliases),
                            }
                        };
                        let t1 = eff_ty(&args[1], frame, aliases);
                        if (may_be_aggregate(&t1, aliases)
                            || may_be_aggregate(&dst, aliases))
                            && !is_fresh(&args[1].kind)
                            && !guard_always_fails(&args[1], frame, aliases)
                        {
                            self.emit_private_copy(
                                &t1, &dst, frame, ctx, aliases)?;
                        }
                    }
                    self.push_rax();
                    self.pop_reg(Reg::Rsi); // valor
                    self.pop_reg(Reg::Rdi); // lista
                    self.call("r_list_push"); // rax = lista nueva
                }
            }
            "read" => {
                self.emit(&args[0], frame, ctx, aliases)?;
                self.pop_reg(Reg::Rdi); // ruta
                self.push_reg(Reg::Rdi); // guardarla para el fallo
                self.call("r_read_file"); // rax = Bytes o 0
                self.pop_reg(Reg::Rdi); // la ruta otra vez
                self.b.extend(&[0x48, 0x85, 0xC0]); // test rax, rax
                let ok = self.label();
                self.jcc(5, &ok); // jne: leyo bien
                self.mov_ri32(Reg::Rsi, e.line as i32);
                let pre = self.str_blob(b"cannot read ".to_vec());
                self.movabs_rax_label(&pre);
                self.mov_rr(Reg::Rdx, Reg::Rax);
                self.mov_ri32(Reg::Rcx, 12);
                self.call("r_fail_io"); // no retorna
                self.mark(&ok);
            }
            "save" => {
                self.emit(&args[0], frame, ctx, aliases)?;
                self.emit(&args[1], frame, ctx, aliases)?;
                self.pop_reg(Reg::Rsi); // datos
                self.pop_reg(Reg::Rdi); // ruta
                self.push_reg(Reg::Rdi); // guardarla para el fallo
                self.call("r_save_file"); // rax = 0 ok, 1 error
                self.pop_reg(Reg::Rdi); // la ruta otra vez
                self.b.extend(&[0x48, 0x85, 0xC0]); // test rax, rax
                let ok = self.label();
                self.jcc(4, &ok); // je: escribio bien
                self.mov_ri32(Reg::Rsi, e.line as i32);
                let pre = self.str_blob(b"cannot write ".to_vec());
                self.movabs_rax_label(&pre);
                self.mov_rr(Reg::Rdx, Reg::Rax);
                self.mov_ri32(Reg::Rcx, 13);
                self.call("r_fail_io"); // no retorna
                self.mark(&ok);
                self.mov_rax_imm32(0); // none
            }
            "text" => {
                self.emit(&args[0], frame, ctx, aliases)?;
                self.pop_reg(Reg::Rax); // puntero a los Bytes
                self.push_reg(Reg::Rax); // guardarlo: es el resultado
                self.mov_rr(Reg::Rdi, Reg::Rax);
                self.call("r_utf8_ok"); // rax = 1 valido, 0 no
                self.pop_reg(Reg::Rcx); // el puntero otra vez
                self.b.extend(&[0x48, 0x85, 0xC0]); // test rax, rax
                let fail = self.new_fail(
                    &format!("invalid UTF-8 (line {})", e.line),
                    ctx.upto,
                );
                self.jcc(4, &fail); // je: UTF-8 invalido
                // copia con clase Text: el `read` trae clase Bytes
                // y el valor devuelto ya es Text
                self.b.extend(&[0x51]); // push rcx (bytes)
                self.b.extend(&[0x48, 0x8B, 0x39]); // mov rdi, [rcx]
                self.b.extend(&[0x48, 0x83, 0xC7, 0x08]); // add rdi, 8
                self.call("r_alloc"); // rax = copia
                self.b.extend(&[0x59]); // pop rcx
                self.b.extend(&[0x48, 0x8B, 0x11]); // mov rdx, [rcx]
                self.b.extend(&[0x48, 0x89, 0x10]); // mov [rax], rdx
                self.b.extend(&[0x48, 0xC7, 0x40, 0xF8, 1, 0, 0, 0]); // clase Text
                self.b.extend(&[0x48, 0x8D, 0x78, 0x08]); // lea rdi, [rax+8]
                self.b.extend(&[0x48, 0x8D, 0x71, 0x08]); // lea rsi, [rcx+8]
                self.b.extend(&[0x48, 0x89, 0xD1]); // mov rcx, rdx
                self.b.extend(&[0xF3, 0xA4]); // rep movsb
            }
            _ => return Err(internal("lib builtin: name")),
        }
        Ok(())
    }
}

/// Nombre de builtin de concurrencia denotado por el nodo `f` en el
/// escaneo previo al punto de entrada (slots ya asignados por el binder).
fn conc_call_name(
    f: &Node,
    user_funcs: &std::collections::HashSet<String>,
) -> Option<String> {
    let name = match &f.kind {
        Kind::Var(n) => n.clone(),
        _ => return None,
    };
    if f.slot.get() != -1 || f.cap_idx.get() >= 0 {
        return None;
    }
    if user_funcs.contains(&name) {
        return None;
    }
    match name.as_str() {
        "channel" | "send" | "recv" | "shared" | "permit" | "reclaim"
        | "get" | "set" => Some(name),
        _ => None,
    }
}

/// ¿El nodo usa spawn o algun builtin de concurrencia? En ese caso el
/// programa entra por el scheduler (la tarea inicial es main o el
/// fragmento superior), igual que en el interprete de referencia.
fn node_uses_conc(
    e: &Node,
    user_funcs: &std::collections::HashSet<String>,
) -> bool {
    match &e.kind {
        Kind::Spawn { .. } => true,
        Kind::Call { f, args } => {
            if conc_call_name(f, user_funcs).is_some() {
                return true;
            }
            node_uses_conc(f, user_funcs)
                || args.iter().any(|a| node_uses_conc(a, user_funcs))
        }
        Kind::Bin { a, b, .. } => {
            node_uses_conc(a, user_funcs) || node_uses_conc(b, user_funcs)
        }
        Kind::Un { a } | Kind::Neg { a } | Kind::In { a, .. }
        | Kind::Field { a, .. } | Kind::Return { e: a } => {
            node_uses_conc(a, user_funcs)
        }
        Kind::Index { a, idx } => {
            node_uses_conc(a, user_funcs) || node_uses_conc(idx, user_funcs)
        }
        Kind::Ctor { args, .. } => {
            args.iter().any(|x| node_uses_conc(&x.v, user_funcs))
        }
        Kind::List { elems } => {
            elems.iter().any(|x| node_uses_conc(x, user_funcs))
        }
        Kind::Map { pairs } => pairs
            .iter()
            .any(|(k, v)| node_uses_conc(k, user_funcs)
                 || node_uses_conc(v, user_funcs)),
        Kind::Fnlit { body, .. } => {
            body.iter().any(|st| node_uses_conc(st, user_funcs))
        }
        Kind::If { cond, then, els, .. } => {
            node_uses_conc(cond, user_funcs)
                || then.iter().any(|st| node_uses_conc(st, user_funcs))
                || els.as_ref().map(|b| {
                    b.iter().any(|st| node_uses_conc(st, user_funcs))
                }).unwrap_or(false)
        }
        Kind::Each { seq, body, .. } => {
            node_uses_conc(seq, user_funcs)
                || body.iter().any(|st| node_uses_conc(st, user_funcs))
        }
        Kind::While { cond, body } => {
            node_uses_conc(cond, user_funcs)
                || body.iter().any(|st| node_uses_conc(st, user_funcs))
        }
        Kind::Loop { body } => {
            body.iter().any(|st| node_uses_conc(st, user_funcs))
        }
        Kind::Cases { scrut, arms, other } => {
            node_uses_conc(scrut, user_funcs)
                || arms.iter().any(|arm| {
                    node_uses_conc(&arm.pat, user_funcs)
                        || arm.body.iter()
                            .any(|st| node_uses_conc(st, user_funcs))
                })
                || other.as_ref().map(|b| {
                    b.iter().any(|st| node_uses_conc(st, user_funcs))
                }).unwrap_or(false)
        }
        Kind::VarDecl { init, .. } => node_uses_conc(init, user_funcs),
        Kind::Assign { init, path, .. } => {
            node_uses_conc(init, user_funcs)
                || path.iter().any(|step| {
                    if let tino_syntax::parser::TargetStep::Index { idx, .. } = step {
                        node_uses_conc(idx, user_funcs)
                    } else {
                        false
                    }
                })
        }
        Kind::ExprStmt { e } => node_uses_conc(e, user_funcs),
        _ => false,
    }
}

/// Runtime de concurrencia (RFC 0007, seccion 5): queda siempre emitido;
/// solo se entra por el scheduler si el programa usa estas primitivas.
fn emit_conc_runtime(a: &mut Asm) {
    use Reg::*;

    // p_chan/p_cap y q_chan/q_cap: "<channel>" / "<shared>" (fmt de spec)
    for (label, s) in [
        ("p_chan", "<channel>"),
        ("q_chan", "<channel>"),
        ("p_cap", "<shared>"),
        ("q_cap", "<shared>"),
        ("p_none", "none"),
        ("q_none", "none"),
    ] {
        a.mark(label);
        let lbl = a.str_blob(s.as_bytes().to_vec());
        a.movabs_rax_label(&lbl);
        a.mov_rr(Rsi, Rax);
        a.mov_edx(s.len() as i32);
        a.mov_edi(1);
        a.mov_eax(1);
        a.syscall();
        if label.starts_with('p') {
            a.jmp("nl");
        } else {
            a.b.push(0xC3); // ret
        }
    }

    // r_fail_deadlock: rdi = linea; escribe el error y sale con 1.
    a.mark("r_fail_deadlock");
    let pre = a.str_blob(b"error: deadlock (line ".to_vec());
    let post = a.str_blob(b")\n".to_vec());
    a.push_reg(Rbx);
    a.mov_rr(Rbx, Rdi);
    a.movabs_rax_label(&pre);
    a.mov_rr(Rsi, Rax);
    a.mov_edx(22);
    a.mov_edi(2);
    a.mov_eax(1);
    a.syscall();
    a.b.extend(&[0x48, 0x83, 0xEC, 0x20]); // sub rsp, 32
    a.lea_mem(Rsi, Rsp, 32);
    a.mov_rr(Rax, Rbx);
    a.movabs_r64(Rcx, 10);
    let conv = a.label();
    a.mark(&conv);
    a.mov_ri32(Rdx, 0);
    a.b.extend(&[0x48, 0xF7, 0xF1]); // div rcx
    a.add_ri32(Rdx, 0x30);
    a.add_ri32(Rsi, -1);
    a.b.extend(&[0x88, 0x16]); // mov [rsi], dl
    a.test_rr(Rax, Rax);
    a.jcc(5, &conv); // jne
    a.lea_mem(Rdx, Rsp, 32);
    a.sub_rr(Rdx, Rsi);
    a.mov_edi(2);
    a.mov_eax(1);
    a.syscall();
    a.b.extend(&[0x48, 0x83, 0xC4, 0x20]); // add rsp, 32
    a.movabs_rax_label(&post);
    a.mov_rr(Rsi, Rax);
    a.mov_edx(2);
    a.mov_edi(2);
    a.mov_eax(1);
    a.syscall();
    a.pop_reg(Rbx);
    a.mov_edi(1);
    a.mov_eax(60);
    a.syscall();

    // r_switch: rdi = tarea origen (0 = scheduler), rsi = tarea destino.
    // Guarda los registros salvados por el callee y el rsp del origen,
    // carga los del destino y retorna en su pila.
    a.mark("r_switch");
    for r in [Rbx, Rbp, R12, R13, R14, R15] {
        a.push_reg(r);
    }
    a.test_rr(Rdi, Rdi);
    let from_task = a.label();
    a.jcc(5, &from_task); // jne
    a.movabs_r64(Rax, SCHED_RSP_ADDR);
    a.store_mem(Rax, Rsp, 0);
    let load_to = a.label();
    a.jmp(&load_to);
    a.mark(&from_task);
    a.store_mem(Rdi, Rsp, 16);
    a.mark(&load_to);
    a.test_rr(Rsi, Rsi);
    let to_task = a.label();
    a.jcc(5, &to_task); // jne
    a.movabs_r64(Rax, SCHED_RSP_ADDR);
    a.load_mem(Rsp, Rax, 0);
    let restore = a.label();
    a.jmp(&restore);
    a.mark(&to_task);
    a.load_mem(Rsp, Rsi, 16);
    a.mark(&restore);
    for r in [R15, R14, R13, R12, Rbp, Rbx] {
        a.pop_reg(r);
    }
    a.b.push(0xC3); // ret

    // r_ready_push: rdi = tarea; la pone al final de la cola FIFO.
    a.mark("r_ready_push");
    a.mov_ri32(Rax, 0);
    a.store_mem(Rdi, Rax, 56); // wait_next = 0
    a.load_global(Rax, READY_TAIL_ADDR);
    a.test_rr(Rax, Rax);
    let tail = a.label();
    a.jcc(5, &tail); // jne: ya hay cola
    a.store_global(READY_HEAD_ADDR, Rdi);
    a.store_global(READY_TAIL_ADDR, Rdi);
    a.b.push(0xC3); // ret
    a.mark(&tail);
    a.store_mem(Rax, Rdi, 56);
    a.store_global(READY_TAIL_ADDR, Rdi);
    a.b.push(0xC3); // ret

    // r_wake: despierta una tarea bloqueada (va al final de la cola).
    a.mark("r_wake");
    a.load_mem(Rax, Rdi, 8);
    a.cmp_ri32(Rax, 2);
    let done_w = a.label();
    a.jcc(5, &done_w); // jne: no estaba bloqueada
    a.mov_ri32(Rax, 0);
    a.store_mem(Rdi, Rax, 8);
    a.jmp("r_ready_push");
    a.mark(&done_w);
    a.b.push(0xC3); // ret

    // r_sched_block: rsi = linea de bloqueo. Bloquea la tarea actual y
    // cede el control al scheduler; retorna cuando la tarea despierta.
    a.mark("r_sched_block");
    a.push_reg(Rbx);
    a.load_global(Rbx, CUR_TASK_ADDR);
    a.load_global(Rax, DEPTH_ADDR);
    a.store_mem(Rbx, Rax, 24); // depth
    a.mov_ri32(Rax, 2);
    a.store_mem(Rbx, Rax, 8); // state = bloqueado
    a.store_mem(Rbx, Rsi, 32); // block_line
    a.mov_rr(Rdi, Rbx);
    a.mov_ri32(Rsi, 0);
    a.call("r_switch");
    a.pop_reg(Rbx);
    a.b.push(0xC3); // ret

    // r_task_done: rdi = tarea; la marca terminada y vuelve al scheduler
    // (no retorna: la tarea ya no se reanuda).
    a.mark("r_task_done");
    a.load_global(Rax, ALIVE_ADDR);
    a.add_ri32(Rax, -1);
    a.store_global(ALIVE_ADDR, Rax);
    a.mov_ri32(Rax, 3);
    a.store_mem(Rdi, Rax, 8);
    a.mov_ri32(Rsi, 0);
    a.jmp("r_switch");

    // r_sched_run: corre la cola FIFO hasta que no quede tarea viva;
    // si no hay ejecutables pero quedan vivas, es deadlock (spec).
    a.mark("r_sched_run");
    for r in [Rbx, Rbp, R12, R13, R14, R15] {
        a.push_reg(r);
    }
    let pick = a.label();
    let have = a.label();
    let dead = a.label();
    let done_l = a.label();
    a.mark(&pick);
    a.load_global(Rbx, READY_HEAD_ADDR);
    a.test_rr(Rbx, Rbx);
    a.jcc(5, &have); // jne
    a.load_global(Rax, ALIVE_ADDR);
    a.test_rr(Rax, Rax);
    a.jcc(5, &dead); // jne: vivas pero sin ejecutables
    a.jmp(&done_l);
    a.mark(&have);
    a.load_mem(Rcx, Rbx, 56);
    a.store_global(READY_HEAD_ADDR, Rcx);
    a.test_rr(Rcx, Rcx);
    let tail_ok = a.label();
    a.jcc(5, &tail_ok); // jne
    a.mov_ri32(Rax, 0);
    a.store_global(READY_TAIL_ADDR, Rax);
    a.mark(&tail_ok);
    a.mov_ri32(Rax, 0);
    a.store_mem(Rbx, Rax, 56);
    a.store_global(CUR_TASK_ADDR, Rbx);
    a.mov_ri32(Rax, 1);
    a.store_mem(Rbx, Rax, 8); // corriendo
    a.load_mem(Rax, Rbx, 24);
    a.store_global(DEPTH_ADDR, Rax);
    a.mov_rr(R11, Rbx); // el trampolin lee su tarea de r11
    a.mov_ri32(Rdi, 0);
    a.mov_rr(Rsi, Rbx);
    a.call("r_switch");
    a.jmp(&pick);
    a.mark(&dead);
    a.mov_ri32(R12, 0);
    a.movabs_r64(R13, i64::MAX as u64);
    a.load_global(Rbx, ALL_HEAD_ADDR);
    let scan = a.label();
    let scan_done = a.label();
    let next = a.label();
    a.mark(&scan);
    a.test_rr(Rbx, Rbx);
    a.jcc(4, &scan_done); // je
    a.load_mem(Rax, Rbx, 8);
    a.cmp_ri32(Rax, 3);
    a.jcc(4, &next); // je: terminada
    a.load_mem(Rax, Rbx, 0);
    a.cmp_rr(Rax, R13);
    a.jcc(13, &next); // jge: no es menor
    a.mov_rr(R13, Rax);
    a.mov_rr(R12, Rbx);
    a.mark(&next);
    a.load_mem(Rbx, Rbx, 64);
    a.jmp(&scan);
    a.mark(&scan_done);
    a.test_rr(R12, R12);
    let has_min = a.label();
    a.jcc(5, &has_min); // jne
    a.mov_ri32(Rdi, 1);
    let call_fail = a.label();
    a.jmp(&call_fail);
    a.mark(&has_min);
    a.load_mem(Rdi, R12, 32);
    a.mark(&call_fail);
    a.call("r_fail_deadlock");
    a.mark(&done_l);
    for r in [R15, R14, R13, R12, Rbp, Rbx] {
        a.pop_reg(r);
    }
    a.b.push(0xC3); // ret

    // r_task_create: rdi=clos, rsi=array de args, rdx=nargs,
    // rcx=change_mask, r8=depth inicial, r9=linea de spawn.
    // Devuelve la tarea en rax, ya puesta en la cola de listos.
    a.mark("r_task_create");
    a.push_reg(R9); // linea (slot)
    a.push_reg(Rdi); // clos (slot)
    for r in [Rbx, Rbp, R12, R13, R14, R15] {
        a.push_reg(r);
    }
    a.mov_rr(R12, Rsi);
    a.mov_rr(R13, Rdx);
    a.mov_rr(R14, Rcx);
    a.mov_rr(R15, R8);
    // bytes del objeto tarea: 120 + 8*(2n+1) ([tag_mask][args][tags]), alineado a 16
    a.mov_rr(Rax, R13);
    a.add_rr(Rax, R13); // 2n
    a.add_ri32(Rax, 1); // 2n+1 qwords
    a.b.extend(&[0x48, 0xC1, 0xE0, 0x03]); // shl rax, 3
    a.add_ri32(Rax, 120);
    a.add_ri32(Rax, 15);
    a.and_ri32(Rax, -16);
    a.movabs_r64(Rcx, HEAP_PTR_ADDR);
    a.load_mem(Rdx, Rcx, 0);
    a.mov_rr(Rbx, Rdx);
    a.add_rr(Rbx, Rax);
    a.store_mem(Rcx, Rbx, 0);
    a.mov_rr(Rbx, Rdx); // rbx = ptr de la tarea
    // pila propia: mmap(0, TASK_STACK_SIZE, RW, PRIVATE|ANON, -1, 0)
    a.mov_ri32(Rax, 9);
    a.mov_ri32(Rdi, 0);
    a.mov_ri32(Rsi, TASK_STACK_SIZE as i32);
    a.mov_ri32(Rdx, 3);
    a.mov_ri32(R10, 0x22);
    a.mov_ri32(R8, -1);
    a.mov_ri32(R9, 0);
    a.syscall();
    a.mov_rr(Rbp, Rax); // rbp = stack_base
    // cero del encabezado (120 bytes)
    a.mov_rr(Rcx, Rbx);
    a.mov_ri32(Rdx, 120);
    a.mov_ri32(Rax, 0);
    let zero_l = a.label();
    a.mark(&zero_l);
    a.store_mem(Rcx, Rax, 0);
    a.add_ri32(Rcx, 8);
    a.add_ri32(Rdx, -8);
    a.jcc(5, &zero_l); // jne
    // tid
    a.load_global(Rax, NEXT_TID_ADDR);
    a.store_mem(Rbx, Rax, 0);
    a.add_ri32(Rax, 1);
    a.store_global(NEXT_TID_ADDR, Rax);
    // rsp inicial: stack_base + SIZE - 64 (slots de r_switch + retorno)
    a.mov_rr(Rax, Rbp);
    a.add_ri32(Rax, TASK_STACK_SIZE as i32 - 64);
    a.store_mem(Rbx, Rax, 16);
    a.mov_rr(Rcx, Rax);
    a.movabs_rax_label("r_trampoline");
    a.store_mem(Rcx, Rax, 48); // retorno al trampolin
    // campos
    a.store_mem(Rbx, R15, 24); // depth inicial
    a.store_mem(Rbx, R13, 88); // nargs
    a.store_mem(Rbx, R14, 96); // change_mask
    a.store_mem(Rbx, Rbp, 72); // stack_base
    a.load_mem(Rax, Rsp, 48); // slot clos
    a.store_mem(Rbx, Rax, 80);
    a.load_mem(Rax, Rsp, 56); // slot linea
    a.store_mem(Rbx, Rax, 112);
    // copia de argumentos en linea
    a.test_rr(R13, R13);
    let skip_copy = a.label();
    a.jcc(4, &skip_copy); // je
    a.test_rr(R12, R12);
    a.jcc(4, &skip_copy); // je
    a.lea_mem(Rdi, Rbx, 120);
    a.mov_rr(Rsi, R12);
    a.mov_rr(Rcx, R13);
    a.add_rr(Rcx, R13); // 2n
    a.add_ri32(Rcx, 1); // 2n+1 qwords ([tag_mask][args][tags])
    let copy_l = a.label();
    a.mark(&copy_l);
    a.load_mem(Rax, Rsi, 0);
    a.store_mem(Rdi, Rax, 0);
    a.add_ri32(Rsi, 8);
    a.add_ri32(Rdi, 8);
    a.add_ri32(Rcx, -1);
    a.jcc(5, &copy_l); // jne
    a.mark(&skip_copy);
    // a la cola de listos y a la lista de todas
    a.mov_rr(Rdi, Rbx);
    a.call("r_ready_push");
    a.load_global(Rax, ALL_HEAD_ADDR);
    a.store_mem(Rbx, Rax, 64);
    a.store_global(ALL_HEAD_ADDR, Rbx);
    a.load_global(Rax, ALIVE_ADDR);
    a.add_ri32(Rax, 1);
    a.store_global(ALIVE_ADDR, Rax);
    a.mov_rr(Rax, Rbx); // retorno: la tarea
    for r in [R15, R14, R13, R12, Rbp, Rbx] {
        a.pop_reg(r);
    }
    a.pop_reg(Rcx); // slot clos
    a.pop_reg(Rcx); // slot linea
    a.b.push(0xC3); // ret

    // r_trampoline: entra con r11 = su tarea (lo deja el scheduler en el
    // primer cambio). Empuja ceros por cada parametro change (sin
    // concesion, como en una llamada normal), luego los argumentos en
    // orden, y llama al codigo del cierre con r10 = cierre.
    a.mark("r_trampoline");
    a.mov_rr(R12, R11);
    a.push_reg(Rbp);
    a.mov_rr(Rbp, Rsp);
    for r in [Rbx, R13, R14, R15] {
        a.push_reg(r);
    }
    a.load_mem(Rax, R12, 96); // change_mask
    let mask_l = a.label();
    let mask_done = a.label();
    let mask_shift = a.label();
    a.mark(&mask_l);
    a.test_rr(Rax, Rax);
    a.jcc(4, &mask_done); // je
    a.mov_rr(Rcx, Rax);
    a.and_ri32(Rcx, 1);
    a.jcc(4, &mask_shift); // je: bit apagado
    a.b.extend(&[0x6A, 0x00]); // push 0 (puntero change sin concesion)
    a.mark(&mask_shift);
    a.b.extend(&[0x48, 0xD1, 0xE8]); // shr rax, 1
    a.jmp(&mask_l);
    a.mark(&mask_done);
    a.load_mem(Rcx, R12, 88); // nargs
    a.load_mem(R15, R12, 120); // mascara de tags (en linea)
    a.lea_mem(Rsi, R12, 128); // payloads en linea
    // r14 = rsi + 8*nargs (region de tags)
    a.mov_rr(Rax, Rcx);
    a.b.extend(&[0x48, 0xC1, 0xE0, 0x03]); // shl rax, 3
    a.mov_rr(R14, Rsi);
    a.add_rr(R14, Rax);
    let args_l = a.label();
    let call_user = a.label();
    let no_tag = a.label();
    a.mark(&args_l);
    a.test_rr(Rcx, Rcx);
    a.jcc(4, &call_user); // je
    a.b.extend(&[0xFF, 0x36]); // push [rsi] (payload)
    a.add_ri32(Rsi, 8);
    a.mov_rr(Rax, R15);
    a.and_ri32(Rax, 1);
    a.jcc(4, &no_tag); // je: sin tag
    a.b.extend(&[0x41, 0xFF, 0x36]); // push [r14] (tag)
    a.mark(&no_tag);
    a.add_ri32(R14, 8); // la region de tags avanza por argumento, etiquetado o no
    a.b.extend(&[0x49, 0xD1, 0xEF]); // shr r15, 1
    a.add_ri32(Rcx, -1);
    a.jmp(&args_l);
    a.mark(&call_user);
    a.load_mem(R10, R12, 80); // clos
    a.load_mem(Rax, R10, 0); // codigo
    a.b.extend(&[0xFF, 0xD0]); // call rax
    a.mov_rr(Rdi, R12);
    a.jmp("r_task_done");

    // r_chan_new: rdi = cap (>= lo garantiza el llamador) -> chan en rax.
    a.mark("r_chan_new");
    for r in [Rbx, Rbp, R12, R13, R14, R15] {
        a.push_reg(r);
    }
    a.mov_rr(Rbx, Rdi);
    a.mov_rr(Rax, Rbx);
    a.cmp_ri32(Rax, 1);
    let q_ok = a.label();
    a.jcc(7, &q_ok); // jae: cap >= 1
    a.mov_ri32(Rax, 1);
    a.mark(&q_ok);
    // Cola perezosa (espejo de la deque del espec): se reservan como
    // mucho 16 slots al crear; r_chan_send crece el buffer al llenarlo.
    // Una capacidad enorme no asigna nada hasta que se envia de verdad.
    a.cmp_ri32(Rax, 16);
    let q_cap = a.label();
    a.jcc(2, &q_cap); // jb: cap <= 16
    a.mov_ri32(Rax, 16);
    a.mark(&q_cap);
    a.mov_rr(R14, Rax); // slots reservados
    a.b.extend(&[0x48, 0xC1, 0xE0, 0x03]); // shl rax, 3 (bytes de la cola)
    a.movabs_r64(Rcx, HEAP_PTR_ADDR);
    a.load_mem(Rdx, Rcx, 0);
    a.mov_rr(R12, Rdx); // queue
    a.add_rr(Rdx, Rax);
    a.store_mem(Rcx, Rdx, 0);
    a.movabs_r64(Rcx, HEAP_PTR_ADDR);
    a.load_mem(Rdx, Rcx, 0);
    a.mov_rr(R13, Rdx); // chan (base)
    a.add_ri32(Rdx, 88); // +8 de prefijo de clase
    a.store_mem(Rcx, Rdx, 0);
    a.add_ri32(R13, 8); // chan = base+8 (tras la clase)
    a.b.extend(&[0x49, 0xC7, 0x45, 0xF8, 7, 0, 0, 0]); // clase Chan en [r13-8]
    a.mov_rr(Rcx, R13);
    a.mov_ri32(Rdx, 80);
    a.mov_ri32(Rax, 0);
    let zc_l = a.label();
    a.mark(&zc_l);
    a.store_mem(Rcx, Rax, 0);
    a.add_ri32(Rcx, 8);
    a.add_ri32(Rdx, -8);
    a.jcc(5, &zc_l); // jne
    a.store_mem(R13, Rbx, 0); // cap
    a.store_mem(R13, R12, 24); // queue
    a.store_mem(R13, R14, 64); // slots reservados de la cola
    a.mov_rr(Rax, R13);
    for r in [R15, R14, R13, R12, Rbp, Rbx] {
        a.pop_reg(r);
    }
    a.b.push(0xC3); // ret

    // r_chan_new_t: rdi = cap -> chan con cola de tags ([72]).
    a.mark("r_chan_new_t");
    a.push_reg(Rbx);
    a.call("r_chan_new");
    a.mov_rr(Rbx, Rax); // chan
    a.load_mem(Rax, Rbx, 64); // slots reservados
    a.b.extend(&[0x48, 0xC1, 0xE0, 0x03]); // shl rax, 3 (bytes de los tags)
    a.movabs_r64(Rcx, HEAP_PTR_ADDR);
    a.load_mem(Rdx, Rcx, 0); // tags
    a.mov_rr(R8, Rdx);
    a.add_rr(Rdx, Rax);
    a.store_mem(Rcx, Rdx, 0);
    a.store_mem(Rbx, R8, 72); // cola de tags
    a.mov_rr(Rax, Rbx);
    a.pop_reg(Rbx);
    a.b.push(0xC3); // ret

    // r_chan_send (espejo de spec): rdi=chan, rsi=valor, rdx=linea.
    // rcx = tag del valor (solo se lee si el canal lleva cola de tags).
    a.mark("r_chan_send");
    for r in [Rbx, Rbp, R12, R13, R14, R15] {
        a.push_reg(r);
    }
    a.mov_rr(Rbx, Rdi);
    a.mov_rr(R12, Rsi);
    a.mov_rr(R13, Rdx);
    a.b.push(0x51); // push rcx (tag del valor)
    a.load_mem(Rax, Rbx, 48); // recv_head
    a.test_rr(Rax, Rax);
    let no_recv = a.label();
    a.jcc(4, &no_recv); // je
    a.mov_rr(R14, Rax);
    a.load_mem(Rcx, R14, 56);
    a.store_mem(Rbx, Rcx, 48);
    a.test_rr(Rcx, Rcx);
    let rp_done = a.label();
    a.jcc(5, &rp_done); // jne
    a.mov_ri32(Rax, 0);
    a.store_mem(Rbx, Rax, 56);
    a.mark(&rp_done);
    a.mov_ri32(Rax, 0);
    a.store_mem(R14, Rax, 56);
    a.store_mem(R14, R12, 40); // result del receptor
    let notag1 = a.label();
    a.load_mem(Rax, Rbx, 72);
    a.test_rr(Rax, Rax);
    a.jcc(4, &notag1); // je: sin cola de tags
    a.load_mem(Rcx, Rsp, 0);
    a.store_mem(R14, Rcx, 104); // tag del handoff
    a.mark(&notag1);
    a.mov_rr(Rdi, R14);
    a.call("r_wake");
    let ret0 = a.label();
    a.jmp(&ret0);
    a.mark(&no_recv);
    a.load_mem(Rax, Rbx, 8); // len
    a.load_mem(Rcx, Rbx, 0); // cap
    a.cmp_rr(Rax, Rcx);
    let enqueue = a.label();
    a.jcc(2, &enqueue); // jb: len < cap
    a.load_global(R14, CUR_TASK_ADDR);
    a.store_mem(R14, R12, 48); // pending
    let notag2 = a.label();
    a.load_mem(Rax, Rbx, 72);
    a.test_rr(Rax, Rax);
    a.jcc(4, &notag2); // je: sin cola de tags
    a.load_mem(Rcx, Rsp, 0);
    a.store_mem(R14, Rcx, 104); // tag del pending
    a.mark(&notag2);
    a.mov_ri32(Rax, 0);
    a.store_mem(R14, Rax, 56);
    a.load_mem(Rax, Rbx, 40); // send_tail
    a.test_rr(Rax, Rax);
    let st_done = a.label();
    a.jcc(5, &st_done); // jne
    a.store_mem(Rbx, R14, 32);
    a.jmp(&st_done);
    a.mark(&st_done);
    // (la cola no vacia: se enlaza desde la cola actual si habia)
    // Nota: send_tail aun no se actualiza en el camino vacio; se hace
    // abajo de forma uniforme volviendo a leer la cola.
    a.load_mem(Rax, Rbx, 40);
    a.test_rr(Rax, Rax);
    let st2_done = a.label();
    a.jcc(4, &st2_done); // je: ya quedo como cabeza (y cola abajo)
    a.store_mem(Rax, R14, 56);
    a.mark(&st2_done);
    a.store_mem(Rbx, R14, 40);
    a.mov_rr(Rsi, R13);
    a.call("r_sched_block");
    a.mov_ri32(Rax, 0);
    a.store_mem(R14, Rax, 48);
    a.jmp(&ret0);
    a.mark(&enqueue);
    // Si el buffer reservado esta lleno (len == alloc < cap), crecer
    // al doble (tope cap) y linealizar la cola en el buffer nuevo.
    // Al entrar: rax = len. r12/r13/rbx se preservan (solo se usan
    // r14/r15/rbp, que el epilogo restaura).
    a.load_mem(Rdx, Rbx, 64); // slots reservados
    a.cmp_rr(Rax, Rdx);
    let enq_ready = a.label();
    a.jcc(2, &enq_ready); // jb: len < alloc
    a.mov_rr(R14, Rdx);
    a.add_rr(R14, R14); // nuevo alloc = 2*alloc
    a.load_mem(R8, Rbx, 0); // cap
    a.cmp_rr(R14, R8);
    let grow_ok = a.label();
    a.jcc(2, &grow_ok); // jb: nuevo alloc < cap
    a.mov_rr(R14, R8); // tope: alloc = cap
    a.mark(&grow_ok);
    a.mov_rr(Rax, R14);
    a.b.extend(&[0x48, 0xC1, 0xE0, 0x03]); // shl rax, 3 (bytes del buffer)
    a.movabs_r64(Rcx, HEAP_PTR_ADDR);
    a.load_mem(Rdx, Rcx, 0);
    a.mov_rr(R15, Rdx); // buffer nuevo
    a.add_rr(Rdx, Rax);
    a.store_mem(Rcx, Rdx, 0);
    // tags nuevo (si el canal lleva): mismo tamano, al par; queda
    // en [rsp] durante el bucle (0 si el canal no lleva)
    let no_grow_tags = a.label();
    let grow_tags_done = a.label();
    a.load_mem(Rax, Rbx, 72);
    a.test_rr(Rax, Rax);
    a.jcc(4, &no_grow_tags); // je: canal sin tags
    a.mov_rr(Rax, R14);
    a.b.extend(&[0x48, 0xC1, 0xE0, 0x03]); // shl rax, 3 (bytes de los tags)
    a.movabs_r64(Rcx, HEAP_PTR_ADDR);
    a.load_mem(Rdx, Rcx, 0);
    a.mov_rr(R9, Rdx); // tags nuevo
    a.add_rr(Rdx, Rax);
    a.store_mem(Rcx, Rdx, 0);
    a.push_reg(R9);
    a.jmp(&grow_tags_done);
    a.mark(&no_grow_tags);
    a.mov_ri32(R9, 0);
    a.push_reg(R9);
    a.mark(&grow_tags_done);
    a.mov_ri32(Rbp, 0); // i
    let grow_loop = a.label();
    let grow_done = a.label();
    a.mark(&grow_loop);
    a.load_mem(Rax, Rbx, 8); // len
    a.cmp_rr(Rbp, Rax);
    a.jcc(7, &grow_done); // jae: i >= len
    a.load_mem(Rdx, Rbx, 16); // head
    a.add_rr(Rdx, Rbp);
    a.mov_rr(Rax, Rdx);
    a.mov_ri32(Rdx, 0);
    a.load_mem(Rcx, Rbx, 64); // alloc viejo
    a.b.extend(&[0x48, 0xF7, 0xF1]); // div rcx: resto en rdx
    a.mov_rr(R8, Rdx); // idx (para el tag)
    a.load_mem(Rcx, Rbx, 24); // cola vieja
    a.b.extend(&[0x48, 0xC1, 0xE2, 0x03]); // shl rdx, 3
    a.add_rr(Rcx, Rdx);
    a.load_mem(Rdx, Rcx, 0); // valor
    a.mov_rr(Rcx, R15);
    a.mov_rr(Rax, Rbp);
    a.b.extend(&[0x48, 0xC1, 0xE0, 0x03]); // shl rax, 3
    a.add_rr(Rcx, Rax);
    a.store_mem(Rcx, Rdx, 0); // nuevo[i] = valor
    let no_copy_tag = a.label();
    a.load_mem(Rcx, Rsp, 0); // tags nuevo
    a.test_rr(Rcx, Rcx);
    a.jcc(4, &no_copy_tag); // je: sin tags
    a.load_mem(Rax, Rbx, 72); // tags viejo
    a.mov_rr(Rdx, R8);
    a.b.extend(&[0x48, 0xC1, 0xE2, 0x03]); // shl rdx, 3
    a.add_rr(Rax, Rdx);
    a.load_mem(Rdx, Rax, 0); // tag viejo
    a.mov_rr(Rax, Rbp);
    a.b.extend(&[0x48, 0xC1, 0xE0, 0x03]); // shl rax, 3
    a.add_rr(Rcx, Rax);
    a.store_mem(Rcx, Rdx, 0);
    a.mark(&no_copy_tag);
    a.add_ri32(Rbp, 1);
    a.jmp(&grow_loop);
    a.mark(&grow_done);
    a.pop_reg(Rax); // tags nuevo (o 0)
    a.store_mem(Rbx, Rax, 72);
    a.store_mem(Rbx, R15, 24); // cola nueva
    a.store_mem(Rbx, R14, 64); // alloc nuevo
    a.mov_ri32(Rax, 0);
    a.store_mem(Rbx, Rax, 16); // head = 0 (linealizada)
    a.mark(&enq_ready);
    a.load_mem(Rax, Rbx, 8); // len
    a.load_mem(Rdx, Rbx, 16);
    a.add_rr(Rdx, Rax); // head+len
    a.mov_rr(Rax, Rdx);
    a.mov_ri32(Rdx, 0);
    a.load_mem(Rcx, Rbx, 64); // alloc (modulo del buffer)
    a.b.extend(&[0x48, 0xF7, 0xF1]); // div rcx: resto en rdx
    a.load_mem(Rcx, Rbx, 24);
    a.b.extend(&[0x48, 0xC1, 0xE2, 0x03]); // shl rdx, 3
    a.add_rr(Rcx, Rdx);
    a.store_mem(Rcx, R12, 0);
    let notag3 = a.label();
    a.load_mem(Rax, Rbx, 72);
    a.test_rr(Rax, Rax);
    a.jcc(4, &notag3); // je: sin cola de tags (rdx = idx*8 aun)
    a.load_mem(Rcx, Rbx, 72);
    a.add_rr(Rcx, Rdx);
    a.load_mem(Rax, Rsp, 0);
    a.store_mem(Rcx, Rax, 0);
    a.mark(&notag3);
    a.load_mem(Rax, Rbx, 8);
    a.add_ri32(Rax, 1);
    a.store_mem(Rbx, Rax, 8);
    a.mark(&ret0);
    a.mov_ri32(Rax, 0);
    a.pop_reg(Rcx); // pop tag
    for r in [R15, R14, R13, R12, Rbp, Rbx] {
        a.pop_reg(r);
    }
    a.b.push(0xC3); // ret

    // r_chan_recv (espejo de spec): rdi=chan, rsi=linea -> valor en rax.
    a.mark("r_chan_recv");
    for r in [Rbx, Rbp, R12, R13, R14, R15] {
        a.push_reg(r);
    }
    a.mov_rr(Rbx, Rdi);
    a.mov_rr(R12, Rsi);
    a.mov_ri32(R13, 0);
    a.mov_ri32(Rbp, 0); // tag del valor devuelto (sale en rcx)
    let block_l = a.label();
    let retv = a.label();
    a.load_mem(Rax, Rbx, 8); // len
    a.test_rr(Rax, Rax);
    let nonempty = a.label();
    a.jcc(5, &nonempty); // jne
    // vacia: cita directa si cap==0 y hay emisor bloqueado
    a.load_mem(Rax, Rbx, 0);
    a.cmp_ri32(Rax, 0);
    a.jcc(5, &block_l); // jne: cap>0 sin emisores posibles
    a.load_mem(Rax, Rbx, 32);
    a.test_rr(Rax, Rax);
    a.jcc(4, &block_l); // je: nadie envia
    a.mov_rr(R14, Rax);
    a.load_mem(Rcx, R14, 56);
    a.store_mem(Rbx, Rcx, 32);
    a.test_rr(Rcx, Rcx);
    let sp_done = a.label();
    a.jcc(5, &sp_done); // jne
    a.mov_ri32(Rax, 0);
    a.store_mem(Rbx, Rax, 40);
    a.mark(&sp_done);
    a.mov_ri32(Rax, 0);
    a.store_mem(R14, Rax, 56);
    a.load_mem(R13, R14, 48); // pending del emisor
    let notag_r = a.label();
    a.load_mem(Rax, Rbx, 72);
    a.test_rr(Rax, Rax);
    a.jcc(4, &notag_r); // je: sin cola de tags
    a.load_mem(Rbp, R14, 104);
    a.mark(&notag_r);
    a.mov_ri32(Rax, 0);
    a.store_mem(R14, Rax, 48);
    a.mov_rr(Rdi, R14);
    a.call("r_wake");
    a.jmp(&retv);
    a.mark(&nonempty);
    a.load_mem(Rcx, Rbx, 24);
    a.load_mem(Rdx, Rbx, 16);
    a.b.extend(&[0x48, 0xC1, 0xE2, 0x03]); // shl rdx, 3
    a.add_rr(Rcx, Rdx);
    a.load_mem(R13, Rcx, 0); // valor a devolver
    let notag_d = a.label();
    a.load_mem(Rax, Rbx, 72);
    a.test_rr(Rax, Rax);
    a.jcc(4, &notag_d); // je: sin cola de tags (rdx = head*8 aun)
    a.load_mem(Rcx, Rbx, 72);
    a.add_rr(Rcx, Rdx);
    a.load_mem(Rbp, Rcx, 0);
    a.mark(&notag_d);
    a.load_mem(Rax, Rbx, 16);
    a.add_ri32(Rax, 1);
    a.load_mem(Rcx, Rbx, 64); // alloc: el buffer manda, no cap
    a.mov_ri32(Rdx, 0);
    a.b.extend(&[0x48, 0xF7, 0xF1]); // div rcx: resto en rdx
    a.mov_rr(Rax, Rdx);
    a.store_mem(Rbx, Rax, 16); // head nueva = resto
    a.load_mem(Rax, Rbx, 8);
    a.add_ri32(Rax, -1);
    a.store_mem(Rbx, Rax, 8); // len--
    a.load_mem(Rax, Rbx, 32);
    a.test_rr(Rax, Rax);
    a.jcc(4, &retv); // je: nadie bloqueado
    a.mov_rr(R14, Rax);
    a.load_mem(Rcx, R14, 56);
    a.store_mem(Rbx, Rcx, 32);
    a.test_rr(Rcx, Rcx);
    let sp2_done = a.label();
    a.jcc(5, &sp2_done); // jne
    a.mov_ri32(Rax, 0);
    a.store_mem(Rbx, Rax, 40);
    a.mark(&sp2_done);
    a.mov_ri32(Rax, 0);
    a.store_mem(R14, Rax, 56);
    a.load_mem(R15, R14, 48); // pending
    a.load_mem(Rax, Rbx, 16);
    a.load_mem(Rcx, Rbx, 8);
    a.add_rr(Rax, Rcx); // head+len
    a.load_mem(Rcx, Rbx, 64); // alloc
    a.mov_ri32(Rdx, 0);
    a.b.extend(&[0x48, 0xF7, 0xF1]); // div rcx
    a.load_mem(Rcx, Rbx, 24);
    a.b.extend(&[0x48, 0xC1, 0xE2, 0x03]); // shl rdx, 3
    a.add_rr(Rcx, Rdx);
    a.store_mem(Rcx, R15, 0);
    let notag_e = a.label();
    a.load_mem(Rax, Rbx, 72);
    a.test_rr(Rax, Rax);
    a.jcc(4, &notag_e); // je: sin cola de tags (rdx = idx*8 aun)
    a.load_mem(Rcx, Rbx, 72);
    a.add_rr(Rcx, Rdx);
    a.load_mem(Rax, R14, 104); // tag del pending del emisor
    a.store_mem(Rcx, Rax, 0);
    a.mark(&notag_e);
    a.load_mem(Rax, Rbx, 8);
    a.add_ri32(Rax, 1);
    a.store_mem(Rbx, Rax, 8);
    a.mov_ri32(Rax, 0);
    a.store_mem(R14, Rax, 48);
    a.mov_rr(Rdi, R14);
    a.call("r_wake");
    a.jmp(&retv);
    a.mark(&block_l);
    a.load_global(R14, CUR_TASK_ADDR);
    a.mov_ri32(Rax, 0);
    a.store_mem(R14, Rax, 40);
    a.store_mem(R14, Rax, 56);
    a.load_mem(Rax, Rbx, 56); // recv_tail
    a.test_rr(Rax, Rax);
    let rt_done = a.label();
    a.jcc(5, &rt_done); // jne
    a.store_mem(Rbx, R14, 48);
    a.jmp(&rt_done);
    a.mark(&rt_done);
    a.load_mem(Rax, Rbx, 56);
    a.test_rr(Rax, Rax);
    let rt2_done = a.label();
    a.jcc(4, &rt2_done); // je: recien puesta como cabeza
    a.store_mem(Rax, R14, 56);
    a.mark(&rt2_done);
    a.store_mem(Rbx, R14, 56);
    a.mov_rr(Rsi, R12);
    a.call("r_sched_block");
    a.load_mem(R13, R14, 40); // result que dejo el emisor
    let notag_b = a.label();
    a.load_mem(Rax, Rbx, 72);
    a.test_rr(Rax, Rax);
    a.jcc(4, &notag_b); // je: sin cola de tags
    a.load_mem(Rbp, R14, 104);
    a.mark(&notag_b);
    a.mark(&retv);
    a.mov_rr(Rax, R13);
    a.mov_rr(Rcx, Rbp); // tag del valor
    for r in [R15, R14, R13, R12, Rbp, Rbx] {
        a.pop_reg(r);
    }
    a.b.push(0xC3); // ret
}

// ------------------------------------------------------------- ayudantes

/// r_eq_bytes: rdi = a, rsi = b ([len][bytes] en ambos) -> rax = 1
/// si el contenido es identico, 0 si no. Preserva rbx y r13.
fn emit_eq_bytes(a: &mut Asm) {
    use Reg::*;
    a.mark("r_eq_bytes");
    a.push_reg(Rbx);
    a.push_reg(R13);
    a.mov_rr(Rbx, Rdi); // a
    a.load_mem(R13, Rbx, 0); // len a (restante)
    a.load_mem(Rax, Rsi, 0); // len b
    a.cmp_rr(R13, Rax);
    let false_l = a.label();
    a.jcc(5, &false_l); // jne: longitudes distintas
    a.add_ri32(Rbx, 8);
    a.add_ri32(Rsi, 8);
    let loop_l = a.label();
    let true_l = a.label();
    a.mark(&loop_l);
    a.test_rr(R13, R13);
    a.jcc(4, &true_l); // je: sin bytes restantes
    a.b.extend(&[0x0F, 0xB6, 0x0B]); // movzx ecx, byte [rbx]
    a.b.extend(&[0x0F, 0xB6, 0x16]); // movzx edx, byte [rsi]
    a.cmp_rr(Rdx, Rcx);
    a.jcc(5, &false_l); // jne: byte distinto
    a.add_ri32(Rbx, 1);
    a.add_ri32(Rsi, 1);
    a.add_ri32(R13, -1);
    a.jmp(&loop_l);
    a.mark(&true_l);
    a.mov_rax_imm32(1);
    let done_l = a.label();
    a.jmp(&done_l);
    a.mark(&false_l);
    a.mov_rax_imm32(0);
    a.mark(&done_l);
    a.pop_reg(R13);
    a.pop_reg(Rbx);
    a.b.push(0xC3); // ret
}


/// q_text_cmp: rdi = a, rsi = b ([len][bytes] en ambos) -> rax =
/// -1/0/1 lexicografico sin signo. El orden por bytes de un UTF-8
/// valido es el de puntos de codigo del espec; Bytes ordena por
/// byte. Preserva rbx y r13; [rsp] guarda len_b durante el bucle.
fn emit_text_cmp(a: &mut Asm) {
    use Reg::*;
    a.mark("q_text_cmp");
    a.push_reg(Rbx);
    a.push_reg(R13);
    a.mov_rr(Rbx, Rdi); // a
    a.load_mem(R13, Rbx, 0); // len_a
    a.load_mem(Rax, Rsi, 0); // len_b
    a.push_reg(Rax); // [rsp] = len_b
    let lok_l = a.label();
    a.cmp_rr(R13, Rax);
    a.jcc(3, &lok_l); // jae: restante = len_b (ya en rax)
    a.mov_rr(Rax, R13); // restante = len_a
    a.mark(&lok_l);
    a.add_ri32(Rbx, 8);
    a.add_ri32(Rsi, 8);
    let loop_l = a.label();
    let eq_l = a.label();
    let less_l = a.label();
    let greater_l = a.label();
    let done_l = a.label();
    a.mark(&loop_l);
    a.test_rr(Rax, Rax);
    a.jcc(4, &eq_l); // je: prefijo igual -> manda el largo
    a.b.extend(&[0x0F, 0xB6, 0x0B]); // movzx ecx, byte [rbx]
    a.b.extend(&[0x0F, 0xB6, 0x16]); // movzx edx, byte [rsi]
    a.cmp_rr(Rcx, Rdx);
    a.jcc(2, &less_l); // jb: byte_a < byte_b (sin signo)
    a.jcc(7, &greater_l); // ja: byte_a > byte_b
    a.b.extend(&[0x48, 0xFF, 0xC3]); // inc rbx
    a.b.extend(&[0x48, 0xFF, 0xC6]); // inc rsi
    a.b.extend(&[0x48, 0xFF, 0xC8]); // dec rax (restante)
    a.jmp(&loop_l);
    a.mark(&eq_l);
    a.load_mem(Rax, Rsp, 0); // len_b
    a.cmp_rr(R13, Rax);
    a.jcc(2, &less_l); // jb: len_a < len_b
    a.jcc(7, &greater_l); // ja: len_a > len_b
    a.mov_rax_imm32(0);
    a.jmp(&done_l);
    a.mark(&less_l);
    // mov rax, -1 (signo extendido; imm32 a secas dejaria 0xFFFFFFFF)
    a.b.extend(&[0x48, 0xC7, 0xC0, 0xFF, 0xFF, 0xFF, 0xFF]);
    a.jmp(&done_l);
    a.mark(&greater_l);
    a.mov_rax_imm32(1);
    a.mark(&done_l);
    a.b.extend(&[0x48, 0x83, 0xC4, 0x08]); // add rsp, 8 (len_b)
    a.pop_reg(R13);
    a.pop_reg(Rbx);
    a.b.push(0xC3); // ret
}

/// Codigo de la impresora de Real (repr estilo Python), compilado
/// desde crates/tino-codegen/native/realfmt.c (freestanding, sin referencias
/// externas) y enlazado como blob plano; la entrada fmt_real
/// esta en REALFMT_ENTRY. Ver q_real en emit_helpers.
const REALFMT_BLOB: &[u8] = &[
    0x48, 0x89, 0xF8, 0x83, 0xFE, 0x1F, 0x7E, 0x56, 0x89, 0xF1, 0xBA, 0x4F, 0x00, 0x00, 0x00, 0xC1, 0xF9, 0x05, 0x29, 0xCA,
    0x48, 0x63, 0xD2, 0x4C, 0x8D, 0x04, 0x97, 0xBF, 0x01, 0x00, 0x00, 0x00, 0xBA, 0x4E, 0x00, 0x00, 0x00, 0x29, 0xCF, 0x66,
    0x0F, 0x1F, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00, 0x89, 0xF9, 0x01, 0xD1, 0x78, 0x16, 0x41, 0x8B, 0x8C, 0x90, 0xC8, 0xFE,
    0xFF, 0xFF, 0x89, 0x4C, 0x90, 0x04, 0x48, 0x83, 0xEA, 0x01, 0x89, 0xF9, 0x01, 0xD1, 0x79, 0xEA, 0xC7, 0x44, 0x90, 0x04,
    0x00, 0x00, 0x00, 0x00, 0x48, 0x83, 0xEA, 0x01, 0x48, 0x83, 0xFA, 0xFE, 0x75, 0xD2, 0x41, 0x89, 0xF0, 0x41, 0x83, 0xE0,
    0x1F, 0x75, 0x09, 0xC3, 0x0F, 0x1F, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00, 0x89, 0xF2, 0x4C, 0x8D, 0x88, 0x40, 0x01, 0x00,
    0x00, 0x31, 0xFF, 0xC1, 0xFA, 0x1F, 0xC1, 0xEA, 0x1B, 0x01, 0xD6, 0x83, 0xE6, 0x1F, 0x29, 0xF2, 0x44, 0x8D, 0x52, 0x20,
    0x66, 0x66, 0x2E, 0x0F, 0x1F, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x0F, 0x1F, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x8B, 0x30, 0x44, 0x89, 0xC1, 0x48, 0x83, 0xC0, 0x04, 0x89, 0xF2, 0xD3, 0xE2, 0x44, 0x89, 0xD1, 0x09, 0xFA, 0x89, 0xF7,
    0x89, 0x50, 0xFC, 0xD3, 0xEF, 0x49, 0x39, 0xC1, 0x75, 0xE2, 0xC3, 0x90, 0x53, 0x49, 0x89, 0xD1, 0x41, 0x89, 0xC8, 0x66,
    0x0F, 0xEF, 0xC0, 0x48, 0x81, 0xEC, 0x80, 0x02, 0x00, 0x00, 0x48, 0x89, 0xE3, 0x4C, 0x8D, 0x9C, 0x24, 0x40, 0x01, 0x00,
    0x00, 0x48, 0x89, 0xE0, 0x0F, 0x29, 0x00, 0x48, 0x83, 0xC0, 0x20, 0x0F, 0x29, 0x40, 0xF0, 0x4C, 0x39, 0xD8, 0x75, 0xF0,
    0x48, 0x89, 0x3C, 0x24, 0x31, 0xFF, 0x85, 0xF6, 0x7E, 0x46, 0x66, 0x0F, 0x1F, 0x44, 0x00, 0x00, 0x48, 0x89, 0xDA, 0x31,
    0xC0, 0x66, 0x66, 0x2E, 0x0F, 0x1F, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x66, 0x2E, 0x0F, 0x1F, 0x84, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x0F, 0x1F, 0x44, 0x00, 0x00, 0x8B, 0x0A, 0x48, 0x83, 0xC2, 0x04, 0x48, 0x8D, 0x0C, 0x89, 0x48, 0x01,
    0xC8, 0x89, 0x42, 0xFC, 0x48, 0xC1, 0xE8, 0x20, 0x4C, 0x39, 0xDA, 0x75, 0xE7, 0x83, 0xC7, 0x01, 0x39, 0xFE, 0x75, 0xC0,
    0x48, 0x8D, 0xBC, 0x24, 0x80, 0x02, 0x00, 0x00, 0x4C, 0x89, 0xD8, 0x66, 0x0F, 0xEF, 0xC0, 0x90, 0x0F, 0x29, 0x00, 0x48,
    0x83, 0xC0, 0x20, 0x0F, 0x29, 0x40, 0xF0, 0x48, 0x39, 0xC7, 0x75, 0xF0, 0x4C, 0x89, 0x8C, 0x24, 0x40, 0x01, 0x00, 0x00,
    0x85, 0xF6, 0x78, 0x50, 0x44, 0x39, 0xC6, 0x0F, 0x8F, 0x96, 0x00, 0x00, 0x00, 0x7C, 0x35, 0xB8, 0x3C, 0x01, 0x00, 0x00,
    0xEB, 0x10, 0x66, 0x90, 0x48, 0x83, 0xE8, 0x04, 0x48, 0x83, 0xF8, 0xFC, 0x0F, 0x84, 0x8D, 0x00, 0x00, 0x00, 0x8B, 0x14,
    0x03, 0x41, 0x8B, 0x0C, 0x03, 0x39, 0xCA, 0x74, 0xE7, 0x39, 0xD1, 0x19, 0xC0, 0x48, 0x81, 0xC4, 0x80, 0x02, 0x00, 0x00,
    0x83, 0xE0, 0x02, 0x5B, 0x83, 0xE8, 0x01, 0xC3, 0x41, 0x29, 0xF0, 0x4C, 0x89, 0xDF, 0x44, 0x89, 0xC6, 0xE8, 0x46, 0xFE,
    0xFF, 0xFF, 0xEB, 0xBB, 0x41, 0x89, 0xF2, 0x45, 0x31, 0xC9, 0x41, 0xF7, 0xDA, 0x4C, 0x89, 0xDA, 0x31, 0xC0, 0x66, 0x66,
    0x2E, 0x0F, 0x1F, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x66, 0x2E, 0x0F, 0x1F, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x8B, 0x0A, 0x48, 0x83, 0xC2, 0x04, 0x48, 0x8D, 0x0C, 0x89, 0x48, 0x01, 0xC8, 0x89, 0x42, 0xFC, 0x48, 0xC1, 0xE8, 0x20,
    0x48, 0x39, 0xD7, 0x75, 0xE7, 0x41, 0x83, 0xC1, 0x01, 0x45, 0x39, 0xD1, 0x75, 0xC3, 0x44, 0x39, 0xC6, 0x0F, 0x8E, 0x6A,
    0xFF, 0xFF, 0xFF, 0x44, 0x29, 0xC6, 0x48, 0x89, 0xDF, 0xE8, 0xEA, 0xFD, 0xFF, 0xFF, 0xE9, 0x5C, 0xFF, 0xFF, 0xFF, 0x48,
    0x81, 0xC4, 0x80, 0x02, 0x00, 0x00, 0x31, 0xC0, 0x5B, 0xC3, 0x66, 0x2E, 0x0F, 0x1F, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x48, 0xBA, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x0F, 0x00, 0x41, 0x57, 0x41, 0x56, 0x48, 0x21, 0xFA, 0x41, 0x55, 0x41,
    0x54, 0x49, 0x89, 0xFC, 0x55, 0x53, 0x48, 0x89, 0xF3, 0x48, 0x89, 0xFE, 0x48, 0xC1, 0xEE, 0x34, 0x89, 0xF0, 0x48, 0x81,
    0xEC, 0x08, 0x06, 0x00, 0x00, 0x25, 0xFF, 0x07, 0x00, 0x00, 0x48, 0x89, 0x54, 0x24, 0x18, 0x3D, 0xFF, 0x07, 0x00, 0x00,
    0x0F, 0x84, 0x93, 0x04, 0x00, 0x00, 0x48, 0x83, 0x7C, 0x24, 0x18, 0x00, 0x4C, 0x8D, 0x7B, 0x01, 0x0F, 0x94, 0xC1, 0x85,
    0xC0, 0x0F, 0x94, 0xC2, 0x84, 0xCA, 0x0F, 0x85, 0x6F, 0x05, 0x00, 0x00, 0x85, 0xC0, 0x0F, 0x85, 0xA5, 0x04, 0x00, 0x00,
    0x48, 0x89, 0x3C, 0x24, 0x66, 0x0F, 0xEF, 0xC0, 0x31, 0xC9, 0xDD, 0x04, 0x24, 0x66, 0x0F, 0x2F, 0x04, 0x24, 0xC7, 0x04,
    0x24, 0xCD, 0xFB, 0xFF, 0xFF, 0x0F, 0x87, 0x39, 0x05, 0x00, 0x00, 0xD9, 0xBC, 0x24, 0x9E, 0x00, 0x00, 0x00, 0xBD, 0xCD,
    0xFE, 0xFF, 0xFF, 0xB8, 0x33, 0x01, 0x00, 0x00, 0xC7, 0x44, 0x24, 0x20, 0xCE, 0xFB, 0xFF, 0xFF, 0x0F, 0xB7, 0x94, 0x24,
    0x9E, 0x00, 0x00, 0x00, 0x80, 0xCE, 0x0C, 0x66, 0x89, 0x94, 0x24, 0x9C, 0x00, 0x00, 0x00, 0xD9, 0xE8, 0xDD, 0x05, 0x49,
    0x0D, 0x00, 0x00, 0x83, 0xE8, 0x12, 0xDC, 0xC9, 0x83, 0xF8, 0x11, 0x7F, 0xF6, 0xDD, 0xD8, 0xD9, 0x05, 0x3F, 0x0D, 0x00,
    0x00, 0x85, 0xC0, 0x74, 0x07, 0xDC, 0xC9, 0x83, 0xE8, 0x01, 0x75, 0xF9, 0xD9, 0xCA, 0xDE, 0xC9, 0xD9, 0xC1, 0xD9, 0xC9,
    0xDB, 0xF1, 0xDD, 0xD9, 0x0F, 0x82, 0x20, 0x09, 0x00, 0x00, 0xD9, 0xC1, 0xD9, 0xC9, 0x83, 0xC5, 0x01, 0xD8, 0xF2, 0xDB,
    0xF1, 0xDD, 0xD9, 0x73, 0xF1, 0xEB, 0x02, 0xDD, 0xD8, 0x44, 0x8D, 0x4D, 0x01, 0x48, 0x8B, 0x7C, 0x24, 0x18, 0xF7, 0xC6,
    0xFE, 0x07, 0x00, 0x00, 0xD9, 0xC0, 0xC7, 0x44, 0x24, 0x4C, 0x01, 0x00, 0x00, 0x00, 0xC7, 0x44, 0x24, 0x14, 0x00, 0x00,
    0x00, 0x00, 0x4C, 0x8D, 0xAC, 0x24, 0xC0, 0x04, 0x00, 0x00, 0x48, 0x8D, 0x04, 0x3F, 0x4C, 0x89, 0x7C, 0x24, 0x50, 0x48,
    0x8D, 0x50, 0x01, 0x4C, 0x89, 0x64, 0x24, 0x58, 0x48, 0x89, 0x54, 0x24, 0x28, 0x0F, 0x95, 0xC2, 0x48, 0x83, 0xE8, 0x01,
    0x48, 0x89, 0x84, 0x24, 0x80, 0x00, 0x00, 0x00, 0x48, 0x89, 0xF8, 0x21, 0xCA, 0xB9, 0x01, 0x00, 0x00, 0x00, 0x48, 0xF7,
    0xD0, 0x88, 0x54, 0x24, 0x6B, 0x83, 0xE0, 0x01, 0x89, 0x6C, 0x24, 0x6C, 0x89, 0xCD, 0x89, 0x44, 0x24, 0x48, 0x48, 0x8D,
    0x84, 0x24, 0xA0, 0x00, 0x00, 0x00, 0x48, 0x89, 0x44, 0x24, 0x30, 0x48, 0x8D, 0x84, 0x24, 0xC0, 0x00, 0x00, 0x00, 0x48,
    0x89, 0x44, 0x24, 0x38, 0x48, 0x89, 0x5C, 0x24, 0x60, 0x44, 0x89, 0xCB, 0x31, 0xD2, 0xB8, 0x01, 0x00, 0x00, 0x00, 0x48,
    0x8D, 0x0C, 0x80, 0x83, 0xC2, 0x01, 0x48, 0x01, 0xC9, 0x48, 0x89, 0xC8, 0x39, 0xD5, 0x75, 0xEF, 0xD9, 0x05, 0x66, 0x0C,
    0x00, 0x00, 0xD9, 0xC9, 0xDB, 0xF1, 0x0F, 0x83, 0xE8, 0x07, 0x00, 0x00, 0xDD, 0xD9, 0xD9, 0xAC, 0x24, 0x9C, 0x00, 0x00,
    0x00, 0xDF, 0x7C, 0x24, 0x08, 0xD9, 0xAC, 0x24, 0x9E, 0x00, 0x00, 0x00, 0x48, 0x8B, 0x74, 0x24, 0x08, 0x48, 0xB8, 0xCD,
    0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0x31, 0xFF, 0x48, 0xF7, 0xE1, 0x48, 0x8D, 0x46, 0xFE, 0x48, 0x83, 0xC6, 0x04,
    0x48, 0xC1, 0xEA, 0x03, 0x48, 0x39, 0xC2, 0x7F, 0x20, 0x48, 0x39, 0xC1, 0x7E, 0x1B, 0x44, 0x8B, 0x54, 0x24, 0x6C, 0x4C,
    0x63, 0xC7, 0x83, 0xC7, 0x01, 0x4A, 0x89, 0x84, 0xC4, 0xC0, 0x00, 0x00, 0x00, 0x46, 0x89, 0x94, 0x84, 0xA0, 0x00, 0x00,
    0x00, 0x48, 0x83, 0xC0, 0x01, 0x48, 0x39, 0xF0, 0x75, 0xD2, 0x48, 0x63, 0xC7, 0xDB, 0x7C, 0x24, 0x70, 0x45, 0x31, 0xFF,
    0x4C, 0x8D, 0xB4, 0x24, 0x80, 0x03, 0x00, 0x00, 0x89, 0x7C, 0x24, 0x24, 0x48, 0x89, 0x94, 0xC4, 0xC0, 0x00, 0x00, 0x00,
    0x89, 0x9C, 0x84, 0xA0, 0x00, 0x00, 0x00, 0xC7, 0x44, 0x24, 0x08, 0xFF, 0xFF, 0xFF, 0xFF, 0x89, 0xAC, 0x24, 0x88, 0x00,
    0x00, 0x00, 0x89, 0x9C, 0x24, 0x8C, 0x00, 0x00, 0x00, 0xD9, 0x9C, 0x24, 0x98, 0x00, 0x00, 0x00, 0x48, 0x8B, 0x44, 0x24,
    0x30, 0x8B, 0x0C, 0x24, 0x48, 0x8B, 0x54, 0x24, 0x28, 0x46, 0x8B, 0x24, 0xB8, 0x48, 0x8B, 0x44, 0x24, 0x38, 0x4A, 0x8B,
    0x2C, 0xF8, 0x8B, 0x44, 0x24, 0x14, 0x44, 0x89, 0xE3, 0x29, 0xC3, 0x48, 0x89, 0xEF, 0x89, 0xDE, 0xE8, 0x0F, 0xFC, 0xFF,
    0xFF, 0x83, 0xF8, 0x01, 0x0F, 0x84, 0xCE, 0x01, 0x00, 0x00, 0x0B, 0x44, 0x24, 0x48, 0x0F, 0x84, 0xC4, 0x01, 0x00, 0x00,
    0x80, 0x7C, 0x24, 0x6B, 0x00, 0x0F, 0x84, 0x43, 0x04, 0x00, 0x00, 0x8B, 0x44, 0x24, 0x20, 0x89, 0xDE, 0x48, 0x89, 0xEF,
    0x48, 0xBA, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x3F, 0x00, 0x8D, 0x48, 0xFE, 0xE8, 0xD6, 0xFB, 0xFF, 0xFF, 0x83, 0xF8,
    0xFF, 0x0F, 0x84, 0x95, 0x01, 0x00, 0x00, 0x4C, 0x89, 0x74, 0x24, 0x40, 0x4D, 0x89, 0xF0, 0x4C, 0x89, 0xF0, 0x66, 0x0F,
    0xEF, 0xC0, 0x66, 0x66, 0x2E, 0x0F, 0x1F, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00, 0x0F, 0x1F, 0x00, 0x0F, 0x29, 0x00, 0x48,
    0x83, 0xC0, 0x20, 0x0F, 0x29, 0x40, 0xF0, 0x4C, 0x39, 0xE8, 0x75, 0xF0, 0x48, 0x89, 0xAC, 0x24, 0x80, 0x03, 0x00, 0x00,
    0x31, 0xD2, 0x85, 0xDB, 0x7E, 0x32, 0x66, 0x90, 0x4C, 0x89, 0xF6, 0x31, 0xC0, 0x66, 0x66, 0x2E, 0x0F, 0x1F, 0x84, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x8B, 0x0E, 0x48, 0x83, 0xC6, 0x04, 0x48, 0x8D, 0x0C, 0x89, 0x48, 0x01, 0xC8, 0x89, 0x46, 0xFC,
    0x48, 0xC1, 0xE8, 0x20, 0x4C, 0x39, 0xEE, 0x75, 0xE7, 0x83, 0xC2, 0x01, 0x39, 0xD3, 0x75, 0xD0, 0x4D, 0x89, 0xEB, 0x48,
    0x8D, 0xBC, 0x24, 0x00, 0x06, 0x00, 0x00, 0x66, 0x0F, 0xEF, 0xC0, 0x4C, 0x89, 0xE8, 0x66, 0x66, 0x2E, 0x0F, 0x1F, 0x84,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x0F, 0x1F, 0x00, 0x0F, 0x29, 0x00, 0x48, 0x83, 0xC0, 0x20, 0x0F, 0x29, 0x40, 0xF0, 0x48,
    0x39, 0xF8, 0x75, 0xF0, 0x48, 0x8B, 0x44, 0x24, 0x18, 0x48, 0x89, 0x84, 0x24, 0xC0, 0x04, 0x00, 0x00, 0x85, 0xDB, 0x0F,
    0x88, 0x9A, 0x03, 0x00, 0x00, 0x8B, 0x44, 0x24, 0x20, 0x39, 0xC3, 0x0F, 0x8F, 0xDD, 0x03, 0x00, 0x00, 0x0F, 0x8C, 0xF8,
    0x03, 0x00, 0x00, 0xB8, 0x3C, 0x01, 0x00, 0x00, 0xEB, 0x10, 0x66, 0x90, 0x48, 0x83, 0xE8, 0x04, 0x48, 0x83, 0xF8, 0xFC,
    0x0F, 0x84, 0x92, 0x02, 0x00, 0x00, 0x41, 0x8B, 0x14, 0x06, 0x41, 0x8B, 0x4C, 0x05, 0x00, 0x39, 0xCA, 0x74, 0xE5, 0x39,
    0xD1, 0x0F, 0x82, 0x7D, 0x02, 0x00, 0x00, 0x48, 0x8D, 0xBC, 0x24, 0x40, 0x02, 0x00, 0x00, 0xB9, 0x28, 0x00, 0x00, 0x00,
    0x4C, 0x89, 0xEE, 0xF3, 0x48, 0xA5, 0x48, 0x8D, 0xB4, 0x24, 0x40, 0x02, 0x00, 0x00, 0x31, 0xFF, 0x48, 0x89, 0xF0, 0x66,
    0x66, 0x2E, 0x0F, 0x1F, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x66, 0x2E, 0x0F, 0x1F, 0x84, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x66, 0x66, 0x2E, 0x0F, 0x1F, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x66, 0x2E, 0x0F, 0x1F, 0x84, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x66, 0x66, 0x2E, 0x0F, 0x1F, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x0F, 0x1F, 0x44, 0x00, 0x00,
    0x8B, 0x10, 0x41, 0x8B, 0x08, 0x48, 0x01, 0xF9, 0x89, 0xD7, 0x48, 0x39, 0xCF, 0x40, 0x0F, 0x92, 0xC7, 0x29, 0xCA, 0x48,
    0x83, 0xC0, 0x04, 0x49, 0x83, 0xC0, 0x04, 0x89, 0x50, 0xFC, 0x40, 0x0F, 0xB6, 0xFF, 0x4C, 0x39, 0xF0, 0x75, 0xD9, 0x83,
    0x7C, 0x24, 0x08, 0xFF, 0x44, 0x89, 0xFA, 0x0F, 0x84, 0x80, 0x02, 0x00, 0x00, 0x48, 0x63, 0x4C, 0x24, 0x08, 0x44, 0x3B,
    0xA4, 0x8C, 0xA0, 0x00, 0x00, 0x00, 0x0F, 0x84, 0x4C, 0x03, 0x00, 0x00, 0x49, 0x83, 0xC7, 0x01, 0x44, 0x39, 0x7C, 0x24,
    0x24, 0x0F, 0x8D, 0xED, 0xFD, 0xFF, 0xFF, 0x83, 0x7C, 0x24, 0x08, 0xFF, 0x8B, 0xAC, 0x24, 0x88, 0x00, 0x00, 0x00, 0xDB,
    0x6C, 0x24, 0x70, 0x8B, 0x9C, 0x24, 0x8C, 0x00, 0x00, 0x00, 0xD9, 0x84, 0x24, 0x98, 0x00, 0x00, 0x00, 0x0F, 0x85, 0x54,
    0x05, 0x00, 0x00, 0x8B, 0x44, 0x24, 0x4C, 0x83, 0xF8, 0x11, 0x0F, 0x84, 0x93, 0x05, 0x00, 0x00, 0x89, 0x44, 0x24, 0x14,
    0x8D, 0x50, 0x01, 0xD9, 0xE8, 0x89, 0xD5, 0xD8, 0xC9, 0x83, 0xE8, 0x01, 0x75, 0xF9, 0xD9, 0xBC, 0x24, 0x9E, 0x00, 0x00,
    0x00, 0xD8, 0xCA, 0xD9, 0xC9, 0xD9, 0xCA, 0xD9, 0xC9, 0x89, 0x54, 0x24, 0x4C, 0x0F, 0xB7, 0x84, 0x24, 0x9E, 0x00, 0x00,
    0x00, 0x80, 0xCC, 0x0C, 0x66, 0x89, 0x84, 0x24, 0x9C, 0x00, 0x00, 0x00, 0xE9, 0xB3, 0xFC, 0xFF, 0xFF, 0x48, 0x85, 0xD2,
    0x0F, 0x85, 0x12, 0x01, 0x00, 0x00, 0x48, 0x85, 0xFF, 0x0F, 0x88, 0xFE, 0x08, 0x00, 0x00, 0x48, 0x89, 0xDE, 0xB8, 0x03,
    0x00, 0x00, 0x00, 0xB9, 0x01, 0x00, 0x00, 0x00, 0xBA, 0x02, 0x00, 0x00, 0x00, 0xC6, 0x06, 0x69, 0xC6, 0x04, 0x0B, 0x6E,
    0xC6, 0x04, 0x13, 0x66, 0xE9, 0xF8, 0x00, 0x00, 0x00, 0x4C, 0x89, 0x64, 0x24, 0x08, 0x66, 0x0F, 0xEF, 0xC0, 0x8D, 0xB8,
    0xCD, 0xFB, 0xFF, 0xFF, 0xDD, 0x44, 0x24, 0x08, 0x48, 0x0F, 0xBA, 0x6C, 0x24, 0x18, 0x34, 0x66, 0x0F, 0x2F, 0x44, 0x24,
    0x08, 0x89, 0x7C, 0x24, 0x20, 0x8D, 0xB8, 0xCC, 0xFB, 0xFF, 0xFF, 0x89, 0x3C, 0x24, 0x0F, 0x87, 0x88, 0x00, 0x00, 0x00,
    0xD9, 0xBC, 0x24, 0x9E, 0x00, 0x00, 0x00, 0x2D, 0xFF, 0x03, 0x00, 0x00, 0x89, 0x44, 0x24, 0x08, 0xDB, 0x44, 0x24, 0x08,
    0x0F, 0xB7, 0x84, 0x24, 0x9E, 0x00, 0x00, 0x00, 0xD9, 0xEC, 0x80, 0xCC, 0x0C, 0x66, 0x89, 0x84, 0x24, 0x9C, 0x00, 0x00,
    0x00, 0xDE, 0xC9, 0xD9, 0xAC, 0x24, 0x9C, 0x00, 0x00, 0x00, 0xDB, 0x5C, 0x24, 0x08, 0xD9, 0xAC, 0x24, 0x9E, 0x00, 0x00,
    0x00, 0x8B, 0x6C, 0x24, 0x08, 0x89, 0xE8, 0xF7, 0xD8, 0x85, 0xED, 0x0F, 0x8E, 0xC6, 0x07, 0x00, 0x00, 0xD9, 0xE8, 0x83,
    0xFD, 0x11, 0x7E, 0x1A, 0xDD, 0x05, 0x6A, 0x08, 0x00, 0x00, 0xDC, 0xF9, 0x83, 0xC0, 0x12, 0x83, 0xF8, 0xEF, 0x7C, 0xF6,
    0xDD, 0xD8, 0x85, 0xC0, 0x0F, 0x84, 0x30, 0x08, 0x00, 0x00, 0xD9, 0x05, 0x58, 0x08, 0x00, 0x00, 0xDC, 0xF9, 0x83, 0xC0,
    0x01, 0x75, 0xF9, 0xE9, 0x18, 0xFB, 0xFF, 0xFF, 0xC7, 0x44, 0x24, 0x20, 0xCE, 0xFB, 0xFF, 0xFF, 0xD9, 0xE0, 0xE9, 0x71,
    0xFF, 0xFF, 0xFF, 0x48, 0x85, 0xFF, 0x78, 0x43, 0x49, 0x89, 0xDF, 0xB8, 0x03, 0x00, 0x00, 0x00, 0xB9, 0x01, 0x00, 0x00,
    0x00, 0xBA, 0x02, 0x00, 0x00, 0x00, 0x41, 0xC6, 0x07, 0x30, 0xC6, 0x04, 0x0B, 0x2E, 0xC6, 0x04, 0x13, 0x30, 0xEB, 0x11,
    0xB9, 0x6E, 0x61, 0x00, 0x00, 0xC6, 0x43, 0x02, 0x6E, 0xB8, 0x03, 0x00, 0x00, 0x00, 0x66, 0x89, 0x0B, 0x48, 0x81, 0xC4,
    0x08, 0x06, 0x00, 0x00, 0x5B, 0x5D, 0x41, 0x5C, 0x41, 0x5D, 0x41, 0x5E, 0x41, 0x5F, 0xC3, 0xC6, 0x03, 0x2D, 0xB8, 0x04,
    0x00, 0x00, 0x00, 0xB9, 0x02, 0x00, 0x00, 0x00, 0xBA, 0x03, 0x00, 0x00, 0x00, 0xEB, 0xBB, 0x66, 0x0F, 0x1F, 0x84, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x4C, 0x89, 0x74, 0x24, 0x40, 0x48, 0x8D, 0xBC, 0x24, 0x40, 0x02, 0x00, 0x00, 0xB9, 0x28, 0x00,
    0x00, 0x00, 0x4C, 0x89, 0xF6, 0xF3, 0x48, 0xA5, 0x48, 0x8D, 0xB4, 0x24, 0x40, 0x02, 0x00, 0x00, 0x31, 0xFF, 0x48, 0x89,
    0xF0, 0x66, 0x66, 0x2E, 0x0F, 0x1F, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x66, 0x2E, 0x0F, 0x1F, 0x84, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x66, 0x66, 0x2E, 0x0F, 0x1F, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x66, 0x2E, 0x0F, 0x1F, 0x84,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x66, 0x2E, 0x0F, 0x1F, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00, 0x0F, 0x1F, 0x40, 0x00,
    0x8B, 0x10, 0x41, 0x8B, 0x0B, 0x48, 0x01, 0xF9, 0x89, 0xD7, 0x48, 0x39, 0xCF, 0x40, 0x0F, 0x92, 0xC7, 0x29, 0xCA, 0x48,
    0x83, 0xC0, 0x04, 0x49, 0x83, 0xC3, 0x04, 0x89, 0x50, 0xFC, 0x40, 0x0F, 0xB6, 0xFF, 0x49, 0x39, 0xC6, 0x75, 0xD9, 0x83,
    0x7C, 0x24, 0x08, 0xFF, 0x44, 0x89, 0xFA, 0x0F, 0x85, 0x80, 0xFD, 0xFF, 0xFF, 0x4C, 0x8D, 0x84, 0x24, 0x00, 0x01, 0x00,
    0x00, 0xB9, 0x28, 0x00, 0x00, 0x00, 0x44, 0x89, 0x7C, 0x24, 0x08, 0x4C, 0x89, 0xC7, 0xF3, 0x48, 0xA5, 0xE9, 0x76, 0xFD,
    0xFF, 0xFF, 0x8B, 0x0C, 0x24, 0x48, 0x8B, 0x94, 0x24, 0x80, 0x00, 0x00, 0x00, 0x89, 0xDE, 0x48, 0x89, 0xEF, 0xE8, 0x99,
    0xF7, 0xFF, 0xFF, 0x83, 0xF8, 0xFF, 0x0F, 0x84, 0x58, 0xFD, 0xFF, 0xFF, 0x0B, 0x44, 0x24, 0x48, 0x0F, 0x84, 0x4E, 0xFD,
    0xFF, 0xFF, 0xE9, 0xB4, 0xFB, 0xFF, 0xFF, 0x44, 0x8B, 0x54, 0x24, 0x14, 0x45, 0x31, 0xC9, 0x45, 0x29, 0xE2, 0x4C, 0x89,
    0xE9, 0x31, 0xC0, 0x66, 0x66, 0x2E, 0x0F, 0x1F, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x0F, 0x1F, 0x44, 0x00, 0x00,
    0x8B, 0x11, 0x48, 0x83, 0xC1, 0x04, 0x48, 0x8D, 0x14, 0x92, 0x48, 0x01, 0xD0, 0x89, 0x41, 0xFC, 0x48, 0xC1, 0xE8, 0x20,
    0x48, 0x39, 0xF9, 0x75, 0xE7, 0x41, 0x83, 0xC1, 0x01, 0x45, 0x39, 0xD1, 0x75, 0xC8, 0x8B, 0x44, 0x24, 0x20, 0x39, 0xC3,
    0x0F, 0x8E, 0x23, 0xFC, 0xFF, 0xFF, 0x29, 0xC3, 0x4C, 0x89, 0xF7, 0x4C, 0x89, 0x84, 0x24, 0x90, 0x00, 0x00, 0x00, 0x89,
    0xDE, 0xE8, 0x5E, 0xF6, 0xFF, 0xFF, 0x4C, 0x8B, 0x84, 0x24, 0x90, 0x00, 0x00, 0x00, 0xE9, 0x08, 0xFC, 0xFF, 0xFF, 0x8B,
    0x44, 0x24, 0x20, 0x4C, 0x89, 0xEF, 0x4C, 0x89, 0x84, 0x24, 0x90, 0x00, 0x00, 0x00, 0x29, 0xD8, 0x89, 0xC6, 0xE8, 0x39,
    0xF6, 0xFF, 0xFF, 0x4C, 0x8B, 0x84, 0x24, 0x90, 0x00, 0x00, 0x00, 0xE9, 0xE3, 0xFB, 0xFF, 0xFF, 0xB8, 0x3C, 0x01, 0x00,
    0x00, 0x4C, 0x8D, 0x84, 0x24, 0x00, 0x01, 0x00, 0x00, 0xEB, 0x0E, 0x48, 0x83, 0xE8, 0x04, 0x48, 0x83, 0xF8, 0xFC, 0x0F,
    0x84, 0x02, 0x02, 0x00, 0x00, 0x8B, 0x1C, 0x06, 0x41, 0x39, 0x1C, 0x00, 0x74, 0xE9, 0x72, 0x0F, 0xB9, 0x28, 0x00, 0x00,
    0x00, 0x4C, 0x89, 0xC7, 0x89, 0x54, 0x24, 0x08, 0xF3, 0x48, 0xA5, 0x49, 0x83, 0xC7, 0x01, 0x44, 0x39, 0x7C, 0x24, 0x24,
    0x0F, 0x8D, 0x6A, 0xFA, 0xFF, 0xFF, 0x8B, 0x8C, 0x24, 0x88, 0x00, 0x00, 0x00, 0x4C, 0x8B, 0x7C, 0x24, 0x50, 0x4C, 0x8B,
    0x64, 0x24, 0x58, 0x48, 0x8B, 0x5C, 0x24, 0x60, 0x4C, 0x63, 0x54, 0x24, 0x08, 0xBE, 0x01, 0x00, 0x00, 0x00, 0x4C, 0x8D,
    0x8C, 0x24, 0xBF, 0x04, 0x00, 0x00, 0x49, 0xB8, 0xCD, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0x4A, 0x8B, 0xBC, 0xD4,
    0xC0, 0x00, 0x00, 0x00, 0x48, 0x89, 0xF8, 0x49, 0xF7, 0xE0, 0x48, 0x89, 0xF8, 0x48, 0xC1, 0xEA, 0x03, 0x4C, 0x8D, 0x1C,
    0x92, 0x4D, 0x01, 0xDB, 0x4C, 0x29, 0xD8, 0x83, 0xC0, 0x30, 0x41, 0x88, 0x04, 0x31, 0x48, 0x89, 0xF8, 0x48, 0x89, 0xD7,
    0x48, 0x89, 0xF2, 0x48, 0x83, 0xC6, 0x01, 0x48, 0x83, 0xF8, 0x09, 0x77, 0xCF, 0x39, 0xD1, 0x7E, 0x31, 0x8B, 0x74, 0x24,
    0x4C, 0x48, 0x63, 0xC2, 0x4C, 0x01, 0xE8, 0x29, 0xD6, 0x48, 0x8D, 0x14, 0x06, 0x83, 0xE6, 0x01, 0x74, 0x0C, 0xC6, 0x00,
    0x30, 0x48, 0x83, 0xC0, 0x01, 0x48, 0x39, 0xC2, 0x74, 0x10, 0xC6, 0x00, 0x30, 0x48, 0x83, 0xC0, 0x02, 0xC6, 0x40, 0xFF,
    0x30, 0x48, 0x39, 0xC2, 0x75, 0xF0, 0x48, 0x63, 0x74, 0x24, 0x14, 0x48, 0x8B, 0x54, 0x24, 0x40, 0x48, 0x63, 0xC1, 0x4C,
    0x01, 0xEE, 0x48, 0x8D, 0x3C, 0x02, 0x0F, 0xB6, 0x0E, 0x48, 0x83, 0xC2, 0x01, 0x48, 0x83, 0xEE, 0x01, 0x88, 0x4A, 0xFF,
    0x48, 0x39, 0xFA, 0x75, 0xED, 0x42, 0x8B, 0xAC, 0x94, 0xA0, 0x00, 0x00, 0x00, 0xEB, 0x11, 0x80, 0xBC, 0x04, 0x7F, 0x03,
    0x00, 0x00, 0x30, 0x48, 0x8D, 0x50, 0xFF, 0x75, 0x08, 0x48, 0x89, 0xD0, 0x83, 0xF8, 0x01, 0x75, 0xEA, 0x4D, 0x85, 0xE4,
    0x0F, 0x88, 0x85, 0x04, 0x00, 0x00, 0x49, 0x89, 0xDF, 0xB9, 0x01, 0x00, 0x00, 0x00, 0x31, 0xF6, 0x8D, 0x55, 0x04, 0x41,
    0x89, 0xC0, 0x4C, 0x8D, 0x0C, 0x0B, 0x89, 0xC7, 0x83, 0xFA, 0x13, 0x0F, 0x87, 0xC9, 0x03, 0x00, 0x00, 0x8D, 0x55, 0x01,
    0x85, 0xD2, 0x0F, 0x8E, 0x60, 0x03, 0x00, 0x00, 0x39, 0xD0, 0x0F, 0x8F, 0xEB, 0x02, 0x00, 0x00, 0x4C, 0x8D, 0x94, 0x24,
    0x80, 0x03, 0x00, 0x00, 0x48, 0x98, 0x49, 0x29, 0xF2, 0x48, 0x8D, 0x0C, 0x30, 0x48, 0x89, 0xF0, 0x4D, 0x89, 0xD1, 0x48,
    0x83, 0xC0, 0x01, 0x45, 0x0F, 0xB6, 0x54, 0x01, 0xFF, 0x44, 0x88, 0x54, 0x03, 0xFF, 0x48, 0x39, 0xC8, 0x75, 0xEC, 0x41,
    0x8D, 0x40, 0xFF, 0x48, 0x01, 0xC6, 0x48, 0x8D, 0x4E, 0x01, 0x39, 0xD7, 0x7D, 0x3D, 0x89, 0xEF, 0x48, 0x8D, 0x04, 0x0B,
    0x44, 0x29, 0xC7, 0x48, 0x8D, 0x54, 0x3B, 0x02, 0x48, 0x01, 0xF2, 0x48, 0x89, 0xD6, 0x48, 0x29, 0xC6, 0x83, 0xE6, 0x01,
    0x74, 0x0C, 0xC6, 0x00, 0x30, 0x48, 0x83, 0xC0, 0x01, 0x48, 0x39, 0xD0, 0x74, 0x10, 0xC6, 0x00, 0x30, 0x48, 0x83, 0xC0,
    0x02, 0xC6, 0x40, 0xFF, 0x30, 0x48, 0x39, 0xD0, 0x75, 0xF0, 0x48, 0x8D, 0x4C, 0x0F, 0x01, 0xBA, 0x2E, 0x30, 0x00, 0x00,
    0x48, 0x8D, 0x41, 0x02, 0x66, 0x89, 0x14, 0x0B, 0xE9, 0x6C, 0xFC, 0xFF, 0xFF, 0x0F, 0x1F, 0x00, 0x48, 0xB8, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x80, 0xDE, 0xE1, 0xD9, 0xAC, 0x24, 0x9C, 0x00, 0x00, 0x00, 0xDF, 0x7C, 0x24, 0x08, 0xD9,
    0xAC, 0x24, 0x9E, 0x00, 0x00, 0x00, 0x48, 0x8B, 0x74, 0x24, 0x08, 0x48, 0x31, 0xC6, 0xE9, 0x06, 0xF8, 0xFF, 0xFF, 0x83,
    0xE5, 0x01, 0x0F, 0x85, 0x0F, 0xFE, 0xFF, 0xFF, 0xF6, 0x84, 0xCC, 0xC0, 0x00, 0x00, 0x00, 0x01, 0x0F, 0x84, 0x01, 0xFE,
    0xFF, 0xFF, 0xE9, 0xED, 0xFD, 0xFF, 0xFF, 0xDD, 0xD8, 0xDD, 0xD8, 0x48, 0x8D, 0x84, 0x24, 0x80, 0x03, 0x00, 0x00, 0x4C,
    0x8B, 0x7C, 0x24, 0x50, 0x4C, 0x8B, 0x64, 0x24, 0x58, 0x89, 0xE9, 0x48, 0x89, 0x44, 0x24, 0x40, 0x48, 0x8B, 0x5C, 0x24,
    0x60, 0xE9, 0xFA, 0xFD, 0xFF, 0xFF, 0xD9, 0xE8, 0xDB, 0xF1, 0x0F, 0x86, 0xE7, 0xF6, 0xFF, 0xFF, 0xD9, 0xC9, 0xEB, 0x02,
    0xD9, 0xC9, 0xD8, 0xCA, 0xD9, 0xC9, 0x41, 0x89, 0xE9, 0x83, 0xED, 0x01, 0xDB, 0xF1, 0x77, 0xF0, 0xDD, 0xD8, 0xE9, 0xD2,
    0xF6, 0xFF, 0xFF, 0x41, 0x89, 0xD9, 0x4C, 0x8B, 0x7C, 0x24, 0x50, 0x8B, 0x6C, 0x24, 0x6C, 0xD9, 0xE8, 0x4C, 0x8B, 0x64,
    0x24, 0x58, 0x48, 0x8B, 0x5C, 0x24, 0x60, 0xB8, 0x10, 0x00, 0x00, 0x00, 0xD8, 0xC9, 0x83, 0xE8, 0x01, 0x75, 0xF9, 0xDD,
    0xD9, 0xDE, 0xC9, 0xD9, 0x05, 0xB3, 0x03, 0x00, 0x00, 0xD9, 0xC9, 0xDB, 0xF1, 0x0F, 0x83, 0x57, 0x01, 0x00, 0x00, 0xDD,
    0xD9, 0xD9, 0xBC, 0x24, 0x9E, 0x00, 0x00, 0x00, 0x0F, 0xB7, 0x84, 0x24, 0x9E, 0x00, 0x00, 0x00, 0x80, 0xCC, 0x0C, 0x66,
    0x89, 0x84, 0x24, 0x9C, 0x00, 0x00, 0x00, 0xD9, 0xC0, 0xD9, 0xAC, 0x24, 0x9C, 0x00, 0x00, 0x00, 0xDF, 0x3C, 0x24, 0xD9,
    0xAC, 0x24, 0x9E, 0x00, 0x00, 0x00, 0x48, 0x8B, 0x0C, 0x24, 0x48, 0xB8, 0xFF, 0xFF, 0x89, 0x5D, 0x78, 0x45, 0x63, 0x01,
    0x48, 0x39, 0xC8, 0x0F, 0x82, 0xFD, 0x00, 0x00, 0x00, 0x48, 0x89, 0x0C, 0x24, 0xDF, 0x2C, 0x24, 0xDE, 0xE9, 0xD9, 0x05,
    0x58, 0x03, 0x00, 0x00, 0xD9, 0xC9, 0xDF, 0xF1, 0xDD, 0xD8, 0x72, 0x15, 0x48, 0xBA, 0x00, 0x00, 0x8A, 0x5D, 0x78, 0x45,
    0x63, 0x01, 0x48, 0x8D, 0x41, 0x01, 0x48, 0x39, 0xD0, 0x48, 0x0F, 0x45, 0xC8, 0x49, 0xB9, 0xCD, 0xCC, 0xCC, 0xCC, 0xCC,
    0xCC, 0xCC, 0xCC, 0x4D, 0x89, 0xE8, 0x31, 0xFF, 0x48, 0x89, 0xC8, 0x89, 0xFE, 0x49, 0x83, 0xC0, 0x01, 0x83, 0xC7, 0x01,
    0x49, 0xF7, 0xE1, 0x48, 0x89, 0xD0, 0x48, 0x89, 0xCA, 0x48, 0xC1, 0xE8, 0x03, 0x4C, 0x8D, 0x14, 0x80, 0x4D, 0x01, 0xD2,
    0x4C, 0x29, 0xD2, 0x83, 0xC2, 0x30, 0x41, 0x88, 0x50, 0xFF, 0x48, 0x89, 0xCA, 0x48, 0x89, 0xC1, 0x48, 0x83, 0xFA, 0x09,
    0x77, 0xCA, 0x83, 0xFF, 0x10, 0x7F, 0x48, 0x48, 0x63, 0xD7, 0xB9, 0x10, 0x00, 0x00, 0x00, 0x29, 0xF9, 0x49, 0x8D, 0x44,
    0x15, 0x00, 0x49, 0x8D, 0x54, 0x15, 0x01, 0x48, 0x01, 0xCA, 0x48, 0x89, 0xD1, 0x48, 0x29, 0xC1, 0x83, 0xE1, 0x01, 0x74,
    0x0C, 0xC6, 0x00, 0x30, 0x48, 0x83, 0xC0, 0x01, 0x48, 0x39, 0xD0, 0x74, 0x10, 0xC6, 0x00, 0x30, 0x48, 0x83, 0xC0, 0x02,
    0xC6, 0x40, 0xFF, 0x30, 0x48, 0x39, 0xD0, 0x75, 0xF0, 0xBE, 0x10, 0x00, 0x00, 0x00, 0xBF, 0x11, 0x00, 0x00, 0x00, 0x48,
    0x63, 0xC6, 0xBA, 0x01, 0x00, 0x00, 0x00, 0x48, 0x8D, 0x8C, 0x24, 0x7F, 0x03, 0x00, 0x00, 0x4C, 0x01, 0xE8, 0x0F, 0xB6,
    0x30, 0x48, 0x83, 0xFA, 0x11, 0x41, 0x0F, 0x95, 0xC0, 0x39, 0xD7, 0x40, 0x88, 0x34, 0x11, 0x40, 0x0F, 0x9F, 0xC6, 0x48,
    0x83, 0xC2, 0x01, 0x48, 0x83, 0xE8, 0x01, 0x41, 0x84, 0xF0, 0x75, 0xDE, 0xB8, 0x11, 0x00, 0x00, 0x00, 0xE9, 0x26, 0xFD,
    0xFF, 0xFF, 0xDD, 0xD8, 0x48, 0xB9, 0x00, 0x00, 0xC1, 0x6F, 0xF2, 0x86, 0x23, 0x00, 0x44, 0x89, 0xCD, 0xE9, 0x1B, 0xFF,
    0xFF, 0xFF, 0xD9, 0xBC, 0x24, 0x9E, 0x00, 0x00, 0x00, 0xDC, 0xE1, 0xD9, 0xC9, 0x0F, 0xB7, 0x84, 0x24, 0x9E, 0x00, 0x00,
    0x00, 0x80, 0xCC, 0x0C, 0x66, 0x89, 0x84, 0x24, 0x9C, 0x00, 0x00, 0x00, 0xD9, 0xAC, 0x24, 0x9C, 0x00, 0x00, 0x00, 0xDF,
    0x3C, 0x24, 0xD9, 0xAC, 0x24, 0x9E, 0x00, 0x00, 0x00, 0x48, 0x8B, 0x0C, 0x24, 0x48, 0x0F, 0xBA, 0xF9, 0x3F, 0xE9, 0x9F,
    0xFE, 0xFF, 0xFF, 0x48, 0x8D, 0x8C, 0x24, 0x80, 0x03, 0x00, 0x00, 0x4C, 0x63, 0xCD, 0x48, 0x89, 0xF0, 0x48, 0x89, 0x4C,
    0x24, 0x40, 0x4E, 0x8D, 0x54, 0x0E, 0x01, 0x48, 0x29, 0xF1, 0x48, 0x83, 0xC0, 0x01, 0x44, 0x0F, 0xB6, 0x5C, 0x01, 0xFF,
    0x44, 0x88, 0x5C, 0x03, 0xFF, 0x49, 0x39, 0xC2, 0x75, 0xEC, 0x4A, 0x8D, 0x04, 0x0E, 0x48, 0x63, 0xD2, 0x48, 0x89, 0xC1,
    0xC6, 0x44, 0x03, 0x01, 0x2E, 0x4C, 0x29, 0xC9, 0x4C, 0x8B, 0x4C, 0x24, 0x40, 0x48, 0x01, 0xD9, 0x41, 0x0F, 0xB6, 0x34,
    0x11, 0x40, 0x88, 0x74, 0x11, 0x01, 0x48, 0x83, 0xC2, 0x01, 0x39, 0xD7, 0x7F, 0xEE, 0x44, 0x89, 0xC2, 0x29, 0xEA, 0x83,
    0xEA, 0x02, 0x48, 0x8D, 0x44, 0x10, 0x03, 0xE9, 0x9D, 0xF9, 0xFF, 0xFF, 0x89, 0xEA, 0x41, 0xC6, 0x07, 0x30, 0x4C, 0x8D,
    0x46, 0x02, 0x41, 0xC6, 0x01, 0x2E, 0xF7, 0xD2, 0x83, 0xFD, 0xFF, 0x74, 0x15, 0x31, 0xC9, 0x48, 0x01, 0xDE, 0xC6, 0x44,
    0x0E, 0x02, 0x30, 0x48, 0x83, 0xC1, 0x01, 0x39, 0xCA, 0x7F, 0xF3, 0x49, 0x01, 0xD0, 0x48, 0x63, 0xCF, 0x48, 0x8D, 0xBC,
    0x24, 0x80, 0x03, 0x00, 0x00, 0x4C, 0x89, 0xC2, 0x4C, 0x29, 0xC7, 0x4C, 0x01, 0xC1, 0x48, 0x89, 0xFE, 0x48, 0x83, 0xC2,
    0x01, 0x0F, 0xB6, 0x7C, 0x16, 0xFF, 0x40, 0x88, 0x7C, 0x13, 0xFF, 0x48, 0x39, 0xCA, 0x75, 0xED, 0x89, 0xC0, 0x4C, 0x01,
    0xC0, 0xE9, 0x3F, 0xF9, 0xFF, 0xFF, 0x0F, 0xB6, 0x94, 0x24, 0x80, 0x03, 0x00, 0x00, 0x41, 0x88, 0x17, 0x83, 0xF8, 0x01,
    0x74, 0x36, 0x41, 0xC6, 0x01, 0x2E, 0x8D, 0x50, 0xFE, 0x48, 0x8D, 0x4E, 0x02, 0x48, 0x8D, 0xBC, 0x24, 0x80, 0x03, 0x00,
    0x00, 0x4C, 0x8D, 0x44, 0x16, 0x03, 0x48, 0x89, 0xC8, 0x48, 0x29, 0xF7, 0x48, 0x83, 0xC0, 0x01, 0x0F, 0xB6, 0x74, 0x07,
    0xFE, 0x40, 0x88, 0x74, 0x03, 0xFF, 0x4C, 0x39, 0xC0, 0x75, 0xED, 0x48, 0x8D, 0x4C, 0x11, 0x01, 0xC6, 0x04, 0x0B, 0x65,
    0x48, 0x8D, 0x44, 0x0B, 0x01, 0x48, 0x8D, 0x7C, 0x0B, 0x02, 0x85, 0xED, 0x78, 0x57, 0xC6, 0x00, 0x2B, 0x89, 0xEA, 0x83,
    0xFD, 0x63, 0x7F, 0x71, 0x89, 0xD6, 0xB8, 0xCD, 0xCC, 0xCC, 0xCC, 0x48, 0x0F, 0xAF, 0xF0, 0x48, 0xC1, 0xEE, 0x23, 0x8D,
    0x46, 0x30, 0x8D, 0x34, 0xB6, 0x01, 0xF6, 0x88, 0x07, 0x48, 0x8D, 0x41, 0x04, 0x29, 0xF2, 0x83, 0xC2, 0x30, 0x88, 0x54,
    0x0B, 0x03, 0xE9, 0xB2, 0xF8, 0xFF, 0xFF, 0x83, 0xFD, 0xEF, 0x0F, 0x8C, 0x57, 0xF3, 0xFF, 0xFF, 0xD9, 0xE8, 0xE9, 0x64,
    0xF3, 0xFF, 0xFF, 0xC6, 0x03, 0x2D, 0xB9, 0x02, 0x00, 0x00, 0x00, 0xBE, 0x01, 0x00, 0x00, 0x00, 0xE9, 0x73, 0xFB, 0xFF,
    0xFF, 0x89, 0xEA, 0xC6, 0x00, 0x2D, 0xF7, 0xDA, 0x83, 0xFD, 0x9D, 0x7C, 0x18, 0x83, 0xFD, 0xF7, 0x7C, 0xA2, 0x83, 0xC2,
    0x30, 0xC6, 0x07, 0x30, 0x48, 0x8D, 0x41, 0x04, 0x88, 0x54, 0x0B, 0x03, 0xE9, 0x6C, 0xF8, 0xFF, 0xFF, 0x89, 0xD0, 0x48,
    0x69, 0xC0, 0x1F, 0x85, 0xEB, 0x51, 0x48, 0xC1, 0xE8, 0x25, 0x8D, 0x70, 0x30, 0x6B, 0xC0, 0x64, 0x40, 0x88, 0x37, 0x29,
    0xC2, 0xB8, 0xCD, 0xCC, 0xCC, 0xCC, 0x89, 0xD6, 0x48, 0x0F, 0xAF, 0xF0, 0x48, 0xC1, 0xEE, 0x23, 0x8D, 0x46, 0x30, 0x8D,
    0x34, 0xB6, 0x01, 0xF6, 0x88, 0x44, 0x0B, 0x03, 0x48, 0x8D, 0x41, 0x05, 0x29, 0xF2, 0x83, 0xC2, 0x30, 0x88, 0x54, 0x0B,
    0x04, 0xE9, 0x27, 0xF8, 0xFF, 0xFF, 0xD9, 0x05, 0x28, 0x00, 0x00, 0x00, 0xE9, 0xEF, 0xF2, 0xFF, 0xFF, 0xC6, 0x03, 0x2D,
    0x48, 0x8D, 0x73, 0x01, 0xB8, 0x04, 0x00, 0x00, 0x00, 0xB9, 0x02, 0x00, 0x00, 0x00, 0xBA, 0x03, 0x00, 0x00, 0x00, 0xE9,
    0xF9, 0xF6, 0xFF, 0xFF, 0x00, 0xC8, 0x4E, 0x67, 0x6D, 0xC1, 0xAB, 0x43, 0x00, 0x00, 0x20, 0x41, 0x00, 0x00, 0x00, 0x5F,
    0x00, 0x00, 0x00, 0x3F,
];
const REALFMT_ENTRY: usize = 0x230;

/// q_dyn: rdi = valor; despacha por la palabra de clase
/// `[ptr-8]` (etapa A): escalar -> q_int; Text -> q_textq;
/// Bytes -> q_bytes; List -> q_dyn_list; Struct -> p_st_any
/// (despacho maestro por ctor); Closure -> <function>;
/// Chan -> <channel>. Solo se liga donde el tipo estatico
/// garantiza escalares Int/rango (`dyn_printable`, T-0028).
fn emit_dyn_printer(a: &mut Asm) {
    let func_lbl = a.str_blob(b"<function>".to_vec());
    let func_sp_lbl = a.str_blob(b"<function ".to_vec());
    let chan_lbl = a.str_blob(b"<channel>".to_vec());
    a.mark("p_dyn");
    a.call("q_dyn");
    a.jmp("nl");
    a.mark("q_dyn");
    a.push_reg(Reg::Rbx);
    a.mov_rr(Reg::Rbx, Reg::Rdi);
    a.mov_rr(Reg::Rax, Reg::Rbx);
    a.cmp_rax_imm(BASE as i64);
    let scalar_l = a.label();
    a.jcc(12, &scalar_l); // jl: bajo la imagen -> escalar
    a.movabs_r64(Reg::Rcx, 0); // .rodata_lo via relocacion absoluta
    let pos = a.here() - 8;
    a.abs.push((pos, ".rodata_lo".into()));
    a.cmp_rr(Reg::Rax, Reg::Rcx);
    a.jcc(2, &scalar_l); // jb: hueco bajo rodata -> escalar
    a.movabs_r64(Reg::Rcx, 0); // .etext via relocacion absoluta
    let pos = a.here() - 8;
    a.abs.push((pos, ".etext".into()));
    a.cmp_rr(Reg::Rax, Reg::Rcx);
    let ptr_l = a.label();
    a.jcc(6, &ptr_l); // jbe: dentro de rodata/atos -> puntero
    a.cmp_rax_imm(HEAP_START as i64);
    a.jcc(2, &scalar_l); // jb: hueco entre segmentos -> escalar
    a.movabs_r64(Reg::Rcx, HEAP_PTR_ADDR);
    a.b.extend(&[0x48, 0x8B, 0x09]); // mov rcx, [rcx] (bump actual)
    a.cmp_rr(Reg::Rax, Reg::Rcx);
    a.jcc(2, &ptr_l); // jb: dentro del heap asignado -> puntero
    a.cmp_rax_imm(STACK_FLOOR as i64);
    let struct_l = a.label();
    a.jcc(3, &struct_l); // jae: zona de pila -> struct
    a.jmp(&scalar_l);
    a.mark(&scalar_l);
    a.b.extend(&[0x48, 0x89, 0xDF]); // mov rdi, rbx
    a.pop_reg(Reg::Rbx);
    a.jmp("q_int");
    a.mark(&ptr_l);
    a.b.extend(&[0x48, 0x8B, 0x43, 0xF8]); // mov rax, [rbx-8] (clase)
    a.b.extend(&[0x48, 0x81, 0xE0, 0xFF, 0x00, 0x00, 0x00]); // and rax, 0xFF (la clase baja; los ids van arriba)
    let text_l = a.label();
    let list_l = a.label();
    let map_l = a.label();
    let bytes_l = a.label();
    let func_l = a.label();
    let chan_l = a.label();
    a.b.extend(&[0x48, 0x83, 0xF8, 1]);
    a.jcc(4, &text_l); // clase Text
    a.b.extend(&[0x48, 0x83, 0xF8, 2]);
    a.jcc(4, &list_l); // clase List
    a.b.extend(&[0x48, 0x83, 0xF8, 3]);
    a.jcc(4, &bytes_l); // clase Bytes
    a.b.extend(&[0x48, 0x83, 0xF8, 4]);
    a.jcc(4, &struct_l); // clase Struct (heap)
    a.b.extend(&[0x48, 0x83, 0xF8, 5]);
    a.jcc(4, &map_l); // clase Map
    a.b.extend(&[0x48, 0x83, 0xF8, 6]);
    a.jcc(4, &func_l); // clase Closure
    a.b.extend(&[0x48, 0x83, 0xF8, 7]);
    a.jcc(4, &chan_l); // clase Chan
    a.jmp(&scalar_l); // clase desconocida: entero
    a.mark(&text_l);
    a.b.extend(&[0x48, 0x89, 0xDF]); // mov rdi, rbx
    a.pop_reg(Reg::Rbx);
    a.jmp("q_textq");
    a.mark(&bytes_l);
    a.b.extend(&[0x48, 0x89, 0xDF]); // mov rdi, rbx
    a.pop_reg(Reg::Rbx);
    a.jmp("q_bytes");
    a.mark(&list_l);
    a.b.extend(&[0x48, 0x89, 0xDF]); // mov rdi, rbx
    a.pop_reg(Reg::Rbx);
    a.jmp("q_dyn_list");
    a.mark(&map_l);
    a.b.extend(&[0x48, 0x89, 0xDF]); // mov rdi, rbx
    a.pop_reg(Reg::Rbx);
    a.jmp("q_dyn_map");
    a.mark(&struct_l);
    a.b.extend(&[0x48, 0x89, 0xDF]); // mov rdi, rbx
    a.pop_reg(Reg::Rbx);
    a.jmp("p_st_any");
    a.mark(&func_l);
    // palabra de clase: 6 | id<<8 (id 0 = literal anonimo)
    a.b.extend(&[0x48, 0x8B, 0x43, 0xF8]); // mov rax, [rbx-8]
    a.b.extend(&[0x48, 0xC1, 0xE8, 0x08]); // shr rax, 8 (id)
    let anon_l = a.label();
    a.b.extend(&[0x48, 0x85, 0xC0]); // test rax, rax
    a.jcc(4, &anon_l); // je: anonimo -> <function>
    a.movabs_rax_label(&func_sp_lbl);
    a.mov_rr(Reg::Rsi, Reg::Rax);
    a.mov_edx(10);
    a.mov_eax(1);
    a.mov_edi(1);
    a.syscall();
    // rax ya es el id: nombre en .FNNAMES[id-1] aun por cargar;
    // se recarga desde la clase porque el syscall piso rax
    a.b.extend(&[0x48, 0x8B, 0x43, 0xF8]); // mov rax, [rbx-8]
    a.b.extend(&[0x48, 0xC1, 0xE8, 0x08]); // shr rax, 8 (id)
    a.b.extend(&[0x48, 0xFF, 0xC8]); // dec rax (indice)
    a.movabs_r64(Reg::Rcx, 0); // .FNNAMES
    let pos = a.here() - 8;
    a.abs.push((pos, ".FNNAMES".into()));
    a.b.extend(&[0x48, 0x8B, 0x04, 0xC1]); // mov rax, [rcx+rax*8]
    a.b.extend(&[0x48, 0x8B, 0x10]); // mov rdx, [rax] (largo)
    a.b.extend(&[0x48, 0x8D, 0x70, 0x08]); // lea rsi, [rax+8]
    a.mov_eax(1);
    a.mov_edi(1);
    a.syscall();
    a.b.extend(&[0xB1, 0x3E]); // mov cl, '>'
    emit_write_byte(a);
    a.pop_reg(Reg::Rbx);
    a.b.push(0xC3); // ret
    a.mark(&anon_l);
    a.movabs_rax_label(&func_lbl);
    a.mov_rr(Reg::Rsi, Reg::Rax);
    a.mov_edx(10);
    a.mov_eax(1);
    a.mov_edi(1);
    a.syscall();
    a.pop_reg(Reg::Rbx);
    a.b.push(0xC3); // ret
    a.mark(&chan_l);
    a.movabs_rax_label(&chan_lbl);
    a.mov_rr(Reg::Rsi, Reg::Rax);
    a.mov_edx(9);
    a.mov_eax(1);
    a.mov_edi(1);
    a.syscall();
    a.pop_reg(Reg::Rbx);
    a.b.push(0xC3); // ret
}

/// q_dyn_list: rdi = lista plana (paso 8); elementos por q_dyn.
fn emit_dyn_list_printer(a: &mut Asm) {
    a.mark("q_dyn_list");
    a.push_reg(Reg::Rbx);
    a.push_reg(Reg::R12);
    a.push_reg(Reg::R13);
    a.push_reg(Reg::R14);
    a.mov_rr(Reg::Rbx, Reg::Rdi);
    a.load_mem(Reg::R12, Reg::Rdi, 0); // n
    a.b.extend(&[0x4C, 0x8D, 0x6B, 0x08]); // lea r13, [rbx+8] (primero)
    a.mov_rr(Reg::R14, Reg::R12);
    a.b.extend(&[0x49, 0xC1, 0xE6, 0x03]); // shl r14, 3
    a.b.extend(&[0x4D, 0x01, 0xEE]); // add r14, r13 (fin)
    a.mov_rr(Reg::Rbx, Reg::R13); // cursor
    a.b.extend(&[0xB1, 0x5B]); // mov cl, '['
    emit_write_byte(a);
    let loop_l = a.label();
    let done_l = a.label();
    let first_l = a.label();
    a.mark(&loop_l);
    a.cmp_rr(Reg::Rbx, Reg::R14);
    a.jcc(3, &done_l); // jae: fin
    a.cmp_rr(Reg::Rbx, Reg::R13);
    a.jcc(4, &first_l); // je: primero, sin separador
    a.b.extend(&[0xB1, 0x2C]); // mov cl, ','
    emit_write_byte(a);
    a.b.extend(&[0xB1, 0x20]); // mov cl, ' '
    emit_write_byte(a);
    a.mark(&first_l);
    a.load_mem(Reg::Rdi, Reg::Rbx, 0);
    a.call("q_dyn");
    a.add_ri32(Reg::Rbx, 8);
    a.jmp(&loop_l);
    a.mark(&done_l);
    a.b.extend(&[0xB1, 0x5D]); // mov cl, ']'
    emit_write_byte(a);
    a.pop_reg(Reg::R14);
    a.pop_reg(Reg::R13);
    a.pop_reg(Reg::R12);
    a.pop_reg(Reg::Rbx);
    a.b.push(0xC3); // ret
}

/// Llama a `label` con rbx/r12-r15 salvados (q_dyn_map los usa
/// como estado del bucle; las impresoras no los preservan).
fn saved_call_label(a: &mut Asm, label: &str) {
    for r in [Reg::Rbx, Reg::R12, Reg::R13, Reg::R14, Reg::R15] {
        a.push_reg(r);
    }
    a.call(label);
    for r in [Reg::R15, Reg::R14, Reg::R13, Reg::R12, Reg::Rbx] {
        a.pop_reg(r);
    }
}

/// Como `saved_call_label` pero al puntero de codigo en rax.
fn saved_call_rax(a: &mut Asm) {
    for r in [Reg::Rbx, Reg::R12, Reg::R13, Reg::R14, Reg::R15] {
        a.push_reg(r);
    }
    a.b.extend(&[0xFF, 0xD0]); // call rax
    for r in [Reg::R15, Reg::R14, Reg::R13, Reg::R12, Reg::Rbx] {
        a.pop_reg(r);
    }
}

/// q_dyn_map: rdi = mapa; la forma ([stride][pk][pv][kpr][vpr],
/// 40 bytes) se lee de .MAPSHAPES por el id de la palabra de
/// clase. Espejo de emit_map_printer con la forma en runtime.
fn emit_dyn_map_printer(a: &mut Asm) {
    a.mark("q_dyn_map");
    a.emit_resolve_map(Reg::Rdi); // rdi = mapa vigente
    a.push_reg(Reg::Rbx);
    a.push_reg(Reg::R12);
    a.push_reg(Reg::R13);
    a.push_reg(Reg::R14);
    a.push_reg(Reg::R15);
    a.mov_rr(Reg::Rbx, Reg::Rdi); // rbx = mapa
    a.load_mem(Reg::R12, Reg::Rdi, 16); // r12 = n restante
    a.b.extend(&[0x4D, 0x31, 0xED]); // xor r13, r13 (i)
    a.b.extend(&[0x48, 0x8B, 0x43, 0xF8]); // mov rax, [rbx-8] (clase|forma)
    a.b.extend(&[0x48, 0xC1, 0xE8, 0x08]); // shr rax, 8 (id de forma)
    let noform_l = a.label();
    a.b.extend(&[0x48, 0x85, 0xC0]); // test rax, rax
    a.jcc(4, &noform_l); // je: sin forma (nada que recorrer con cierre)
    a.b.extend(&[0x48, 0xFF, 0xC8]); // dec rax (indice)
    a.b.extend(&[0x48, 0x69, 0xC0, 40, 0, 0, 0]); // imul rax, rax, 40
    a.movabs_r64(Reg::Rcx, 0); // .MAPSHAPES
    let pos = a.here() - 8;
    a.abs.push((pos, ".MAPSHAPES".into()));
    a.b.extend(&[0x48, 0x01, 0xC1]); // add rcx, rax
    a.mov_rr(Reg::R14, Reg::Rcx); // r14 = entrada de forma
    a.load_mem(Reg::R15, Reg::R14, 0); // r15 = stride
    let body_l = a.label();
    a.jmp(&body_l);
    a.mark(&noform_l);
    a.b.extend(&[0x4D, 0x31, 0xE4]); // xor r12, r12 (n = 0)
    a.mark(&body_l);
    a.b.extend(&[0xB1, 0x5B]); // '['
    emit_write_byte(a);
    let loop_l = a.label();
    let fin_l = a.label();
    let sin_sep = a.label();
    a.mark(&loop_l);
    a.b.extend(&[0x49, 0x83, 0xFC, 0x00]); // cmp r12, 0
    a.jcc(4, &fin_l); // je: fin
    a.b.extend(&[0x4D, 0x83, 0xFD, 0x00]); // cmp r13, 0
    a.jcc(4, &sin_sep); // je: primero, sin separador
    a.b.extend(&[0xB1, 0x2C]); // ','
    emit_write_byte(a);
    a.b.extend(&[0xB1, 0x20]); // ' '
    emit_write_byte(a);
    a.mark(&sin_sep);
    // rax = rbx + 24 + stride*i (slot de la clave)
    a.mov_rr(Reg::Rax, Reg::R13);
    a.mov_rr(Reg::Rcx, Reg::R15);
    a.b.extend(&[0x48, 0x0F, 0xAF, 0xC1]); // imul rax, rcx
    a.b.extend(&[0x48, 0x01, 0xD8]); // add rax, rbx
    a.b.extend(&[0x48, 0x83, 0xC0, 0x18]); // add rax, 24
    // clave: despacho por tag si pareada (2 none, 3 bool, 0 forma, 1 real)
    a.load_mem(Reg::Rcx, Reg::R14, 8); // paired_k
    a.b.extend(&[0x48, 0x85, 0xC9]); // test rcx, rcx
    let kflat_l = a.label();
    a.jcc(4, &kflat_l); // je: clave plana
    a.load_mem(Reg::Rcx, Reg::R14, 16); // paired_v
    a.b.extend(&[0x48, 0x85, 0xC9]); // test rcx, rcx
    let kt16_l = a.label();
    a.jcc(4, &kt16_l); // je: ktag a +16 (sin tag de valor)
    a.b.extend(&[0x48, 0x8B, 0x48, 0x18]); // mov rcx, [rax+24] (ktag)
    let ktd_l = a.label();
    a.jmp(&ktd_l);
    a.mark(&kt16_l);
    a.b.extend(&[0x48, 0x8B, 0x48, 0x10]); // mov rcx, [rax+16] (ktag)
    a.mark(&ktd_l);
    a.b.extend(&[0x48, 0x8B, 0x38]); // mov rdi, [rax] (payload)
    let k_none = a.label();
    let k_bool = a.label();
    let k_tag0 = a.label();
    let k_fin = a.label();
    a.b.extend(&[0x48, 0x83, 0xF9, 0x02]);
    a.jcc(4, &k_none); // tag 2: ausente
    a.b.extend(&[0x48, 0x83, 0xF9, 0x03]);
    a.jcc(4, &k_bool); // tag 3: Bool
    a.b.extend(&[0x48, 0x85, 0xC9]); // test rcx, rcx
    a.jcc(4, &k_tag0); // tag 0: forma entera/presente
    saved_call_label(a, "q_real_f"); // tag 1: flotante
    a.jmp(&k_fin);
    a.mark(&k_none);
    saved_call_label(a, "q_none");
    a.jmp(&k_fin);
    a.mark(&k_bool);
    saved_call_label(a, "q_bool");
    a.jmp(&k_fin);
    a.mark(&k_tag0);
    a.load_mem(Reg::Rax, Reg::R14, 24); // impresora de clave (tag 0)
    saved_call_rax(a);
    a.mark(&k_fin);
    let kval_l = a.label();
    a.jmp(&kval_l);
    a.mark(&kflat_l);
    a.b.extend(&[0x48, 0x8B, 0x38]); // mov rdi, [rax]
    a.load_mem(Reg::Rax, Reg::R14, 24);
    saved_call_rax(a);
    a.mark(&kval_l);
    a.b.extend(&[0xB1, 0x3A]); // ':'
    emit_write_byte(a);
    a.b.extend(&[0xB1, 0x20]); // ' '
    emit_write_byte(a);
    // valor: rax = par (recomputado; las llamadas lo pisan)
    a.mov_rr(Reg::Rax, Reg::R13);
    a.mov_rr(Reg::Rcx, Reg::R15);
    a.b.extend(&[0x48, 0x0F, 0xAF, 0xC1]); // imul rax, rcx
    a.b.extend(&[0x48, 0x01, 0xD8]); // add rax, rbx
    a.b.extend(&[0x48, 0x83, 0xC0, 0x18]); // add rax, 24 (par)
    a.load_mem(Reg::Rcx, Reg::R14, 16); // paired_v
    a.b.extend(&[0x48, 0x85, 0xC9]); // test rcx, rcx
    let vflat_l = a.label();
    a.jcc(4, &vflat_l); // je: valor plano
    a.b.extend(&[0x48, 0x8B, 0x48, 0x10]); // mov rcx, [rax+16] (vtag)
    a.b.extend(&[0x48, 0x8B, 0x78, 0x08]); // mov rdi, [rax+8] (payload)
    let v_none = a.label();
    let v_bool = a.label();
    let v_tag0 = a.label();
    let v_fin = a.label();
    a.b.extend(&[0x48, 0x83, 0xF9, 0x02]);
    a.jcc(4, &v_none);
    a.b.extend(&[0x48, 0x83, 0xF9, 0x03]);
    a.jcc(4, &v_bool);
    a.b.extend(&[0x48, 0x85, 0xC9]); // test rcx, rcx
    a.jcc(4, &v_tag0);
    saved_call_label(a, "q_real_f");
    a.jmp(&v_fin);
    a.mark(&v_none);
    saved_call_label(a, "q_none");
    a.jmp(&v_fin);
    a.mark(&v_bool);
    saved_call_label(a, "q_bool");
    a.jmp(&v_fin);
    a.mark(&v_tag0);
    a.load_mem(Reg::Rax, Reg::R14, 32); // impresora de valor (tag 0)
    saved_call_rax(a);
    a.mark(&v_fin);
    let vdone_l = a.label();
    a.jmp(&vdone_l);
    a.mark(&vflat_l);
    a.b.extend(&[0x48, 0x8B, 0x78, 0x08]); // mov rdi, [rax+8]
    a.load_mem(Reg::Rax, Reg::R14, 32);
    saved_call_rax(a);
    a.mark(&vdone_l);
    a.b.extend(&[0x49, 0xFF, 0xC5]); // inc r13
    a.b.extend(&[0x49, 0xFF, 0xCC]); // dec r12
    a.jmp(&loop_l);
    a.mark(&fin_l);
    a.b.extend(&[0xB1, 0x5D]); // ']'
    emit_write_byte(a);
    a.pop_reg(Reg::R15);
    a.pop_reg(Reg::R14);
    a.pop_reg(Reg::R13);
    a.pop_reg(Reg::R12);
    a.pop_reg(Reg::Rbx);
    a.b.push(0xC3); // ret
}

/// q_dyn_kind: rdi = valor -> rax = 0 escalar, 1..7 clase de
/// payload (palabra baja de [ptr-8]), 8 struct en pila.
/// Espejo de la cadena de rangos de q_dyn (T-0028 D1).
fn emit_dyn_kind(a: &mut Asm) {
    a.mark("q_dyn_kind");
    a.mov_rr(Reg::Rax, Reg::Rdi);
    a.cmp_rax_imm(BASE as i64);
    let zero_l = a.label();
    a.jcc(12, &zero_l); // jl: bajo la imagen -> escalar
    a.movabs_r64(Reg::Rcx, 0); // .rodata_lo
    let pos = a.here() - 8;
    a.abs.push((pos, ".rodata_lo".into()));
    a.cmp_rr(Reg::Rax, Reg::Rcx);
    a.jcc(2, &zero_l); // jb: hueco bajo rodata -> escalar
    a.movabs_r64(Reg::Rcx, 0); // .etext
    let pos = a.here() - 8;
    a.abs.push((pos, ".etext".into()));
    a.cmp_rr(Reg::Rax, Reg::Rcx);
    let ptr_l = a.label();
    a.jcc(6, &ptr_l); // jbe: dentro de rodata/atos -> puntero
    a.cmp_rax_imm(HEAP_START as i64);
    a.jcc(2, &zero_l); // jb: hueco entre segmentos -> escalar
    a.movabs_r64(Reg::Rcx, HEAP_PTR_ADDR);
    a.b.extend(&[0x48, 0x8B, 0x09]); // mov rcx, [rcx] (bump actual)
    a.cmp_rr(Reg::Rax, Reg::Rcx);
    a.jcc(2, &ptr_l); // jb: dentro del heap asignado -> puntero
    a.cmp_rax_imm(STACK_FLOOR as i64);
    let st_l = a.label();
    a.jcc(3, &st_l); // jae: zona de pila -> struct
    a.jmp(&zero_l);
    a.mark(&zero_l);
    a.b.extend(&[0x31, 0xC0]); // xor eax, eax
    a.b.push(0xC3); // ret
    a.mark(&ptr_l);
    a.b.extend(&[0x48, 0x8B, 0x47, 0xF8]); // mov rax, [rdi-8] (clase)
    a.b.extend(&[0x48, 0x81, 0xE0, 0xFF, 0x00, 0x00, 0x00]); // and rax, 0xFF
    a.b.push(0xC3); // ret
    a.mark(&st_l);
    a.mov_rax_imm32(8);
    a.b.push(0xC3); // ret
}

/// q_eqst_<nombre>: rdi = a, rsi = b (mismo ctor, ya comparado
/// por el despacho) -> rax = 1/0 campo a campo. Los campos
/// pareados comparan con q_dyn_eq_t (tag+1; 0 = sin tag).
fn emit_struct_eq_helper(
    a: &mut Asm,
    name: &str,
    fields: &[(String, Ty)],
    aliases: &Aliases,
) {
    let sty = Ty::Struct(fields.to_vec());
    let (layout, _) = layout_of_ty(&sty, aliases);
    a.mark(&format!("q_eqst_{name}"));
    let false_l = a.label();
    let done_l = a.label();
    a.push_reg(Reg::Rbx);
    a.push_reg(Reg::R12);
    a.mov_rr(Reg::Rbx, Reg::Rdi);
    a.mov_rr(Reg::R12, Reg::Rsi);
    for (off, paired) in layout.iter() {
        a.load_mem(Reg::Rdi, Reg::Rbx, *off);
        a.load_mem(Reg::Rsi, Reg::R12, *off);
        if *paired {
            a.load_mem(Reg::Rdx, Reg::Rbx, off + 8);
            a.b.extend(&[0x48, 0xFF, 0xC2]); // inc rdx (codifica el tag)
            a.load_mem(Reg::Rcx, Reg::R12, off + 8);
            a.b.extend(&[0x48, 0xFF, 0xC1]); // inc rcx
            a.call("q_dyn_eq_t");
        } else {
            a.call("q_dyn_eq");
        }
        a.test_rax();
        a.jcc(4, &false_l); // je: campo distinto
    }
    a.mov_rax_imm32(1);
    a.jmp(&done_l);
    a.mark(&false_l);
    a.mov_rax_imm32(0);
    a.mark(&done_l);
    a.pop_reg(Reg::R12);
    a.pop_reg(Reg::Rbx);
    a.b.push(0xC3); // ret
}

/// q_dyn_eq: rdi = a, rsi = b -> rax = 1/0 por clase de payload
/// en runtime (palabra de clase + rangos, T-0028 etapa D1).
/// Solo se liga donde `dyn_eq_ok` garantiza que no hay hoja
/// `Real`/`Bool`/`none` pelona ni lista pareada. Preserva
/// rbx y r12-r15.
fn emit_dyn_eq_printer(a: &mut Asm) {
    emit_dyn_kind(a);
    a.mark("q_dyn_eq");
    let zero_l = a.label();
    let done_l = a.label();
    let fb_l = a.label();
    a.push_reg(Reg::Rbx);
    a.push_reg(Reg::R12);
    a.push_reg(Reg::R13);
    a.push_reg(Reg::R14);
    a.push_reg(Reg::R15);
    a.mov_rr(Reg::Rbx, Reg::Rdi);
    a.mov_rr(Reg::R12, Reg::Rsi);
    a.mov_rr(Reg::Rdi, Reg::Rbx);
    a.call("q_dyn_kind");
    a.mov_rr(Reg::R13, Reg::Rax); // ka
    a.mov_rr(Reg::Rdi, Reg::R12);
    a.call("q_dyn_kind");
    a.mov_rr(Reg::R14, Reg::Rax); // kb
    // struct en pila (8) se normaliza a clase Struct (4)
    let na1 = a.label();
    a.b.extend(&[0x49, 0x83, 0xFD, 0x08]); // cmp r13, 8
    a.jcc(5, &na1); // jne
    a.b.extend(&[0x41, 0xBD, 0x04, 0x00, 0x00, 0x00]); // mov r13d, 4
    a.mark(&na1);
    let na2 = a.label();
    a.b.extend(&[0x49, 0x83, 0xFE, 0x08]); // cmp r14, 8
    a.jcc(5, &na2); // jne
    a.b.extend(&[0x41, 0xBE, 0x04, 0x00, 0x00, 0x00]); // mov r14d, 4
    a.mark(&na2);
    // ambos escalares: payload crudo (la puerta excluye
    // Bool/Real pelones en la raiz)
    let kcmp_l = a.label();
    a.b.extend(&[0x4D, 0x85, 0xED]); // test r13, r13
    a.jcc(5, &kcmp_l); // jne: a no escalar
    a.b.extend(&[0x4D, 0x85, 0xF6]); // test r14, r14
    a.jcc(5, &zero_l); // jne: clases distintas
    a.cmp_rr(Reg::Rbx, Reg::R12);
    a.setcc_al(4); // sete
    a.movzx_rax_al();
    a.jmp(&done_l);
    a.mark(&kcmp_l);
    a.cmp_rr(Reg::R13, Reg::R14);
    a.jcc(5, &zero_l); // jne: clases distintas
    let text_l = a.label();
    let list_l = a.label();
    let struct_l = a.label();
    let map_l = a.label();
    let id_l = a.label();
    a.b.extend(&[0x49, 0x83, 0xFD, 0x01]); // cmp r13, 1
    a.jcc(4, &text_l); // je: Text
    a.b.extend(&[0x49, 0x83, 0xFD, 0x03]); // cmp r13, 3
    a.jcc(4, &text_l); // je: Bytes
    a.b.extend(&[0x49, 0x83, 0xFD, 0x02]); // cmp r13, 2
    a.jcc(4, &list_l); // je: List
    a.b.extend(&[0x49, 0x83, 0xFD, 0x04]); // cmp r13, 4
    a.jcc(4, &struct_l); // je: Struct
    a.b.extend(&[0x49, 0x83, 0xFD, 0x05]); // cmp r13, 5
    a.jcc(4, &map_l); // je: Map
    a.b.extend(&[0x49, 0x83, 0xFD, 0x06]); // cmp r13, 6
    a.jcc(4, &id_l); // je: Closure (identidad; la puerta lo excluye)
    a.b.extend(&[0x49, 0x83, 0xFD, 0x07]); // cmp r13, 7
    a.jcc(4, &id_l); // je: Chan (identidad del objeto)
    a.jmp(&zero_l);
    // Text/Bytes por contenido
    a.mark(&text_l);
    a.mov_rr(Reg::Rdi, Reg::Rbx);
    a.mov_rr(Reg::Rsi, Reg::R12);
    a.call("r_eq_bytes");
    a.jmp(&done_l);
    // Closure/Chan: identidad de payload
    a.mark(&id_l);
    a.cmp_rr(Reg::Rbx, Reg::R12);
    a.setcc_al(4);
    a.movzx_rax_al();
    a.jmp(&done_l);
    // Lista plana: largo y elemento a elemento (paso 8)
    a.mark(&list_l);
    {
        let loop_l = a.label();
        let one_l = a.label();
        a.load_mem(Reg::Rax, Reg::Rbx, 0); // n a
        a.load_mem(Reg::Rcx, Reg::R12, 0); // n b
        a.cmp_rr(Reg::Rax, Reg::Rcx);
        a.jcc(5, &zero_l); // jne: largos distintos
        a.b.extend(&[0x4D, 0x31, 0xED]); // xor r13d, r13d (i)
        a.mark(&loop_l);
        a.load_mem(Reg::Rax, Reg::Rbx, 0);
        a.cmp_rr(Reg::R13, Reg::Rax);
        a.jcc(3, &one_l); // jae: fin
        a.mov_rr(Reg::Rax, Reg::R13);
        a.b.extend(&[0x48, 0xC1, 0xE0, 0x03]); // shl rax, 3
        a.b.extend(&[0x48, 0x01, 0xD8]); // add rax, rbx
        a.load_mem(Reg::Rdi, Reg::Rax, 8);
        a.mov_rr(Reg::Rax, Reg::R13);
        a.b.extend(&[0x48, 0xC1, 0xE0, 0x03]); // shl rax, 3
        a.b.extend(&[0x4C, 0x01, 0xE0]); // add rax, r12
        a.load_mem(Reg::Rsi, Reg::Rax, 8);
        a.call("q_dyn_eq");
        a.test_rax();
        a.jcc(4, &zero_l); // je: elemento distinto
        a.b.extend(&[0x49, 0xFF, 0xC5]); // inc r13
        a.jmp(&loop_l);
        a.mark(&one_l);
        a.mov_rax_imm32(1);
        a.jmp(&done_l);
    }
    // Struct: id nominal en la palabra 0 y helper por ctor
    a.mark(&struct_l);
    {
        a.load_mem(Reg::Rax, Reg::Rbx, 0); // id a
        a.load_mem(Reg::Rcx, Reg::R12, 0); // id b
        a.cmp_rr(Reg::Rax, Reg::Rcx);
        a.jcc(5, &zero_l); // jne: otro constructor
        let eqs = a.struct_eqs.clone();
        let mut call_ls: Vec<String> = Vec::new();
        for (name, _) in &eqs {
            let id = a.ctor_id(name);
            let call_l = a.label();
            a.b.extend(&[0x48, 0x3D]); // cmp rax, id
            a.b.extend(&(id as i32).to_le_bytes());
            a.jcc(4, &call_l); // je: este ctor
            call_ls.push(call_l);
        }
        a.jmp(&fb_l);
        for ((name, _), call_l) in eqs.iter().zip(call_ls.iter()) {
            a.mark(call_l);
            a.mov_rr(Reg::Rdi, Reg::Rbx);
            a.mov_rr(Reg::Rsi, Reg::R12);
            a.call(&format!("q_eqst_{name}"));
            a.jmp(&done_l);
        }
    }
    // Mapa: mismas entradas por clave, con las formas de la
    // palabra de clase (stride/pareados leidos de .MAPSHAPES)
    a.mark(&map_l);
    {
        let map_zero_l = a.label();
        let map_one_l = a.label();
        let iloop_l = a.label();
        let jloop_l = a.label();
        let found_l = a.label();
        let ktag16_a = a.label();
        let ktag_enc_a = a.label();
        let ktag_a_done = a.label();
        let ktag16_b = a.label();
        let ktag_enc_b = a.label();
        let ktag_b_done = a.label();
        let vtag_a_done = a.label();
        let vtag_b_done = a.label();
        a.emit_resolve_map(Reg::Rbx);
        a.emit_resolve_map(Reg::R12);
        // forma a -> push; forma b -> push ([rsp]=b, [rsp+8]=a)
        for (base, load8) in [
            (Reg::Rbx, &[0x48, 0x8B, 0x43, 0xF8][..]),
            (Reg::R12, &[0x49, 0x8B, 0x44, 0x24, 0xF8][..]),
        ] {
            let _ = base;
            a.b.extend(load8); // mov rax, [base-8] (clase|forma)
            a.b.extend(&[0x48, 0xC1, 0xE8, 0x08]); // shr rax, 8 (id)
            a.test_rax();
            a.jcc(4, &fb_l); // je: sin forma (rc 2 honesto)
            a.b.extend(&[0x48, 0xFF, 0xC8]); // dec rax
            a.b.extend(&[0x48, 0x69, 0xC0, 40, 0, 0, 0]); // imul rax, rax, 40
            a.movabs_r64(Reg::Rcx, 0); // .MAPSHAPES
            let pos = a.here() - 8;
            a.abs.push((pos, ".MAPSHAPES".into()));
            a.b.extend(&[0x48, 0x01, 0xC1]); // add rcx, rax
            a.push_reg(Reg::Rcx);
        }
        a.load_mem(Reg::Rax, Reg::Rbx, 16); // n a
        a.load_mem(Reg::Rcx, Reg::R12, 16); // n b
        a.cmp_rr(Reg::Rax, Reg::Rcx);
        a.jcc(5, &map_zero_l); // jne: largos distintos
        a.b.extend(&[0x4D, 0x31, 0xED]); // xor r13d, r13d (i)
        a.mark(&iloop_l);
        a.load_mem(Reg::Rax, Reg::Rbx, 16);
        a.cmp_rr(Reg::R13, Reg::Rax);
        a.jcc(3, &map_one_l); // jae: fin
        // r14 = entrada i de a
        a.mov_rr(Reg::Rax, Reg::R13);
        a.load_mem(Reg::Rcx, Reg::Rsp, 8); // shape_a
        a.load_mem(Reg::Rcx, Reg::Rcx, 0); // stride_a
        a.b.extend(&[0x48, 0x0F, 0xAF, 0xC1]); // imul rax, rcx
        a.b.extend(&[0x48, 0x01, 0xD8]); // add rax, rbx
        a.add_ri32(Reg::Rax, 24);
        a.mov_rr(Reg::R14, Reg::Rax);
        a.b.extend(&[0x45, 0x31, 0xFF]); // xor r15d, r15d (j)
        a.mark(&jloop_l);
        a.load_mem(Reg::Rax, Reg::R12, 16);
        a.cmp_rr(Reg::R15, Reg::Rax);
        a.jcc(3, &map_zero_l); // jae: clave no encontrada
        // tag de clave a en rdx (0 = sin clave pareada)
        a.b.extend(&[0x31, 0xD2]); // xor edx, edx
        a.load_mem(Reg::Rcx, Reg::Rsp, 8); // shape_a
        a.load_mem(Reg::Rcx, Reg::Rcx, 8); // pk_a
        a.test_rr(Reg::Rcx, Reg::Rcx);
        a.jcc(4, &ktag_a_done); // je: clave plana
        a.load_mem(Reg::Rcx, Reg::Rsp, 8);
        a.load_mem(Reg::Rcx, Reg::Rcx, 16); // pv_a
        a.test_rr(Reg::Rcx, Reg::Rcx);
        a.jcc(4, &ktag16_a); // je: ktag a +16
        a.load_mem(Reg::Rax, Reg::R14, 24); // ktag a
        a.jmp(&ktag_enc_a);
        a.mark(&ktag16_a);
        a.load_mem(Reg::Rax, Reg::R14, 16);
        a.mark(&ktag_enc_a);
        a.mov_rr(Reg::Rdx, Reg::Rax);
        a.b.extend(&[0x48, 0xFF, 0xC2]); // inc rdx
        a.mark(&ktag_a_done);
        a.load_mem(Reg::Rdi, Reg::R14, 0); // clave a
        // entrada j de b en rax
        a.mov_rr(Reg::Rax, Reg::R15);
        a.load_mem(Reg::Rcx, Reg::Rsp, 0); // shape_b
        a.load_mem(Reg::Rcx, Reg::Rcx, 0); // stride_b
        a.b.extend(&[0x48, 0x0F, 0xAF, 0xC1]); // imul rax, rcx
        a.b.extend(&[0x4C, 0x01, 0xE0]); // add rax, r12
        a.add_ri32(Reg::Rax, 24);
        a.load_mem(Reg::Rsi, Reg::Rax, 0); // clave b
        // tag de clave b en rcx (r8 de scratch; rax = entrada b)
        a.b.extend(&[0x31, 0xC9]); // xor ecx, ecx
        a.load_mem(Reg::R8, Reg::Rsp, 0);
        a.load_mem(Reg::R8, Reg::R8, 8); // pk_b
        a.test_rr(Reg::R8, Reg::R8);
        a.jcc(4, &ktag_b_done); // je: clave plana
        a.load_mem(Reg::R8, Reg::Rsp, 0);
        a.load_mem(Reg::R8, Reg::R8, 16); // pv_b
        a.test_rr(Reg::R8, Reg::R8);
        a.jcc(4, &ktag16_b); // je: ktag b +16
        a.load_mem(Reg::Rcx, Reg::Rax, 24);
        a.jmp(&ktag_enc_b);
        a.mark(&ktag16_b);
        a.load_mem(Reg::Rcx, Reg::Rax, 16);
        a.mark(&ktag_enc_b);
        a.b.extend(&[0x48, 0xFF, 0xC1]); // inc rcx
        a.mark(&ktag_b_done);
        a.call("q_dyn_eq_t");
        a.test_rax();
        a.jcc(5, &found_l); // jne: clave encontrada
        a.b.extend(&[0x49, 0xFF, 0xC7]); // inc r15 (j)
        a.jmp(&jloop_l);
        a.mark(&found_l);
        // valor a: payload a [r14+8], tag en rdx
        a.b.extend(&[0x31, 0xD2]); // xor edx, edx
        a.load_mem(Reg::R8, Reg::Rsp, 8);
        a.load_mem(Reg::R8, Reg::R8, 16); // pv_a
        a.test_rr(Reg::R8, Reg::R8);
        a.jcc(4, &vtag_a_done); // je: valor plano
        a.load_mem(Reg::Rax, Reg::R14, 16); // vtag a
        a.mov_rr(Reg::Rdx, Reg::Rax);
        a.b.extend(&[0x48, 0xFF, 0xC2]); // inc rdx
        a.mark(&vtag_a_done);
        a.load_mem(Reg::Rdi, Reg::R14, 8); // valor a
        // entrada j de b otra vez en rax
        a.mov_rr(Reg::Rax, Reg::R15);
        a.load_mem(Reg::Rcx, Reg::Rsp, 0);
        a.load_mem(Reg::Rcx, Reg::Rcx, 0);
        a.b.extend(&[0x48, 0x0F, 0xAF, 0xC1]); // imul rax, rcx
        a.b.extend(&[0x4C, 0x01, 0xE0]); // add rax, r12
        a.add_ri32(Reg::Rax, 24);
        a.load_mem(Reg::Rsi, Reg::Rax, 8); // valor b
        a.b.extend(&[0x31, 0xC9]); // xor ecx, ecx
        a.load_mem(Reg::R8, Reg::Rsp, 0);
        a.load_mem(Reg::R8, Reg::R8, 16); // pv_b
        a.test_rr(Reg::R8, Reg::R8);
        a.jcc(4, &vtag_b_done); // je: valor plano
        a.load_mem(Reg::Rcx, Reg::Rax, 16); // vtag b
        a.b.extend(&[0x48, 0xFF, 0xC1]); // inc rcx
        a.mark(&vtag_b_done);
        a.call("q_dyn_eq_t");
        a.test_rax();
        a.jcc(4, &map_zero_l); // je: valor distinto
        a.b.extend(&[0x49, 0xFF, 0xC5]); // inc r13 (i)
        a.jmp(&iloop_l);
        a.mark(&map_one_l);
        a.pop_reg(Reg::Rcx);
        a.pop_reg(Reg::Rcx);
        a.mov_rax_imm32(1);
        a.jmp(&done_l);
        a.mark(&map_zero_l);
        a.pop_reg(Reg::Rcx);
        a.pop_reg(Reg::Rcx);
        a.jmp(&zero_l);
    }
    // Respaldo honesto: ctor sin helper o mapa sin forma
    a.mark(&fb_l);
    a.emit_rt_unsupported(
        "dynamic equality reached a value without a runtime shape",
    );
    a.mark(&zero_l);
    a.b.extend(&[0x31, 0xC0]); // xor eax, eax
    a.mark(&done_l);
    a.pop_reg(Reg::R15);
    a.pop_reg(Reg::R14);
    a.pop_reg(Reg::R13);
    a.pop_reg(Reg::R12);
    a.pop_reg(Reg::Rbx);
    a.b.push(0xC3); // ret

    // q_dyn_eq_t: rdi = a, rsi = b, rdx = tag_a+1 (0 = sin tag),
    // rcx = tag_b+1 -> rax = 1/0. Tags: 0 entero/presente,
    // 1 flotante, 2 ausente, 3 Bool. Preserva rbx y r12-r15.
    a.mark("q_dyn_eq_t");
    let zero_t = a.label();
    let done_t = a.label();
    a.push_reg(Reg::Rbx);
    a.push_reg(Reg::R12);
    a.push_reg(Reg::R13);
    a.push_reg(Reg::R14);
    a.push_reg(Reg::R15);
    a.mov_rr(Reg::Rbx, Reg::Rdi);
    a.mov_rr(Reg::R12, Reg::Rsi);
    a.mov_rr(Reg::R13, Reg::Rdx); // enca
    a.mov_rr(Reg::R14, Reg::Rcx); // encb
    // ausente (enc 3) contra cualquier cosa: iguales solo ambos
    let abs_l = a.label();
    let disp_l = a.label();
    a.b.extend(&[0x49, 0x83, 0xFD, 0x03]); // cmp r13, 3
    a.jcc(4, &abs_l);
    a.b.extend(&[0x49, 0x83, 0xFE, 0x03]); // cmp r14, 3
    a.jcc(4, &abs_l);
    a.jmp(&disp_l);
    a.mark(&abs_l);
    a.b.extend(&[0x49, 0x83, 0xFD, 0x03]);
    a.jcc(5, &zero_t); // jne: un solo ausente
    a.b.extend(&[0x49, 0x83, 0xFE, 0x03]);
    a.jcc(5, &zero_t);
    a.mov_rax_imm32(1);
    a.jmp(&done_t);
    a.mark(&disp_l);
    let a_plain_l = a.label();
    let b_plain_l = a.label();
    a.b.extend(&[0x4D, 0x85, 0xED]); // test r13, r13
    a.jcc(4, &a_plain_l); // je: a sin tag
    a.b.extend(&[0x4D, 0x85, 0xF6]); // test r14, r14
    a.jcc(4, &b_plain_l); // je: b sin tag (a etiquetado)
    // ambos etiquetados: decodifica ta en r13, tb en r14
    a.b.extend(&[0x49, 0xFF, 0xCD]); // dec r13
    a.b.extend(&[0x49, 0xFF, 0xCE]); // dec r14
    let ta1_l = a.label();
    let tb1_l = a.label();
    let ff_l = a.label();
    let ka0_l = a.label();
    a.b.extend(&[0x49, 0x83, 0xFD, 0x01]); // cmp r13, 1
    a.jcc(4, &ta1_l);
    a.b.extend(&[0x49, 0x83, 0xFE, 0x01]); // cmp r14, 1
    a.jcc(4, &tb1_l);
    // {0,3} x {0,3}: escalares por payload, punteros por q_dyn_eq
    a.mov_rr(Reg::Rdi, Reg::Rbx);
    a.call("q_dyn_kind");
    a.mov_rr(Reg::R13, Reg::Rax);
    a.mov_rr(Reg::Rdi, Reg::R12);
    a.call("q_dyn_kind");
    a.mov_rr(Reg::R14, Reg::Rax);
    a.b.extend(&[0x4D, 0x85, 0xED]); // test r13, r13
    a.jcc(4, &ka0_l); // je: a escalar
    a.b.extend(&[0x4D, 0x85, 0xF6]); // test r14, r14
    a.jcc(4, &zero_t); // je: puntero contra escalar
    a.mov_rr(Reg::Rdi, Reg::Rbx);
    a.mov_rr(Reg::Rsi, Reg::R12);
    a.call("q_dyn_eq");
    a.jmp(&done_t);
    a.mark(&ka0_l);
    a.b.extend(&[0x4D, 0x85, 0xF6]); // test r14, r14
    a.jcc(5, &zero_t); // jne: escalar contra puntero
    a.cmp_rr(Reg::Rbx, Reg::R12);
    a.setcc_al(4);
    a.movzx_rax_al();
    a.jmp(&done_t);
    // a flotante (ta==1)
    a.mark(&ta1_l);
    a.b.extend(&[0x49, 0x83, 0xFE, 0x01]); // cmp r14, 1
    a.jcc(4, &ff_l); // je: ambos flotantes
    a.mov_rr(Reg::Rdi, Reg::R12);
    a.call("q_dyn_kind");
    a.test_rax();
    a.jcc(5, &zero_t); // jne: flotante contra puntero
    a.b.extend(&[0x66, 0x48, 0x0F, 0x6E, 0xC3]); // movq xmm0, rbx
    a.b.extend(&[0xF2, 0x49, 0x0F, 0x2A, 0xCC]); // cvtsi2sd xmm1, r12
    a.b.extend(&[0x66, 0x0F, 0x2F, 0xC1]); // ucomisd xmm0, xmm1
    a.jcc(10, &zero_t); // jp: NaN
    a.jcc(5, &zero_t); // jne
    a.mov_rax_imm32(1);
    a.jmp(&done_t);
    // b flotante (tb==1), a entero/Bool
    a.mark(&tb1_l);
    a.mov_rr(Reg::Rdi, Reg::Rbx);
    a.call("q_dyn_kind");
    a.test_rax();
    a.jcc(5, &zero_t); // jne: flotante contra puntero
    a.b.extend(&[0x66, 0x49, 0x0F, 0x6E, 0xC4]); // movq xmm0, r12
    a.b.extend(&[0xF2, 0x48, 0x0F, 0x2A, 0xCB]); // cvtsi2sd xmm1, rbx
    a.b.extend(&[0x66, 0x0F, 0x2F, 0xC1]); // ucomisd xmm0, xmm1
    a.jcc(10, &zero_t); // jp: NaN
    a.jcc(5, &zero_t); // jne
    a.mov_rax_imm32(1);
    a.jmp(&done_t);
    // ambos flotantes: bits identicos valen (espejo de la
    // identidad del espec para el mismo objeto; NaN distintos
    // por construccion caen en el mismo bits si comparten
    // payload canonico, divergencia ya aceptada en listas)
    a.mark(&ff_l);
    let ff_one = a.label();
    a.cmp_rr(Reg::Rbx, Reg::R12);
    a.jcc(4, &ff_one); // je: mismos bits
    a.b.extend(&[0x66, 0x48, 0x0F, 0x6E, 0xC3]); // movq xmm0, rbx
    a.b.extend(&[0x66, 0x49, 0x0F, 0x6E, 0xCC]); // movq xmm1, r12
    a.b.extend(&[0x66, 0x0F, 0x2F, 0xC1]); // ucomisd xmm0, xmm1
    a.jcc(10, &zero_t); // jp: NaN
    a.jcc(5, &zero_t); // jne
    a.mark(&ff_one);
    a.mov_rax_imm32(1);
    a.jmp(&done_t);
    // un solo lado etiquetado
    let plain_l = a.label();
    a.mark(&a_plain_l);
    a.b.extend(&[0x4D, 0x85, 0xF6]); // test r14, r14
    a.jcc(4, &plain_l); // je: ninguno etiquetado
    a.b.extend(&[0x49, 0xFF, 0xCE]); // dec r14 (tb)
    let bfloat_l = a.label();
    let bbool_l = a.label();
    a.b.extend(&[0x49, 0x83, 0xFE, 0x01]); // cmp r14, 1
    a.jcc(4, &bfloat_l);
    a.b.extend(&[0x49, 0x83, 0xFE, 0x03]); // cmp r14, 3
    a.jcc(4, &bbool_l);
    a.jmp(&plain_l); // tb==0: presente -> q_dyn_eq
    a.mark(&b_plain_l);
    a.b.extend(&[0x49, 0xFF, 0xCD]); // dec r13 (ta)
    let afloat_l = a.label();
    let abool_l = a.label();
    a.b.extend(&[0x49, 0x83, 0xFD, 0x01]); // cmp r13, 1
    a.jcc(4, &afloat_l);
    a.b.extend(&[0x49, 0x83, 0xFD, 0x03]); // cmp r13, 3
    a.jcc(4, &abool_l);
    a.jmp(&plain_l); // ta==0: presente -> q_dyn_eq
    a.mark(&bfloat_l); // b flotante, a plano: a debe ser escalar
    a.mov_rr(Reg::Rdi, Reg::Rbx);
    a.call("q_dyn_kind");
    a.test_rax();
    a.jcc(5, &zero_t);
    a.b.extend(&[0x66, 0x49, 0x0F, 0x6E, 0xC4]); // movq xmm0, r12
    a.b.extend(&[0xF2, 0x48, 0x0F, 0x2A, 0xCB]); // cvtsi2sd xmm1, rbx
    a.b.extend(&[0x66, 0x0F, 0x2F, 0xC1]); // ucomisd xmm0, xmm1
    a.jcc(10, &zero_t);
    a.jcc(5, &zero_t);
    a.mov_rax_imm32(1);
    a.jmp(&done_t);
    a.mark(&bbool_l); // b Bool, a plano escalar: payload (Python)
    a.mov_rr(Reg::Rdi, Reg::Rbx);
    a.call("q_dyn_kind");
    a.test_rax();
    a.jcc(5, &zero_t);
    a.cmp_rr(Reg::Rbx, Reg::R12);
    a.setcc_al(4);
    a.movzx_rax_al();
    a.jmp(&done_t);
    a.mark(&afloat_l); // a flotante, b plano escalar
    a.mov_rr(Reg::Rdi, Reg::R12);
    a.call("q_dyn_kind");
    a.test_rax();
    a.jcc(5, &zero_t);
    a.b.extend(&[0x66, 0x48, 0x0F, 0x6E, 0xC3]); // movq xmm0, rbx
    a.b.extend(&[0xF2, 0x49, 0x0F, 0x2A, 0xCC]); // cvtsi2sd xmm1, r12
    a.b.extend(&[0x66, 0x0F, 0x2F, 0xC1]); // ucomisd xmm0, xmm1
    a.jcc(10, &zero_t);
    a.jcc(5, &zero_t);
    a.mov_rax_imm32(1);
    a.jmp(&done_t);
    a.mark(&abool_l); // a Bool, b plano escalar: payload (Python)
    a.mov_rr(Reg::Rdi, Reg::R12);
    a.call("q_dyn_kind");
    a.test_rax();
    a.jcc(5, &zero_t);
    a.cmp_rr(Reg::Rbx, Reg::R12);
    a.setcc_al(4);
    a.movzx_rax_al();
    a.jmp(&done_t);
    a.mark(&plain_l);
    a.mov_rr(Reg::Rdi, Reg::Rbx);
    a.mov_rr(Reg::Rsi, Reg::R12);
    a.call("q_dyn_eq");
    a.jmp(&done_t);
    a.mark(&zero_t);
    a.b.extend(&[0x31, 0xC0]); // xor eax, eax
    a.mark(&done_t);
    a.pop_reg(Reg::R15);
    a.pop_reg(Reg::R14);
    a.pop_reg(Reg::R13);
    a.pop_reg(Reg::R12);
    a.pop_reg(Reg::Rbx);
    a.b.push(0xC3); // ret
}

fn emit_helpers(a: &mut Asm, frame: &Frame) {
    // fail_index: rdi = idx, rsi = n, rdx = line; imprime el mismo
    // mensaje que el oraculo (RFC 0004, seccion 8) y sale con codigo 1.
    emit_fail_index(a);
    emit_fail_named(a, "fail_field", b"field access needs a struct");
    emit_fail_named(
        a,
        "fail_only",
        b"only lists and maps can be indexed",
    );
    emit_textq(a);
    emit_dyn_printer(a);
    emit_dyn_list_printer(a);
    emit_dyn_map_printer(a);
    emit_text_cat(a);
    emit_text_len(a);
    emit_eq_bytes(a);
    emit_text_cmp(a);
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
    a.lea_rbp(frame.buf_end, Reg::Rsi);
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
    a.lea_rbp(frame.buf_end, Reg::Rdx);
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

    // p_text: rdi = [len][bytes]; entrecomillado escapado + salto (render)
    a.mark("p_text");
    a.call("q_textq");
    a.jmp("nl");

    // p_atom: rdi = id; .ATOMS[id] = puntero a [len][bytes]
    a.mark("p_atom");
    a.movabs_rax_label(".ATOMS");
    a.b.extend(&[0x48, 0xC1, 0xE7, 0x03]); // shl rdi, 3
    a.b.extend(&[0x48, 0x01, 0xF8]); // add rax, rdi
    a.b.extend(&[0x48, 0x8B, 0x30]); // mov rsi, [rax]
    a.b.extend(&[0x48, 0x83, 0xC6, 0x08]); // add rsi, 8 (tras la clase)
    a.b.extend(&[0x48, 0x8B, 0x16]); // mov rdx, [rsi]
    a.b.extend(&[0x48, 0x83, 0xC6, 0x08]); // add rsi, 8
    a.mov_eax(1);
    a.mov_edi(1);
    a.syscall();
    a.jmp("nl");

    // q_int: igual que p_int pero sin salto de linea
    a.mark("q_int");
    a.mov_rax_rdi();
    a.mov_r8_imm(1);
    a.test_rax();
    let pos2 = a.label();
    a.jcc(9, &pos2);
    a.mov_r8_imm(0);
    a.b.extend(&[0x48, 0xF7, 0xD8]); // neg rax
    a.mark(&pos2);
    a.lea_rbp(frame.buf_end, Reg::Rsi);
    a.movabs_rcx_imm(10);
    let loop2 = a.label();
    a.mark(&loop2);
    a.b.extend(&[0x48, 0x31, 0xD2]); // xor rdx, rdx
    a.b.extend(&[0x48, 0xF7, 0xF1]); // div rcx
    a.b.extend(&[0x48, 0x83, 0xC2, 0x30]); // add rdx, '0'
    a.b.extend(&[0x48, 0xFF, 0xCE]); // dec rsi
    a.b.extend(&[0x88, 0x16]); // mov [rsi], dl
    a.test_rax();
    a.jcc(5, &loop2);
    let no_sign2 = a.label();
    a.b.extend(&[0x4D, 0x85, 0xC0]); // test r8, r8
    a.jcc(5, &no_sign2);
    a.b.extend(&[0x48, 0xFF, 0xCE]);
    a.b.extend(&[0xC6, 0x06, 0x2D]); // mov byte [rsi], '-'
    a.mark(&no_sign2);
    a.lea_rbp(frame.buf_end, Reg::Rdx);
    a.b.extend(&[0x48, 0x29, 0xF2]); // sub rdx, rsi
    a.mov_eax(1);
    a.mov_edi(1);
    a.syscall();
    a.b.push(0xC3); // ret

    // q_int_err: como q_int pero a stderr (fd 2) y sin salto:
    // operandos del mensaje de overflow de runtime (T-0035).
    a.mark("q_int_err");
    a.mov_rax_rdi();
    a.mov_r8_imm(1);
    a.test_rax();
    let pos3 = a.label();
    a.jcc(9, &pos3);
    a.mov_r8_imm(0);
    a.b.extend(&[0x48, 0xF7, 0xD8]); // neg rax
    a.mark(&pos3);
    a.lea_rbp(frame.buf_end, Reg::Rsi);
    a.movabs_rcx_imm(10);
    let loop3 = a.label();
    a.mark(&loop3);
    a.b.extend(&[0x48, 0x31, 0xD2]); // xor rdx, rdx
    a.b.extend(&[0x48, 0xF7, 0xF1]); // div rcx
    a.b.extend(&[0x48, 0x83, 0xC2, 0x30]); // add rdx, '0'
    a.b.extend(&[0x48, 0xFF, 0xCE]); // dec rsi
    a.b.extend(&[0x88, 0x16]); // mov [rsi], dl
    a.test_rax();
    a.jcc(5, &loop3);
    let no_sign3 = a.label();
    a.b.extend(&[0x4D, 0x85, 0xC0]); // test r8, r8
    a.jcc(5, &no_sign3);
    a.b.extend(&[0x48, 0xFF, 0xCE]);
    a.b.extend(&[0xC6, 0x06, 0x2D]); // mov byte [rsi], '-'
    a.mark(&no_sign3);
    a.lea_rbp(frame.buf_end, Reg::Rdx);
    a.b.extend(&[0x48, 0x29, 0xF2]); // sub rdx, rsi
    a.mov_eax(1);
    a.mov_edi(2);
    a.syscall();
    a.b.push(0xC3); // ret

    // q_real: rdi = bits del f64; escribe su repr (estilo Python),
    // sin salto. El formateador es un blob compilado desde
    // crates/tino-codegen/native/realfmt.c (ver REALFMT_BLOB).
    a.mark("q_real");
    // forma entera cruda (un Int en contexto Real): se imprime como
    // entero, igual que el espec conserva la forma del valor
    let qi_l = a.label();
    a.jcc_intform(7, &qi_l);
    let qf_l = a.label();
    a.jmp(&qf_l);
    a.mark(&qi_l);
    a.jmp("q_int");
    a.mark(&qf_l);
    // el blob sigue la ABI de System V (rsp alineado a 16 al llamar);
    // el codigo generado no mantiene esa alineacion, asi que el
    // wrapper alinea a mano guardando rsp en rbx (callee-saved: el
    // blob lo preserva)
    a.b.push(0x53); // push rbx
    a.b.extend(&[0x48, 0x89, 0xE3]); // mov rbx, rsp
    a.b.extend(&[0x48, 0x83, 0xE4, 0xF0]); // and rsp, -16
    a.b.extend(&[0x48, 0x83, 0xEC, 0x40]); // sub rsp, 64 (bufer)
    a.b.extend(&[0x48, 0x89, 0xE6]); // mov rsi, rsp (salida)
    a.call("q_real_blob");
    a.b.extend(&[0x48, 0x89, 0xC2]); // mov rdx, rax (largo)
    a.b.extend(&[0x48, 0x89, 0xE6]); // mov rsi, rsp
    a.mov_eax(1);
    a.mov_edi(1);
    a.syscall();
    a.b.extend(&[0x48, 0x89, 0xDC]); // mov rsp, rbx
    a.pop_reg(Reg::Rbx); // pop rbx
    a.b.push(0xC3); // ret
    a.mark_at("q_real_blob", REALFMT_ENTRY);
    a.b.extend(REALFMT_BLOB);

    // p_real: rdi = bits del f64; repr + salto de linea
    a.mark("p_real");
    a.call("q_real");
    a.jmp("nl");

    // q_real_f / p_real_f: como q_real/p_real pero sin discriminar
    // la forma entera (para nodos definitivamente flotantes, p. ej.
    // el literal 0.0, cuyos bits son el entero 0)
    a.mark("q_real_f");
    a.b.push(0x53); // push rbx
    a.b.extend(&[0x48, 0x89, 0xE3]); // mov rbx, rsp
    a.b.extend(&[0x48, 0x83, 0xE4, 0xF0]); // and rsp, -16
    a.b.extend(&[0x48, 0x83, 0xEC, 0x40]); // sub rsp, 64 (bufer)
    a.b.extend(&[0x48, 0x89, 0xE6]); // mov rsi, rsp (salida)
    a.call("q_real_blob");
    a.b.extend(&[0x48, 0x89, 0xC2]); // mov rdx, rax (largo)
    a.b.extend(&[0x48, 0x89, 0xE6]); // mov rsi, rsp
    a.mov_eax(1);
    a.mov_edi(1);
    a.syscall();
    a.b.extend(&[0x48, 0x89, 0xDC]); // mov rsp, rbx
    a.pop_reg(Reg::Rbx); // pop rbx
    a.b.push(0xC3); // ret
    a.mark("p_real_f");
    a.call("q_real_f");
    a.jmp("nl");

    // q_real_t: como q_real pero el tag de forma llega en rcx
    // (mensajes de guarda con candidato Real exacto: 0 = entera,
    // 1 = flotante, 2 = ausente; sin discriminar por rango)
    a.mark("q_real_t");
    a.b.extend(&[0x48, 0x83, 0xF9, 0x02]); // cmp rcx, 2
    let none_l = a.label();
    a.jcc(4, &none_l); // je: ausente
    a.b.extend(&[0x48, 0x85, 0xC9]); // test rcx, rcx
    let int_l = a.label();
    a.jcc(4, &int_l); // je: forma entera
    a.jmp("q_real_f");
    a.mark(&int_l);
    a.jmp("q_int");
    a.mark(&none_l);
    a.jmp("q_none");

    // q_bool
    a.mark("q_bool");
    a.b.extend(&[0x48, 0x85, 0xFF]); // test rdi, rdi
    let tru2 = a.label();
    a.jcc(5, &tru2);
    a.mov_rsi_label(".Sfalse");
    a.mov_edx(5);
    let w2 = a.label();
    a.jmp(&w2);
    a.mark(&tru2);
    a.mov_rsi_label(".Strue");
    a.mov_edx(4);
    a.mark(&w2);
    a.mov_eax(1);
    a.mov_edi(1);
    a.syscall();
    a.b.push(0xC3); // ret

    // q_text: sin comillas ni salto
    a.mark("q_text");
    a.b.extend(&[0x48, 0x8B, 0x17]); // mov rdx, [rdi]
    a.b.extend(&[0x48, 0x8D, 0x77, 0x08]); // lea rsi, [rdi+8]
    a.mov_eax(1);
    a.mov_edi(1);
    a.syscall();
    a.b.push(0xC3); // ret

    // q_atom
    a.mark("q_atom");
    a.movabs_rax_label(".ATOMS");
    a.b.extend(&[0x48, 0xC1, 0xE7, 0x03]); // shl rdi, 3
    a.b.extend(&[0x48, 0x01, 0xF8]); // add rax, rdi
    a.b.extend(&[0x48, 0x8B, 0x30]); // mov rsi, [rax]
    a.b.extend(&[0x48, 0x83, 0xC6, 0x08]); // add rsi, 8 (tras la clase)
    a.b.extend(&[0x48, 0x8B, 0x16]); // mov rdx, [rsi]
    a.b.extend(&[0x48, 0x83, 0xC6, 0x08]); // add rsi, 8
    a.mov_eax(1);
    a.mov_edi(1);
    a.syscall();
    a.b.push(0xC3); // ret

    // sp: " " en stdout
    a.mark("sp");
    a.b.push(0x6A);
    a.b.push(0x20);
    a.b.extend(&[0x48, 0x89, 0xE6]);
    a.mov_edx(1);
    a.mov_edi(1);
    a.mov_eax(1);
    a.syscall();
    a.pop_rax();
    a.b.push(0xC3); // ret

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

    // ---- biblioteca general (RFC 0008): r_alloc, r_list_push,
    // ---- r_read_file, r_save_file, r_utf8_ok, r_fail_io, p_bytes/q_bytes

    // r_alloc: rdi = bytes -> rax (bump del heap, alineado a 8);
    // pisa rcx/rdx/rax.
    a.mark("r_alloc");
    a.b.extend(&[0x48, 0xB9]); // movabs rcx, HEAP_PTR
    a.b.extend(&HEAP_PTR_ADDR.to_le_bytes());
    a.b.extend(&[0x48, 0x8B, 0x11]); // mov rdx, [rcx]
    a.b.extend(&[0x48, 0x89, 0xD0]); // mov rax, rdx
    a.b.extend(&[0x48, 0x83, 0xC7, 0x07]); // add rdi, 7
    a.b.extend(&[0x48, 0x83, 0xE7, 0xF8]); // and rdi, -8
    a.b.extend(&[0x48, 0x83, 0xC7, 0x08]); // add rdi, 8 (prefijo de clase)
    a.b.extend(&[0x48, 0x01, 0xFA]); // add rdx, rdi
    a.b.extend(&[0x48, 0x89, 0x11]); // mov [rcx], rdx
    a.b.extend(&[0x48, 0x83, 0xC0, 0x08]); // add rax, 8 (objeto tras el prefijo)
    a.b.push(0xC3); // ret

    // r_list_push: rdi = lista, rsi = elemento -> rax = lista nueva
    // (copia pura: la original queda intacta, como en el interprete).
    a.mark("r_list_push");
    a.b.extend(&[0x48, 0x8B, 0x07]); // mov rax, [rdi] = n
    a.b.extend(&[0x48, 0x8D, 0x48, 0x01]); // lea rcx, [rax+1]
    a.b.extend(&[0x48, 0x89, 0xCA]); // mov rdx, rcx
    a.b.extend(&[0x48, 0xC1, 0xE2, 0x03]); // shl rdx, 3
    a.b.extend(&[0x48, 0x83, 0xC2, 0x08]); // add rdx, 8
    a.b.extend(&[0x49, 0x89, 0xF8]); // mov r8, rdi
    a.b.extend(&[0x49, 0x89, 0xF1]); // mov r9, rsi
    a.b.extend(&[0x49, 0x89, 0xCA]); // mov r10, rcx
    a.b.extend(&[0x48, 0x89, 0xD7]); // mov rdi, rdx (tamano)
    a.call("r_alloc"); // rax = destino
    a.b.extend(&[0x48, 0xC7, 0x40, 0xF8, 2, 0, 0, 0]); // clase 2 en [rax-8]
    a.b.extend(&[0x4C, 0x89, 0x10]); // mov [rax], r10
    a.b.extend(&[0x49, 0x8D, 0x70, 0x08]); // lea rsi, [r8+8]
    a.b.extend(&[0x48, 0x8D, 0x50, 0x08]); // lea rdx, [rax+8]
    a.b.extend(&[0x49, 0x8D, 0x4A, 0xFF]); // lea rcx, [r10-1]
    let lp_cp = a.label();
    let lp_fin = a.label();
    a.mark(&lp_cp);
    a.b.extend(&[0x48, 0x83, 0xF9, 0x00]); // cmp rcx, 0
    a.jcc(4, &lp_fin); // je
    a.b.extend(&[0x4C, 0x8B, 0x1E]); // mov r11, [rsi]
    a.b.extend(&[0x4C, 0x89, 0x1A]); // mov [rdx], r11
    a.b.extend(&[0x48, 0x83, 0xC6, 0x08]); // add rsi, 8
    a.b.extend(&[0x48, 0x83, 0xC2, 0x08]); // add rdx, 8
    a.b.extend(&[0x48, 0xFF, 0xC9]); // dec rcx
    a.jmp(&lp_cp);
    a.mark(&lp_fin);
    a.b.extend(&[0x4C, 0x89, 0x0A]); // mov [rdx], r9
    a.b.push(0xC3); // ret

    // r_list_push_real: rdi = lista pareada, rsi = payload,
    // rdx = tag -> rax = lista nueva pareada con el par al final.
    a.mark("r_list_push_real");
    a.b.extend(&[0x48, 0x8B, 0x07]); // mov rax, [rdi] = n
    a.b.extend(&[0x48, 0x8D, 0x48, 0x01]); // lea rcx, [rax+1]
    a.b.extend(&[0x49, 0x89, 0xF8]); // mov r8, rdi (origen)
    a.b.extend(&[0x49, 0x89, 0xF1]); // mov r9, rsi (payload)
    a.b.extend(&[0x52]); // push rdx (tag; sobrevive a r_alloc)
    a.b.extend(&[0x49, 0x89, 0xCA]); // mov r10, rcx (largo nuevo)
    a.b.extend(&[0x48, 0x89, 0xCA]); // mov rdx, rcx
    a.b.extend(&[0x48, 0xC1, 0xE2, 0x04]); // shl rdx, 4
    a.b.extend(&[0x48, 0x83, 0xC2, 0x08]); // add rdx, 8 (bytes)
    a.b.extend(&[0x48, 0x89, 0xD7]); // mov rdi, rdx (tamano)
    a.call("r_alloc"); // rax = destino
    a.b.extend(&[0x48, 0xC7, 0x40, 0xF8, 2, 0, 0, 0]); // clase 2 en [rax-8]
    a.b.extend(&[0x4C, 0x89, 0x10]); // mov [rax], r10
    a.b.extend(&[0x41, 0x5B]); // pop r11 (tag)
    a.b.extend(&[0x50]); // push rax (destino)
    a.b.extend(&[0x49, 0x8D, 0x70, 0x08]); // lea rsi, [r8+8]
    a.b.extend(&[0x48, 0x8D, 0x50, 0x08]); // lea rdx, [rax+8]
    a.b.extend(&[0x49, 0x8D, 0x4A, 0xFF]); // lea rcx, [r10-1]
    let cp2 = a.label();
    let fin2 = a.label();
    a.mark(&cp2);
    a.b.extend(&[0x48, 0x83, 0xF9, 0x00]); // cmp rcx, 0
    a.jcc(4, &fin2); // je
    a.b.extend(&[0x48, 0x8B, 0x06]); // mov rax, [rsi]
    a.b.extend(&[0x48, 0x89, 0x02]); // mov [rdx], rax
    a.b.extend(&[0x48, 0x8B, 0x46, 0x08]); // mov rax, [rsi+8]
    a.b.extend(&[0x48, 0x89, 0x42, 0x08]); // mov [rdx+8], rax
    a.b.extend(&[0x48, 0x83, 0xC6, 0x10]); // add rsi, 16
    a.b.extend(&[0x48, 0x83, 0xC2, 0x10]); // add rdx, 16
    a.b.extend(&[0x48, 0xFF, 0xC9]); // dec rcx
    a.jmp(&cp2);
    a.mark(&fin2);
    a.b.extend(&[0x4C, 0x89, 0x0A]); // mov [rdx], r9
    a.b.extend(&[0x4C, 0x89, 0x5A, 0x08]); // mov [rdx+8], r11
    a.b.extend(&[0x58]); // pop rax (destino)
    a.b.push(0xC3); // ret

    // r_utf8_ok: rdi = Bytes -> rax 1 (UTF-8 valido) o 0.
    a.mark("r_utf8_ok");
    a.b.extend(&[0x48, 0x8B, 0x0F]); // mov rcx, [rdi] = n
    a.b.extend(&[0x48, 0x8D, 0x77, 0x08]); // lea rsi, [rdi+8]
    a.b.extend(&[0x4D, 0x31, 0xC0]); // xor r8, r8 (i)
    let u_next = a.label();
    let u_bad = a.label();
    let u_ok = a.label();
    let u_two = a.label();
    let u_three = a.label();
    let u_cont = a.label();
    let u_cpok = a.label();
    a.mark(&u_next);
    a.b.extend(&[0x49, 0x39, 0xC8]); // cmp r8, rcx
    a.jcc(3, &u_ok); // jae: fin, valido
    a.b.extend(&[0x44, 0x0F, 0xB6, 0x0E]); // movzx r9d, byte [rsi]
    a.b.extend(&[0x48, 0xFF, 0xC6]); // inc rsi
    a.b.extend(&[0x49, 0xFF, 0xC0]); // inc r8
    a.b.extend(&[0x41, 0x80, 0xF9, 0x80]); // cmp r9b, 0x80
    a.jcc(2, &u_next); // jb: ascii
    a.b.extend(&[0x41, 0x80, 0xF9, 0xC2]); // cmp r9b, 0xC2
    a.jcc(2, &u_bad); // jb: 80..C1 no inician secuencia
    a.b.extend(&[0x41, 0x80, 0xF9, 0xE0]); // cmp r9b, 0xE0
    a.jcc(2, &u_two); // jb: C2..DF
    a.b.extend(&[0x41, 0x80, 0xF9, 0xF0]); // cmp r9b, 0xF0
    a.jcc(2, &u_three); // jb: E0..EF
    a.b.extend(&[0x41, 0x80, 0xF9, 0xF5]); // cmp r9b, 0xF5
    a.jcc(3, &u_bad); // jae: >= F5
    // F0..F4: 3 continuaciones, min 0x10000, cp = b & 7
    a.b.extend(&[0x41, 0xBA, 0x03, 0x00, 0x00, 0x00]); // mov r10d, 3
    a.b.extend(&[0x45, 0x89, 0xCB]); // mov r11d, r9d
    a.b.extend(&[0x41, 0x83, 0xE3, 0x07]); // and r11d, 7
    a.b.extend(&[0xBA, 0x00, 0x00, 0x01, 0x00]); // mov edx, 0x10000
    a.jmp(&u_cont);
    a.mark(&u_two); // C2..DF: 1 continuacion, min 0x80, cp = b & 0x1F
    a.b.extend(&[0x41, 0xBA, 0x01, 0x00, 0x00, 0x00]); // mov r10d, 1
    a.b.extend(&[0x45, 0x89, 0xCB]); // mov r11d, r9d
    a.b.extend(&[0x41, 0x83, 0xE3, 0x1F]); // and r11d, 0x1F
    a.b.extend(&[0xBA, 0x80, 0x00, 0x00, 0x00]); // mov edx, 0x80
    a.jmp(&u_cont);
    a.mark(&u_three); // E0..EF: 2 continuaciones, min 0x800, cp = b & 0xF
    a.b.extend(&[0x41, 0xBA, 0x02, 0x00, 0x00, 0x00]); // mov r10d, 2
    a.b.extend(&[0x45, 0x89, 0xCB]); // mov r11d, r9d
    a.b.extend(&[0x41, 0x83, 0xE3, 0x0F]); // and r11d, 0x0F
    a.b.extend(&[0xBA, 0x00, 0x08, 0x00, 0x00]); // mov edx, 0x800
    a.mark(&u_cont);
    a.b.extend(&[0x45, 0x85, 0xD2]); // test r10d, r10d
    a.jcc(4, &u_cpok); // je: secuencia completa
    a.b.extend(&[0x49, 0x39, 0xC8]); // cmp r8, rcx
    a.jcc(3, &u_bad); // jae: truncado
    a.b.extend(&[0x44, 0x0F, 0xB6, 0x0E]); // movzx r9d, byte [rsi]
    a.b.extend(&[0x48, 0xFF, 0xC6]); // inc rsi
    a.b.extend(&[0x49, 0xFF, 0xC0]); // inc r8
    a.b.extend(&[0x41, 0x80, 0xF9, 0x80]); // cmp r9b, 0x80
    a.jcc(2, &u_bad); // jb: no es continuacion
    a.b.extend(&[0x41, 0x80, 0xF9, 0xC0]); // cmp r9b, 0xC0
    a.jcc(7, &u_bad); // ja: no es continuacion
    a.b.extend(&[0x41, 0xC1, 0xE3, 0x06]); // shl r11d, 6
    a.b.extend(&[0x44, 0x89, 0xC8]); // mov eax, r9d
    a.b.extend(&[0x83, 0xE0, 0x3F]); // and eax, 0x3F
    a.b.extend(&[0x41, 0x01, 0xC3]); // add r11d, eax
    a.b.extend(&[0x41, 0xFF, 0xCA]); // dec r10d
    a.jmp(&u_cont);
    a.mark(&u_cpok);
    a.b.extend(&[0x41, 0x39, 0xD3]); // cmp r11d, edx
    a.jcc(2, &u_bad); // jb: bajo el minimo (sobreancho)
    a.b.extend(&[0x41, 0x81, 0xFB, 0xFF, 0xFF, 0x10, 0x00]); // cmp r11d, 0x10FFFF
    a.jcc(7, &u_bad); // ja: fuera de rango
    a.b.extend(&[0x41, 0x81, 0xFB, 0x00, 0xD8, 0x00, 0x00]); // cmp r11d, 0xD800
    a.jcc(2, &u_next); // jb: no es surrogado
    a.b.extend(&[0x41, 0x81, 0xFB, 0x00, 0xE0, 0x00, 0x00]); // cmp r11d, 0xE000
    a.jcc(2, &u_bad); // jb: surrogado
    a.jmp(&u_next);
    a.mark(&u_ok);
    a.b.extend(&[0xB8, 0x01, 0x00, 0x00, 0x00]); // mov eax, 1
    a.b.push(0xC3); // ret
    a.mark(&u_bad);
    a.b.extend(&[0x31, 0xC0]); // xor eax, eax
    a.b.push(0xC3); // ret

    // r_fail_io: rdi = ruta (Text), esi = linea, rdx = prefijo,
    // rcx = largo del prefijo. Escribe el error y sale con 1.
    a.mark("r_fail_io");
    a.b.extend(&[0x48, 0x89, 0xFB]); // mov rbx, rdi
    a.b.extend(&[0x41, 0x89, 0xF4]); // mov r12d, esi
    a.b.extend(&[0x49, 0x89, 0xD0]); // mov r8, rdx
    a.b.extend(&[0x49, 0x89, 0xC9]); // mov r9, rcx
    let f_err = a.str_blob(b"error: ".to_vec());
    let f_quote = a.str_blob(b"'".to_vec());
    let f_line = a.str_blob(b"' (line ".to_vec());
    let f_post = a.str_blob(b")\n".to_vec());
    let f_write = |a: &mut Asm, label: &str, len: i32| {
        a.movabs_rax_label(label);
        a.mov_rr(Reg::Rsi, Reg::Rax);
        a.mov_edx(len);
        a.mov_edi(2);
        a.mov_eax(1);
        a.syscall();
    };
    f_write(a, &f_err, 7);
    a.b.extend(&[0x4C, 0x89, 0xC6]); // mov rsi, r8
    a.b.extend(&[0x4C, 0x89, 0xCA]); // mov rdx, r9
    a.mov_edi(2);
    a.mov_eax(1);
    a.syscall();
    f_write(a, &f_quote, 1);
    a.b.extend(&[0x48, 0x8D, 0x73, 0x08]); // lea rsi, [rbx+8]
    a.b.extend(&[0x48, 0x8B, 0x13]); // mov rdx, [rbx]
    a.mov_edi(2);
    a.mov_eax(1);
    a.syscall();
    f_write(a, &f_line, 8);
    a.b.extend(&[0x48, 0x83, 0xEC, 0x20]); // sub rsp, 32
    a.lea_mem(Reg::Rsi, Reg::Rsp, 32);
    a.b.extend(&[0x4C, 0x89, 0xE0]); // mov rax, r12
    a.movabs_r64(Reg::Rcx, 10);
    let f_conv = a.label();
    a.mark(&f_conv);
    a.mov_ri32(Reg::Rdx, 0);
    a.b.extend(&[0x48, 0xF7, 0xF1]); // div rcx
    a.add_ri32(Reg::Rdx, 0x30);
    a.add_ri32(Reg::Rsi, -1);
    a.b.extend(&[0x88, 0x16]); // mov [rsi], dl
    a.test_rr(Reg::Rax, Reg::Rax);
    a.jcc(5, &f_conv); // jne
    a.lea_mem(Reg::Rdx, Reg::Rsp, 32);
    a.sub_rr(Reg::Rdx, Reg::Rsi);
    a.mov_edi(2);
    a.mov_eax(1);
    a.syscall();
    a.b.extend(&[0x48, 0x83, 0xC4, 0x20]); // add rsp, 32
    f_write(a, &f_post, 2);
    a.mov_edi(1);
    a.mov_eax(60);
    a.syscall();

    // r_read_file: rdi = ruta (Text) -> rax = Bytes o 0 si falla.
    // Lee el archivo completo; el tamano viene de fstat.
    a.mark("r_read_file");
    a.push_reg(Reg::Rbx);
    a.push_reg(Reg::R12);
    a.push_reg(Reg::R13);
    a.push_reg(Reg::R14);
    a.push_reg(Reg::R15);
    a.b.extend(&[0x4C, 0x8B, 0x3F]); // mov r15, [rdi] (largo de la ruta)
    a.b.extend(&[0x48, 0x8D, 0x77, 0x08]); // lea rsi, [rdi+8]
    a.b.extend(&[0x4C, 0x89, 0xF8]); // mov rax, r15
    a.b.extend(&[0x48, 0x8D, 0x78, 0x01]); // lea rdi, [rax+1]
    a.call("r_alloc");
    a.b.extend(&[0x48, 0x89, 0xC3]); // mov rbx, rax (copia NUL)
    a.b.extend(&[0x4C, 0x89, 0xF9]); // mov rcx, r15
    a.b.extend(&[0x48, 0x89, 0xC2]); // mov rdx, rax
    let rd_cp = a.label();
    let rd_cpd = a.label();
    a.mark(&rd_cp);
    a.b.extend(&[0x48, 0x83, 0xF9, 0x00]); // cmp rcx, 0
    a.jcc(4, &rd_cpd); // je
    a.b.extend(&[0x8A, 0x06]); // mov al, [rsi]
    a.b.extend(&[0x88, 0x02]); // mov [rdx], al
    a.b.extend(&[0x48, 0xFF, 0xC6]); // inc rsi
    a.b.extend(&[0x48, 0xFF, 0xC2]); // inc rdx
    a.b.extend(&[0x48, 0xFF, 0xC9]); // dec rcx
    a.jmp(&rd_cp);
    a.mark(&rd_cpd);
    a.b.extend(&[0xC6, 0x02, 0x00]); // mov byte [rdx], 0
    a.b.extend(&[0x48, 0x89, 0xDF]); // mov rdi, rbx
    a.b.extend(&[0x31, 0xF6]); // xor esi, esi (O_RDONLY)
    a.b.extend(&[0x31, 0xD2]); // xor edx, edx
    a.b.extend(&[0xB8, 0x02, 0x00, 0x00, 0x00]); // mov eax, 2 (open)
    a.syscall();
    a.b.extend(&[0x48, 0x85, 0xC0]); // test rax, rax
    let rd_ret0 = a.label();
    let rd_ferr = a.label();
    let rd_rerr = a.label();
    let rd_done = a.label();
    let rd_pops = a.label();
    a.jcc(8, &rd_ret0); // js: sin fd que cerrar
    a.b.extend(&[0x49, 0x89, 0xC4]); // mov r12, rax (fd)
    a.b.extend(&[0x48, 0x81, 0xEC, 0xA0, 0x00, 0x00, 0x00]); // sub rsp, 160
    a.b.extend(&[0x4C, 0x89, 0xE7]); // mov rdi, r12
    a.b.extend(&[0x48, 0x89, 0xE6]); // mov rsi, rsp
    a.b.extend(&[0xB8, 0x05, 0x00, 0x00, 0x00]); // mov eax, 5 (fstat)
    a.syscall();
    a.b.extend(&[0x48, 0x85, 0xC0]); // test rax, rax
    a.jcc(8, &rd_ferr); // js
    a.b.extend(&[0x4C, 0x8B, 0xB4, 0x24, 0x30, 0x00, 0x00, 0x00]); // mov r14, [rsp+48]
    a.b.extend(&[0x48, 0x81, 0xC4, 0xA0, 0x00, 0x00, 0x00]); // add rsp, 160
    a.b.extend(&[0x49, 0x8D, 0x7E, 0x08]); // lea rdi, [r14+8]
    a.call("r_alloc");
    a.b.extend(&[0x48, 0xC7, 0x40, 0xF8, 3, 0, 0, 0]); // clase 3 en [rax-8]
    a.b.extend(&[0x49, 0x89, 0xC5]); // mov r13, rax (buffer)
    a.b.extend(&[0x4D, 0x8D, 0x7D, 0x08]); // lea r15, [r13+8] (cursor)
    let rd_loop = a.label();
    a.mark(&rd_loop);
    a.b.extend(&[0x4D, 0x85, 0xF6]); // test r14, r14
    a.jcc(4, &rd_done); // je: completo
    a.b.extend(&[0x31, 0xC0]); // xor eax, eax (read)
    a.b.extend(&[0x4C, 0x89, 0xE7]); // mov rdi, r12
    a.b.extend(&[0x4C, 0x89, 0xFE]); // mov rsi, r15
    a.b.extend(&[0x4C, 0x89, 0xF2]); // mov rdx, r14
    a.syscall();
    a.b.extend(&[0x48, 0x85, 0xC0]); // test rax, rax
    a.jcc(8, &rd_rerr); // js: error de lectura
    a.jcc(4, &rd_done); // je: EOF antes (archivo encogido)
    a.b.extend(&[0x49, 0x01, 0xC7]); // add r15, rax
    a.b.extend(&[0x49, 0x29, 0xC6]); // sub r14, rax
    a.jmp(&rd_loop);
    a.mark(&rd_done);
    a.b.extend(&[0x4C, 0x89, 0xF8]); // mov rax, r15
    a.b.extend(&[0x4C, 0x29, 0xE8]); // sub rax, r13
    a.b.extend(&[0x48, 0x83, 0xE8, 0x08]); // sub rax, 8
    a.b.extend(&[0x49, 0x89, 0x45, 0x00]); // mov [r13], rax
    a.b.extend(&[0x4C, 0x89, 0xE7]); // mov rdi, r12
    a.b.extend(&[0xB8, 0x03, 0x00, 0x00, 0x00]); // mov eax, 3 (close)
    a.syscall();
    a.b.extend(&[0x4C, 0x89, 0xE8]); // mov rax, r13
    a.jmp(&rd_pops);
    a.mark(&rd_ferr);
    a.b.extend(&[0x48, 0x81, 0xC4, 0xA0, 0x00, 0x00, 0x00]); // add rsp, 160
    a.mark(&rd_rerr);
    a.b.extend(&[0x4C, 0x89, 0xE7]); // mov rdi, r12
    a.b.extend(&[0xB8, 0x03, 0x00, 0x00, 0x00]); // mov eax, 3 (close)
    a.syscall();
    a.b.extend(&[0x31, 0xC0]); // xor eax, eax
    a.jmp(&rd_pops);
    a.mark(&rd_ret0);
    a.b.extend(&[0x31, 0xC0]); // xor eax, eax
    a.mark(&rd_pops);
    a.pop_reg(Reg::R15);
    a.pop_reg(Reg::R14);
    a.pop_reg(Reg::R13);
    a.pop_reg(Reg::R12);
    a.pop_reg(Reg::Rbx);
    a.b.push(0xC3); // ret

    // r_save_file: rdi = ruta (Text), rsi = datos (Bytes)
    // -> rax 0 (escribio) o 1 (fallo). Crea/trunca, como open 'wb'.
    a.mark("r_save_file");
    a.push_reg(Reg::Rbx);
    a.push_reg(Reg::R12);
    a.push_reg(Reg::R13);
    a.push_reg(Reg::R15);
    a.b.extend(&[0x49, 0x89, 0xF5]); // mov r13, rsi (datos)
    a.b.extend(&[0x49, 0x83, 0xC5, 0x08]); // add r13, 8 (cursor)
    a.b.extend(&[0x4C, 0x8B, 0x3E]); // mov r15, [rsi] (restante)
    a.b.extend(&[0x48, 0x8B, 0x07]); // mov rax, [rdi] (largo de la ruta)
    a.b.extend(&[0x49, 0x89, 0xC4]); // mov r12, rax
    a.b.extend(&[0x48, 0x8D, 0x77, 0x08]); // lea rsi, [rdi+8]
    a.b.extend(&[0x48, 0x8D, 0x78, 0x01]); // lea rdi, [rax+1]
    a.call("r_alloc");
    a.b.extend(&[0x48, 0x89, 0xC3]); // mov rbx, rax (copia NUL)
    a.b.extend(&[0x4C, 0x89, 0xE1]); // mov rcx, r12
    a.b.extend(&[0x48, 0x89, 0xC2]); // mov rdx, rax
    let sv_cp = a.label();
    let sv_cpd = a.label();
    a.mark(&sv_cp);
    a.b.extend(&[0x48, 0x83, 0xF9, 0x00]); // cmp rcx, 0
    a.jcc(4, &sv_cpd); // je
    a.b.extend(&[0x8A, 0x06]); // mov al, [rsi]
    a.b.extend(&[0x88, 0x02]); // mov [rdx], al
    a.b.extend(&[0x48, 0xFF, 0xC6]); // inc rsi
    a.b.extend(&[0x48, 0xFF, 0xC2]); // inc rdx
    a.b.extend(&[0x48, 0xFF, 0xC9]); // dec rcx
    a.jmp(&sv_cp);
    a.mark(&sv_cpd);
    a.b.extend(&[0xC6, 0x02, 0x00]); // mov byte [rdx], 0
    a.b.extend(&[0x48, 0x89, 0xDF]); // mov rdi, rbx
    a.b.extend(&[0xBE, 0x41, 0x02, 0x00, 0x00]); // mov esi, 0x241
    a.b.extend(&[0xBA, 0xA4, 0x01, 0x00, 0x00]); // mov edx, 0o644
    a.b.extend(&[0xB8, 0x02, 0x00, 0x00, 0x00]); // mov eax, 2 (open)
    a.syscall();
    a.b.extend(&[0x48, 0x85, 0xC0]); // test rax, rax
    let sv_err1 = a.label();
    let sv_werr = a.label();
    let sv_wok = a.label();
    let sv_pops = a.label();
    a.jcc(8, &sv_err1); // js
    a.b.extend(&[0x49, 0x89, 0xC4]); // mov r12, rax (fd)
    let sv_loop = a.label();
    a.mark(&sv_loop);
    a.b.extend(&[0x4D, 0x85, 0xFF]); // test r15, r15
    a.jcc(4, &sv_wok); // je: escrito todo
    a.b.extend(&[0xB8, 0x01, 0x00, 0x00, 0x00]); // mov eax, 1 (write)
    a.b.extend(&[0x4C, 0x89, 0xE7]); // mov rdi, r12
    a.b.extend(&[0x4C, 0x89, 0xEE]); // mov rsi, r13
    a.b.extend(&[0x4C, 0x89, 0xFA]); // mov rdx, r15
    a.syscall();
    a.b.extend(&[0x48, 0x85, 0xC0]); // test rax, rax
    a.jcc(14, &sv_werr); // jle: error o sin avance
    a.b.extend(&[0x49, 0x01, 0xC5]); // add r13, rax
    a.b.extend(&[0x49, 0x29, 0xC7]); // sub r15, rax
    a.jmp(&sv_loop);
    a.mark(&sv_wok);
    a.b.extend(&[0x4C, 0x89, 0xE7]); // mov rdi, r12
    a.b.extend(&[0xB8, 0x03, 0x00, 0x00, 0x00]); // mov eax, 3 (close)
    a.syscall();
    a.b.extend(&[0x31, 0xC0]); // xor eax, eax
    a.jmp(&sv_pops);
    a.mark(&sv_werr);
    a.b.extend(&[0x4C, 0x89, 0xE7]); // mov rdi, r12
    a.b.extend(&[0xB8, 0x03, 0x00, 0x00, 0x00]); // mov eax, 3 (close)
    a.syscall();
    a.b.extend(&[0xB8, 0x01, 0x00, 0x00, 0x00]); // mov eax, 1
    a.jmp(&sv_pops);
    a.mark(&sv_err1);
    a.b.extend(&[0xB8, 0x01, 0x00, 0x00, 0x00]); // mov eax, 1
    a.mark(&sv_pops);
    a.pop_reg(Reg::R15);
    a.pop_reg(Reg::R13);
    a.pop_reg(Reg::R12);
    a.pop_reg(Reg::Rbx);
    a.b.push(0xC3); // ret

    // p_bytes / q_bytes: rdi = Bytes; formato b"..." del interprete
    // (fmt del espec: 32..126 crudo salvo comilla y barra; \xNN).
    // p_ agrega el salto de linea; q_ no. Cursor en rbx, fin en r12,
    // tabla hex en r13, bandera en r14d.
    a.mark("p_bytes");
    a.push_reg(Reg::Rbx);
    a.push_reg(Reg::R12);
    a.push_reg(Reg::R13);
    a.push_reg(Reg::R14);
    a.b.extend(&[0xBA, 0x01, 0x00, 0x00, 0x00]); // mov edx, 1
    let by_body = a.label();
    a.jmp(&by_body);
    a.mark("q_bytes");
    a.push_reg(Reg::Rbx);
    a.push_reg(Reg::R12);
    a.push_reg(Reg::R13);
    a.push_reg(Reg::R14);
    a.b.extend(&[0x31, 0xD2]); // xor edx, edx
    a.mark(&by_body);
    a.b.extend(&[0x41, 0x89, 0xD6]); // mov r14d, edx
    a.b.extend(&[0x48, 0x89, 0xFB]); // mov rbx, rdi
    a.b.extend(&[0x4C, 0x8B, 0x27]); // mov r12, [rdi]
    a.b.extend(&[0x48, 0x83, 0xC3, 0x08]); // add rbx, 8
    a.b.extend(&[0x49, 0x01, 0xDC]); // add r12, rbx
    let hexlbl = a.str_blob(b"0123456789abcdef".to_vec());
    a.movabs_rax_label(&hexlbl);
    a.b.extend(&[0x49, 0x89, 0xC5]); // mov r13, rax
    a.b.extend(&[0xB1, 0x62]); // mov cl, 'b'
    emit_write_byte(a);
    a.b.extend(&[0xB1, 0x22]); // mov cl, '"'
    emit_write_byte(a);
    let by_loop = a.label();
    let by_fin = a.label();
    let by_hex = a.label();
    a.mark(&by_loop);
    a.b.extend(&[0x4C, 0x39, 0xE3]); // cmp rbx, r12
    a.jcc(3, &by_fin); // jae
    a.b.extend(&[0x48, 0x0F, 0xB6, 0x0B]); // movzx ecx, byte [rbx]
    a.b.extend(&[0x48, 0xFF, 0xC3]); // inc rbx
    a.b.extend(&[0x80, 0xF9, 0x22]); // cmp cl, '"'
    a.jcc(4, &by_hex); // je: se escapa como \x22 (fmt del espec)
    a.b.extend(&[0x80, 0xF9, 0x5C]); // cmp cl, '\'
    a.jcc(4, &by_hex); // je: se escapa como \x5c
    a.b.extend(&[0x80, 0xF9, 0x20]); // cmp cl, 0x20
    a.jcc(2, &by_hex); // jb
    a.b.extend(&[0x80, 0xF9, 0x7E]); // cmp cl, 0x7E
    a.jcc(7, &by_hex); // ja
    emit_write_byte(a);
    a.jmp(&by_loop);
    a.mark(&by_hex);
    a.b.extend(&[0x41, 0x89, 0xC8]); // mov r8d, ecx
    a.b.extend(&[0xB1, 0x5C]); // mov cl, '\'
    emit_write_byte(a);
    a.b.extend(&[0xB1, 0x78]); // mov cl, 'x'
    emit_write_byte(a);
    a.b.extend(&[0x44, 0x89, 0xC0]); // mov eax, r8d
    a.b.extend(&[0xC1, 0xE8, 0x04]); // shr eax, 4
    a.b.extend(&[0x49, 0x0F, 0xB6, 0x4C, 0x05, 0x00]); // movzx ecx, [r13+rax]
    emit_write_byte(a);
    a.b.extend(&[0x44, 0x89, 0xC0]); // mov eax, r8d
    a.b.extend(&[0x83, 0xE0, 0x0F]); // and eax, 15
    a.b.extend(&[0x49, 0x0F, 0xB6, 0x4C, 0x05, 0x00]); // movzx ecx, [r13+rax]
    emit_write_byte(a);
    a.jmp(&by_loop);
    a.mark(&by_fin);
    a.b.extend(&[0xB1, 0x22]); // mov cl, '"'
    emit_write_byte(a);
    a.b.extend(&[0x45, 0x85, 0xF6]); // test r14d, r14d
    let by_out = a.label();
    a.jcc(4, &by_out); // je: sin salto (q_)
    a.b.extend(&[0xB1, 0x0A]); // mov cl, '\n'
    emit_write_byte(a);
    a.mark(&by_out);
    a.pop_reg(Reg::R14);
    a.pop_reg(Reg::R13);
    a.pop_reg(Reg::R12);
    a.pop_reg(Reg::Rbx);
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
    b.extend(&3u16.to_le_bytes()); // e_phnum: RX + RW + STACK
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
    // PT_LOAD RW: segmento propio (profundidad + heap)
    b.extend(&1u32.to_le_bytes());
    b.extend(&6u32.to_le_bytes()); // RW
    b.extend(&(PAGE as u64).to_le_bytes()); // offset
    b.extend(&RW_BASE.to_le_bytes()); // vaddr
    b.extend(&RW_BASE.to_le_bytes()); // paddr
    b.extend(&0u64.to_le_bytes()); // filesz
    b.extend(&HEAP_SIZE.to_le_bytes()); // memsz
    b.extend(&(PAGE as u64).to_le_bytes()); // align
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


/// Genera el helper `fail_index` (formato dinamico de idx/n/line).
/// Construye el mensaje hacia atras en el stack y escribe por partes:
///   "error: " | "index " | idx | " out of range for list of length " |
///   n | " (line " | line | ")" | "\n"

/// q_text_cat: rdi = a, rsi = b (Text [len][bytes]); rax = Text nuevo
/// [len_a+len_b][a][b] en el heap.
fn emit_text_cat(a: &mut Asm) {
    a.mark("q_text_cat");
    a.b.push(0x53); // push rbx
    a.b.push(0x41); a.b.push(0x54); // push r12
    a.b.push(0x41); a.b.push(0x55); // push r13
    a.b.extend(&[0x48, 0x89, 0xFB]); // mov rbx, rdi = a
    a.b.extend(&[0x49, 0x89, 0xF4]); // mov r12, rsi = b
    // bytes = 8 + len_a + len_b -> rdx; alloc (rax = dst)
    a.b.extend(&[0x48, 0x8B, 0x03]); // mov rax, [rbx]
    a.b.extend(&[0x49, 0x03, 0x04, 0x24]); // add rax, [r12]
    a.b.extend(&[0x48, 0x89, 0xC2]); // mov rdx, rax
    a.b.extend(&[0x48, 0x83, 0xC2, 0x10]); // add rdx, 16 (clase + largo)
    a.b.extend(&[0x48, 0xB9]); // movabs rcx, HEAP_PTR
    a.b.extend(&HEAP_PTR_ADDR.to_le_bytes());
    a.b.extend(&[0x4C, 0x8B, 0x01]); // mov r8, [rcx]
    a.b.extend(&[0x4D, 0x89, 0xC1]); // mov r9, r8
    a.b.extend(&[0x49, 0x01, 0xD1]); // add r9, rdx
    a.b.extend(&[0x4C, 0x89, 0x09]); // mov [rcx], r9
    a.b.extend(&[0x4C, 0x89, 0xC0]); // mov rax, r8 = dst
    a.b.extend(&[0x48, 0x83, 0xC0, 0x08]); // add rax, 8 (tras la clase)
    a.b.extend(&[0x49, 0x89, 0xC5]); // mov r13, rax = dst
    a.b.extend(&[0x49, 0xC7, 0x45, 0xF8, 1, 0, 0, 0]); // clase Text en [r13-8]
    // [r13] = len_a + len_b
    a.b.extend(&[0x48, 0x8B, 0x03]); // mov rax, [rbx]
    a.b.extend(&[0x49, 0x03, 0x04, 0x24]); // add rax, [r12]
    a.b.extend(&[0x49, 0x89, 0x45, 0x00]); // mov [r13], rax
    // copia a: dst+8 <- a+8
    a.b.extend(&[0x49, 0x8D, 0x7D, 0x08]); // lea rdi, [r13+8]
    a.b.extend(&[0x48, 0x8D, 0x73, 0x08]); // lea rsi, [rbx+8]
    a.b.extend(&[0x48, 0x8B, 0x0B]); // mov rcx, [rbx]
    a.b.extend(&[0xF3, 0xA4]); // rep movsb
    // copia b: dst+8+len_a <- b+8
    a.b.extend(&[0x49, 0x8D, 0x7D, 0x08]); // lea rdi, [r13+8]
    a.b.extend(&[0x48, 0x03, 0x3B]); // add rdi, [rbx]
    a.b.extend(&[0x49, 0x8D, 0x74, 0x24, 0x08]); // lea rsi, [r12+8]
    a.b.extend(&[0x49, 0x8B, 0x0C, 0x24]); // mov rcx, [r12]
    a.b.extend(&[0xF3, 0xA4]); // rep movsb
    a.b.extend(&[0x4C, 0x89, 0xE8]); // mov rax, r13
    a.b.push(0x41); a.b.push(0x5D); // pop r13
    a.b.push(0x41); a.b.push(0x5C); // pop r12
    a.b.push(0x5B); // pop rbx
    a.b.push(0xC3); // ret
}

/// fail_<name>: edx = line; imprime "error: <texto> (line L)\n" en
/// stderr y sale con 1 (espejo de fail_index, sin indice/largo).
fn emit_fail_named(a: &mut Asm, label: &str, text: &[u8]) {
    a.mark(label);
    a.b.extend(&[0x49, 0x89, 0xD6]); // mov r14, rdx = line
    a.b.extend(&[0x48, 0x81, 0xEC, 0x80, 0x00, 0x00, 0x00]); // sub rsp, 128
    a.b.extend(&[0x4C, 0x8D, 0x7C, 0x24, 0x80]); // lea r15, [rsp+128]
    // '\n' y ')' (el mensaje termina en "(line L)\n")
    for b in [b'\n', b')'] {
        a.b.extend(&[0x49, 0xFF, 0xCF]); // dec r15
        a.b.extend(&[0x41, 0xC6, 0x07, b]); // mov byte [r15], b
    }
    // line (r14)
    a.b.extend(&[0x4C, 0x89, 0xF7]); // mov rdi, r14
    emit_fmt_back(a);
    // " (line " hacia atras
    for b in b" (line ".iter().rev() {
        a.b.extend(&[0x49, 0xFF, 0xCF]); // dec r15
        a.b.extend(&[0x41, 0xC6, 0x07, *b]);
    }
    // texto hacia atras
    for b in text.iter().rev() {
        a.b.extend(&[0x49, 0xFF, 0xCF]); // dec r15
        a.b.extend(&[0x41, 0xC6, 0x07, *b]);
    }
    // write(2, "error: ", 7)
    let err_lbl = a.str_blob(b"error: ".to_vec());
    a.mov_rsi_label(&err_lbl);
    a.b.extend(&[0x48, 0xC7, 0xC2, 0x07, 0x00, 0x00, 0x00]); // edx=7
    a.b.extend(&[0x48, 0xC7, 0xC0, 0x01, 0x00, 0x00, 0x00]); // eax=1
    a.b.extend(&[0x48, 0xC7, 0xC7, 0x02, 0x00, 0x00, 0x00]); // edi=2
    a.syscall();
    // write(2, r15, len)
    a.b.extend(&[0x48, 0x8D, 0x44, 0x24, 0x80]); // lea rax,[rsp+128]
    a.b.extend(&[0x4C, 0x29, 0xF8]); // sub rax, r15 = len
    a.b.extend(&[0x48, 0x89, 0xC2]); // mov rdx, rax
    a.b.extend(&[0x4C, 0x89, 0xFE]); // mov rsi, r15
    a.b.extend(&[0x48, 0xC7, 0xC0, 0x01, 0x00, 0x00, 0x00]); // eax=1
    a.b.extend(&[0x48, 0xC7, 0xC7, 0x02, 0x00, 0x00, 0x00]); // edi=2
    a.syscall();
    // exit(1)
    a.b.extend(&[0x48, 0xC7, 0xC0, 0x3C, 0x00, 0x00, 0x00]);
    a.b.extend(&[0x48, 0xC7, 0xC7, 0x01, 0x00, 0x00, 0x00]);
    a.syscall();
}

fn emit_fail_index(a: &mut Asm) {
    a.mark("fail_index");
    // rdi=idx rsi=n rdx=line -> r12=idx r13=n r14=line (callee saved: no
    // importa, no retorna; pero evitamos chocar con rbx=heap)
    a.b.extend(&[0x49, 0x89, 0xFC]); // mov r12, rdi
    a.b.extend(&[0x49, 0x89, 0xF5]); // mov r13, rsi
    a.b.extend(&[0x49, 0x89, 0xD6]); // mov r14, rdx
    a.b.extend(&[0x48, 0x81, 0xEC, 0x80, 0x00, 0x00, 0x00]); // sub rsp,128
    // r15 = cursor = rsp + 128
    a.b.extend(&[0x4C, 0x8D, 0x7C, 0x24, 0x80]); // lea r15,[rsp+128]

    // --- '\n' y ')' (el mensaje termina en "(line L)")\n" ---
    a.b.extend(&[0x49, 0xFF, 0xCF]); // dec r15
    a.b.extend(&[0x41, 0xC6, 0x07, 0x0A]); // mov byte [r15], '\n'
    a.b.extend(&[0x49, 0xFF, 0xCF]); // dec r15
    a.b.extend(&[0x41, 0xC6, 0x07, 0x29]); // mov byte [r15], ')'

    // --- line (r14) ---
    a.b.extend(&[0x4C, 0x89, 0xF7]); // mov rdi, r14
    emit_fmt_back(a);

    // --- " (line " escrito hacia atras: ' ', 'e','n','i','l','(',' ' ---
    for b in [b' ', b'e', b'n', b'i', b'l', b'(', b' '] {
        a.b.extend(&[0x49, 0xFF, 0xCF]); // dec r15
        a.b.extend(&[0x41, 0xC6, 0x07, b]);
    }

    // --- n (r13) ---
    a.b.extend(&[0x4C, 0x89, 0xEF]); // mov rdi, r13
    emit_fmt_back(a);

    // --- " out of range for list of length " hacia atras ---
    let seg = b" out of range for list of length ";
    for b in seg.iter().rev() {
        a.b.extend(&[0x49, 0xFF, 0xCF]);
        a.b.extend(&[0x41, 0xC6, 0x07, *b]);
    }

    // --- idx (r12) ---
    a.b.extend(&[0x4C, 0x89, 0xE7]); // mov rdi, r12
    emit_fmt_back(a);

    // --- "index " hacia atras ---
    for b in b"index ".iter().rev() {
        a.b.extend(&[0x49, 0xFF, 0xCF]);
        a.b.extend(&[0x41, 0xC6, 0x07, *b]);
    }

    // --- "error: " al inicio: lo escribimos con otro write aparte ---
    // write(2, ".Serror7", 7)
    // write(2, "error: ", 7) primero; luego write(2, r15, len)
    let err_lbl = a.str_blob(b"error: ".to_vec());
    a.mov_rsi_label(&err_lbl);
    a.b.extend(&[0x48, 0xC7, 0xC2, 0x07, 0x00, 0x00, 0x00]); // edx=7
    a.b.extend(&[0x48, 0xC7, 0xC0, 0x01, 0x00, 0x00, 0x00]); // eax=1
    a.b.extend(&[0x48, 0xC7, 0xC7, 0x02, 0x00, 0x00, 0x00]); // edi=2
    a.syscall();
    a.b.extend(&[0x48, 0x8D, 0x44, 0x24, 0x80]); // lea rax,[rsp+128]
    a.b.extend(&[0x4C, 0x29, 0xF8]); // sub rax, r15 = len
    a.b.extend(&[0x48, 0x89, 0xC2]); // mov rdx, rax
    a.b.extend(&[0x4C, 0x89, 0xFE]); // mov rsi, r15
    a.b.extend(&[0x48, 0xC7, 0xC0, 0x01, 0x00, 0x00, 0x00]); // eax=1
    a.b.extend(&[0x48, 0xC7, 0xC7, 0x02, 0x00, 0x00, 0x00]); // edi=2
    a.syscall();
    // exit(1)
    a.b.extend(&[0x48, 0xC7, 0xC0, 0x3C, 0x00, 0x00, 0x00]);
    a.b.extend(&[0x48, 0xC7, 0xC7, 0x01, 0x00, 0x00, 0x00]);
    a.syscall();
}

/// Escribe el entero rdi hacia atras desde el cursor r15 (lo decrementa).
/// Preserva r12-r15; usa rax, rcx, rdx, rsi, r8, r9, r10, r11.
fn emit_fmt_back(a: &mut Asm) {
    a.mov_rax_rdi();
    a.b.extend(&[0x49, 0xC7, 0xC0, 0x01, 0x00, 0x00, 0x00]); // r8 = 1 (pos)
    a.test_rax();
    let pos = a.label();
    a.jcc(9, &pos); // jns
    a.b.extend(&[0x49, 0xC7, 0xC0, 0x00, 0x00, 0x00, 0x00]); // r8 = 0 (neg)
    a.b.extend(&[0x48, 0xF7, 0xD8]); // neg rax
    a.mark(&pos);
    a.b.extend(&[0x49, 0xC7, 0xC1, 0x0A, 0x00, 0x00, 0x00]); // r9 = 10
    let loop_l = a.label();
    a.mark(&loop_l);
    a.b.extend(&[0x48, 0x31, 0xD2]); // xor rdx, rdx
    a.b.extend(&[0x49, 0xF7, 0xF1]); // div r9
    a.b.extend(&[0x48, 0x83, 0xC2, 0x30]); // add rdx, '0'
    a.b.extend(&[0x49, 0xFF, 0xCF]); // dec r15
    a.b.extend(&[0x41, 0x88, 0x17]); // mov [r15], dl
    a.test_rax();
    a.jcc(5, &loop_l); // jne
    let no_sign = a.label();
    a.b.extend(&[0x4D, 0x85, 0xC0]); // test r8, r8
    a.jcc(5, &no_sign); // jne: positivo
    a.b.extend(&[0x49, 0xFF, 0xCF]); // dec r15
    a.b.extend(&[0x41, 0xC6, 0x07, 0x2D]); // mov byte [r15], '-'
    a.mark(&no_sign);
}
