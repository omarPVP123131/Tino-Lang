//! Frente del compilador Tino: diagnostico, lexer, parser,
//! tipos y SHA-256. Sin dependencias internas: es la fundacion
//! que consumen el chequeador, el demostrador, el generador y
//! el verificador independiente (RFC 0006), que jamas toca el
//! chequeador (`tino-check`), el demostrador (`tino-contract`)
//! ni el generador (`tino-codegen`).

pub mod diag;
pub mod lexer;
pub mod parser;
pub mod sha256;
pub mod types;
