# T-0007 — Escapes `\xNN` inválidos: traceback de Python en el espec

- Estado: cerrado
- Prioridad: media
- Tipo: bug
- RFC relacionado: — (errores de usuario nunca deben ser traceback)

## Resumen

Un escape hexadecimal mal formado en un literal de bytes hacía que el
intérprete de referencia explotara con un traceback interno de Python
(~traceback completo, rc 1) en vez de un error estático limpio. Mismo
programa, dos calidades de error según la implementación: el compilado
ya daba `bad escape`.

Afectaba a `\xZZ`, `\x`, `\x1`, `\xg1`, `\x1g` y afines.

## Reproducción

```tino
main(): none
    b: Bytes = b"\xZZ"
    print(b)
```

- Antes (espec): traceback de Python
- Esperado: `error: bad escape …` rc 2, idéntico al compilado

## Resolución

Commit `5d46a4c`: validación de los dos dígitos hexadecimales en el
lexer del espec, con el mismo mensaje y posición que el compilado.

Pruebas: `pruebas/spec/test_regresion.py::TestEscapeBytesInvalido` y
paridad completa de stderr en
`pruebas/spec/test_regresion_rust.py::TestDiagnosticosCompletos`.
