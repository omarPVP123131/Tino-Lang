# T-0003 — Cobertura del compilado: mapas y `Real` no compilan

- Estado: cerrado
- Prioridad: media
- Tipo: cobertura
- RFC relacionado: — (feature presente en la spec; falta en el compilador)

## Resumen

El intérprete de referencia ejecuta mapas y números `Real`; el
compilador los rechaza con rc 2 y un mensaje honesto («map literals are
not compiled yet»). Es comportamiento defendible (nunca un crash), pero
son dos piezas del lenguaje que un programa real puede necesitar: un
dev que las use descubre que su programa «válido» no compila.

## Reproducción

```tino
main(): none
    print(["b": 2, "a": 1])
```

- Espec: `["b": 2, "a": 1]` (orden de inserción)
- Compilado: error rc 2, `map literals are not compiled yet`

Lo mismo con cualquier literal o valor `Real`, p. ej. `print([2.5])`.

## Resolución

Mapas cerrados antes (`7ed438d`). `Real` cierra el ticket:

- Formato exacto estilo Python con enteros grandes exactos
  (validado contra el espec en 24.489 valores, 0 fallos): el
  formateador vive en `crates/tino-codegen/native/realfmt.c` y entra al binario
  como blob sin dependencias, tras un wrapper que alinea la pila.
- Literales, `+ - * /` SSE2 (división por cero IEEE: `inf`/`nan`),
  `%` exacto vía `FPREM` x87 con ajuste de signo estilo Python
  (por cero: `division by zero`), comparaciones `ucomisd` con NaN
  siempre falso salvo `<>`, y negación por bit de signo.
- El espec conserva la forma del valor (`x: Real = 2` imprime `2`;
  `2.0` imprime `2.0`): sin tags en tiempo de ejecución, el
  compilado guarda el valor crudo y discrimina la forma
  entera/flotante en cada consumidor (impresora `q_real`,
  aritmética, `Neg`, igualdad), guiado por `may_intform` para no
  romper los flotantes puros (`print(0.0)`, `x + 0.0`).
- Igualdad numérica en profundidad: `EqShape::Real`, fusión
  `Int ~ Real` (`[1] == [1.0]`), llaves de mapa `Real` y mixtas, y
  unions numéricas (`Int | Real`) imprimibles en listas, mapas y
  structs. La identidad de struct en la igualdad es nominal.

Residuales conocidos (misma clase que otros tickets, sin tags):
el `+0.0` flotante que pasa por variables se imprime `0`; enteros
de más de 2^53 en contexto `Real` pierden la forma al imprimir;
la igualdad de unions dinámicas no numéricas (`[1, "a"]`) sigue
rc 2 honesto.

Pruebas: `test_regression_rust.py::TestRealT0003` (diez programas
de paridad espec↔compilado); suite completa verde.

Cerrado en `e6ea448`.
