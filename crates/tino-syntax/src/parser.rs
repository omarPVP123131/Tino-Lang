//! AST y parser del RFC 0002 — traducción de Parser en reference/tino_spec.py.

use crate::diag::StaticError;
use crate::lexer::{tokenize, Tok, Token};
use crate::types::Ty;
use std::cell::{Cell, RefCell};

#[derive(Debug, Clone)]
pub enum Lit {
    Int(i64),
    Float(f64),
    Bool(bool),
    Text(String),
    Bytes(Vec<u8>),
    None_,
}

#[derive(Debug, Clone)]
pub struct Arg {
    pub name: String,
    pub v: Node,
    pub line: usize,
    pub col: usize,
    pub len: usize,
}

#[derive(Debug, Clone)]
pub enum Kind {
    Lit(Lit),
    Var(String),
    Bin { op: String, a: Box<Node>, b: Box<Node> },
    Un { a: Box<Node> },
    Neg { a: Box<Node> },
    In { a: Box<Node>, ty: Ty },
    Old(String),
    Index { a: Box<Node>, idx: Box<Node> },
    Field { a: Box<Node>, name: String },
    Ctor { name: String, args: Vec<Arg> },
    List { elems: Vec<Node> },
    Map { pairs: Vec<(Node, Node)> },
    // ---- RFC 0003 ----
    Call { f: Box<Node>, args: Vec<Node> },
    Fnlit { params: Vec<Param>, ret: Option<Ty>, body: Vec<Node> },
    VarDecl { name: String, ty: Ty, init: Box<Node>, len: usize },
    Assign { name: String, path: Vec<TargetStep>, init: Box<Node> },
    ExprStmt { e: Box<Node> },
    Spawn { e: Box<Node> },
    If { cond: Box<Node>, then: Vec<Node>, els: Option<Vec<Node>>,
         is_expr: bool },
    Each { var: String, seq: Box<Node>, body: Vec<Node> },
    While { cond: Box<Node>, body: Vec<Node> },
    Loop { body: Vec<Node> },
    Cases { scrut: Box<Node>, arms: Vec<CaseArm>, other: Option<Vec<Node>> },
    Return { e: Box<Node> },
    Stop,
    Skip,
}

/// Paso de un camino de asignacion (RFC 0004, seccion 2): campo de
/// struct o indice de lista/mapa. `idx` del campo se anota en el chequeo.
#[derive(Debug, Clone)]
pub enum TargetStep {
    Field {
        name: String,
        idx: Cell<i32>,
        line: usize,
        col: usize,
        /// offset en bytes del campo en el struct (check), con
        /// los campos `Real` exactos pareados (payload, tag)
        off: Cell<i32>,
        /// marcado por check: el campo es `Real` exacto (T-0026)
        paired: Cell<bool>,
    },
    Index {
        idx: Box<Node>,
        line: usize,
        col: usize,
        /// marcado por check: el contenedor es un mapa (codegen)
        is_map: std::cell::Cell<bool>,
        /// marcado por check: el elemento es `Real` exacto y la
        /// lista va pareada (payload, tag) (T-0026 fase 1)
        paired: std::cell::Cell<bool>,
    },
}

#[derive(Debug, Clone)]
pub struct Param {
    pub name: String,
    pub ty: Ty,
    pub change: bool,
    pub line: usize,
    pub col: usize,
    pub len: usize,
}

#[derive(Debug, Clone)]
pub struct CaseArm {
    pub pat: Node,
    pub body: Vec<Node>,
}

#[derive(Debug, Clone)]
pub struct Node {
    pub kind: Kind,
    pub line: usize,
    pub col: usize,
    /// tipo que le dio el chequeador (reglas Lit/Var/Sub/…)
    pub ty: RefCell<Option<Ty>>,
    /// tipo inferido original si `ty` fue re-anotado con el tipo
    /// destino (la guarda del contexto Check decide con el inferido)
    pub src_ty: RefCell<Option<Ty>>,
    /// guarda del contexto Check (seccion 6): valor que debe cumplir
    pub guard: RefCell<Option<Ty>>,
    /// 'or' en modo respaldo (sin none) en vez de booleano
    pub or_fallback: Cell<bool>,
    /// para `in`: pertenencia decidida estaticamente (Some) o en runtime (None)
    pub infold: Cell<Option<bool>>,
    /// argumento marcado con 'change' en la llamada (RFC 0003, seccion 4)
    pub change_arg: Cell<bool>,
    /// la firma del callee declara 'change' en este parametro (RFC 0004, 4)
    pub change_sig: Cell<bool>,
    /// variables libres capturadas por un literal (seccion 5)
    pub captures: RefCell<Option<Vec<String>>>,
    /// slot de frame asignado por el pre-paso (decl, uso o ctor)
    pub slot: Cell<i32>,
    /// indice de captura si el uso resuelve al cierre (si no, -1)
    pub cap_idx: Cell<i32>,
    /// origen de cada captura al crear el cierre: (0, slot) | (1, idx)
    pub cap_src: RefCell<Option<Vec<(i8, i32)>>>,
    /// Por captura: si va con tag (variable `Real` o presencia)
    /// y en que registro de origen viaja (0 = slot izquierdo,
    /// 1 = captura del cierre exterior, 2 = `cap_idx` izquierdo).
    pub cap_tag: RefCell<Option<Vec<(i32, i8)>>>,
    /// Tipos de las capturas (alineados con `captures`), anotados
    /// por el checker: copiar agregados y empaquetar tags al
    /// crear el cierre.
    pub cap_ty: RefCell<Option<Vec<Ty>>>,
    /// la llamada es el `push` de biblioteca (no uno del usuario):
    /// permite plegarla en const_eval para mensajes de guarda (T-0023)
    pub lib_push: Cell<bool>,
}

impl Node {
    pub fn new(kind: Kind, line: usize, col: usize) -> Node {
        Node {
            kind,
            line,
            col,
            ty: RefCell::new(None),
            src_ty: RefCell::new(None),
            guard: RefCell::new(None),
            or_fallback: Cell::new(false),
            infold: Cell::new(None),
            change_arg: Cell::new(false),
            change_sig: Cell::new(false),
            captures: RefCell::new(None),
            slot: Cell::new(-1),
            cap_idx: Cell::new(-1),
            cap_src: RefCell::new(None),
            cap_tag: RefCell::new(None),
            cap_ty: RefCell::new(None),
            lib_push: Cell::new(false),
        }
    }
    pub fn ty(&self) -> Ty {
        self.ty.borrow().clone().unwrap_or(Ty::Any)
    }
    /// Tipo inferido original (si el nodo fue re-anotado con el
    /// tipo destino) o el tipo vigente.
    pub fn src_ty_or_ty(&self) -> Ty {
        self.src_ty.borrow().clone().unwrap_or_else(|| self.ty())
    }
}

#[derive(Debug, Clone)]
pub enum Item {
    Use { path: String, line: usize, col: usize },
    Decl { name: String, ty: Ty, line: usize, col: usize },
    Expr(Node),
    Fundef { name: String, params: Vec<Param>, ret: Option<Ty>,
             body: Vec<Node>, line: usize, col: usize, len: usize,
             requires: Vec<Node>, ensures: Vec<Node> },
    ExternDecl { path: String, sigs: Vec<ExternSig>,
                 line: usize, col: usize },
}

/// Firma importada de una declaracion `extern` (RFC 0009).
#[derive(Clone, Debug)]
pub struct ExternSig {
    pub name: String,
    pub params: Vec<Param>,
    pub ret: Option<Ty>,
    pub line: usize,
    pub col: usize,
}

fn show_tok(t: &Token) -> String {
    match &t.t {
        Tok::Eof => "end of input".to_string(),
        Tok::Nl => "end of line".to_string(),
        Tok::Int(v) => v.to_string(),
        Tok::Float(v) => v.to_string(),
        Tok::Text(s) => format!("\"{s}\""),
        Tok::Bytes(_) => "bytes literal".to_string(),
        Tok::Id(s) | Tok::Op(s) => format!("'{s}'"),
        Tok::Indent => "indentation".to_string(),
        Tok::Dedent => "end of block".to_string(),
    }
}

fn tok_len(t: &Token) -> usize {
    match &t.t {
        Tok::Int(v) => v.to_string().len(),
        Tok::Float(v) => v.to_string().len(),
        Tok::Text(s) => s.len() + 2,
        Tok::Bytes(b) => b.len() + 3,
        Tok::Id(s) | Tok::Op(s) => s.len(),
        Tok::Eof | Tok::Nl | Tok::Indent | Tok::Dedent => 1,
    }
}

pub struct Parser<'a> {
    toks: &'a [Token],
    pos: usize,
    // dentro de una clausula de contrato (RFC 0005): habilita old(p)
    in_contract: bool,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn nest_err(&self, msg: &str) -> StaticError {
        let t = self.peek(0);
        StaticError {
            file: None,
            msg: msg.to_string(),
            line: t.line,
            col: t.col,
            length: 1,
            note: None,
            help: None,
        }
    }

    pub fn new(toks: &'a [Token]) -> Parser<'a> {
        Parser { toks, pos: 0, in_contract: false, depth: 0 }
    }

    fn peek(&self, off: usize) -> &Token {
        let i = (self.pos + off).min(self.toks.len() - 1);
        &self.toks[i]
    }

    fn next(&mut self) -> Token {
        let t = self.toks[self.pos].clone();
        if !matches!(t.t, Tok::Eof) {
            self.pos += 1;
        }
        t
    }

    fn expect_op(&mut self, op: &str) -> Result<Token, StaticError> {
        let t = self.next();
        if !t.is_op(op) {
            return Err(StaticError {
                file: None,
                msg: format!("expected '{op}', found {}", show_tok(&t)),
                line: t.line,
                col: t.col,
                length: tok_len(&t),
                note: None,
                help: None,
            });
        }
        Ok(t)
    }

    fn skip_nls(&mut self) {
        while matches!(self.peek(0).t, Tok::Nl) {
            self.pos += 1;
        }
    }

    pub fn parse_program(&mut self) -> Result<Vec<Item>, StaticError> {
        let mut items = Vec::new();
        self.skip_nls();
        while !matches!(self.peek(0).t, Tok::Eof | Tok::Dedent) {
            let t = self.peek(0).clone();
            if matches!(t.t, Tok::Indent) {
                return Err(self.err_here("unexpected indentation", &t));
            }
            if matches!(t.t, Tok::Dedent) {
                return Err(self.err_here("unexpected dedent", &t));
            }
            // use "ruta": modulo (RFC 0008); solo al nivel superior
            if matches!(&t.t, Tok::Id(ref w) if w == "use")
                && matches!(&self.peek(1).t, Tok::Text(_))
            {
                self.next(); // 'use'
                let pt = self.next();
                let path = match &pt.t {
                    Tok::Text(s) => s.clone(),
                    _ => String::new(),
                };
                items.push(Item::Use {
                    path,
                    line: t.line,
                    col: t.col,
                });
                self.expect_end()?;
            // extern "ruta": declaracion FFI (RFC 0009); solo arriba
            } else if matches!(&t.t, Tok::Id(ref w) if w == "extern")
                && matches!(&self.peek(1).t, Tok::Text(_))
            {
                items.push(self.parse_extern_decl()?);
            // fundef: nombre ( ... ) [: tipo] nl indent
            } else if matches!(&t.t, Tok::Id(_)) && self.peek(1).is_op("(")
                && self.fundef_ahead()
            {
                items.push(self.parse_fundef()?);
            } else if matches!(&t.t, Tok::Id(ref w) if w == "return")
                && !(self.peek(1).is_op("=") || self.peek(1).is_op(":"))
            {
                return Err(self.err_here("'return' outside of a function", &t));
            } else if matches!(&t.t, Tok::Id(ref w) if w == "stop" || w == "skip")
                && !(self.peek(1).is_op("=") || self.peek(1).is_op(":"))
            {
                return Err(self.err_here(
                    &format!("'{t_id}' outside of a loop", t_id = match &t.t {
                        Tok::Id(w) => w.as_str(),
                        _ => "",
                    }),
                    &t,
                ));
            } else if matches!(&t.t, Tok::Id(_)) && self.peek(1).is_op(":") {
                let name = match &t.t { Tok::Id(w) => w.clone(), _ => String::new() };
                return Err(StaticError {
                    file: None,
                    msg: "variable declaration outside of a function".to_string(),
                    line: t.line,
                    col: t.col,
                    length: name.len(),
                    note: None,
                    help: Some(
                        "declare it inside 'main' or another function"
                            .to_string(),
                    ),
                });
            } else if matches!(&t.t, Tok::Id(_)) && self.peek(1).is_op("=") {
                let name_tok = self.next();
                self.next(); // '='
                let name = match &name_tok.t { Tok::Id(w) => w.clone(), _ => String::new() };
                if crate::diag::is_reserved(&name) {
                    return Err(StaticError {
                        file: None,
                        msg: format!("'{name}' is a reserved name"),
                        line: name_tok.line,
                        col: name_tok.col,
                        length: name.len(),
                        note: Some(
                            "prelude names cannot be redefined \
                             (RFC 0002, section 1)"
                                .to_string(),
                        ),
                        help: Some("choose another name".to_string()),
                    });
                }
                if !self.type_ahead() {
                    return Err(StaticError {
                        file: None,
                        msg: "variable declaration outside of a function"
                            .to_string(),
                        line: name_tok.line,
                        col: name_tok.col,
                        length: name.len(),
                        note: None,
                        help: Some(
                            "declare it inside 'main' or another function"
                                .to_string(),
                        ),
                    });
                }
                let ty = self.parse_type()?;
                items.push(Item::Decl {
                    name,
                    ty,
                    line: name_tok.line,
                    col: name_tok.col,
                });
                self.expect_end()?;
            } else {
                let e = self.parse_expr()?;
                items.push(Item::Expr(e));
                self.expect_end()?;
            }
            self.skip_nls();
        }
        Ok(items)
    }

    /// Como err_here pero subrayado de 1 caracter (los errores
    /// "expected end of line after ..." del espec fijan largo 1).
    fn err_here1(&self, msg: &str, t: &Token) -> StaticError {
        StaticError {
            file: None,
            msg: msg.to_string(),
            line: t.line,
            col: t.col,
            length: 1,
            note: None,
            help: None,
        }
    }

    fn err_here(&self, msg: &str, t: &Token) -> StaticError {
        StaticError {
            file: None,
            msg: msg.to_string(),
            line: t.line,
            col: t.col,
            length: tok_len(t),
            note: None,
            help: None,
        }
    }

    /// True si lo que sigue a '=' puede empezar un tipo (0002).
    fn type_ahead(&self) -> bool {
        let t = self.peek(0);
        match &t.t {
            Tok::Id(_) => true,
            Tok::Op(s) => s == "[" || s == "(",
            Tok::Int(_) => self.peek(1).is_op(".."),
            _ => false,
        }
    }

    /// La posicion esta en 'id' y peek(1) es '(': ¿sigue la forma de
    /// fundef con bloque sangrado? (RFC 0003, seccion 2).
    fn fundef_ahead(&self) -> bool {
        let mut p = self.pos + 2;
        let mut depth = 1i32;
        loop {
            if p >= self.toks.len() {
                return false;
            }
            let t = &self.toks[p];
            match &t.t {
                Tok::Eof => return false,
                Tok::Op(s) if s == "(" => depth += 1,
                Tok::Op(s) if s == ")" => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
            p += 1;
        }
        p += 1;
        if p < self.toks.len() && self.toks[p].is_op(":") {
            while p < self.toks.len() && !matches!(self.toks[p].t, Tok::Nl) {
                p += 1;
            }
        }
        if p >= self.toks.len() || !matches!(self.toks[p].t, Tok::Nl) {
            return false;
        }
        p += 1;
        p < self.toks.len() && matches!(self.toks[p].t, Tok::Indent)
    }

    fn expect_end(&mut self) -> Result<(), StaticError> {
        let t = self.next();
        if matches!(t.t, Tok::Nl | Tok::Eof) {
            return Ok(());
        }
        Err(StaticError {
            file: None,
            msg: format!("expected end of line, found {}", show_tok(&t)),
            line: t.line,
            col: t.col,
            length: tok_len(&t),
            note: None,
            help: None,
        })
    }

    // ------------------------------------------- funciones y bloques (0003)

    fn reserved_err(&self, t: &Token) -> StaticError {
        let name = match &t.t { Tok::Id(w) => w.clone(), _ => String::new() };
        StaticError {
            file: None,
            msg: format!("'{name}' is a reserved name"),
            line: t.line,
            col: t.col,
            length: name.len(),
            note: Some(
                "prelude names cannot be redefined (RFC 0002, section 1)"
                    .to_string(),
            ),
            help: Some("choose another name".to_string()),
        }
    }

    fn parse_fundef(&mut self) -> Result<Item, StaticError> {
        let name_tok = self.next();
        let name = match &name_tok.t {
            Tok::Id(w) => w.clone(),
            _ => String::new(),
        };
        if crate::diag::is_reserved(&name) {
            return Err(self.reserved_err(&name_tok));
        }
        self.expect_op("(")?;
        let params = self.parse_params()?;
        let mut ret = None;
        if self.peek(0).is_op(":") {
            self.next();
            ret = Some(self.parse_type()?);
        }
        let t = self.next();
        if !matches!(t.t, Tok::Nl) {
            return Err(self.err_here1(
                "expected end of line after function header", &t));
        }
        let ind = self.next();
        if !matches!(ind.t, Tok::Indent) {
            return Err(self.err_here1(
                "expected an indented block after function header", &ind));
        }
        // RFC 0005: clausulas requires/ensures pegadas a la cabecera
        let mut reqs: Vec<Node> = Vec::new();
        let mut enss: Vec<Node> = Vec::new();
        while matches!(&self.peek(0).t, Tok::Id(w) if w == "requires" || w == "ensures")
        {
            let kw = self.next();
            let kwname = match &kw.t { Tok::Id(w) => w.clone(), _ => String::new() };
            self.in_contract = true;
            let cexpr = self.parse_expr();
            self.in_contract = false;
            let cexpr = cexpr?;
            if kwname == "requires" {
                reqs.push(cexpr);
            } else {
                enss.push(cexpr);
            }
            let nt = self.next();
            if !matches!(nt.t, Tok::Nl) {
                return Err(self.err_here1(
                    &format!("expected end of line after '{kwname}'"), &nt));
            }
        }
        let body = self.parse_block()?;
        let len = name.chars().count();
        Ok(Item::Fundef {
            name,
            params,
            ret,
            body,
            line: name_tok.line,
            col: name_tok.col,
            len,
            requires: reqs,
            ensures: enss,
        })
    }

    fn parse_extern_decl(&mut self) -> Result<Item, StaticError> {
        let kw = self.next(); // 'extern'
        let pt = self.next(); // ruta (Text), garantizada por el despacho
        let path = match &pt.t {
            Tok::Text(s) => s.clone(),
            _ => String::new(),
        };
        let t = self.next();
        if !matches!(t.t, Tok::Nl) {
            return Err(self.err_here1(
                "expected end of line after 'extern' declaration", &t));
        }
        let ind = self.next();
        if !matches!(ind.t, Tok::Indent) {
            return Err(self.err_here1(
                "expected an indented block after 'extern' declaration",
                &ind));
        }
        let mut sigs = Vec::new();
        loop {
            self.skip_nls();
            if matches!(self.peek(0).t, Tok::Dedent | Tok::Eof) {
                break;
            }
            let ntok = self.next();
            let name = match &ntok.t {
                Tok::Id(w) => w.clone(),
                _ => {
                    return Err(self.err_here1(
                        "expected function name in 'extern' declaration",
                        &ntok));
                }
            };
            if crate::diag::is_reserved(&name) {
                return Err(self.reserved_err(&ntok));
            }
            self.expect_op("(")?;
            let params = self.parse_params()?;
            let mut ret = None;
            if self.peek(0).is_op(":") {
                self.next();
                ret = Some(self.parse_type()?);
            }
            sigs.push(ExternSig {
                name,
                params,
                ret,
                line: ntok.line,
                col: ntok.col,
            });
            let nt = self.next();
            if !matches!(nt.t, Tok::Nl) {
                return Err(self.err_here1(
                    "expected end of line after 'extern' signature", &nt));
            }
        }
        if matches!(self.peek(0).t, Tok::Dedent) {
            self.next();
        }
        Ok(Item::ExternDecl {
            path,
            sigs,
            line: kw.line,
            col: kw.col,
        })
    }

    fn parse_params(&mut self) -> Result<Vec<Param>, StaticError> {
        let mut params = Vec::new();
        if self.peek(0).is_op(")") {
            self.next();
            return Ok(params);
        }
        loop {
            let mut change = false;
            if self.peek(0).is_id("change") {
                self.next();
                change = true;
            }
            let nt = self.next();
            let pname = match &nt.t {
                Tok::Id(w) => w.clone(),
                _ => {
                    return Err(self.err_here("expected parameter name", &nt));
                }
            };
            if crate::diag::is_reserved(&pname) {
                return Err(self.reserved_err(&nt));
            }
            self.expect_op(":")?;
            let ty = self.parse_type()?;
            params.push(Param {
                name: pname,
                ty,
                change,
                line: nt.line,
                col: nt.col,
                len: match &nt.t { Tok::Id(w) => w.chars().count(), _ => 1 },
            });
            if self.peek(0).is_op(",") {
                self.next();
                continue;
            }
            break;
        }
        self.expect_op(")")?;
        Ok(params)
    }

    fn parse_block(&mut self) -> Result<Vec<Node>, StaticError> {
        let mut stmts: Vec<Node> = Vec::new();
        loop {
            self.skip_nls();
            if matches!(self.peek(0).t, Tok::Dedent | Tok::Eof) {
                break;
            }
            let st = self.parse_stmt()?;
            // fin de sentencia: nl propio, dedent de cierre, o — si la
            // sentencia era multiliena — el nl que ya consumio su
            // estructura anidada
            let nt = self.peek(0).clone();
            if matches!(nt.t, Tok::Nl) {
                self.next();
            } else if matches!(nt.t, Tok::Dedent | Tok::Eof) {
                // el bloque termina
            } else if nt.line > st.line {
                // la nl la consumio una estructura anidada
            } else {
                return Err(StaticError {
                    file: None,
                    msg: format!(
                        "expected end of line, found {}", show_tok(&nt)),
                    line: nt.line,
                    col: nt.col,
                    length: tok_len(&nt),
                    note: None,
                    help: None,
                });
            }
            stmts.push(st);
        }
        if matches!(self.peek(0).t, Tok::Dedent) {
            self.next();
        }
        if stmts.is_empty() {
            let t = self.peek(0).clone();
            return Err(self.err_here(
                "expected at least one statement in the block", &t));
        }
        Ok(stmts)
    }

    fn expect_body(&mut self, header: &str) -> Result<Vec<Node>, StaticError> {
        let t = self.next();
        if !matches!(t.t, Tok::Nl) {
            return Err(self.err_here1(
                &format!("expected end of line after '{header}'"), &t));
        }
        let ind = self.next();
        if !matches!(ind.t, Tok::Indent) {
            return Err(self.err_here1(
                &format!("expected an indented block after '{header}'"),
                &ind));
        }
        self.parse_block()
    }

    fn parse_stmt(&mut self) -> Result<Node, StaticError> {
        let t = self.peek(0).clone();
        if matches!(&t.t, Tok::Id(w) if w == "use")
            && matches!(&self.peek(1).t, Tok::Text(_))
        {
            return Err(StaticError {
                file: None,
                msg: "'use' only at top level".to_string(),
                line: t.line,
                col: t.col,
                length: 3,
                note: None,
                help: None,
            });
        }
        if matches!(&t.t, Tok::Id(w) if w == "extern")
            && matches!(&self.peek(1).t, Tok::Text(_))
        {
            return Err(StaticError {
                file: None,
                msg: "'extern' only at top level".to_string(),
                line: t.line,
                col: t.col,
                length: 6,
                note: None,
                help: Some(
                    "move the 'extern' to the top of the file".to_string(),
                ),
            });
        }
        if let Tok::Id(w) = &t.t {
            let w = w.clone();
            match w.as_str() {
                "if" => return self.parse_if(false),
                "each" => return self.parse_each(),
                "while" => return self.parse_while(),
                "loop" => {
                    self.next();
                    let body = self.expect_body("loop")?;
                    return Ok(Node::new(Kind::Loop { body }, t.line, t.col));
                }
                "stop" => {
                    self.next();
                    return Ok(Node::new(Kind::Stop, t.line, t.col));
                }
                "skip" => {
                    self.next();
                    return Ok(Node::new(Kind::Skip, t.line, t.col));
                }
                "return" => {
                    self.next();
                    let e = if matches!(self.peek(0).t, Tok::Nl | Tok::Dedent
                                                       | Tok::Eof)
                    {
                        Node::new(Kind::Lit(Lit::None_), t.line, t.col)
                    } else {
                        self.parse_expr()?
                    };
                    return Ok(Node::new(Kind::Return { e: Box::new(e) },
                                        t.line, t.col));
                }
                "cases" => return self.parse_cases(),
                "spawn" => {
                    let is_id = matches!(self.peek(1).t, Tok::Id(_));
                    let is_paren = self.peek(1).is_op("(");
                    if is_id || is_paren {
                        let save = self.pos;
                        self.next();
                        if is_id {
                            let e = self.parse_expr()?;
                            return Ok(Node::new(
                                Kind::Spawn { e: Box::new(e) },
                                t.line, t.col));
                        }
                        if let Ok(e) = self.parse_expr() {
                            let commit = matches!(e.kind, Kind::Fnlit { .. })
                                || matches!(&e.kind,
                                    Kind::Call { f, .. }
                                        if matches!(f.kind, Kind::Fnlit { .. }));
                            if commit {
                                return Ok(Node::new(
                                    Kind::Spawn { e: Box::new(e) },
                                    t.line, t.col));
                            }
                        }
                        self.pos = save;
                    }
                }
                "requires" | "ensures" => {
                    return Err(StaticError {
                        file: None,
                        msg: format!(
                            "'{w}' must come right after a function header"),
                        line: t.line,
                        col: t.col,
                        length: w.len(),
                        note: None,
                        help: Some(
                            "contracts cannot appear in a body, and \
                             anonymous functions cannot have contracts"
                                .to_string()),
                    });
                }
                _ => {}
            }
            // declaracion anotada: nombre : tipo = expr
            if self.peek(1).is_op(":") {
                let name_tok = self.next();
                self.next(); // ':'
                let name = match &name_tok.t {
                    Tok::Id(w) => w.clone(),
                    _ => String::new(),
                };
                if crate::diag::is_reserved(&name) {
                    return Err(self.reserved_err(&name_tok));
                }
                let ty = self.parse_type()?;
                self.expect_op("=")?;
                let init = self.parse_expr()?;
                return Ok(Node::new(
                    Kind::VarDecl {
                        name,
                        ty,
                        init: Box::new(init),
                        len: match &name_tok.t {
                            Tok::Id(w) => w.chars().count(),
                            _ => 1,
                        },
                    },
                    name_tok.line,
                    name_tok.col,
                ));
            }
            // declaracion inferida o asignacion con camino:
            //   nombre = expr
            //   nombre ('.' nombre | '[' expr ']')* '=' expr
            // sin '=' tras el camino se retrocede y la linea se parsea
            // como expresion (los caminos de solo lectura).
            if self.peek(1).is_op("=")
                || self.peek(1).is_op(".")
                || self.peek(1).is_op("[")
            {
                let save = self.pos;
                let name_tok = self.next();
                let name = match &name_tok.t {
                    Tok::Id(w) => w.clone(),
                    _ => String::new(),
                };
                let mut path: Vec<TargetStep> = Vec::new();
                let mut walked = true;
                loop {
                    if self.peek(0).is_op(".") {
                        self.next();
                        let ft = self.next();
                        match &ft.t {
                            Tok::Id(w) => path.push(TargetStep::Field {
                                name: w.clone(),
                                idx: Cell::new(-1),
                                line: ft.line,
                                col: ft.col,
                                off: Cell::new(0),
                                paired: Cell::new(false),
                            }),
                            _ => {
                                walked = false;
                                break;
                            }
                        }
                    } else if self.peek(0).is_op("[") {
                        let bt = self.next();
                        let idx = match self.parse_expr() {
                            Ok(e) => e,
                            Err(_) => {
                                walked = false;
                                break;
                            }
                        };
                        if self.expect_op("]").is_err() {
                            walked = false;
                            break;
                        }
                        path.push(TargetStep::Index {
                            idx: Box::new(idx),
                            line: bt.line,
                            col: bt.col,
                            is_map: std::cell::Cell::new(false),
                            paired: std::cell::Cell::new(false),
                        });
                    } else {
                        break;
                    }
                }
                if walked && self.peek(0).is_op("=") {
                    self.next(); // '='
                    if path.is_empty() && crate::diag::is_reserved(&name) {
                        return Err(self.reserved_err(&name_tok));
                    }
                    let init = self.parse_expr()?;
                    return Ok(Node::new(
                        Kind::Assign {
                            name,
                            path,
                            init: Box::new(init),
                        },
                        name_tok.line,
                        name_tok.col,
                    ));
                }
                self.pos = save; // no es asignacion: se reanuda como expr
            }
            // funcion anidada: error estatico
            if self.peek(1).is_op("(") && self.fundef_ahead() {
                return Err(StaticError {
                    file: None,
                    msg: "nested function declarations are not allowed"
                        .to_string(),
                    line: t.line,
                    col: t.col,
                    length: w.chars().count(),
                    note: None,
                    help: Some("move the function to the top level".to_string()),
                });
            }
        }
        let e = self.parse_expr()?;
        if self.peek(0).is_op("=") {
            let eq = self.next();
            let width = if eq.line == e.line && eq.col >= e.col {
                eq.col - e.col + 1
            } else {
                1
            };
            return Err(StaticError {
                file: None,
                msg: "invalid assignment target".to_string(),
                line: e.line,
                col: e.col,
                length: width,
                note: None,
                help: Some(
                    "assign to a variable, a field like 'p.x', or an index \
                     like 'xs[i]'"
                        .to_string(),
                ),
            });
        }
        Ok(Node::new(
            Kind::ExprStmt { e: Box::new(e) }, t.line, t.col))
    }

    fn parse_if(&mut self, is_expr: bool) -> Result<Node, StaticError> {
        let if_tok = self.next(); // 'if'
        let cond = self.parse_expr()?;
        let t = self.next();
        if !matches!(t.t, Tok::Nl) {
            return Err(self.err_here1("expected end of line after 'if'", &t));
        }
        let ind = self.next();
        if !matches!(ind.t, Tok::Indent) {
            return Err(self.err_here1(
                "expected an indented block under 'if'", &ind));
        }
        let then = self.parse_block()?;
        let mut els = None;
        if self.peek(0).is_id("else") {
            self.next();
            let t2 = self.next();
            if !matches!(t2.t, Tok::Nl) {
                return Err(self.err_here1(
                    "expected end of line after 'else'", &t2));
            }
            let ind2 = self.next();
            if !matches!(ind2.t, Tok::Indent) {
                return Err(self.err_here1(
                    "expected an indented block under 'else'", &ind2));
            }
            els = Some(self.parse_block()?);
        } else if is_expr {
            return Err(StaticError {
                file: None,
                msg: "an 'if' used as a value needs an 'else' branch"
                    .to_string(),
                line: if_tok.line,
                col: if_tok.col,
                length: 2,
                note: None,
                help: Some(
                    "add an 'else' branch with the other value".to_string(),
                ),
            });
        }
        Ok(Node::new(
            Kind::If {
                cond: Box::new(cond),
                then,
                els,
                is_expr,
            },
            if_tok.line,
            if_tok.col,
        ))
    }

    fn parse_each(&mut self) -> Result<Node, StaticError> {
        let t = self.next(); // 'each'
        let v = self.next();
        let var = match &v.t {
            Tok::Id(w) => w.clone(),
            _ => {
                return Err(self.err_here(
                    "expected a loop variable after 'each'", &v));
            }
        };
        if crate::diag::is_reserved(&var) {
            return Err(self.reserved_err(&v));
        }
        let it = self.next();
        if !matches!(&it.t, Tok::Id(w) if w == "in") {
            return Err(self.err_here(
                "expected 'in' after the loop variable", &it));
        }
        let seq = self.parse_expr()?;
        let body = self.expect_body("each")?;
        Ok(Node::new(
            Kind::Each { var, seq: Box::new(seq), body },
            t.line,
            t.col,
        ))
    }

    fn parse_while(&mut self) -> Result<Node, StaticError> {
        let t = self.next(); // 'while'
        let cond = self.parse_expr()?;
        let body = self.expect_body("while")?;
        Ok(Node::new(
            Kind::While { cond: Box::new(cond), body },
            t.line,
            t.col,
        ))
    }

    fn parse_cases(&mut self) -> Result<Node, StaticError> {
        let t = self.next(); // 'cases'
        let scrut = self.parse_expr()?;
        let body_t = self.next();
        if !matches!(body_t.t, Tok::Nl) {
            return Err(self.err_here1(
                "expected end of line after 'cases'", &body_t));
        }
        let ind = self.next();
        if !matches!(ind.t, Tok::Indent) {
            return Err(self.err_here1(
                "expected an indented block under 'cases'", &ind));
        }
        let mut arms: Vec<CaseArm> = Vec::new();
        let mut other: Option<Vec<Node>> = None;
        loop {
            self.skip_nls();
            if matches!(self.peek(0).t, Tok::Dedent | Tok::Eof) {
                break;
            }
            if self.peek(0).is_id("other") {
                self.next();
                let t_o = self.next();
                if !matches!(t_o.t, Tok::Nl) {
                    return Err(self.err_here1(
                        "expected end of line after 'other'", &t_o));
                }
                let ind_o = self.next();
                if !matches!(ind_o.t, Tok::Indent) {
                    return Err(self.err_here1(
                        "expected an indented block under 'other'", &ind_o));
                }
                other = Some(self.parse_block()?);
                self.skip_nls();
                break;
            }
            let pat = self.parse_expr()?;
            self.expect_end()?;
            let pind = self.next();
            if !matches!(pind.t, Tok::Indent) {
                return Err(self.err_here1(
                    "expected an indented block under the case", &pind));
            }
            let ablock = self.parse_block()?;
            arms.push(CaseArm { pat, body: ablock });
        }
        if matches!(self.peek(0).t, Tok::Dedent) {
            self.next();
        }
        if arms.is_empty() && other.is_none() {
            return Err(self.err_here("expected at least one case", &t));
        }
        Ok(Node::new(
            Kind::Cases {
                scrut: Box::new(scrut),
                arms,
                other,
            },
            t.line,
            t.col,
        ))
    }

    // ------------------------------------------------------------ tipos

    pub fn parse_type(&mut self) -> Result<Ty, StaticError> {
        self.depth += 1;
        if self.depth > 1000 {
            return Err(self.nest_err("type too deeply nested"));
        }
        let r = self.parse_type_inner();
        self.depth -= 1;
        r
    }

    fn parse_type_inner(&mut self) -> Result<Ty, StaticError> {
        let mut t = self.parse_type_inter()?;
        while self.peek(0).is_op("|") {
            self.next();
            let r = self.parse_type_inter()?;
            t = Ty::union(t, r);
        }
        Ok(t)
    }

    fn parse_type_inter(&mut self) -> Result<Ty, StaticError> {
        let mut t = self.parse_type_primary()?;
        while self.peek(0).is_op("&") {
            self.next();
            let r = self.parse_type_primary()?;
            t = Ty::Inter(Box::new(t), Box::new(r));
        }
        Ok(t)
    }

    fn parse_type_primary(&mut self) -> Result<Ty, StaticError> {
        let t = self.next();
        match &t.t {
            Tok::Op(s) if s == "(" => {
                // estructura, grupo o funcion
                let struct_like = matches!(&self.peek(0).t, Tok::Id(_))
                    && self.peek(1).is_op(":");
                if struct_like {
                    let mut fields = Vec::new();
                    loop {
                        let f = self.next();
                        let name = match &f.t {
                            Tok::Id(n) => n.clone(),
                            _ => {
                                return Err(StaticError {
                                    file: None,
                                    msg: "expected field name".to_string(),
                                    line: f.line,
                                    col: f.col,
                                    length: 1,
                                    note: None,
                                    help: None,
                                });
                            }
                        };
                        self.expect_op(":")?;
                        let fty = self.parse_type()?;
                        fields.push((name, fty));
                        if self.peek(0).is_op(",") {
                            self.next();
                            continue;
                        }
                        break;
                    }
                    self.expect_op(")")?;
                    return Ok(Ty::Struct(fields));
                }
                let mut args = Vec::new();
                if !(self.peek(0).is_op(")")) {
                    args.push(self.parse_type()?);
                    while self.peek(0).is_op(",") {
                        self.next();
                        args.push(self.parse_type()?);
                    }
                }
                self.expect_op(")")?;
                if self.peek(0).is_op(":") {
                    self.next();
                    let ret = self.parse_type()?;
                    return Ok(Ty::Func(args, Box::new(ret)));
                }
                if args.len() != 1 {
                    return Err(StaticError {
                        file: None,
                        msg: "grouped type needs exactly one type".to_string(),
                        line: t.line,
                        col: t.col,
                        length: 1,
                        note: None,
                        help: None,
                    });
                }
                Ok(args.pop().unwrap())
            }
            Tok::Op(s) if s == "[" => {
                let first = self.parse_type()?;
                if self.peek(0).is_op(":") {
                    self.next();
                    let val = self.parse_type()?;
                    self.expect_op("]")?;
                    return Ok(Ty::Map(Box::new(first), Box::new(val), t.line, t.col));
                }
                self.expect_op("]")?;
                Ok(Ty::List(Box::new(first), t.line, t.col))
            }
            Tok::Int(v) => {
                if *v == i64::MIN {
                    return Err(StaticError {
                                file: None,
                                msg: "integer literal out of range"
                                    .to_string(),
                                line: t.line,
                                col: t.col,
                                length: 19,
                                note: None,
                                help: Some(
                                    "Int literals range from \
                                     -9223372036854775808 to \
                                     9223372036854775807"
                                        .to_string()),
                            });
                }
                if self.peek(0).is_op("..") {
                    self.next();
                    let hi_tok = self.next();
                    let hi = match hi_tok.t {
                        Tok::Int(h) if h == i64::MIN => {
                            return Err(StaticError {
                                file: None,
                                msg: "integer literal out of range"
                                    .to_string(),
                                line: hi_tok.line,
                                col: hi_tok.col,
                                length: 19,
                                note: None,
                                help: Some(
                                    "Int literals range from \
                                     -9223372036854775808 to \
                                     9223372036854775807"
                                        .to_string()),
                            });
                        }
                        Tok::Int(h) => h,
                        _ => {
                            return Err(StaticError {
                                file: None,
                                msg: "range end must be an integer".to_string(),
                                line: hi_tok.line,
                                col: hi_tok.col,
                                length: 1,
                                note: None,
                                help: None,
                            });
                        }
                    };
                    let mut closed = true;
                    if self.peek(0).is_op("<") {
                        self.next();
                        closed = false;
                    }
                    return Ok(Ty::Range { lo: *v, hi, closed });
                }
                Err(StaticError {
                    file: None,
                    msg: "integer literal is not a type".to_string(),
                    line: t.line,
                    col: t.col,
                    length: 1,
                    note: None,
                    help: Some("use a..b for a range of integers".to_string()),
                })
            }
            Tok::Id(name) => {
                match name.as_str() {
                    "Int" | "Real" | "Bool" | "Text" | "Bytes" => {
                        return Ok(Ty::Base(name.clone()));
                    }
                    "Never" => return Ok(Ty::Never),
                    "Any" => return Ok(Ty::Any),
                    "none" => return Ok(Ty::None_),
                    _ => {}
                }
                if matches!(name.as_str(), "Chan" | "Shared" | "Permit")
                    && self.peek(0).is_op("(")
                {
                    self.next();
                    let inner = self.parse_type()?;
                    self.expect_op(")")?;
                    return Ok(match name.as_str() {
                        "Chan" => Ty::Chan(Box::new(inner), t.line, t.col),
                        "Shared" => Ty::Shared(Box::new(inner), t.line, t.col),
                        _ => Ty::Permit(Box::new(inner), t.line, t.col),
                    });
                }
                if self.peek(0).is_op(":") {
                    self.next();
                    let base = self.parse_type()?;
                    let w = self.next();
                    if !w.is_id("where") {
                        return Err(StaticError {
                            file: None,
                            msg: "expected 'where'".to_string(),
                            line: w.line,
                            col: w.col,
                            length: 1,
                            note: None,
                            help: None,
                        });
                    }
                    let pred = self.parse_expr()?;
                    return Ok(Ty::Where {
                        var: name.clone(),
                        base: Box::new(base),
                        pred: std::rc::Rc::new(pred),
                    });
                }
                Ok(Ty::Name(name.clone(), t.line, t.col))
            }
            _ => Err(StaticError {
                file: None,
                msg: format!("expected a type, found {}", show_tok(&t)),
                line: t.line,
                col: t.col,
                length: tok_len(&t),
                note: None,
                help: None,
            }),
        }
    }

    // -------------------------------------------------------- expresiones

    pub fn parse_expr(&mut self) -> Result<Node, StaticError> {
        self.depth += 1;
        if self.depth > 1000 {
            return Err(self.nest_err("expression too deeply nested"));
        }
        let r = self.parse_or();
        self.depth -= 1;
        r
    }

    fn parse_or(&mut self) -> Result<Node, StaticError> {
        let mut left = self.parse_and()?;
        while self.peek(0).is_id("or") {
            let op = self.next();
            let right = self.parse_and()?;
            left = Node::new(
                Kind::Bin { op: "or".into(), a: Box::new(left), b: Box::new(right) },
                op.line,
                op.col,
            );
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<Node, StaticError> {
        let mut left = self.parse_not()?;
        while self.peek(0).is_id("and") {
            let op = self.next();
            let right = self.parse_not()?;
            left = Node::new(
                Kind::Bin { op: "and".into(), a: Box::new(left), b: Box::new(right) },
                op.line,
                op.col,
            );
        }
        Ok(left)
    }

    fn parse_not(&mut self) -> Result<Node, StaticError> {
        self.depth += 1;
        if self.depth > 1000 {
            return Err(self.nest_err("expression too deeply nested"));
        }
        let r = self.parse_not_inner();
        self.depth -= 1;
        r
    }

    fn parse_not_inner(&mut self) -> Result<Node, StaticError> {
        if self.peek(0).is_id("not") {
            let op = self.next();
            let e = self.parse_not()?;
            return Ok(Node::new(Kind::Un { a: Box::new(e) }, op.line, op.col));
        }
        self.parse_cmp()
    }

    fn parse_cmp(&mut self) -> Result<Node, StaticError> {
        let left = self.parse_add()?;
        let t = self.peek(0).clone();
        if let Tok::Op(s) = &t.t {
            if matches!(s.as_str(), "==" | "<>" | "<" | "<=" | ">" | ">=") {
                let op = self.next();
                let right = self.parse_add()?;
                return Ok(Node::new(
                    Kind::Bin { op: s.clone(), a: Box::new(left), b: Box::new(right) },
                    op.line,
                    op.col,
                ));
            }
        }
        if t.is_id("in") {
            self.next();
            let ty = self.parse_type()?;
            return Ok(Node::new(
                Kind::In { a: Box::new(left), ty },
                t.line,
                t.col,
            ));
        }
        Ok(left)
    }

    fn parse_add(&mut self) -> Result<Node, StaticError> {
        let mut left = self.parse_mul()?;
        while self.peek(0).is_op("+") || self.peek(0).is_op("-") {
            let op = self.next();
            let right = self.parse_mul()?;
            let s = match &op.t {
                Tok::Op(s) => s.clone(),
                _ => unreachable!(),
            };
            left = Node::new(
                Kind::Bin { op: s, a: Box::new(left), b: Box::new(right) },
                op.line,
                op.col,
            );
        }
        Ok(left)
    }

    fn parse_mul(&mut self) -> Result<Node, StaticError> {
        let mut left = self.parse_unary()?;
        while self.peek(0).is_op("*")
            || self.peek(0).is_op("/")
            || self.peek(0).is_op("%")
        {
            let op = self.next();
            let right = self.parse_unary()?;
            let s = match &op.t {
                Tok::Op(s) => s.clone(),
                _ => unreachable!(),
            };
            left = Node::new(
                Kind::Bin { op: s, a: Box::new(left), b: Box::new(right) },
                op.line,
                op.col,
            );
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Node, StaticError> {
        self.depth += 1;
        if self.depth > 1000 {
            return Err(self.nest_err("expression too deeply nested"));
        }
        let r = self.parse_unary_inner();
        self.depth -= 1;
        r
    }

    fn parse_unary_inner(&mut self) -> Result<Node, StaticError> {
        if self.peek(0).is_op("-") {
            let t = self.next();
            // `-9223372036854775808` (con parentesis opcionales): el
            // lexer emite la magnitud 2^63 como Tok::Int(i64::MIN);
            // plegada bajo el menos es el literal Int64 min. El
            // escaneo exige que el parentesis contenga solo el
            // literal (si trae mas, el primario lo rechaza). Una
            // doble negacion no pliega dos veces: el segundo menos
            // ve otro '-' y no esta forma.
            let mut opens = 0usize;
            while self.peek(opens).is_op("(") {
                opens += 1;
            }
            if matches!(self.peek(opens).t, Tok::Int(i64::MIN))
                && (0..opens).all(|k| self.peek(opens + 1 + k).is_op(")"))
            {
                for _ in 0..opens {
                    self.next();
                }
                self.next(); // el literal
                for _ in 0..opens {
                    self.next();
                }
                return Ok(Node::new(
                    Kind::Lit(Lit::Int(i64::MIN)),
                    t.line,
                    t.col,
                ));
            }
            let e = self.parse_unary()?;
            return Ok(Node::new(Kind::Neg { a: Box::new(e) }, t.line, t.col));
        }
        self.parse_postfix()
    }

    fn parse_postfix(&mut self) -> Result<Node, StaticError> {
        let mut e = self.parse_primary()?;
        loop {
            if self.peek(0).is_op(".") {
                let t = self.next();
                let nxt = self.peek(0).clone();
                let name = match &nxt.t {
                    Tok::Id(n) => n.clone(),
                    _ => {
                        return Err(StaticError {
                            file: None,
                            msg: "expected name after '.'".to_string(),
                            line: nxt.line,
                            col: nxt.col,
                            length: 1,
                            note: None,
                            help: None,
                        });
                    }
                };
                self.next();
                e = Node::new(Kind::Field { a: Box::new(e), name }, t.line, t.col);
            } else if self.peek(0).is_op("[") {
                let t = self.next();
                let idx = self.parse_expr()?;
                self.expect_op("]")?;
                e = Node::new(
                    Kind::Index { a: Box::new(e), idx: Box::new(idx) },
                    t.line,
                    t.col,
                );
            } else if self.peek(0).is_op("(") {
                let t = self.next();
                let mut args: Vec<Node> = Vec::new();
                if !(self.peek(0).is_op(")")) {
                    loop {
                        // change en el lugar de la llamada (seccion 4)
                        if self.peek(0).is_id("change") {
                            let chg = self.next();
                            let nxt = self.peek(0).clone();
                            let ok_var = matches!(&nxt.t, Tok::Id(w)
                                if !crate::diag::is_reserved(w))
                                && !(self.peek(1).is_op(".")
                                     || self.peek(1).is_op("(")
                                     || self.peek(1).is_op("["));
                            if !ok_var {
                                let _ = chg;
                                return Err(StaticError {
                                    file: None,
                                    msg: "'change' argument must be a variable"
                                        .to_string(),
                                    line: nxt.line,
                                    col: nxt.col,
                                    // el espec subraya 1 caracter aqui,
                                    // no el largo del nombre (T-0026 r.6)
                                    length: 1,
                                    note: None,
                                    help: None,
                                });
                            }
                            let vt = self.next();
                            let w = match &vt.t {
                                Tok::Id(w) => w.clone(),
                                _ => String::new(),
                            };
                            let vnode = Node::new(
                                Kind::Var(w), vt.line, vt.col);
                            vnode.change_arg.set(true);
                            args.push(vnode);
                        } else {
                            args.push(self.parse_expr()?);
                        }
                        if self.peek(0).is_op(",") {
                            self.next();
                            continue;
                        }
                        break;
                    }
                }
                self.expect_op(")")?;
                e = Node::new(
                    Kind::Call { f: Box::new(e), args },
                    t.line,
                    t.col,
                );
            } else {
                break;
            }
        }
        Ok(e)
    }

    fn parse_primary(&mut self) -> Result<Node, StaticError> {
        if self.peek(0).is_id("if") {
            return self.parse_if(true);
        }
        let t = self.next();
        match &t.t {
            Tok::Int(v) => {
                if *v == i64::MIN {
                    // magnitud 2^63 del lexer: sin un menos delante
                    // (que la pliega en parse_unary) esta fuera de
                    // rango, como el error del lexer
                    return Err(StaticError {
                                file: None,
                                msg: "integer literal out of range"
                                    .to_string(),
                                line: t.line,
                                col: t.col,
                                length: 19,
                                note: None,
                                help: Some(
                                    "Int literals range from \
                                     -9223372036854775808 to \
                                     9223372036854775807"
                                        .to_string()),
                            });
                }
                Ok(Node::new(Kind::Lit(Lit::Int(*v)), t.line, t.col))
            }
            Tok::Float(v) => Ok(Node::new(Kind::Lit(Lit::Float(*v)), t.line, t.col)),
            Tok::Text(s) => Ok(Node::new(Kind::Lit(Lit::Text(s.clone())), t.line, t.col)),
            Tok::Bytes(b) => Ok(Node::new(Kind::Lit(Lit::Bytes(b.clone())), t.line, t.col)),
            Tok::Id(name) => {
                if name == "true" || name == "false" {
                    return Ok(Node::new(
                        Kind::Lit(Lit::Bool(name == "true")),
                        t.line,
                        t.col,
                    ));
                }
                if name == "none" {
                    return Ok(Node::new(Kind::Lit(Lit::None_), t.line, t.col));
                }
                // RFC 0005: old(p) solo dentro de clausulas de contrato
                if name == "old" && self.in_contract {
                    self.expect_op("(")?;
                    let nt = self.next();
                    let pname = match &nt.t {
                        Tok::Id(w) => w.clone(),
                        _ => {
                            return Err(StaticError {
                                file: None,
                                msg: "expected a parameter name after 'old('"
                                    .to_string(),
                                line: t.line,
                                col: t.col,
                                length: 3,
                                note: None,
                                help: None,
                            });
                        }
                    };
                    self.expect_op(")")?;
                    return Ok(Node::new(Kind::Old(pname), t.line, t.col));
                }
                // constructor solo si sigue ( nombre :
                if self.peek(0).is_op("(")
                    && matches!(&self.peek(1).t, Tok::Id(_))
                    && self.peek(2).is_op(":")
                {
                    self.next();
                    let mut args = Vec::new();
                    loop {
                        let f = self.next();
                        let fname = match &f.t {
                            Tok::Id(n) => n.clone(),
                            _ => {
                                return Err(StaticError {
                                    file: None,
                                    msg: "expected field name in constructor"
                                        .to_string(),
                                    line: f.line,
                                    col: f.col,
                                    length: 1,
                                    note: None,
                                    help: None,
                                });
                            }
                        };
                        self.expect_op(":")?;
                        let v = self.parse_expr()?;
                        args.push(Arg {
                            name: fname,
                            v,
                            line: f.line,
                            col: f.col,
                            len: match &f.t {
                                Tok::Id(n) => n.len(),
                                _ => 1,
                            },
                        });
                        if self.peek(0).is_op(",") {
                            self.next();
                            continue;
                        }
                        break;
                    }
                    self.expect_op(")")?;
                    return Ok(Node::new(
                        Kind::Ctor { name: name.clone(), args },
                        t.line,
                        t.col,
                    ));
                }
                Ok(Node::new(Kind::Var(name.clone()), t.line, t.col))
            }
            Tok::Op(s) if s == "(" => {
                // literal de funcion: (p: T, ...): R  nl  INDENT  bloque
                let is_fnlit = (matches!(&self.peek(0).t, Tok::Id(_))
                    && self.peek(1).is_op(":"))
                    || (self.peek(0).is_id("change")
                        && matches!(&self.peek(1).t, Tok::Id(_))
                        && self.peek(2).is_op(":"))
                    || (self.peek(0).is_op(")")
                        && self.peek(1).is_op(":"));
                if is_fnlit {
                    let params = self.parse_params()?;
                    self.expect_op(":")?;
                    let ret = Some(self.parse_type()?);
                    let body = self.expect_body("function literal")?;
                    return Ok(Node::new(
                        Kind::Fnlit { params, ret, body },
                        t.line,
                        t.col,
                    ));
                }
                let e = self.parse_expr()?;
                self.expect_op(")")?;
                Ok(e)
            }
            Tok::Op(s) if s == "[" => {
                if self.peek(0).is_op("]") {
                    self.next();
                    return Ok(Node::new(Kind::List { elems: vec![] }, t.line, t.col));
                }
                let first = self.parse_expr()?;
                if self.peek(0).is_op(":") {
                    self.next();
                    let v = self.parse_expr()?;
                    let mut pairs = vec![(first, v)];
                    while self.peek(0).is_op(",") {
                        self.next();
                        let k = self.parse_expr()?;
                        self.expect_op(":")?;
                        let val = self.parse_expr()?;
                        pairs.push((k, val));
                    }
                    self.expect_op("]")?;
                    return Ok(Node::new(Kind::Map { pairs }, t.line, t.col));
                }
                let mut elems = vec![first];
                while self.peek(0).is_op(",") {
                    self.next();
                    elems.push(self.parse_expr()?);
                }
                self.expect_op("]")?;
                Ok(Node::new(Kind::List { elems }, t.line, t.col))
            }
            _ => Err(StaticError {
                file: None,
                msg: format!("expected an expression, found {}", show_tok(&t)),
                line: t.line,
                col: t.col,
                length: tok_len(&t),
                note: None,
                help: None,
            }),
        }
    }
}

/// parse completa el camino de spec: tokeniza y parsea el programa.
pub fn parse(src: &str) -> Result<Vec<Item>, StaticError> {
    let toks = tokenize(src)?;
    Parser::new(&toks).parse_program()
}
