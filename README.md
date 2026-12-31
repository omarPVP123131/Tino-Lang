# Tino

Lenguaje de programación con un único dueño por bloque de memoria,
contratos demostrables y certificado de compilación verificado de
forma independiente. Este repo contiene la especificación (RFC), el
intérprete de referencia, el compilador a x86-64 y el verificador.

## Estructura

| Ruta | Qué es |
|---|---|
| `crates/tino-syntax` | Fundación: diagnóstico, lexer, parser, tipos, SHA-256 |
| `crates/tino-check` | Chequeo de tipos, contratos y emisión del certificado |
| `crates/tino-codegen` | Generador de código x86-64 (ELF estático, sin enlazador) |
| `crates/tino-cli` | Compilador `tino` (build / run / verify / install) |
| `crates/tino-verify` | Verificador independiente de certificados (solo depende de `tino-syntax`) |
| `reference/` | Intérprete (`tino_spec.py`) y verificador Python de referencia |
| `tests/spec/` | Suite de pruebas (espec y compilador, paridad por tupla completa) |
| `tests/oracle/` | Corpus de 89 programas `.tino` y el script `tests/oracle.py` |
| `docs/rfc/` | RFC 0000–0008: principios, reglas, contratos, certificado, concurrencia, biblioteca |
| `docs/audit/` | Auditorías fechadas |
| `tickets/` | Tickets T-NNNN (fuente de verdad; espejo en Google Sheets) |
| `research/` | Tesis en español e inglés (`.tex`) |
| `ROADMAP.md` | Plan vivo por prioridades |

Las convenciones permanentes (código y rutas en inglés, comentarios y
documentación en español, arquitectura por crates, historia protegida)
están en [`docs/conventions.md`](docs/conventions.md).

## Construir y probar

```sh
cargo build --release            # workspace completo (5 crates, sin dependencias externas)
python3 -m pytest tests/spec -q  # 360 pruebas, 223 subtests
python3 tests/oracle.py          # corpus: 89 programas, paridad espec == compilado
```

Los binarios quedan en `target/release/`: `tino` y `tino-verify`.

## Estado

- RFC 0000–0008 implementados; suite verde y corpus del oráculo en paridad.
- Tickets abiertos: T-0026–T-0030 (residuales sin tags; ver `ROADMAP.md`).
- Historial Git respaldado en Google Drive (carpeta `tino`, bundles
  `tino-lang-history-<hash>.bundle`); prohibido reescribirlo.
