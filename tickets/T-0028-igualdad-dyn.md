# T-0028 — Igualdad de uniones dinámicas sin forma estática no compila (rc 2)

- Estado: abierto
- Prioridad: media
- Tipo: cobertura
- RFC relacionado: RFC 0002

## Resumen

La igualdad por contenido del compilado despacha por forma estática
(`EqShape`); sin forma conocida rechaza honestamente en compilación:

```tino
main(): none
    print([1, "a"] == [1, "a"])
```
- Compilado: rc 2, `equality of values without a static shape is not
  compiled yet` — Espec: `true`

Igual para la anidada mixta numérica `[1, [2]] == [1.0, [2.0]]` (la plana
numérica `[1, 1.5] == [1.0, 1.5]` sí es MATCH). Cerrar el hueco exige
llevar forma de los valores (tipos de contenedor más ricos en los
operandos o tags de clase por elemento), ya que dos ramas de distinta
clase son indistinguibles en crudo. Ver `ROADMAP.md`, prioridad 2.

## Reproducción

Las dos anteriores.

## Resolución

Pendiente. Brecha de cobertura declarada (rc 2 limpio, nunca salida
falsa).
