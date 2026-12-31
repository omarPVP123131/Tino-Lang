# T-0027 — Centinela `none`: un valor `0` en un mapa se lee e imprime `none`

- Estado: cerrado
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

**Cerrado con la fase 2:** un `T | none` escalar viaja pareado
`(payload, tag)` con tag de clase 2 (2 = ausente) en variables,
parámetros, retornos, campos de struct, elementos de lista y
valores de mapa. Incluye igualdad con presencia (`x == none`),
aritmética y orden que fallan en runtime con el mensaje del espec
(`'+' needs numbers, got none and Int`; `cannot compare none with
Int`), la guarda runtime al asignar un `none` vivo a un destino sin
`none` (`value none does not fit ...`), las copias entre tipos
declarados con distinta presencia, y una corrección preexistente
del avance de `each` sobre mapas pareados (el fin calculaba 32n en
vez de 24n: segfault al salir del bucle). Quedan fuera, con rc 2
honesto: imprimir uniones mixtas no despachables
(`[Int | Bool | none]`, `[Bool | Real | none]`) — ver T-0029.
Regresiones: `TestScalarPresenceT0027` y `TestMapPresenceT0027`.
Suite completa (367) y corpus oracle (89/89) en verde.

## Reproducción

La anterior; también tras crecer el mapa (con 40 llaves,
`m["k0"]` con valor `0` imprime `none` aunque `m["k39"]` funciona).

## Resolución

**Decisión tomada el 2026-12-21: tags dirigidos por tipo** (RFC 0002
§10; misma decisión que T-0026).

*Fase honesta* (`43e2abc`): `print(m[k])` directo ya distingue el
valor `0`/`false` presente de la clave ausente, porque la lectura del
mapa lleva la presencia explícita al consumidor. Regresión:
`TestMapPresenceT0027`. Sigue pendiente la fase de tags: un opcional
escalar guardado en variable, parámetro o contenedor debe viajar con
su bit de presencia, y hoy no lo hace (p. ej. `y = m["a"]; print(y)`
con valor `0` imprime `none`). El ticket sigue **abierto** hasta esa
fase (RFC 0002 §10, fase 2).
