"""Pruebas de regresion de la caza de bugs (tickets T-0007 y T-0008).

El interprete de referencia es el oraculo: ningun error de usuario debe
llegar como traceback de Python ni como RecursionError desnudo.
"""
import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "..", "reference"))
import tino_spec as ts  # noqa: E402


def correr(src):
    """(salidas, estaticos_renderizados, codigo) via run_source."""
    outs, statics, _rt, code = ts.run_source(src, "prog.tino")
    return outs, statics, code


class TestEscapeBytesInvalido(unittest.TestCase):
    """T-0007: \\xZZ y familia son error estatico limpio, nunca traceback."""

    def test_escapes_malos(self):
        for lit in [r'b"\xZZ"', r'b"\x"', r'b"\x1"', r'b"\xg1"', r'b"\x1g"']:
            with self.subTest(literal=lit):
                _outs, statics, code = correr(
                    "main(): none\n    b: Bytes = %s\n    print(b)\n" % lit)
                self.assertEqual(code, 2)
                self.assertTrue(statics[0].startswith("error: bad escape"),
                                statics[0][:200])

    def test_escape_bueno_sigue_valido(self):
        outs, _statics, code = correr(
            'main(): none\n    b: Bytes = b"\\x41\\x7a"\n    print(b)\n')
        self.assertEqual(code, 0)
        self.assertEqual(outs, ['b"Az"'])

    def test_hex_en_texto_sigue_valido(self):
        outs, _statics, code = correr('main(): none\n    print("a\\x41b")\n')
        self.assertEqual(code, 0)
        self.assertEqual(outs, ['"aAb"'])


class TestProfundidadParser(unittest.TestCase):
    """T-0008: anidamiento extremo = error estatico acotado, no crash."""

    def test_parentesis_10000(self):
        src = ("main(): none\n    x: Int = " + "("*10000 + "1" +
               ")"*10000 + "\n    print(x)\n")
        _outs, statics, code = correr(src)
        self.assertEqual(code, 2)
        self.assertTrue(
            statics[0].startswith("error: expression too deeply nested"),
            statics[0][:200])

    def test_lista_5000(self):
        src = "main(): none\n    print(" + "["*5000 + "1" + "]"*5000 + ")\n"
        _outs, statics, code = correr(src)
        self.assertEqual(code, 2)
        self.assertTrue(
            statics[0].startswith("error: expression too deeply nested"),
            statics[0][:200])

    def test_cadena_not_5000(self):
        src = "main(): none\n    print(" + "not "*5000 + "true)\n"
        _outs, statics, code = correr(src)
        self.assertEqual(code, 2)
        self.assertTrue(
            statics[0].startswith("error: expression too deeply nested"),
            statics[0][:200])

    def test_tipo_10000(self):
        src = ("main(): none\n    x: " + "["*10000 + "Int" + "]"*10000 +
               " = []\n    print(1)\n")
        _outs, statics, code = correr(src)
        self.assertEqual(code, 2)
        self.assertTrue(statics[0].startswith("error: type too deeply nested"),
                        statics[0][:200])

    def test_300_niveles_sigue_valido(self):
        src = ("main(): none\n    x: Int = " + "("*300 + "1" + ")"*300 +
               "\n    print(x)\n")
        outs, _statics, code = correr(src)
        self.assertEqual(code, 0)
        self.assertEqual(outs, ["1"])


def correr_todo(src):
    """(salidas, estaticos, runtime, codigo) via run_source."""
    return ts.run_source(src, "prog.tino")


SPEC = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..",
                    "reference", "tino_spec.py")


class TestSombraBloque(unittest.TestCase):
    """T-0017: sombrear en un bloque anidado no se fuga al exterior
    (RFC 0003, seccion 3); el espec restauraba mal el entorno."""

    def test_sombra_restaura(self):
        outs, _st, _rt, code = correr_todo(
            "main(): none\n    x: Int = 1\n    if true\n"
            "        x: Int = 2\n        print(x)\n    print(x)\n")
        self.assertEqual(code, 0)
        self.assertEqual(outs, ["2", "1"])

    def test_sombra_en_bucle_no_se_fuga(self):
        outs, _st, _rt, code = correr_todo(
            "main(): none\n    x: Int = 1\n    i: Int = 0\n"
            "    while i < 2\n        x: Int = 9\n        print(x)\n"
            "        i = i + 1\n    print(x)\n")
        self.assertEqual(code, 0)
        self.assertEqual(outs, ["9", "9", "1"])


class TestNegacionOverflow(unittest.TestCase):
    """T-0012: -INT64_MIN es overflow de runtime, no un bigint."""

    def test_neg_intmin(self):
        _outs, _st, rt, code = correr_todo(
            "main(): none\n    m: Int = -9223372036854775807 - 1\n"
            "    print(-m)\n")
        self.assertEqual(code, 1)
        self.assertEqual(
            rt, ["error: overflow: -(-9223372036854775808) "
                 "does not fit Int64 (line 3)"])


class TestCliEspec(unittest.TestCase):
    """T-0016: la CLI del espec nunca muestra un traceback."""

    def _cli(self, *args):
        import subprocess
        q = subprocess.run([sys.executable, SPEC, *args],
                           capture_output=True, timeout=30)
        return (q.returncode,
                q.stdout.decode("utf-8", "replace"),
                q.stderr.decode("utf-8", "replace"))

    def test_help(self):
        for flag in ["--help", "-h", "help"]:
            with self.subTest(flag=flag):
                rc, out, err = self._cli(flag)
                self.assertEqual(rc, 0)
                self.assertTrue(out.startswith("usage: tino_spec.py"), out)
                self.assertEqual(err, "")

    def test_rutas_imposibles_sin_traceback(self):
        import tempfile
        with tempfile.TemporaryDirectory() as td:
            for args in [["no-existe.tino"], ["-"], ["--version"], [td],
                         ["a.tino", "b.tino"]]:
                with self.subTest(args=args):
                    rc, out, err = self._cli(*args)
                    self.assertEqual(rc, 2, (rc, out, err))
                    self.assertNotIn("Traceback", err)
                    self.assertEqual(out, "")

    def test_autoimportacion_deduplica(self):
        """T-0018: `use` del propio archivo es el mismo modulo."""
        import subprocess
        import tempfile
        with tempfile.TemporaryDirectory() as td:
            p = os.path.join(td, "main.tino")
            with open(p, "w", encoding="utf-8") as fh:
                fh.write('use "main.tino"\nmain(): none\n    print(1)\n')
            cert = os.path.join(td, "c.cert")
            q = subprocess.run([sys.executable, SPEC, p,
                                "--emit-cert", cert],
                               capture_output=True, timeout=30)
            self.assertEqual(q.returncode, 0, q.stderr)
            self.assertEqual(q.stdout, b"1\n")
            with open(cert, encoding="utf-8") as fh:
                self.assertEqual(fh.readline().strip(), "TINO-CERT-1")


class TestReservadasYPrincipio(unittest.TestCase):
    """T-0004: la tesis y el RFC 0001 dicen la cifra real (30)."""

    def test_reserved_son_30(self):
        sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "..", "reference"))
        import tino_spec as _ts
        self.assertEqual(len(_ts.RESERVED), 30)

    def test_tesis_dice_30(self):
        for nombre, frase in [("thesis.tex", "30 palabras reservadas"),
                              ("thesis-en.tex", "30 reserved words")]:
            with self.subTest(archivo=nombre):
                ruta = os.path.join(os.path.dirname(__file__), "..", "..", "research", nombre)
                with open(ruta, encoding="utf-8") as fh:
                    texto = fh.read()
                self.assertIn(frase, texto)
                self.assertNotIn("16 palabras reservadas", texto)
                self.assertNotIn("16 reserved words", texto)


if __name__ == "__main__":
    unittest.main()
