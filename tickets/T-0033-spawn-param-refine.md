# T-0033 — Refinado interprocedural de canales inferidos pasados a parámetros `Chan(T)`

- Estado: cerrado
- Prioridad: media
- Tipo: feature (honestidad -> paridad)
- RFC relacionado: RFC 0007 §2 (canales), T-0025 fase 2

## Resumen

```tino
emisor(c: Chan(Int)): none
    send(c, 3)
main(): none
    c = channel(1)
    spawn emisor(c)
    print(recv(c))
```

- Espec: imprime `3`, rc 0.
- Compilado: rc 2 honesto (`the compiler cannot print a value
  of type Any yet`).

Un canal inferido (`Chan(Any)`) pasado como argumento directo
a un parametro `Chan(T)` declarado (llamada normal, `spawn`, o
via modulo `use`) no se refina: el `recv` del llamante es `Any`
y la compuerta de impresion lo rechaza, aunque el callee solo
puede enviar/recibir el tipo declarado `T` en ese parametro.

## Resolución esperada

Que el refinado de `check_block2` incorpore estos aliases:
si TODOS los call-sites de una funcion con parametro `Chan(T)`
pasan variables de canal inferido del MISMO cuerpo (con los
mismos tipos de envio por canal), el `recv` de esos canales usa
el elemento `T` declarado en la pasada refinada. Con call-sites
heterogeneos, parametros `Any`, valores funcion, o escape del
canal, el comportamiento actual (honesto rc 2) se conserva.
Regresiones: `c_spawn` y el caso via modulo en paridad;
call-sites mixtos/heterogeneos siguen honestos; la suite no
retrocede.

## Resolución

Cerrado: `check_call` registra cada argumento directo que es
una variable de canal inferido hacia un parametro `Chan(T)`
declarado de funcion nombrada (`chan_param_aliases`). En cada
pasada de `check_block2`, `chan_refine_map` incorpora el
elemento declarado `T` al refinado del canal cuando todos los
sitios que recibieron ese canal coinciden en un unico `T` y
cada callee usa ese parametro solo como canal de `send`/`recv`
(verificado syntacticamente sobre el cuerpo del callee con
`chan_var_escapes`; si el callee reenvia el parametro, no hay
refinado). La posicion de argumento a esos parametros deja de
contar como escape (`chan_var_escapes_param`). Cubre llamada
directa, `spawn` y callees de modulo (`use`), tambien sin
envios directos del llamante. Regresiones en
`TestChannelInference`: `canal_via_spawn` y
`canal_via_llamada_directa`/`canal_directo_y_parametro`
(pasan de honestos a paridad), `test_channel_param_refine_
module` (directo y spawn), y honestos `parametro_reenviado`
y `parametros_de_elementos_distintos`.
