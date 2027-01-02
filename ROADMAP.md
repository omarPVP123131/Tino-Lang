# ROADMAP — hacia dónde va Tino desde 2026-12-21

Auditoría completa con detalle en `docs/audit/2026-12-21-qa-audit.md`. Esta página es
el plan vivo: cada prioridad se ataca con pruebas de regresión antes de
cerrarse (reglas en `tickets/README.md`).

## Dónde estamos

- Núcleo estabilizado: espec y compilado coinciden en tuple (rc, stdout,
  stderr) en el grueso del lenguaje. RFC 0000–0008 implementados.
- Suite verde: **403 tests, 694 subtests** (sin warnings en los crates
  de Rust); corpus oracle 89/89.
- Cerrados: T-0001 a T-0038 (T-0028 cerrado con la etapa D1:
  igualdad dinamica por variable).

## Prioridad 0 — hecho (2026-12-21)

- [x] Cierre documental de T-0001/T-0004/T-0011/T-0023/T-0024 (repo y
      Sheets).
- [x] Guardas `Bool` <-> `Int` y `push` disjunto con mensaje exacto.
- [x] Orden `< <= > >=` para `Text`, `Bytes` y `Bool`.
- [x] Igualdad nominal de structs por constructor (flujo local).
- [x] Impresión de uniones mixtas escalar+puntero.
- [x] Código muerto y warnings a cero en los tres crates.

## Prioridad 1 — tags dirigidos por tipo (decidida el 2026-12-21)

La representación sin tags tenía dos agujeros con salida falsa (rc 0):

- **T-0026** (`Real` sin forma): `x: Real = 0.0` vía variable imprimía `0`;
  enteros ≥ 2^53 en contexto `Real` se reinterpretaban como f64.
- **T-0027** (centinela `none`): un valor `0` en mapa se leía como `none`.

**Decisión: tags dirigidos por tipo** (RFC 0002 §10): tag de forma solo
en valores `Real` y bit de presencia solo en `T or none` escalares,
junto al payload en todo almacenamiento; `Int` y los tipos puntero no
llevan tag (§9 intacto). Se descartaron los tags completos, la
limitación declarada y el cambio de semántica numérica.

- [x] *Fase honesta* sin cambio de representación: forma numérica
  estática por variable y retorno (`1fe51bf`, T-0026 demostrable) y
  `print(m[k])` directo con presencia explícita (`43e2abc`, T-0027
  directo).
- [x] *Fase 1 — tags de `Real`*: valor etiquetado en contenedores,
  parámetros, retornos y structs (fat `d91a952`..`cf99e05`); la
  igualdad numérica discrimina por tag. Auditoría 2026-12-31:
  los cinco clusters de salida falsa cerrados con regresión
  (`TestExactCompareT0026`), y también las comparaciones dentro
  de predicados `where` (tag del candidato por las guardias,
  frontera >= 2^53 exacta) y los fits por forma (veredictos y
  mensajes exactos, `TestFitsFormsT0026`) y las uniones
  mixtas con `Real` etiquetadas en escalares (`TestMixedRealUnionT0026`);
  quedan residuos
  honestos rc 2 en su ticket.
- [x] *Fase 2 — presencia en `T or none` escalar*: el bit viaja con el
  valor (variables, parámetros, contenedores, `or` de respaldo).
  Cerrado en `b2244fb` con `TestScalarPresenceT0027` (repo y Sheets).
- [x] Cierre de T-0026 (2027-01-01): auditoría por flujo hecha (2026-12-31);
  la presencia en claves de mapa y en contenedores centinela
  quedó cerrada (residual 9); la conversión de copia
  pareado -> plano convierte en runtime (tag 0 en paridad;
  presencia/flotante vivos rc 2 honesto de runtime, ver
  ticket). La forma `Real`
  de elementos/valores en literales hacia contenedores planos
  quedó cerrada (residual f1, guardas por elemento en el
  build); las claves `Real` hacia clave simple son rc 2
  honesto. Los payloads
  de canal etiquetados (residual 2) y las claves de mapa con
  forma `Real` (residual 3) quedaron cerrados. El ticket cierra
  con los residuales honestos de layout plano aceptados como
  clase permanente (ver ticket); la compuerta de imprimir `Any`
  de canales inferidos se cerró con la inferencia de elemento
  de canal (`7ee3ca2`).

## Prioridad 2 — paridad restante por clase (con tags sería automática)

- **T-0028** (cerrado): igualdad de uniones
  dinámicas sin forma estática (`rc 2` honesto, sin salida falsa).
  Avance (`Mix`): escalar+puntero con una sola clase escalar ya
  compara por clase en runtime, dentro y fuera de contenedores,
  y los rangos de puntero quedaron acotados a rodata real y heap
  asignado. La igualdad de uniones de listas (`[[1], ["a"]]`)
  cerró por fusión de forma (`39cfb2e`). Quedan honestos rc 2
  la impresión de la lista heterogénea con `Text` y lista
  (PN7) y su igualdad por variable (PN8 entre literales ya
  compara por posicion en paridad). Los mapas por variable y
  de distinto stride (U1) ya imprimen: la forma del mapa viaja
  en la palabra de clase (`5 | id<<8`, tabla `.MAPSHAPES`) y
  `q_dyn_map` despacha por stride; un literal pareado hacia
  union mixta ya no se aplana (conserva su forma). La igualdad
  dinamica por variable cerro con el comparador en runtime
  `q_dyn_eq` (etapa D1): clasifica hojas por la palabra de
  clase y los rangos de puntero, structs por `ctor_id` con un
  helper por constructor, y mapas por `.MAPSHAPES`; queda
  honesto un `Bool` dentro de contenedor sin forma. La impresión e igualdad
  `Int | Bool` por variable cerraron con el tag de forma
  `Bool` (3, distinto de la ausencia), con `push` convirtiendo
  la fuente al layout del tipo resultado en ambas direcciones
  y los mensajes de `fit` despachando por tag. Es el mismo
  hueco de fondo que la impresión de contenedores heterogéneos
  planos (`[P | Text]`, mapas de firmas distintas): sin
  tags por elemento, dos clases son indistinguibles en crudo.
  Matiz (`1d7bf3b`): las uniones de contenedores con la **misma
  clase de layout** ya imprimen y guardan en paridad con el tipo
  fusionado (`TestMergedContainerSigs`); los mapas de clase
  distinta imprimen y comparan por su forma en `.MAPSHAPES`
  (etapas D2/D1).
- **T-0029** (cerrado en `0db8831`): lo despachable despacha
  (firmas idénticas, escalar+puntero con una sola clase escalar,
  uniones solo-struct por id nominal); lo demás, rc 2 honesto.
  Nunca más punteros crudos en silencio.
- **T-0030** (cerrado en `23d5904`): la identidad nominal viaja en
  la palabra 0 del struct (id del constructor); la igualdad y la
  impresión nominal la siguen por cualquier flujo.
- **T-0038** (cerrado): la auditoría audit14 (64 programas, tuplas
  completas) dejó tres crashes/salidas falsas: `cases` dentro de
  `each` segfaultaba (el scrutinee compartía `lp1` con el cursor;
  ahora slot dedicado `lp3` = -128), la clausura recursiva por
  autocaptura segfaultaba (captura sin enlace; espejo de
  `_fill_caps`: se liga antes y se parchea al guardar) y la
  mutación de una captura persistía entre llamadas (snapshot por
  llamada con copia superficial del objeto cierre, como
  `dict(fd.caps)` del espec). De paso: subrayado de 1 caracter en
  los errores de fin de línea del parser y la compuerta de
  imprimir `Any` ya no aparece en cascada junto a errores
  genuinos. Audit14+15+16: 85/85 en paridad.

## Prioridad 3 — escribir el RFC 0009 (dirección)

Lo que hoy está fuera de alcance por diseño (RFC 0008, §Fuera de alcance):
FFI con C y bibliotecas compartidas, plataformas distintas de Linux
x86-64, biblioteca mayor y red. Requieren su propio RFC con decisiones
asesoradas (empaquetado, ABI, seguridad) antes de tocar código.
El **RFC 0009** (`docs/rfc/0009-ffi-platforms-and-library.md`,
borrador 2027-01-01, aprobado como dirección 2027-01-02) fija
la dirección: FFI declarativo con
frontera por copias y certificado v3, plataformas tras aislar el
backend con puerta de paridad por plataforma (aarch64 Linux
primero), biblioteca mayor por palabras del mecanismo del 0008
y red pendiente de la decisión de modelo de bloqueo.
Paso 1 (preparación) hecho: el trait `Backend` y LinuxX8664
viven en `crates/tino-codegen/src/backend.rs` (constantes de
layout, emisor `Asm` y primitivas, `wrap_elf`, arranque y
salida); la salida es byte a byte la misma (suite 405/702 y
oráculo 89/89 verdes). El no-determinismo de salida de
T-0039 quedó corregido en el mismo ciclo.
Paso 2 (ffi-spec) hecho: `extern "ruta"` con firmas se parsea en
ambos lados y se rechaza con un único error estático honesto
(`'extern' declarations are not implemented yet`) hasta que el
ABI exista; `extern` no es palabra reservada.

## Prioridad 4 — mantener lo ganado

- Toda brecha nueva: ticket con reproducción mínima y regresión.
- Suite siempre verde; paridad por tupla completa (rc, stdout, stderr).
- **T-0040** (cerrado): el lookahead de constructores del
  espec no exigía `(` y mal-parseaba `id op id:`.
- **T-0039** (cerrado): la salida era no determinista con
  varios structs (se iteraba el `HashMap` de alias al emitir
  impresoras); claves ordenadas, mismo SHA-256 en cada corrida.
