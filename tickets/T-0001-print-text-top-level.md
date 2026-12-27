# T-0001 — `print(Text)` top-level: crudo en el compilado, entrecomillado en el espec

- Estado: abierto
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

Pendiente de decisión: qué debe prometer el lenguaje. Cambiar el
compilado altera la salida histórica de todo programa que ya imprima
texto; cambiar el espec redefine el oráculo. Abrir RFC con la decisión
antes de tocar código.
