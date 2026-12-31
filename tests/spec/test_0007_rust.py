#!/usr/bin/env python3
"""Pruebas cruzadas compilador/verificador Rust de concurrencia (RFC 0007,
paso 4): el ejecutable compilado y el interprete de referencia producen
exactamente la misma salida (stdout/stderr/codigo) en programas con
spawn, canales y permisos; los errores estaticos de movimiento salen
con codigo 2 y el mismo mensaje; el nucleo del certificado con sitio
spawn es identico al del espec y el verificador Rust lo acepta (y
rechaza las mutaciones, igual que el verificador del espec). Requiere
los binarios construidos (`cargo build --release` en la raíz del workspace y
crates/tino-verify/); si faltan, la suite se salta.
"""
import os
import shutil
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.join(HERE, "..", "..")
sys.path.insert(0, os.path.join(REPO, "reference"))

import tino_verifier  # noqa: E402

# ---- programas de ejecucion: (nombre, texto) ----

PINGPONG = """worker(c: Chan(Int)): none
    v: Int = recv(c)
    send(c, v + 1)

main(): none
    c: Chan(Int) = channel(0)
    spawn worker(c)
    send(c, 41)
    r: Int = recv(c)
    print(r)
"""

PROD_CERO = """prod(c: Chan(Int)): none
    send(c, 1)
    print(10)
    send(c, 2)
    print(20)

cons(c: Chan(Int)): none
    print(recv(c))
    print(recv(c))

main(): none
    c: Chan(Int) = channel(0)
    spawn prod(c)
    spawn cons(c)
"""

PROD_CAP = """producer(c: Chan(Int)): none
    send(c, 1)
    send(c, 2)
    send(c, 3)

consumer(c: Chan(Int)): none
    print(recv(c))
    print(recv(c))
    print(recv(c))

main(): none
    c: Chan(Int) = channel(2)
    spawn producer(c)
    spawn consumer(c)
"""

DOS_EMISORES = """emisor(c: Chan(Int), v: Int): none
    send(c, v)

main(): none
    c: Chan(Int) = channel(0)
    spawn emisor(c, 1)
    spawn emisor(c, 2)
    print(recv(c))
    print(recv(c))
"""

CANAL_DE_CANALES = """inner(c: Chan(Int)): none
    send(c, 33)

main(): none
    outer: Chan(Chan(Int)) = channel(1)
    c2: Chan(Int) = channel(1)
    spawn inner(c2)
    send(outer, c2)
    got: Chan(Int) = recv(outer)
    print(recv(got))
"""

MAIN_PRIMERO = """slow(c: Chan(Int)): none
    v: Int = recv(c)
    print(v * 10)

main(): none
    c: Chan(Int) = channel(1)
    spawn slow(c)
    send(c, 5)
    print(0)
"""

DEADLOCK = """main(): none
    c: Chan(Int) = channel(1)
    print(recv(c))
"""

CAP_NEGATIVA = """main(): none
    c: Chan(Int) = channel(-1)
    print(1)
"""

PERMIT_IDA_VUELTA = """worker(p: Permit(Int), back: Chan(Permit(Int))): none
    set(p, get(p) + 1)
    send(back, p)

main(): none
    s: Shared(Int) = shared(10)
    back: Chan(Permit(Int)) = channel(1)
    spawn worker(permit(s), back)
    p: Permit(Int) = recv(back)
    print(get(p))
    s2: Shared(Int) = reclaim(p)
    print(get(s2))
"""

PERMIT_BUCLE = """worker(p: Permit(Int), back: Chan(Permit(Int))): none
    set(p, get(p) + 10)
    send(back, p)

main(): none
    s: Shared(Int) = shared(0)
    back: Chan(Permit(Int)) = channel(1)
    p: Permit(Int) = permit(s)
    i: Int = 0
    while i < 3
        spawn worker(p, back)
        p = recv(back)
        i = i + 1
    s2: Shared(Int) = reclaim(p)
    print(get(s2))
"""

GET_SET = """main(): none
    s: Shared(Int) = shared(1)
    set(s, 41)
    print(get(s) + 1)
"""

ENVIAR_HANDLE = """main(): none
    c: Chan(Shared(Int)) = channel(1)
    s: Shared(Int) = shared(3)
    send(c, s)
    s2: Shared(Int) = recv(c)
    print(get(s2))
"""

GET_COPIA = """main(): none
    s: Shared([Int]) = shared([1, 2])
    xs: [Int] = get(s)
    xs[0] = 99
    ys: [Int] = get(s)
    print(ys[0])
    print(ys[1])
"""

SPAWN_LITERAL = """main(): none
    base: Int = 5
    spawn (x: Int): none
        print(x + base)
    (41)
    print(0)
"""

SPAWN_DESDE_TAREA = """inner(c: Chan(Int)): none
    send(c, 7)

outer(c: Chan(Int)): none
    spawn inner(c)

main(): none
    c: Chan(Int) = channel(1)
    spawn outer(c)
    print(recv(c))
"""

SPAWN_RECURSIVO = """rec(n: Int, c: Chan(Int)): none
    if n == 0
        send(c, 0)
    else
        down: Chan(Int) = channel(1)
        spawn rec(n - 1, down)
        send(c, recv(down) + 1)

main(): none
    c: Chan(Int) = channel(1)
    spawn rec(50, c)
    print(recv(c))
"""

ERROR_EN_TAREA = """worker(c: Chan(Int)): none
    print(1)
    print(1 / 0)

main(): none
    c: Chan(Int) = channel(1)
    spawn worker(c)
    print(0)
    print(recv(c))
"""

EJECUCION = [
    ("pingpong", PINGPONG),
    ("prod_cero", PROD_CERO),
    ("prod_cap", PROD_CAP),
    ("dos_emisores", DOS_EMISORES),
    ("canal_de_canales", CANAL_DE_CANALES),
    ("main_primero", MAIN_PRIMERO),
    ("deadlock", DEADLOCK),
    ("cap_negativa", CAP_NEGATIVA),
    ("permit_ida_vuelta", PERMIT_IDA_VUELTA),
    ("permit_bucle", PERMIT_BUCLE),
    ("get_set", GET_SET),
    ("enviar_handle", ENVIAR_HANDLE),
    ("get_copia", GET_COPIA),
    ("spawn_literal", SPAWN_LITERAL),
    ("spawn_desde_tarea", SPAWN_DESDE_TAREA),
    ("spawn_recursivo", SPAWN_RECURSIVO),
    ("error_en_tarea", ERROR_EN_TAREA),
]

# ---- programas con error estatico: (nombre, texto) ----

ESTATICOS = [
    ("uso_tras_send", """main(): none
    c: Chan(Int) = channel(1)
    x: Int = 3
    send(c, x)
    print(x)
"""),
    ("handle_tras_permit", """main(): none
    s: Shared(Int) = shared(1)
    p: Permit(Int) = permit(s)
    print(get(s))
"""),
    ("guardar_en_lista", """main(): none
    s: Shared(Int) = shared(1)
    xs: [Shared(Int)] = [s]
    print(1)
"""),
    ("captura_lineal", """main(): none
    s: Shared(Int) = shared(1)
    f = (n: Int): none
        print(get(s) + n)
    f(2)
"""),
    ("spawn_sin_llamada", """worker(): none
    print(1)

main(): none
    spawn worker
"""),
    ("recv_no_canal", """main(): none
    n: Int = 1
    print(recv(n))
"""),
    ("uso_en_inicializador", """main(): none
    c: Chan(Int) = channel(1)
    x: Int = 3
    send(c, x)
    y: Int = x
    print(y)
"""),
    ("lineal_en_tipo_param", """f(xs: [Shared(Int)]): none
    print(1)

main(): none
    print(2)
"""),
    ("valor_fuera_del_canal", """main(): none
    c: Chan(Int) = channel(1)
    send(c, "hola")
"""),
    ("spawn_requires_malo", """worker(x: Int): Int
    requires x > 0
    print(x)
    return x

main(): none
    spawn worker(-1)
    print(0)
"""),
]

SPAWN_OK = """worker(x: Int): Int
    requires x > 0
    print(x)
    return x

main(): none
    spawn worker(5)
    print(0)
"""

# Un sitio spawn y un sitio call sobre la misma funcion: borrar la
# entrada spawn debe contar como obligacion sin cubrir.
DOS_SITIOS = """worker(x: Int): Int
    requires x > 0
    return x

main(): none
    spawn worker(5)
    print(worker(3))
"""


def _find_binary(exe):
    for prof in ("release", "debug"):
        cand = os.path.join(REPO, "target", prof, exe)
        if os.path.isfile(cand):
            return cand
    return None


TINO = _find_binary("tino")
VERIFY = _find_binary("tino-verify")
SPEC = os.path.join(REPO, "reference", "tino_spec.py")


def run(args, cwd=None, env=None):
    p = subprocess.run(args, capture_output=True, timeout=180,
                       cwd=cwd, env=env)
    return (p.returncode,
            p.stdout.decode("utf-8", "replace"),
            p.stderr.decode("utf-8", "replace"))


def drop_entries(cert, pred):
    """Quita los bloques de entrada cuyo sitio cumple pred; recuenta
    y renumera (mismo helper que test_0006_rust.py)."""
    lines = cert.split("\n")
    out = []
    i = 0
    kept = 0
    while i < len(lines):
        if lines[i].startswith("entry e"):
            j = i + 1
            block = [lines[i]]
            while j < len(lines) and not lines[j].startswith("entry e") \
                    and lines[j] != "end":
                block.append(lines[j])
                j += 1
            drop = any(pred(b) for b in block)
            if not drop:
                out.append(lines[i])
                out.extend(block[1:])
                kept += 1
            i = j
        else:
            out.append(lines[i])
            i += 1
    text = "\n".join(out)
    for n in range(1000):
        if f"entries {n}" in text:
            text = text.replace(f"entries {n}", f"entries {kept}", 1)
            break
    k = 0
    lines = text.split("\n")
    for idx, ln in enumerate(lines):
        if ln.startswith("entry e"):
            lines[idx] = f"entry e{k}"
            k += 1
    return "\n".join(lines)


class RustBase(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if TINO is None or VERIFY is None:
            raise unittest.SkipTest(
                "binarios no construidos: cargo build --release en "
                "la raíz del workspace")
        # Copias lado a lado: `tino` localiza a `tino-verify` junto a
        # su ejecutable (RFC 0006 §4).
        cls.bindir = tempfile.mkdtemp(prefix="tino-bin-")
        cls.tino = os.path.join(cls.bindir, "tino")
        cls.verify = os.path.join(cls.bindir, "tino-verify")
        shutil.copy(TINO, cls.tino)
        shutil.copy(VERIFY, cls.verify)
        os.chmod(cls.tino, 0o755)
        os.chmod(cls.verify, 0o755)

    def setUp(self):
        self._td = tempfile.TemporaryDirectory()
        self.tmp = self._td.name

    def tearDown(self):
        self._td.cleanup()

    def escribir(self, nombre, contenido):
        p = os.path.join(self.tmp, nombre)
        mode = "wb" if isinstance(contenido, bytes) else "w"
        with open(p, mode) as fh:
            fh.write(contenido)
        return p

    def compilar_rust(self, src_text, nombre="prog.tino"):
        src = self.escribir(nombre, src_text)
        exe = os.path.join(self.tmp, nombre[:-5])
        rc, _out, err = run([self.tino, src, "-o", exe])
        return src, exe, exe + ".tinocert", rc, err

    def cert_spec(self, src):
        cert = src + ".spec.cert"
        rc, _out, _err = run([sys.executable, SPEC, src,
                              "--emit-cert", cert])
        self.assertEqual(rc, 0)
        return cert

    @staticmethod
    def nucleo(texto):
        return [ln for ln in texto.splitlines()
                if not ln.startswith("target-sha256 ")]

    def leer(self, ruta):
        with open(ruta, encoding="utf-8") as fh:
            return fh.read()


class TestParidadEjecucion(RustBase):
    def test_salidas_identicas(self):
        for nombre, texto in EJECUCION:
            with self.subTest(programa=nombre):
                src, exe, _cert, rc, err = self.compilar_rust(
                    texto, nombre + ".tino")
                self.assertEqual(rc, 0, err)
                rc_c, out_c, err_c = run([exe])
                rc_s, out_s, err_s = run([sys.executable, SPEC, src])
                self.assertEqual((rc_c, out_c, err_c),
                                 (rc_s, out_s, err_s))


class TestParidadEstatica(RustBase):
    def test_errores_estaticos(self):
        # Mismo codigo (2), misma salida vacia y mismo mensaje (la
        # primera linea): la columna del error de lineal-en-lista y el
        # corte de linea del texto de ayuda ya diferian antes del RFC.
        for nombre, texto in ESTATICOS:
            with self.subTest(programa=nombre):
                src, exe, _cert, rc, err_c = self.compilar_rust(
                    texto, nombre + ".tino")
                self.assertEqual(rc, 2, err_c)
                self.assertFalse(os.path.exists(exe))
                rc_s, out_s, err_s = run([sys.executable, SPEC, src])
                self.assertEqual(rc_s, 2)
                self.assertEqual(out_s, "")
                self.assertEqual(err_c.splitlines()[0],
                                 err_s.splitlines()[0])


class TestCertificadoSpawn(RustBase):
    def _preparar(self, texto=SPAWN_OK, nombre="spawncert"):
        src, exe, cert_r, rc, err = self.compilar_rust(
            texto, nombre + ".tino")
        self.assertEqual(rc, 0, err)
        return src, exe, cert_r

    def rechaza_ambos(self, cert_texto, src, exe, nombre):
        cert_p = self.escribir(nombre + ".cert", cert_texto)
        rc, _o, _e = run([self.verify, cert_p, src, exe])
        self.assertEqual(rc, 1, f"{nombre}: tino-verify acepto")
        src_bytes = open(src, "rb").read()
        tgt_bytes = open(exe, "rb").read()
        self.assertIsNotNone(
            tino_verifier.verify(cert_texto, src_bytes, tgt_bytes),
            f"{nombre}: el verificador del espec acepto")

    def test_nucleo_identico_y_aceptado(self):
        src, exe, cert_r = self._preparar()
        cert_txt = self.leer(cert_r)
        self.assertIn("site spawn worker", cert_txt)
        cert_s = self.cert_spec(src)
        self.assertEqual(self.nucleo(cert_txt),
                         self.nucleo(self.leer(cert_s)))
        rc, _o, err = run([self.verify, cert_r, src, exe])
        self.assertEqual(rc, 0, err)
        rc, _o, err = run([self.verify, cert_s, src])
        self.assertEqual(rc, 0, err)
        src_bytes = open(src, "rb").read()
        tgt_bytes = open(exe, "rb").read()
        self.assertIsNone(
            tino_verifier.verify(cert_txt, src_bytes, tgt_bytes))
        self.assertIsNone(
            tino_verifier.verify(self.leer(cert_s), src_bytes))

    def test_entrada_spawn_borrada(self):
        src, exe, cert_r = self._preparar(DOS_SITIOS, "dos-sitios")
        cert = self.leer(cert_r)
        self.assertIn("site spawn worker", cert)
        self.assertIn("site call worker", cert)
        roto = drop_entries(
            cert, lambda b: b.startswith("site spawn"))
        cert_p = self.escribir("sin-spawn.cert", roto)
        rc, _o, err = run([self.verify, cert_p, src, exe])
        self.assertEqual(rc, 1)
        self.assertIn("is not covered", err)
        razon = tino_verifier.verify(
            roto, open(src, "rb").read(), open(exe, "rb").read())
        self.assertIsNotNone(razon)
        self.assertIn("is not covered", razon)

    def test_meta_manipulada(self):
        src, exe, cert_r = self._preparar()
        cert = self.leer(cert_r)
        self.assertIn("goal 0 <= -1", cert)
        self.rechaza_ambos(cert.replace("goal 0 <= -1", "goal 0 <= 0"),
                           src, exe, "meta")

    def test_sitio_cambiado_a_call(self):
        src, exe, cert_r = self._preparar()
        cert = self.leer(cert_r)
        self.rechaza_ambos(
            cert.replace("site spawn worker", "site call worker"),
            src, exe, "sitio")

    def test_ruta_manipulada(self):
        src, exe, cert_r = self._preparar()
        cert = self.leer(cert_r)
        self.assertIn("path main\n", cert)
        self.rechaza_ambos(cert.replace("path main\n", "path worker\n"),
                           src, exe, "ruta")


class TestCLI(RustBase):
    def test_run_con_spawn(self):
        src = self.escribir("prog.tino", SPAWN_OK)
        rc, out, err = run([self.tino, "run", src])
        self.assertEqual((rc, out), (0, "0\n5\n"), err)

    def test_run_movimiento_no_ejecuta(self):
        src = self.escribir("prog.tino", ESTATICOS[0][1])
        rc, out, _err = run([self.tino, "run", src])
        self.assertEqual(rc, 2)
        self.assertEqual(out, "")


if __name__ == "__main__":
    unittest.main()
