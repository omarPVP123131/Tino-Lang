# Auditoría general — 2026-12-21

- **HEAD:** `6c5044a` (workspace de crates completo; árbol limpio al inicio).
- **Método:** `cargo build --release` en `compilador/` y `verificador/`, suite
  completa, y sondas de paridad espec↔compilado comparando la tupla completa
  `(rc, stdout, stderr)` (no solo rc).
- **Resultado base:** builds OK; suite **354 passed, 189 subtests** verde.

## 1. Los 5 tickets `abierto` están implementados; falta el cierre documental

Las reproducciones literales de cada ticket hoy dan **MATCH** completo
(rc, stdout y stderr idénticos en ambas implementaciones):

| Ticket | Hoy | Commit que lo cerró en código |
|---|---|---|
| T-0001 (`print(Text)` top-level) | MATCH (`print("casa")` → `"casa"`; también multi-argumento) | `5f95672` |
| T-0004 (16 vs 30 reservadas) | `tesis.tex` y `tesis-en.tex` dicen **30**; RFC 0001 trae la corrección histórica; `RESERVED` tiene 30 en espec y en `tino-syntax` | `5f95672` |
| T-0011 (anclas) | MATCH en valor lineal en lista y en expresión-sentencia no-`none` | `286a870` |
| T-0023 (guardas de lista) | MATCH en la reproducción principal (`push(xs, "a")` → rc 1 con el valor) | `e7e7388` + `489212c` |
| T-0024 (todos los errores) | MATCH: los 3 errores de la reproducción, stderr idéntico | `2a118c5` |

La hoja **«Tino — Tickets»** muestra exactamente esos 5 en `abierto`
(filas 2, 5, 12, 24, 25) y el resto `cerrado`: repo y hoja coinciden entre
sí, pero no con el código. El cierre es documental: Resolución citando el
commit en el ticket + `cerrado`/`2026-12-21` en Sheets.

Notas menores del paso T-0004: la nota histórica del RFC 0001 cita la ruta
vieja `compilador/src/check.rs` (hoy `crates/tino-check/src/check.rs`).

## 2. Residuales clase A — rc 0 con salida incorrecta («en silencio»)

La regla madre del RFC 0002 es «nunca en silencio»; estos cinco la rompen
hoy. Causa común: **valores sin tags en runtime** (el compilado discrimina
por rango/tipo estático donde puede). Documentados en T-0003, re-verificados:

| Caso | Compilado | Espec |
|---|---|---|
| `push(xs, true)` en `xs: [Int]` | rc 0, imprime `[1, 1]` | rc 1, `value [1, true] does not fit [Int] (line 3)` |
| `x: Real = 9007199254740993; print(x)` | rc 0, `4.450147717014404e-308` (bits reinterpretados) | rc 0, `9007199254740993` |
| `x: Real = 0.0; print(x)` | rc 0, `0` | rc 0, `0.0` |
| `r: R = P(x: 1); print(r == P(x: 1))` (alias `R = P`) | rc 0, `false` | rc 0, `true` |
| Mapa crecido a 40 llaves: `m["k0"]` con valor `0` | rc 0, `none` (aunque `print(m)` sí muestra `"k0": 0`) | rc 0, `0` |

Matiz accionable: el caso `push` con literal `Bool` sí es detectable en
compilación (el tipo estático del argumento delata el desajuste), a
diferencia de los casos `Real`. El caso de mapa es el centinela `0` sin
tags tras el crecimiento/rehash.

## 3. Residuales clase B — rc 2 honesto (el espec sí lo hace)

El compilador rechaza limpio con `… not compiled yet`; nunca salida falsa:

- **Impresión `[Int | Text]`** (lista y elemento): rc 2. Existe maquinaria
  `mixed_dispatch` sin cablear a variables.
- **Igualdad Dyn no numérica**: `[1, "a"] == [1, "a"]` → rc 2.
- **Igualdad Dyn anidada mixta**: `[1, [2]] == [1.0, [2.0]]` → rc 2
  (la numérica plana `[1, 1.5] == [1.0, 1.5]` sí es MATCH).
- **Orden `< <= > >=` sobre `Text`/`Bytes`/`Bool`** → rc 2 (**hallazgo de
  esta auditoría**, no estaba en la lista de T-0003): el espec ordena
  (`"a" < "b"` → `true`, `b"a" < b"b"` → `true`, `true < false` → `false`).
  Este hueco **no** sufre el problema sin-tags: los tipos son conocidos
  estáticamente en codegen.
- Otros sitios `yet` en `codegen.rs`: llaves de mapa sin forma estática,
  `spawn` en posición de expresión (como sentencia sí compila; la suite del
  RFC 0007 está verde), un rincón de igualdad `Text/Real/Bytes` por la vía
  no numérica (la igualdad `Text`/`Bytes` por variables es MATCH), y
  operaciones `Text` distintas de `+` (rc 2 con mensaje que dice
  «concatenation» aunque la operación sea otra).

Verificado MATCH hoy, entre otros: igualdad `Text` por variables, igualdad
`Bytes`, concatenación `Text` dinámica, aritmética sobre elemento de unión
con entero grande, mapa de 40 llaves (`k39` y `.len`; el fallo es solo el
lookup del valor `0`, clase A).

## 4. Higiene

- **Warnings del build:** `tino-codegen` 11, `tino-syntax` 3, verificador 3.
  Incluyen código muerto: `emit_fits` nunca usado (sustituido por la vía
  `emit_fits_h` de T-0023), `walk_ctor` sin usar, `set_expect`/`expect_for`
  sin usar, campos nunca leídos (`ret_ty`, `sigs`, `upto`, `tys`, `clos`),
  un `use Reg::*` sobrante y variables sin usar.
- **RFCs con texto atrasado:** RFC 0001 §12 con los criterios en `[ ]`, su
  tabla de §10 aún dice «0008… por escribir», y la nota T-0004 con la ruta
  vieja (ver §1). RFC 0008 con sus criterios en `[ ]` pese a estar
  `implementado`. El comentario `RESERVED` del espec («las 16 palabras»)
  describe solo el primer bloque; no es falso, pero presta a confusión.
- Cosméticos preexistentes ya anotados: caret más ancho en error de
  `fn(a: Real) Real`; redacción del diagnóstico `Where<Struct>`.

## 5. Estado de RFCs y rumbo declarado

- RFC 0000 y 0001: `aprobado`. RFC 0002–0008: `implementado`.
- El paso 8 del plan del RFC 0000 («biblioteca, bibliotecas de C,
  plataformas») quedó cubierto en su parte de biblioteca/módulos por el
  0008. Lo que el propio 0008 deja fuera de alcance y el 0001 (§9–§10)
  lista como temas sin dueño: **FFI / bibliotecas de C**, **plataformas**
  distintas de Linux x86-64, **biblioteca mayor** (matemáticas, texto
  avanzado, fechas), namespaces `mod.f` y visibilidad. «Sin red» es
  decisión cerrada (0000/0008), no un pendiente.
- Trayectoria de largo plazo (RFC 0001 §9): autocompilación → escribir
  otros lenguajes en Tino → RFC de plataformas → bare-metal → kernel.
  No hay RFC 0009 redactado: el siguiente tema es decisión de dirección.

## 6. Recomendación priorizada (propuesta; nada de esto se ejecutó aún)

1. **Cierre documental** de T-0001, T-0004, T-0011, T-0023 y T-0024 en repo
   + Sheets, con la ruta del RFC 0001 corregida de pasada. Barato y deja el
   sistema consistente. Si se quiere trazar lo residual, abrir tickets
   nuevos para la clase A en vez de dejarlos solo en esta auditoría.
2. **Clase A, caso por caso:** perseguir paridad donde el tipo estático lo
   permite (p. ej. `push` con literal `Bool`); documentar como limitación
   declarada del fragmento sin tags donde no (como ya hace T-0003 con Real).
3. **Orden `Text`/`Bytes`/`Bool`:** slice acotado, sin problema de tags;
   candidato natural a siguiente feature pequeña con regresión propia.
4. **Impresión de unions mixtas** (`[Int | Text]`): cablear la maquinaria
   `mixed_dispatch` existente. Alcance medio.
5. **Igualdad Dyn** (no numérica y anidada): la más dura sin tags ni forma
   estática; dejar para el final o rediseñar con forma.
6. **RFC 0009:** elegir dirección (FFI/C, plataformas, biblioteca mayor)
   con discusión; es trabajo de diseño, no de código.

## Actualización (misma jornada)

Ejecutado según §6: cierre documental de T-0001/T-0004/T-0011/T-0023/
T-0024; guardas `Bool`<->`Int` y `push` disjunto (`cb12810`), orden
`Text`/`Bytes`/`Bool` (`2d64666`), igualdad nominal por flujo
(`cd0473b`), impresión mixta (`b2ebe7f`), warnings a cero (`e9cd0c0`) y
regresión (`e2c9c0a`). Residuales vivos: tickets T-0026 a T-0030 y
`ROADMAP.md`. Suite tras la cola: 358 passed, 223 subtests.
