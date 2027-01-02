# T-0040 — El lookahead de constructores del espec no exigía `(`

- Estado: cerrado (ver Avance)
- Prioridad: baja
- Tipo: bug
- RFC relacionado: —

## Resumen

La detección de constructor en `parse_primary` del intérprete
buscaba `operador + id + ':'` sin comprobar que el operador
fuera `(`. Toda secuencia `ident op ident:` se mal-parseaba
como constructor: `if x == none:` daba «expected an
expression» en vez del error real («expected end of line
after 'if'»), y un literal de mapa con clave comparada
(`[a == b: 10]`) fallaba con «expected ')'» mientras el
compilador lo aceptaba.

## Avance

La condición exige ahora `peek() == "("` (como ya hacía el
parser Rust). Verificado en paridad: `if x == none:` y
`if x == true:` rechazan igual en ambos lados, y
`[a == b: 10, true: 20]` corre igual. Regresión:
`TestSpecCtorLookahead`.
