# T-0019 — CLI del compilado: flags como rutas y artefactos huérfanos

- Estado: cerrado
- Prioridad: baja
- Tipo: ergonomía CLI
- RFC relacionado: —

## Resumen

Tres detalles de la herramienta, no del lenguaje:

1. `tino --version`, `tino -V` y `tino run --help` se trataban como
   rutas de archivo (`error: cannot read … (os error 2)`), y
   `tino verify/install --help` caían en uso incorrecto.
2. Con la salida en un directorio ausente, el error nombraba al
   `.tinocert` (se escribía antes que el ejecutable que el usuario
   había nombrado con `-o`).
3. Si el certificado no podía escribirse, quedaba un ejecutable
   huérfano sin certificado; y al revés, un certificado sin
   ejecutable cuando fallaba la segunda escritura.

En `tino-verify`, un primer argumento con guión (`--nope`) se
trataba como ruta del certificado.

## Resolución

Commit `f0ebb0f`: un primer argumento que empieza con `-` y no es
ayuda es uso incorrecto (rc 2, usage por stderr) en `tino` y en
`tino-verify`; `--help`/`-h`/`help` tras `run`/`verify`/`install`
imprimen el uso por stdout con rc 0. La compilación escribe primero
el ejecutable nombrado y, si el certificado falla, lo retira.

Pruebas: `test_regression_rust.py::TestCliEscritura`.
