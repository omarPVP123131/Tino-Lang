# RFC 0000 — Principios y metodología de trabajo

- **Estado:** aprobado
- **Fecha:** 2026-12-21
- **Decide:** cómo se diseña, aprueba, verifica y registra el lenguaje. No define el lenguaje.

## 1. Decisiones que ya están tomadas

| Tema | Decisión |
|---|---|
| Relación con Tino | Es Tino formalizado: se conservan las ideas (tipos como conjuntos, sangría, `?` `@` `->`, dueño único por bloque) y se corrigen sus defectos poniéndoles reglas matemáticas. |
| Comprobación matemática | Reglas formales en cada RFC más un intérprete de referencia que las ejecuta; las pruebas comparan el compilador contra ese intérprete. |
| Innovación | Contratos en las firmas (precondiciones y postcondiciones) y certificado de compilación (cada binario se puede comprobar contra la semántica). Cada uno tendrá su RFC. |
| Compilador nuevo | Tercer compilador, escrito en Rust, sin dependencias. Los dos existentes solo sirven de referencia. |
| Compatibilidad | Se conserva solo el espíritu: las ideas (tipos como conjuntos, memoria por bloque, notación) se mantienen, pero la sintaxis puede cambiar y los programas viejos se reescriben. |
| Contratos | Si el compilador no puede demostrar una precondición o postcondición, no compila: los contratos nunca se revisan en ejecución. |
| Certificado | Un verificador independiente del compilador valida todo binario antes de que pueda ejecutarse. |
| Garantías de la primera versión | Errores siempre con mensaje, memoria sin fugas, números siempre definidos y concurrencia sin carreras desde el inicio. |
| Nombre | Tino. |
| Primera versión | Herramientas de terminal y cálculo en Linux x86-64: una plataforma bien hecha antes que muchas. |
| Sintaxis | Menos símbolos, más claridad: la sangría se queda y los símbolos difíciles se vuelven palabras o se reducen. La forma exacta se define en su RFC. |
| Palabras reservadas | Solo las que hagan falta: si una palabra hace el código más claro (sobre todo en contratos), se reserva. |
| Idioma | Regla estricta: **todo el código y los mensajes de error en inglés** (compilador y programas Tino). Comentarios del compilador en español (cómo se hizo). Documentación en **paridad**: siempre español e inglés, los dos al día. |
| Concurrencia | La garantía (sin carreras) es de la primera versión; el modelo se diseña en su RFC propio, después del núcleo. |
| Bibliotecas de C | No entran en la primera versión; se estudian en un RFC posterior. || Certificado (mecanismo) | Lanzador verificador: el archivo que se ejecuta valida el certificado con el verificador independiente antes de lanzar; `tino run` e `tino install` siempre verifican. |
| Concurrencia (modelo) | Híbrido desde la primera versión: permisos de dueño para compartir memoria y canales para mensajería. |
| Módulos | Varios archivos con `use "ruta.tino"`; sin gestor de paquetes y sin red. |
| Funciones anónimas | Literales de función sin nombre (misma forma que una definición, sin `fn` ni flechas), para `map`/`sort` desde la v1; se formalizan en el RFC 0003. |
| Números | `Int` con tamaño probado: 1/2/4/8 bytes según el conjunto que demuestre el compilador; `Real` = doble IEEE-754. |
| Mensajes de error | Estilo rustc: qué pasó, en qué línea, qué regla se incumple, cómo arreglarlo y un ejemplo — en inglés. |
| Documentación | El `.tex` se trabaja en paralelo con los RFC, como artículo científico; paridad permanente: cada documento en español y en inglés. |

## 2. Principios

**P1 — Reglas antes que código.** Ningún constructo del lenguaje existe hasta que un RFC lo define con reglas matemáticas: sintaxis, tipado y semántica (qué observable produce cada programa). Sin reglas, no se implementa.

**P2 — Hace exactamente lo que dice.** El código que produce el compilador tiene que comportarse según las reglas del RFC que lo autoriza. Esto no se da por supuesto: se comprueba con la estrategia de la sección 4.

**P3 — Cero dependencias.** Ni el compilador ni la ejecución de los programas usan bibliotecas externas ni llaman a otros programas (solo la biblioteca estándar). Las herramientas de prueba (Python) no forman parte del producto.

**P4 — Un RFC, un commit; nada sin aprobar.** Cada RFC vive en su propio commit. No se escribe código del lenguaje antes de que su RFC esté aprobado. Si la implementación obliga a cambiar el diseño, primero se modifica el RFC.

**P5 — Los compiladores existentes quedan congelados.** Ver anexo A. Sirven como oráculos para comparar mensajes y ejecutables; no se les cambia nada.

**P6 — Innovación obligatoria.** Además de corregir los defectos de Tino, el lenguaje tiene que incluir las dos innovaciones elegidas: contratos en las firmas y certificado de compilación.

**P7 — Español.** Los RFC, los mensajes de error y la documentación están en español (como los compiladores existentes).

**P8 — Inglés estricto en el código y en los errores.** Todo el código va en inglés: palabras del lenguaje, identificadores y biblioteca — tanto el del compilador como los programas en Tino — y también los mensajes de error. En español: los comentarios del compilador, que explican cómo se hizo. La documentación es **bilingüe con paridad**: cada documento existe en español y en inglés, los dos al día. Regla estricta.

## 3. Metodología de trabajo

### 3.1 El repo

```
tino-lang/
  rfc/NNNN-titulo.md    los RFC, uno por archivo
  spec/                 el intérprete de referencia (Python, solo biblioteca estándar)
  src/                  el compilador nuevo (Rust) — solo después de un RFC aprobado
  pruebas/              las pruebas que exigen los criterios de aceptación
  investigacion/       el artículo científico en .tex — español e inglés en paridad
```

### 3.2 Plantilla de cada RFC

```markdown
# RFC NNNN — Título
- Estado: borrador | aprobado | implementado | obsoleto
- Fecha:
## Motivación
## Especificación (las reglas matemáticas)
## Criterios de aceptación (lista verificable)
## Compatibilidad (qué cambia respecto a lo ya aprobado)
## Implementación (commits que lo cierran)
```

### 3.3 Estados y commits

- **Commit 1:** el archivo del RFC, en estado `borrador`.
- **Commit 2:** solo cambia `Estado` a `aprobado`, tras tu visto bueno.
- **Commits de implementación:** el mensaje empieza con `RFC NNNN: ...`.
- **Commit final:** `implementado` cuando todos los criterios pasan.
- **Enmienda:** si hay que cambiar un RFC ya aprobado, se modifica en un commit propio y vuelve a `borrador` hasta que lo apruebes otra vez.

### 3.4 Criterios de aceptación

Cada RFC trae su lista. Si se puede automatizar, es un test que pasa o no pasa; si no, se dice exactamente qué revisar y quién lo revisa. No se pasa un RFC a `implementado` con criterios a medias.

## 4. Estrategia de comprobación (tres niveles)

1. **Reglas en el RFC.** Juicios en notación estándar (`Γ ⊢ e : T`, `⟨e, σ⟩ → ⟨e', σ'⟩`) y teoremas enunciados (por ejemplo: si el programa está bien tipeado, en ejecución solo puede pasar lo que las reglas contemplan).
2. **Intérprete de referencia** en `spec/`. Python con su biblioteca estándar, escrito como traducción literal y sin optimizar de las reglas: es la versión ejecutable del contrato.
3. **Pruebas.**
   - a) **compilador contra intérprete:** mismo programa → misma conducta observable (salida, mensaje de error, código de salida), incluidos programas generados al azar;
   - b) **diferencial** con los compiladores congelados donde el significado coincida;
   - c) **prueba de mutación:** un cambio deliberado en el compilador tiene que hacer fallar las pruebas;
   - d) **contratos y certificados:** cada uno define su comprobación en su propio RFC.

## 5. Orden propuesto de los siguientes RFC

1. **RFC 0001 — Visión:** la idea completa con ejemplos — identidad, sintaxis, tipos, memoria, garantías, contratos, certificado, alcance — y el mapa de los RFC siguientes. Es el mapa; no crea reglas.
2. **RFC 0002 — Valores, tipos y expresiones:** sus reglas matemáticas y criterios.
3. **RFC 0003 — Funciones, control y errores:** sus reglas y criterios.
4. **RFC 0004 — Memoria:** dueño único por bloque, sus reglas y criterios.
5. **RFC 0005 — Contratos en las firmas.**
6. **RFC 0006 — Certificado de compilación.**
7. **RFC 0007 — Concurrencia sin carreras.**
8. **RFC 0008…** biblioteca, bibliotecas de C, plataformas, según prioridad.

El núcleo va en tres RFC (0002 a 0004) para que cada uno se pueda revisar completo. Los números se ajustan si cambia el orden; lo que no cambia: nada se implementa sin su RFC aprobado.

## 6. Criterios de aceptación de este RFC

- [ ] El repo `tino-lang` existe con git y este archivo está en un commit propio.
- [ ] Los md5 de los dos compiladores congelados quedan registrados en el anexo A y no vuelven a cambiar.
- [ ] Tú lo apruebas: el estado pasa a `aprobado` en un commit aparte.
- [ ] Antes de escribir cualquier código del compilador nuevo, existe el RFC 0001 aprobado y, para cada área, su RFC de reglas aprobado.

## 7. Fuera de alcance de este RFC

La sintaxis, la semántica, los contratos y el certificado: todo eso se define en sus propios RFC (0001 en adelante).

## Anexo A — Compiladores congelados

| Compilador | Ruta | md5 |
|---|---|---|
| Go (referencia 1) | `/home/user/tino/tino` | `ea702c6c277023b05d623e0427f50fdb` |
| Rust (referencia 2) | `/home/user/tino-rs/tino` | `45c4f9248715c9b74f784f99c0995991` |
