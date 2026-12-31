# T-0001 — `print(Text)` top-level: crudo en el compilado, entrecomillado en el espec

- Estado: cerrado
- Prioridad: media
- Tipo: paridad / decisión de lenguaje
- RFC relacionado: pendiente (no tocar sin discusión)

## Resumen

Imprimir un `Text` directamente con `print` produce salidas distintas
según la implementación: el intérprete de referencia lo entrecomilla
(hereda el formato de valor `fmt`), el compilado lo escribe crudo. La
divergencia se propaga a `print` de varios argumentos.

Dentro de estructuras (campos de struct) y de listas, el compilado ya
entrecomilla igual que el espec (corregido en la caza, commit `5d46a4c`).

## Reproducción

```tino
main(): none
    print("casa")
```

- Espec: `"casa"` (con comillas)
- Compilado: `casa` (crudo)

## Resolución

Cerrado en `5f95672`: el compilado entrecomilla el `Text` top-level igual
que el espec (render del RFC 0003 §7), también en `print` de varios
argumentos. La decisión tomada fue alinear el compilado con el oráculo.
Verificado en la auditoría 2026-12-21 (reproducción literal MATCH).
Pruebas: `test_regression_rust.py` (T-0001 en la caza de bugs).
