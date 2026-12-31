# T-0026 — `Real` sin tags: `+0.0` vía variable imprime `0` y los enteros ≥ 2^53 se reinterpretan como flotante

- Estado: abierto
- Prioridad: alta
- Tipo: paridad
- RFC relacionado: RFC 0002

## Resumen

El espec conserva la forma del valor (`2` imprime `2`, `2.0` imprime
`2.0`); sin tags en runtime el compilado guarda el valor crudo y
discrimina entero/flotante por rango en cada consumidor. Dos casos
quedan fuera del rango de discriminación y salen mal en silencio (rc 0):

```tino
main(): none
    x: Real = 0.0
    print(x)
```
- Compilado: `0` — Espec: `0.0`

```tino
main(): none
    x: Real = 9007199254740993
    print(x)
```
- Compilado: `4.450147717014404e-308` (los bits del entero leídos como
  f64 subnormal) — Espec: `9007199254740993`

Es la misma clase larga de T-0003 (residuales allí documentados).
Sin tags no hay arreglo local: los bits `0` son a la vez el entero `0` y
el flotante `+0.0`, y casi todo f64 normal tiene bits ≥ 2^53. Opciones:
tags en la representación de valores (cambio mayor de ABI interna) o
documentar la limitación en el RFC 0002. Decisión de diseño: ver
`ROADMAP.md`, prioridad 1.

## Reproducción

Las dos anteriores, más las variantes ya conocidas: retorno de `0.0` por
función y `xs: [Real] = [0.0, 1]`. Los literales directos sí son MATCH
(`print(0.0)` → `0.0`).

## Resolución

Pendiente de decisión (tags vs limitación declarada). No tocar código
sin esa discusión.
