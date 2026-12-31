# RFC 0003 — Funciones, control y errores

- **Estado:** implementado
- **Fecha:** 2026-12-21
- **Decide:** cómo se declaran y llaman las funciones (con nombre y anónimas), cómo se asigna con permiso (`change`), el control de flujo (`if`, `each`, `while`, `loop`, `cases`, `stop`, `skip`), la salida `print` y los errores nuevos. Extiende el fragmento puro del RFC 0002 con estado y llamadas; la memoria (aliasing, liberación) queda para el 0004.

## Motivación

El 0002 dejó el lenguaje como una expresión pura: se evalúa una vez, no hay estado ni llamadas. Sin esto no se escribe ni un programa real: `main()` no existe todavía, un acumulador no existe, un bucle no existe. Este RFC añade **estado local, funciones y control** manteniendo la regla madre del 0002:

> **Demostrar o comprobar:** lo que se puede demostrar en compilación se demuestra; lo inevitable que admite comprobación se revisa al correr y **falla con mensaje**; lo que es imposible es error estático. Nunca en silencio.

Novedades de este RFC respecto al 0002:

1. **Permisos de cambio (`change`)**: parámetros inmutables por defecto; la mutación se pide y se concede en la firma y en la llamada. Regla local, demostrable — la semántica de memoria que la refina va en el 0004.
2. **Funciones anónimas con captura por copia** (compromiso del 0000 §1): un literal copia sus variables libres al crearse; no puede haber referencias colgantes.
3. **`cases` comprueba la exhaustividad**: los casos agotan el conjunto — o cubren todas las variantes o exigen `other`.
4. **Límite de pila definido**: la recursión no puede "caerse sin decir nada"; al llegar al límite, falla con mensaje, igual en el intérprete que en el binario.

## Especificación

### 1. Programa y entrada

```
programa := ítems*                  # tipos y expresiones: RFC 0002
           # + definiciones de función (este RFC)
```

- **Con `main`:** si el programa declara `main`, la entrada es `main()` (sin parámetros; con tipo de retorno ausente o `none`). Las expresiones de nivel superior no están permitidas junto con `main`: mezclarlas es error estático.
- **Sin `main`:** programa del fragmento 0002 — se evalúan las expresiones de nivel superior en orden y se imprimen sus resultados, como hasta hoy.
- **Sin variables de nivel superior:** una declaración o asignación fuera de una función es error estático (el estado vive en bloques).
- Las funciones se recogen **antes** de chequear cuerpos (referencias hacia adelante y recursión mutua válidas). Declaración duplicada: error estático.

### 2. Funciones con nombre

```tino
average(xs: [Real]): Real
  total: Real = 0.0
  each x in xs
    total = total + x
  total / xs.len                 # la última línea es el resultado

show(c: Color, age: Age)         # sin tipo de retorno = none
  print(c, age)
```

- **Forma:** `nombre(p1: T1, …, change pk: Tk, …): R` seguido de un bloque sangrado. Sin palabra `fn` (0001 §3). Los parámetros se declaran con tipo; `change` es opcional y primero.
- **Retorno:** el valor del bloque es su **última expresión**; `return e` (o `return` solo = `none`) puede aparecer en cualquier punto. Sin `: R` el retorno es `none`.
- **Regla de retorno** (subconjunto + §6): tipo de la última expresión (y de cada `return`) $S$ con $S \subseteq R$ demostrado; si no se puede demostrar y el contexto admite comprobación, se emite la comprobación en ejecución con mensaje (`value … does not fit …`), igual que los campos de estructura del 0002 §6. Consecuencia inmediata: un `if` sin `else` (tipo `none`) como última línea de una función con `: R` no compila — **la definitud de retorno cae del tipado, no de un análisis especial**.
- **Llamada:** `f(a1, …, an)` — aridad exacta; cada argumento con tipo $S$ cumple $S \subseteq T_i$ (mismo tratamiento demostrar/comprobar). Evaluación de argumentos **de izquierda a derecha**.
- **Recursión:** permitida; no se exige terminación (corrección parcial).

### 3. Variables y asignación

```tino
c: Int = 0                    # anotada
r = if ages.len > 2           # inferida: Int (se ensancha, ver abajo)
      average([1.0, 2.0, 3.0])
    else
      0.0
```

- **Declaración obligatoria con inicializador:** `nombre: T = e` o `nombre = e`. No hay variables sin valor.
- **Tipo fijo en la declaración.** Asignación `x = e`: $type(e) \subseteq type(x)$ — demostrado o comprobado en ejecución con mensaje.
- **Tipo inferido:** el de `e`, **ensanchado**: todo tipo enteros (rangos, `Int`) se ensancha a `Int`; el resto se toma tal cual. Sin esto, `x = 1` daría tipo `[1,1]` y `x = 2` no cabría — la anotación `x: Age = …` pide el refinamiento.
- **Alcance:** el bloque donde se declara y sus bloques anidados; declarar dos veces en el mismo bloque: error estático; sombrear en un bloque anidado: permitido. Declaración usada antes de aparecer: `unknown name` (0002).
- **Asignación a campos (`p.x = …`) y a índices (`xs[0] = …`):** no en este RFC — error estático; la escritura en datos llega con el 0004.

### 4. Permisos `change`

```tino
count(change n: Int)
  n = n + 1

main()
  c: Int = 0
  count(change c)              # doy el permiso en la llamada
```

| Regla | Excepción (error estático) |
|---|---|
| Parámetro sin `change`: inmutable dentro de la función | `cannot assign to immutable parameter 'x'` + help `declare it as 'change x: T' to allow assignment` |
| Parámetro con `change`: asignable | — |
| Argumento de `change` en la llamada: **variable** en alcance | `'change' argument must be a variable` |
| Una variable no puede recibir `change` dos veces en la misma llamada | `variable 'x' passed with 'change' twice` |
| Variable de bucle (`each`): inmutable, fresca en cada vuelta | `cannot assign to loop variable 'x'` + help `use a variable declared before the loop` |
| Locales: mutables sin permiso, dentro de su bloque | fuera de alcance: `unknown name` |

- Un parámetro `change` puede pasarse como `change` a otro (préstamo que dura la llamada; el valor vivo vuelve al terminar). El permiso es **estático**: en un programa bien tipeado ninguna asignación falla por permiso — es uno de los teoremas §9.
- Qué representa el permiso sobre la memoria (copiar o mutar en sitio) lo decide el 0004; aquí solo la mecánica.

### 5. Funciones anónimas (compromiso del 0000 §1)

```tino
double = (x: Int): Int
  x * 2
each y in ys
  print(double(y))
```

- **Forma:** literal con la misma forma que una definición, **sin nombre**, en posición de expresión; su bloque va sangrado respecto a la línea que lo contiene. Tipo: `(T1, …): Tn): R` — la sintaxis de tipo función ya existente del 0002.
- **Captura por copia:** al crearse, cada variable libre se **copia**; cambios posteriores de originales no afectan al literal ni al revés. Corolario: no hay referencias colgantes (el 0004 confirma esto con sus reglas).
- **Parámetros del literal: sin `change`** (mutar la copia no se ve desde fuera — sorpresa prohibida). Auto-recursión: no (sin nombre; se usa una función con nombre).
- Llamada: el valor llamado debe tener tipo función — si no: `cannot call a value of type T` + help `only function types can be called`. Comparar funciones con `==`/`<>`: error estático `functions cannot be compared`.

### 6. Control de flujo

```tino
if cond                        # cond: Bool (demostrado o comprobado, §6)
  …
else                           # 'else' en su propia línea, a la misma
  …                            # sangría que la palabra 'if'

r = if cond                    # forma valor: 'else' obligatorio;
  a                            # tipo = A | B (unión del 0002)
else
  b

each x in xs                   # xs: [T] (elementos) o [K: V] (claves)
  …                            # x: fresca e inmutable; 'stop'/'skip' válidos

while cond
  …

loop                           # infinita; solo 'stop' la sale

cases c                        # patrones: átomos, enteros, bools, textos
  Red
    …
  0
    …
  other                        # 'other' siempre posible; orden = primero que encaja
    …
```

- **`if` sin `else` como sentencia:** valor `none` (ramas descartadas). Como expresión, `else` es obligatorio.
- **`each`:** la secuencia se **copia al iniciar el bucle** (los cambios posteriores de la original no alteran la vuelta en curso — regla observable y demostrable; el 0004 puede cambiar el costo, no la conducta). Orden: índices de lista; claves de mapa **en orden de inserción del literal**.
- **`stop` / `skip`:** salen o reinician el bucle **más interno**. Fuera de bucle: `'stop' outside of a loop` / `'skip' outside of a loop`.
- **`cases`:** el patrón debe caber en el tipo del examinado (subconjunto — si no, `case … cannot be a value of …` con el mismo formato del 0002); patrón repetido: `duplicate case 'Red'`. **Exhaustividad comprobada en compilación:**
  - tipo finito (unión de variantes, `Bool`): todas las variantes presentes **o** `other`; si no: `cases does not cover 'Color'` + note `missing: Rojo, Azul`.
  - tipo infinito (`Int`, rangos, `Text`, …): `other` obligatorio — `cases on Int needs 'other'` + help `add an 'other' arm to cover the remaining values`.
  - Semántica: primer patrón que empata; con exhaustividad bien chequeada, **nunca** se llega a un caso sin brazo (teorema §9).
- `return` fuera de función: `'return' outside of a function`.
- Las condiciones son `Bool`: misma regla §6 del 0002 (subconjunto demostrado o comprobación con mensaje).

### 7. `print` — la salida mínima

- `print(v1, …, vn)` escribe los valores **con la misma función `render` del 0002** (enteros, `true`/`false`, `"texto"`, átomos, estructuras `Nombre(campo: valor)`, listas `[1, 2]`, mapas), separados por un espacio, y un salto de línea. Devuelve `none`. `print()` imprime solo la línea vacía.
- No es palabra reservada (0001 §3: las palabras de biblioteca no se reservan): se puede sombrear; llamar a un valor que no es función da el error de §5.
- Imprimir una función: error estático `cannot print a function`.
- Los programas con `main` imprimen **solo** con `print`; los del fragmento 0002 siguen imprimiendo sus resultados de nivel superior.

### 8. Errores

**Estáticos (nuevos, en inglés — P8):**

| Mensaje | Cuándo |
|---|---|
| `function 'f' is already defined` | declaración duplicada |
| `wrong number of arguments for 'f': expected 2, found 3` | aridad |
| (subconjunto, formato 0002) `X cannot be a value of Y` + note/help | argumento que no cabe en el parámetro |
| `cannot assign to immutable parameter 'x'` + help | §4 |
| `'change' argument must be a variable` | §4 |
| `variable 'x' passed with 'change' twice` | §4 |
| `cannot assign to loop variable 'x'` + help | §4 |
| `case … cannot be a value of …` (formato 0002) | patrón fuera del tipo |
| `duplicate case 'Red'` | patrón repetido |
| `cases does not cover 'Color'` + note `missing: …` | exhaustividad de tipo finito |
| `cases on Int needs 'other'` + help | exhaustividad de tipo infinito |
| `'stop' outside of a loop` / `'skip' outside of a loop` | fuera de bucle |
| `'return' outside of a function` | fuera de función |
| `program has top-level expressions and 'main'` + help `move the expressions into 'main'` | entrada ambigua |
| `variable declaration outside of a function` + help `declare it inside 'main' or another function` | estado de nivel superior |
| `cannot call a value of type T` + help | §5 |
| `functions cannot be compared` | §5 |
| `cannot print a function` | §7 |

**De ejecución (con mensaje, nunca en silencio):**

- Los del 0002 (desborde, división, índice, pertenencia) — sin cambios.
- Guardas de retorno/argumento/asignación con el mensaje `value N does not fit T (line L)` del 0002 §6.
- **`call stack overflow (line L)`** — la profundidad de llamadas (anidamiento + recursión) tiene límite **fijo: 1000**. El intérprete y el binario usan el mismo contador, así que el observable coincide byte a byte. Al llegar al límite, la llamada que lo excede falla con ese mensaje y sale con código 1. (Sin límite definido, la recursión profunda sería "caída sin mensaje" — prohibido por el 0001 §2.)

### 9. Reglas y teoremas

Notación: $\Gamma$ entorno de tipos (funciones y variables), $\sigma$ el estado (valores de variables vivas), $\vdash$ tipado, $\to$ un paso de evaluación con salida $w$ opcional. Traducción literal en `tests/spec/`.

- **T1 — Progreso con estado:** si $\vdash P$ y $\langle P,\sigma\rangle$ no es final, entonces $\langle P,\sigma\rangle \to \langle P',\sigma'\rangle$ (con $w$), o falla **únicamente** por una regla de error definida (§6 del 0002, guardas de §8, pila de §8). Nunca "atascado sin regla".
- **T2 — Preservación con estado:** si $\vdash P$ y $\langle P,\sigma\rangle \to \langle P',\sigma'\rangle$ entonces $\vdash P'$ y $\sigma'$ satisface $\Gamma$.
- **T3 — Permisos:** en un programa bien tipeado, toda asignación apunta a una local de su bloque o a un parámetro `change` con permiso concedido en la cadena de llamadas. Es estático: **cero** fallos de permiso en ejecución.
- **T4 — Retorno definitivo:** una función con retorno $R$ que termina, termina con un valor en $R$ (subconjunto demostrado o comprobado con mensaje). Ningún camino "se cae" sin valor.
- **T5 — Exhaustividad:** un `cases` bien tipeado siempre selecciona un brazo; no existe ejecución sin brazo aplicable.
- **T6 — Captura sin fugas:** un literal anónimo solo contiene copias; ninguna variable viva queda referenciada fuera de su bloque (enlace con el 0004).

(La demostración de T1–T6 es hito de tesis, junto con la correza del demostrador del 0002 §4.)

## Criterios de aceptación

- [x] Revisión: **cada forma** nueva de la gramática (§2–§7) tiene regla de tipado y regla de evaluación — sin huecos.
- [x] T1–T6 están enunciados en este RFC y `tests/spec/` los implementa como traducción literal, **después** de la aprobación.
- [x] Pruebas del intérprete: funciones (recursión, referencia hacia adelante, retorno por subconjunto con y sin guarda), `change` (los seis errores de §4), control (los cuatro bucles, `stop`/`skip` anidados, `if` valor), `cases` (variantes, `Bool`, `Int` con `other`, agotado, patrón fuera de tipo), `print` (cada forma de valor), anónimas (captura por copia: cambio tras crear no afecta), pila (1000 falla con `call stack overflow (line L)`, 999 no).
- [x] **Pruebas compilador-vs-intérprete** (oráculo, mismo harness que el 0002): mismo stdout, mismo stderr, mismo código de salida — incluido el mensaje de pila.
- [x] Golden tests: los mensajes de §8 pasan byte a byte (los tres multi-error del 0002 siguen pasando).
- [x] **Prueba de mutación:** romper a propósito una regla de este RFC (p. ej. no cobrar el límite de pila, o ignorar `change`) hace fallar las pruebas.
- [x] Compatibilidad: los 27 programas del oráculo del 0002 siguen idénticos (fragmento sin `main` intacto).
- [x] Este RFC no contradice el 0000, el 0001 ni el 0002 (revisión cruzada: `main()` del 0001 §3, literales anónimos del 0000 §1, frontera 0002 §"Fronteras").

## Compatibilidad

- **Confirma** la visión: 16 palabras (0001 §3 — ya reservadas completas desde el commit de reservas del 0002), `main()` como entrada, `if` con valor, `each … in`, `cases … other`, `change` en firma y llamada, funciones anónimas con captura por copia (0000 §1), `print` como palabra de biblioteca no reservada.
- **Extiende** el 0002: sus reglas no cambian; el fragmento sin `main` se comporta idéntico (criterio con los 27 programas). Las guardas de §6 se reutilizan tal cual para retorno, argumentos y asignación.
- **Añade restricciones a valores del 0002:** funciones no comparables con `==` y no imprimibles con `print` (reglas nuevas de este RFC, aplicables también al fragmento).
- **Fronteras:** aliasing, escritura en campos/índices, cópia vs. mutación en sitio → 0004; `requires`/`ensures` en firmas → 0005; biblioteca más allá de `print`, módulos `use` → 0008; `each` sobre rangos y texto, funciones nombradas anidadas, argumentos con nombre → futuros RFC.

## Fuera de alcance de este RFC

La memoria (0004), los contratos (0005), el certificado (0006), la concurrencia (0007), la biblioteca completa y los módulos. Tampoco optimizaciones: la regla es conducta observable, no rendimiento (el rendimiento lo da el 0004+).

## Implementación (commits planeados, tras aprobar)

1. `RFC 0003: intérprete de referencia — funciones, estado, control, print, pila (spec/)`
2. `RFC 0003: pruebas del intérprete (spec)`
3. `RFC 0003: compilador — funciones, change, control, casos, print, límite de pila`
4. `RFC 0003: pruebas compilador-vs-intérprete + mutación`
5. Estado `implementado` cuando todos los criterios pasen.
