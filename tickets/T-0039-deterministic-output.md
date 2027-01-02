# T-0039 — La salida del compilador no es determinista en programas con varios structs

- Estado: cerrado (ver Avance)
- Prioridad: baja
- Tipo: bug
- RFC relacionado: RFC 0009 (puerta de paridad por plataforma)

## Resumen

Compilar el mismo programa dos veces puede producir binarios
distintos (mismo tamaño, contenido reordenado). La paridad por
tupla (rc, stdout, stderr) no se afecta — todas las variantes
corren igual — pero la reproducibilidad byte a byte no se
cumple, y el paso de preparación de plataformas del RFC 0009
exige salida idéntica entre corridas para comparar backends.

## Reproducción

    $ tino tests/oracle/structs.tino -o a ; sha256sum a
    17e52f2f… (varía entre corridas; 3 variantes en 6 corridas)
    $ tino tests/oracle/structs.tino -o b ; sha256sum b
    e6fff08d…

Los binarios miden lo mismo (20086 bytes) y difieren en ~178
bytes: bloques de impresoras de structs emitidos en orden
distinto. Sospecha: iteración de un `HashMap` (sin orden) al
registrar o emitir impresoras por constructor; el orden de
inserción debería gobernar, como ya hace `ctor_id`.

## Aceptación

Mismo programa compilado N veces → un solo SHA-256, siempre.
Regresión: compilar `structs.tino` (y un caso con varios
structs anidados) varias veces en la suite y comparar hashes.

## Avance

Causa: la emisión de impresoras de structs iteraba
`aliases.keys()` (un `HashMap` con orden aleatorio por
proceso); el orden de `st_list` — y con él el despacho
`p_st_any`, los cuerpos `p_st_<nombre>` y los `ctor_id` de
structs no construidos — variaba entre corridas. Arreglo:
claves ordenadas antes de iterar (mismo patrón que ya usaba
`canonical_struct_name`). Verificado: `structs.tino` 10/10
con el mismo SHA-256 y los 47 programas compilables del
corpus estables en 3 corridas cada uno. Regresión:
`TestDeterministicOutputT0039` (5 compilaciones, un hash).
