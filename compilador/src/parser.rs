//! AST y parser del RFC 0002 — traducción de Parser en spec/tino_spec.py.

use crate::check::StaticError;
use crate::lexer::{tokenize, Tok, Token};
use crate::types::Ty;
use std::cell::{Cell, RefCell};

#[derive(Debug)]
pub enum Lit {
    Int(i64),
    Float(f64),
    Bool(bool),
    Text(String),
    Bytes(Vec<u8>),
    None_,
}

#[derive(Debug)]
pub struct Arg {
    pub name: String,
    pub v: Node,
    pub line: usize,
    pub col: usize,
    pub len: usize,
}

#[derive(Debug)]
pub enum Kind {
    Lit(Lit),
    Var(String),
    Bin { op: String, a: Box<Node>, b: Box<Node> },
    Un { a: Box<Node> },
    Neg { a: Box<Node> },
    In { a: Box<Node>, ty: Ty },
    Index { a: Box<Node>, idx: Box<Node> },
    Field { a: Box<Node>, name: String },
    Ctor { name: String, args: Vec<Arg> },
    List { elems: Vec<Node> },
    Map { pairs: Vec<(Node, Node)> },
}

#[derive(Debug)]
pub struct Node {
    pub kind: Kind,
    pub line: usize,
    pub col: usize,
    /// tipo que le dio el chequeador (reglas Lit/Var/Sub/…)
    pub ty: RefCell<Option<Ty>>,
    /// guarda del contexto Check (seccion 6): valor que debe cumplir
    pub guard: RefCell<Option<Ty>>,
    /// 'or' en modo respaldo (sin none) en vez de booleano
    pub or_fallback: Cell<bool>,
    /// para `in`: pertenencia decidida estaticamente (Some) o en runtime (None)
    pub infold: Cell<Option<bool>>,
}

impl Node {
    pub fn new(kind: Kind, line: usize, col: usize) -> Node {
        Node {
            kind,
            line,
            col,
            ty: RefCell::new(None),
            guard: RefCell::new(None),
            or_fallback: Cell::new(false),
            infold: Cell::new(None),
        }
    }
    pub fn ty(&self) -> Ty {
        self.ty.borrow().clone().unwrap_or(Ty::Any)
    }
}

#[derive(Debug)]
pub enum Item {
    Decl { name: String, ty: Ty, line: usize, col: usize },
    Expr(Node),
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
    }
}

fn tok_len(t: &Token) -> usize {
    match &t.t {
        Tok::Int(v) => v.to_string().len(),
        Tok::Float(v) => v.to_string().len(),
        Tok::Text(s) => s.len() + 2,
        Tok::Bytes(b) => b.len() + 3,
        Tok::Id(s) | Tok::Op(s) => s.len(),
        Tok::Eof | Tok::Nl => 1,
    }
}

pub struct Parser<'a> {
    toks: &'a [Token],
    pos: usize,
}

impl<'a> Parser<'a> {
    pub fn new(toks: &'a [Token]) -> Parser<'a> {
        Parser { toks, pos: 0 }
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
        while !matches!(self.peek(0).t, Tok::Eof) {
            let t = self.peek(0).clone();
            let is_decl = matches!(&t.t, Tok::Id(_))
                && self.peek(1).is_op("=");
            if is_decl {
                let name_tok = self.next();
                self.next(); // '='
                if let Tok::Id(name) = &name_tok.t {
                    if crate::check::is_reserved(name) {
                        return Err(StaticError {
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
                    let ty = self.parse_type()?;
                    items.push(Item::Decl {
                        name: name.clone(),
                        ty,
                        line: name_tok.line,
                        col: name_tok.col,
                    });
                }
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

    fn expect_end(&mut self) -> Result<(), StaticError> {
        let t = self.next();
        if matches!(t.t, Tok::Nl | Tok::Eof) {
            return Ok(());
        }
        Err(StaticError {
            msg: format!("expected end of line, found {}", show_tok(&t)),
            line: t.line,
            col: t.col,
            length: tok_len(&t),
            note: None,
            help: None,
        })
    }

    // ------------------------------------------------------------ tipos

    pub fn parse_type(&mut self) -> Result<Ty, StaticError> {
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
                    return Ok(Ty::Map(Box::new(first), Box::new(val)));
                }
                self.expect_op("]")?;
                Ok(Ty::List(Box::new(first)))
            }
            Tok::Int(v) => {
                if self.peek(0).is_op("..") {
                    self.next();
                    let hi_tok = self.next();
                    let hi = match hi_tok.t {
                        Tok::Int(h) => h,
                        _ => {
                            return Err(StaticError {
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
                if self.peek(0).is_op(":") {
                    self.next();
                    let base = self.parse_type()?;
                    let w = self.next();
                    if !w.is_id("where") {
                        return Err(StaticError {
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
        self.parse_or()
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
        if self.peek(0).is_op("-") {
            let t = self.next();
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
            } else {
                break;
            }
        }
        Ok(e)
    }

    fn parse_primary(&mut self) -> Result<Node, StaticError> {
        let t = self.next();
        match &t.t {
            Tok::Int(v) => Ok(Node::new(Kind::Lit(Lit::Int(*v)), t.line, t.col)),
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
                if self.peek(0).is_op("(") {
                    self.next();
                    let mut args = Vec::new();
                    loop {
                        let f = self.next();
                        let fname = match &f.t {
                            Tok::Id(n) => n.clone(),
                            _ => {
                                return Err(StaticError {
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
