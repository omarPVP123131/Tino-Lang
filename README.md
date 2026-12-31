# Tino

**Tino** es un lenguaje de programación con un único dueño por bloque
de memoria, contratos demostrables y un certificado de compilación que
puede verificarse de forma independiente. El repositorio contiene la
especificación (RFC), el intérprete de referencia, el compilador a
x86-64 y el verificador del certificado.

Idea central: si el programa compila, sus contratos se cumplen — y el
certificado permite comprobarlo sin confiar en el compilador.

## Ejemplo

```tino
withdraw(change balance: Int, amount: Int): Int
    requires amount > 0
    requires amount <= balance
    ensures result == balance
    ensures result < old(balance)
    ensures result >= 0
    balance = balance - amount
    return balance

main(): none
    b = 100
    r = withdraw(change b, 30)
    print(r, b)
```

Al compilar, el compilador demuestra los `requires`/`ensures` o emite
un certificado (`.tinocert`) que `tino-verify` comprueba por su cuenta.

## Pilares del lenguaje

- **Propiedad única** (RFC 0001–0002): cada bloque tiene un solo dueño;
  mover, copiar y prestar (`change`) son operaciones explícitas del
  tipo del valor, no del recolector de basura.
- **Tipos y valores**: `Int`, `Bool`, `Text`, `Bytes`, `Real`, listas,
  mapas, structs, uniones y `T or none`. La forma de un `Real` (entera
  o flotante) es parte del valor: `9007199254740993` como `Real` se
  imprime como entero y `0.0` como flotante, sin depender del rango
  de bits (RFC 0002 §10, fase 1 en curso).
- **Contratos** (RFC 0005–0006): `requires` / `ensures` / `old` /
  `result`, demostrados en tiempo de compilación o dentro del
  certificado verificable.
- **Concurrencia sin carreras** (RFC 0007): `spawn` / `channel` /
  `send` / `recv` bajo las mismas reglas de propiedad.
- **Biblioteca** (RFC 0008): módulos con `use`, interfaz estable entre
  archivos.
- **Real exacto**: representación decimal exacta estilo Python
  (formateador verificado en 24 489 casos, 0 errores).
- **Sin runtime ni enlazador**: el compilador genera ELF x86-64
  estáticos directamente; el workspace no tiene dependencias externas.

## Compilar y probar

```sh
cargo build --release            # workspace completo (5 crates)
python3 -m pytest tests/spec -q  # 361 pruebas, 235 subtests
python3 tests/oracle.py          # corpus: 89 programas, paridad espec == compilado
```

Los binarios quedan en `target/release/`: `tino` y `tino-verify`.
La suite compara, por tupla completa (stdout, stderr, código de
salida y certificado), el intérprete de referencia contra el código
compilado: ninguna salida puede ser falsa sin que una prueba lo note.

## Uso del compilador

```
tino <file.tino> [-o output]              # compilar (con certificado)
tino run <file.tino> [args...]            # compilar y ejecutar
tino verify <certificate> <source> [target]  # verificar un certificado
tino install <file.tino> -o <output>      # instalar el binario
```

## Arquitectura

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
| `docs/rfc/` | RFC 0000–0008: principios, tipos, contratos, certificado, concurrencia, biblioteca |
| `docs/audit/` | Auditorías fechadas |
| `tickets/` | Tickets T-NNNN (fuente de verdad; espejo en Google Sheets) |
| `research/` | Tesis en español e inglés (`.tex`) |
| `ROADMAP.md` | Plan vivo por prioridades |

## Estado del proyecto

- RFC 0000–0008 implementados; suite verde y corpus del oráculo en paridad.
- **En curso**: fase 1 de RFC 0002 §10 (tags de forma por tipo para
  `Real`). Cerradas las tajadas de locales y de parámetros/retornos;
  siguen contenedores, igualdad sobre `Dyn` y el escalar `T or none`
  almacenado. Al cerrar la fase se cierra T-0026.
- Tickets abiertos: T-0026–T-0030 (ver `tickets/` y `ROADMAP.md`).
- Autor y committer de todo el historial:
  `omarPVP123131 <119919033+omarPVP123131@users.noreply.github.com>`.
- Historial Git respaldado en Google Drive (carpeta `tino`, bundles
  `tino-lang-history-<hash>.bundle`, uno por hito).

## Convenciones

Permanentes: identificadores y rutas en inglés; comentarios y
documentación en español; arquitectura por crates; cada cambio grande
entra commiteado con la suite verde y paridad contra la espec.
Detalle completo en [`docs/conventions.md`](docs/conventions.md).
