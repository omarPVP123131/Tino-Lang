#!/usr/bin/env python3
"""Pruebas cruzadas compilador/verificador Rust (RFC 0006, paso 4).

El nucleo del certificado del compilador debe ser identico al del
espec, el verificador Rust independiente debe aceptar ambos
certificados y rechazar las mutaciones (igual que el verificador del
espec), y la CLI `run`/`verify`/`install` debe ejecutar solo tras
verificar. Requiere los binarios construidos (`cargo build --release`
en la raíz del workspace); si faltan, la suite se salta.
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
sys.path.insert(0, os.path.join(REPO, "reference"))

import tino_verifier  # noqa: E402

EXAMPLE = """f(x: Int): Int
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

WHILE = """f(x: Int): Int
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

STATIC = """f(x: Int): Int
  requires x > 0
  return x
main(): none
  print(f(0))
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

    def write(self, name, content):
        p = os.path.join(self.tmp, name)
        mode = "wb" if isinstance(content, bytes) else "w"
        with open(p, mode) as fh:
            fh.write(content)
        return p

    def compile_rust(self, src_text, name="prog.tino"):
        src = self.write(name, src_text)
        exe = os.path.join(self.tmp, name[:-5])
        rc, _out, err = run([self.tino, src, "-o", exe])
        return src, exe, exe + ".tinocert", rc, err

    def cert_spec(self, src):
        cert = src + ".spec.cert"
        rc, _out, _err = run([sys.executable, SPEC, src,
                              "--emit-cert", cert])
        self.assertEqual(rc, 0)
        return cert

    @staticmethod
    def core(text):
        return [ln for ln in text.splitlines()
                if not ln.startswith("target-sha256 ")]

    def read(self, path):
        with open(path, encoding="utf-8") as fh:
            return fh.read()


class TestCross(RustBase):
    def test_core_identical_and_accepted(self):
        for name, text in (("ejemplo", EXAMPLE), ("finproof", FINPROOF),
                              ("mientras", WHILE)):
            with self.subTest(program=name):
                src, exe, cert_r, rc, err = self.compile_rust(
                    text, name + ".tino")
                self.assertEqual(rc, 0, err)
                cert_s = self.cert_spec(src)
                self.assertEqual(self.core(self.read(cert_r)),
                                 self.core(self.read(cert_s)))
                # El verificador Rust acepta el certificado del
                # compilador con el ELF ligado por hash...
                rc, _o, err = run([self.verify, cert_r, src, exe])
                self.assertEqual(rc, 0, err)
                # ...y el del espec (sin destino: su hash es none).
                rc, _o, err = run([self.verify, cert_s, src])
                self.assertEqual(rc, 0, err)


class TestMutations(RustBase):
    def _prepare(self):
        src, exe, cert_r, rc, err = self.compile_rust(EXAMPLE)
        self.assertEqual(rc, 0, err)
        return src, exe, self.read(cert_r)

    def rejects_both(self, cert_text, src, exe, name):
        cert_p = self.write(name + ".cert", cert_text)
        rc, _o, _and = run([self.verify, cert_p, src, exe])
        self.assertEqual(rc, 1, f"{name}: tino-verify acepto")
        src_bytes = open(src, "rb").read()
        tgt_bytes = open(exe, "rb").read()
        self.assertIsNotNone(
            tino_verifier.verify(cert_text, src_bytes, tgt_bytes),
            f"{name}: el verificador del espec acepto")

    def test_weight_broken(self):
        src, exe, cert = self._prepare()
        self.assertIn("weights 1 1 0 0", cert)
        self.rejects_both(cert.replace("weights 1 1 0 0",
                                        "weights 1 2 0 0"),
                           src, exe, "peso")

    def test_rhs_hypothesis(self):
        src, exe, cert = self._prepare()
        ls = cert.splitlines()
        for i, ln in enumerate(ls):
            if ln.startswith("hyp "):
                j = ln.rindex(" <= ")
                ls[i] = ln[:j] + " <= " + str(int(ln[j + 4:]) + 1)
                break
        self.rejects_both("\n".join(ls) + "\n", src, exe, "rhs")

    def test_origin_changed(self):
        src, exe, cert = self._prepare()
        ls = cert.splitlines()
        hallada = False
        for i, ln in enumerate(ls):
            if ln.startswith("hyp interval:"):
                ls[i] = ln.replace("interval:", "fin:", 1)
                hallada = True
                break
        self.assertTrue(hallada)
        self.rejects_both("\n".join(ls) + "\n", src, exe, "origen")

    def test_meta_rhs(self):
        src, exe, cert = self._prepare()
        ls = cert.splitlines()
        for i, ln in enumerate(ls):
            if ln.startswith("goal "):
                j = ln.rindex(" <= ")
                ls[i] = ln[:j] + " <= " + str(int(ln[j + 4:]) + 1)
                break
        self.rejects_both("\n".join(ls) + "\n", src, exe, "meta")

    def test_context_path(self):
        src, exe, cert = self._prepare()
        self.assertIn("path g\n", cert)
        self.rejects_both(cert.replace("path g\n", "path main\n", 1),
                           src, exe, "ruta")

    def test_without_weights(self):
        src, exe, cert = self._prepare()
        ls = [ln for ln in cert.splitlines()
              if not ln.startswith("weights ")]
        self.rejects_both("\n".join(ls) + "\n", src, exe, "sinw")

    def test_entry_deleted(self):
        src, exe, cert = self._prepare()
        broken = drop_entries(cert, lambda b: b.startswith("site call f"))
        self.rejects_both(broken, src, exe, "borrada")

    def test_source_tampered(self):
        src, exe, cert = self._prepare()
        cert_p = self.write("ok.cert", cert)
        bad = self.write("mala.tino",
                             open(src, "rb").read() + b" ")
        rc, _o, _and = run([self.verify, cert_p, bad, exe])
        self.assertEqual(rc, 1)
        self.assertIsNotNone(tino_verifier.verify(
            cert, open(bad, "rb").read(), open(exe, "rb").read()))

    def test_target_tampered(self):
        src, exe, cert = self._prepare()
        cert_p = self.write("ok.cert", cert)
        bad = bytearray(open(exe, "rb").read())
        bad[100] ^= 0xFF
        exe_bad = self.write("exe-malo", bytes(bad))
        rc, _o, err = run([self.verify, cert_p, src, exe_bad])
        self.assertEqual(rc, 1)
        self.assertIn("target hash mismatch", err)
        self.assertIsNotNone(tino_verifier.verify(
            cert, open(src, "rb").read(), bytes(bad)))

    def test_site_without_coverage(self):
        # Sin ninguna entrada para un sitio, la razon es la de la
        # seccion 5 del RFC para sitios sin bloque.
        src, exe, cert = self._prepare()
        broken = drop_entries(cert, lambda b: b.startswith("site call f"))
        cert_p = self.write("sin-cobertura.cert", broken)
        rc, _o, err = run([self.verify, cert_p, src, exe])
        self.assertEqual(rc, 1)
        self.assertIn("is not covered", err)
        razon = tino_verifier.verify(
            broken, open(src, "rb").read(), open(exe, "rb").read())
        self.assertIsNotNone(razon)
        self.assertIn("is not covered", razon)

    def test_finproof_bare(self):
        src, exe, cert_r, rc, err = self.compile_rust(FINPROOF)
        self.assertEqual(rc, 0, err)
        cert = self.read(cert_r)
        self.assertIn("site finproof", cert)
        broken = drop_entries(cert,
                            lambda b: b.startswith("site finproof"))
        self.rejects_both(broken, src, exe, "finproof")


class TestCLI(RustBase):
    def test_run_example(self):
        src = self.write("ejemplo.tino", EXAMPLE)
        rc, out, err = run([self.tino, "run", src])
        self.assertEqual((rc, out), (0, "1\n"), err)
        rc, out, _err = run([self.tino, "run", src, "arg1", "arg2"])
        self.assertEqual((rc, out), (0, "1\n"))

    def test_run_static_not_executes(self):
        src = self.write("estatico.tino", STATIC)
        rc, out, err = run([self.tino, "run", src])
        self.assertEqual(rc, 2)
        self.assertEqual(out, "")

    def test_verify_cli(self):
        src, exe, cert_r, rc, err = self.compile_rust(EXAMPLE)
        self.assertEqual(rc, 0, err)
        rc, _o, _and = run([self.tino, "verify", cert_r, src, exe])
        self.assertEqual(rc, 0)
        bad = self.write(
            "malo.cert",
            self.read(cert_r).replace("source-sha256 ", "source-sha256 0"))
        rc, out, err = run([self.tino, "verify", bad, src, exe])
        self.assertEqual(rc, 1)
        self.assertEqual(out, "")
        self.assertIn("certificate does not verify", err)

    def test_install_and_launcher(self):
        src = self.write("ejemplo.tino", EXAMPLE)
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
        app_bad = self.write("app-malo", bytes(datos))
        os.chmod(app_bad, 0o755)
        rc, out, err = run([app_bad], cwd=self.tmp, env=env)
        self.assertEqual(rc, 1)
        self.assertEqual(out, "")
        self.assertIn("target hash mismatch", err)


if __name__ == "__main__":
    unittest.main()
