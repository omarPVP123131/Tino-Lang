# T-0025 — El elemento de un `Chan` no se impone si la cola no está vacía

- Estado: abierto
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

Pendiente. Misma receta que T-0014 sobre la cola encolada: si el
elemento origen está contenido en el destino, pasa; si son
disjuntos y hay valores encolados, no pasa; en el resto, recorrer
la cola probando cada valor. El recorrido debe hacerse sin pisar el
registro de frame (rbp) del código de usuario.
