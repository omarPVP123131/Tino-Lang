# T-0024 — «Todos los errores de una corrida» no se cumple en ninguna implementación

- Estado: abierto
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

Pendiente. Es trabajo de arquitectura en ambos chequeadores
(recuperación tras error por sentencia, con entornos deteriorados
pero seguros) o una decisión de bajar la promesa del RFC 0002 a «el
primer error por función/bloque». Sin esa decisión, no tocar código.
