# T-0009 — Diagnósticos: falta el `= help:` en `print` de función y sobran espacios en captura

- Estado: cerrado
- Prioridad: baja
- Tipo: paridad de diagnósticos
- RFC relacionado: —

## Resumen

Dos divergencias de texto completo (la primera línea ya coincidía):

1. `print(doble)` (una función sin llamar) en el compilado no incluía
   la línea `= help: call it first or pass a value` que el espec
   agrega, con su tipo interpolado.
2. El help del error de captura lineal en el compilado traía una racha
   de 22 espacios (artefacto de un literal multilínea en Rust), frente
   al texto limpio del espec.

Los diagnósticos son parte de la promesa («cumple lo que promete»):
un código de error igual con ayuda distinta es una promesa a medias.

## Reproducción

```tino
doble(x: Int): Int
    return x * 2
main(): none
    print(doble)
```

## Resolución

Commit `5d46a4c`: línea de ayuda en el rechazo de `print` no
imprimible/función en `check.rs` (con el tipo en el mensaje), y regex
que colapsa la racha de espacios del help de captura. Ambos stderr
completos byte-idénticos al espec.

Pruebas: `pruebas/spec/test_regresion_rust.py::
TestDiagnosticosCompletos` (compara stderr entero, no solo la primera
línea).
