# T-0021 — Cobertura: igualdad de `Text`/`Bytes`/structs no compilada

- Estado: cerrado
- Prioridad: media
- Tipo: cobertura
- RFC relacionado: RFC 0002 (comparación)

## Resumen

El compilado rechaza con rc 2 honesto (`comparison of
Text/Real/Bytes is not compiled yet`) programas que el espec
ejecuta:

```tino
main(): none
    print(b"ab" == b"ab")
    print(P(x: 1) == P(x: 1))
```

- Espec: `true`, `true`.
- Compilado: rc 2 con el mensaje anterior.

Nunca es crash ni basura: es una pieza del lenguaje ausente en el
bajado. Se suma a la familia de T-0003 (mapas/`Real`), pero es
implementable sin rediseño: igualdad por contenido para
`Text`/`Bytes` (`[len][bytes]`) y campo a campo para structs.

## Resolución

Cerrado en `c1a5b63`: `binop` despacha `==`/`<>` por la forma
borrada del tipo (lista/struct/texto/bytes/escalar). `Text` y
`Bytes` comparan por contenido con el ayudante `r_eq_bytes`
(longitud + bytes); los structs comparan campo a campo y las
listas elemento a elemento, recursivo (incluye listas anidadas y
structs con campos lista). Las uniones cuyas ramas comparten forma
colapsan a ella (`[[1, 2], [3]]` compara bien); cuando la forma es
dinámica (p. ej. elementos `[Int|Text]`) la igualdad es rc 2
honesto en compilación, nunca una comparación de punteros a
ciegas — los valores no llevan tag, como en T-0002.

Pruebas: `test_regression_rust.py::TestIgualdadContenido`.
