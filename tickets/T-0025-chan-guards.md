# T-0025 — El elemento de un `Chan` no se impone si la cola no está vacía

- Estado: cerrado
- Prioridad: media
- Tipo: paridad / cobertura de guardas
- RFC relacionado: RFC 0007 §2 (canales)

## Resumen

Reetiquetar un canal es legal en el espec mientras la cola quepa en
el nuevo elemento (la guarda comprueba los valores encolados):

```tino
main(): none
    c: Chan(Text) = channel(2)
    send(c, "a")
    d: Chan(Int) = c
    print(recv(d))
```

- Espec: rc 1, `value <channel> does not fit Chan(Int) (line 4)`.
- Compilado: ejecuta y `recv` imprime el puntero del `Text` como
  entero (basura en pantalla, rc 0).

Con la cola vacía ambas aceptan el reetiquetado (es lo que hace el
`channel()` constructor, `Chan(Any)`), y eso no cambia. La guarda
del compilado da `Chan` por válido por construcción sin mirar la
cola, igual que pasaba con Shared/Permit (T-0014, cerrado).

## Resolución

Cerrado en `c1a5b63` con la receta de T-0014 sobre la cola
encolada: si el elemento origen está contenido en el destino pasa;
si son disjuntos en ambos sentidos solo pasa con la cola vacía; en
el resto se recorre cada valor encolado (índice en `[rsp]`, canal en
`[rsp+8]`, índice circular `(head+i) % alloc`) probándolo contra el
elemento destino, sin tocar `rbp`. El reetiquetado con la cola
vacía sigue legal en ambos, como antes.

Pruebas: `test_regression_rust.py::TestGuardasChan` (ocho casos,
rc/stdout/stderr idénticos al espec).
