# T-0003 — Cobertura del compilado: mapas y `Real` no compilan

- Estado: abierto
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

Pendiente. Decidir orden (mapas primero: son el contenedor asociativo
del lenguaje; `Real` exige además semántica de formato). Cada pieza
necesita su paso de paridad espec↔compilado como los RFC anteriores.
