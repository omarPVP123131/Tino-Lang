# T-0005 — `.len` de un `Text` contaba bytes, no puntos de código

- Estado: cerrado
- Prioridad: alta
- Tipo: bug
- RFC relacionado: RFC 0008 (biblioteca `text(b)`/`save`, `.len`)

## Resumen

En el compilado, `"áéí".len` devolvía 6 (bytes UTF-8) en lugar de 3
(puntos de código), contra la semántica del espec. Con caracteres
multibyte fuera del español el resultado era directamente absurdo
(«😀xy» → 6 en bytes, 3 en puntos de código). Además, la primera
versión del helper de conteo no tenía test de salida y segfaultaba.

## Reproducción

```tino
main(): none
    print("áéí".len)
    print("😀xy".len)
```

- Antes (compilado): `6`, `6` (y segfault en conteo multibyte)
- Esperado (espec): `3`, `3`

## Resolución

Commit `5d46a4c`: helper `r_text_len` en codegen que cuenta puntos de
código UTF-8 (con test de salida en cada vuelta del bucle) para acceso
`.len` sobre `Text`; el `.len` de otros tipos conserva su ruta.

Pruebas: `pruebas/spec/test_regresion_rust.py::TestListasYLen::
test_len_texto_cuenta_puntos_de_codigo`.
