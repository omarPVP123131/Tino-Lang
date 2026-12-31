# T-0022 — Cobertura: `none` no se puede imprimir en el compilado

- Estado: cerrado
- Prioridad: media
- Tipo: cobertura
- RFC relacionado: RFC 0002 (valores)

## Resumen

```tino
main(): none
    print(none)
    print([none, none])
```

- Espec: `none`, `[none, none]`.
- Compilado: rc 2, `the compiler cannot print a value of type none
  yet` (y `none is not compiled yet` al declarar variables `[none]`).

El valor `none` tiene representación trivial en el compilado (un
entero fijo); falta cablearlo en el chequeo de imprimibles, en las
impresoras de lista/struct y en el literal.

## Resolución

Cerrado en `c1a5b63`: `none` viaja como centinela 0 y es
imprimible en las tres capas (chequeo `printable_arg`/`printable`,
impresoras `p_none`/`q_none` y el literal). Funciona directo, en
listas literales y tipadas (`[none]`, `[1, none, true]`), en campos
de struct, en variables anotadas e inferidas, como parámetro y
como retorno; `none == none` y `1 == none` también comparan como
el espec. Dos límites honestos quedan fuera: una variable de lista
mixta (`xs = [1, none]`) sigue rc 2 por la política de uniones sin
tag de T-0002 (el literal directo sí imprime), y reasignar un
entero a una variable `none` es rc 2 estático donde el espec acepta
por su ensanchado `none -> Int` (ver `widen`).

Pruebas: `test_regression_rust.py::TestNoneImprimible`.
