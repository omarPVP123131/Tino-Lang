# T-0016 — La CLI del espec explotaba con traceback ante rutas imposibles

- Estado: cerrado
- Prioridad: alta
- Tipo: bug
- RFC relacionado: — (errores de usuario nunca son traceback)

## Resumen

`tino_spec.py -h`, `-`, un directorio o una ruta ausente terminaban
en traceback de Python (`open(path, "rb")` sin guarda, rc 1 con
toda la pila). También `--help`/`--version` caían en uso incorrecto
(rc 2 por stderr) y un certificado imposible de escribir explotaba
tras ejecutar el programa.

## Resolución

Commit `f0ebb0f`: `--help`/`-h`/`help` imprimen el uso por stdout
con rc 0 (como el compilado, T-0010); cualquier otro flag es uso
incorrecto rc 2; la lectura del fuente y la escritura del
certificado reportan `error: cannot read/write …` con rc 2, sin
traceback.

Pruebas: `test_regression.py::TestCliEspec`.
