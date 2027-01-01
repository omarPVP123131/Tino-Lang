# T-0035 — Mensaje de overflow binario imprime `?` con operandos no constantes

- Estado: abierto
- Prioridad: media
- Tipo: bug (texto de error; rc y stdout en paridad)
- RFC relacionado: RFC 0002 (enteros)

## Resumen

```tino
main(): none
    m = -9223372036854775808
    print(0 - m)
```

- Espec: rc 1, `error: overflow: 0 - -9223372036854775808 does
  not fit Int64 (line 3)`.
- Compilado: rc 1, `error: overflow: 0 - ? does not fit Int64
  (line 3)`.

`size_fail` arma el mensaje en tiempo de compilacion con
`const_eval` de los operandos; lo no constante se rinde `?`.
El espec formatea los valores en runtime. rc y stdout si
coinciden; solo difiere el texto del error (paridad de tupla
completa rota en stderr).

## Resolución esperada

Fallo de overflow con operandos formateados en runtime
(impresora registrada estilo pushfail: recibe `a` en un
registro preservado desde el binop y `b` en otro, mas el
operador, el tamaño y la linea), en los sitios que hoy usan
`size_fail` (guarda de tamaño tras `+`/`-`/`*` enteros).
Regresion: `0 - m` y `m + 1` con variables en paridad exacta
de stderr con el espec.
