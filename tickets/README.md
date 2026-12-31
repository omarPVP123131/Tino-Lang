# Sistema de tickets — Tino

Fuente de verdad: este directorio en el repo. Cada ticket es un archivo
`T-NNNN.md`. Espejo: la hoja **«Tino — Tickets»** de Google Sheets
(columnas: ID, Título, Estado, Prioridad, Tipo, RFC relacionado,
Actualizado):
<https://docs.google.com/spreadsheets/d/1HZutzZLgCSVrobb-xKHJgY9speWYI1_fr9AcJEz6-20/edit>
(ID `1HZutzZLgCSVrobb-xKHJgY9speWYI1_fr9AcJEz6-20`). Si difieren, manda
el repo: la hoja se actualiza desde aquí.

## Reglas de trabajo de la auditoría

- Todo hallazgo (bug, divergencia espec↔compilador, cobertura,
  documentación) abre ticket con reproducción mínima.
- **Corrección inequívoca** (contradice una promesa vigente: la spec es
  el oráculo, paridad byte a byte, ningún error de usuario es crash ni
  traceback): arreglo directo + prueba de regresión en
  `tests/spec/test_regression*.py`, y el ticket se cierra citando el
  commit.
- **Decisión de diseño o lenguaje** (cambiar un comportamiento histórico
  compartido, elegir entre dos lecturas razonables): no se toca código;
  el ticket queda `abierto` con prioridad y se discute vía RFC (ver
  `../docs/rfc/`).
- Ningún «not compiled yet» silencioso: toda brecha de cobertura es
  ticket, aunque el compilador rechace honestamente con rc 2.

## Estados

- `abierto` — confirmado, sin arreglo en curso.
- `en curso` — arreglo o RFC en marcha.
- `cerrado` — resuelto; la sección Resolución cita commit y pruebas.
- `descartado` — no es defecto; se documenta por qué en el ticket.

## Prioridades

- `alta` — comportamiento incorrecto visible (salida falsa, crash,
  traceback, silenciamiento).
- `media` — brecha de cobertura o divergencia declarada con impacto en
  la promesa del lenguaje.
- `baja` — cosmético de diagnóstico, documentación, ergonomía.

## Formato de un ticket

Encabezado con estado/prioridad/tipo/RFC; Resumen; Reproducción;
Comportamiento actual y esperado; Resolución (si aplica); Enlaces.
