# T-0031 — `each` anidado: el bucle interno destruye el estado del externo

- Estado: cerrado
- Prioridad: alta
- Tipo: bug (salida falsa, rc 0)
- RFC relacionado: RFC 0003 (`each`)

## Resumen

Un `each` dentro de otro `each` termina el bucle externo tras la
primera pasada: el cursor y el fin del bucle viven en los slots
fijos `frame.lp1`/`frame.lp2`, y el bucle interno los sobrescribe
sin restaurarlos.

```tino
main(): none
    each a in [1, 2]
        each b in [10, 20]
            print(a + b)
```

- Espec: `11, 21, 12, 22` (rc 0).
- Compilado: `11, 21` (rc 0) — salida falsa en silencio.

Variantes con la misma raíz: un acumulador sobre `each` anidado
da `3` en vez de `18`, y un canal de capacidad 2 alimentado por
`each` anidado no se bloquea donde el espec declara deadlock
(la 3ª/4ª pasada nunca ocurre). `each` en `while` y `while` en
`each` funcionan; solo `each` en `each` se pisa los slots.

## Resolución esperada

Al entrar a cada `each`, salvar `lp1`/`lp2` en la pila y
restaurarlos al salir (todas las salidas pasan por `l_done`:
fin natural y `stop`), de modo que el anidamiento sea una
disciplina de pila. Regresiones de paridad: anidado simple,
acumulador, triple anidamiento, `stop`/`skip` internos, y el
caso del canal con deadlock.

## Resolución

Cerrado con salvado/restaurado de `lp1`/`lp2` en la pila de
ejecución al entrar/salir de cada `each` (toda salida pasa por
`l_done`, incluido `stop`; `skip` salta a `l_top` sin tocar la
pila). La disciplina es de pila, asi que el triple anidamiento
y los `stop`/`skip` internos quedan cubiertos. Regresiones:
`TestNestedEachT0031` (12 casos: simple, acumulador, triple,
stop/skip internos y externo, mapa interno, secuencia vacia,
lista pareada `Real`, deadlock de canal en paridad, y los
vecinos `each` en `while` / `while` en `each`).
