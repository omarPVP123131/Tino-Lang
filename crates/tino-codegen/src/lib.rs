//! Generador de codigo x86-64 del compilador Tino: del
//! programa chequeado (`tino_check::check::Checked`) al ELF
//! estatico estatico, sin enlazador ni libc. Depende de la
//! fundacion (`tino-syntax`) y del chequeador (`tino-check`).

pub mod backend;
pub mod codegen;
