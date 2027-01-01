# T-0034 — Mutación por rutas a través de contenedores construidos aliasa en vez de copiar

- Estado: cerrado
- Prioridad: alta
- Tipo: bug (salida falsa, rc 0)
- RFC relacionado: RFC 0002 (layouts), RFC 0003

## Resumen

El espec tiene semántica de valor: asignaciones, argumentos y
retornos copian en profundidad, y mutar por una ruta
(`outer[0][0] = 99`, `m["a"] = 99`) no afecta a otras variables
que compartan el objeto. El compilado copia al asignar/leer
(verificado: `b = a`, `x = outer[0]`, parámetros `change` y
retornos ya dan paridad), pero:

1. La construcción de literales embebe el puntero del elemento
   sin copiar (`outer = [inner]`, `outer = [m]`), y
2. la mutación por rutas modifica el heap in-place, así que la
   mutación de cualquier alias es visible en los demás.

```tino
main(): none
    inner = [1, 2]
    outer = [inner]
    inner[0] = 99
    print(outer[0][0])
```

- Espec: `1` (rc 0). Compilado: `99` (rc 0) — salida falsa.

Variantes divergentes: `outer[0][0] = 7` visible en `inner`,
mapa dentro de lista (`outer[0]["a"]`), anidamiento profundo
(`[[1]]`), y por la sonda de `push` (funcional en ambos).

## Resolución esperada

Mutación con copia de ruta en la emisión de `Assign`:
al bajar por cada paso (índice/campo) se copia superficialmente
el contenedor, se desciende por la copia, el valor se guarda en
la copia más profunda y cada padre actualizado se escribe de
vuelta hasta la variable raíz. Confronta con la semántica del
espec en: literal simple, ruta por lista, ruta por mapa, ruta
por campo de registro, rutas profundas (3 niveles), lista
pareada (`[Bool|none]`), y los vecinos que ya dan paridad
(asignación, lectura-alias, parámetro `change`, retorno).

## Resolución

Cerrado con copia privada en las fronteras que compartian
heap (sin tocar la emision de rutas, que ya copiaba al guardar
en plano y en mapa): elementos no frescos de literales de
lista y valores de literales de mapa (caminos normal y con
chequeo por elemento), campos de registro `Ctor` (la condicion
de copia ahora incluye `!is_fresh`, no solo conversion de
layout), la hoja pareada de `Assign` (`xs[i] = v` sobre lista
pareada), ambos argumentos de `push`, y —via el helper
`emit_private_copy` con despacho centinela para uniones— las
fronteras donde el valor viene de una union (`[Int]|none` de
una lectura de mapa): `VarDecl`, asignacion de variable,
retornos explicito e implicitos, argumento a parametro
`change` sin `change` en la llamada, y capturas de closures.
La condicion de copia en `VarDecl`/asignacion ahora mira
tambien el tipo destino (antes solo el origen, falso para
uniones). Regresiones: `TestValueSemanticsT0034` (14 casos).

Nota de residual (misma clase, acotada): cuando la conversion
embebida descartaria tags (lista pareada -> destino plano, p.
ej. `[Real]` hacia `[[Int]]`), la copia en el literal se omite
a proposito (`copy_drops_tags`): copiar convertiria con rc 2
donde la guarda del destino ya decide como el espec (rc 1
`does not fit`, o bits enteros validos). En ese rincón la
mutacion in-place de la fuente puede verse en el contenedor
_destino, como antes de este arreglo; privatizarlo exigiría
conversion elemento a elemento consciente de la forma, fuera
de alcance aqui.
