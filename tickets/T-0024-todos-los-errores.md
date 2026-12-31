# T-0024 — «Todos los errores de una corrida» no se cumple en ninguna implementación

- Estado: cerrado
- Prioridad: media
- Tipo: paridad de diagnósticos / decisión
- RFC relacionado: RFC 0002 §8 y criterio «programa con 3 errores → 3 mensajes»

## Resumen

```tino
main(): none
    print(uno)
    print(dos)
    x: Int = "a"
    print(x)
```

- Esperado (RFC 0002 §8): los tres errores de la corrida.
- Espec: solo `unknown name 'uno'`.
- Compilado: solo `unknown name 'uno'`.

Ambas implementaciones cortan en el primer error de sentencia
aunque el RFC promete colectarlos y el criterio de aceptación de
«3 errores → 3 mensajes» quedó sin test. Algunos errores internos
ya se colectan (duplicados de campo, etc.), pero el camino principal
propaga `Err` y se detiene.

## Resolución

Cerrado en `2a118c5`: recuperación por sentencia en ambos chequeadores;
la reproducción del ticket produce los tres errores con stderr idéntico
en espec y compilado (verificado en la auditoría 2026-12-21).
Pruebas: `test_todos_los_errores` / `test_tres_mensajes_exactos`.
