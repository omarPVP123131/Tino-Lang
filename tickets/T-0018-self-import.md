# T-0018 — Autoimportarse duplicaba el módulo principal en el espec

- Estado: cerrado
- Prioridad: media
- Tipo: bug
- RFC relacionado: RFC 0008 §1 (deduplicación por ruta canónica)

## Resumen

```tino
use "main.tino"
main(): none
    print(1)
```

- Antes (espec): rc 2, `only declarations may be imported` (el
  principal se cargaba otra vez como «módulo» y su `main` era ilegal).
- Antes (compilado): rc 0 imprimiendo `1`.

El cargador del espec sembraba la clave del principal como
`("__main__", display)`, distinta de la clave canónica que devuelve
el fetch, así que la deduplicación nunca lo reconocía. La misma
semilla existía en `tino_verifier.py`. Además, ambos verificadores
rechazaban un certificado v1 legítimo de un programa cuyo único
`use` se deduplica al principal.

## Resolución

Commit `f0ebb0f`: la clave inicial del principal es la canónica del
cargador (en el espec y en su verificador); los verificadores aceptan
v1 cuando la expansión no aporta módulos reales. Mismo comportamiento
en los tres cargadores.

Pruebas: `test_regression.py::TestCliEspec::test_autoimportacion_deduplica`
(src del principal = su propio módulo; certificado `TINO-CERT-1`).
