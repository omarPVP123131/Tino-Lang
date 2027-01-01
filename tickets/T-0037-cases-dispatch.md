# T-0037 — `cases` en posicion de sentencia caia en cascada entre brazos (salida falsa, rc 0)

- Estado: cerrado
- Prioridad: alta
- Tipo: bug (salida falsa, rc 0; crash SIGSEGV en patrones de texto)
- RFC relacionado: espec §cases (`check_cases`, `_eq` en la raiz)

## Resumen

```tino
f(x: Int): Text
    cases x
        1
            "uno"
        other
            "otro"
main(): none
    print(f(9))
```

- Espec: `"otro"`.
- Compilado (antes): `"uno"` — el cuerpo del brazo coincidido
  caia en cascada sobre los demas brazos.

La emision de `Kind::Cases` solo saltaba al final (`jmp l_end`)
tras los cuerpos cuando `want_value` era cierto; en posicion
de sentencia (lambda sin valor, cola de funcion sin retorno
explicito) no habia salto y cada brazo ejecutaba hasta el
ultimo. La auditoria audit13 lo encontro comparando tuplas
completas (atomos, enteros y booleanos).

## Resolución

Cerrado en varias capas, siempre con paridad de tupla
(rc/stdout/stderr) contra el espec:

1. **Salto incondicional** tras el brazo `other`, el stub sin
   `other` y cada cuerpo de brazo (el empuje del valor sigue
   condicionado a `want_value`), como ya hacia `If`.
2. **Patrones completos**: el checker acepta todo literal
   (como el espec); codegen emite `Text`/`Bytes` (via
   `emit_eq_shape`, con despacho por clase para scrutinees de
   union), `-int` y `Float` (comparacion numerica).
3. **Guarda runtime del patron**: el espec marca `guard` con
   el tipo del scrutinee cuando `subset3` es `"unknown"` (el
   checker Rust ya lo hacia) y `eval_node` falla si el valor
   literal no cabe (`value X does not fit TY (line N)`, rc 1).
   Como el patron es literal, la cabida es decidible en
   compilacion: espejo estatico de `fit_in` (rangos con
   flotante entero en rango, `where` con evaluacion constante
   acotada del predicado, atomos por id en rangos de un punto)
   + `emit_dyn_fail` en el punto del brazo (con `q_real_f`: el
   `q_real` discriminante imprimia `0` para `0.0`). Ejemplos:
   patron `1.5` sobre `Int`, patron entero sobre `[Int]`,
   patron `0` sobre `x: Int where x > 0`.
4. **Comparacion numerica por formas**: patron entero contra
   scrutinee `Real` exacto compara en dominio flotante
   (`9007199254740993` casa con `9007199254740992.0`, como el
   `==` del espec); contra uniones numericas se prueban ambos
   dominios (entero y flotante).
5. **Compuertas honestas rc 2** donde el payload plano no
   discrimina la forma y podria dar salida falsa o crash:
   scrutinee `Int | Bool` / `Bool | Real` con patrones
   numericos o booleanos, scrutinee sin forma estatica (`Any`,
   `Dyn`, `Real | none`, ...; antes patron de texto sobre
   `Any` con un entero segfaultaba), scrutinee de variantes
   (`Int | Color`) contra patrones numericos (los ids de
   atomo viajan como enteros 0..n). Mismo criterio que `==` e
   imprimir uniones sin tag.
6. **Ayudas del checker**: las lineas `= help:` de los dos
   errores de patron (`use a variant name, a number,
   true/false, or text` y `use a variant name such as 'Red'`).

Ademas entro el atajo de igualdad de la misma variable
agregada (`xs == xs`, identidad de objetos del espec) en
`emit_eq_values`, que vuelve paridad el caso antes honesto de
T-0028 `xs = [1, "a", [2]]; xs == xs`; variables distintas
`Dyn` siguen rc 2 (residual de T-0028).

Regresiones: `TestCasesDispatchT0037` (19 paridad rc 0,
11 guardas rc 1, 2 rechazos rc 2 con stderr identico,
8 honestos rc 2) y casos de misma variable en
`TestDynamicEqualityT0028`. Suite: 400 tests, 667 subtests;
oracle 89/89. Barrido audit13 (187 programas): solo quedan
los dos diffs NaN preexistentes documentados (igualdad por
bits de literales NaN distintos).
