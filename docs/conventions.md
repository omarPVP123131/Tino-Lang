# Convenciones permanentes del proyecto

Estas reglas rigen desde 2026-12-21 y se aplican a todo cambio nuevo.
La auditoría de su adopción está en `docs/audit/2026-12-21-architecture-audit.md`.

## 1. Idioma

| Qué | Idioma | Ejemplo |
|---|---|---|
| Identificadores de código (funciones, tipos, variables, módulos) | inglés | `emit_fits_h`, `run_both`, `TestFunctions` |
| Rutas, carpetas y nombres de archivo | inglés | `crates/tino-codegen/`, `tests/spec/test_regression_rust.py` |
| Comentarios y documentación | español | este archivo, los RFC, los tickets |
| Mensajes de commits | español, sin tildes (estilo histórico del repo) | `refactor: reorganizar workspace en crates y carpetas en ingles` |

Excepciones deliberadas (no son código anfitrión):

- Los **diagnósticos del lenguaje** (`error: ...`) son inglés porque así
  los fija la especificación; cambiarlos exige RFC y paridad en ambas
  implementaciones.
- El **contenido de los programas `.tino`** de `tests/oracle/` y de las
  pruebas es dato de entrada (programas de usuario), no código del
  proyecto: se conserva tal cual.
- Las **etiquetas de datos** en las pruebas (nombres de subTest, nombres
  de mutantes) pueden quedar en español: son datos, no identificadores.
- La salida de las herramientas de desarrollo (`tests/oracle.py`) es
  documentación en español.

## 2. Arquitectura por crates

```
Cargo.toml                  workspace (un solo Cargo.lock)
crates/
  tino-syntax/              fundación: diag, lexer, parser, tipos, sha256
  tino-check/               chequeo de tipos + contratos/certificados
  tino-codegen/             x86-64: emisión, impresoras, runtime (+ native/)
  tino-cli/                 binario `tino` (package name del crate)
  tino-verify/              binario `tino-verify` (verificador independiente)
reference/                  intérprete y verificador Python de referencia
tests/
  spec/                     suite pytest (espec + compilador)
  oracle/                   corpus de 89 programas .tino + tests/oracle.py
docs/
  rfc/                      RFC 0000–0008 (decisiones y especificación)
  audit/                    auditorías fechadas
  conventions.md            este archivo
tickets/                    T-NNNN con slug en inglés; el repo manda sobre Sheets
research/                   tesis (.tex, ES/EN)
ROADMAP.md                  plan vivo por prioridades
```

Reglas de dependencia (dirección única, sin ciclos):

```text
tino-syntax  <-  tino-check  <-  tino-codegen  <-  tino-cli
     ^
     +-----------  tino-verify  (solo depende de tino-syntax)
```

- `tino-syntax` no depende de ningún crate interno.
- `tino-verify` jamás depende de `tino-check` ni de `tino-codegen`: la
  independencia del verificador es parte de la confianza del RFC 0006.
- `tino-cli` es el único binario dirigido al usuario; su nombre de
  binario sigue siendo `tino`.
- Cero dependencias externas en todo el workspace.

## 3. Historia: prohibido perderla

- **Prohibido reescribir historia**: nada de `rebase`, `squash` ni
  `force-push` sobre commits existentes. Los fixes son commits nuevos.
- Los renombres y movimientos se hacen con `git mv` para conservar la
  trazabilidad (`git log --follow`).
- Tras cada hito se guarda un **bundle Git completo** (`git bundle
  create <archivo> HEAD`, verificado con `git bundle verify`) en la
  carpeta `tino` de Google Drive. Los respaldos viejos no se borran ni
  se sobrescriben: cada hito crea el suyo (`tino-lang-history-<hash>.bundle`).

## 4. Calidad y paridad

- Suite siempre verde: `cargo build --release`, `pytest tests/spec`,
  `python3 tests/oracle.py` (89 programas).
- Paridad espec↔compilado por tupla completa `(rc, stdout, stderr)`.
- Toda brecha nueva abre ticket con reproducción mínima y prueba de
  regresión antes de cerrarse (`tickets/README.md`).
- Nunca salida falsa: lo no soportado es rc 2 honesto.
