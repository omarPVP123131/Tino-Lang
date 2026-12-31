# RFC 0007 — Concurrencia sin carreras

- **Estado:** implementado
- **Fecha:** 2026-12-21
- **Decide:** el modelo de concurrencia del lenguaje — tareas lanzadas con `spawn`, canales tipados con transferencia por movimiento (`send`/`recv`), bloques compartidos con permiso de dueño lineal (`Shared`/`Permit`) —, su análisis estático de linealidad y movimiento, el scheduler cooperativo determinista de la primera versión y la evolución declarada a hilos del sistema, y cómo se relacionan con los contratos (0005) y el certificado (0006). Cierra la promesa del 0000 («concurrencia sin carreras desde el inicio») y la del 0001 §6 («compartir solo con permiso comprobable»), y responde en la parte de concurrencia a la hipótesis (b) de la tesis («seguridad de memoria y de concurrencia demostrable»). Seguridad en la interfaz: **ningún dato se comparte sin capacidad única comprobable, y el certificado sigue obligando en cada tarea**.

## Motivación

El 0004 dejó el terreno abonado: semántica de valor (asignar copia), dueño único por bloque y **sin aliasing observable** (T1: dos variables nunca denotan el mismo árbol mutable). Si nada se aliasa, la única memoria mutable compartida posible son los objetos que este RFC crea a propósito — canales y bloques compartidos — y ambos nacen con un único dueño.

La tesis ya decidió la forma («híbrido desde la primera versión — permisos de dueño para compartir memoria y canales para mensajería», decisiones consolidadas), y el 0001 fijó la regla («sin actores ni hilos sueltos: compartir solo con permiso comprobable»). Este RFC concreta el mecanismo con la misma disciplina de los anteriores: lo que no se puede demostrar, no compila; lo que el scheduler no puede garantizar, el RFC lo declara fuera de alcance en vez de prometerlo.

Decisiones de diseño (con el dueño del proyecto, diciembre de 2026):

1. **Semántica primero; sustrato después.** El modelo (tareas, canales, permisos) es independiente del horario. La primera versión corre sobre **hilos verdes cooperativos deterministas** en un solo hilo del sistema: mismo programa, mismo stdout, siempre (el oráculo puede comparar programas concurrentes). La evolución a hilos del sistema (paralelismo real) conserva la semántica y la garantía de §7: es un cambio de sustrato, no de lenguaje.
2. **Solo se comparte por canales (con movimiento) y por permiso.** Enviar **transfiere** el valor: el emisor pierde la variable (sin copias, propiedad única literal). La memoria compartida mutable existe solo como bloques `Shared` cuyo acceso exige la capacidad única —el handle del dueño o un `Permit`— que se mueve entre tareas pero nunca se duplica.
3. **Los contratos no cambian de naturaleza.** Lanzar una función con `requires` demuestra esos `requires` en el sitio de lanzamiento (nueva clase de sitio `spawn` en el certificado); el valor devuelto por la tarea se descarta, así que sus `ensures` no son obligación en ningún sitio (las demostraciones internas del cuerpo siguen generándose con normalidad). Dentro de las tareas, las llamadas por nombre obligan como siempre. Las lecturas de bloques compartidos (`get`) son **opacas** para el demostrador: el estado de flujo de una tarea no sigue valores que otra tarea pudo escribir (degradación sana, §5.3).

## Especificación

### 1. Tareas y lanzamiento

Una **tarea** es una ejecución concurrente con su propio estado local (variables, cons, flujo). Se lanza con una sentencia `spawn` cuyo operando es una llamada:

```
spawn f(argumentos)            -- f es una función definida por el usuario (por nombre)
spawn (x: Int): none          -- un literal de función, con captura por copia (0003 §5)
    cuerpo
(5)
```

- `spawn` es palabra de biblioteca con forma especial (§6): no consume reservas (las 16 palabras del 0001 §3 quedan intactas). Si el usuario define su propio `spawn`, la forma sentencia se desactiva.
- Los argumentos se evalúan como en una llamada (copia por valor, 0004 §3), **salvo** los de tipo lineal (`Shared`, `Permit`), que se **mueven** (§4): así entra una capacidad en la tarea.
- El valor devuelto por la tarea, si lo hay, se descarta. No hay `join`: las tareas se comunican por canales y permisos.
- El programa termina cuando **todas** las tareas han terminado, no cuando `main` retorna: si `main` acaba con tareas vivas, estas siguen hasta el final. Una tarea bloqueada para siempre no cuelga el programa: es un **deadlock** (§5.4) y sale con error.
- `return`, `stop` y `skip` son locales a la tarea que los ejecuta.

### 2. Canales

`Chan(T)` es un tipo constructor nuevo (como `List(T)`): una cola FIFO acotada de valores `T`, creada por la función de biblioteca `channel(cap)`:

```
c: Chan(Int) = channel(3)     -- capacidad 3; channel(0) es con cita (rendezvous)
send(c, v)                    -- mueve v a la cola; bloquea si está llena
x: Int = recv(c)              -- bloquea si está vacía; x es el nuevo dueño del valor
```

- **Enviar mueve.** Si el segundo argumento de `send` es una variable, esta queda *movida* (§4): no puede usarse hasta que se le asigne un valor nuevo. Si es una expresión (una llamada, un literal), no hay nada que mover. El tipo del argumento debe ser subconjunto del `T` del canal.
- `Chan(T)` es un **handle**: asignarlo copia el handle (ambas variables denotan la misma cola), como un descriptor de archivo. Es la única excepción a la copia profunda del 0004, y es deliberada: un canal existe para ser compartido; sus operaciones son atómicas por construcción (una cola, un turno, §5).
- `recv` devuelve un valor `T` del que el receptor es el único dueño. No hay `close` en esta versión (§9): un canal vive hasta el fin del programa; quedarse esperando un envío que nunca llega es un deadlock detectable (§5.4), no un silencio.
- `channel(cap)` con `cap < 0` es error de ejecución (`channel capacity (line L)`). Con capacidad 0, `send` bloquea hasta que un `recv` acepte el valor (cita directa).

### 3. Bloques compartidos y permisos

`Shared(T)` envuelve un bloque mutable de tipo `T`. `shared(v)` lo crea con el valor `v` (copia inicial). El bloque se accede **exclusivamente** a través de una capacidad, y en cada instante existe **exactamente una**:

- el **handle del dueño**: la variable `Shared(T)` viva;
- o un **`Permit(T)`**: la capacidad transferida a otra tarea.

Operaciones (biblioteca, §6):

```
s: Shared(Int) = shared(0)
p: Permit(Int) = permit(s)     -- mueve s: mientras p vive, s no puede usarse
set(p, 41)                     -- escribe el bloque (copia el valor)
n: Int = get(p)                -- lee el bloque (copia del valor)
s2: Shared(Int) = reclaim(p)   -- consume p y devuelve el handle
n2: Int = get(s2)              -- el dueño vuelve a leer
```

- `permit(s)` **mueve** el handle `s` y devuelve el `Permit`. `reclaim(p)` **consume** el `Permit` y devuelve el handle. `get`/`set` aceptan handle o permit (quien lo tenga en la mano) — pero solo una de las dos capacidades existe a la vez, así que nunca hay dos accesores.
-­ `Shared(T)` y `Permit(T)` son **tipos lineales** (§4): se mueven en cada transferencia (asignación, argumento, retorno, envío, captura prohibida) y nunca se copian. No pueden guardarse dentro de listas, structs ni mapas en esta versión, ni pasarse como parámetro `change` (error estático, §7).
- El bloque se libera cuando la variable `Shared` viva que lo posee sale de su bloque (0004 §1): la cadena de capacidades es serial —handle→permit→handle—, así que siempre hay una única variable viva que posee el bloque, y liberarla una sola vez es la regla local de siempre.
- `set(p, v)` exige `v ⊆ T` y copia `v` en el bloque. `get` devuelve una copia del valor actual: el llamante es dueño de su copia, no del bloque (0004 intacto para todo lo demás).

### 4. Linealidad y movimiento (chequeo)

El chequeador añade un análisis de flujo **movido/vivo** por variable, independiente del de tipos:

- Cada variable nace `viva`. Tras `send(c, x)` (x variable), `permit(s)`, `reclaim(p)` (consume p), y entregar una variable **lineal** como argumento, asignarla o devolverla, la variable queda **movida**. Asignarle un valor nuevo la revive.
- Usar una variable movida —leerla, escribirla por camino, capturarla, moverla otra vez— es error estático: `use of moved value '<x>' (line L)`. La comprobación es de flujo: en un `if`, tras la unión, una variable está `viva` solo si lo está en **todos** los brazos (si se movió en uno, su uso posterior es error aunque en tiempo de ejecución esa rama no se tomara); en bucles se itera hasta el punto fijo (moverse dentro del cuerpo y usarse al inicio de la siguiente vuelta es error salvo reasignación previa).
- Capturar una variable lineal en un literal es error (`linear value '<x>' cannot be captured`) —la captura copia (0003 §5), y copiar una capacidad duplicaría el acceso—; se pasa como argumento (movimiento). Capturar una ya movida es el error de uso anterior.
- Los parámetros `change` no admiten tipos lineales (su semántica copia-escribe-de-vuelta, 0004 §6, contradice la linealidad).

El análisis es de propósito local (por función y por tarea): no cruza llamadas —los argumentos lineales se mueven al entrar, y lo que la tarea haga con ellos tiene su propio análisis—.

### 5. Ejecución: scheduler v1 y memoria

§5.1 **Scheduler cooperativo determinista.** La primera versión corre todas las tareas en un hilo del sistema con un scheduler FIFO propio:

- La cola de ejecución es FIFO. Una tarea corre hasta que **bloquea** (`send` a cola llena, `recv` de cola vacía) o **termina**. `spawn` no cede el turno (el hijo va al final de la cola); `send`/`recv` que no bloquean tampoco ceden el turno.
- Al desbloquearse, la tarea despertada va al final de la cola. Así, el entrelazado de `print` y de comunicaciones es **determinista**: el mismo programa produce siempre la misma salida, y el oráculo puede comparar programas concurrentes byte a byte.
- Una tarea que nunca bloquea ni termina no cede jamás (limitación declarada de lo cooperativo): puede hacer esperar a las demás, no corromperlas.

§5.2 **Runtime (compilador).** Las pilas de tarea se asignan con `mmap` (8 MiB por tarea, retenidas hasta el fin del proceso: en v1 no se liberan al terminar la tarea) y el cambio de contexto es un intercambio de registros guardados en los únicos puntos de bloqueo —no hay preempción que interrumpa a media sentencia—. Los canales son colas circulares con dos colas de espera (emisores y receptores), protegidas por el turno único del scheduler: en v1 no hace falta ningún cerrojo porque solo una tarea corre a la vez. Este es exactamente el punto que cambia con los hilos del sistema (§5.5): la cola necesitará sincronización del runtime, pero ninguna sentencia del lenguaje lo nota.

§5.3 **Contratos y certificado con concurrencia.** El estado de flujo de cada tarea es local (como el de una función en el 0005): sin memoria compartida mutable que seguir, el replay del 0006 no cambia de modelo. Dos precisiones:

- `get(...)` es opaco para el demostrador: su forma entera es un átomo opaco nuevo y su conjunto finito es el del tipo (nunca el valor que otra tarea pudo haber escrito). Probar cosas sobre `get` usa solo cotas del tipo declarado —sano, aunque débil— y el productor y el verificador aplican la misma regla.
- `set(...)` no toca el estado local (escribe en el bloque, no en una variable).

§5.4 **Deadlock.** Si la cola de ejecución queda vacía con tareas vivas, ninguna puede avanzar jamás: el scheduler lo detecta y el programa sale con `deadlock (line L)`, donde `L` es la línea de la operación bloqueada (`send`/`recv`) de la tarea bloqueada creada antes. Nunca hay un cuelgue silencioso.

§5.5 **Evolución a hilos del sistema (declarada, no en esta versión).** Sustituir el scheduler por hilos reales cambia el sustrato, no las reglas: la unicidad de capacidad (§3) y el movimiento (§4) ya garantizan que no hay dos accesos concurrentes a un bloque, y las operaciones de canal son atómicas por construcción. Lo que no se promete entonces es el *orden* entre tareas que compiten (dos receptores esperando un canal): la v1 lo fija por FIFO; el programa que necesite la misma salida en ambos sustratos no debe depender de ese orden.

### 6. Palabras de biblioteca y sintaxis

Sin palabras reservadas nuevas (presupuesto de 16 intacto, 0001 §3). Son palabras de biblioteca —como `print`—, reconocidas por el chequeador solo si el usuario no las ha definido (si define su `send`, su `send` es una función suya y no hay movimiento ni bloqueo):

| Palabra | Uso | Observación |
|---|---|---|
| `spawn` | sentencia `spawn <llamada>` | forma especial del parser (§1) |
| `channel(cap)` | `Chan(T)` | el tipo se lee del contexto; `cap < 0` es error de ejecución |
| `send(c, v)` | — | **mueve** `v` si es variable (§2) |
| `recv(c)` | `T` | bloquea si está vacío |
| `shared(v)` | `Shared(T)` | crea el bloque con una copia de `v` |
| `permit(s)` | `Permit(T)` | **mueve** el handle `s` |
| `reclaim(p)` | `Shared(T)` | **consume** el permit |
| `get(h)` / `set(h, v)` | lee/escribe el bloque | `h` es handle o permit; `get` es opaco (§5.3) |

Tipos nuevos: `Chan(T)`, `Shared(T)`, `Permit(T)` — constructores como `List(T)`, con `T` cualquier tipo del lenguaje salvo los propios lineales (un `Chan(Chan(Int))` sí vale; un `Shared(Permit(Int))` no: un bloque no puede contener una capacidad, §3).

### 7. Errores

Estáticos (salida 2, estilo rustc, como el resto del lenguaje):

| Mensaje | Cuándo |
|---|---|
| `use of moved value '<x>'` | leer/escribir/capturar una variable movida (§4) |
| `linear value '<x>' cannot be captured` | capturar un `Shared`/`Permit` en un literal (§4) |
| `linear value cannot be stored in a <lista/struct/mapa>` | meter una capacidad en un agregado (§3) |
| `change parameter cannot have linear type` | parámetro `change` de tipo `Shared`/`Permit` |
| `spawn requires a call` | `spawn` sin llamada por nombre ni literal (§1) |
| tipo de canal no compatible | `send`/`recv` sobre un no-`Chan`, o valor fuera de `T` |

De ejecución (salida 1, sin ejecutar nada más):

| Mensaje | Cuándo |
|---|---|
| `deadlock (line L)` | scheduler sin tareas ejecutables (§5.4) |
| `channel capacity (line L)` | `channel(cap)` con `cap < 0` |

### 8. Propiedades y teoremas

- **T1 — Sin carreras de datos.** Todo acceso a un bloque `Shared` lo hace el único poseedor de la capacidad existente en ese instante (handle o permit, §3); por linealidad (§4) ningún otro acceso puede existir a la vez. Las operaciones de canal son atómicas por construcción (una cola, operaciones serializadas por el scheduler/runtime). Por tanto no hay dos accesos concurrentes —uno de ellos escritura— a ningún bloque. *Demostración:* inducción sobre la cadena de capacidades (crear→permit→reclaim) y sobre el análisis movido/vivo: en cada punto del flujo hay como máximo una capacidad viva por bloque, y `get`/`set` exigen tenerla en la mano.
- **T2 — Propiedad única en tránsito.** Un valor enviado tiene un único dueño antes (el emisor, hasta el `send`) y después (el receptor); el análisis de §4 prohíbe todo uso intermedio. Con 0004-T2 (un dueño por árbol), cada árbol se libera exactamente una vez aunque cruce tareas.
- **T3 — Nada se cuelga en silencio (v1).** Con tareas bloqueadas solo en `send`/`recv` y un scheduler que siempre corre la cabeza de la cola si existe, la cola vacía con tareas vivas implica que ninguna avanzará jamás: el deadlock se detecta y se reporta (§5.4), nunca es un cuelgue.
- **T4 — Compatibilidad secuencial.** Un programa sin `spawn`, canales ni compartidos se comporta exactamente como en 0002–0006: ni el análisis movido/vivo (sin envíos ni lineales, todo vive) ni el scheduler alteran su ejecución.
- **T5 — Alcance honesto (hereda el T5 del 0006).** El certificado prueba las obligaciones de contrato de cada tarea con estado local (§5.3); la corrección de concurrencia (T1–T3) descansa en el chequeador de linealidad y en el runtime, no en el certificado. Y como en el 0006: el certificado no demuestra que el ELF implemente a la fuente.

## Criterios de aceptación

- [ ] Intérprete: `spawn` con funciones por nombre y literales, canales con movimiento (usar lo movido es error estático con su mensaje), `Shared`/`Permit` lineales (captura y almacenamiento prohibidos), scheduler FIFO determinista y `deadlock` reportado; los programas concurrentes del oráculo dan el mismo stdout en el intérprete y en el compilador en cada ejecución.
- [ ] Pruebas del intérprete: ping-pong por canal, productor-consumidor con capacidad 0 y con capacidad > 0, dos tareas pasando un `Permit` de ida y vuelta, `spawn` desde dentro de una tarea, deadlock simple detectado, los seis errores estáticos de §7 y la interacción con contratos (un `requires` no demostrado en el sitio de `spawn` no compila).
- [ ] Compilador: codegen de tareas (pilas `mmap`, cambio de contexto en los bloqueos), runtime de canales, y los mismos errores estáticos con el mismo texto que el intérprete.
- [ ] Certificado: el sitio de `spawn` emite entrada (nueva clase `spawn`, §5.3) y el núcleo espec↔compilador sigue byte-idéntico en todo el oráculo, incluidos los programas concurrentes nuevos; el verificador los acepta.
- [ ] **Prueba de mutación + sondas:** romper a propósito el análisis movido/vivo (aceptar el uso tras `send`) o permitir copiar un `Permit` (duplicar la capacidad) hace fallar pruebas —el segundo debe ser cazado por una sonda ejecutable, no solo por el chequeador—; cambiar el orden del scheduler rompe la salida esperada de los programas concurrentes del oráculo.
- [ ] Compatibilidad: los 89 programas del oráculo y las pruebas de `tests/spec/` siguen verdes; ningún programa secuencial cambia de conducta (T4).
- [ ] Revisión (no automatizable): teoremas §8 enunciados y la demostración de T1 revisada por el dueño del proyecto.
- [ ] Este RFC no contradice el 0000, el 0001 (la regla «permiso comprobable» se adopta tal cual), el 0003 (captura por copia: los lineales quedan fuera, §4) ni el 0004 (la semántica de valor se mantiene; `Chan` es su única excepción declarada, §2).

## Compatibilidad

- **Confirma** el 0000 («concurrencia sin carreras desde el inicio»), el 0001 §6 (compartir solo con permiso comprobable: el `Permit` es ese permiso, lineal y demostrable), la decisión consolidada de la tesis («permisos de dueño para compartir memoria y canales para mensajería») y el 0004 (la propiedad única se extiende a los valores en tránsito sin tocar la semántica de valor).
- **Extiende** el 0003: `spawn` de literales reutiliza la captura por copia existente… con la salvedad de §4 para lineales.
- **Extiende** el 0005/0006: un sitio de obligación nuevo (`spawn`) para los `requires` de la función lanzada; el replay y el formato no cambian en nada más. Un verificador de la versión anterior rechaza un certificado con entradas `spawn` como malformado —los certificados son artefactos por binario y ningún binario anterior los emite—, así que el formato sigue siendo `TINO-CERT-1`.
- **Los .tex** (`research/thesis.tex` y `thesis-en.tex`) se actualizan en paridad con este RFC en el mismo ciclo de implementación: la decisión «Concurrencia» se precisa con el mecanismo y el párrafo de Estado pasa a contar el 0007 como implementado.

## Fuera de alcance de este RFC

Hilos del sistema y paralelismo real (§5.5: evolución declarada del sustrato, no de la semántica), `close` de canales y `select`/recepción concurrente, paso de capacidades dentro de agregados, cancelación de tareas, prioridades y `sleep`/temporizadores, memoria compartida sin permiso (aunque sea «solo lectura»: lo de solo lectura se expresa enviando una copia), y cualquier primitiva de sincronización que no sea el canal y el permiso.

## Implementación (commits planeados, tras aprobar)

1. `RFC 0007: intérprete de referencia — tareas, canales con movimiento y permisos (spec/)`
2. `RFC 0007: pruebas del intérprete (spec)`
3. `RFC 0007: compilador — spawn, runtime de tareas y canales, análisis de movimiento`
4. `RFC 0007: pruebas compilador-vs-intérprete + mutación (movimiento y permisos)`
5. `RFC 0007: .tex en paridad (thesis.tex, thesis-en.tex)`
6. Estado `implementado` cuando todos los criterios pasen.
