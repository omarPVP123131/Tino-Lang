# T-0021 — Cobertura: igualdad de `Text`/`Bytes`/structs no compilada

- Estado: abierto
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

Pendiente. Implementar `==`/`<>` por contenido para esos tres tipos
en `binop`, con paridad de pruebas en
`test_regresion_rust.py`.
