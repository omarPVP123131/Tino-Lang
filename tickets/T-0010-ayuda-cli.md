# T-0010 — El compilador no tenía `--help`

- Estado: cerrado
- Prioridad: baja
- Tipo: ergonomía CLI
- RFC relacionado: —

## Resumen

`tino --help`, `tino -h` y `tino help` caían en la ruta de «uso
incorrecto» (rc 2, usage por stderr), como cualquier typo. Un dev que
prueba la herramienta por primera vez con el gesto universal
`--help` recibía un error.

## Reproducción

```
$ tino --help
usage: tino …        (rc 2, por stderr)
```

## Resolución

Commit `5d46a4c`: `--help`/`-h`/`help` imprimen el usage por stdout con
rc 0. Sin argumentos sigue siendo rc 2 por stderr (uso incorrecto, no
una petición de ayuda).

Pruebas: `pruebas/spec/test_regresion_rust.py::TestAyuda`.
