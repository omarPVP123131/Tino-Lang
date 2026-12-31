# T-0030 — Igualdad nominal de structs: el flujo por parámetros, ramas y contenedores no se sigue

- Estado: abierto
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

Pendiente. La aproximación actual cubre declaración/asignación directa
y copia variable a variable (ver `eq_shape_var` en codegen).
