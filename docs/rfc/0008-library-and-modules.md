# RFC 0008 — Biblioteca estándar y módulos

- **Estado:** implementado
- **Fecha:** 2026-12-21
- **Decide:** los módulos con `use "ruta.tino"` (carga de varios archivos, expansión por declaraciones, colisiones, ciclos), el conjunto inicial de la biblioteca estándar más allá de `print` (`push`, `read`, `save`, `text`) como palabras de biblioteca sombreadas por el usuario, y cómo el certificado liga las fuentes de todos los módulos (formato `TINO-CERT-2` solo cuando hay módulos; los programas de un solo archivo no cambian ni un byte). Recoge lo diferido por el 0000 (paso 8 del plan: «biblioteca, bibliotecas de C, plataformas»), el 0001 §3 («los nombres de la biblioteca (`print`, `push`…, 0008)»), la regla de lectura del 0002 (defecto 4 del 0001: `read` en `Text` valida, en `Bytes` conserva), las fronteras del 0003 («biblioteca más allá de `print`, módulos `use` → 0008») y el fuera de alcance del 0005. Seguridad en la interfaz: **ningún archivo se carga sin path verificable, y el certificado sigue ligando todo lo que se ejecutó**. Sin gestor de paquetes y sin red (decisión consolidada de la tesis).

## Motivación

Hasta hoy todo programa es un solo archivo y un cálculo cerrado: no hay entrada salvo argumentos, y ni siquiera las listas pueden crecer —`+` es solo numérico o de texto, asignar en el índice `len` es «fuera de rango» y no existe `push`—. Las palabras de biblioteca que ya existen (`print` y las de concurrencia del 0007) fijaron el mecanismo correcto: nombres comunes que el chequeador reconoce solo si el usuario no los definió. Este RFC extiende ese mecanismo a una biblioteca mínima pero completa para programas reales de terminal —construir listas, leer y escribir archivos— y añade la carga de varios archivos con `use`, que la tesis ya decidió («`use "ruta.tino"`; sin gestor de paquetes y sin red»).

Decisiones propuestas (a aprobar con el borrador):

1. **Los módulos son expansión de declaraciones.** Cargar un archivo con `use` recoge sus declaraciones de primer nivel (funciones, alias, structs) en el espacio global del importador, transitivamente y con deduplicación por ruta canónica (el diamante importa una sola vez). No hay ejecución al cargar: un módulo es una biblioteca, no un programa.
2. **La biblioteca es pequeña y crece por palabras.** `push`, `read`, `save` y `text` se suman a `print` y a las primitivas del 0007 bajo la misma regla de sombreado. Nada reservado nuevo.
3. **El certificado v2 existe solo si hay módulos.** Con un solo archivo, el certificado sigue siendo `TINO-CERT-1` byte a byte (el corpus del oráculo no se entera). Con módulos, la cabecera liga cada fuente por SHA-256; las entradas de sitio no cambian de formato, porque el nombre de la función ya es único en el programa expandido (toda colisión es error estático) y con él se identifica el archivo sin índice extra.

## Especificación

### 1. Módulos: `use "ruta"`

En el primer nivel de un programa puede aparecer:

```
use "utilidades.tino"
```

- La ruta es un literal `Text`, **relativa al directorio del archivo que importa** (no al directorio de trabajo). La identidad de un módulo es su ruta canónica (enlaces resueltos): dos rutas que designan el mismo archivo —tras `..` o por un enlace simbólico— son el mismo módulo y se cargan una sola vez.
- `use` solo vale en el primer nivel. Dentro de una función o un bloque es error estático.
- **Qué se importa:** las declaraciones de primer nivel del módulo destino —definiciones de función, alias de tipo y declaraciones de struct— y, transitivamente, las de los módulos que él importa. Las funciones importadas son funciones normales: llamables por nombre, con sus contratos obligando (0005) y lanzables con `spawn` (0007).
- **Qué no puede tener un módulo:** sentencias de primer nivel ejecutables (un módulo no es un programa: si el archivo destino tiene expresiones sueltas de primer nivel o un `main`, importarlo es error estático). El programa principal es el único con `main`.
- **Colisiones:** importar un nombre ya definido —por el propio archivo o por otro módulo— es error estático, con los mensajes de duplicado que el chequeador ya usa en un solo archivo (`function '<x>' is already defined`, `type '<x>' is already defined`). Sin sombreado entre archivos: dos definiciones del mismo nombre harían ambiguo todo sitio del certificado.
- **Ciclos:** permitidos. Cargar no ejecuta nada, así que no hay orden de inicialización que un ciclo pueda romper —igual que la recursión mutua entre funciones de un mismo programa, que ya funciona—. El cargador recorre el grafo de `use` con un conjunto de visitados: cada archivo se indexa una vez (orden de carga en §3) y el recorrido termina siempre. La expansión es un conjunto de archivos, no una secuencia con efectos.
- **Sin ejecución al cargar:** importar no ejecuta nada del módulo. No hay inicializadores de módulo ni efectos al cargar: el orden de carga solo fija el índice de cada archivo en el certificado (§3), no una semántica observable.

### 2. Biblioteca estándar inicial

Palabras de biblioteca, misma regla que `print` y las primitivas del 0007: si el usuario define el nombre (en su archivo o en un módulo importado), la palabra es suya y la biblioteca no aplica. Sin palabras reservadas nuevas. Operaciones:

| Palabra | Uso | Observación |
|---|---|---|
| `push(xs, v)` | `[T]` | devuelve `xs` con `v` añadido al final; si `xs: [T]` y `v ⊆ T` el resultado es `[T]`, y en general el elemento se ensancha a `T ∪ tipo(v)` (como en un literal); un lineal no puede entrar en una lista de elemento declarado no lineal (0007 §4) |
| `read(ruta)` | `Bytes` | lee el archivo completo, crudo; error de ejecución si no existe o no se puede leer |
| `text(b)` | `Text` | valida UTF-8: error de ejecución si los bytes no son UTF-8 válido (la regla del 0002, defecto 4, sin `?` silenciosos) |
| `save(ruta, datos)` | `none` | escribe `datos: Bytes` (crea o reemplaza); error de ejecución si no se puede escribir — nunca un `true` falso |

Notas de diseño:

- **`push` es pura.** Devuelve la lista nueva; quien quiera construir escribe `xs = push(xs, v)`. La mutación en sitio sigue siendo solo por variable dueña o `change` (0004), y `push` no necesita maquinaria de permisos nueva: ligue normal, tipado por inclusión.
- **`read` siempre devuelve `Bytes`.** La validación UTF-8 es una operación explícita (`text`), no dirigida por el tipo esperado: el chequeador no adivina contextos. `text(read(ruta))` es «leer un archivo de texto»; si los bytes están rotos, error en tiempo de ejecución con su línea, no caracteres sustituidos.
- **`read` es la primera entrada del lenguaje.** Hasta hoy los programas son cerrados; el oráculo y las pruebas de paridad usarán archivos temporales con contenido conocido. Es una lectura síncrona completa (no streaming en v1) y no es un punto de bloqueo del scheduler: dentro de una tarea simplemente se ejecuta.
- Los tipos se comprueban como los de las primitivas del 0007: argumento de tipo incorrecto es error estático (`'push' needs a list`, etc.); lo opaco (un `Any` que en ejecución no es lista) lo cortan las guardas de siempre.

### 3. Certificado con varios archivos

El formato `TINO-CERT-1` (0006) liga una sola fuente por SHA-256. Con módulos hay varias fuentes ejecutadas; la ligadura debe cubrirlas todas o un módulo alterado pasaría inadvertido.

- **Sin módulos, nada cambia:** `TINO-CERT-1`, un hash, sitios `linea:columna`, byte a byte como hoy.
- **Con módulos, `TINO-CERT-2`:** la cabecera lista los módulos en orden de carga (el principal primero, índice 0; el resto en orden de primera aparición recorriendo los `use` en orden de fuente, en profundidad, deduplicando por ruta canónica —con ciclos, el conjunto de visitados corta el recorrido—):

```
TINO-CERT-2
source-sha256 <hex del archivo principal>
target-sha256 <hex | none>
modules <m>
module 1 <hex del módulo 1>
...
entries <n>
entry eK
site <kind> <name> <linea>:<columna>
...
```

  Las entradas de sitio **no cambian de formato** respecto del v1: como toda colisión de nombres es error estático (§1), el nombre de cada sitio (<kind> + <name>) ya identifica una única función del programa expandido, y con ella su archivo; el índice de módulo en la entrada sería redundante. El resto del formato (ruta, meta, hipótesis, pesos) tampoco cambia.
- **El verificador carga los mismos módulos:** dado el archivo principal, resuelve los `use` relativas a él, en el mismo orden determinista, y exige que cada SHA-256 coincida con la cabecera; un módulo ausente o alterado rechaza el certificado. El verificador sigue sin creer nada del productor: lee los archivos que la fuente nombra, no los que el certificado declare (la lista del certificado se comprueba contra la carga real).
- **El orden de carga es observable solo en el certificado.** La expansión por declaraciones no depende del orden (las colisiones son error en cualquier orden); el índice de módulo es una etiqueta determinista, no una semántica.
- **`tino install` con módulos:** el archivo autocontenido incrusta las fuentes de todos los módulos (junto a la plantilla verificadora, el payload y el certificado v2, con el pie `TINOAPP2` y la sección de fuentes por archivo: ruta y texto); el lanzador verifica desde memoria sin tocar el disco. Instalar deja de suponer «un solo archivo fuente» en el pie: el formato interno del instalado crece una tabla de módulos, sin tocar el lenguaje.

### 4. Errores

Estáticos (salida 2, estilo rustc):

| Mensaje | Cuándo |
|---|---|
| `cannot read module '<ruta>'` | el archivo de un `use` no existe o no se puede leer |
| `only declarations may be imported` | el módulo destino tiene sentencias sueltas o un `main` |
| `function '<x>' is already defined` / `type '<x>' is already defined` | colisión de nombres tras importar (§1); son los mensajes de duplicado del chequeador de un solo archivo |
| `'use' only at top level` | `use` dentro de una función o bloque |
| `'push' needs a list` / tipos de `read`/`save`/`text` | argumentos de tipo incorrecto (§2) |

De ejecución (salida 1):

| Mensaje | Cuándo |
|---|---|
| `cannot read '<ruta>' (line L)` | `read` sobre un archivo ausente o ilegible |
| `cannot write '<ruta>' (line L)` | `save` no puede escribir |
| `invalid UTF-8 (line L)` | `text(b)` con bytes que no son UTF-8 válido |

### 5. Propiedades y teoremas

- **T1 — Compatibilidad.** Un programa sin `use` ni las palabras nuevas se comporta exactamente como en 0002–0007, y su certificado sigue siendo `TINO-CERT-1` byte a byte: ni el cargador, ni la biblioteca, ni el formato nuevo tocan los programas existentes.
- **T2 — Expansión única.** El conjunto de módulos cargados y el programa expandido son deterministas: mismo grafo de `use`, mismo programa. El diamante importa cada archivo una vez (por ruta canónica), los ciclos terminan por el conjunto de visitados y toda colisión es error, así que ningún nombre es ambiguo tras la expansión.
- **T3 — Ligadura completa.** En `TINO-CERT-2`, todo archivo que aporta declaraciones al programa ejecutado está ligado por SHA-256 en la cabecera, y todo sitio de obligación nombra una función única del programa expandido: alterar un módulo —fuente o certificado— lo detecta el verificador antes de ejecutar nada («ningún binario se ejecuta sin verificar», 0006, con todas sus fuentes).

## Criterios de aceptación

- [x] Intérprete: `use` transitivo con deduplicación por diamante y ciclos que cargan bien (la expansión termina y las funciones circulares son llamables); colisión, módulo con sentencias y `use` no superior son errores estáticos con los mensajes de §4; `push` construye listas (incluido en bucles), `read`/`save`/`text` cumplen la regla del 0002 (bytes crudos siempre; UTF-8 roto es error, nunca `?`), y definir `push`/`read`/`save`/`text` en el programa sombrea a la biblioteca.
- [x] Pruebas del intérprete: módulo con funciones y contratos llamado desde el principal; alias y structs importados; la interacción de `spawn` con funciones importadas; los errores de §4; un programa que lee un archivo con `read` y escribe con `save`.
- [x] Compilador: cargador de módulos (mismo orden y misma deduplicación que el intérprete), codegen de la biblioteca (syscalls de lectura/escritura, validación UTF-8), y los mismos errores estáticos con el mismo texto.
- [x] Certificado: con módulos se emite `TINO-CERT-2` (hash por archivo en la cabecera; entradas de sitio con el mismo formato que en v1); el núcleo es byte-idéntico entre espec y compilador en los programas nuevos con módulos y el verificador Rust los acepta; sin módulos el certificado sigue siendo `TINO-CERT-1` byte a byte y el corpus del oráculo pasa intacto; `tino install` incrusta los módulos y el lanzador verifica desde memoria.
- [x] **Prueba de mutación:** ignorar un módulo en la carga (excluir sus declaraciones en silencio), aceptar una colisión, o no ligar un módulo en el certificado hace fallar pruebas —el último debe ser cazado por una sonda ejecutable: alterar un módulo tras compilar y exigir que la verificación lo rechace—; cambiar el orden de carga rompe la identidad del certificado.
- [x] Compatibilidad: los 89 programas del oráculo, las pruebas de `tests/spec/` y los programas concurrentes del 0007 siguen verdes; ningún programa anterior cambia de conducta observable (T1).

## Compatibilidad

- **Confirma** el 0000 (paso 8 del plan; «sin gestor de paquetes y sin red» tal cual), el 0001 §3 (las palabras de biblioteca no se reservan: `push` deja de ser ejemplo y pasa a ser regla), el 0002 (el defecto 4 se cierra con la regla que el propio 0002 enunció), la decisión de la tesis sobre módulos y el mecanismo de palabras de biblioteca del 0007, que se generaliza sin cambiar su regla de sombreado.
- **Extiende** el 0006: `TINO-CERT-2` aparece solo cuando hay módulos. Un verificador de la versión anterior rechaza un certificado v2 como malformado —los certificados son artefactos por binario y ningún binario anterior los emite—, y acepta los v1 exactamente como hoy.
- **Los .tex** se actualizan en paridad con este RFC en el mismo ciclo: la decisión «Módulos» se precisa con el mecanismo y el Estado pasa a contar el 0008 como implementado. (La decisión ya dice `use "ruta.tino"`; sin gestor de paquetes y sin red.)

## Fuera de alcance de este RFC

Gestor de paquetes o registro de módulos (la ruta es el nombre; no hay versiones), red de cualquier forma (descargar módulos o contenidos), bibliotecas de C / FFI (0000: «se estudian en un RFC posterior» —este RFC deja el sitio: las palabras de biblioteca son el mecanismo, no un puente a C—), espacios de nombres calificados (`mod.f`) y visibilidad (`private`/exportaciones selectivas), reexportación nombrada más allá de la transitividad de declaraciones, inicialización al cargar módulos, streaming de archivos (lectura completa en v1), una biblioteca mayor (matemáticas, texto avanzado, fechas): el mecanismo de palabras de biblioteca las absorbe sin tocar el lenguaje cuando toque, y plataformas distintas de Linux x86-64 (0000: «una plataforma bien hecha antes que muchas»).

## Implementación (commits planeados, tras aprobar)

1. `RFC 0008: intérprete de referencia — módulos use y biblioteca (spec/)`
2. `RFC 0008: pruebas del intérprete (spec)`
3. `RFC 0008: compilador — cargador de módulos, biblioteca y certificado v2`
4. `RFC 0008: pruebas compilador-vs-intérprete + mutación (módulos y certificado)`
5. `RFC 0008: .tex en paridad (thesis.tex, thesis-en.tex)`
6. Estado `implementado` cuando todos los criterios pasen.
