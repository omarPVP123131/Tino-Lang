# RFC 0004 — Memoria: dueño único por bloque

- **Estado:** implementado
- **Fecha:** 2026-12-21
- **Decide:** la semántica de los valores agregados (listas, structs, mapas): cuándo se copian, cuándo se comparten, quién es dueño de qué y cuándo se libera; la escritura en sitio (`xs[i] = e`, `p.x = e`, `m[k] = e`) y sus permisos. Cierra la frontera abierta por el 0003 §"Fronteras" y el pendiente 7 del 0001 §11.

## Motivación

El 0003 dejó las agregaciones como valores de solo lectura: se pueden leer (`xs[0]`, `p.x`, `m[1]`), pasar, capturar y reasignar enteros (`v = [9, 9]`), pero no escribir dentro de ellos. Eso deja tres huecos:

1. **No se puede programar con estado real.** Un acumulador en una lista, un campo que cambia, un mapa que se llena: imposible. `change` solo permite reemplazar el valor completo.
2. **La regla de copia es invisible.** El pendiente 7 del 0001: "`ys = xs` copia aunque nadie cambie". Hoy ni siquiera se puede observar si copia o comparte (no hay escritura); en cuanto la haya, hay que decidirlo con una regla explícita.
3. **Sin reglas de dueño no hay demostración de "sin fugas".** El 0001 §6 promete valores con un único dueño, liberados al salir del bloque donde nacieron, sin referencias guardables. Eso es este RFC.

Novedades de este RFC respecto al 0003:

1. **Semántica de valor explícita**: los agregados son valores; toda asignación produce un valor independiente. La copia deja de ser invisible: es la regla.
2. **Escritura en sitio**: caminos de asignación `xs[i] = e`, `p.x = e`, `m[k] = e` (y anidados), con los mismos chequeos de lectura del 0002.
3. **Permisos de escritura**: solo el dueño escribe; el permiso es la misma concesión `change` del 0003, ahora también para caminos.
4. **Liberación por bloque**: el valor nace con su variable en el bloque donde se declara y se libera al salir — regla local, base del teorema "sin fugas".

## Especificación

### 1. Bloques, almacenamiento y dueño

- **Bloque** `B`: una región léxica con cuerpo — el cuerpo de una función, la rama de un `if`, el cuerpo de `each`/`while`/`loop`, el bloque de un brazo de `cases`, un bloque anidado. El programa se divide en bloques anidados por contención.
- **Almacenamiento** `σ`: mapa de variables a **valores**. Un valor agregado es un **árbol**: nodos lista, struct, mapa, texto, bytes, cierre; las hojas son escalares (Int, Real, Bool, átomos, none). Un árbol no comparte nodos con otro: no existe estructura compartida en `σ`.
- **Dueño**: cada variable en `σ` es la dueña de su árbol. `x ≠ y` implica que los árboles de `x` y `y` son disjuntos (salvo la excepción de parámetros de §4, que no es observable).
- **Nacimiento y liberación**: el valor de una variable nace en el bloque donde la variable se declara. Al salir del bloque, `σ` pierde esas entradas y sus árboles se liberan. Regla local: basta mirar el bloque para saber qué se libera.

### 2. Sintaxis: caminos de asignación

```
asignación  ::= objetivo "=" expresión
objetivo    ::= identificador
              | objetivo "." identificador
              | objetivo "[" expresión "]"
```

El objetivo del 0002/0003 (un identificador) es el caso base. Un objetivo bien formado se llama **lvalor** `ℓ`. No se admite ningún otro síntagma a la izquierda de `=` (`f() = 1`, `1 = 2`, `Punto(x: 1, y: 2).x = 1` son error estático — §8).

### 3. Semántica de valor (la regla de copia)

- **Asignación** `x = e`: se evalúa `e` a un valor `v` y se guarda una **copia** de `v` en `x`: `σ' = σ[x ↦ copia(v)]`. Después, `x` y cualquier otra variable que tuviera `v` son independientes: escribir en una no se observa en la otra.
- **Retorno** `return e`: el valor que entrega es una copia; el árbol del llamador se libera al salir de su bloque.
- **Argumentos (por valor)**: el parámetro denota, durante la llamada, una **vista de solo lectura** del árbol del llamador. Es una excepción a la disjointness de §1 que no es observable: el cuerpo no puede escribirla (§6) y no puede guardarla sin copiar (asignación = copia). Costo cero en el modelo.
- **Capturas** (0003 §5): el literal copia sus variables libres al crearse — ya es copia; este RFC la confirma como parte de la regla.
- **Optimización permitida**: el compilador puede eliminar una copia cuando demuestre que es inobservable (mismo árbol, nadie escribe en él antes de que muera). La conducta observable nunca cambia: la regla es la semántica, no el costo.

### 4. Escritura en sitio: juicio de lvalor

- **Lectura de caminos** (ya existe en el 0002): `Γ ⊢ e : T` para `e[i]` exige `T = [T']` (o mapa) y `Γ ⊢ i : Int` (o la llave del mapa); `e.f` exige struct con campo `f`.
- **Lvalor** `Γ ⊢ ℓ : T loc`:

$$\frac{x : T \in \Gamma \quad x \text{ no es parámetro sin permiso} \quad x \text{ no es variable de bucle}}{\Gamma \vdash x : T \ loc} \quad \text{(loc-var)}$$

$$\frac{\Gamma \vdash \ell : T \ loc \quad campos(T) = \ldots f : T' \ldots}{\Gamma \vdash \ell.f : T' \ loc} \quad \text{(loc-campo)}$$

$$\frac{\Gamma \vdash \ell : [T'] \ loc \quad \Gamma \vdash i : Int}{\Gamma \vdash \ell[i] : T' \ loc} \quad \text{(loc-índice)} \qquad \frac{\Gamma \vdash \ell : Map[K,V] \ loc \quad \Gamma \vdash k : K}{\Gamma \vdash \ell[k] : V \ loc} \quad \text{(loc-llave)}$$

- **Escritura**: si `Γ ⊢ ℓ : T loc` y `Γ ⊢ e : T'` con `T' ⊆ T` (subconjunto del 0002), la sentencia `ℓ = e` es válida. Las reglas de tipo y alcance del camino (`[T]`, struct, llave de mapa, índices) son **exactamente las de lectura del 0002**: los errores son los mismos mensajes.
- **Guardas de permiso** (extienden el 0003 §4):
  - `ℓ` cuya raíz es un parámetro **sin** `change` → error `cannot assign to immutable parameter ...` (mismo mensaje del 0003).
  - `ℓ` cuya raíz es la variable de un `each` → error `cannot assign to loop variable ...` (mismo mensaje del 0003).
  - `ℓ` cuya raíz es una captura dentro de un literal: la captura **es** una variable local del literal (copia del 0003 §5); escribir en ella cambia solo esa copia, nunca el exterior. Permitido y sin efecto fuera.
  - Parámetro con `change` en la firma **y** `change` en la llamada (0003 §4): su raíz denota el almacenamiento del llamador; escribir en `v[0]`, `v.f` o `v` completo se observa en el llamador.

### 5. Evaluación

- **Resolución de camino**: `addr(x.f[i] ...)` recorre el árbol de `σ(x)` hasta el nodo hoja del camino; cada paso es una lectura (con las comprobaciones del 0002: alcance de campo, índice en rango — §8).
- **Escritura**:

$$\frac{\langle e, \sigma \rangle \to^* \langle v, \sigma_1 \rangle \quad addr(\ell, \sigma_1) = a}{\langle \ell = e, \sigma \rangle \to \langle \ell = v, \sigma_1[a \mapsto v] \rangle} \to \sigma_1[a \mapsto v]$$

  Es decir: se evalúa la expresión, se comprueba el camino y se reemplaza **el nodo apuntado**; el resto del árbol queda igual.
- **Índice fuera de rango al escribir**: mismo fallo en tiempo de ejecución y mismo mensaje que la lectura (`index ... out of range ...`).
- **Mapas**: `m[k] = e` **inserta o actualiza**; escribir una llave ausente la agrega con su valor. La lectura de llave ausente no cambia (0002).
- **`each`** (0003 §6): itera sobre una copia instantánea de la secuencia; escribir en la lista durante el bucle no cambia lo que el bucle recorre.
- **Texto y bytes**: no tienen escritura por índice (las reglas de lectura ya los rechazan; el lvalor ni siquiera se forma).

### 6. Permisos: quién escribe

El permiso de escritura es **local a la variable dueña** y se pide/concede igual que el `change` del 0003:

| Raíz del lvalor | Escritura permitida cuando... |
|---|---|
| variable propia del bloque | siempre (es la dueña) |
| parámetro con `change` (firma y llamada) | siempre — escribe el almacenamiento del llamador |
| parámetro sin `change` | nunca — error estático |
| variable de bucle | nunca — error estático |
| captura en un literal | sí, pero solo toca la copia local |
| resultado de función, literal, camino sobre temporal | nunca — no es lvalor (§8) |

Cadena de permiso: `f(change xs)` y dentro `g(change v)` con `v` el parámetro de `f` es válido: el permiso se transmite explícitamente, nunca implícitamente. Lo que no se puede es guardar una vista: no existe sintaxis que almacene un puntero (§7).

### 7. Propiedades y teoremas

- **T1 — Sin aliasing observable.** Si `x ≠ y` son variables en `σ` y ninguna es vista de parámetro en curso, sus árboles son disjuntos; escribir a través de `x` no cambia nada observable a través de `y`. *Demostración:* la asignación copia (§3), los argumentos por valor son de solo lectura y no escapan (§3), las capturas copian (0003 §5); por inducción sobre la derivación de `σ`.
- **T2 — Sin fugas ni dobles liberaciones.** Cada árbol tiene exactamente un dueño (la variable que lo guarda); al salir del bloque se liberan exactamente las entradas de ese bloque, ni más ni menos. *Demostración:* localidad — solo el bloque contiene las sentencias que crean/escriben sus variables; al salir, ninguna instrucción posterior puede nombrarlas (T3).
- **T3 — Sin referencias guardables.** No hay valor que denote "un lugar ajeno": toda construcción que podría guardar una referencia (asignación, retorno, captura) copia. Por lo tanto no hay punteros colgantes posibles, ni uso-after-free en programas bien tipeados.
- **T4 — Determinismo.** La escritura depende solo de `σ` y del objetivo; dos ejecuciones iguales escriben igual (el 0000 §4 exige conducta observable definida).

La liberación **no es observable** en el oráculo (no hay API de memoria): el intérprete de referencia la representa con el recolector de Python y el compilador debe cumplir el modelo — se revisa, no se automatiza (§Criterios).

### 8. Errores

Mensajes nuevos (estilo 0002/0003, byte a byte en las pruebas):

```
error: invalid assignment target
  --> archivo.tino:L:C
   |
L |     f() = 1
   |     ^^^^^^
   = help: assign to a variable, a field like 'p.x', or an index like 'xs[i]'
```

Se **reutilizan** sin cambio (reglas de lectura y permisos del 0002/0003):

- `cannot assign to immutable parameter 'v'` + help `declare it as 'change v: T' to allow assignment`
- `cannot assign to loop variable 'x'` + help `use a variable declared before the loop`
- `index {i} out of range for list of length {n} (line {L})` (lectura y escritura)
- `struct has no field 'f'` + note `fields: ...`
- mensajes de tipo del camino (`[T]`, llave de mapa) tal cual los da el 0002 al leer

### 9. Límites y decisiones explícitas

- **Sin move semantics.** El dueño nunca cambia de variable por asignación; quien quiere "mover" escribe el valor y el anterior se reemplaza (la copia del viejo se libera). La simplicidad es la garantía.
- **Sin operadores compuestos** (`xs[i] += 1`): se escribe `xs[i] = xs[i] + 1`. Futuro RFC si hace falta.
- **Escritura en índice con `change` como argumento** (`f(change xs[0])`) no está permitida: el 0003 exige que el argumento `change` sea una variable; se mantiene.
- **Concurrencia**: este modelo es la base del 0007 (permisos de dueño para compartir entre hilos); aquí todo es monohilo.

## Criterios de aceptación

- [ ] Cada forma nueva (§2) y cada regla (§3–§6) tiene tipado y evaluación en este RFC, sin huecos.
- [ ] Pruebas del intérprete: independencia (`ys = xs; ys[0] = 1` no toca `xs`), escritura en sitio (lista, campo, mapa con inserción, caminos anidados), permisos (parámetro sin `change`, variable de bucle, captura que no sale, `change` en firma y llamada con escritura visible), `each` con escritura simultánea, retorno con agregado, índice fuera de rango al escribir.
- [ ] **Pruebas compilador-vs-intérprete** (oráculo, mismo harness): mismo stdout, mismo stderr, mismo código de salida en los programas nuevos.
- [ ] Golden tests: el mensaje nuevo de §8 byte a byte y los reutilizados siguen pasando.
- [ ] **Prueba de mutación:** romper a propósito la copia de §3 (compartir en asignación) o la guarda de permiso de §4 hace fallar las pruebas.
- [ ] Compatibilidad: los 57 programas del oráculo (27 del 0002 + 30 del 0003) siguen idénticos y las 91 pruebas de `tests/spec/` siguen verdes.
- [ ] Revisión (no automatizable): teoremas §7 enunciados y la demostración de T2 revisada por el dueño del proyecto.
- [ ] Este RFC no contradice el 0000, 0001, 0002 ni 0003 (captura por copia 0003 §5, permisos 0003 §4, pendiente 7 del 0001 §11, frontera del 0003).

## Compatibilidad

- **Extiende** el 0002: la asignación gana caminos; las reglas de lectura de índices y campos no cambian, solo se aplican también a la izquierda de `=`.
- **Extiende** el 0003: `change` se refina — ahora también autoriza escritura en sitio a través del parámetro; sus seis errores y sus mensajes no cambian.
- **Resuelve** el pendiente 7 del 0001: la copia es la regla y está enunciada; el compilador puede omitirla solo cuando es inobservable.
- **Confirma** el 0001 §6: un dueño por valor, liberación al salir del bloque, sin referencias guardables.
- **Los .tex** (`research/thesis.tex` y `thesis-en.tex`) se actualizan en paridad con este RFC en el mismo ciclo de implementación.

## Fuera de alcance de este RFC

Contratos (0005), certificado (0006), concurrencia (0007), biblioteca y módulos (0008). También: move semantics, borrow checking, operadores compuestos, escritura como argumento `change`, reasignación de campos con inicializador condicional, y cualquier forma de referencia guardable.

## Implementación (commits planeados, tras aprobar)

1. `RFC 0004: intérprete de referencia — semántica de valor, lvalues, escritura en sitio (spec/)`
2. `RFC 0004: pruebas del intérprete (spec)`
3. `RFC 0004: compilador — caminos de asignación, escritura en sitio, permisos`
4. `RFC 0004: pruebas compilador-vs-intérprete + mutación`
5. `RFC 0004: .tex en paridad (thesis.tex, thesis-en.tex)`
6. Estado `implementado` cuando todos los criterios pasen.
