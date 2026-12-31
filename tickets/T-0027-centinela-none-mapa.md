# T-0027 — Centinela `none`: un valor `0` en un mapa se lee e imprime `none`

- Estado: abierto
- Prioridad: alta
- Tipo: bug
- RFC relacionado: RFC 0004

## Resumen

La ausencia en un mapa y el valor `0` comparten representación (el
centinela 0), así que leer una clave presente con valor 0 produce el
resultado indistinguible de clave ausente, y al imprimirlo con la
impresora `T or none` sale `none`:

```tino
main(): none
    m: [Text: Int] = ["a": 0]
    print(m["a"])
```
- Compilado: `none` — Espec: `0`

El mapa sí contiene la entrada (`print(m)` muestra `["a": 0]`). Es la
clase del centinela de T-0022/`q_opt_<tag>`: sin un bit de presencia no
hay forma de distinguir «valor 0» de «ausente». Afecta a cualquier valor
cuyo crudo sea 0 (p. ej. `false` en `[Text: Bool]`, `none` en
`[Text: T or none]`). Ver `ROADMAP.md`, prioridad 1 (misma decisión que
T-0026).

## Reproducción

La anterior; también tras crecer el mapa (con 40 llaves,
`m["k0"]` con valor `0` imprime `none` aunque `m["k39"]` funciona).

## Resolución

Pendiente de la misma decisión que T-0026 (tags/bit de presencia vs
limitación declarada).
