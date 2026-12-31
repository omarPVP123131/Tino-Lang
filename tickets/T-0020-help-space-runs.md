# T-0020 — Rachas de espacios dentro de los textos `= help:`/`= note:`

- Estado: cerrado
- Prioridad: baja
- Tipo: paridad de diagnósticos
- RFC relacionado: —

## Resumen

Nueve literales del compilado llevaban el texto partido con una
racha de 14–38 espacios en mitad de la frase (artefacto de un
literal multilínea), visible en el diagnóstico final: ayudas de
`permit`, de retorno de función, de `spawn` (cuatro sitios), del
captura lineal, del error de módulo no-declaraciones y del de
UTF-8. El espec imprime un solo espacio. La primera línea del
diagnóstico coincidía; el texto completo no.

## Resolución

Commit `f0ebb0f`: literales corregidos a un espacio. (El caso de
captura de T-0009 ya se había resuelto colapsando en el render; el
resto quedó al descubierto en esta ronda.)

Pruebas: `test_regression_rust.py::TestDiagnosticosCompletos::
test_permit_sobre_permit_sin_espacios_extra` (stderr completo
idéntico al espec).
