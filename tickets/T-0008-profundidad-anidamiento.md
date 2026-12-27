# T-0008 — Anidamiento extremo: crash en ambas implementaciones

- Estado: cerrado
- Prioridad: media
- Tipo: bug
- RFC relacionado: — (robustez del parser ante entrada del usuario)

## Resumen

Construcciones anidadas extremo (10000 paréntesis, listas de 5000
niveles, cadenas de 5000 `not`, tipos `[[[…]]]` de 10000) tumbaban el
parser: stack overflow con abort en el compilado (`rc=-6`) y traceback
con `RecursionError` de ~5,5 MB en el espec. La entrada es un error de
usuario; la respuesta debe ser un error estático acotado en ambos.

## Reproducción

```tino
main(): none
    x: Int = (((…10000 veces…1…10000 veces…)))
    print(x)
```

- Antes: crash (compilado) / traceback (espec)
- Esperado: `error: expression too deeply nested` rc 2 en ambos

## Resolución

Commit `5d46a4c`: guardas de profundidad (límite 1000) en los
descensos recursivos del parser de ambas implementaciones
(`parse_expr`/`parse_not`/`parse_unary`/`parse_type` en el espec;
equivalentes en Rust). No se subió `setrecursionlimit`: el límite es
del lenguaje, no del runtime anfitrión. 300 niveles siguen compilando
y corriendo con paridad completa.

Pruebas: `TestProfundidadParser` (espec) y
`TestLiteralesYProfundidad` (ambos).
