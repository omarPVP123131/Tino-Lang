# T-0004 — La tesis afirma «16 palabras reservadas»; el lenguaje define 30

- Estado: cerrado
- Prioridad: baja
- Tipo: documentación
- RFC relacionado: RFC 0001 (su texto también dice 16)

## Resumen

`RESERVED` en `spec/tino_spec.py` contiene 30 palabras:
`Any, Bool, Bytes, Int, Never, Real, Text, and, cases, change, each,
else, ensures, false, if, in, loop, none, not, old, or, other, requires,
result, return, skip, stop, true, where, while`.

La tesis (`investigacion/tesis.tex` y `tesis-en.tex`) y el RFC 0001
afirman 16. Nadie verificó el número contra el código desde que el
conjunto creció.

## Resolución

Cerrado en `5f95672`: `tesis.tex` y `tesis-en.tex` dicen 30 palabras
reservadas y el RFC 0001 lleva la corrección histórica con el conjunto
completo. `RESERVED` tiene 30 en el espec y en
`compilador/crates/tino-syntax/src/diag.rs`, vigilado por una prueba de
regresión.
