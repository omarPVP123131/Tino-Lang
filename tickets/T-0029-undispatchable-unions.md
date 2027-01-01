# T-0029 — Impresión de uniones no despachables por clase (`[Int | Bool]`, `[Real | Text]`, dos ramas puntero)

- Estado: cerrado
- Prioridad: media
- Tipo: cobertura
- RFC relacionado: RFC 0002

## Resumen

Las uniones escalar+puntero se imprimen por despacho de clase desde
`b2ebe7f` (listas, elementos, structs, mapas). Quedan fuera, con rc 2
honesto, las que la clase no puede despachar:

```tino
main(): none
    xs: [Int | Bool] = [1, true]
    print(xs)
```
- Compilado: rc 2, `cannot print a value of type [Int | Bool] yet` —
  Espec: `[1, true]`

Igual `[Real | Text]` (los bits f64 fingen puntero) y `[P | Text]` con
`P` struct (dos ramas de clase puntero; un despacho por segmento —
stack para structs, heap para textos — sería posible pero es otra
maquinaria). Sin tags, escalar+escalar y Real+puntero son imposibles en
general. Ver `ROADMAP.md`, prioridad 2.

## Reproducción

Las tres anteriores.

## Resolución

Pendiente (parcialmente imposible sin tags; el caso dos-puntero admite
despacho por segmento si se decide invertir en él).
Pruebas del rechazo actual: `TestAuditTail::test_rejections_remaining`.

**Cerrado eliminando la salida falsa:** el chequeo de
imprimibilidad (checker y codegen, espejados) aceptaba casi toda
union por un fallback numerico (`other => printable_arg`), pero
los impresores solo existen para pocos mecanismos: lo demas
imprimia el puntero crudo como entero en silencio (rc 0), tambien
en el valor de los mensajes de guarda. Ahora:

- Despachan de verdad: uniones de mapas/listas de firma identica
  (Int y Range comparten clase de impresor), `Mapa | none` y
  escalar+mapa (la rama de puntero mixta ahora admite mapas).
- El resto (`[Int | Bool]`, `[Real | Text]`, `[P | Text]`,
  `[P | Q]`, mapas de firmas distintas, `[Int] | [Text]`) es
  rc 2 honesto en `print` y en guardas (sin despacho por clase ni
  tags de forma escalar es imposible en general).
- Fix de segfault: `emit_fits_h` recorria un `none` vivo como si
  fuera lista/mapa (`[[Int] | none] = [none]` caia); las ramas de
  contenedor devuelven «no pertenece» ante el puntero nulo y la
  rama `none` decide.
- Guardas: el fallback al impresor del destino queda solo para
  uniones de escalares; `pushfail` exige tipos imprimibles; un
  `Var` con tipo alias struct ya no se formatea como atomo en el
  mensaje constante.

Residuales menores (honestos o cosmeticos): el nombre del tipo
struct en mensajes de guarda (`(x: Int)` del espec vs `P`), y las
guardas runtime con destino struct (rc 2, sin rama Struct en
`emit_fits_h`). Regresiones: `TestUndispatchableUnionsT0029` y
`TestAuditTail::test_rejections_remaining`. Suite y corpus oracle
en verde a la fecha del commit.

## Nota 2026-12-21 (frente uniones numericas de T-0026)

Imprimir una union de mapas como elemento (`[["a": 1, "b": 2.5],
["a": 1]]`, tipo elemento `[Text: Int | Real] | [Text: Int]`) no
despacha en el impresor y sale basura en silencio (rc 0): el
hueco es solo de despacho (`q_printer_for`/`register_print_ty`
no tienen rama para uniones de mapas, a diferencia de las de
listas). La construccion ya es plana uniforme en literales
mixtos (`force_flat_literal` del checker); falta el impresor
plano de la union o el rc 2 honesto.

## Nota 2027-01-01 (fusion de listas en igualdad; residuales)

Igualdad PN5 cerrada: `[[1], ["a"]] == [[1], ["a"]]` ahora es
PARITY. `eq_shape` fusiona una union de listas con el mismo
pareado de elemento a `List(union de elementos)`
(`merged_list_eq_shape` en codegen): la union estatica garantiza
listas en runtime y el elemento fusionado compara con su forma
`Mix`. Strides de elemento distintos siguen `Dyn` (rc 2).

Siguen honestos rc2 (necesitan tag de clase/stride en runtime,
el layout plano no lo trae):

- PN7: imprimir `[Int | Text | [Int]]` (miembros puntero `Text`
  y lista indistinguibles por rango: un `Text` construido en
  runtime fingiría lista).
- PN8: igualdad de lista heterogenea `xs == xs` con `Text` y
  lista en la misma union (mismo motivo al recursar).
- U1 por variable/indice: imprimir un elemento union de mapas
  de distinto stride (`[Text: Int | Real] | [Text: Int]`). El
  literal directo si imprime bien (ruta de literales, PARITY);
  la nota anterior de "basura en silencio" ya no reproduce en
  ninguna forma sondada: o PARITY o rc 2 de compuerta.

Regresiones: `TestDynamicEqualityT0028` (PN5 en CASES;
PN7/PN8/U1-var en HONEST).
