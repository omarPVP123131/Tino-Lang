# T-0015 — Un struct anidado impreso vía variable salía como puntero

- Estado: cerrado
- Prioridad: alta
- Tipo: bug
- RFC relacionado: — (paridad espec↔compilado)

## Resumen

```tino
Q = (v: Int)
P = (q: Q, nombre: Text)
main(): none
    p: P = P(q: Q(v: 9), nombre: "n")
    print(p)
```

- Antes (compilado): un entero crudo (la dirección del struct).
- Esperado (espec): `P(q: Q(v: 9), nombre: "n")`.

Directo imprimía bien; vía variable no. Causas encadenadas:
`widen` desplegaba el alias a la estructura cruda (perdiendo el
nombre y anidando estructuras crudas en los campos), el constructor
devolvía la estructura desplegada, y `printer_for` buscaba el nombre
por igualdad exacta recorriendo un `HashMap` — de ahí también que
dos structs gemelos `P`/`O=(x: Int, y: Int)` imprimieran ambos con
uno de los dos nombres al azar, y que un campo `q: R` (con `R = Q`)
imprimiera la etiqueta `R` en vez de `Q`.

## Resolución

Commit `f0ebb0f`: el tipo del constructor es su nombre (`Ty::Name`),
`widen` conserva el nombre de los alias de struct, y el impresor elige
el nombre canónico del constructor (`R = Q` imprime `Q`; los gemelos
conservan el suyo) con una clave estructural determinista (ordenada,
sin depender del `HashMap`) para las estructuras crudas residuales.

Pruebas: `test_regression_rust.py::TestStructAnidado`.
