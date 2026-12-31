# ROADMAP — hacia dónde va Tino desde 2026-12-21

Auditoría completa con detalle en `docs/audit/2026-12-21-qa-audit.md`. Esta página es
el plan vivo: cada prioridad se ataca con pruebas de regresión antes de
cerrarse (reglas en `tickets/README.md`).

## Dónde estamos

- Núcleo estabilizado: espec y compilado coinciden en tuple (rc, stdout,
  stderr) en el grueso del lenguaje. RFC 0000–0008 implementados.
- Suite verde: **358 tests, 223 subtests** (sin warnings en los tres
  crates de Rust).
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

## Prioridad 1 — decisión de diseño: tags o limitación declarada

La representación sin tags tiene dos agujeros reales con salida falsa
(rc 0), que no se pueden arreglar localmente:

- **T-0026** (`Real` sin forma): `x: Real = 0.0` vía variable imprime `0`;
  enteros ≥ 2^53 en contexto `Real` se reinterpretan como f64.
- **T-0027** (centinela `none`): un valor `0` en mapa se lee como `none`
  (y se imprime `none`).

Decisión pendiente: **(a)** añadir tags a la representación (una palabra
de clase por valor o un bit de presencia por celda), que cierra T-0026,
T-0027 y gran parte de T-0028/T-0029/T-0030 de golpe, a cambio de tocar
toda la ABI interna; o **(b)** declarar la limitación en el RFC 0002 y
dejarla como precio documentado del diseño sin tags. Es la decisión que
más cambia el rumbo del proyecto; no se ejecuta sin discusión.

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
