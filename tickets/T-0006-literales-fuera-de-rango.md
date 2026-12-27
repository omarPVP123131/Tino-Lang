# T-0006 — Los literales enteros fuera de rango saturaban en silencio

- Estado: cerrado
- Prioridad: alta
- Tipo: bug
- RFC relacionado: — (contra la promesa de errores limpios)

## Resumen

El lexer del compilado acumulaba el literal con saturación: imprimir
`999999999999999999999999999999999999999999` daba
`9223372036854775807` en silencio. Un valor distinto de lo escrito,
sin aviso — el peor tipo de divergencia.

El espec, en cambio, conserva precisión arbitraria (Python) e imprime
el número exacto.

## Reproducción

```tino
main(): none
    print(9223372036854775808)
```

- Antes (compilado): `9223372036854775807` (saturado, sin error)
- Esperado: error estático de rango, o el valor exacto

## Resolución

Commit `5d46a4c`: el lexer detecta el desbordamiento vía `i128` y
emite `error: integer literal out of range` (rc 2). Divergencia
declarada y permanente de momento: el compilado no finge tener
enteros arbitrarios, y el mensaje lo dice; el espec sigue exacto.
Esto incluye `-9223372036854775808` como unario menos sobre un literal
positivo fuera de rango.

Pruebas: `pruebas/spec/test_regresion_rust.py::TestLiteralesYProfundidad`.
