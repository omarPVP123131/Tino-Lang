# T-0029 — Impresión de uniones no despachables por clase (`[Int | Bool]`, `[Real | Text]`, dos ramas puntero)

- Estado: abierto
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
Pruebas del rechazo actual: `TestAuditoriaCola::test_rechazos_restantes`.
