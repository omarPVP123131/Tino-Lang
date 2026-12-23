//! Léxico del RFC 0002 — traducción fiel de tokenize() en spec/tino_spec.py.

use crate::check::StaticError;

#[derive(Clone, Debug)]
pub enum Tok {
    Nl,
    Op(String),
    Id(String),
    Int(i64),
    Float(f64),
    Text(String),
    Bytes(Vec<u8>),
    Eof,
}

#[derive(Clone, Debug)]
pub struct Token {
    pub t: Tok,
    pub line: usize,
    pub col: usize,
}

impl Token {
    pub fn is_op(&self, s: &str) -> bool {
        matches!(&self.t, Tok::Op(o) if o == s)
    }
    pub fn is_id(&self, s: &str) -> bool {
        matches!(&self.t, Tok::Id(i) if i == s)
    }
}

fn is_op_char(c: char) -> bool {
    matches!(c, '+' | '-' | '*' | '/' | '%' | '(' | ')' | '[' | ']' | '|' | '&' | ':' | ',' | '.' | '<' | '>' | '=')
}

pub fn tokenize(src: &str) -> Result<Vec<Token>, StaticError> {
    let ch: Vec<char> = src.chars().collect();
    let n = ch.len();
    let mut toks = Vec::new();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut col = 1usize;
    let two = ["==", "<=", ">=", "<>", ".."];

    while i < n {
        let c = ch[i];
        if c == '\n' {
            toks.push(Token { t: Tok::Nl, line, col });
            i += 1;
            line += 1;
            col = 1;
            continue;
        }
        if c == ' ' || c == '\t' || c == '\r' {
            i += 1;
            col += 1;
            continue;
        }
        if c == '#' {
            while i < n && ch[i] != '\n' {
                i += 1;
                col += 1;
            }
            continue;
        }
        if (c as u32) > 127 {
            let start_col = col;
            let start_line = line;
            let mut j = i;
            while j < n && (ch[j] as u32) > 127 && ch[j] != ' ' && ch[j] != '\t'
                && ch[j] != '\n'
            {
                j += 1;
            }
            let word: String = ch[i..j].iter().collect();
            let first = word.chars().next().unwrap_or(' ');
            if first.is_alphabetic() || first == '_' {
                return Err(StaticError {
                    msg: format!("identifiers must be ASCII, found '{word}'"),
                    line: start_line,
                    col: start_col,
                    length: word.chars().count(),
                    note: Some("Tino code is ASCII-only (RFC 0002, section 1)"
                        .to_string()),
                    help: Some(
                        "rename the identifier using [A-Za-z][A-Za-z0-9_]*"
                            .to_string(),
                    ),
                });
            }
            return Err(StaticError {
                msg: format!("unknown character '{}'", first),
                line: start_line,
                col: start_col,
                length: 1,
                note: None,
                help: None,
            });
        }
        // literales de texto o bytes
        let bytes_lit = c == 'b' && i + 1 < n && ch[i + 1] == '"';
        if c == '"' || bytes_lit {
            let start_col = col;
            let start_line = line;
            let mut p = i;
            if bytes_lit {
                p += 1;
                col += 1;
            }
            p += 1; // la comilla de apertura
            col += 1;
            let mut buf: Vec<char> = Vec::new();
            loop {
                if p >= n || ch[p] == '\n' {
                    return Err(StaticError {
                        msg: "unterminated string".to_string(),
                        line: start_line,
                        col: start_col,
                        length: 1,
                        note: None,
                        help: None,
                    });
                }
                let d = ch[p];
                if d == '"' {
                    p += 1;
                    col += 1;
                    break;
                }
                if d == '\\' {
                    if p + 1 >= n {
                        return Err(StaticError {
                            msg: "bad escape".to_string(),
                            line,
                            col,
                            length: 1,
                            note: None,
                            help: None,
                        });
                    }
                    let e = ch[p + 1];
                    match e {
                        'n' => buf.push('\n'),
                        't' => buf.push('\t'),
                        '\\' => buf.push('\\'),
                        '"' => buf.push('"'),
                        'x' => {
                            let h: String = ch[p + 2..(p + 4).min(n)].iter().collect();
                            let v = u8::from_str_radix(&h, 16).map_err(|_| {
                                StaticError {
                                    msg: "bad escape".to_string(),
                                    line,
                                    col,
                                    length: 2,
                                    note: None,
                                    help: None,
                                }
                            })?;
                            buf.push(v as char);
                            p += 2;
                            col += 2;
                        }
                        _ => {
                            return Err(StaticError {
                                msg: format!("unknown escape '\\{e}'"),
                                line,
                                col,
                                length: 2,
                                note: None,
                                help: None,
                            });
                        }
                    }
                    p += 2;
                    col += 2;
                    continue;
                }
                buf.push(d);
                p += 1;
                col += 1;
            }
            if bytes_lit {
                let mut out = Vec::with_capacity(buf.len());
                for c in buf {
                    let v = c as u32;
                    if v > 0xFF {
                        return Err(StaticError {
                            msg: "invalid byte in bytes literal".to_string(),
                            line: start_line,
                            col: start_col,
                            length: 1,
                            note: None,
                            help: None,
                        });
                    }
                    out.push(v as u8);
                }
                toks.push(Token { t: Tok::Bytes(out), line: start_line, col: start_col });
            } else {
                let s: String = buf.into_iter().collect();
                toks.push(Token { t: Tok::Text(s), line: start_line, col: start_col });
            }
            i = p;
            continue;
        }
        // números
        if c.is_ascii_digit() {
            let start_col = col;
            let mut j = i;
            while j < n && ch[j].is_ascii_digit() {
                j += 1;
            }
            let mut is_float = false;
            if j < n && ch[j] == '.' && !(j + 1 < n && ch[j + 1] == '.') {
                is_float = true;
                j += 1;
                while j < n && ch[j].is_ascii_digit() {
                    j += 1;
                }
            }
            if j < n && (ch[j] == 'e' || ch[j] == 'E') {
                let mut k = j + 1;
                if k < n && (ch[k] == '+' || ch[k] == '-') {
                    k += 1;
                }
                if k < n && ch[k].is_ascii_digit() {
                    is_float = true;
                    j = k;
                    while j < n && ch[j].is_ascii_digit() {
                        j += 1;
                    }
                }
            }
            let raw: String = ch[i..j].iter().collect();
            col += j - i;
            if is_float {
                let v: f64 = raw.parse().unwrap_or(0.0);
                toks.push(Token { t: Tok::Float(v), line, col: start_col });
            } else {
                // los enteros grandes se saturan: el chequeador ya los rechaza
                let v: i64 = raw.parse().unwrap_or(i64::MAX);
                toks.push(Token { t: Tok::Int(v), line, col: start_col });
            }
            i = j;
            continue;
        }
        // identificadores ASCII (con la trampa de los no-ASCII pegados)
        if c.is_ascii() && (c.is_ascii_alphabetic() || c == '_') {
            let start_col = col;
            let mut j = i;
            while j < n && ch[j].is_ascii()
                && (ch[j].is_ascii_alphanumeric() || ch[j] == '_')
            {
                j += 1;
            }
            if j < n && (ch[j] as u32) > 127
                && (ch[j].is_alphanumeric() || ch[j] == '_')
            {
                let mut k = j;
                while k < n && (ch[k] as u32) > 127
                    && (ch[k].is_alphanumeric() || ch[k] == '_')
                {
                    k += 1;
                }
                let word: String = ch[i..k].iter().collect();
                return Err(StaticError {
                    msg: format!("identifiers must be ASCII, found '{word}'"),
                    line,
                    col: start_col,
                    length: word.chars().count(),
                    note: Some("Tino code is ASCII-only (RFC 0002, section 1)"
                        .to_string()),
                    help: Some(
                        "rename the identifier using [A-Za-z][A-Za-z0-9_]*"
                            .to_string(),
                    ),
                });
            }
            let word: String = ch[i..j].iter().collect();
            toks.push(Token { t: Tok::Id(word), line, col: start_col });
            col += j - i;
            i = j;
            continue;
        }
        // operadores
        let two_str: String = ch[i..(i + 2).min(n)].iter().collect();
        if two.contains(&two_str.as_str()) {
            toks.push(Token { t: Tok::Op(two_str.clone()), line, col });
            i += 2;
            col += 2;
            continue;
        }
        if c == '!' && i + 1 < n && ch[i + 1] == '=' {
            return Err(StaticError {
                msg: "unknown symbol \"!=\"".to_string(),
                line,
                col,
                length: 2,
                note: Some("Tino spells inequality as \"<>\" (RFC 0002, section 5)"
                    .to_string()),
                help: Some("write \"<>\" instead".to_string()),
            });
        }
        if is_op_char(c) {
            toks.push(Token { t: Tok::Op(c.to_string()), line, col });
            i += 1;
            col += 1;
            continue;
        }
        return Err(StaticError {
            msg: format!("unknown symbol '{c}'"),
            line,
            col,
            length: 1,
            note: None,
            help: None,
        });
    }
    toks.push(Token { t: Tok::Eof, line, col });
    Ok(toks)
}
