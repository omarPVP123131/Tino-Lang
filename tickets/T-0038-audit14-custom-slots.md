# T-0038 — `cases` dentro de `each` pisa el cursor (SIGSEGV) y clausuras con autocaptura / mutacion de captura (SIGSEGV y salida falsa)

- Estado: cerrado
- Prioridad: alta
- Tipo: bug (crash SIGSEGV; salida falsa rc 0 en mutacion de captura)
- RFC relacionado: espec §cases, RFC 0003 §5 (captura por copia), §4 (`change`), `check_cases`, `_fill_caps` de autocaptura

La auditoria audit14 (64 programas, tuplas completas) dejo
58 paridad, 0 honestos y 6 diffs. Este ticket cierra los 6:
los 4 de comportamiento (abajo) y los 2 de diagnostico (error
extra de `Any` tras error de `spawn`; longitud del subrayado
en el error de fnlit sin salto de linea).

## 1. `cases` dentro de `each` pisa el cursor del bucle

```tino
main(): none
    each v in [1, 2, 3]
        cases v
            2
                skip
            other
                print(v)
```

- Espec: `1`, `3` (rc 0).
- Compilado (antes): `1`, luego SIGSEGV. El cursor del
  iterador `each` vive en `lp1` (slot del marco -96) y la
  emision de `cases` guarda el scrutinee tambien en `lp1`;
  dentro del bucle, el scrutinee pisa el cursor a mitad de
  iteracion (y `skip` salta por encima de la restauracion del
  epilogo, nuevo cursor leido como puntero basura).

**Arreglo**: slot dedicado para el scrutinee de `cases`
(`-128`, hueco libre del layout; los locales empiezan en
-136). Stack push/pop no sirve como sustituto: `stop` salta
por encima del epilogo de restauracion. Hay que revisar los
otros usos de `lp1` en la misma region (~7579/7588/7697)
antes de cambiar: cualquier uso que comparta el scrutinee
debe migrar o justificar por que no coexiste con el cursor
de `each`.

## 2. Clausuras con autocaptura o mutacion de captura

### 2a. Autocaptura: `f = (n)... f(n-1)...` segfaulta

```tino
main(): none
    f = (n: Int): Int
        if n <= 1
            return 1
        return n * f(n - 1)
    print(f(5))
```

- Espec: `120` (rc 0). El espec evalua el init, guarda en el
  entorno y corre `_fill_caps`: las capturas ausentes se
  rellenan desde el entorno posterior al guardado, asi el
  cierre se ve a si mismo.
- Compilado (antes): SIGSEGV. El binder de `codegen` busca
  `f` antes de ligarlo (la declaracion aun no existe en
  scope) -> captura `None` -> src `(0,0)` -> carga de
  `[rbp+0]` garbage al crear el cierre.

Arreglo: espejar `_fill_caps` — ligar la variable antes de
capturar (cuando el init es un fnlit) y, tras guardar el
valor, parchear la captura de autocaptura con el puntero del
propio objeto creado. La captura debe ser **inmutable por
copia** pero el objeto clausura es inmutable tras la creacion
(§0003-4), asi que parchear el puntero en el momento de la
creacion preserva la semantica sin introducir aliases.

### 2b. Mutacion de captura: el espec restaura el snapshot por llamada

```tino
main(): none
    x = 10
    g = (): Int
        x = x + 1
        return x
    print(g())   # espec 11? (ver nota); rust persiste la mutacion entre llamadas
    print(g())
    print(g())
```

Nota: el probe real (`cap_mutacion_exterior`) imprime
`1, 0, 1` en el espec y `1, 0, 2` en Rust: la mutacion de la
captura **no** persiste entre llamadas en el espec
(`scope = dict(fd.caps)` por llamada; las escrituras de
capturas no tienen writeback, ni siquiera con `change`
porque las capturas no son parametros).

Modelo del espec (verificado en `reference/tino_spec.py`):

- `eval_node fnlit`: `caps = {name: cpy(env[name])}` —
  snapshot por copia en la creacion.
- `call_function` (Closure): `scope = dict(fd.caps)` —
  copia por llamada; las mutaciones dentro del cuerpo mutan
  la copia de la llamada, no el snapshot del cierre.
- `vardecl`/`assign`: tras guardar, `_fill_caps(v, env)`
  rellena las capturas ausentes (autocaptura recursiva).
- `change` aplica solo a parametros; las capturas no tienen
  writeback alguno.

En Rust, las capturas viven en el objeto heap del cierre y
las escrituras del cuerpo escriben sobre el objeto
compartido: mutacion persistente entre llamadas (salida
falsa). Arreglo: copiar las capturas del objeto al entrar
en la llamada (snapshot por llamada) o escribir a celdas
locales desde el principio. Hay que medir el coste/impacto
antes de elegir; preferencia por snapshot-por-llamada en el
prologo del cuerpo si no obliga a tocar la representacion.

Nota adicional: `clausura_contador` de audit14 salio PARITY
vacia (ambos rc 2 por forma invalida del probe) y NO prueba
nada sobre este punto; el probe valido es
`cap_mutacion_exterior`.

## Criterio de asignacion (nota)

- Todo fix con paridad de tupla completa (rc/stdout/stderr)
  contra el espec; nunca rc 0 falso; nunca crash.
- Nunca rc 2 honesto sobre salida correcta posible cuando el
  arreglo es local.
- Tests de regresion junto a cada fix (clase nueva en
  `tests/spec/test_regression_rust.py`).
- Suite completa verde + oracle antes de cerrar.

## Resolución

Cerrado con paridad de tupla completa (rc/stdout/stderr)
contra el espec en los 6 diffs, mas probes de estres
(audit15/audit16): 85/85 paridad en audit14+15+16; audit13
sin cambios (159 paridad, 26 honestos, 2 diffs NaN
preexistentes). Suite: 403 tests, 686 subtests; oracle 89/89.

1. **Slot `lp3` (-128)** para el scrutinee de `cases` (hueco
   libre del layout; los locales empiezan en -136). Los tres
   usos en la emision de `Cases` migraron de `lp1`; `lp1/lp2`
   quedan solo como cursor/fin de `each`.
2a. **Autocaptura**: el binder liga el nombre antes que el
   init cuando la asignacion declara con fnlit directo
   (espejo del pre-registro del checker del espec; la forma
   tipada `f: T = ...` sigue rc 2 `unknown name` en ambos).
   La captura se marca fuente `(2, slot)`: al crear el cierre
   vale 0 y el `Assign` la parchea con el puntero del propio
   objeto tras guardar (`_fill_caps`). Si la variable ya
   existia, la captura sigue siendo el valor anterior (probe
   `self_reassign`: `3006`). Fuentes `(0, 0)` sin enlace ya
   no cargan `[rbp+0]`: error honesto rc 2.
2b. **Snapshot por llamada**: al entrar en el cuerpo de un
   fnlit con capturas se copia superficialmente el objeto
   cierre (codigo + capturas + tags) y el marco usa la copia:
   reasignar una captura muta solo la copia de esa llamada
   (como `dict(fd.caps)`), mientras la mutacion por camino de
   un agregado capturado persiste entre llamadas (objeto
   compartido, como en el espec: probe `11, 21, 1`).
   Coste: una asignacion heap y 2n+1 copias por llamada a
   clausura con capturas; sin capturas no cambia nada.
3. **Diagnosticos**: (a) los errores "expected end of line /
   indented block" del parser subrayan 1 caracter como el
   espec (`err_here1` en los 14 sitios con largo fijo);
   (b) la compuerta de imprimir `Any` ya no aparece en
   cascada junto a errores genuinos del checker (post-filtro
   en `run_items`: sola sigue siendo el rc 2 honesto; con
   errores genuinos presentes se retira, como el espec que
   no conoce la compuerta).

Regresiones: `TestAudit14T0038` (15 programas en paridad rc 0,
4 rechazos rc 2 con stderr identico al espec y 1 honesto de
compuerta `Any`); 19 subtests.
