# T-0012 — Negar `INT64_MIN` envolvía en silencio en el compilado

- Estado: cerrado
- Prioridad: alta
- Tipo: bug
- RFC relacionado: RFC 0002 §9 (overflow de la representación)

## Resumen

```tino
main(): none
    m: Int = -9223372036854775807 - 1
    print(-m)
```

- Antes (compilado): `-9223372036854775808` (la negación envolvía).
- Antes (espec): `9223372036854775808` (precisión arbitraria de Python).

El overflow binario sí se chequeaba en ambos; la negación unaria no,
y el espec ni siquiera acotaba el resultado al rango `Int64`.

## Resolución

Commit `f0ebb0f`: el espec acota la negación a `Int64` con el mismo
mensaje de overflow que la operación binaria, y el compilado emite la
comparación contra `INT64_MIN` antes de `neg rax`. Ambos: rc 1,
`error: overflow: -(-9223372036854775808) does not fit Int64 (line 3)`.

Pruebas: `test_regression.py::TestNegationOverflow` y
`test_regression_rust.py::TestNegOverflowIdentical`.
