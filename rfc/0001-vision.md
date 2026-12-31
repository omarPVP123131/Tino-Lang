# RFC 0001 — Visión de Tino

- **Estado:** aprobado
- **Fecha:** 2026-12-21
- **Decide:** la idea completa del lenguaje: qué es, qué promete, qué incluye y qué no. Es el mapa; **no crea reglas** — las reglas van en los RFC 0002 en adelante.

## 1. Qué es Tino

Tino es un lenguaje **compilado, sin dependencias y sin colector de basura**, para quien quiere:

- la **simplicidad de Python** (pocos símbolos, sangría, nada de llaves),
- la **seguridad de Rust** (dueño único, sin fugas, sin carreras),
- la **velocidad de C** (el binario es código máquina escrito por el mismo compilador, sin `gcc` ni enlazador de por medio),
- la **velocidad de compilación de Go** (programas grandes en décimas de segundo).

Y además dos exigencias que no son negociables:

1. **Se puede comprobar matemáticamente.** Cada constructo nace en un RFC con sus reglas; un intérprete de referencia ejecuta esas reglas; las pruebas comparan el compilador contra el intérprete (RFC 0000, sección 4).
2. **Hace exactamente lo que dice.** Lo que las reglas prometen es lo que el binario hace — y el binario lo demuestra con su certificado, verificado por un verificador independiente antes de poder ejecutarse.

**Nombre:** Tino. **Primera versión:** herramientas de terminal y cálculo en **Linux x86-64**.

## 2. Qué observa un programa

Las reglas futuras se apoyan en tres observables, y solo en tres:

1. **Lo que escribe** en la salida estándar.
2. **Su código de salida** (0 si terminó bien; un número definido si algo falló).
3. **El mensaje** si algo falla: dice qué regla se incumplió, con la línea.

Nada más. Un programa no puede "caerse sin decir nada", ni escribir basura, ni cambiar el mundo fuera de lo que sus reglas permiten.

## 3. La forma del código (mi diseño — tú lo juzgas)

**Regla estricta (P8):** todo el código en inglés — palabras, identificadores, biblioteca; los comentarios, en español.

**Lo que no se toca:** la sangría es la estructura — sin llaves, sin punto y coma, sin flechas.

**Principio de la reducción:** se quedan los símbolos que son matemática (`|` unión, `&` intersección, `..` rangos, `==`, `<>`, corchetes); los que no se leen en voz alta se vuelven palabras. Las palabras de la biblioteca (`print`, `push`) no se reservan: son nombres comunes, como los tipos.

**Las palabras propuestas** — reservadas solo estas; cada una con su porqué:

| Palabra | Sustituye a | Por qué esta y no otra |
|---|---|---|
| `if` / `else` | `?` / `\|` | inglés puro y común; lo que parecía Rust era `fn`, `mut`, `->` y `for..in`, y aquí no está ninguno |
| `each` … `in` | `@ i: …`, `@ x: …` | "each x in list" se lee como frase; evita el `for..in` de Rust, Go y Python |
| `while` | `@ cond` | directa; completa el par con `each` |
| `loop` | `@` solo | una palabra para "para siempre" |
| `return` | `<-` | la que todo el mundo entiende; la última línea sigue devolviendo sin palabra |
| `stop` / `skip` | `<- @` / `-> @` | se entienden sin manual; `break`/`continue` son de otro estilo |
| `change` | `!` | el permiso dicho con un verbo, igual en la firma y en la llamada |
| `cases` … `other` | `? valor` con casos | los casos agotan el conjunto — por eso se pueden comprobar |
| `where` | `?` de los conjuntos | `Even = n: Int where n % 2 == 0` se lee solo |
| `not` | `~` | dos sílabas, se entiende sola |
| `and` / `or` | conectores, `??` y `T?` | `or` hace los tres trabajos: alternativa, tipo opcional y "o" booleano |

**Dieciséis palabras para todo el núcleo** (más `requires`/`ensures` cuando lleguen los contratos). Para comparar: Python tiene 35 y Rust pasa de 50.

> **Corrección histórica (T-0004, auditoría QA):** el conjunto reservado actual tiene **30 palabras**: las 16 de esta sección, más el preludio no sombreable del RFC 0002 (`true`, `false`, `none`, `Int`, `Real`, `Bool`, `Text`, `Bytes`, `Never`, `Any`) y las de contratos del RFC 0005 (`requires`, `ensures`, `result`, `old`). La cifra vive en `RESERVED` (`spec/tino_spec.py` y `compilador/crates/tino-syntax/src/diag.rs`) y la vigila una prueba de regresión.

**Lo que todavía no se decide aquí** (se cierra en sus RFC): las palabras de los contratos (`requires`/`ensures` son las candidatas, 0005), los nombres de la biblioteca (`print`, `push`…, 0008) y la confirmación de los tipos base `Int`, `Real`, `Bool`, `Text` (0002).

**Hola mundo** — el programa entero, sin nada más:

```tino
# Comentarios en español; el código, en inglés.
main()
  print("hello, world")
```

`main()` es donde empieza el programa: el compilador la busca y ejecuta su bloque (la regla exacta, en el RFC 0003). Ni imports, ni paquetes, ni llaves.

Ejemplo completo — *las reglas exactas de cada línea van en los RFC 0002 a 0004*:

```tino
# Los comentarios, en español. El código, en inglés.

average(xs: [Real]): Real
  total: Real = 0.0
  each x in xs
    total = total + x
  total / xs.len                 # la última línea es el resultado

Age = 0..150                      # un tipo es un conjunto
Color = Red | Green | Blue
Even = n: Int where n % 2 == 0    # enteros donde n % 2 == 0

show(c: Color, age: Age)
  print(c, age)

count(change n: Int)             # este parámetro, con permiso de cambio
  n = n + 1

main()
  ages: [Age] = [21, 30, 45]
  show(Green, 30)
  c: Int = 0
  count(change c)                # doy el permiso en la llamada
  r = if ages.len > 2            # el if también sirve para dar valor
        average([1.0, 2.0, 3.0])
      else
        0.0
  cases c                        # los casos agotan el conjunto
    0
      print("zero")
    1
      print("one")
    other
      print("other")
  print(r, c)
```

## 4. Los tipos son conjuntos (la idea que no cambia)

Cada tipo describe **qué valores caben**, y entrar a un conjunto se comprueba:

```tino
Age = 0..150                          # enteros entre 0 y 150
Even = n: Int where n % 2 == 0         # los pares
Color = Red | Green | Blue             # tres variantes
Point = (x: Real, y: Real)             # estructura
names: [Text] = ["ana", "luis"]        # lista de textos
scores: [Text: Int] = ["ana": 10]      # mapa
maybe: Age or none = none              # opcional
```

### El álgebra que se usa

| Operación | Cómo se escribe | Ejemplo |
|---|---|---|
| Unión | `A \| B` | `Color = Red \| Green \| Blue`, `Age or none` |
| Intersección | `A & B` | `Small = Even & 0..10` |
| Producto | `(A, B)` | `Point = (Real, Real)`: todas las combinaciones |
| Comprensión | `x: T where P` | `Even = n: Int where n % 2 == 0` |
| Rangos | `a..b` | `0..150` |
| Pertenencia | `v in T` | `if x in Even` — si la pertenencia no se puede demostrar, se revisa al correr y falla con mensaje |
| Subconjunto | lo demuestra el compilador | `Age` se acepta donde se pide `Int` porque `Age ⊆ Int`; sin esa prueba, no compila |
| Conjunto vacío | `Never` | si un programa exige un valor de `Never`, no compila: es una demostración por absurdo |

El complemento (`not A`) queda fuera de la primera versión: necesita un universo explícito; dentro de un conjunto se escribe con `where not (…)`.

**Esta tabla es el corazón matemático:** subtipado = subconjunto, comprobación de tipos = pertenencia, y el compilador actúa como demostrador de subconjuntos en el fragmento decidible (rangos, variantes, predicados simples).

Lo que se demuestra en compilación no se revisa al correr; lo que no se puede demostrar y es inevitable (un índice de una lista, un desbordamiento, dividir entre cero) **falla con mensaje**, nunca en silencio. Ese es el contrato de los números: **o cabe o se dice**.

## 5. Qué paradigma es Tino

**Imperativo estructurado, con contratos y tipos-conjunto.** No es orientado a objetos, no es funcional puro, no es lógico. Cada pieza se elige por uno de tus cuatro objetivos:

| Pieza | De dónde viene | Para qué |
|---|---|---|
| Imperativo: variables, bucles, bloques | C | velocidad y compilación rápida — el programador manda, sin máquinas ocultas |
| Contratos en las firmas | Eiffel (design by contract) | seguridad en la interfaz: demostrar o no compilar |
| Tipos-conjunto con álgebra | sello propio (§4) | comprobación matemática: subtipado = subconjunto |
| Dueño único por bloque | sello propio (§6) | memoria sin fugas y concurrencia sin carreras |
| Funciones como valores, captura por copia (propuesta) | funcional, con mesura | escribir `map` y `filter` sin punteros colgando; la forma de las funciones anónimas se cierra en el RFC 0003 |

**Sin clases ni herencia:** las estructuras son datos y las funciones son funciones; los métodos de la biblioteca son funciones comunes con el receptor de más. La herencia abriría conjuntos que los tipos-conjunto mantienen cerrados.

**Sin actores ni hilos sueltos:** la concurrencia (RFC 0007) hereda la misma regla de siempre — compartir solo con permiso comprobable.

## 6. La memoria: dueño único por bloque

- **Un dueño por valor.** Sin colector de basura; nadie comparte lo que no deba.
- **Se libera al salir del bloque donde nació** — la regla es local y se puede demostrar: no hay fugas ni dobles liberaciones.
- **Sin referencias guardables.** No hay punteros colgando; lo que se pasa, se pasa con permiso explícito.
- **La concurrencia hereda esto:** los datos solo se comparten con permiso comprobable, y eso vale desde la primera versión (el modelo concreto, en el RFC 0007).

Los detalles y sus demostraciones: RFC 0004 (memoria).

## 7. Las dos innovaciones

### 7.1 Contratos en las firmas (RFC 0005)

Quien escribe una función escribe lo que asume y lo que garantiza, en la firma:

```tino
withdraw(change balance: Int, amount: Int): Int
  requires amount > 0      # palabras de contrato propuestas: se cierran en el RFC 0005
  ensures result <= balance
  ...
```

**Regla elegida:** si el compilador **no demuestra** que se cumplen, **no compila**. Los contratos nunca se revisan en ejecución: cero sorpresas, cero costo al correr. (Qué cuenta como "demostración" y qué hace el compilador cuando no puede — se diseña en el RFC 0005.)

### 7.2 Certificado de compilación (RFC 0006)

Cada binario sale con un **certificado** que lo ata a las reglas de su RFC, y un **verificador independiente** —escrito contra las reglas, no contra el compilador— lo valida **antes de que el binario pueda ejecutarse**. No se confía en el compilador: se comprueba. (Cómo se consigue esa obligación en Linux sin tocar el kernel: se diseña en el RFC 0006.)

## 8. Garantías de la primera versión

| Garantía | Cómo se comprueba (en su RFC) |
|---|---|
| Ninguna caída sin mensaje que diga qué regla se incumplió | intérprete + pruebas de programas rotos |
| Memoria sin fugas ni dobles liberaciones | reglas de memoria demostradas + `-prueba`-style de detección |
| Números siempre definidos: o caben o fallan mostrando la operación | pruebas de desbordes en los bordes |
| Concurrencia sin carreras: compartir solo con permiso comprobable | reglas del RFC 0007 + pruebas con hilos |

## 9. Alcance de la primera versión

**Sí:** terminal, cálculos, texto, archivos, simulaciones; concurrencia; Linux x86-64; binarios estáticos.

**No (todavía):** red y servidores, bibliotecas de C, Windows/ARM, gráficos. Cada uno tendrá su RFC cuando llegue su turno (0008…).

**Herramientas:** el compilador nuevo en Rust, cero dependencias; el intérprete de referencia en Python (solo biblioteca estándar); las pruebas, en Python.

**Casos de uso de la v1:** herramientas de terminal (un binario estático y nada más que instalar), cálculo y simulación numérica (sin GC y sin pausas), procesamiento concurrente de millones de registros sin carreras, procesadores de texto y archivos, software que exige confianza — validadores, verificadores, informes reproducibles, con contratos y certificado — y el propio Tino cuando se autocompila.

**Trayectoria (en este orden):** autocompilación → escribir otros lenguajes en Tino (compiladores, intérpretes, analizadores) → RFC de plataformas → target bare-metal → un kernel como meta larga. Para escribir otros lenguajes no falta nada de diseño — solo terminar la implementación; para el kernel hacen falta plataforma sin Linux, escape de ensamblador e I/O volátil, cada uno con su RFC.

## 10. Mapa de RFCs

El programa de investigación (tesis) acompaña al proyecto en `investigacion/tesis.tex`.

| RFC | Tema | Estado |
|---|---|---|
| 0000 | Principios y metodología | aprobado |
| 0001 | Este: visión | aprobado |
| 0002 | Valores, tipos y expresiones: reglas | implementado |
| 0003 | Funciones, control y errores: reglas | implementado |
| 0004 | Memoria: dueño único por bloque: reglas | implementado |
| 0005 | Contratos en las firmas | implementado |
| 0006 | Certificado de compilación | implementado |
| 0007 | Concurrencia sin carreras | implementado |
| 0008 | Biblioteca y módulos | implementado |
| 0009… | Bibliotecas de C / FFI, plataformas (ver `../ROADMAP.md`) | por diseñar |

## 11. Defectos de Tino que hay que corregir (catálogo)

Pendientes de dueño — cada uno se asigna al RFC que lo arregle:

1. El compilador se detiene en el **primer error**; debería mostrar varios por corrida.
2. Mensajes engañosos: `@ 1..20 ->`, `usa "otro.tino"`, `Pila(T) = (xs: [T])`.
3. Un parámetro llamado `true` se acepta y falla después.
4. `read` convierte bytes que no son UTF-8 en `?` y `save` dice `true` con la salida dañada — hay que decidir: rechazar o conservar los bytes (regla en el RFC 0002).
5. El README dice "sin una sola palabra reservada" y hay tres — resuelto: reservadas solo las necesarias, todas en inglés estricto (P8), con las palabras que se proponen en el §3.
6. Faltan: funciones sin nombre, más de una plataforma, red.
7. Copias invisibles (`ys = xs` copia aunque nadie cambie) — tema de semántica/rendimiento para el RFC 0004.

## 12. Criterios de aceptación de este RFC

- [ ] Tú lo apruebas: estado `aprobado` en un commit aparte.
- [ ] Cada tema del mapa (§10) tiene su RFC y ningún tema se queda sin dueño.
- [ ] Los ejemplos (§3, §4, §7) marcan claramente qué es decisión tomada y qué es propuesta abierta.
- [ ] No contradice nada del RFC 0000.
- [ ] Cada defecto del catálogo (§11) está asignado a un RFC.

## 13. Fuera de alcance de este RFC

Las reglas matemáticas (van en 0002–0007), la forma final de la sintaxis, el diseño de contratos, certificado y concurrencia, y cualquier implementación.
