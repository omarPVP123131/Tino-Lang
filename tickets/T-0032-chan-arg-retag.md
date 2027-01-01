# T-0032 — Pasar un canal inferido a un parámetro `Chan(T)` con la cola incompatible segfaulta

- Estado: cerrado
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

## Resolución

Cerrado. Causa raíz triple: (1) `includes(Chan(Any), Chan(T))`
es `Yes` incondicional, asi que el checker no ponia guarda en
declaraciones, argumentos, envios, `set`, retornos ni asignaciones
con ese origen; (2) el fast-path de `emit_guard` aceptaba ese
`Yes` sin caminar; (3) la caminata misma llamaba a `emit_fits_h`
con pista `Any`, que discrimina por construccion ("pertenece"
siempre) y dejaba pasar escalares contra destinos puntero, que
luego reventaban al leer el heap por el payload.

Correcciones: `chan_any_needs_guard` en el checker pone la
guarda tambien en el caso `Yes` ciego (origen `Chan(Any)` hacia
cualquier `Chan(_)`) en los siete sitios que la emiten por
`Unknown`; el fast-path de `emit_guard` ya no basta con el
`Yes` cuando el elemento origen es `Any`; y la caminata de la
cola, para ese caso, corta por clase de puntero antes de entrar
a `emit_fits_h` (un no-puntero nunca pertenece a un destino
puntero; el tag de forma del valor se aparta en la pila porque
el chequeo usa rcx de scratch) y fuerza la discriminacion por
clase con una pista mezclada `Int|Text`.

Resultado: retag con la cola incompatible = rc 1 con
`value <channel> does not fit Chan(T)` y stdout vacio (nunca
crash); retag con la cola compatible o vacia = paridad rc 0.
El espec imprime el valor real en los incompatibles (es
dinamico): queda como divergencia honesta documentada.
Regresiones en `TestChannelInference`: tres casos PARITY
(`canal_decl_compatible`, `canal_decl_vacio`, `canal_arg_vacio`)
y `test_chan_any_retag_fit_runtime` (declaracion, argumento
con escape, retorno, lista y float).
