# T-0017 — La sombra de un bloque anidado se fugaba en el espec

- Estado: cerrado
- Prioridad: alta
- Tipo: bug
- RFC relacionado: RFC 0003 §3 (sombreado en bloque anidado)

## Resumen

```tino
main(): none
    x: Int = 1
    if true
        x: Int = 2
        print(x)
    print(x)
```

- Antes (espec): `2`, `2` — la declaración interna sobrescribía la
  variable exterior para siempre.
- Esperado (compilado, RFC 0003 §3): `2`, `1`.

`eval_block` ejecutaba los statements sobre el mismo entorno sin
restaurar las declaraciones del bloque al salir.

## Resolución

Commit `f0ebb0f`: `eval_block` registra las variables declaradas en
el bloque (con su valor previo o ausencia) y las restaura al salir,
también ante error; las asignaciones a variables exteriores sí
persisten. El doble sombreado en el mismo bloque sigue siendo el
error estático de siempre (lo corta el chequeador, no esto).

Pruebas: `test_regression.py::TestSombraBloque`.
