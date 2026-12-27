# T-0002 — Las listas se imprimían como un puntero (o basura)

- Estado: cerrado
- Prioridad: alta
- Tipo: bug
- RFC relacionado: — (corrección inequívoca contra la paridad espec↔compilado)

## Resumen

`print` sobre una lista guardada en variable, campo de struct o pasada
por parámetro emitía un entero crudo (la dirección del buffer, p. ej.
`6295552`) en lugar de la lista. La causa: el fallback de `printer_for`
era `p_int` para todo tipo no contemplado, y el chequeo estático dejaba
pasar listas sin impresora.

Los literales de lista sí imprimían bien (vía elemento a elemento).

## Reproducción

```tino
main(): none
    xs: [Int] = [1, 2, 3]
    print(xs)
```

- Antes (compilado): `6295552`
- Esperado (espec): `[1, 2, 3]`

## Resolución

Commit `5d46a4c` (caza de auditoría): impresoras tipadas genéricas
`p_list_<tipo>` registradas por tipo de lista en variables, campos de
struct y parámetros; entrecomillado de `Text`/`Bytes` anidados espejando
el `fmt` del espec. Verificado por desensamblado (dos encodings x86-64
erróneos en la impresora fueron detectados objdump en mano).

Nota de alcance: imprimir valores de tipo unión, `Any` o función —
tipos sin tag en runtime — no tiene impresora posible. El compilador
ahora lo rechaza estáticamente con un error limpio que nombra el tipo,
en lugar de imprimir basura. El espec sí los ejecuta: brecha declarada
en el mensaje («the reference interpreter prints it; the compiler
catches up later»), cubierta por las mismas pruebas de rechazo honesto.

Pruebas: `pruebas/spec/test_regresion_rust.py` (clases
`TestListasYLen`, `TestRechazosHonestos`).
