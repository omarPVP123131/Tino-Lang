# ROADMAP — hacia dónde va Tino desde 2026-12-21

Auditoría completa con detalle en `docs/audit/2026-12-21-qa-audit.md`. Esta página es
el plan vivo: cada prioridad se ataca con pruebas de regresión antes de
cerrarse (reglas en `tickets/README.md`).

## Dónde estamos

- Núcleo estabilizado: espec y compilado coinciden en tuple (rc, stdout,
  stderr) en el grueso del lenguaje. RFC 0000–0008 implementados.
- Suite verde: **360 tests, 231 subtests** (sin warnings en los crates
  de Rust).
- Cerrados: T-0001 a T-0025. Los residuales conocidos están registrados
  como T-0026 a T-0030.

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
  directo). Suite: 360 tests, 231 subtests.
- [ ] *Fase 1 — tags de `Real`*: valor etiquetado en registros,
  parámetros, retornos y contenedores; impresoras, aritmética e
  igualdad dejan de discriminar por rango. Cierra T-0026.
- [ ] *Fase 2 — presencia en `T or none` escalar*: el bit viaja con el
  valor (variables, parámetros, contenedores, `or` de respaldo).
  Cierra T-0027.
- [ ] Cierre de tickets T-0026/T-0027 con regresión por flujo
  (contenedores, parámetros, bucles) y respaldo en Drive.

## Prioridad 2 — paridad restante por clase (con tags sería automática)

- **T-0028**: igualdad de uniones dinámicas sin forma estática (`rc 2`
  honesto, sin salida falsa).
- **T-0029**: impresión de `[Int | Bool]`, `[Real | Text]`, `[P | Text]`
  (rc 2 honesto; el caso dos-puntero admite despacho por segmento).
- **T-0030**: identidad nominal de structs a través de parámetros,
  ramas y contenedores (salida falsa `false` vs `true` del espec).

## Prioridad 3 — escribir el RFC 0009 (dirección)

Lo que hoy está fuera de alcance por diseño (RFC 0008, §Fuera de alcance):
FFI con C y bibliotecas compartidas, plataformas distintas de Linux
x86-64, biblioteca mayor y red. Requieren su propio RFC con decisiones
asesoradas (empaquetado, ABI, seguridad) antes de tocar código.

## Prioridad 4 — mantener lo ganado

- Toda brecha nueva: ticket con reproducción mínima y regresión.
- Suite siempre verde; paridad por tupla completa (rc, stdout, stderr).
