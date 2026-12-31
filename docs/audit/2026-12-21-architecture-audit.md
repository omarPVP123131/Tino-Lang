# Auditoría de arquitectura y convención de idioma — 2026-12-21

Auditoría posterior a la reorganización decidida por el usuario:
**código en inglés, rutas y carpetas en inglés, comentarios y
documentación en español, arquitectura limpia por crates, historia de
commits protegida en Drive**. Las reglas permanentes quedaron en
`docs/conventions.md`. La auditoría funcional previa está en
`2026-12-21-qa-audit.md` (mismo directorio).

## Método

- `cargo build --release` en la raíz (warnings: 0).
- Suite completa: `pytest tests/spec` → **358 passed, 223 subtests**.
- Corpus: `python3 tests/oracle.py` → **89/89 programas OK**.
- Inventario de rutas, crates, dependencias, tickets y literales.

## Lo que tenemos

### Estructura (después)

```text
Cargo.toml + Cargo.lock          workspace único, 5 crates, 0 dependencias externas
crates/tino-syntax/              diag, lexer, parser, tipos, sha256      (~2.8k líneas)
crates/tino-check/               check.rs + contract.rs en un crate      (~8.1k líneas)
crates/tino-codegen/             codegen.rs + native/realfmt.c           (~8.3k líneas)
crates/tino-cli/                 binario `tino`                          (~0.7k líneas)
crates/tino-verify/              arith, cert, replay, main               (~5.1k líneas)
reference/                       tino_spec.py + tino_verifier.py         (~9.3k líneas)
tests/spec/                      13 archivos pytest (espec + compilador)
tests/oracle/                    89 programas .tino (slugs en inglés) + oracle.py
docs/rfc/                        RFC 0000–0008 (slugs en inglés)
docs/audit/                      esta auditoría + la de QA
tickets/                         30 tickets (slugs en inglés), 25 cerrados, 5 abiertos
research/                        tesis.tex / thesis-en.tex
ROADMAP.md, README.md, docs/conventions.md
```

Dependencias (una sola dirección, verificada en los `Cargo.toml`):
`tino-syntax ← tino-check ← tino-codegen ← tino-cli`, y
`tino-verify` depende **solo** de `tino-syntax` (la independencia del
verificador del RFC 0006 se mantiene tras integrarlo al workspace).

### Estado funcional

- RFC 0000–0008 implementados; paridad espec↔compilado en el núcleo.
- Cola de la auditoría funcional cerrada el mismo día: guardas
  `Bool`↔`Int`, orden `Text`/`Bytes`/`Bool`, igualdad nominal por
  constructor, impresión de uniones mixtas, warnings a cero.
- Tickets: T-0001–T-0025 **cerrados**; abiertos T-0026–T-0030.

### Historia protegida

- Sin reescritura: todo movimiento fue `git mv`; la cadena de commits
  es continua (106 commits antes de esta auditoría).
- Bundle Git completo previo a la reorganización en Drive
  (`tino-lang-history-4f93d9e.bundle`, carpeta `tino`, verificado:
  104 commits, clonable). El respaldo anterior (`tino-lang.tgz`, 40
  commits) no se tocó.
- Política permanente en `docs/conventions.md` §3 (un bundle por hito,
  sin sobrescribir).

### Convención de idioma (aplicada)

- **Rutas/carpetas/archivos: inglés.** Raíz sin carpetas en español:
  fuera `compilador/`, `verificador/`, `pruebas/`, `investigacion/`,
  `rfc/` suelta y `auditoria-*.md`; dentro `crates/`, `reference/`,
  `tests/`, `research/`, `docs/rfc/`, `docs/audit/`. Slugs de RFC,
  tickets y corpus traducidos (los ID `T-NNNN` y RFC no cambian).
- **Código: inglés.** La producción ya lo era casi por completo; se
  renombraron los residuos (`miembros` → `members`, `es_o_none` →
  `is_or_none` en Rust) y **todos los nombres de clases, métodos,
  helpers y variables de las pruebas Python** (~440 identificadores:
  `TestFunciones` → `TestFunctions`, `correr_ambos` → `run_both`, …),
  con las referencias en tickets actualizadas. `grep` de definiciones:
  sin identificadores en español en Rust ni en Python.
- **Comentarios y documentación: español.** Sin cambios de fondo; solo
  se actualizaron las rutas citadas.

## Lo que falta

### Funcional (tickets abiertos, por prioridad del ROADMAP)

1. **Prioridad 1 — decisión de diseño** (bloquea lo demás):
   - T-0026 `Real` sin tags: `0.0` vía variable imprime `0`; enteros
     ≥ 2⁵³ se reinterpretan como flotante (salida falsa, rc 0).
   - T-0027 Centinela `none`: un valor `0` en mapa se lee/imprime `none`.
   - Decisión: tags en la representación o limitación declarada en el RFC 0002.
2. **Prioridad 2 — paridad restante** (con tags sería automática):
   - T-0028 Igualdad Dyn sin forma estática (rc 2 honesto).
   - T-0029 Impresión `[Int | Bool]`, `[Real | Text]`, `[P | Text]` (rc 2 honesto).
   - T-0030 Igualdad nominal de structs por parámetros/ramas/contenedores (salida falsa).
3. **Prioridad 3 — RFC 0009** (dirección): FFI/C, plataformas,
   biblioteca mayor/red. Hoy fuera de alcance por diseño (RFC 0008).

### Arquitectura (deuda técnica registrada, no bloqueante)

- **Monolitos**: `codegen.rs` (~8.3k líneas), `check.rs`+`contract.rs`
  (~8.1k, acoplados por tipos compartidos: separarlos en crates ya
  rompió una vez y quedó como un solo crate a propósito),
  `tino_spec.py` (~7.1k en un archivo), `replay.rs` (~3k). Candidatos a
  dividir por módulos dentro de cada crate cuando se toque esa zona.
- `tino-verify` es crate binario sin `lib.rs` (los demás sí exponen
  biblioteca); aceptable hoy, homogeneizable si se divide.
- `description` de paquete mixta: `tino-cli` en inglés; `tino-syntax`,
  `tino-check`, `tino-codegen` y `tino-verify` en español. Es
  documentación (válida en español según la convención), pero conviene
  unificar criterio en un pase menor.
- **Literales en español que quedan** (deliberados, ver convención):
  contenido de programas `.tino` de prueba, etiquetas de datos
  (subTest/mutantes) y la salida de `tests/oracle.py`. Los diagnósticos
  del lenguaje son inglés por especificación.
- **Sin CI** en el repo (ni `.github/`): la suite se corre a mano; es
  el hueco de infraestructura más claro junto con la falta de remoto.
- **Sin remoto Git**: el respaldo es el bundle en Drive (carpeta
  `tino`). Funciona como archivo histórico, pero un remoto daría
  colaboración y CI; decisión pendiente del usuario.

## Veredicto

La reorganización quedó completa y verificada (build, suite y corpus
en verde tras cada commit: `84eee76` estructura, `a4dd466`
identificadores, y esta auditoría). Lo que falta es, en orden: la
decisión de diseño de la prioridad 1, los residuales de la prioridad 2
que esa decisión arrastra, el RFC 0009, y la deuda menor de arriba.
