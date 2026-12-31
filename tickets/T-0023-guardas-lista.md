# T-0023 — Guardas de pertenencia de lista sin comprobar (rc 2 en 1:1)

- Estado: cerrado
- Prioridad: media
- Tipo: cobertura / paridad de diagnósticos
- RFC relacionado: RFC 0002 §6 (guarda Check), RFC 0008 §2 (`push`)

## Resumen

Dos caras de la misma guarda no implementada en `emit_fits` para
tipos lista:

```tino
main(): none
    xs: [Int] = [1]
    ys: [Int] = push(xs, "a")
    print(ys)
```

- Espec: rc 1, `value [1, "a"] does not fit [Int] (line 3)`.
- Compilado: rc 2, `runtime membership check for this type is not
  compiled yet` anclado en `1:1` (un nodo dummy), no en la sentencia.

Caso hermano: un retorno cuyo valor no es constante y no cabe en el
tipo declarado muere en compilación con `guard message needs a
constant value` donde el espec da el error de runtime con el valor
formateado (`if_else_cadenas`: `return ["neg"]` en una función
`Text`).

## Resolución

Cerrado en `e7e7388` + `489212c` (guardas de lista en runtime y mensajes
para valores no constantes) y `cb12810` (cola clase A: elementos
`Bool`/`Int` disjuntos y `push` con valor disjunto fallan rc 1 con el
mensaje exacto del espec — forzado por tipo estático en `emit_fits_h`,
por valor constante en `emit_guard` e impresora dedicada para el
`push`). La reproducción del ticket es MATCH. Queda como precio conocido
sin tags que un entero con valor de dirección de heap finja puntero ante
el despacho por clase (comentado en `emit_fits_h`); no se reprodujo
salida incorrecta con literales ordinarios.
Pruebas: `TestAuditoriaCola::test_guardas_bool_int`.
