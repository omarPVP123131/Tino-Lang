//! Biblioteca del compilador Tino.
//!
//! El crate `verificador/` (RFC 0006) usa de aquí únicamente el
//! lexer, el parser, los tipos y SHA-256: jamás el chequeador
//! (`check`), el demostrador (`contract`) ni el generador de código
//! (`codegen`), para no compartir la confianza con el productor.

pub mod check;
pub mod codegen;
pub mod contract;
pub mod lexer;
pub mod parser;
pub mod sha256;
pub mod types;
