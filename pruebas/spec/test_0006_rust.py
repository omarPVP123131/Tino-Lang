#!/usr/bin/env python3
"""Pruebas cruzadas compilador/verificador Rust (RFC 0006, paso 4).

El nucleo del certificado del compilador debe ser identico al del
espec, el verificador Rust independiente debe aceptar ambos
certificados y rechazar las mutaciones (igual que el verificador del
espec), y la CLI `run`/`verify`/`install` debe ejecutar solo tras
verificar. Requiere los binarios construidos (`cargo build --release`
en compilador/ y verificador/); si faltan, la suite se salta.
"""
import os
import shutil
import struct
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.join(HERE, "..", "..")
sys.path.insert(0, os.path.join(REPO, "spec"))

import tino_verifier  # noqa: E402

EJEMPLO = """f(x: Int): Int
  requires x > 0
  ensures result == x
  return x
g(y: Int): Int
  requires y > 0
  return f(y)
main(): none
  print(g(1))
"""

FINPROOF = """g(x: Int): Bool
    requires x >= 3
    ensures result == true
    b: Bool = x > 0
    return b
main()
    print(g(5))
"""

MIENTRAS = """f(x: Int): Int
    requires x > 0
    x * 10
envolver(n: Int): Int
    requires n >= 0
    total: Int = 0
    i: Int = 0
    while n > 0 and i < 3
        total = total + f(n)
        i = i + 1
    total
main()
    print(envolver(5))
"""

ESTATICO = """f(x: Int): Int
  requires x > 0
  return x
main(): none
  print(f(0))
"""


def _find(crate, exe):
    for prof in ("release", "debug"):
        cand = os.path.join(REPO, crate, "target", prof, exe)
        if os.path.isfile(cand):
            return cand
    return None


TINO = _find("compilador", "tino")
VERIFY = _find("verificador", "tino-verify")
SPEC = os.path.join(REPO, "spec", "tino_spec.py")


def run(args, cwd=None, env=None):
    p = subprocess.run(args, capture_output=True, timeout=180,
                       cwd=cwd, env=env)
    return (p.returncode,
            p.stdout.decode("utf-8", "replace"),
            p.stderr.decode("utf-8", "replace"))


def drop_entries(cert, pred):
    """Quita los bloques de entrada cuyo sitio cumple pred; recuenta
    y renumera (mismo helper que test_0006.py)."""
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
                "compilador/ y verificador/")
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


class TestCruzados(RustBase):
    def test_nucleo_identico_y_aceptado(self):
        for nombre, texto in (("ejemplo", EJEMPLO), ("finproof", FINPROOF),
                              ("mientras", MIENTRAS)):
            with self.subTest(programa=nombre):
                src, exe, cert_r, rc, err = self.compilar_rust(
                    texto, nombre + ".tino")
                self.assertEqual(rc, 0, err)
                cert_s = self.cert_spec(src)
                self.assertEqual(self.nucleo(self.leer(cert_r)),
                                 self.nucleo(self.leer(cert_s)))
                # El verificador Rust acepta el certificado del
                # compilador con el ELF ligado por hash...
                rc, _o, err = run([self.verify, cert_r, src, exe])
                self.assertEqual(rc, 0, err)
                # ...y el del espec (sin destino: su hash es none).
                rc, _o, err = run([self.verify, cert_s, src])
                self.assertEqual(rc, 0, err)


class TestMutaciones(RustBase):
    def _preparar(self):
        src, exe, cert_r, rc, err = self.compilar_rust(EJEMPLO)
        self.assertEqual(rc, 0, err)
        return src, exe, self.leer(cert_r)

    def rechaza_ambos(self, cert_texto, src, exe, nombre):
        cert_p = self.escribir(nombre + ".cert", cert_texto)
        rc, _o, _e = run([self.verify, cert_p, src, exe])
        self.assertEqual(rc, 1, f"{nombre}: tino-verify acepto")
        src_bytes = open(src, "rb").read()
        tgt_bytes = open(exe, "rb").read()
        self.assertIsNotNone(
            tino_verifier.verify(cert_texto, src_bytes, tgt_bytes),
            f"{nombre}: el verificador del espec acepto")

    def test_peso_roto(self):
        src, exe, cert = self._preparar()
        self.assertIn("weights 1 1 0 0", cert)
        self.rechaza_ambos(cert.replace("weights 1 1 0 0",
                                        "weights 1 2 0 0"),
                           src, exe, "peso")

    def test_rhs_hipotesis(self):
        src, exe, cert = self._preparar()
        ls = cert.splitlines()
        for i, ln in enumerate(ls):
            if ln.startswith("hyp "):
                j = ln.rindex(" <= ")
                ls[i] = ln[:j] + " <= " + str(int(ln[j + 4:]) + 1)
                break
        self.rechaza_ambos("\n".join(ls) + "\n", src, exe, "rhs")

    def test_origen_cambiado(self):
        src, exe, cert = self._preparar()
        ls = cert.splitlines()
        hallada = False
        for i, ln in enumerate(ls):
            if ln.startswith("hyp interval:"):
                ls[i] = ln.replace("interval:", "fin:", 1)
                hallada = True
                break
        self.assertTrue(hallada)
        self.rechaza_ambos("\n".join(ls) + "\n", src, exe, "origen")

    def test_meta_rhs(self):
        src, exe, cert = self._preparar()
        ls = cert.splitlines()
        for i, ln in enumerate(ls):
            if ln.startswith("goal "):
                j = ln.rindex(" <= ")
                ls[i] = ln[:j] + " <= " + str(int(ln[j + 4:]) + 1)
                break
        self.rechaza_ambos("\n".join(ls) + "\n", src, exe, "meta")

    def test_contexto_ruta(self):
        src, exe, cert = self._preparar()
        self.assertIn("path g\n", cert)
        self.rechaza_ambos(cert.replace("path g\n", "path main\n", 1),
                           src, exe, "ruta")

    def test_sin_weights(self):
        src, exe, cert = self._preparar()
        ls = [ln for ln in cert.splitlines()
              if not ln.startswith("weights ")]
        self.rechaza_ambos("\n".join(ls) + "\n", src, exe, "sinw")

    def test_entrada_borrada(self):
        src, exe, cert = self._preparar()
        roto = drop_entries(cert, lambda b: b.startswith("site call f"))
        self.rechaza_ambos(roto, src, exe, "borrada")

    def test_fuente_alterada(self):
        src, exe, cert = self._preparar()
        cert_p = self.escribir("ok.cert", cert)
        mala = self.escribir("mala.tino",
                             open(src, "rb").read() + b" ")
        rc, _o, _e = run([self.verify, cert_p, mala, exe])
        self.assertEqual(rc, 1)
        self.assertIsNotNone(tino_verifier.verify(
            cert, open(mala, "rb").read(), open(exe, "rb").read()))

    def test_destino_alterado(self):
        src, exe, cert = self._preparar()
        cert_p = self.escribir("ok.cert", cert)
        malo = bytearray(open(exe, "rb").read())
        malo[100] ^= 0xFF
        exe_malo = self.escribir("exe-malo", bytes(malo))
        rc, _o, err = run([self.verify, cert_p, src, exe_malo])
        self.assertEqual(rc, 1)
        self.assertIn("target hash mismatch", err)
        self.assertIsNotNone(tino_verifier.verify(
            cert, open(src, "rb").read(), bytes(malo)))

    def test_sitio_sin_cobertura(self):
        # Sin ninguna entrada para un sitio, la razon es la de la
        # seccion 5 del RFC para sitios sin bloque.
        src, exe, cert = self._preparar()
        roto = drop_entries(cert, lambda b: b.startswith("site call f"))
        cert_p = self.escribir("sin-cobertura.cert", roto)
        rc, _o, err = run([self.verify, cert_p, src, exe])
        self.assertEqual(rc, 1)
        self.assertIn("is not covered", err)
        razon = tino_verifier.verify(
            roto, open(src, "rb").read(), open(exe, "rb").read())
        self.assertIsNotNone(razon)
        self.assertIn("is not covered", razon)

    def test_finproof_pelado(self):
        src, exe, cert_r, rc, err = self.compilar_rust(FINPROOF)
        self.assertEqual(rc, 0, err)
        cert = self.leer(cert_r)
        self.assertIn("site finproof", cert)
        roto = drop_entries(cert,
                            lambda b: b.startswith("site finproof"))
        self.rechaza_ambos(roto, src, exe, "finproof")


class TestCLI(RustBase):
    def test_run_ejemplo(self):
        src = self.escribir("ejemplo.tino", EJEMPLO)
        rc, out, err = run([self.tino, "run", src])
        self.assertEqual((rc, out), (0, "1\n"), err)
        rc, out, _err = run([self.tino, "run", src, "arg1", "arg2"])
        self.assertEqual((rc, out), (0, "1\n"))

    def test_run_estatico_no_ejecuta(self):
        src = self.escribir("estatico.tino", ESTATICO)
        rc, out, err = run([self.tino, "run", src])
        self.assertEqual(rc, 2)
        self.assertEqual(out, "")

    def test_verify_cli(self):
        src, exe, cert_r, rc, err = self.compilar_rust(EJEMPLO)
        self.assertEqual(rc, 0, err)
        rc, _o, _e = run([self.tino, "verify", cert_r, src, exe])
        self.assertEqual(rc, 0)
        malo = self.escribir(
            "malo.cert",
            self.leer(cert_r).replace("source-sha256 ", "source-sha256 0"))
        rc, out, err = run([self.tino, "verify", malo, src, exe])
        self.assertEqual(rc, 1)
        self.assertEqual(out, "")
        self.assertIn("certificate does not verify", err)

    def test_install_y_lanzador(self):
        src = self.escribir("ejemplo.tino", EJEMPLO)
        app = os.path.join(self.tmp, "app")
        rc, _o, err = run([self.tino, "install", src, "-o", app])
        self.assertEqual(rc, 0, err)
        # Autocontenido: corre desde otro directorio y sin PATH util.
        env = {"PATH": "/nonexistent"}
        rc, out, err = run([app], cwd=self.tmp, env=env)
        self.assertEqual((rc, out), (0, "1\n"), err)
        # Manipular un byte del payload: el lanzador se niega.
        datos = bytearray(open(app, "rb").read())
        self.assertEqual(bytes(datos[-56:-48]), b"TINOAPP1")
        payload_off, _pl = struct.unpack_from("<QQ", datos,
                                              len(datos) - 48)
        datos[payload_off + 100] ^= 0xFF
        app_malo = self.escribir("app-malo", bytes(datos))
        os.chmod(app_malo, 0o755)
        rc, out, err = run([app_malo], cwd=self.tmp, env=env)
        self.assertEqual(rc, 1)
        self.assertEqual(out, "")
        self.assertIn("target hash mismatch", err)


if __name__ == "__main__":
    unittest.main()
