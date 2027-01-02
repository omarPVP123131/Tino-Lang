# T-0028 — Igualdad de uniones dinámicas sin forma estática no compila (rc 2)

- Estado: cerrado (ver Avance)
- Prioridad: media
- Tipo: cobertura
- RFC relacionado: RFC 0002

## Resumen

La igualdad por contenido del compilado despacha por forma estática
(`EqShape`); sin forma conocida rechaza honestamente en compilación:

```tino
main(): none
    print([1, "a"] == [1, "a"])
```
- Compilado: rc 2, `equality of values without a static shape is not
  compiled yet` — Espec: `true`

Igual para la anidada mixta numérica `[1, [2]] == [1.0, [2.0]]` (la plana
numérica `[1, 1.5] == [1.0, 1.5]` sí es MATCH). Cerrar el hueco exige
llevar forma de los valores (tipos de contenedor más ricos en los
operandos o tags de clase por elemento), ya que dos ramas de distinta
clase son indistinguibles en crudo. Ver `ROADMAP.md`, prioridad 2.

## Reproducción

Las dos anteriores.

## Resolución

Pendiente. Brecha de cobertura declarada (rc 2 limpio, nunca salida
falsa).

### Avance: despacho por clase `Mix` y rangos acotados (2026-12-21)

Cerrada la igualdad dinámica escalar+puntero con una sola clase
escalar (`Int | Text`, `Real | Text`, `Bool | Text`, `Int | Bytes`,
también con `none` vía presencia), en escalares y dentro de
contenedores (listas, mapas, structs). Nueva forma `EqShape::Mix`
(escalar, puntero): en runtime se clasifica cada payload por
rango —la misma discriminación de la impresora mixta— y se compara
con las formas de su clase; clases distintas, nunca iguales. El
cruce `Int ~ Bool` sigue la semántica del espec: estricto en la
raíz (`_eq`: `true == 1` es falso) y de Python dentro de
contenedores (`[0] == [false]`, `[1, true] == [true, 1]` son
verdaderos). Casos en `TestDynamicEqualityT0028`.

La discriminación por rangos quedó acotada a punteros legítimos:
rodata entre `.rodata_lo` y `.etext` (un entero con bits en el
código ya no finge puntero) y heap solo por debajo del bump
pointer actual (un entero grande sobre el heap asignado es
escalar). Esto cierra las salidas falsas y el crash de
`[4200000, "a"]` / `[10000000, "a"]` al imprimir, y la misma cota
vale para la igualdad `Mix`, las guardas de forma y los mensajes
de guarda.

Quedan rc 2 honesto (sin salida falsa): uniones de dos ramas
contenedoras de distinta clase (un puntero a lista y uno a texto
son indistinguibles por rango) e imprimir `Int | Bool` (el payload
1 y `true` son el mismo sin un tag de forma booleana). El ticket
sigue abierto por ese residual. (Las de la misma clase cerraron
por fusion; ver la nota 2027-01-01 al final.)

### Avance: igualdad literal con dos clases puntero (PN8 parcial)

Cuando alguna forma contiene `Dyn` y AMBOS operandos del `==`
son literales lista/mapa, la comparacion desciende por posicion
con las formas estaticas de cada subexpresion (como las
impresoras por literal): hojas de distinta clase nunca son
iguales (lo decide `emit_eq_shape`), las tags de presencia
salen de la lista/mapa padre (pareadas o centinela), los mapas
exigen claves constantes sin duplicados (mismo conjunto =
misma comparacion por clave, en cualquier orden). Asi,
`["a", [1]] == ["a", [1]]`, la anidada `[[1, "a"], ["b", [2]]]`
y `["k": "a", "j": [1]] == ["j": [1], "k": "a"]` son PARITY.

Sigue rc 2 honesto todo lo que fluye por variables (la clase
esta en el valor, no en el nodo): `xs = ["a", [1]]; xs == xs`,
y los literales con elementos dinamicos (`[x, 1]` con
`x: Text | [Int]`). Cerrar eso exige tags de clase por
elemento en runtime (ver residual original). El ticket sigue
abierto por ese residual; regresiones en
`TestDynamicEqualityT0028` (casos `dos_clases_*` en paridad y
`literal_con_elemento_dinamico` honesto).

## Nota 2027-01-01 (fusiones de listas y de mapas)

Las uniones de dos ramas contenedoras de la **misma clase**
cerraron por fusion de forma en `eq_shape`
(`merged_list_eq_shape`, `merged_map_eq_shape`): mismo stride
y componentes fusionados con forma cerrable dan una sola forma
`List`/`Map`. Asi, `[["a": 1], ["a": "b"]] == [["a": 1],
["a": "b"]]` es PARITY, igual que PN5 con listas. Quedan
honestos los strides distintos (U1, presencia contra plano,
`Real` pareado contra plano) y las uniones con dos clases
puntero distintas (`Text` y lista: PN7/PN8), que exigen tag de
clase en runtime.

Nota vecina (canales): la aritmetica y los unarios sobre el
`recv` de un canal **inferido** refinado volvieron a ser el
error estatico del espec (`Any cannot be a value of ...`, rc 2
en ambos). `check_block2` ahora solo descarta de la primera
pasada los errores de la compuerta de imprimir `Any` (limitacion
del compilador); los errores del espec sobre `Any` se conservan
aunque la pasada refinada compile. Regresiones en
`TestChannelInference::test_channel_any_arithmetic_static`.

Nota (T-0037): la igualdad de una variable agregada contra si
misma (`xs == xs`, `m == m`, `[x] == [x]` con NaN dentro) es
ahora paridad: el espec compara por identidad de objeto
dentro de contenedores. Variables distintas sin forma
estatica (`xs == ys` con elementos dinamicos) siguen rc 2
honesto. Regresiones en `TestDynamicEqualityT0028`.

## Avance: tag de forma Bool (3) en `Int | Bool` por variable (2026-12-21)

La mezcla escalar `Bool` + numérico ya no comparte tag con el
entero: la forma `Bool` viaja con el tag **3** (0 = `Int`,
1 = `Real`, 2 = ausente), distinta de la ausencia. Con eso,
imprimir, comparar (igualdad estricta en raíz, orden por
payload), guardar con `fit` y copiar entre layouts funcionan
en paridad para valores `Int | Bool` / `Bool | Real` que
fluyen por variables, elementos de lista y valores de mapa:
`x: Int | Bool = true; print(x)` → `true`;
`[1, true, 0, false]` se imprime tal cual;
`m["a"] == 1` con `m: [Text: Int | Bool] = ["a": true]` es
`false`; `xs[0] = true` guarda la forma (el checker marca
`paired` en la asignación por índice/campo para estos
elementos, como ya hacía para `Real`). Los mensajes de
`fit` despachan por el tag también (`value true does not
fit Int`, `TaggedBoolMix` en `plan_guard_printer`), y el
impresor de fallo de `push` despacha el tag 3 como `Bool`.

Dos arreglos de layout que el tag expuso:

- `push` ahora convierte la fuente al layout del **tipo
  resultado** en ambas direcciones: ensancha subiendo tags
  (`push([1], true)` → `[Int | Bool]` pareado; antes salía
  basura rc 0) y estrecha bajándolos ante un mixto plano
  `Real | puntero` (`push([2.5], "x")`). Bajar el tag 1 pasó
  a ser fiel cuando el origen solo porta `Real` (los bits ya
  viajan planos): `copy_intform_risk` ya no dispara por el
  miembro `Real`, y el descarte en runtime acepta el tag 1
  hacia destinos mixtos. La copia plano→pareado sintetiza
  el tag 3 para elementos `Bool` pelones hacia destinos que
  distinguen la forma.
- El arnés de tests borra el ejecutable viejo antes de
  compilar (los `subTest` comparten tempdir; un rc 0 previo
  dejaba un ejecutable rancio que hacía pasar un rc 2
  siguiente como fresco o viceversa).

Regresiones: `imprimir_int_bool_*`, `push_ensancha_a_pareado`,
`conversion_bool_plano_a_mezcla`, `asignar_indice_bool_mezcla`
en `TestDynamicEqualityT0028`; `copia_desde_lista_real` y
`push_desde_real_a_mixta` en `TestMixedRealUnionT0026` (salieron
de los honestos: ahora son paridad).

Residual honesto (sin salida falsa): PN7/PN8/U1 — imprimir e
igualar por variable listas con **dos clases puntero**
(`Text` y lista) o mapas de distinto stride — siguen rc 2:
discriminar dos punteros exige una palabra de clase en el
heap, cambio de layout fuera de este alcance. El ticket
sigue abierto por ese residual.

### Avance: la condición `if`/`while` Bool-mezcla corre la guarda (2026-12-21)

Quitado el rc 2 honesto de las condiciones `Int | Bool`: la
condición ya llevaba `guard = Bool` del checker (`Unknown`),
así que `emit(cond)` corre el fit contra `Bool` por el tag
y falla con el rc 1 del espec (`value 0 does not fit Bool`)
o ramifica por el payload si la forma es `Bool`. Vale para
variables, parámetros, elementos, campos, capturas,
retornos e `if` como expresión, y también en `while`.
Regresiones: `condicion_int_bool` en
`TestDynamicEqualityT0028` y `condicion_*_no_bool` /
`condicion_bucle_entero` en `TestAuditTail`.

### Etapa D2: mapas por variable y de distinto stride imprimen (2026-12-21)

La palabra de clase de un mapa guarda su forma (`5 | id<<8`):
stride y pareados de clave/valor con las impresoras de tag 0,
en la tabla `.MAPSHAPES`. `q_dyn` despacha la clase 5 a
`q_dyn_map`, espejo runtime de `emit_map_printer`. `dyn_printable`
(ambos predicados) admite mapas con clave/valor despachables,
salvo mezclas `Bool`/numericas en la clave (su forma viaja en el
slot, no en la palabra de clase).

Dos hallazgos al cablear: (1) el checker re-tipaba un literal de
mapa pareado hacia union mixta (`[Text: Real] | [Text: Int]`) al
plano uniforme, perdiendo la forma flotante (los bits se
imprimian enteros); ahora un literal ya pareado por su tipo
propio se construye pareado con su forma y la forma viaja en el
objeto. (2) `emit_map_setter` dereferenciaba el nodo `e` crudo,
que en `IndexAssign` es un temporal clonado ya liberado:
puntero colgante latente (nadie lo tocaba); el tipo valor ahora
viaja explicito en el registro del setter.

Regresiones movidas de honestos a paridad:
`imprimir_union_mapas_distinto_stride`, `mapas_distintas_firmas`,
`guarda_con_origen_no_despachable`, `mapas_layout_distinto`.
Suite 404/701, oraculo 89/89.

### Avance: Stage D1 — igualdad dinamica por variable (2026-12-21)

Cerrado el residual: PN7/PN8/U1 comparan por variable con el
comparador dinamico `q_dyn_eq` (y su variante con tag
`q_dyn_eq_t`), que clasifica cada hoja en runtime con la misma
disciplina de rangos de `q_dyn`: escalar (0), clases de heap
1..7 enmascarando el byte bajo de la palabra de clase, y struct
en pila normalizado a clase 4. Text/Bytes delegan en
`r_eq_bytes`; cierres y canales comparan por identidad; listas
planas paso a paso; structs despachan por `ctor_id` (palabra 0)
a un helper por constructor (`q_eqst_<name>`) generado campo a
campo con `q_dyn_eq`/`q_dyn_eq_t` segun la forma declarada;
mapas recuperan su forma de `.MAPSHAPES` (stride, tags de
clave/valor) y buscan cada clave en el otro lado (busqueda
cuadratica, sin ordenar). La compuerta `dyn_eq_ty_ok` decide en
compilacion que tipos admiten el comparador dinamico: Int,
Text, Bytes, rangos y nunca siempre; Bool solo fuera de
contenedor (tag 3 no viaja en slots planos); Real y `none`
solo en slot pareado (con tag); listas y mapas recursivos segun
la pareabilidad declarada de clave/valor; structs nominales y
anonimos registran su helper. Los literales con hojas
dinamicas ahora comparan por posicion con `emit_lit_eq`
cuando cada hoja admite la ruta dinamica (antes rc 2).

Un `Bool` dentro de un contenedor sin forma (p. ej.
`[Int | Bool] | [Text]`) sigue rc 2 honesto: el slot plano no
lleva tag 3 y el espec distingue `True == 1` dentro de listas.
Un NaN distinto por objeto compara desigual en el espec y
igual en el compilado (atajo de identidad por bits), misma
clase de divergencia aceptada que la igualdad estatica de
listas con NaN.

Regresiones: `literal_con_elemento_dinamico` salio de honestos
a paridad; `bool_en_contenedor_dinamico` quedo como unico
honesto de la clase. Suite 404/702, oraculo 89/89.
