//! Diagnosticos estaticos compartidos (fundacion del frente):
//! `StaticError` y su renderizado (espejo de render_static de
//! reference/tino_spec.py, RFC 0002 §8) mas las palabras reservadas
//! (RFC 0001 §3). Lo usan lexer, parser, chequeador, demostrador
//! y generador; el verificador (RFC 0006) tambien, sin tocar el
//! chequeador nunca.

pub struct StaticError {
    pub msg: String,
    pub line: usize,
    pub col: usize,
    pub length: usize,
    pub note: Option<String>,
    pub help: Option<String>,
    /// indice del archivo de origen en la expansion de modulos
    /// (RFC 0008); None = el archivo principal
    pub file: Option<usize>,
}

impl StaticError {
    pub fn new(msg: String, line: usize, col: usize, length: usize) -> StaticError {
        StaticError { msg, line, col, length, note: None, help: None, file: None }
    }
}

/// Renderiza igual que render_static de reference/tino_spec.py (seccion 8).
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
const RESERVED: [&str; 30] = [
    "if", "else", "each", "in", "while", "loop", "return", "stop", "skip",
    "change", "cases", "other", "where", "not", "and", "or",
    "requires", "ensures", "result", "old",
    "true", "false", "none", "Int", "Real", "Bool", "Text", "Bytes", "Never",
    "Any",
];

pub fn is_reserved(name: &str) -> bool {
    RESERVED.contains(&name)
}
