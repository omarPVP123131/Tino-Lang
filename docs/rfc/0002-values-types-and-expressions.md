# RFC 0002 — Valores, tipos y expresiones

- **Estado:** implementado
- **Fecha:** 2026-12-21
- **Decide:** qué valores existen, qué significa cada tipo como conjunto, y cómo se comprueban y evalúan las expresiones. Es el primer RFC de reglas: sin su aprobación no se escribe código del compilador ni del intérprete de referencia.

## Motivación

Todo lo demás se apoya aquí: los contratos (0005) son fórmulas sobre estos valores, la memoria (0004) los guarda, el certificado (0006) los verifica. Este RFC entrega los dos primeros teoremas de la tesis —**progreso** y **preservación**— para el lenguaje sin funciones ni control de flujo (eso va en el 0003), y fija la regla que gobierna al lenguaje completo:

> **Demostrar o comprobar:** toda operación parcial se demuestra en compilación; si no se puede demostrar y el contexto admite comprobación, se emite una comprobación en ejecución que **falla con mensaje**; si los conjuntos son disjuntos, es error estático. Nunca en silencio. (Los contratos, en cambio, solo se demuestran: 0005.)

## Especificación

### 1. Identificadores, palabras y comentarios

- **Identificadores:** `[A-Za-z][A-Za-z0-9_]*` — solo ASCII. Un identificador no ASCII es error estático (evita toda la zona gris de UTF-8 que ya tuvimos que zanjar en los compiladores congelados).
- **Código en inglés, errores en inglés, comentarios con `#` hasta fin de línea** (P8).
- **Reservadas:** las 16 palabras del RFC 0001 §3 (`if else each in while loop return stop skip change cases other where not and or`) **más** los nombres del preludio que no se pueden sombrear: `true false none` y los tipos `Int Real Bool Text Bytes Never Any`. Sombrarlos es error estático — así se corrige el defecto 3 del catálogo (parámetro llamado `true`).

### 2. Valores

El dominio de valores $\mathcal{V}$ contiene:

| Valor | Escrito | Notas |
|---|---|---|
| Entero | `42`, `-7`, `0xFF` | con **tamaño probado** (§9) |
| Real | `3.5`, `1e9` | doble IEEE-754: todos los resultados están definidos por la norma (redondeo a lo cercano, `inf`, `NaN` según IEEE) |
| Booleano | `true`, `false` | |
| Texto | `"hola"` | **siempre UTF-8 válido** — todo punto de creación valida y falla con mensaje si los bytes no son UTF-8 |
| Bytes | `b"\x00\xff"` | crudo, sin validar — para archivos binarios (resuelve el defecto 4: `read` en `Text` valida; `read` en `Bytes` conserva) |
| Nada | `none` | valor de todo `T or none` |
| Lista | `[1, 2, 3]` | ordenada, indexada desde 0; índice negativo cuenta desde el final (`-1` = último) |
| Mapa | `["ana": 10]` | |
| Estructura | `Punto(x: 1.0, y: 2.0)` | constructor con nombres de campo: dos campos intercambiados no compilan |
| Variante | `Red` | átomo perteneciente a su conjunto |
| Función | literales sin nombre (0003 los formaliza; el **tipo** de función está aquí, §3) | |

### 3. Tipos como conjuntos

**Definición.** Cada tipo $T$ denota un conjunto $\llbracket T \rrbracket \subseteq \mathcal{V}$.

**Gramática de tipos:**

```
T ::= Int | Real | Bool | Text | Bytes | Never | Any
    | a..b | a..<b                 rangos de enteros
    | x: T where P                 comprensión (P = predicado del fragmento decidible, §4)
    | T | T                        unión
    | T & T                        intersección
    | T or none                    opcional = unión con {none}
    | (f1: T1, …, fn: Tn)          producto con nombres de campo (estructura)
    | [T] | [K: V]                 lista, mapa
    | (T1, …, Tn): R               función (semántica estructural, ver abajo)
    | Nombre                       alias: se expande a su definición
```

`Never` = $\emptyset$, `Any` = $\mathcal{V}$. El complemento suelto sigue fuera (solo dentro de `where not (…)`, como en la visión §4).

**Reglas de construcción de conjuntos** (las de la visión §4, ahora como reglas): unión $\cup$, intersección $\cap$, producto (todas las combinaciones de campos), rangos, comprensión. Ejemplo: `Even = n: Int where n % 2 == 0`, `Small = Even & 0..10`.

**Subtipado:** $A \leq B \iff \llbracket A \rrbracket \subseteq \llbracket B \rrbracket$.

**Tipos de función:** en la v1 se comproban **estructuralmente** (mismo número de parámetros con subtipado en contravariante de argumentos y covariante de resultado — reglas del 0003 para llamadas); su interpretación como conjunto con las conectivas booleanas es el problema difícil del subtipado semántico y queda como trabajo futuro de la tesis. Este RFC solo necesita que un valor función tenga firma única y que `(Real): Bool` sea un tipo.

**Definiciones recursivas** (árboles): `Tree = Int | Node(left: Tree, right: Tree)` — permitidas; el demostrador resuelve la igualdad recursiva con detección de ciclos (asumir igualdad al revisit); la demostración de correza de esa regla es de la tesis.

### 4. El demostrador de subconjuntos

El compilador decide $A \subseteq B$ con **tres resultados**: **sí**, **no** (disjuntos: $\llbracket A \rrbracket \cap \llbracket B \rrbracket = \emptyset$), **desconocido**. Fragmento decidible de la v1:

1. rangos de enteros (aritmética de intervalos);
2. variantes finitas y structurally (componente a componente);
3. comprensiones con predicados lineales sobre `Int` con constantes;
4. `or none`, `Never`, `Any`;
5. listas y mapas por sus elementos;
6. alias y expansiones; recursión con detección de ciclos.

Fuera del fragmento → **desconocido** (nunca un "sí" dudoso). **Correza exigida (teorema de la tesis):** el demostrador nunca responde "sí" o "no" incorrectamente — es una conexión de Galois $\alpha \dashv \gamma$ entre conjuntos concretos y representables; incompletitud permitida, falsos positivos prohibidos.

### 5. Reglas de tipado — juicio $\Gamma \vdash e : T$

$\Gamma$ = entorno de tipos (variables con su tipo). Reglas principales (formato: premisas sobre la línea, conclusión debajo):

```
           v ∈ ⟦T⟧                              x : T ∈ Γ
 ————————————————————————  (Lit)       ————————————————————————  (Var)
           Γ ⊢ v : T                             Γ ⊢ x : T

      Γ ⊢ e : A      demostrador(A ⊆ B) = sí
 ————————————————————————————————————————————  (Sub)
                  Γ ⊢ e : B

      Γ ⊢ e : A      demostrador(A ⊆ B) = desconocido
 ————————————————————————————————————————————  (Check)
                  Γ ⊢ e : B   ⊕ comprobación en ejecución

      Γ ⊢ e : A      demostrador(A ⊆ B) = no
 ————————————————————————————————————————————  (Error)
                  error estático: A y B sin valores en común
```

`(Check)` solo actúa en **contextos comprobables** (§7). Tipos de operadores:

| Operación | Tipo |
|---|---|
| `+ - * / %` | `Int × Int → Int`; `Real × Real → Real`; `+` también `Text × Text → Text` |
| `== <> < <= > >=` | `T × T → Bool` (con `T` demostrable comparable) |
| `and or not` | `Bool × Bool → Bool`; `not: Bool → Bool` |
| `e in T` | `∀e: Γ ⊢ e : A  ⟹  Γ ⊢ (e in T) : Bool` — total, siempre devuelve `bool` |
| `a or b` (fallback) | `Γ ⊢ a : (T or none)`, `Γ ⊢ b : T  ⟹  Γ ⊢ a or b : T` |
| `xs[i]` | `Γ ⊢ xs : [T]`, `Γ ⊢ i : Int  ⟹  Γ ⊢ xs[i] : T` — parcial: guarda (§6) |
| `m[k]` | `Γ ⊢ m : [K: V]`  ⟹  `Γ ⊢ m[k] : (V or none)` — total: ausencia = `none` |
| `p.x` | campo de struct: total (la forma la fija el tipo) |
| `xs.len` | `[T]`, `Text`, `[K: V]` → `Int` — total |

Tipos de función y llamadas: **0003**. Asignación y sentencias: **0003**. Memoria: **0004**.

### 6. Evaluación — semántica $\langle e \rangle \Downarrow v$ o falla

Las expresiones son **puras** en este RFC (sin estado; el estado llega con el 0003/0004). Evaluar es grande-paso:

- **Aritmética `Int`:** el resultado debe caber en el tipo (y en la representación, §9). Si el demostrador lo probó → operación sin guarda. Si no → **guarda**: si no cabe, falla: `overflow: 200 + 100 does not fit Int8 (line 12)` — nombres de tipo = representación elegida. `x / 0` o `x % 0` → falla: `division by zero (line 12)`.
- **Aritmética `Real`:** siempre según IEEE-754 — todos los resultados definidos por la norma (no falla: `inf`/`NaN` son valores definidos y documentados).
- **Índice de lista:** `0 <= i < n` o `-n <= i < 0` (se suma `n`); si no, falla: `index 7 out of range for list of length 3 (line 12)`.
- **Guardas de pertenencia `(Check)`:** valor fuera del conjunto → falla: `value 300 does not fit Age (0..150) (line 12)`.
- **Todo fallo:** mensaje en inglés, con operación/valor, tipo/conjunto y línea; código de salida definido; nunca silencio (garantía v1).

### 7. Contextos comprobables vs estáticos

- **Comprobables** (admiten guarda): inicialización/uso donde el tipo declarado es más estrecho que el obtenido con solapamiento (p. ej. `edad: Age = x` con `x: Int`), lectura de mapa usada como `V`, y en general cualquier punto donde el 0003/0004 inserte operaciones parciales ya listadas.
- **Estáticos** (sin guarda posible): disjuntos (regla Error), tipos sin relación (`Text` donde se pide `Int` en contextos sin coerción), reservadas usadas como identificadores, campos inexistentes, índices constantes fuera de rangos constantes (el demostrador los mata en compilación).
- Los **contratos (0005)** no están aquí: ellos solo se demuestran, nunca se guardan.

### 8. Errores estáticos — estilo y cantidad

- **Todos los errores de una corrida**, no solo el primero (corrige el defecto 1 del catálogo): el compilador colecta y reporta al final.
- Estilo rustc **en inglés**: qué pasó, línea y columna, regla implicada, cómo arreglarlo, ejemplo. Formato:

```
error: Text cannot be a value of Age
  --> programa.tino:12:11
   |
12 |   edad: Age = nombre
   |           ^^^^^ expected Age, found Text
   = note: Age is 0..150 (integers); Text and Age share no value
   = help: convert the value first or guard it with `in`
```

### 9. Tamaño de `Int` (la decisión de la cuarta ronda, como regla)

Para cada almacenamiento de `Int`, el compilador elige el **más pequeño** de `{i8, u8, i16, u16, i32, u32, i64, u64}` cuyo rango **cubre al conjunto demostrado**. Ejemplo: `Age = 0..150` → `u8`; un `Int` sin conjunto demostrado → `i64`. Las guardas de §6 se computan contra el rango del tipo elegido. Consecuencia: la representación es función del conjunto demostrado —la filosofía conjuntista hecha bytes— y `Never` no necesita representación.

### 10. Representación en el compilado: tags dirigidos por tipo (decisión 2026-12-21)

**Decisión (Prioridad 1 del ROADMAP; tickets T-0026/T-0027):** el
compilado deja de adivinar la forma de los valores ambiguos y guarda
un **tag junto al payload solo donde el tipo estático es ambiguo**:

| Tipo | Representación compilada |
|---|---|
| `Int` (cualquier tamaño del §9), `Bool`, átomos | payload plano, sin tag |
| `Text`, `Bytes`, listas, mapas, structs, cierres, canales | puntero a bloque (jamás 0 si presente), sin tag |
| `Real` | par `(payload, tag)`: `tag` distingue la forma entera cruda (payload `i64`) de los bits `f64`. El espec conserva la forma del valor asignado (`x: Real = 2` imprime `2`); el tag la conserva sin discriminar por rango |
| `T or none` con `T` escalar (`Int`, `Real`, `Bool`) | par `(payload, presencia)`; el centinela 0 solo ya no basta (un `0` presente se leía como ausente) |
| `T or none` con `T` de puntero | centinela 0 sobre el puntero (válido: presente jamás es 0) |

El tag vive junto al payload en todo almacenamiento: variable local,
parámetro, retorno, elemento de lista, valor de mapa y campo de
struct. La representación sigue siendo función del tipo (§9 intacto:
`Int` no lleva tag en ningún tamaño).

**Fases.** La *fase honesta* (sin cambio de representación) ya aterrizó:
análisis estático de forma por variable y por retorno (commit
`1fe51bf`, cierra los casos demostrables de T-0026) y lectura de mapa
con presencia explícita para `print(m[k])` directo (commit `43e2abc`,
cierra el caso directo de T-0027). Quedan las fases con tags:
(1) `Real` en toda la ABI interna (valor en registros, contenedores,
impresoras, aritmética e igualdad dejaron de discriminar por rango),
y (2) `or none` escalar con presencia viajando con el valor. Hasta que
atericen, los tickets T-0026/T-0027 permanecen abiertos y los flujos de
forma desconocida conservan la discriminación por rango heredada.

## Criterios de aceptación

- [ ] Revisión: **cada forma** de la gramática de tipos y de expresiones tiene su regla de tipado y su regla de evaluación — sin huecos.
- [ ] Los teoremas de **progreso** y **preservación** del fragmento están enunciados en este RFC (la demostración es hito de tesis, junto con la correza del demostrador §4).
- [ ] `tests/spec/` (intérprete de referencia, Python solo biblioteca) implementa §1–§9 como traducción literal, **después** de la aprobación.
- [ ] Pruebas compilador-vs-intérprete (incluidas generadas al azar) sobre el fragmento: mismas salidas, mismos mensajes, mismo código de salida.
- [ ] **Prueba de mutación del demostrador:** romper a propósito §4 hace fallar las pruebas (el harness es sensible — ya probado en los compiladores congelados).
- [ ] Golden tests de mensajes: los ejemplos de §8 y de §6 pasan byte a byte.
- [ ] Test de "todos los errores en una corrida": programa con 3 errores → 3 mensajes.
- [ ] Tests de representación (§9): `Age` ocupa 1 byte; sin conjunto demostrado, 8.
- [ ] Tests UTF-8/Bytes (defecto 4): `read` en `Text` con bytes rotos falla con mensaje; en `Bytes` los conserva intactos.
- [ ] Identificadores no ASCII → error estático con mensaje.
- [ ] Este RFC no contradice el 0000 ni el 0001 (revisión cruzada de sus criterios).

## Compatibilidad

- **Confirma** la visión: álgebra de conjuntos (§4), `or none`, `Never`, literales sin nombre (tipo), estilo de errores de la cuarta ronda, `Int` con tamaño probado, P8 (errores en inglés), comentarios `#`.
- **Resuelve del catálogo (0001 §11):** defecto 1 (todos los errores), defecto 3 (reservadas del preludio), defecto 4 (`Text` valida UTF-8 / `Bytes` crudo).
- **Amplía con regla:** el truco "demostrar / comprobar / error" de §5–§7 es la formalización de "run-time checks only when not provable" de los compiladores congelados.
- **Fronteras:** funciones con nombre, llamadas, asignación, control → 0003; memoria → 0004; contratos → 0005.

## Implementación (commits planeados, tras aprobar)

1. `RFC 0002: intérprete de referencia del fragmento (spec/)`
2. `RFC 0002: demostrador de subconjuntos con tres resultados`
3. `RFC 0002: compilador del fragmento + pruebas compilador-vs-intérprete`
4. Estado `implementado` cuando todos los criterios pasen.
