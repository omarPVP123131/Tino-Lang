# T-0022 — Cobertura: `none` no se puede imprimir en el compilado

- Estado: abierto
- Prioridad: media
- Tipo: cobertura
- RFC relacionado: RFC 0002 (valores)

## Resumen

```tino
main(): none
    print(none)
    print([none, none])
```

- Espec: `none`, `[none, none]`.
- Compilado: rc 2, `the compiler cannot print a value of type none
  yet` (y `none is not compiled yet` al declarar variables `[none]`).

El valor `none` tiene representación trivial en el compilado (un
entero fijo); falta cablearlo en el chequeo de imprimibles, en las
impresoras de lista/struct y en el literal.

## Resolución

Pendiente. Cablear `none` como escalar imprimible (incluidos sus
usos dentro de listas y campos), manteniendo el rechazo honesto
donde hoy aplica para otros tipos sin tag (T-0002).
