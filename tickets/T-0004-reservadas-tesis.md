# T-0004 — La tesis afirma «16 palabras reservadas»; el lenguaje define 30

- Estado: abierto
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

Pendiente: corregir la cifra en ambos idiomas (.tex) y en el RFC 0001
(anotación histórica, marcando la corrección), o listar el conjunto
completo en la tesis. Es el tipo de detalle que un revisor externo
detecta y que erosiona la credibilidad del resto.
