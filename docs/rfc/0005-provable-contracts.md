# RFC 0005 — Contratos demostrables en las firmas

- **Estado:** implementado
- **Fecha:** 2026-12-21
- **Decide:** la sintaxis y la semántica de `requires`/`ensures` en las firmas de función, el fragmento demostrable de predicados, el demostrador que decide las obligaciones (llamada y retorno) y sus errores. Cierra la frontera abierta por el 0003 §"Fronteras" (`requires`/`ensures` en firmas → 0005) y diseña lo que el 0001 §7.1 dejó propuesto. Seguridad en la interfaz: **o se demuestra o no compila; los contratos nunca se revisan en ejecución** (0000 §1).

## Motivación

El 0000 y el 0001 prometen contratos en las firmas con una regla elegida: si el compilador no demuestra que se cumplen, no compila — cero sorpresas, cero costo al correr. El 0002 dejó el sustrato matemático (tipos como conjuntos, demostrador de subconjuntos con tres resultados) y el riesgo honesto (tesis, R1): los contratos en general son indecidibles; hay que fijar **qué fragmento se demuestra** y decirlo sin maquillaje. Este RFC fija ese fragmento y las dos obligaciones que genera.

Novedades de este RFC respecto al 0003:

1. **Cláusulas de contrato**: `requires P` e `ensures Q` tras el encabezado de una función con nombre, con `result` y `old(p)` como nombres especiales.
2. **Dos obligaciones estáticas**: en cada llamada por nombre se demuestra el `requires` del callee; en cada retorno se demuestra el `ensures` del propio callee (bajo su `requires`).
3. **Demostrador de contratos**: intervalos + formas lineales + eliminación de Fourier–Motzkin sobre los racionales, con tres resultados (demostrado / refutado / desconocido). Desconocido y refutado son ambos error estático — nunca una guarda en ejecución.
4. **Los contratos viajan con el nombre**: una función con contratos no se puede usar como valor en esta versión (sin referencias guardables del 0004, esto es lo que hace enunciable el teorema).

## Especificación

### 1. Sintaxis y alcance

```
f(change p1: T1, …, pk: Tk): R
  requires P1
  requires P2          # cero o más; se interpretan en conjunción
  ensures Q1
  ensures Q2           # cero o más; se interpretan en conjunción
  cuerpo…
```

- Las cláusulas van **inmediatamente después del encabezado**, a la misma sangría que el cuerpo. Una cláusula en cualquier otro lugar (en medio del cuerpo, en un literal anónimo) es error estático (§8).
- `requires`/`ensures` son palabras reservadas (como `change`): no se pueden usar como identificadores. Se suman a las 26 actuales (0002 §1): total 30 con `result` y `old`.
- **`result`**: nombre especial, solo en `ensures`. Denota el valor devuelto (la copia del 0004). Reservado: ninguna variable de usuario se llama `result`.
- **`old(p)`**: denominación del valor de entrada del parámetro `p`, solo en `ensures`. Solo se aplica a un parámetro, escrito como identificador pelado. Reservado: ningún otro uso de `old`.
- En `requires`, un nombre de parámetro denota su valor de **entrada**. En `ensures`, un parámetro sin `change` denota su único valor; un parámetro `change` denota su valor **final** en el retorno; `old(p)` denota siempre el de entrada.
- **Funciones anónimas sin contratos** en esta versión: su forma no cambia, y una cláusula dentro de su cuerpo es el error de §8. Llamar a un literal no genera obligación alguna.
- `main` admite la misma sintaxis (con 0 parámetros: un `requires` que nombre algo falla como nombre desconocido; un `ensures` sobre `result` se demuestra contra `none`).
- En el ejemplo del 0001 §7.1, `balance` en el `ensures` propuesto era ambiguo; con la regla de aquí se escribe `old(balance)` para la entrada y `balance` para el valor final.

Ejemplo completo:

```tino
withdraw(change balance: Int, amount: Int): Int
  requires amount > 0
  requires amount <= balance
  ensures result == balance
  ensures result < old(balance)
  ensures result >= 0
  balance = balance - amount
  return balance
```

### 2. El fragmento demostrable

El chequeo de una cláusula exige dos cosas, en este orden: (a) tipa como `Bool` en el entorno de la firma (parámetros con sus tipos; `result` con el tipo de retorno); si el subconjunto a `Bool` no está **demostrado**, error de tipo con el formato habitual (subconjunto «desconocido» tampoco compila: una cláusula jamás lleva guarda). (b) Su forma está en el fragmento — si no, el error «fuera del fragmento» de §8, con la razón en la nota.

**Permitido** (sobre parámetros, `result`, `old(p)`):

| Construcción | Nota |
|---|---|
| Literales `Int`, `Bool`, `none`; variables parámetro/`result`; `old(p)` | `result` solo en `ensures`; `old` solo en `ensures` |
| `+`, `-`, `*`, menos unario | sobre `Int` (el `*` no lineal cae a intervalo, §3) |
| `<`, `<=`, `>`, `>=`, `==`, `<>` | operandos `Int` (los tres primeros también vía `in`) |
| `x in R` con `R` un rango (o alias de rango) | se lee como `lo <= x <= hi` (con `..<`, `hi-1`) |
| `and`, `or`, `not` | sobre `Bool` |
| `==`, `<>` entre `Bool`, entre átomos, contra `none` | por conjuntos finitos (§3) |
| `p.len`, `old(p).len` | `p` lista, mapa o `Text`. En `ensures`, `.len` de un parámetro `change` solo vía `old(...)` (la longitud final no se rastrea en esta versión) |

**Prohibido** (cada caso con su nota en §8): `/` y `%`; indexar; llamar funciones (salvo `old`); listas, mapas, constructores, `if` como expresión, literales de función; variables que no sean parámetro/`result`/átomo literal; campos que no sean `.len`; parámetros `Real`, `Text` o `Bytes` en posiciones de valor (un `Text` sí puede aparecer como receptor de `.len`); comparar funciones.

El fragmento es **sintáctico y se decide al escribir la firma**: un predicado fuera del fragmento es error en la definición, aunque en una llamada concreta fuera demostrable. Esta es la respuesta al riesgo R1: el fragmento es chico, explícito y medible.

### 3. El demostrador

Tres resultados por obligación: **demostrado**, **refutado**, **desconocido** (el mismo estilo del demostrador de subconjuntos del 0002 §4, pero para predicados). Correza exigida: nunca «demostrado» ni «refutado» incorrectos. Desconocido = no compila (§8), con ayuda para estrechar tipos o valores. La relajación a los racionales (los hechos que solo valen sobre enteros — paridad, `<>`— quedan desconocidos) es incompletitud permitida, jamás unsoundness.

**Dominios.** Cada variable `Int` lleva un intervalo `[lo, hi]` con extremos en ℤ ∪ {−∞, +∞}:

- parámetros: el intervalo de su tipo declarado (rangos y `where` lineal de un solo parámetro incluidos: `x: Int where x > 0` da `[1, ∞)`; la unión hace la envolvente, como en el 0002);
- locales declarados: el intervalo de su tipo (conservado para contratos aunque el tipo inferido se ensanche a `Int`, 0003 §3);
- locales inferidos: el intervalo de su inicializador en el punto de declaración;
- asignación `x = e`: el intervalo de `e` intersectado con el declarado de `x` (si el subconjunto solo se sostiene por la guarda, el valor real está en ambos: la intersección es la cota sana).

**Formas lineales.** Toda expresión `Int` se evalúa, para el demostrador, a una forma

$$F = \sum_i c_i\,x_i \;+\; c \;+\; \varepsilon,\qquad \varepsilon \in [e_{lo}, e_{hi}]$$

donde los $x_i$ son los valores de **entrada** de los parámetros `Int` de la función en curso (átomos), y $\varepsilon$ empaqueta lo no lineal: productos de dos formas no constantes, divisiones, módulos, llamadas, índices, campos, `.len`, resultados de `if` — cada uno con el intervalo que le da la aritmética de intervalos sobre los intervalos de sus operandos (para `/` y `%`, la envolvente de los extremos, ensanchada en 1 para absorber el redondeo; divisor que puede ser 0 → intervalo completo). `+`/`−` combinan formas término a término; `*` por constante escala; forma guardada: al asignar o declarar, la variable recuerda su forma para el resto del bloque (así `return total` con `total = balance - amount` sigue siendo `balance₀ - amount₀`).

**Restricciones.** De cada átomo de comparación de un `requires` (y de cada condición que envuelve al punto que se está demostrando) se extrae una restricción lineal $F \le 0$ sobre los mismos átomos, con su propio $\varepsilon$ como átomo extra acotado. Las condiciones `and` aportan sus átomos; `not` invierte el átomo; para la rama contraria de un `if`/`while` solo se extrae cuando la condición es un átomo o su negación. Además, cada átomo lleva sus dos restricciones de intervalo.

**Probar un átomo** $D \le 0$ (con $D$ lineal, todo entero): se pregunta a la eliminación de Fourier–Motzkin si el sistema {restricciones, $D \ge 1$} es inviable sobre ℚ → demostrado; si {restricciones, $D \le 0$} es inviable → refutado; en otro caso, desconocido. `<`/`>` se normalizan con el `±1` entero antes de llegar aquí. `==` exige ambas direcciones; es falso si alguna dirección estricta está demostrada. Las componentes `Bool` se componen en lógica trivaluada (∧/∨ como mín/máx) y las igualdades entre `Bool`/átomos/`none` por conjuntos finitos de valores posibles (del tipo: `Bool` = {true, false}, una variante = su unión, un literal = {él}).

**Refinamiento de intervalos.** Al entrar a una función, los intervalos de los parámetros se refinan con los átomos de su `requires` de la forma `x < e`, `x <= e`, `e < x`, `e <= x`, `x == e` (con `e` sin `x`): cada átomo aprieta el intervalo de `x` al del lado contrario; pasadas repetidas hasta punto fijo, como máximo tantas pasadas como variables `Int` más dos. Lo mismo aplica, dentro de `if`/`while`, a la rama verdadera con su condición, y a la falsa con la negación cuando es un solo átomo. Este refinamiento alimenta los intervalos de las formas $\varepsilon$ (no sustituye a las restricciones: la FM es la que prueba `amount <= balance ⇒ balance - amount >= 0`).

**Saturación y límites (idénticos en `tests/spec/` y en el compilador).** Todo extremo, coeficiente y constante de las formas se satura a ±∞ si su magnitud supera $2^{63}$; la aritmética intermedia de la FM aborta a «desconocido» si algún numerador o denominador supera $2^{124}$ en valor absoluto (en el compilador, el desbordamiento de `i128` aborta igual: mismo resultado). La FM trabaja con como máximo 12 átomos y 48 restricciones tras deduplicar (conservando el orden en que se generan; las variables se eliminan en orden alfabético de átomo). Si se supera algún tope: desconocido. Estos topes son norma, no implementación: el oráculo los exige iguales en ambos lados.

**Estado de flujo (en el chequeo de cuerpos).** El demostrador lleva, por variable `Int`, forma e intervalo; por variable `Bool`/átomo, su conjunto finito; y la lista de restricciones vigentes (el `requires` propio más las condiciones envolventes). Las reglas:

- declaración/asignación: forma e intervalo nuevos según arriba; si el subconjunto al declarado no está demostrado (hubo guarda), la forma se degrada a $\varepsilon$ con el intervalo intersectado;
- **llamada con `change x`**: al volver, `x` pierde su forma (opaco, intervalo de su tipo — el `ensures` del callee puede acotarlo por su cláusula final si menciona solo a ese parámetro, igual que `result` abajo);
- `if` con `else`: cada rama parte de una copia (la verdadera con la condición como restricciones y refinamiento; la falsa, con su negación cuando es un solo átomo); al salir, forma idéntica en ambas ramas se conserva, si no, opaca con la envolvente de intervalos. Sin `else`: se fusiona la rama verdadera con el estado de la rama falsa (el previo refinado con la condición negada). Las ramas que retornan siempre no participan en la fusión —no hay ejecución que salga por ellas— y, si queda un solo estado vivo, sus restricciones sobreviven a la salida. `cases`: envolvente sobre los brazos que no retornan, con la misma regla;
- `while`/`loop`/`each`: las variables asignadas en alguna parte del cuerpo (incluidos argumentos `change`) se ponen opacas (intervalo de su tipo) **antes** de chequear el cuerpo y quedan opacas al salir — no hay invariantes en esta versión;
- retorno: se demuestra el `ensures` con el estado en ese punto; las restricciones vigentes incluyen el `requires` propio y las condiciones envolventes;
- literales anónimos: su cuerpo se chequea con un estado nuevo (sus parámetros como átomos; las capturas, opacas con el intervalo/forma del momento de la creación — copia del 0004 §3). Una llamada a una función con contratos desde un literal sí genera obligación, con ese estado.

**Refinamiento del resultado al llamar.** De los átomos del `ensures` que mencionan **solo** a `result` (p. ej. `ensures result >= 0`), se extraen cotas para `result`: cada átomo `c·result + k + ε ≤ 0` con $c \ne 0$ da una cota entera (división redondeada hacia dentro, con el ε del lado correcto). El intervalo opaco de una llamada por nombre es el intervalo del tipo de retorno intersectado con esas cotas. En `tests/spec/` y en el compilador este refinamiento se calcula en el pase de firmas.

### 4. Las dos obligaciones

Sea $f$ una función con nombre, `requires` $R$ (conjunción), `ensures` $E$ (conjunción).

- **Obligación de llamada.** En cada llamada a `f` **por nombre**, se demuestra $R$ sustituyendo cada parámetro por la forma del argumento correspondiente en el estado del llamador (con las restricciones vigentes del llamador). Si el argumento es `change x`, la forma es la de `x` en ese punto. Sin demostración no hay compilación — tampoco hay guarda: el error es estático (§8).
- **Obligación de retorno.** En cada `return e` (y en el retorno implícito, si el cuerpo no retorna siempre), se demuestra $E$ sustituyendo `result` por la forma de `e`, `old(p)` por el átomo de entrada de `p` y cada parámetro `change` por su forma **en ese punto**; las restricciones son $R$ más las condiciones envolventes. Si el cuerpo nunca retorna (p. ej. termina en `loop` sin salida), no hay obligación: corrección parcial, como en el 0003 §2.
- **Contratos y valores función.** Una función **con** contratos no puede usarse como valor: referenciar su nombre fuera de la posición de llamada por nombre es error estático (§8). Las funciones sin contratos sí pueden (0003 §5), y llamar a través de una variable de tipo función nunca genera obligación. Así, toda llamada a una función con contratos es por nombre y está cubierta por la obligación de llamada — no hay atajos.

### 5. Errores

Estáticos, en inglés (P8), con el formato de siempre (línea, carets, `help:`/`note:`). La posición es: el nombre del callee en la llamada; el `return` en el retorno explícito; el nombre de la función en el retorno implícito; la expresión infractora en el fragmento.

```
error: cannot prove 'requires' of 'withdraw' at this call
  --> prog.tino:10:3
   |
10 |   withdraw(balance, amount)
   |   ^^^^^^^^
   = help: make the arguments provably satisfy it: narrow their types or their values
```

| Mensaje | Cuándo |
|---|---|
| `cannot prove 'requires' of 'f' at this call` + help `make the argument values provably satisfy it: narrow their types or values` | obligación de llamada desconocida |
| `'requires' of 'f' is provably false here` + help `these argument values can never satisfy it` | obligación de llamada refutada |
| `cannot prove 'ensures' of 'f' at this return` + help `return a value that provably satisfies it, or strengthen 'requires'` | obligación de retorno desconocida |
| `'ensures' of 'f' is provably false at this return` + help `this return value can never satisfy it` | obligación de retorno refutada |
| (las dos de `ensures` en el retorno implícito: `… at the end of the function`) | cuerpo que no retorna siempre |
| `contract is outside the provable fragment` + `note:` con la razón + help `contracts may use parameters, result, old(p), literals, +, -, *, comparisons, and, or, not, 'in' with a range, and .len` | §2: `/`, `%` → note `division and modulo are not allowed in contracts`; índice → `indexing is not allowed in contracts`; llamada → `calls are not allowed in contracts`; campo → `only '.len' is allowed in contracts`; `result` en `requires` → `'result' is only allowed in 'ensures'`; `old` mal puesto → `'old' is only allowed in 'ensures', applied to a parameter`; `Real`/`Text`/`Bytes` como valor → `contracts over Real, Text and Bytes are not allowed yet`; cualquier otra forma → `this expression is not allowed in contracts` |
| `'requires' must come right after a function header` + help `contracts cannot appear in a body, and anonymous functions cannot have contracts` | cláusula fuera de sitio (idem `ensures`) |
| `function 'f' has contracts and cannot be used as a value` + help `call 'f' by name, or remove its contracts` | §4: uso como valor |

Se **reutilizan** sin cambio: `unknown name 'x'` (nombre que no es parámetro en una cláusula), los errores de tipo del subconjunto `Bool`, duplicado de parámetro y los demás del 0002/0003. Ningún error de contrato es de ejecución: **no existe** mensaje `contract violated` en tiempo de ejecución, porque los contratos no se evalúan.

### 6. Teoremas

- **T1 — Correza del demostrador.** Si el demostrador de §3 responde «demostrado» para un predicado del fragmento, el predicado vale en toda asignación concreta dentro de los intervalos/restricciones declarados; si responde «refutado», no vale en ninguna. *Demostración:* correza de la aritmética de intervalos (envolventes), de la abstracción a formas lineales (el resto ε contiene todo lo no lineal por construcción), y de la FM sobre ℚ como relajación sana de ℤ.
- **T2 — Obligación de llamada.** Si el programa compila, en toda llamada por nombre a una función con contratos los valores de entrada cumplen su `requires`. *Demostración:* la obligación se demuestra en el punto de llamada, con formas que representan exactamente los valores de los argumentos (T1 + correza del estado de flujo).
- **T3 — Obligación de retorno.** Si el programa compila y una llamada termina, el valor devuelto y los valores finales de los parámetros `change` cumplen el `ensures` (con `old(p)` y `result` según §1). *Demostración:* análoga, en cada punto de retorno alcanzable; los que no retornan no tienen obligación (corrección parcial).
- **T4 — Correza de contratos.** T2 + T3: ningún contrato `requires`/`ensures` de una función llamada por nombre se rompe en ejecución. Como toda función con contratos solo es llamable por nombre (§4), el teorema cubre todas sus llamadas.
- **T5 — Borrado (erasure).** Borrar las cláusulas no cambia la conducta observable de ningún programa: el intérprete y el compilador no evalúan contratos jamás. Los contratos son una propiedad de la compilación, no del programa en ejecución.

(La demostración formal de T1–T5 es hito de tesis, junto con la correza del demostrador del 0002 §4.)

## Criterios de aceptación

- [ ] Cada forma de §1–§2 y cada regla de §3–§4 tiene su sitio en este RFC, sin huecos; los topes de §3 son los mismos en ambos lados.
- [ ] Pruebas del intérprete: demostrables por intervalo (`requires amount > 0` con `amount: 1..`), por relación lineal (el ejemplo `withdraw` de §1 completo), por rama (`if`/`while` con refinamiento), recursión (`factorial` con `requires n >= 0` llamado en la rama `n > 0`), `result` refinado al llamar (una función que devuelve `abs(x)` cuyo resultado se usa donde se exige `>= 0`), contratos que el llamador debe estrechar (error en la llamada), `ensures` no demostrable en un retorno (error en el retorno), predicado refutado en ambos sitios, falso por paridad (queda desconocido → error honesto), fuera del fragmento (cada nota de §5), cláusula fuera de sitio, función con contratos usada como valor, literal anónimo llamando a función con contratos.
- [ ] **Pruebas compilador-vs-intérprete** (oráculo, mismo harness): mismo stdout, mismo stderr, mismo código de salida en los programas nuevos — en particular, todo programa con contratos buenos compila en ambos y todo programa con contratos malos da el mismo error estático byte a byte en ambos.
- [ ] Golden tests: los mensajes nuevos de §5 pasan byte a byte.
- [ ] **Prueba de mutación:** romper a propósito el demostrador (p. ej. aceptar «desconocido» como demostrado, o ignorar el `requires` al llamar) hace fallar las pruebas.
- [ ] Compatibilidad: los 62 programas del oráculo y las 121 pruebas de `tests/spec/` siguen verdes; ningún programa sin contratos cambia de conducta.
- [ ] Revisión (no automatizable): T1–T5 enunciados y la demostración de T1 revisada por el dueño del proyecto.
- [ ] Este RFC no contradice el 0000, 0001, 0002, 0003 ni 0004 (la promesa del 0001 §7.1, el fragmento del 0002 §4, la frontera del 0003, la copia del 0004).

## Compatibilidad

- **Confirma** el 0000 §1 (contratos: demostrar o no compilar, nunca en ejecución), el 0001 §7.1 (la sintaxis `requires`/`ensures` propuesta se adopta; `result` se adopta; `old(p)` se añade para desambiguar entradas en parámetros `change`), y el 0002 §4 (el fragmento acotado como respuesta al riesgo R1 de la tesis).
- **Extiende** el 0002: el demostrador de subconjuntos se reutiliza para el chequeo `Bool` de las cláusulas; el de contratos es un segundo demostrador, para predicados, con la misma disciplina de tres resultados.
- **Extiende** el 0003: las firmas crecen cláusulas; las llamadas por nombre a funciones con contratos ganan una obligación; las demás construcciones no cambian. Reserva cuatro palabras (`requires`, `ensures`, `result`, `old`): un programa que usara `result` u `old` como variable deja de compilar (ninguno de los 62 del oráculo lo hace).
- **Extiende** el 0004: `result` es la copia que el 0004 ya definía para el retorno; cero cambio de memoria.
- **Los .tex** (`research/thesis.tex` y `thesis-en.tex`) se actualizan en paridad con este RFC en el mismo ciclo de implementación.

## Fuera de alcance de este RFC

Contrato de coste del resultado (la extensión de la tesis §"Semántica de costes" — cota sobre el costo de la llamada, RFC futuro), invariantes de bucle escritas por el usuario (el bucle se degrada a opaco: no hay `invariant` en esta versión), contratos sobre `Real`, `Text` (más allá de `.len`) y `Bytes`, contratos dentro del tipo función `(T): R` — por eso las funciones con contratos no son valores todavía; cuando el certificado (0006) los necesite, un RFC futuro meterá contratos en el tipo y levantará la prohibición de §4 con subtipado de contratos —, certificado (0006), concurrencia (0007), biblioteca y módulos (0008). Tampoco: implicación entre contratos de funciones pasadas como valores, ni predicados con cuantificadores («para todo elemento de la lista»), que son la extensión natural si la medición del fragmento lo pide.

## Implementación (commits planeados, tras aprobar)

1. `RFC 0005: intérprete de referencia — contratos, demostrador, obligaciones (spec/)`
2. `RFC 0005: pruebas del intérprete (spec)`
3. `RFC 0005: compilador — contratos en parser, chequeo y demostrador`
4. `RFC 0005: pruebas compilador-vs-intérprete + mutación`
5. `RFC 0005: .tex en paridad (thesis.tex, thesis-en.tex)`
6. Estado `implementado` cuando todos los criterios pasen.
