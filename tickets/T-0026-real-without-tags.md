# T-0026 — `Real` sin tags: `+0.0` vía variable imprime `0` y los enteros ≥ 2^53 se reinterpretan como flotante

- Estado: cerrado
- Prioridad: alta
- Tipo: paridad
- RFC relacionado: RFC 0002

## Resumen

El espec conserva la forma del valor (`2` imprime `2`, `2.0` imprime
`2.0`); sin tags en runtime el compilado guarda el valor crudo y
discrimina entero/flotante por rango en cada consumidor. Dos casos
quedan fuera del rango de discriminación y salen mal en silencio (rc 0):

```tino
main(): none
    x: Real = 0.0
    print(x)
```
- Compilado: `0` — Espec: `0.0`

```tino
main(): none
    x: Real = 9007199254740993
    print(x)
```
- Compilado: `4.450147717014404e-308` (los bits del entero leídos como
  f64 subnormal) — Espec: `9007199254740993`

Es la misma clase larga de T-0003 (residuales allí documentados).
Sin tags no hay arreglo local: los bits `0` son a la vez el entero `0` y
el flotante `+0.0`, y casi todo f64 normal tiene bits ≥ 2^53. Opciones:
tags en la representación de valores (cambio mayor de ABI interna) o
documentar la limitación en el RFC 0002. Decisión de diseño: ver
`ROADMAP.md`, prioridad 1.

## Reproducción

Las dos anteriores, más las variantes ya conocidas: retorno de `0.0` por
función y `xs: [Real] = [0.0, 1]`. Los literales directos sí son MATCH
(`print(0.0)` → `0.0`).

## Resolución

**Decisión tomada el 2026-12-21: tags dirigidos por tipo** (RFC 0002
§10; descarta la limitación declarada y el cambio de semántica).

*Fase honesta* (`1fe51bf`): análisis estático de forma numérica por
variable (punto fijo en el pre-paso) y por retorno de función. Los
casos demostrables ya son paridad: `x: Real = 0.0` imprime `0.0`
(antes `0`), `x: Real = 9007199254740993` imprime el entero (antes un
f64 subnormal), y lo mismo vía retorno de función. Regresión:
`TestNumericFormT0026`. Los flujos de forma desconocida (parámetros,
elementos de contenedores leídos por la impresora anidada, asignaciones
mixtas en bucles) conservan la discriminación por rango heredada y
siguen pudiendo salir falsos en los extremos (`+0.0`, subnormales,
enteros ≥ 2^53): eso lo cierra la fase de tags del RFC 0002 §10.
El ticket sigue **abierto** hasta esa fase.

### Avance: listas pareadas (C1)

Listas `[Real]` exactas (también vía alias y `Where`) con paso 16
(payload, tag) por elemento: literal por contexto (`retype_to` +
`src_ty` de doble pista), lectura indexada, `push`, `each`,
asignación indexada, copia, impresoras con despacho por tag e
igualdad saltando tags. Las uniones no puras conservan la lista
plana `p_list_rp`. Regresiones en `TestRealT0003`. Commits
`d91a952` y `f0a6f6b`.

### Avance: mapas pareados y presencia en igualdad

Mapas de valor `Real` exacto (`[K: Real]`, también vía alias y
`Where`) con paso 24 `(clave, payload, tag)` por entrada; tag 2 =
clave ausente. El setter pareado (`q_mapset_<ktag>rp`) recibe el
tag en `rcx`; `emit_map_get` deja payload en `rax` y tag en `rcx`
(tag en `[entrada+8]`); impresora con despacho por tag; copia,
igualdad, guardas (`emit_fits_h` por layout) y `each` caminan a
paso 24. La lectura indexada marca `paired` también sobre listas
de elemento alias-de-Real y valores de mapa.

Dos correcciones de transporte que el frente destapó: el binder
asigna slot de tag también en el brazo `Assign` (la declaración
inferida `y = expr` sin declarar antes no pasaba por `VarDecl` y
perdía la presencia al imprimir), y la igualdad escalar `==`/`<>`
con un lado `Real or none` usa una ruta con presencia
(`emit_eq_presence`): ausente solo es igual a ausente, el literal
`none` cuenta como ausente estático, y con ambos presentes la
conversión numérica va por tag dinámico cuando un lado es lectura
indexada pareada (la heurística por rango confundía el entero
crudo 9007199254740993 con bits f64). De paso, `emit_fits_h`
cortocircuita por clase estática incompatible (`[Text: Real] =
[]` falla con el mensaje de la espec en vez de recorrer la lista
vacía como mapa).

Regresiones: `TestPairedMapsT0026`. Suite completa y corpus
oracle en verde a la fecha del commit. Sigue abierta: campos
struct `Real`, capturas de literales funcionales, alcance de las
uniones `[Int | Real]` (ver T-0029) y `spawn` con `Real` (rc 2
honesto vigente).

### Avance: structs con campo `Real` pareado

Campo `Real` exacto de struct (también vía alias y `Where`):
layout `(payload, tag)` de 16 bytes en la región de pila del
constructor (`struct_layout` en codegen; el checker anota
`off`/`paired` en `TargetStep::Field`). Constructor, lectura de
campo (tag en `rcx`, como las lecturas indexadas pareadas),
asignación de campo, impresora (despacho por tag), copia e
igualdad de structs (formas con bandera pareada; conversión por
tag) usan el mismo layout. La igualdad escalar suma las
lecturas pareadas (indexadas o de campo) a la ruta con tag
dinámico. Regresiones: `TestStructsT0026`.

### Avance: aritmetica y comparaciones sobre lecturas pareadas

Un `Bin` aritmetico o de orden con un operando de lectura
pareada (elemento indexado de lista `[Real]` exacta o campo
`Real` exacto de struct) emitia los operandos sin tag y
convertia por rango: `xs[0] + 0.0` con `xs[0]` entero crudo de
9007199254740993 imprimia el subnormal de sus bits. Ahora el
brazo `Bin` usa un carrier con tags (`emit_operands_with_tags`:
payload+tag a la pila, tags en r9/r8 tras recoger) y la
conversion/decision de forma va por tag (`load_num_xmm{0,1}t`,
rama pareada de `emit_float_arith`, `emit_float_cmp_tagged`);
sin puerta numerica se delega en `binop` tal cual. El carrier
comparte la maquinaria con la igualdad con presencia.
Regresiones: `TestBinTaggedT0026`.

### Avance: capturas fnlit con tag (y propagacion de refs anidadas)

El objeto cierre lleva ahora una region de tags tras los
valores (`8 + 8*n` por captura): al crear el fnlit se copia el
payload (y el tag si la captura es `Real` exacto o `Real or
none`, por clase del tipo anotado por el checker en `cap_ty`)
desde el slot de tag exterior o desde la region de tags del
cierre exterior. La lectura de una captura con tag deja el tag
en rcx (entra en `presence_tagged_reg`, `rcx_tagged` y en las
puertas de `Bin` via `cap_tagged_var`), la asignacion dentro
del literal escribe payload y tag en la copia capturada, y los
agregados capturados se copian en profundidad (foto del espec:
`xs[1] = 2.5` dentro no toca el exterior). De paso se arreglan
dos bugs preexistentes que enmascaraban el frente: el checker
tomaba `env.refs` dos veces en `check_fnlit` y perdia las
referencias de fnlits anidados (una variable capturada solo por
el interno no entraba en las capturas del externo), y
`collect_fnlits` no descendia a los cuerpos (los fnlit anidados
no se emitian: `label sin marcar`). El binder anota `cap_idx`
tambien en destinos de `Assign`. Regresiones: `TestCapturesT0026`.

### Avance: uniones numericas con `Real` y copia con conversion

Las uniones numericas con `Real` (`Int | Real`, tambien `Real or
none` como elemento) viajan pareadas igual que el `Real` exacto:
el checker marca `paired` en elementos de lista y valores de
mapa con `is_paired_elem_ty` (admite la rama `none`) y en campos
de struct con `is_paired_field_ty` (sin `none`); codegen espeja
con `elem_paired`/`field_paired`/`needs_form_tag`, clase de tag 2
para uniones con `Real` (1 = solo forma), literal `none` con tag
2 estatico e impresoras pareadas que despachan `none` en tag 2.
Los slots de tag de escalares (parametros y locales) se reservan
tambien para estos tipos, y `Ctx` lleva el tipo de retorno
(`ret_ty`) para las copias de salida.

`emit_copy` pasa a `emit_copy_to(src, dst)`: cuando el layout
difiere (plano vs pareado) la copia convierte stride y crea los
tags (0) en destino pareado desde origen plano. Se aplica en
declaraciones, asignaciones (raiz, mapa y anidadas; el destino
sale del tipo declarado registrado en el binder, `var_tys`/
`cap_tys`), constructores por campo, retornos explicitos e
implicitos y argumentos a funciones del usuario. `emit_fits_h`
rechaza una forma flotante viva hacia un destino que solo admite
formas enteras (`[Real]` nunca cabe en `[Int]`).

Las uniones de listas (o de mapas, como valores) con ramas de
pareado mixto (`[Int] | [Int | Real]` como elemento) se leen con
impresora plana, asi que sus literales se construyen planos
uniformes: `retype_to` anota la union en destino declarado y la
inferencia fuerza `force_flat_literal` (el elemento pareado se
sustituye por `Int`, conservando `src_ty`) sobre los elementos
del literal, recursivo a literales anidados y colas de `if`/
`cases`. Regresiones: `TestNumericUnionsT0026`.

Queda fuera (preexistente, ver T-0029): imprimir una union de
mapas (`[["a": 1, "b": 2.5], ["a": 1]]`) no despacha en el
impresor y sale basura en silencio. Siguen abiertos en este
ticket: `spawn` con `Real` (rc 2 honesto vigente) y el
writeback de `change` con tag (retirado deliberadamente: la
vista `change` puede apuntar a heap o captura sin slot de tag).
La impresion de uniones no despachables (`[Real | Text]`) sigue
en T-0029.

### Avance: auditoria de cierre de flujos (2026-12-31)

Auditoria completa de los flujos `Real` (30+ sondas espec vs
compilador): los dos repros originales ya son paridad. Cinco
clusters salian falsos en silencio (rc 0) y quedan cerrados:

1. **Orden e igualdad exactas.** Convertir ambos lados a `double`
   redondeaba enteros >= 2^53 (`9007199254740993 > 9007199254740992`
   daba `false`; `==` daba `true`). Ahora `emit_float_cmp_tagged`
   clasifica cada operando (`cmp_form`: estatico entero/float,
   dinamico por tag, ambiguo) y compara exacto como el espec:
   ambas formas enteras, como enteros; mezcla entero/float, sin
   redondear el entero (`emit_exact_mixed`: NaN, cotas +-2^63,
   truncamiento exacto y fraccion); ambas float, `ucomisd`. La
   igualdad sigue la promocion del espec (alguna forma float =>
   compara en float; ambas enteras => entera exacta, atajo en
   `emit_eq_presence`). El orden estatico numerico (p. ej.
   literales `9007199254740993 > 9007199254740992.0`) entra en la
   ruta etiquetada, y la ruta exige clase numerica tambien para
   uniones con `Real` (`num_kind_eff`). De paso: el candidato de
   una guarda `where` vive en `r9` y un predicado por la ruta
   etiquetada lo pisaba (`pop_operands_with_tags`); `emit_fits_h`
   ahora preserva `r9` alrededor del predicado.
2. **`change` escribe el tag de vuelta.** El writeback solo
   copiaba el payload: asignar `0.0` sobre una variable con un
   entero grande imprimia `0`. Como `change` solo admite una
   variable desnuda y el binder deja el slot de tag tras el
   payload (`[ptr-8]`), `emit_writeback` escribe tambien el tag
   cuando el parametro lo lleva; el epilogo preserva `rcx` (el
   tag de retorno viajaba ahi y el writeback lo usaba de scratch:
   `lee(change x): Real` devolvia la forma vieja). El sitio de
   llamada rechaza con rc 2 honesto el `change` etiquetado sobre
   capturas o variables sin slot adyacente.
3. **Claves de mapa con forma `Real`: rc 2 honesto.** La clave
   viaja plana y la impresion/render la discriminaba por rango
   (`0.0` salia como `0`; en `[Int | Real: Text]` un entero grande
   salia como f64 subnormal). `printable`/`printable_arg` dejan
   de imprimir esas claves; los lookups y la igualdad ya eran
   correctos.
4. ~~**Canales de escalares con tag**~~ CERRADO (ver avance al
   final): el bloque de canal crece a 80 bytes con una cola de
   tags paralela y `send`/`recv` llevan el tag en `rcx`.

Regresiones: `TestExactCompareT0026` (21 paridad + 6 rc 2
honestos). Suite 377 y oracle 89/89 en verde; barrido de sondas
sin salida falsa salvo el residual 1.

Residuos que mantienen el ticket abierto:

1. ~~**Predicados `where` con candidatos >= 2^53**~~ CERRADO
   (ver avance al final): el tag del candidato viaja en `rcx`,
   se aparta en slots del marco (`cand_tag`/`pred_tag`) por
   todas las entradas de `emit_fits_h` y las comparaciones del
   predicado discriminan por forma real; los brazos contenedores
   pasan el tag del elemento/campo/valor.
2. ~~Payloads de canal etiquetados~~ CERRADO (ver avance al
   final).
3. ~~Impresion de mapas con clave de forma `Real`~~ CERRADO
   (ver avance al final): la entrada lleva tag de clave cuando
   la clave es `Real` exacto o union numerica con `Real` sin
   `none`.
4. ~~`change` sobre capturas etiquetadas~~ CERRADO (ver
   avance al final): par temporal [tag][payload] en el
   sitio de llamada y copia de vuelta a la captura.
5. ~~Literal `-9223372036854775808`~~ CERRADO (ver avance al
   final): el espec lo acepta (es el unico literal fuera del
   rango simetrico que cabe en Int64).
6. ~~Cosmetico: el diagnostico de `change xs[0]` subraya 2
   caracteres donde el espec subraya 1~~ CERRADO: el parser
   usa longitud 1 en ese error, como el espec.

### Avance: plomeria del tag en predicados `where` (2026-12-31)

Cerrado el residual 1. Convencion: el tag de forma del candidato
viaja en `rcx` a la entrada de `emit_guard`/`emit_fits_h` (los
llamadores lo normalizan con `emit_tag_for` o
`emit_range_tag_rcx`); `emit_fits_h` lo aparta en el slot
`cand_tag` del marco, las ramas de union/inter lo restauran
antes de la segunda rama, y el brazo `Where` copia
`cand_tag -> pred_tag` ANTES del fits base (que pisa `cand_tag`
con tags de elementos) y preserva tag y candidato a traves de
la emision del predicado (`push [pred_tag]` / `push r9`). Dentro
del predicado, la variable ligadora y su negacion leen el tag
de `pred_tag` (ruta `emit_bin_tagged` / `emit_operands_with_tags`
/ `emit_eq_presence`). Los brazos lista/mapa/struct cargan el
tag del elemento/valor/campo (layout pareado) o un tag por rango
(sin tag) en `rcx` antes de recursar; lo mismo en colas de canal
y handles `Shared`/`Permit`. El marco reserva dos slots fijos
(`cand_tag=-112`, `pred_tag=-120`) y los locales empiezan en
`-136`.

Verificado: `x > 9007199254740992` acepta 9007199254740993
(literal, variable, parametro via llamada, binario, lista, mapa,
struct, asignacion, `in`) y rechaza por la frontera en el otro
sentido (`x < 9007199254740992`, igualdad, `-x`); regresiones en
`TestExactCompareT0026` (19 casos nuevos: 40 paridad + 6 rc 2).
Suite 377 / 377 subtests y oracle 89/89 en verde; el barrido ya
no muestra la falsa aceptacion `q39b`.

Residuos nuevos que mantienen el ticket abierto:

7. ~~**Fits escalares ciegos a la forma (salida falsa)**~~ CERRADO
   (ver avance al final): los
   brazos `Int`/`Bool`/`Text`/`Bytes` de `emit_fits_h` devuelven
   "pertenece" sin pista de clase mixta, confiando en el chequeo
   estatico; un valor float-form llega a variables `Int` y
   listas `[Bool]` sin guarda (`x: Real = 1.5` cabe en
   `y: Int = x` y se imprime `1.5`; `[1.5]` cabe en
   `[Int | Text]`). El checker deja pasar `Int <- Real`
   (subconjunto numerico) delegando en el tag: hay que usarlo
   en los fits (`cand_tag` ya viaja a la entrada).
8. ~~**Impresion de uniones mixtas con `Real` (salida falsa)**~~ CERRADO
   (ver avance al final):
   `Real | Text` viaja plano (sin tag); el printer mixto usa
   `q_real_f` por clase y un entero >= 2^53 se imprime como
   double subnormal (`y: Real | Text = 9007199254740993` imprime
   `4.450147717014404e-308`). Igual en elementos de lista/mapa,
   campos y retornos. Cerrar exige tag de forma en la
   representacion mixta (RFC) o rc 2 honesto interino.

### Avance: fits por forma y mensajes exactos (2026-12-31)

Cerrado el residual 7. `emit_fits_h` abre con un pre-chequeo
por el tag del candidato (`cand_tag`): un float-form (1) o un
ausente (2) nunca pertenece a `Int`/`Bool`/`Text`/`Bytes` ni a
tipos puntero, y un ausente tampoco a `Real`; el brazo `Bool`
exige payload 0..1 y el de rango acepta un flotante entero
exacto (convertir/comparar/volver a convertir con SSE, `jp`
rechaza NaN). La guarda estatica `literal_float_disjoint`
rechaza literales flotantes en destinos que nunca los admiten
(su mensaje lo imprime una impresora a medida por elemento,
`q_litlst*`, con la forma estatica de cada elemento del
literal: `[0.0]`, `[1.5]`, no los bits). El tipo para imprimir
al candidato lo da `guard_print_ty` (el tipo propio del nodo
si es `Real`/union numerica/`Range`, porque `retype_to` puede
injektar `src_ty` contra el destino: `Int | none` para un
`m["a"]` Real), y el mensaje discrimina por tag (`q_real_t`:
2 none, 0 entero, 1 flotante; sin rango), con el tag del
candidato recomputado en el sitio del mensaje (forma estatica,
slot de la variable, `cand_tag` si viajo en `rcx`, o rango en
ultimo caso). `value_disjoint` completo: `none` disjunto si el
destino no admite `none` (salvo `Any`), `Real`/`Int` contra
rango por entero exacto y bordes, `Real` contra `Text`/`Bytes`.
Los sitios de copia tras la guarda saltan la conversion cuando
la guarda es siempre falsa (`guard_always_fails`): la copia es
inalcanzable y el rc 1 exacto del espec se conserva.

La impresion anidada de `Range` usa `q_real` (discriminante
por rango): `[2.0]` en `[0..10]` imprime flotante, no bits. Un
entero >= 2^53 dentro de un rango impreso anidado se leeria
como flotante (misma limitacion del discriminante; en
escalares el slot de tag lo resuelve).

Regresiones: `TestFitsFormsT0026` (13 rc 1 exactos, 2 paridad
rc 0, 5 rc 2 honestos). Suite 380 / 397 subtests y oracle
89/89 en verde.

Residuo nuevo que mantiene el ticket abierto:

9. **Presencia en contenedores (claves y centinelas)**:
   CERRADO en lo que no exige cambio de representacion: las
   claves `T | none` de mapa van pareadas (ktag 2 = ausente,
   como la forma del residual 3), los elementos/valores/
   campos centinela (`Text | none` y demas puntero|none sin
   parear) ya no se imprimen `0` (el payload 0 es la
   ausencia), y la igualdad de contenedores con presencia
   compara por tag (`EqShape::Pres`). Queda abierto, rc 2
   honesto: la conversion de copia pareado -> plano
   (`[Int | none] -> [Int]`, `[Int | none: _] -> [Int: _]`),
   que el espec acepta conservando el valor y que exige
   parear por el tipo origen o convertir en la copia
   (cambio de representacion, RFC).

### Avance: uniones mixtas con `Real` etiquetadas (2026-12-31)

Cerrado el residual 8. `mixed_real_ptr` reconoce la union con
`Real` como unico miembro escalar y exactamente una rama
puntero; esas uniones llevan slot de tag en escalares
(`needs_form_tag`): locales, parametros (incluido `spawn`) y
retornos viajan con tag, y la impresion despacha primero por
clase (la rama puntero no necesita tag) y el escalar por el
tag (`emit_print_mixed_real`, tambien en los literales
directos de `print([...])`). El mensaje de la guarda usa
`TaggedMixed` con la misma doble discriminacion y el tag del
candidato recomputado en el sitio (forma estatica, slot o
`cand_tag`). Los fits `Int`/`Text`/`Bytes` con pista mixta
clasifican por rangos de puntero validos
(`emit_ptr_class_jump`) en vez del corte unico en `BASE`: un
entero etiquetado >= 2^53 cabe en `Int` y no cuela como
`Text`, y el brazo `Real` acepta por tag flotante. En
contenedores sin parear no hay hueco para el tag: lo flotante
y lo puntero quedan en paridad y el entero es rc 2 honesto
en la construccion (elemento de lista/mapa, campo de struct,
clave de mapa), en la asignacion por camino y en la copia con
conversion (`[Real] -> [Real | Text]` pierde los tags);
`Chan(Real | Text)` cae en la compuerta de canales
etiquetados (rc 2). Regresiones: `TestMixedRealUnionT0026`
(3 rc 1 exactos, 10 paridad rc 0, 9 rc 2 honestos); el
barrido runner42 queda 21/21.

### Avance: literal Int64 min (2026-12-31)

Cerrado el residual 5. El lexer emite la magnitud 2^63 como
`Tok::Int(i64::MIN)` (marcador; el `as` desde i128 envuelve) y
el parser la pliega bajo un menos unario, con parentesis
opcionales pero sin contenido extra (`-9223372036854775808`,
`-(9223372036854775808)`): el nodo resultante es el literal
`Int(i64::MIN)`, indistinguible de uno escrito por aritmetica,
asi que tipado, guardas, mensajes y la plegada de rangos lo
ven igual. En cualquier otro sitio (primario pelon `922337...`,
cotas de tipo `lo..hi`) el marcador se rechaza con el mismo
error `integer literal out of range` (rc 2) de antes. La doble
negacion no pliega dos veces: `--9223372036854775808` es
`Neg(Int64 min)` y desborda en runtime con el mensaje exacto
del espec, igual que `x - 1` y `5 - -9223372036854775808`.
Quedan fuera (bigint del espec, sin representacion en 64
bits): el positivo pelon y magnitudes mayores, rc 2.
Regresiones en `TestLiteralsAndDepth::test_int64_min_literal`
(7 casos en paridad exacta de tupla, incluidos los dos
errores de desborde) y el positivo sale de la lista de fuera
de rango. Suite 384 / 425 subtests y oracle 89/89 en verde.

### Avance: caret del diagnostico de `change` (2026-12-31)

Cerrado el residual 6. El sitio del parser construia el error
con `err_here` (largo del token: 2 carets para `xs`); el espec
fija longitud 1 explicita en el raise. Ahora el sitio arma el
`StaticError` con `length: 1` (el espejo del checker ya lo
hacia). Verificado byte a byte contra el espec en
`xs[0]`, `p.x`, `3` y un nombre largo. Regresion:
`TestLiteralsAndDepth::test_caret_change_no_variable`
(stderr exacto, rc 2 en ambos).

### Avance: `change` sobre capturas etiquetadas (2026-12-31)

Cerrado el residual 4. El regreso de `change` escribe el tag
en `[ptr-8]`, asi que el puntero pasado a una captura etiquetada
apunta a un par temporal `[tag][payload]` reservado en la pila
del llamador DEBAJO de la region de punteros `change` (el
`disp` que el callee usa para sus punteros no cuenta ese hueco)
y, tras la llamada, payload y tag se copian de vuelta a la
captura (payload siempre; tag solo si la captura lleva region
de tags). La copia de vuelta salva `rax` (el valor de retorno)
y `rcx` (su tag, que el consumidor lee despues de la llamada:
`print(lee(change y))` conserva la forma del retorno). La foto
del espec se respeta: adentro del closure se ve el valor
escrito y afuera no. Vale para almacen de captura anidada
(captura de captura), presencia (`Int | none` -> `none`,
tag 2 de vuelta) y mixtas con `Real`. Sigue rc 2 la variable
local etiquetada por el parametro pero SIN slot de tag
adyacente (sin sitio donde el regreso deje el tag).
Regresiones: `change_captura` pasa de honesto a paridad en
`TestExactCompareT0026`, mas cinco paridades nuevas
(presencia, mixta, doble argumento en orden cruzado, tag de
retorno y captura anidada).

### Avance: payloads de canal etiquetados (2026-12-31)

Cerrado el residual 2. El bloque de canal crece de 72 a 80 bytes
con una cola de tags paralela a la de valores (offset 72): el
enqueue guarda (valor, tag) en slots gemelos, el crecimiento de
la cola copia ambas, y los caminos de cita directa guardan el
tag en el offset 104 libre del encabezado de tarea (handoff al
receptor que espera, pending del emisor bloqueado, y el
desencolado al despertar a un emisor). `r_chan_new_t` crea el
canal y reserva la cola de tags; se usa SIEMPRE porque el nodo
`channel()` tipa `Chan(Any)` y el tipo destino (declarado,
inferido, parametro o retorno) no se ve en el sitio de creacion:
el coste es un arreglo de `alloc*8` bytes. `recv` devuelve el
tag en `rcx`, asi que imprimir o asignar el `recv` conserva la
forma igual que una llamada etiquetada.

Dos ajustes de soporte: `emit_tag_for` consulta primero el slot
de tag de la variable origen (un parametro `Int | none` tiene
forma estatica `Int` pero su tag en runtime es 2: la ausencia se
perdia al enviar); y `rcx_tagged` recupera la presencia de un
`recv` desde el tipo elemento del canal (el checker desnuda la
presencia del nodo `recv`: `ty()` queda `Int`). El escaneo de
la cola en guardias lee los tags guardados: la conversion
`Chan(Real) -> Chan(Int)` acepta si los valores encolados caben
como `Int` y falla con el mensaje del espec si hay forma float.

Verificado byte a byte contra el espec: bufferizado (cap 1 con
`9007199254740993`, `0.0`, `3`), cita en ambos ordenes (emisor
bloqueado y receptor bloqueado), crecimiento con wraparound
(cabeza distinta de cero al crecer), reenvio `recv -> send`,
presencia por parametro de `spawn` (valores `5` y `none`),
mixta `Real | Text`, y conversion de canal en ambos sentidos.
Regresiones: `chan_real`, `chan_union` y `chan_presencia`
pasan de honesto a paridad en `TestExactCompareT0026`, mas
cuatro paridades nuevas (`chan_rendez`, `chan_conv_ok`,
`chan_conv_fallo`, `chan_presencia_var`).

Fuera de alcance, sin cambio: imprimir el `recv` de un canal
inferido (`x = channel(1)`) sigue rc 2 por la compuerta del
checker de imprimir `Any` (los tags ya viajan en runtime para
cuando se levante). Hueco adyacente CERRADO: asignar el retorno guardado de
una llamada de presencia a una variable (`g: Int | none = f()`)
perdia el tag (imprimia `0`). Causa: `rcx_tagged` exigia
`guard.is_none()` para confiar en el tag de retorno que viaja
en `rcx`, y `emit_tag_for` (que tambien normaliza en
`emit_guard`) recomputaba el tag por rango. Ahora un retorno
de presencia manda en `rcx` aun con guarda adjunta, y
`presence_tagged_reg` gana brazo Call: la guarda contra `Int`
deja de aceptar el `none` y el mensaje imprime `none`
(`value none does not fit Int`); `f() == none` tambien compara
por presencia. Seis casos nuevos en `TestScalarPresenceT0027`.

### Avance: claves de mapa etiquetadas (2026-12-31)

Cerrado el residual 3. La entrada de mapa generaliza el
pareado unico a dos flags independientes: `[clave][valor]
([tag_valor])([tag_clave])`, con paso 16/24/24/32 segun
(`elem_paired` del valor, `map_key_paired` de la clave).
`map_key_paired` = `Real` exacto o union numerica con `Real`
**sin** `none` (la presencia en claves sigue rc 2: residual 9).

- El setter `q_mapset_<k>rp?kp?` recibe el ktag en `r8` y lo
  guarda al anadir (camino de append y de realojo); el camino
  "encontrada" no lo toca, como en el espec la primera forma
  insertada gana (`[0.0: 1, 0: 2]` imprime `[0.0: 2]`; una
  clave entera reemplazada por `0.0` conserva la forma entera).
- La impresora despacha la clave por el ktag guardado
  (`q_int` / `q_real_f`), no por rango: `0.0` ya no sale `0` y
  un entero grande en un mapa `[Real: …]` sale como entero.
- `emit_map_get`, la igualdad `EqShape::Map` (ahora con
  `pka/pkb`), `each`, la guarda de mapas y `emit_copy_to`
  usan el paso generalizado (`map_stride`/`emit_stride_i`).
  Copiar entre mapas cuyo pareado de clave difiere es rc 2
  honesto (`layout_differs` ya lo detecta): la copia plana de
  una clave flotante imprimiria `0` por `0.0` (el espec
  conserva la forma-objeto al copiar). En ambos sentidos.
- En la asignacion por indice y en caminos (`emit_place`)
  la clave y su pareado salen del tipo del mapa contenedor
  (`path_leaf_ty` sobre el prefijo del camino), no de
  `idx.ty()`: un literal `1` como indice de un mapa
  `[Real: …]` tenia forma `Int` y registraba el setter
  equivocado.
- Compuertas (`printable_arg`/`printable`): un mapa con clave
  numerica con `Real` es imprimible salvo que la clave admita
  `none`.

Verificado contra el espec: sondas de claves (forma exacta y
union, reemplazos en ambos sentidos, bigint como clave,
ambos pareados `[Real: Real]`, copia entre `[Real: …]` e
`[Int | Real: …]`, `each`, igualdad, camino anidado
`m[k][i] = v`, campo de struct, captura de clausura, retorno
de funcion) en paridad byte a byte. `mapa_clave_real` y
`mapa_clave_union` pasan de honesto a paridad en
`TestExactCompareT0026`, mas siete casos nuevos (`bigint`,
`reemplazo`, `ambos_pareados`, `copia`, `each`, `anidado`,
`igualdad`); `mapa_clave_real_none` queda honesto (residual
9). Suite 385 / 442 subtests y oracle 89/89 en verde.

### Avance: presencia en claves y contenedores centinela (2026-12-31)

Cerrado el grueso del residual 9. `map_key_paired` cubre
ahora las claves de presencia (`presence_key_base`: union
con `none` y al menos otro miembro, escalar o puntero):
`[Int | none: _]`, `[Text | none: _]`, `[Bool | none: _]`,
`[Real | none: _]`, `[Int | Real | none: _]` llevan ktag
(2 = ausente) en la entrada, con el mismo paso 16/24/32 del
residual 3. Setter, `emit_map_get` (el tag de la clave
buscada viaja en r8 y se aparta en la pila), impresora
(despacho por ktag: 2 -> `none`, presente por la base),
literal, asignacion por indice, `each` (la variable clave
carga su ktag; antes `each` sobre `[Real: _]` imprimia la
clave flotante como entera) y guarda de mapas comparten la
maquinaria. La comparacion de claves usa la nueva forma
`EqShape::Pres(base)` (solo a profundidad > 0; los escalares
siguen por la ruta etiquetada), tambien en elementos de
lista, valores de mapa y campos de struct, con los tags
cargados por cada brazo contenedor; en contenedores
centinela sin parear la ausencia es el payload 0.

En la misma familia: el tipo declarado manda sobre el
ensanchado del checker en las lecturas que fijan layout
(`eff_ty` gana brazo `Field`; `emit(Field)`, el despacho de
clave en `m[k]` y `presence_tagged_reg`/`rcx_tagged`
derivan del tipo del binder, no de `a.ty()` ensanchado:
`[Int | none: _]` no es `[Int: _]`), la inferencia de
literales de lista/mapa usa el tipo declarado de
variables/lecturas (`lit_elem_ty`: el `widen` del entorno
convertia `none` en `Int` y borraba la presencia de la
clave), `printable` aplana uniones anidadas `((T|none)|T)`
de esa inferencia, los literales centinela quedan exentos
de la compuerta de presencia (el payload distingue), la
guarda de mapas pasa pistas clave/valor a `emit_fits_h`
(como la de listas) y el impresor del mensaje de guarda
usa el tipo del binder en lecturas. `mapa_clave_real_none`
pasa de honesto a paridad; casos nuevos en
`TestExactCompareT0026` (nueve de claves de presencia) y
`TestScalarPresenceT0027` (igualdad e inferencia con
variables de presencia, guardas centinela rc 1). Queda solo
el rc 2 de conversion de copia pareado -> plano (arriba).
Suite 385 / 448 subtests y oracle 89/89 en verde.

### Avance: forma Real en literales hacia contenedores planos (residual f1, 2026-12-31)

Cerrado el hueco de salida falsa en literales de lista/mapa
construidos con el layout del destino: un elemento `Real` de
variable/parametro hacia `[Int]` (o `[Bool]`/`[Text]`, o valor
de mapa) colaba como entero cuando sus bits eran 0 (`[0.0]` ->
`[0]` rc 0; el espec rechaza rc 1). El build re-etiquetado
borraba el tag y la guarda caminaba el heap sin tags
discriminando por rango. Ahora, si el destino no va pareado
y algun elemento puede portar forma flotante (tipo estatico
`Real` o union con `Real`, tambien anidado en un contenedor)
en contexto Check (guarda propia o heredada de un literal
ancestro; los literales inferidos planos de
`force_flat_literal` no heredan), el build evalua los
elementos a slots (valor, tag), chequea cada uno con
`emit_fits_h` y su tag verdadero y recien entonces guarda en
el layout destino; al fallar arma un temporal pareado en la
forma origen para el mensaje exacto (`emit_dyn_fail`, espejo
del epilogo de guardas). La guarda del nodo se retira (los
chequeos por elemento ya decidieron; de paso un entero
>= 2^53 de una union `Int | Real` ya no es rechazado por
rango).

Las claves con forma `Real` hacia clave simple siguen el
rc 2 honesto de la familia de copiado: el espec acepta la
clave flotante entera y la conserva al imprimir
(`[0.0: 1]`), y sin ktag no hay representacion fiel en el
layout plano. El checker marca el literal con la guarda del
destino en `retype_to` (solo alli hay contexto Check; sin
ella el literal constante no lleva guarda) y el codegen
rechaza en el build.

Quedan aceptados y documentados: la forma impresa de un
flotante en lista `[0..10]` (el impresor de rango discrimina
por rango de bits: `[0.0]` imprime `[0]`; familia de la
limitacion T-0002), el mensaje de guardas anidadas atribuido
al literal interno (`[0.0]`/`[Int]` frente a
`[[0.0]]`/`[[Int]]` del espec; rc 1 en ambos) y el render
`none` en la asignacion por indice con clave `Real`
(rc 1 en ambos). Casos nuevos en `TestExactCompareT0026`
(once de paridad, dos honestos de clave). Suite
385 / 479 subtests y oracle 89/89 en verde.

### Avance: copia con conversion de clave plana -> pareada (2026-12-31)

La copia de mapas con pareado de clave distinto ya no es rc 2
en la direccion plano -> pareado: `emit_copy_to` sintetiza el
ktag entero al copiar (el bucle de copia ya lo contemplaba; la
compuerta era blanket). `[Int: _]` -> `[Int | Real: _]` e
`[Int: _]` -> `[Int | none: _]` convierten en decl, asignacion,
retorno, argumento y anidados, con la guarda previa intacta
(los rechazos por valor siguen rc 1 con el mismo mensaje).
La direccion contraria (pareado -> plano) sigue rc 2 honesto:
una clave flotante o ausente se imprimiria como bits y el
espec conserva la forma. Igual que el descarte de presencia
en listas/valores (el espec imprime el `none` a traves del
binder plano; sin tags no hay representacion fiel). Casos en
`TestExactCompareT0026` (cinco de paridad, uno honesto nuevo).
Suite 385 / 485 subtests y oracle 89/89 en verde.

### Avance: conversion pareado -> plano en runtime y presencia en slots planos (2026-12-21)

Cerrado el rc 2 en compilacion de la copia pareado -> plano:
ahora la conversion es en runtime. En los bucles de
`emit_copy_to`, un elemento/valor/clave con tag 0 (entero o
presente) entra en el layout plano tal cual; con tag 1
(flotante) o 2 (ausente) no hay representacion fiel sin tag y
el programa cae en un rc 2 honesto de runtime (mensaje
"does not support this yet", sin salida falsa; el destino se
construye en temporal). Cubre copia de listas y mapas (valor
y clave), anidadas, en declaraciones, asignaciones, retornos,
argumentos y campos de struct extraidos. Las guardas de forma
previas siguen mandando donde el espec rechaza (p. ej.
`[Real|none] -> [Int]` con un `0.0` sigue rc 1 exacto).

Las claves con forma `Real` hacia clave simple (residual f1)
siguen la misma regla en el build del literal: tag 0 entra
por el setter plano (paridad: `[x: "a"]` con `x: Real = 2`
imprime `[2: "a"]`), tag 1 cae en el rc 2 de runtime.

La misma familia cierra las salidas falsas de presencia en
slots planos, que hoy imprimian `0` en silencio: asignacion
por indice de lista, valor y clave de mapa, campo de struct,
constructor, retorno escalar y argumento a parametro plano.
Si el valor en vivo esta presente, paridad; si esta ausente,
rc 2 honesto de runtime. Ademas, la guarda de literales
pareados hacia destino plano ya no rechaza rc 1 la presencia
viva (el espec la acepta: `[x]` con `x: Int|none = none`
hacia `[Int]`), y la caminata de guardas sigue el layout real
del heap (pista del tipo declarado) fuera de la construccion
de literales: `[Bool|none] -> [Bool]` con un `none` vivo es
rc 1 exacto como el espec (el `none` cabe en `Int` por el
quirk de widen, pero no en `Bool`), y la clave `none` cabe
en cualquier destino plano. Casos en
`TestExactCompareT0026` (paridad + `RUNTIME_HONEST`) y
`TestFitsFormsT0026`. Suite 385 / 522 subtests y oracle 89/89
en verde.

Queda rc 2 (ahora de runtime) solo donde el valor en vivo no
es representable en el layout plano: presencia o forma
flotante vivas hacia destinos sin tag. Sigue abierto el
ticket por ese residual y por la compuerta de imprimir
`Any` (canales inferidos).

### Residuales honestos documentados (2026-12-21)

- Copia pareado -> plano con `none` vivo (`[[Int|none]] -> [[Int]]`
  imprimiendo `[[none]]`, clave `none` hacia mapa plano): el
  layout plano no puede guardar el tag de ausencia y el espec
  conserva el valor por su quirk de widen. rc 2 honesto de
  runtime en la copia (nunca `0` falso).
- Asignacion por indice con `none` vivo sobrescrito antes de
  observarse (`xs[0] = none; xs[0] = 3`): el chequeo de tag en
  runtime no puede probar que el slot nunca se observa; rc 2
  honesto donde el espec imprime `[3]`.
- Atribucion del mensaje de guarda anidada con `Real`
  (`xs: [[Bool]] = [[0.0]]`): rc 1 y linea correctos; el texto
  atribuye el nivel interior (`[0.0]`/`[Bool]`) donde el espec
  atribuye la raiz (`[[0.0]]`/`[[Bool]]`). Sin `Real`, las
  guardas interiores ya no se emiten bajo un literal con walker
  activo (`in_walker_lit`) y la atribucion es a la raiz; con
  `Real` manda `check_elems` por elemento y el mensaje es el
  del nivel que falla.


## Cierre (2027-01-01)

Cerrado con los residuales de arriba aceptados como clase
honesta permanente del layout plano:

- La compuerta de imprimir `Any` (canales inferidos), segunda
  razon de apertura del ticket, quedo cerrada en `7ee3ca2` con
  la inferencia del elemento de canal desde los `send`
  (`check_block2`, regresiones `TestChannelInference`).
- Queda en rc 2 honesto de runtime solo lo no representable
  sin tag en el destino plano: presencia `none` viva o forma
  flotante viva copiadas/asignadas a slots sin tag (copia
  pareado -> plano, claves, asignacion por indice, retorno,
  argumento, campo). Nunca salida falsa: el destino se
  construye en temporal y el error es de runtime con mensaje
  `does not support this yet`.
- La atribucion del mensaje de guarda anidada con `Real`
  (NG2, `[[0.0]]` vs `[0.0]`) queda como residual cosmetico:
  rc 1 y linea correctos en ambos.

Barrido de verificacion 2027-01-01 (NL1/PKB/IA20/NG2): cada
residual reproduce exactamente lo documentado (rc 2 honesto o
rc 1 con texto de nivel interior), sin ninguna salida falsa.
Suite 389 / 552 subtests y oracle 89/89 en verde al cierre.
