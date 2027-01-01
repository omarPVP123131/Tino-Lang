# T-0032 — Pasar un canal inferido a un parámetro `Chan(T)` con la cola incompatible segfaulta

- Estado: abierto
- Prioridad: alta
- Tipo: bug (crash) / paridad
- RFC relacionado: RFC 0007 §2 (canales), T-0025

## Resumen

```tino
emisor(c: Chan(Text)): none
    print(recv(c))
main(): none
    x = channel(1)
    send(x, 5)
    emisor(x)
```

- Espec: imprime `5`, rc 0 (el espec es dinámico: el parámetro
  no re-etiqueta el valor; `recv` devuelve el entero real).
- Compilado: **segfault** (rc 139): `recv(c)` tipado `Text`
  interpreta el payload `5` como puntero.

La guarda de ajuste del argumento (T-0025: la cola se inspecciona
contra el elemento destino al re-etiquetar) no dispara cuando el
origen es `Chan(Any)` inferido: la llamada pasa y el callee opera
con el tipo declarado sobre payloads de otra clase.

Nota: con la cola vacía el espec acepta el re-etiquetado en
declaraciones (T-0025) y en argumentos no inspecciona la cola en
ningún caso. La paridad exacta exigiría tipado dinámico del
`recv`, fuera del modelo estático: el objetivo honesto es que la
guarda de ajuste del argumento inspeccione la cola también con
origen `Any` y falle rc 1 (`value <channel> does not fit
Chan(Text)`) antes de que el callee toque el payload, nunca un
crash. Queda divergencia honesta donde el espec imprime el valor
real (rc 0).

## Resolución esperada

Que `emit_fits_h` (rama `Chan`) inspeccione la cola encolada
contra el elemento destino tambien cuando el tipo origen es
`Any` (sin forma estatica), en los sitios de ajuste por
declaracion y por argumento de llamada/spawn. Regresión: el caso
de arriba con rc 1 y mensaje de ajuste, sin crash; y el caso sano
(cola compatible) en paridad.
