# RFC 0006 — Certificado de compilación y verificador independiente

- **Estado:** implementado
- **Fecha:** 2026-12-21
- **Decide:** el formato del certificado que acompaña a cada binario, las pruebas que contiene (objetos de Farkas para las obligaciones del 0005), cómo las fundamenta un verificador independiente escrito contra las reglas y no contra el compilador, cuándo se verifica (`tino run`, `tino verify`, `tino install`) y el mecanismo del lanzador autocontenido que lo consigue en Linux sin tocar el kernel. Cierra el encargo del 0001 §7.2 («Cómo se consigue esa obligación en Linux sin tocar el kernel: se diseña en el RFC 0006») y la pregunta R3 de la tesis. Seguridad en la interfaz: **ningún binario Tino se ejecuta sin que su certificado se haya verificado antes** (0000, tabla «Certificado»).

## Motivación

El 0000 (P6) y el 0001 §7.2 prometen la segunda innovación: cada binario sale con un certificado que lo ata a las reglas, validado por un verificador independiente **antes** de que pueda ejecutarse. El 0005 hizo demostrables los contratos, pero sus pruebas son efímeras: viven dentro del compilador en el momento de compilar y mueren con él. No hay nada que ligue el binario resultante con la fuente ni con las obligaciones demostradas, y la confianza sigue siendo circular: «el compilador dice que hace lo que dice» salió en la tesis como el problema que el certificado resuelve.

La idea de este RFC es proof-carrying code acotado a lo que el lenguaje ya demostró en el 0005: por cada obligación (un `requires` en una llamada, un `ensures` en un retorno) el productor guarda un **objeto de prueba de Farkas** — pesos enteros no negativos con los que las hipótesis se combinan hasta contradecir la negación de la meta — y el verificador lo comprueba **solo con aritmética exacta**, re-derivando cada hipótesis desde la fuente. El verificador no busca (no hay eliminación de Fourier–Motzkin en él), no ejecuta el programa y no lo tipa: trae su propio lexer/parser, la traducción del fragmento y la reproducción del estado de flujo por el camino registrado. Es independiente del compilador en el sentido del 0001: está escrito contra estas reglas, en un crate separado (`crates/tino-verify/`) que no comparte código con el demostrador ni con el chequeador.

Novedades de este RFC respecto al 0005:

1. **Certificado textual y canónico por binario**: el núcleo (fuente + obligaciones + pruebas) lo emiten byte a byte idénticos el intérprete y el compilador; el compilador añade la ligadura al destino (hash del ELF).
2. **Objetos de prueba de Farkas**: el demostrador del 0005 se instrumenta para seguir los pesos de cada fila durante la eliminación; sus tres resultados no cambian (la emisión es un repaso sobre las mismas filas normalizadas).
3. **Verificador independiente** (crate `crates/tino-verify/` en Rust y módulo `reference/tino_verifier.py` en el lado del espec) que fundamenta cada hipótesis en la fuente y comprueba la aritmética con enteros de 128 bits comprobados, con topes declarados.
4. **Ejecución verificada siempre**: `tino run` compila, verifica y solo entonces ejecuta; `tino install` produce un **lanzador autocontenido** (la propia plantilla `tino-verify` + payload + certificado + fuente, con pie de localizaciones) que al ejecutarse se verifica a sí mismo antes de lanzar el payload vía `memfd_create`/`execveat`.

## Especificación

### 1. Formato del certificado

Un certificado es un texto UTF-8 con líneas terminadas en `\n`, sin espacios al final, y con `\n` final obligatorio. No lleva marcas de tiempo, rutas ni aleatoriedad: dos compilaciones de la misma fuente dan el mismo certificado (salvo la línea de destino, §1.3). Su gramática:

```
certificado ::= cabecera entrada* "end\n"
cabecera    ::= "TINO-CERT-1\n"
                "source-sha256 " hex64 "\n"
                "target-sha256 " (hex64 | "none") "\n"
                "entries " n\n                      (n = número de entradas)
entrada     ::= "entry " id "\n"
                "site " ("call" | "return" | "finproof") " " nombre " " linea ":" columna "\n"
                "path " contexto (" " decision)* "\n"
                "goal " fila "\n"
                ("hyp " origen " " fila "\n")*
                "weights " entero (" " entero)* "\n"
origen      ::= "clause:" nombre
              | "branch:" linea ":" ("T" | "F")
              | "interval:" atomo
              | "fin:" atomo
              | "eps:" e_a
contexto    ::= nombre_funcion            (la del sitio; ver §3.1)
decision    ::= "if:" linea ":" ("T" | "F")
              | "while:" linea ":in"
              | "loop:" linea ":in"
              | "cases:" linea ":" k
              | "fnlit:" linea
fila        ::= terminos " <= " entero          (Σ término ≤ rhs)
terminos    ::= "0" | termino (" " termino)*
termino     ::= entero "*" atomo                  (coeficiente ≠ 0, átomos ordenados por nombre)
atomo       ::= nombre | "old:" nombre | "len:" nombre | "result"
              | "e" digitos | nombre "$" digitos | "o$" digitos
```

§1.1 **Filas canónicas.** Toda fila (meta o hipótesis) se escribe en forma canónica: multiplicada por el mínimo entero positivo que la hace entera (los coeficientes del demostrador son racionales en general) y dividida entre el máximo común divisor de coeficientes y término independiente. Los términos van ordenados por nombre de átomo (orden de bytes) y el término vacío se escribe `0`. Los átomos usan los nombres canónicos: el nombre de la variable o parámetro; `len:p` para la longitud asociada a `p` (en contexto de contrato, `p.len` y `old(p).len` comparten este átomo); `old:p` para el valor de entrada de `p`; `result` para el valor devuelto (antes de sustituirlo, §3.3); los opacos con nombre del estado de flujo llevan su versión `<var>$<v>` y los frescos sin nombre se numeran `o$0`, `o$1`, … por primera aparición; los átomos ε de cada entrada se numeran `e0`, `e1`, … por orden de primera aparición recorriendo la meta y luego las hipótesis en orden, y dentro de cada forma de izquierda a derecha.

§1.2 **Entradas y pesos.** Cada entrada corresponde a una llamada con éxito del demostrador a «demostrar una forma ≤ 0» (en el espec, un `cp_prove_le` que devuelve verdadero; también las refutaciones de las que depende un `<>` demostrado, §3.2). La entrada afirma que el sistema {meta} ∪ {hipótesis} es **infactible**, y lo testifica con pesos enteros: el primer peso multiplica a la meta y los demás a las hipótesis en orden; todos ≥ 0, el de la meta > 0, y

```
Σ wᵢ · (coeficientes de la fila i) = 0     por cada átomo
Σ wᵢ · (rhs de la fila i) < 0
```

(el lema de Farkas para sistemas ≤ sobre ℚ: tal combinación es exactamente una contradicción, comprobable sin buscar). Un programa sin contratos —o sin obligaciones— produce un certificado válido con `entries 0`. Las entradas `finproof` son auxiliares: su sitio es la posición de la comparación del cuerpo cuya hoja finita decidieron al demostrar la obligación (con la misma forma de líneas), y el verificador las usa solo para decidir esa hoja durante la reproducción (§3.2); no son sitios de obligación ni exigen cobertura por sí mismas. La emisión deduplica entradas exactamente iguales (sitio, ruta, meta, hipótesis y pesos), conservando la primera posición.

§1.3 **Núcleo y destino.** El núcleo del certificado es todo excepto la línea `target-sha256`. El intérprete no produce ELF, así que escribe `target-sha256 none`; el compilador escribe el SHA-256 de los bytes del ELF que emitió. La comparación espec↔compilador del oráculo se hace sobre el núcleo, byte a byte. Un verificador al que se le entrega un destino **exige** la línea con hex y que coincida; con `none` rechaza (§5).

§1.4 Ejemplo completo (los hashes se abrevian). Para

```tino
f(x: Int): Int
  requires x > 0
  ensures result == x
  return x
g(y: Int): Int
  requires y > 0
  return f(y)
main(): none
  print(g(1))
```

el núcleo es:

```
TINO-CERT-1
source-sha256 <hex de la fuente>
target-sha256 none
entries 3
entry e0
site return f 4:3
path f
goal 0 <= -1
hyp clause:f -1*old:x <= -1
hyp interval:old:x 1*old:x <= 9223372036854775807
hyp interval:old:x -1*old:x <= 9223372036854775808
weights 1 0 0 0
entry e1
site call f 7:10
path g
goal 1*old:y <= 0
hyp clause:g -1*old:y <= -1
hyp interval:old:y 1*old:y <= 9223372036854775807
hyp interval:old:y -1*old:y <= 9223372036854775808
weights 1 1 0 0
entry e2
site call g 9:9
path main
goal 0 <= -1
weights 1
end
```

(La llamada `f(y)` en `g` se demuestra porque el `requires` de `g` da `old:y ≥ 1` y la meta negada pide `old:y ≤ 0`: con pesos `1 1 0 0` los átomos se cancelan y el rhs suma `-1 < 0` (las filas `interval:` concurren con peso 0). El `ensures result == x` de `f` se demuestra en las dos direcciones, pero ambas metas se canonican a la misma fila `0 <= -1` y la entrada duplicada se emite una sola vez: por eso hay tres entradas y no cuatro.)

### 2. Emisión: testigos en el demostrador

El demostrador del 0005 (`_cp_fm` en el espec, `fm` en `contract.rs`) elimina variables combinando filas con multiplicadores no negativos (el coeficiente cruzado de la otra fila). La emisión se añade así, sin tocar ninguna decisión:

1. Cada fila lleva, además de coeficientes y rhs, su **vector de pesos** sobre las filas originales del sistema.
2. Al combinar para eliminar una variable, el vector nuevo es la misma combinación no negativa de los vectores.
3. Cuando el sistema queda infactible, la fila constante con `rhs < 0` da los pesos de la entrada (meta = la fila negada que se añadió para demostrar, hipótesis = las demás filas del sistema, en el orden en que `_cp_feasible` las construye con deduplicación por primera aparición).
4. Antes de emitir, las filas se normalizan a la forma canónica de §1.1 y la eliminación que produce los pesos se repite sobre las filas ya normalizadas (escalar filas por positivos no cambia la infactibilidad ni los veredictos; cambiaría los pesos, y por eso la emisión parte de las filas canónicas).

**Topes declarados** (los mismos en ambos lados; son la respuesta honesta a la explosión de coeficientes de la eliminación): una entrada tiene como máximo las hipótesis que el 0005 ya acota (≤ 48 filas en FM, ≤ 12 átomos, meta incluida en el conteo de filas del sistema); cada peso y cada coeficiente ya normalizado cabe en el texto sin cota aparte, pero el verificador comprueba las sumas con enteros de 128 bits con detección de desbordamiento (§3.4), y el productor **debe** comprobar antes de emitir que los pesos escalados y las sumas de comprobación caben: si no caben, la compilación falla con el error estático de §5 en el sitio de la obligación. Es la misma filosofía de incompletitud declarada del 0005: hay programas demostrables cuyas pruebas no caben en los topes, y esos programas no compilan «por el certificado», con un mensaje que lo dice.

**Qué se emite.** Una entrada por cada hoja de cláusula que el productor contó como decidida (verdadera **o falsa**) al evaluar la cláusula (§3.2): incluye las hojas decididas por conjuntos finitos, que se demuestran a posteriori con las filas de intervalo —la envolvente del conjunto finito ya está en el intervalo del átomo en el estado de flujo—. Las obligaciones se emiten en el orden de sus sitios en la fuente (línea, columna); las entradas de una obligación, en el orden en que la evaluación las consultó. El intérprete emite con `--emit-cert <ruta>` y sigue interpretando (o, con `--verify <ruta>`, verifica antes de interpretar, §4); el compilador emite siempre `<salida>.tinocert` junto al ELF.

### 3. El verificador independiente

El verificador (crate `crates/tino-verify/`, binario `tino-verify`; módulo `reference/tino_verifier.py` en el espec) comparte **ningún** código con el productor: ni el demostrador, ni el chequeador de tipos, ni el evaluador. Lo componen, escritos contra estas reglas:

- un lexer/parser propio (el mismo lenguaje, sin comprobar tipos ni ejecutar),
- la **traducción del fragmento** del 0005 §2 a formas lineales (la misma función matemática, otra implementación; incluye los átomos ε y sus intervalos),
- la **reproducción del estado de flujo** (§3.1),
- la **evaluación de cláusulas por hojas** (§3.2),
- la **aritmética de Farkas** (§3.4) y los SHA-256 de fuente y destino.

No contiene eliminación de Fourier–Motzkin ni ninguna otra búsqueda: ante un certificado, o la aritmética cierra o rechaza.

§3.1 **Reproducción del flujo y fundamentación.** Para cada obligación, el verificador reconstruye el estado de flujo (intervalos por átomo, conjuntos finitos, formas por variable y restricciones vigentes, como el `Cs` del 0005 §3) desde la entrada de la función en cuestión hasta el sitio, siguiendo el `path` registrado y aplicando a cada sentencia las reglas de actualización del 0005 §3, sin demostrar ninguna obligación intermedia. En una bifurcación hacia el sitio sigue la decisión registrada; si el sitio está **después** de la bifurcación, procesa todos los brazos y aplica la regla de unión del 0005; en un `while` hacia el sitio aplica la regla opaca a las variables asignadas en el cuerpo y entra una vez; en un `cases` sigue el brazo registrado. Dentro de un literal anónimo reinicia el estado con sus parámetros. Con el estado reproducido en el sitio, cada hipótesis se fundamenta así:

- `clause:f` — la fila es (en forma canónica) una de las formas de los `requires` de `f` traducidos, o está en las restricciones vigentes reproducidas con ese origen.
- `branch:L:T/F` — la fila es la traducción de la condición en la línea `L` bajo la polaridad dada (para `while`, `…, :in` no fundamenta filas de condición: fundamenta el paso al cuerpo; las condiciones de bucle no entran como restricciones, igual que en el 0005).
- `interval:a` — fila de una sola variable acotada por el intervalo reproducido de `a` en el sitio (la fila se acepta si el intervalo reproducido la implica).
- `fin:a` — ídem con la envolvente del conjunto finito reproducido de `a`.
- `eps:e_i` — fila de una sola variable con la cota que la traducción asigna al átomo ε `e_i` de esa forma.

Un `path` que no lleva al sitio (decisión que contradice la estructura, línea inexistente, brazo equivocado) se rechaza (§5).

§3.2 **Hojas y evaluación de cláusulas.** El verificador enumera los sitios de obligación desde la fuente: toda llamada por nombre a una función con cláusulas (incluidas las de dentro de literales anónimos y las de `main`) y todo `return` —explícito o el implícito final si el cuerpo no retorna siempre, con la misma regla sintáctica del 0005 (`returns_always`)— de una función con `ensures`. Para cada sitio traduce la cláusula correspondiente a hojas de comparación y aplica las mismas reducciones del 0005 §3: `a <= b` exige la entrada cuya meta es la forma negada; `a < b` exige la entrada cuya meta es la negación de la forma `a - b + 1 <= 0`; `a == b` exige las dos direcciones (o una refutación para darla por falsa); `a <> b` es la negación de `a == b`; `x in R` se expande en sus dos cotas; un `Bool` a secas se normaliza a `b == 1` y `not b` a `b == 0`. Una hoja es **verdadera** si hay una entrada que la demuestra, **falsa** si hay una entrada que refuta su forma (la meta es la forma de la hoja, afirmada junto con las hipótesis), y desconocida en otro caso. La cláusula se evalúa con la lógica ternaria del 0005 (`and`/`or`/`not`): como el productor emite entradas para toda hoja que contó como decidida, la evaluación del verificador con el subconjunto emitido reproduce el veredicto del productor (la lógica ternaria es monótona en la información). La obligación está **cubierta** si la cláusula evalúa a verdadero; cada sitio de la fuente debe tener su bloque cubierto o el certificado se rechaza.

§3.3 **Sustituciones.** Las metas se comparan tras las sustituciones del 0005: en una llamada, las formas de los argumentos en el sitio reproducido se sustituyen en la traducción del `requires` del llamado; en un retorno, la forma del valor devuelto sustituye a `result` y las formas finales de los parámetros `change` dan los átomos `old:p` (su valor de entrada reproducido). Sin estas sustituciones no hay comparación que valga, y el verificador las hace con su estado reproducido, no con el declarado en el certificado.

§3.4 **Aritmética.** Por entrada: pesos ≥ 0 (el de la meta > 0), suma coeficiente a coeficiente igual a cero en cada átomo, suma de rhs estrictamente negativa. Todo con enteros de 128 bits comprobados (`checked_*` en Rust; Python usa enteros arbitrarios pero aplica el mismo tope de §2 a la entrada: un peso o una suma fuera del rango de 128 bits se rechaza igual en ambos lados). Los SHA-256 se calculan sobre los bytes exactos de la fuente y del destino entregados.

### 4. Ejecución verificada: `run`, `verify`, `install` y el lanzador

- `tino <f.tino> [-o salida]` (como hoy) emite además `<salida>.tinocert` siempre. Sin camino de error nuevo salvo §2.
- `tino verify <cert>` … la firma completa es `tino verify <certificado> <fuente> <destino>` (libre en el crate `verificador` como binario `tino-verify verify <certificado> <fuente> <destino>`): sale 0 en silencio si verifica; si no, imprime el error de §5 en stderr y sale 1. El lado del espec ofrece lo mismo en `reference/tino_verifier.py <certificado> <fuente> [destino]`, y el intérprete puede verificar antes de interpretar con `--verify <ruta>` (si falla, no interpreta nada y sale 1).
- `tino run <f.tino> [args…]`: compila a un directorio temporal, emite el certificado, lo verifica contra fuente y ELF, y **solo entonces** ejecuta el payload con los argumentos dados, sustituyendo la imagen del proceso (`exec`): el código de salida y las señales son los del payload. Errores estáticos: sale 2 sin ejecutar (como hoy). Si la verificación falla (sería un defecto del compilador), sale 1 con el error de §5 y no ejecuta nada.
- `tino install <f.tino> -o <destino>`: compila, emite, verifica, y escribe **un solo archivo**: la plantilla `tino-verify` seguida del payload ELF, el certificado y la fuente, cerrados por un pie de 56 bytes:

```
magic "TINOAPP1" (8 bytes) | payload_off | payload_len | cert_off | cert_len |
source_off | source_len        — seis enteros u64 little-endian, offsets absolutos
```

  La fuente viaja embebida porque el verificador la necesita para fundamentar (§3.1): el archivo instalado es, por diseño, público en su fuente. La plantilla se toma del binario `tino-verify` junto al ejecutable `tino` (error claro si no está); el destino queda con permisos `0755`.
- **El lanzador** es esa misma plantilla: si el archivo que la ejecuta lleva el pie `TINOAPP1`, entra en modo lanzador (antes de mirar argumentos; el modo verificación exige el primer argumento `verify`). Lee su propio ejecutable (`/proc/self/exe`), extrae certificado y fuente, verifica, escribe el payload en un descriptor `memfd_create(2)` y lo lanza con `execveat(2)` (`AT_EMPTY_PATH`) heredando argv/environ; si `memfd_create` falla, cae a un archivo temporal creado con `O_EXCL` y modo `0700` (degradación documentada). Si algo falla, imprime el error de §5 (o el del sistema, `error: cannot launch payload: …`) y sale 1 **sin ejecutar**.

### 5. Errores

Los fallos del verificador son errores de herramienta: stderr, salida 1, ningún stdout, y el programa nunca se ejecuta. Formato: `error: certificate does not verify: <razón>` con estas razones:

| Razón | Cuándo |
|---|---|
| `malformed certificate` | no parsea según §1 (líneas, enteros, conteos) |
| `source hash mismatch` | el SHA-256 de la fuente entregada no es el declarado |
| `target hash mismatch` | el destino entregado no es el declarado, o el certificado dice `none` y se entregó destino |
| `invalid path` | el `path` no lleva de la entrada al sitio declarado |
| `hypothesis <i> is not grounded in the source` | ninguna regla de §3.1 fundamenta la hipótesis `<i>` de esa entrada |
| `weights do not derive a contradiction` | la aritmética de §3.4 no cierra (sumas, signos o desbordamiento) |
| `goal does not match any leaf of the clause` | la meta de la entrada no es una hoja de la cláusula del sitio |
| `obligation of '<f>' at <l>:<c> is not covered` | un sitio de la fuente no tiene bloque en el certificado |
| `obligation of '<f>' at <l>:<c>: clause is not proven` | la evaluación ternaria con las entradas dadas no da verdadero |

El error del productor cuando las pruebas no caben en los topes de §2 es estático (salida 2, con línea y ayuda, como los demás): `certificate exceeds verifier bounds` + help `simplify the contracts so their proofs fit the verifier limits`. Ningún error de certificado es de ejecución del programa: el payload o no arranca, o arranca verificado.

### 6. Teoremas

- **T1 — Correza de la aritmética.** Si el verificador acepta una entrada, el sistema {meta} ∪ {hipótesis} es infactible sobre ℚ: la combinación no negativa con suma de rhs negativa es una contradicción directa, sin necesidad de creer en la eliminación que la produjo.
- **T2 — Fundamentación y cobertura.** Si el verificador acepta un certificado, cada hipótesis de cada entrada se sigue de la fuente en su sitio (tipos declarados, cláusulas, condiciones del camino reproducido con las reglas del 0005 §3) y todo sitio de obligación de la fuente tiene su cláusula demostrada. Con T1: las obligaciones del 0005 valen en la fuente certificada, las haya demostrado quien las haya demostrado.
- **T3 — Ligadura.** El certificado aceptado nombra a esta fuente y (cuando hay destino) a este binario: SHA-256 sobre los bytes exactos entregados. La resistencia a colisiones de SHA-256 es la suposición criptográfica declarada.
- **T4 — Nunca ejecutar sin verificar.** Por construcción del flujo: `tino run` y el lanzador ejecutan el payload solo tras una verificación con éxito en el mismo proceso; no hay camino del artefacto a la ejecución que no pase por §3.
- **T5 — Alcance honesto.** El certificado **no** demuestra que el ELF implemente a la fuente: liga el binario por hash y demuestra las obligaciones sobre la fuente, pero un productor malicioso podría firmar (con pruebas válidas) un payload arbitrario cuyo hash declarara. La corrección del código generado sigue descansando en el compilador; lo que el certificado transfiere fuera del compilador es la confianza en las obligaciones de contrato y en la identidad de los artefactos. El proof-carrying code completo sobre el binario queda como trabajo futuro declarado, no como promesa de este RFC.

## Criterios de aceptación

- [ ] Cada formato y regla de §1–§5 tiene su sitio en este RFC, sin huecos; los topes de §2 (filas, átomos, enteros de 128 bits) son los mismos en ambos lados.
- [ ] Pruebas del intérprete: la emisión es byte a byte el formato de §1 (certificados dorados: el ejemplo de §1, un programa sin contratos con `entries 0`, y uno con ramas, bucles y `change`); el verificador acepta los buenos y rechaza con el mensaje exacto de §5 cada caso: certificado truncado, hash de fuente roto, hash de destino roto, un peso alterado, una hipótesis inventada (intervalo que la fuente no da), una meta que no es hoja de la cláusula, un sitio sin bloque, un `path` por la rama falsa.
- [ ] **Pruebas compilador-vs-intérprete** (oráculo, mismo harness): el núcleo del certificado es byte a byte idéntico entre el intérprete y el compilador en todo el corpus; el verificador Rust acepta certificados emitidos por el intérprete (con el destino del compilador) y el verificador Python acepta los del compilador; `tino run` y el archivo instalado por `tino install` producen el mismo stdout, stderr y código de salida que la interpretación directa, y no ejecutan nada cuando la verificación falla (payload corrupto, certificado recortado).
- [ ] Golden tests: el certificado del ejemplo de §1 pasa byte a byte en ambos lados, y los mensajes de §5 de los casos anteriores también.
- [ ] **Prueba de mutación:** aceptar los pesos sin comprobar la suma, saltar un hash, aceptar una hipótesis sin fundamentar o ejecutar en `run` sin verificar hace fallar las pruebas.
- [ ] Compatibilidad: los 89 programas del oráculo y las 167 pruebas de `tests/spec/` siguen verdes; ningún programa sin contratos cambia de conducta observable (solo gana el archivo `.tinocert` hermano); los veredictos del demostrador no cambian tras instrumentarlo (la suite del 0005 pasa intacta).
- [ ] Revisión (no automatizable): T1–T5 enunciados y la demostración de T1 revisada por el dueño del proyecto.
- [ ] Este RFC no contradice el 0000, 0001, 0002, 0003, 0004 ni 0005 (el mecanismo del lanzador es el que el 0001 §7.2 encargó diseñar aquí; la decisión «Certificado» de la tesis queda precisada, no contradicha).

## Compatibilidad

- **Confirma** el 0000 (P6 y la tabla «Certificado») y la tesis (la pregunta R3: certificado por binario con verificador independiente, sin tocar el kernel).
- **Responde** el 0001 §7.2: el mecanismo en Linux es `tino run` + lanzador por plantilla con pie, verificado siempre y antes de ejecutar (en el mismo proceso; `execveat` sobre `memfd`).
- **Extiende** el 0005 sin cambiarlo: el demostrador se instrumenta para seguir pesos y la emisión repite la eliminación sobre filas normalizadas; los tres resultados, los topes internos y los mensajes son los mismos. Las obligaciones demostradas en el 0005 son exactamente las que el certificado ahora transporta.
- **Extiende** el 0003 (CLI): `tino` gana `run`, `verify` e `install`; el uso actual `tino <f.tino> [-o salida]` no cambia de significado y suma el hermano `<salida>.tinocert`. El espec gana `--emit-cert`/`--verify` sin cambiar su uso por defecto.
- **Los .tex** (`research/thesis.tex` y `thesis-en.tex`) se actualizan en paridad con este RFC en el mismo ciclo de implementación: la decisión consolidada «Certificado» se precisa con el mecanismo de §4 y el párrafo de Estado pasa a contar el 0006 como implementado.

## Fuera de alcance de este RFC

La corrección del código generado sobre el ELF (proof-carrying code completo del binario, T5), las firmas criptográficas y la identidad del productor (un certificado válido exige pruebas válidas sobre la fuente: forjarlo cuesta lo mismo que compilar, pero cualquiera puede emitir el suyo), la revocación o expiración de certificados, el registro en el kernel (`binfmt_misc`) y cualquier sandbox —el lanzador verifica identidad y pruebas, no confina—, la compresión o el cifrado del payload, la fuente o el certificado embebidos, y la ejecución de ELF ajenos a la plantilla. Tampoco: certificados sin fuente disponible (el verificador la necesita por diseño, §3.1; quien quiera distribuir un binario sin su fuente está fuera de este RFC).

## Implementación (commits planeados, tras aprobar)

1. `RFC 0006: certificado — formato, emisión con testigos Farkas y verificador (spec/)`
2. `RFC 0006: pruebas del intérprete (spec)`
3. `RFC 0006: compilador — certificado, run/verify/install y lanzador (crates/tino-verify/)`
4. `RFC 0006: pruebas compilador-vs-intérprete + mutación`
5. `RFC 0006: .tex en paridad (thesis.tex, thesis-en.tex)`
6. Estado `implementado` cuando todos los criterios pasen.
