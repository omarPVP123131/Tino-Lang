# T-0039 — La salida del compilador no es determinista en programas con varios structs

- Estado: abierto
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
