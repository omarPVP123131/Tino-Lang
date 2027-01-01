# T-0035 — Mensaje de overflow binario imprime `?` con operandos no constantes

- Estado: cerrado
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
- Compilado (antes): rc 1, `error: overflow: 0 - ? does not fit
  Int64 (line 3)`.

`size_fail` armaba el mensaje en tiempo de compilacion con
`const_eval` de los operandos; lo no constante se rendia `?`.
El espec formatea los valores en runtime.

## Resolución

Cerrado: cuando algun operando no es constante, el binop
entero apila `a` (`rax`) y `b` (`rcx`) antes de la operacion
(`[rsp] = b`, `[rsp+8] = a`) y la guarda salta a un bloque de
fallo dedicado (`Fail::ovf`) que escribe en stderr
`error: overflow: ` + `a` + ` op ` + `b` + ` does not fit
<size> (line N)` formateando enteros en runtime (`q_int_err`,
gemela de `q_int` con fd 2 y sin salto, registrada como las
impresoras `pushfail`). El camino feliz descarta las copias
(pop rcx + add rsp,8) en `emit_size_guard`; con ambos
operandos constantes se conserva el mensaje constante exacto.
Vale para la guarda `jo` de 64 bits y para los limites de
tamaños menores. Regresiones: `TestOverflowMsgT0035` (`0 - m`,
`m + 1`, `m * 2`, ambas variables, mezcla constante/variable,
resultado de llamada, underflow, dentro de funcion, stdout
previo, anidado sin overflow, constantes intactas), todas en
paridad de tupla completa con el espec.
