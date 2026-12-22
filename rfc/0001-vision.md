# RFC 0001 — Visión de Tino

- **Estado:** borrador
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

**Lo que no se toca:** la sangría es la estructura — sin llaves, sin punto y coma, sin flechas.

**Principio de la reducción:** se quedan los símbolos que son matemática (`|` unión, `..` rangos, `==`, `<>`, corchetes); los que no se leen en voz alta se vuelven palabras. Las palabras de la biblioteca (`escribe`, `lee`, `agrega`) no se reservan: son nombres comunes, como los tipos.

**Las palabras propuestas** — reservadas solo estas; cada una con su porqué:

| Palabra | Sustituye a | Por qué esta y no otra |
|---|---|---|
| `si` / `sino` | `?` / `\|` | el par natural del español; 2 y 4 letras |
| `para` … `en` | `@ i: …`, `@ x: …` | dice la frase completa: "para x en la lista" |
| `mientras` | `@ cond` | directa; completa el par con `para` |
| `devuelve` | `<-` | dice lo que hace; la última línea sigue dando el resultado sin palabra |
| `rompe` / `sigue` | `<- @` / `-> @` | dos verbos cortos en vez de dos flechas |
| `cambia` | `!` | el permiso dicho en palabras, igual en la firma y en la llamada |
| `según` … `otro` | `? valor` con casos | los casos se leen como lista y agotan el conjunto — por eso se pueden comprobar |
| `donde` | `?` de los conjuntos | `Par = n: Int donde n % 2 == 0` se lee solo |
| `no` | `~` | se entiende sin explicación |
| `o` | `??` y el tipo `T?` | una palabra para las dos alternativas: `lee() o ""`, `Edad o nada` |

**Catorce palabras para todo el núcleo** (más `exige`/`garantiza` cuando lleguen los contratos). Para comparar: Python tiene 35 y Rust pasa de 50.

**Lo que todavía no se decide aquí** (se cierra en sus RFC): los conectores booleanos (`y`/`o` chocan con las variables `x`, `y`), el nombre del punto de entrada (`principal` es el candidato), las palabras de los contratos (0005), los nombres de los tipos base (`Int`, `Real`, `Bool`, `Text` se quedan si no encuentras mejor, 0002) y la biblioteca en español (0008).

Ejemplo completo — *las reglas exactas de cada línea van en los RFC 0002 a 0004*:

```tino
# Los comentarios, en español. Las palabras de Tino, también.

promedio(xs: [Real]): Real
  total: Real = 0.0
  para x en xs
    total = total + x
  total / xs.len                 # la última línea es el resultado

Edad = 0..150                     # un tipo es un conjunto
Color = Rojo | Verde | Azul
Par = n: Int donde n % 2 == 0     # "enteros donde n % 2 == 0"

mostrar(c: Color, edad: Edad)
  escribe(c, edad)

contar(cambia n: Int)             # este parámetro, con permiso de cambio
  n = n + 1

principal()
  edades: [Edad] = [21, 30, 45]
  mostrar(Verde, 30)
  c: Int = 0
  contar(cambia c)                # doy el permiso en la llamada
  r = si edades.len > 2           # el si también sirve para dar valor
        promedio([1.0, 2.0, 3.0])
      sino
        0.0
  según c                         # los casos agotan el conjunto
    0
      escribe("cero")
    1
      escribe("uno")
    otro
      escribe("otro")
  escribe(r, c)
```

## 4. Los tipos son conjuntos (la idea que no cambia)

Cada tipo describe **qué valores caben**, y entrar a un conjunto se comprueba:

```tino
Edad = 0..150                          # enteros entre 0 y 150
Par = n: Int donde n % 2 == 0          # los pares
Color = Rojo | Verde | Azul            # tres variantes
Punto = (x: Real, y: Real)             # estructura
nombres: [Text] = ["ana", "luis"]      # lista de textos
notas: [Text: Int] = ["ana": 10]       # mapa
algo: Edad o nada = nada               # opcional
```

Lo que se demuestra en compilación no se revisa al correr; lo que no se puede demostrar y es inevitable (un índice de una lista, un desbordamiento, dividir entre cero) **falla con mensaje**, nunca en silencio. Ese es el contrato de los números: **o cabe o se dice**.

## 5. La memoria: dueño único por bloque

- **Un dueño por valor.** Sin colector de basura; nadie comparte lo que no deba.
- **Se libera al salir del bloque donde nació** — la regla es local y se puede demostrar: no hay fugas ni dobles liberaciones.
- **Sin referencias guardables.** No hay punteros colgando; lo que se pasa, se pasa con permiso explícito.
- **La concurrencia hereda esto:** los datos solo se comparten con permiso comprobable, y eso vale desde la primera versión (el modelo concreto, en el RFC 0007).

Los detalles y sus demostraciones: RFC 0004 (memoria).

## 6. Las dos innovaciones

### 6.1 Contratos en las firmas (RFC 0005)

Quien escribe una función escribe lo que asume y lo que garantiza, en la firma:

```tino
retirar(saldo: cambia Int, cantidad: Int): Int
  exige cantidad > 0          # palabras de contrato propuestas: se cierran en el RFC 0005
  garantiza resultado <= saldo
  ...
```

**Regla elegida:** si el compilador **no demuestra** que se cumplen, **no compila**. Los contratos nunca se revisan en ejecución: cero sorpresas, cero costo al correr. (Qué cuenta como "demostración" y qué hace el compilador cuando no puede — se diseña en el RFC 0005.)

### 6.2 Certificado de compilación (RFC 0006)

Cada binario sale con un **certificado** que lo ata a las reglas de su RFC, y un **verificador independiente** —escrito contra las reglas, no contra el compilador— lo valida **antes de que el binario pueda ejecutarse**. No se confía en el compilador: se comprueba. (Cómo se consigue esa obligación en Linux sin tocar el kernel: se diseña en el RFC 0006.)

## 7. Garantías de la primera versión

| Garantía | Cómo se comprueba (en su RFC) |
|---|---|
| Ninguna caída sin mensaje que diga qué regla se incumplió | intérprete + pruebas de programas rotos |
| Memoria sin fugas ni dobles liberaciones | reglas de memoria demostradas + `-prueba`-style de detección |
| Números siempre definidos: o caben o fallan mostrando la operación | pruebas de desbordes en los bordes |
| Concurrencia sin carreras: compartir solo con permiso comprobable | reglas del RFC 0007 + pruebas con hilos |

## 8. Alcance de la primera versión

**Sí:** terminal, cálculos, texto, archivos, simulaciones; concurrencia; Linux x86-64; binarios estáticos.

**No (todavía):** red y servidores, bibliotecas de C, Windows/ARM, gráficos. Cada uno tendrá su RFC cuando llegue su turno (0008…).

**Herramientas:** el compilador nuevo en Rust, cero dependencias; el intérprete de referencia en Python (solo biblioteca estándar); las pruebas, en Python.

## 9. Mapa de RFCs

| RFC | Tema | Estado |
|---|---|---|
| 0000 | Principios y metodología | borrador (pendiente tu aprobación) |
| 0001 | Este: visión | borrador |
| 0002 | Valores, tipos y expresiones: reglas | por escribir |
| 0003 | Funciones, control y errores: reglas | por escribir |
| 0004 | Memoria: dueño único por bloque: reglas | por escribir |
| 0005 | Contratos en las firmas | por escribir |
| 0006 | Certificado de compilación | por escribir |
| 0007 | Concurrencia sin carreras | por escribir |
| 0008… | Biblioteca, C, plataformas, red | por escribir |

## 10. Defectos de Tino que hay que corregir (catálogo)

Pendientes de dueño — cada uno se asigna al RFC que lo arregle:

1. El compilador se detiene en el **primer error**; debería mostrar varios por corrida.
2. Mensajes engañosos: `@ 1..20 ->`, `usa "otro.tino"`, `Pila(T) = (xs: [T])`.
3. Un parámetro llamado `true` se acepta y falla después.
4. `read` convierte bytes que no son UTF-8 en `?` y `save` dice `true` con la salida dañada — hay que decidir: rechazar o conservar los bytes (regla en el RFC 0002).
5. El README dice "sin una sola palabra reservada" y hay tres — resuelto: reservadas solo las necesarias, con las palabras que se proponen en el §3 y eliges tú (P8 enmendado).
6. Faltan: funciones sin nombre, más de una plataforma, red.
7. Copias invisibles (`ys = xs` copia aunque nadie cambie) — tema de semántica/rendimiento para el RFC 0004.

## 11. Criterios de aceptación de este RFC

- [ ] Tú lo apruebas: estado `aprobado` en un commit aparte.
- [ ] Cada tema del mapa (§9) tiene su RFC y ningún tema se queda sin dueño.
- [ ] Los ejemplos (§3, §4, §6) marcan claramente qué es decisión tomada y qué es propuesta abierta.
- [ ] No contradice nada del RFC 0000.
- [ ] Cada defecto del catálogo (§10) está asignado a un RFC.

## 12. Fuera de alcance de este RFC

Las reglas matemáticas (van en 0002–0007), la forma final de la sintaxis, el diseño de contratos, certificado y concurrencia, y cualquier implementación.
