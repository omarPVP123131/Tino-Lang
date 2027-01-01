# T-0036 — `i64::MIN / -1` envolvia en silencio en vez de atrapar overflow

- Estado: cerrado
- Prioridad: alta
- Tipo: bug (salida falsa, rc 0)
- RFC relacionado: RFC 0002 (enteros), espec §overflow

## Resumen

```tino
main(): none
    m = -9223372036854775808
    print(m / -1)
```

- Espec: rc 1, `error: overflow: -9223372036854775808 / -1
  does not fit Int64 (line 3)`.
- Compilado (antes): imprimia `-9223372036854775808`, rc 0.

`emit_idiv` desviaba el caso `MIN / -1` (y `MIN % -1`) del
`idiv` (que trappea) devolviendo `MIN` en la division, bajo el
supuesto de que el espec tambien devuelve `MIN`. Falso: el
cociente matematico es `2^63` y no cabe en `Int64`. El modulo
`MIN % -1 = 0` si cabe y el espec lo acepta (paridad ya).

## Resolución

Cerrado: la division atrapa el caso exacto (`rax == MIN` y
`rcx == -1`, condiciones ya verificadas para desviar del
`idiv`) saltando al fallo de overflow con mensaje constante
del espec (`overflow: -9223372036854775808 / -1 does not fit
Int64 (line N)`, nombre de tamaño segun los tipos, espejo de
`size_fail`), en ambos caminos de emision binop; el modulo
conserva su atajo `0`. Solo firmado: sin signo no aplica.
Regresiones: `TestDivOverflowT0036` (division `MIN/-1`,
modulo, negacion de `MIN`, signos de `/` y `%`, divisor cero).
