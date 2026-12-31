# T-0030 — Igualdad nominal de structs: el flujo por parámetros, ramas y contenedores no se sigue

- Estado: cerrado
- Prioridad: media
- Tipo: paridad
- RFC relacionado: RFC 0004

## Resumen

Desde `cd0473b` la identidad nominal sigue al constructor que construyó
el valor en declaraciones y asignaciones directas (orden de programa).
Quedan fuera de esa aproximación, con salida falsa (rc 0):

```tino
P = (x: Int)
R = P
f(v: R): Bool
    return v == P(x: 1)
main(): none
    print(f(P(x: 1)))
```
- Compilado: `false` — Espec: `true` (el valor llegó construido con `P`)

Igual vía ramas (`if` que asigna en una rama) y vía contenedores
(`xs: [R] = [P(x: 1)]; xs[0] == P(x: 1)`). La solución completa es un
nombre-id en la representación del struct escrito al construir (una
palabra más en el layout), que viajaría con el valor por cualquier
flujo. Ver `ROADMAP.md`, prioridad 2.

## Reproducción

Las tres anteriores.

## Resolución

Cerrado con id nominal en runtime: el layout del struct gana
una palabra 0 con el id del constructor escrito (`ctor_id` en
codegen, espejado el offset en el checker). Ese id viaja con el
valor por parametros, retornos (copia por `emit_copy_to`),
listas, mapas, campos y capturas, y `emit_eq_shape` compara ids
en la palabra 0 antes que los campos: dos valores construidos
con distinto nombre nunca son iguales aunque el flujo estatico
los confunda, y dos del mismo constructor lo son por cualquier
camino. `merge_numeric_shapes` ya no exige el mismo nombre
estatico (la compatibilidad la dan los campos; la identidad, el
id). Regresiones: `TestStructNominalIdT0030` (8 casos de paridad
por tupla completa: parametro, retorno, lista, mapa, campo,
constructor distinto, constructor por alias).
