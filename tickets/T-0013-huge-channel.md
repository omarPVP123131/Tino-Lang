# T-0013 — `channel(cap)` con capacidad enorme segfaultaba al compilado

- Estado: cerrado
- Prioridad: alta
- Tipo: bug
- RFC relacionado: RFC 0007 §2 (canales)

## Resumen

`print(channel(999999999))` terminaba en segfault (`rc=-11`) en el
compilado y en `<channel>` en el espec. La causa: `r_chan_new`
preasignaba `cap*8` bytes de cola con el bump allocator global (heap
fijo de 64 MiB sin chequeo de límites ni de desbordamiento) y
escribía más allá del segmento. El espec es perezoso: `ChanVal(cap)`
con una `deque` que crece al enviar.

## Reproducción

```tino
main(): none
    print(channel(999999999))
```

## Resolución

Commit `f0ebb0f`: la cola nace con como mucho 16 slots en un campo
`alloc` nuevo del encabezado; `r_chan_send` crece el buffer al doble
(tope `cap`) linealizando los valores vivos, y `send`/`recv` indexan
por `alloc`, no por `cap`. Crear el canal ya no asigna según `cap`.

Pruebas: `test_regression_rust.py::TestChannelHuge` (capacidad enorme
solo impresa, crecimiento a 100 con entrega en orden, emisor
bloqueado despertado al recibir).
