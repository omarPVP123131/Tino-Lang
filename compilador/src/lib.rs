//! Biblioteca del compilador Tino.
//!
//! El crate `verificador/` (RFC 0006) usa de aquí únicamente el
//! lexer, el parser, los tipos y SHA-256: jamás el chequeador
//! (`check`), el demostrador (`contract`) ni el generador de código
//! (`codegen`), para no compartir la confianza con el productor.

pub use tino_check::{check, contract};
pub use tino_codegen::codegen;
// El frente vive en el crate `tino-syntax`; se re-exporta para
// no romper rutas (`tino::parser`, ...) de consumidores actuales.
pub use tino_syntax::{lexer, parser, sha256, types};
