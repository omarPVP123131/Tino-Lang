# T-0011 — Anclas de posición distintas en diagnósticos de sentencia

- Estado: abierto
- Prioridad: baja
- Tipo: paridad de diagnósticos
- RFC relacionado: —

## Resumen

En ciertos errores de sentencia, el mensaje y el código de salida son
idénticos entre espec y compilado, pero la columna señalada difiere:

- Expresión como sentencia de tipo ≠ `none`: el compilado apunta al
  inicio de la expresión (`2:5`, tras la indentación); el espec apunta
  a la columna 1 de la línea (`2:1`).
- Valor lineal guardado en una lista: el compilado apunta a la
  variable (`2:5`); el espec, al corchete de la lista (`2:10`).

La paridad estática habitual compara la primera línea del render; el
ancla completa solo se verifica en las pruebas nuevas de stderr
entero (T-0009), donde estos casos quedaron fuera por diseño.

## Reproducción

```tino
main(): none
    xs: [Shared(Int)] = [shared(1)]
```

- Compilado: `error: linear value cannot be stored in a list` en `2:5`
- Espec: mismo error en `2:10`

## Resolución

Pendiente. Decidir el ancla canónica por clase de error (¿inicio de
sentencia, inicio de expresión, nodo culpable?) y alinear ambas
implementaciones. Solo cosmético de diagnóstico: no cambia rc ni
mensaje, pero un dev debe poder confiar en que el subrayado señala lo
mismo en ambos mundos.
