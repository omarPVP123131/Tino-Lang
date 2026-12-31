# T-0014 — Las guardas Shared/Permit no validaban el elemento: basura o segfault

- Estado: cerrado
- Prioridad: alta
- Tipo: bug
- RFC relacionado: RFC 0007 §3 (Shared/Permit)

## Resumen

Reetiquetar un handle con otro elemento pasaba en el compilado y el
valor guardado se interpretaba con el tipo equivocado:

```tino
main(): none
    s: Shared(Text) = shared("a")
    t: Shared(Int) = s
    print(get(t))
```

- Antes (compilado): rc 0 imprimiendo basura (`4204212`), o segfault
  en el sentido Int→Text.
- Espec: rc 1, `value <shared> does not fit Shared(Int) (line 3)`.

La causa: `subset3` vuelve `Unknown` (la inclusión invariante es
`No` pero los tipos no son disjuntos), así que el chequeador anotaba
una guarda, y `emit_fits` daba Shared/Permit por válidos «por
construcción», sin mirar el valor del bloque.

## Resolución

Commit `f0ebb0f`: `emit_guard` especializa las guardas de handle —
si el elemento origen está contenido en el destino pasa; si son
disjuntos en ambos sentidos no pasa; en el resto desreferencia
`cap → bloque → valor` y prueba el valor contra el elemento destino
(rangos y predicados incluidos). El mensaje usa el `fmt` del espec
(`<shared>`), también para `Permit`. Cubre declaración, asignación,
argumento, retorno y `permit(...)`.

Pruebas: `test_regression_rust.py::TestSharedGuardas` (diez casos con
paridad completa de rc/stdout/stderr).
