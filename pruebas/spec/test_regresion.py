"""Pruebas de regresion de la caza de bugs (tickets T-0007 y T-0008).

El interprete de referencia es el oraculo: ningun error de usuario debe
llegar como traceback de Python ni como RecursionError desnudo.
"""
import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "..", "spec"))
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


if __name__ == "__main__":
    unittest.main()
