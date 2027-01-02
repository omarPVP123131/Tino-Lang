# RFC 0009 — Dirección: FFI, plataformas y biblioteca mayor

- **Estado:** aprobado como dirección (2027-01-02); implementación por frentes.
- **Fecha:** 2027-01-01 (borrador); aprobado 2027-01-02
- **Decide:** la dirección de los tres frentes que el 0008 dejó fuera de alcance expresamente —FFI con C y bibliotecas compartidas, plataformas distintas de Linux x86-64, y biblioteca mayor con red— fijando las restricciones que cada uno debe cumplir para no romper las propiedades ya cerradas (el certificado liga todo lo ejecutado, 0006; un dueño por bloque, 0004; paridad espec/compilador por tupla completa, regla de mantenimiento del ROADMAP). Este RFC **no implementa nada**: deja las decisiones de diseño tomadas y los criterios de aceptación para cuando cada frente se ataque, en el orden propuesto. Recoge el paso 8 diferido del 0000 («biblioteca, bibliotecas de C, plataformas») y la línea del 0008 §Fuera de alcance («las palabras de biblioteca son el mecanismo, no un puente a C»: este RFC construye ese puente por separado, sin mezclarlo con la biblioteca).

Decisiones (aprobadas con el borrador, 2027-01-02):

1. **El FFI es una declaración visible, nunca implícita.** Toda biblioteca nativa entra por una declaración en fuente Tino, con su firma escrita en el propio lenguaje y la ruta de la biblioteca compartida. Sin declaraciones no hay FFI: un programa sin FFI conserva intactas todas las garantías actuales (memoria segura, certificado completo). Con FFI, el certificado liga el hash de cada biblioteca cargada: el 0006 no admite ejecución fuera de la ligadura.
2. **La frontera cruza copias, no alias.** En v1 solo viajan valores copiables por valor (escalares, `Text`/`Bytes` como buffer de solo lectura durante la llamada, y resultados recién construidos al volver). Ningun bloque Tino se entrega a código ajeno ni sobrevive a la llamada: la propiedad de un dueño (0004) no se negocia con el exterior. Los punteros opacos de C son un tipo ajeno sin operaciones del lenguaje.
3. **Una plataforma bien hecha antes que muchas (0000/0008), pero el backend se prepara.** El compilador sigue siendo Linux x86-64; la preparación consiste en aislar lo dependiente de plataforma (syscalls, arranque, convenios) tras una frontera interna única, sin cambiar la salida. Cada plataforma nueva es un backend con su propia puerta de paridad completa contra el intérprete antes de declararse soportada.
4. **La biblioteca crece por palabras (0008), la red espera su decisión.** Texto, matemáticas y fechas entran como palabras de biblioteca sombreadas, una a una, con paridad espec/compilador. La red no entra como palabras más: exige decidir primero el modelo de bloqueo dentro de tareas (llamada bloqueante síncrona al estilo `read`, o integración con el planificador del 0007). Hasta esa decisión, fuera.

## Especificación

### 1. FFI: declaraciones `extern` con firma Tino

- Una biblioteca nativa se declara en el primer nivel, junto a los módulos del 0008:

```
extern "libfoo.so"
    suma(a: Int, b: Int): Int
    saludo(nombre: Text): Text
```

  La ruta es un literal `Text` relativo al archivo que declara, como `use`. El bloque lista las funciones importadas con su firma en tipos Tino; el chequeador las registra como funciones normales (llamables, con contratos del 0005 aplicables en el sitio de llamada), y el compilador emite la llamada a través de la biblioteca en tiempo de ejecución.
- **Sin gestor de paquetes ni búsqueda:** la ruta es el nombre (decisión del 0008 para módulos; se extiende tal cual). Ninguna descarga, ningún PATH de sistema: si el archivo no está donde la declaración dice, error de compilación con la ruta y la línea.
- **Tipos que cruzan** (v1): `Int`, `Real`, `Bool`, `none`, `Text`, `Bytes` y rangos/uniones de escalares. Nada de listas, mapas, structs, canales ni funciones cruzando en v1: un contenedor Tino es heap con dueño (0004) y aliasarlo a C rompería la propiedad antes de poder enunciarla.
- **Copias en la frontera:** `Text`/`Bytes` viajan como puntero + longitud a un buffer que C solo lee durante la llamada (el buffer es temporal de la llamada: C no puede retenerlo, y el tipo no da forma de retenerlo). Al volver, `Text`/`Bytes` son bloques Tino recién construidos (copia de salida): C devuelve puntero + longitud y el compilador copia a su heap; liberar en C es obligación de la propia biblioteca ajena según su convención, no detectable — por eso la declaración es visible y el certificado (§2) la liga.
- **Errores:** un fallo de carga de la biblioteca (ruta inexistente, símbolo ausente, biblioteca de otra arquitectura) es error de compilación en la declaración `extern`, nunca un fallo tardío silencioso. Un salto de la biblioteca ajena no se puede atrapar: el contrato del FFI es que el código nativo no vuelve con error expresable en Tino en v1 —si la biblioteca necesita reportar errores, devuelve un centinela del tipo acordado en la firma (la práctica habitual con `Int` de estado).

### 2. Certificado y FFI

- El certificado sigue ligando **todo lo que se ejecutó** (0006). Un binario con FFI lleva `TINO-CERT-3`: la cabecera lista, además de las fuentes por SHA-256, cada biblioteca `extern` con su ruta declarada y el SHA-256 del archivo cargado en compilación.
- **El verificador rechaza** un certificado v3 cuyo hash de biblioteca no coincida con el archivo presente al verificar, igual que rechaza una fuente alterada. La garantía cambia de enunciado con FFI —«todo el código Tino ejecutado está ligado, y cada biblioteca nativa está identificada por su hash exacto»— pero no se debilita en silencio: el formato lo declara en la cabecera que el programa usó FFI.
- Un verificador anterior (v1/v2) rechaza un v3 como malformado; los binarios sin FFI siguen emitiendo v1/v2 byte a byte, como con el 0008.

### 3. Plataformas

- **Hoy:** Linux x86-64, ELF con syscalls directas (el `_start` y la maquinaria de runtime son del compilador, sin libc).
- **Preparación (sin cambio observable):** el código dependiente de plataforma —arranque, syscalls de runtime (`print`, `read`/`save`, scheduler, futex de canales), y el emisor de instrucciones— queda aislado tras una interfaz interna de backend. La salida para Linux x86-64 no cambia ni un byte: la suite completa y el corpus oracle lo prueban antes y después.
- **Orden de entrada propuesto:** (1) aarch64 Linux (mismo sistema, otra ISA: ejercita el emisor sin tocar syscalls), (2) x86-64 con libc del sistema operativo del momento solo si (1) demuestra que el aislamiento funciona. Cada plataforma declara soporte solo tras paridad completa (rc, stdout, stderr) del corpus y la suite en esa plataforma, con el intérprete de referencia como oráculo — el intérprete es portable por construcción.
- El certificado v3 (o el formato vigente) liga también la plataforma destino: un binario verificado para una plataforma no se presenta como verificado para otra.

### 4. Biblioteca mayor y red

- **Biblioteca mayor** por el mecanismo del 0008: palabras sombreadas (`print`, `push`, `read`, `save`, `text` y las del 0007), una por decisión con su paridad. Candidatas por orden (cada una su mini-decisión con semántica del espec primero): procesamiento de texto (buscar, partir, unir), matemáticas (potencias, raíces, redondeo con forma `Real` explícita, nunca reinterpretación), fechas/fechas-hora sobre magnitudes enteras. Sin palabras reservadas nuevas nunca: el sombreado del usuario manda.
- **Red: decisión previa obligatoria.** Dos modelos posibles, a elegir antes de escribir código:
  - **Bloqueante síncrona (estilo `read` del 0008):** una lectura de socket se ejecuta entera dentro de la tarea que la pide. Simple y acorde con el scheduler actual por turnos cooperativo de tareas con canales; el coste es que una tarea bloqueada en red retiene su turno.
  - **Integrada con el planificador:** el socket se registra como fuente de eventos y la tarea cede hasta que haya datos (estilo `recv` de canal). Respeta la concurrencia sin carreras del 0007 pero exige extender el runtime con espera multiplexada y una semántica de cierre/error que el espec debe fijar primero.
  La decisión se toma con el primer caso de uso real (cliente simple de request/response sobre TCP), no en abstracto.
- **Streaming** de archivos y sockets queda fuera hasta que la red exista: `read` lee completo (0008) y esa simplicidad se mantiene.

### 5. Errores

- Declaración `extern` con ruta inexistente o símbolo ausente: error estático en la línea de la declaración, con la ruta y el símbolo en el mensaje.
- FFI con un tipo fuera de la lista v1 (§1): error estático del chequeador sobre la firma declarada (`'extern' cannot cross <tipo>`), nunca generación silenciosa.
- Plataforma destino no soportada: error del compilador nombrando la plataforma pedida y las soportadas; nunca un binario degradado.
- Palabra de biblioteca mayor con argumentos de tipo incorrecto: los mensajes de siempre del mecanismo del 0008.

### 6. Propiedades y teoremas

- **Sin FFI, nada cambia:** mismos bytes, mismo certificado, mismas garantías que hoy (la preparación de plataformas lo prueba con la suite byte a byte).
- **Con FFI, la ligadura es total:** ninguna biblioteca se carga sin estar declarada en fuente y hasheada en el certificado (0006 extendido, §2).
- **La propiedad de un dueño no cruza la frontera:** ningún bloque Tino es aliasado por código ajeno ni sobrevive a una llamada; lo que vuelve es copia recién construida con dueño local (§1).
- **Paridad por plataforma:** una plataforma solo se declara soportada con la tupla completa (rc, stdout, stderr) idéntica al intérprete en corpus y suite.

## Criterios de aceptación

Por frente, cuando se ataque:

1. **Preparación de plataformas:** suite y corpus byte a byte idénticos en Linux x86-64 antes y después; el aislamiento queda en una única frontera interna revisable.
2. **FFI:** programa de ejemplo contra una biblioteca C mínima compilada en la prueba: paridad completa espec/compilador en tipos v1; ruta/símbolo erróneos dan error estático exacto; el certificado v3 verifica y rechaza con la biblioteca alterada (prueba de mutación, como en el 0006); un programa sin `extern` emite v1/v2 sin cambios.
3. **Plataforma nueva:** (1) primero encuentra su backend aislado; corpus completo y suite en verde **en esa plataforma** contra el intérprete.
4. **Biblioteca mayor:** cada palabra nueva entra con regresión de paridad propia (ticket + prueba, regla del ROADMAP Prioridad 4).
5. **Red:** no se implementa hasta cerrar la decisión de modelo (§4) con un caso de uso concreto escrito en el ticket.

## Compatibilidad

- **Retrocompatible hacia atrás:** ningún programa actual cambia de significado ni de bytes de certificado si no usa `extern`; el formato nuevo (v3) solo aparece con FFI.
- **Extiende** el 0008 (la ruta declarativa y la resolución relativa se reutilizan; las palabras de biblioteca no se tocan) y el 0006 (v3 solo con FFI/plataforma ligadas).
- **Los .tex** recogen este RFC como dirección (sin estado de implementado) en el mismo ciclo en que se apruebe; el Estado pasa a implementado por frente, no de una vez.

## Fuera de alcance de este RFC

La implementación misma de ningún frente (esto es la dirección y las restricciones, no el código), FFI con contenedores o closures cruzando la frontera (exige una extensión del 0004 que este RFC no propone), carga dinámica en tiempo de ejecución decidida por el programa (la ruta es de compilación, declarativa), gestor de paquetes o registro de bibliotecas, red antes de la decisión de modelo (§4), streaming, y toda plataforma que no pase su puerta de paridad (§3).

## Implementación (commits planeados)

0. `ROADMAP: RFC 0009 aprobado como direccion (borrador -> aprobado)`
1. `RFC 0009-prep: aislamiento del backend por plataforma sin cambio de salida`
2. `RFC 0009-ffi-spec: interprete de referencia — extern como error honesto hasta ABI`
3. `RFC 0009-ffi: compilador — extern, frontera por copias, certificado v3`
4. `RFC 0009-ffi-tests: paridad FFI + mutacion de biblioteca en certificado`
5. `RFC 0009-plat-aarch64: backend aarch64 linux con puerta de paridad`
6. `RFC 0009-lib: palabras de biblioteca mayor una a una, con regresion`
7. Estado `implementado` por frente cuando sus criterios pasen.
