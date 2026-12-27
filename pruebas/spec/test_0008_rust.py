#!/usr/bin/env python3
"""Pruebas cruzadas compilador/verificador Rust de biblioteca y
modulos (RFC 0008, paso 4): el ejecutable compilado y el interprete
de referencia producen exactamente la misma salida en programas con
`use`, push/read/save/text y literales Bytes; los errores estaticos
de modulo/biblioteca salen con codigo 2 y el mismo mensaje; el
certificado v2 (con hashes de modulo) es identico en su nucleo al
del espec, ambos verificadores lo aceptan y rechazan las mutaciones
(modulo alterado/borrado, hash manipulado, degradacion a v1, sitio
spawn sin entrada); una aplicacion instalada con modulos se verifica
a si misma sin los archivos en disco. Requiere los binarios
construidos; si faltan, la suite se salta.
"""
import os
import shutil
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.join(HERE, "..", "..")
sys.path.insert(0, os.path.join(REPO, "spec"))

import tino_spec as ts  # noqa: E402
import tino_verifier as tv  # noqa: E402


def _find(crate, exe):
    for prof in ("release", "debug"):
        cand = os.path.join(REPO, crate, "target", prof, exe)
        if os.path.isfile(cand):
            return cand
    return None


TINO = _find("compilador", "tino")
VERIFY = _find("verificador", "tino-verify")
SPEC = os.path.join(REPO, "spec", "tino_spec.py")


def run(args, cwd=None):
    p = subprocess.run(args, capture_output=True, timeout=180, cwd=cwd)
    return (p.returncode,
            p.stdout.decode("utf-8", "replace"),
            p.stderr.decode("utf-8", "replace"))


def drop_entries(cert, pred):
    """Quita los bloques de entrada cuyo sitio cumple pred; recuenta
    y renumera (mismo helper que test_0007_rust.py)."""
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
            if not any(pred(b) for b in block):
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


# ---- programas de ejecucion: (nombre, {archivo: texto}) ----

UTIL_DOBLE = """doble(x: Int): Int
    requires x > 0
    return x * 2
"""

EJECUCION = [
    ("push_basico", {"main.tino": """main(): none
    xs: [Int] = [1]
    xs = push(xs, 2)
    xs = push(xs, 3)
    print(xs.len)
    print(xs[0] + xs[1] * 10 + xs[2] * 100)
"""}),
    ("push_bucle", {"main.tino": """main(): none
    xs: [Int] = []
    i: Int = 0
    while i < 5
        xs = push(xs, i)
        i = i + 1
    total: Int = 0
    j: Int = 0
    while j < xs.len
        total = total + xs[j]
        j = j + 1
    print(total)
    print(xs.len)
"""}),
    ("push_pura", {"main.tino": """main(): none
    xs: [Int] = [1]
    ys: [Int] = push(xs, 2)
    print(xs.len)
    print(ys.len)
    print(ys[1])
"""}),
    ("push_textos", {"main.tino": """main(): none
    xs: [Text] = push(["a"], "b")
    print(xs.len)
    print(xs[0].len + xs[1].len * 10)
"""}),
    ("modulo_simple", {
        "util.tino": UTIL_DOBLE,
        "main.tino": """use "util.tino"

main(): none
    print(doble(21))
"""}),
    ("modulo_diamante", {
        "d.tino": """cuatro(): Int
    return 4
""",
        "b.tino": """use "d.tino"

uno(): Int
    return cuatro() + 1
""",
        "c.tino": """use "d.tino"

dos(): Int
    return cuatro() + 2
""",
        "main.tino": """use "b.tino"
use "c.tino"

main(): none
    print(uno() * 10 + dos())
"""}),
    ("ciclo_modulos", {
        "a.tino": """use "b.tino"

fa(n: Int): Int
    if n == 0
        return 0
    return fb(n - 1) + 1
""",
        "b.tino": """use "a.tino"

fb(n: Int): Int
    if n == 0
        return 0
    return fa(n - 1) + 1
""",
        "main.tino": """use "a.tino"

main(): none
    print(fa(6))
"""}),
    ("spawn_modulo", {
        "worker.tino": """toca(p: Permit(Int),
         back: Chan(Permit(Int))): none
    set(p, get(p) + 1)
    send(back, p)
""",
        "main.tino": """use "worker.tino"

main(): none
    s: Shared(Int) = shared(10)
    back: Chan(Permit(Int)) = channel(1)
    spawn toca(permit(s), back)
    p: Permit(Int) = recv(back)
    print(get(p))
    s2: Shared(Int) = reclaim(p)
    print(get(s2))
"""}),
    ("struct_importado", {
        "geo.tino": """Punto = (x: Int, y: Int)
Origen = Punto
""",
        "main.tino": """use "geo.tino"

main(): none
    p: Origen = Punto(x: 3, y: 4)
    print(p.x + p.y)
    print(p.y)
"""}),
    ("bytes_impresion", {"main.tino": r"""main(): none
    print(b"abc")
    print(b"")
    print(b"a\x01\"\\z")
    print(b"\xff\x00\x7f\x80")
"""}),
    ("sombrear_push", {"main.tino": """push(xs: [Int], v: Int): [Int]
    return [v]

main(): none
    xs: [Int] = push([1, 2, 3], 5)
    print(xs.len)
    print(xs[0])
"""}),
]

# ---- programas estaticos: (nombre, {archivo: texto}) ----

ESTATICOS = [
    ("colision_funcion", {
        "c1.tino": "f(x: Int): Int\n    return x\n",
        "c2.tino": "f(x: Int): Int\n    return x + 1\n",
        "main.tino": """use "c1.tino"
use "c2.tino"

main(): none
    print(f(1))
"""}),
    ("colision_tipo", {
        "c1.tino": "Punto = (x: Int, y: Int)\n",
        "c2.tino": "Punto = (a: Int, b: Int)\n",
        "main.tino": """use "c1.tino"
use "c2.tino"

main(): none
    print(0)
"""}),
    ("modulo_con_sentencias", {
        "malo.tino": """print(1)

f(x: Int): Int
    return x
""",
        "main.tino": """use "malo.tino"

main(): none
    print(0)
"""}),
    ("modulo_con_main", {
        "prog.tino": """main(): none
    print(1)
""",
        "main.tino": """use "prog.tino"

main(): none
    print(0)
"""}),
    ("use_en_funcion", {"main.tino": """main(): none
    use "util.tino"
    print(0)
"""}),
    ("modulo_ausente", {"main.tino": """use "no-existe.tino"

main(): none
    print(0)
"""}),
    ("push_no_lista", {"main.tino": """main(): none
    print(push(1, 2).len)
"""}),
    ("push_lineal", {"main.tino": """main(): none
    xs: [Int] = [1]
    print(push(xs, shared(1)).len)
"""}),
    ("read_tipo", {"main.tino": """main(): none
    b: Bytes = read(1)
    print(0)
"""}),
    ("save_datos_tipo", {"main.tino": """main(): none
    save("p", "texto")
    print(0)
"""}),
    ("text_tipo", {"main.tino": """main(): none
    print(text("x").len)
"""}),
    ("contrato_importado", {
        "util.tino": UTIL_DOBLE,
        "main.tino": """use "util.tino"

main(): none
    print(doble(0))
"""}),
]

WORKER = """trabaja(x: Int): Int
    requires x > 0
    return x
"""

MAIN_CERT = """use "worker.tino"

main(): none
    spawn trabaja(5)
    print(trabaja(2))
"""


class RustBase(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if TINO is None or VERIFY is None:
            raise unittest.SkipTest(
                "binarios no construidos: cargo build --release en "
                "compilador/ y verificador/")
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

    def escribir_todos(self, archivos):
        return {n: self.escribir(n, t) for n, t in archivos.items()}

    def compilar(self, archivos, principal="main.tino", nombre="prog"):
        rutas = self.escribir_todos(archivos)
        src = rutas[principal]
        exe = os.path.join(self.tmp, nombre)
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

    def correr_ambos(self, archivos, principal="main.tino"):
        """Compila con Rust y corre con ambos; devuelve
        (src, exe, cert_rust, tupla_binario, tupla_espec)."""
        src, exe, cert, rc, err = self.compilar(archivos, principal)
        self.assertEqual(rc, 0, err)
        return src, exe, cert, run([exe]), run([sys.executable, SPEC, src])


class TestParidadEjecucion(RustBase):
    def test_salidas_identicas(self):
        for nombre, archivos in EJECUCION:
            with self.subTest(programa=nombre):
                _src, _exe, _cert, tupla_c, tupla_s = \
                    self.correr_ambos(archivos)
                self.assertEqual(tupla_c, tupla_s)


class TestParidadEstatica(RustBase):
    def test_errores_estaticos(self):
        for nombre, archivos in ESTATICOS:
            with self.subTest(programa=nombre):
                src, exe, _cert, rc, err_c = self.compilar(archivos)
                self.assertEqual(rc, 2, err_c)
                self.assertFalse(os.path.exists(exe))
                rc_s, out_s, err_s = run([sys.executable, SPEC, src])
                self.assertEqual(rc_s, 2)
                self.assertEqual(out_s, "")
                self.assertEqual(err_c.splitlines()[0],
                                 err_s.splitlines()[0])


class TestBibliotecaParidad(RustBase):
    def test_save_read_text(self):
        datos = os.path.join(self.tmp, "datos.bin")
        src_text = f"""main(): none
    save("{datos}", b"hola \\xff mundo")
    b: Bytes = read("{datos}")
    print(text(b).len)
    print(b)
    t: Text = text(b"abc")
    print(t.len)
"""
        _src, _exe, _cert, tupla_c, tupla_s = \
            self.correr_ambos({"main.tino": src_text})
        self.assertEqual(tupla_c, tupla_s)
        with open(datos, "rb") as fh:
            self.assertEqual(fh.read(), b"hola \xff mundo")

    def test_read_preexistente(self):
        datos = self.escribir("previo.bin", b"xyz\x00\xff")
        src_text = f"""main(): none
    b: Bytes = read("{datos}")
    print(text(b).len)
    print(b)
"""
        _src, _exe, _cert, tupla_c, tupla_s = \
            self.correr_ambos({"main.tino": src_text})
        self.assertEqual(tupla_c, tupla_s)

    def test_read_ausente(self):
        ruta = os.path.join(self.tmp, "no.bin")
        src_text = f"""main(): none
    print(text(read("{ruta}")).len)
"""
        _src, _exe, _cert, tupla_c, tupla_s = \
            self.correr_ambos({"main.tino": src_text})
        self.assertEqual(tupla_c, tupla_s)
        self.assertEqual(tupla_c[0], 1)

    def test_text_invalido(self):
        src_text = """main(): none
    print(text(b"\\xff").len)
"""
        _src, _exe, _cert, tupla_c, tupla_s = \
            self.correr_ambos({"main.tino": src_text})
        self.assertEqual(tupla_c, tupla_s)
        self.assertEqual(tupla_c[0], 1)


class TestCertificadoV2(RustBase):
    def _preparar(self):
        archivos = {"worker.tino": WORKER, "main.tino": MAIN_CERT}
        src, exe, cert_r, rc, err = self.compilar(archivos)
        self.assertEqual(rc, 0, err)
        return src, exe, cert_r

    def rechaza_ambos(self, cert_texto, src, exe):
        cert_p = self.escribir("mutado.tinocert", cert_texto)
        with open(src, "rb") as fh:
            src_bytes = fh.read()
        razon = tv.verify(cert_texto, src_bytes, loader=ts._fs_fetch,
                          source_name=src)
        self.assertIsNotNone(razon)
        rc, _out, _err = run([self.tino, "verify", cert_p, src, exe])
        self.assertNotEqual(rc, 0)

    def test_nucleo_v2_igual(self):
        src, _exe, cert_r = self._preparar()
        cert_s = self.cert_spec(src)
        texto_r = self.leer(cert_r)
        texto_s = self.leer(cert_s)
        self.assertTrue(texto_r.startswith("TINO-CERT-2\n"))
        self.assertTrue(texto_s.startswith("TINO-CERT-2\n"))
        self.assertIn("\nmodules 1\nmodule 1 ", texto_r)
        self.assertEqual(self.nucleo(texto_r), self.nucleo(texto_s))

    def test_run_con_modulos(self):
        src, _exe, _cert_r = self._preparar()
        rc_c, out_c, err_c = run([self.tino, "run", src])
        rc_s, out_s, err_s = run([sys.executable, SPEC, src])
        self.assertEqual((rc_c, out_c, err_c), (rc_s, out_s, err_s))
        self.assertEqual(rc_c, 0)

    def test_modulo_alterado_rechaza(self):
        src, exe, cert_r = self._preparar()
        texto = self.leer(cert_r)
        with open(os.path.join(self.tmp, "worker.tino"), "a",
                  encoding="utf-8") as fh:
            fh.write("\n")
        self.rechaza_ambos(texto, src, exe)

    def test_modulo_borrado_rechaza(self):
        src, exe, cert_r = self._preparar()
        texto = self.leer(cert_r)
        os.remove(os.path.join(self.tmp, "worker.tino"))
        self.rechaza_ambos(texto, src, exe)

    def test_hash_manipulado_rechaza(self):
        src, exe, cert_r = self._preparar()
        texto = self.leer(cert_r)
        for ln in texto.splitlines():
            if ln.startswith("module 1 "):
                roto = texto.replace(
                    ln, "module 1 0" + ln[len("module 1 0"):])
                break
        self.rechaza_ambos(roto, src, exe)

    def test_degradado_a_v1_rechaza(self):
        src, exe, cert_r = self._preparar()
        texto = self.leer(cert_r)
        lineas = [ln for ln in texto.splitlines()
                  if not ln.startswith("module ")
                  and not ln.startswith("modules ")]
        lineas[0] = "TINO-CERT-1"
        roto = "\n".join(lineas) + "\n"
        self.rechaza_ambos(roto, src, exe)

    def test_spawn_sin_entrada_rechaza(self):
        src, exe, cert_r = self._preparar()
        texto = self.leer(cert_r)
        self.assertIn("site spawn trabaja", texto)
        roto = drop_entries(
            texto, lambda b: b.startswith("site spawn"))
        self.rechaza_ambos(roto, src, exe)

    def test_install_con_modulos(self):
        src, _exe, _cert_r = self._preparar()
        app = os.path.join(self.tmp, "app")
        rc, _out, err = run([self.tino, "install", src, "-o", app])
        self.assertEqual(rc, 0, err)
        with open(app, "rb") as fh:
            data = fh.read()
        self.assertEqual(data[-56:-48], b"TINOAPP2")
        lejos = os.path.join(self.tmp, "lejos")
        os.makedirs(lejos)
        rc_c, out_c, err_c = run([app], cwd=lejos)
        self.assertEqual((rc_c, out_c, err_c), (0, "2\n", ""))
        # un byte del modulo incrustado alterado: ya no verifica
        pos = data.rindex(b"return x")
        mutado = bytearray(data)
        mutado[pos + 7] = ord("y")
        app2 = os.path.join(self.tmp, "app2")
        with open(app2, "wb") as fh:
            fh.write(mutado)
        os.chmod(app2, 0o755)
        rc2, _out2, err2 = run([app2], cwd=lejos)
        self.assertEqual(rc2, 1)
        self.assertIn("does not verify", err2)


if __name__ == "__main__":
    unittest.main()
