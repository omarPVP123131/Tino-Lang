"""Pruebas de regresion de la caza de bugs, lado compilador (Rust).

Tickets: T-0002 (impresion de listas), T-0005 (.len Unicode),
T-0006 (literal entero fuera de rango), T-0009 (diagnosticos),
T-0010 (--help), T-0008 (profundidad del parser).
"""
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from test_0008_rust import RustBase, SPEC, run  # noqa: E402


LISTAS = [
    ("lista_var_int", {"main.tino":
     "main(): none\n    xs: [Int] = [1, 2, 3]\n    print(xs)\n"}),
    ("lista_var_text", {"main.tino":
     "main(): none\n    xs: [Text] = [\"a\", \"b\"]\n    print(xs)\n"}),
    ("lista_var_anidada", {"main.tino":
     "main(): none\n    xs: [[Int]] = [[1, 2], [3]]\n    print(xs)\n"}),
    ("lista_push", {"main.tino":
     "main(): none\n    xs: [Int] = []\n    xs = push(xs, 7)\n"
     "    xs = push(xs, 8)\n    print(xs)\n"}),
    ("lista_param", {"main.tino":
     "f(v: [Int]): none\n    print(v)\nmain(): none\n    f([4, 5])\n"}),
    ("lista_structs", {"main.tino":
     "Punto = (x: Int, y: Int)\nmain(): none\n"
     "    print([Punto(x: 1, y: 2), Punto(x: 3, y: 4)])\n"}),
    ("struct_campo_lista", {"main.tino":
     "Punto = (cs: [Int], tag: Text)\nmain(): none\n"
     "    p: Punto = Punto(cs: [1, 2], tag: \"t\")\n    print(p)\n"}),
    ("struct_campo_texto", {"main.tino":
     "Punto = (nombre: Text, x: Int)\nmain(): none\n"
     "    p: Punto = Punto(nombre: \"casa\", x: 3)\n    print(p)\n"}),
    ("lista_vacia_var", {"main.tino":
     "main(): none\n    xs: [Int] = []\n    print(xs)\n"}),
    ("lista_bytes_var", {"main.tino":
     "main(): none\n    xs: [Bytes] = [b\"a\", b\"b\"]\n    print(xs)\n"}),
    ("lista_bool_var", {"main.tino":
     "main(): none\n    xs: [Bool] = [true, false]\n    print(xs)\n"}),
    ("lista_literal_mixta", {"main.tino":
     "main(): none\n    print([1, \"a\", true, b\"z\"])\n"}),
    ("lista_literal_anidada", {"main.tino":
     "main(): none\n    print([[1, 2], [3]])\n"}),
]


class TestListasYLen(RustBase):
    def test_listas_imprimen_igual(self):
        for nombre, archivos in LISTAS:
            with self.subTest(programa=nombre):
                _src, _exe, _cert, tupla_c, tupla_s = \
                    self.correr_ambos(archivos)
                self.assertEqual(tupla_c, tupla_s)

    def test_len_texto_cuenta_puntos_de_codigo(self):
        _src, _exe, _cert, tupla_c, tupla_s = self.correr_ambos({"main.tino":
            "main(): none\n"
            "    print(\"áéí\".len)\n"
            "    print(\"😀xy\".len)\n"
            "    s: Text = \"á😀z\"\n"
            "    print(s.len)\n"
            "    print(text(b\"\\xc3\\xa9\").len)\n"})
        self.assertEqual(tupla_c, tupla_s)
        self.assertEqual(tupla_c[1], "3\n3\n3\n1\n")


class TestDiagnosticosCompletos(RustBase):
    """El stderr completo (no solo la primera linea) coincide."""

    def _ambos_err(self, archivos):
        src, _exe, _cert, rc_c, err_c = self.compilar(archivos)
        rc_s, _out_s, err_s = run([sys.executable, SPEC, src])
        return rc_c, err_c, rc_s, err_s

    def test_escape_invalido(self):
        rc_c, err_c, rc_s, err_s = self._ambos_err({"main.tino":
            "main(): none\n    b: Bytes = b\"\\xZZ\"\n    print(b)\n"})
        self.assertEqual((rc_c, rc_s), (2, 2))
        self.assertEqual(err_c, err_s)

    def test_print_fn_lleva_help(self):
        rc_c, err_c, rc_s, err_s = self._ambos_err({"main.tino":
            "doble(x: Int): Int\n    return x * 2\n"
            "main(): none\n    print(doble)\n"})
        self.assertEqual((rc_c, rc_s), (2, 2))
        self.assertEqual(err_c, err_s)
        self.assertIn("= help: call it first or pass a value", err_c)

    def test_captura_lineal(self):
        rc_c, err_c, rc_s, err_s = self._ambos_err({"main.tino":
            "main(): none\n    s: Shared(Int) = shared(1)\n"
            "    f = (n: Int): none\n        print(get(s) + n)\n    f(2)\n"})
        self.assertEqual((rc_c, rc_s), (2, 2))
        self.assertEqual(err_c, err_s)


class TestRechazosHonestos(RustBase):
    """Sin tags en runtime, imprimir uniones/Any/funciones en listas es
    un error estatico declarado (nunca un puntero impreso). El espec
    si los imprime: brecha registrada en T-0002."""

    def _rechaza(self, archivos, primera):
        src, exe, _cert, rc, err = self.compilar(archivos)
        self.assertEqual(rc, 2, err)
        self.assertFalse(os.path.exists(exe))
        self.assertTrue(err.splitlines()[0].startswith(primera), err[:300])
        rc_s, _o, _e = run([sys.executable, SPEC, src])
        self.assertEqual(rc_s, 0)  # el espec si lo ejecuta hoy

    def test_union(self):
        self._rechaza({"main.tino":
            "main(): none\n    x: Int | Text = \"a\"\n    print(x)\n"},
            "error: the compiler cannot print a value of type")

    def test_any_lista(self):
        self._rechaza({"main.tino":
            "main(): none\n    xs: [Any] = [1, \"a\"]\n    print(xs)\n"},
            "error: the compiler cannot print a value of type")

    def test_fn_en_lista(self):
        self._rechaza({"main.tino":
            "doble(n: Int): Int\n    return n * 2\n"
            "main(): none\n    print([doble])\n"},
            "error: the compiler cannot print a value of type")


class TestLiteralesYProfundidad(RustBase):
    def test_literal_fuera_de_rango(self):
        for lit in ["999999999999999999999999999999999999999999",
                    "9223372036854775808", "-9223372036854775808"]:
            with self.subTest(literal=lit[:20]):
                _src, _exe, _c, rc, err = self.compilar({"main.tino":
                    "main(): none\n    print(%s)\n" % lit})
                self.assertEqual(rc, 2, err)
                self.assertTrue(err.startswith(
                    "error: integer literal out of range"), err[:300])

    def test_literal_en_rango_sigue(self):
        _src, _exe, _c, tupla_c, tupla_s = self.correr_ambos({"main.tino":
            "main(): none\n    print(9223372036854775806)\n"})
        self.assertEqual(tupla_c, tupla_s)

    def test_profundidad_ambos_error_limpio(self):
        for nombre, src_text in [
                ("parens", "main(): none\n    x: Int = " + "("*10000 +
                 "1" + ")"*10000 + "\n    print(x)\n"),
                ("lista", "main(): none\n    print(" + "["*5000 + "1" +
                 "]"*5000 + ")\n")]:
            with self.subTest(caso=nombre):
                src, _exe, _c, rc_c, err_c = self.compilar(
                    {"main.tino": src_text})
                self.assertEqual(rc_c, 2, err_c[:300])
                rc_s, _o, err_s = run([sys.executable, SPEC, src])
                self.assertEqual(rc_s, 2)
                self.assertEqual(err_c.splitlines()[0],
                                 err_s.splitlines()[0])

    def test_300_niveles_paridad(self):
        _src, _exe, _c, tupla_c, tupla_s = self.correr_ambos({"main.tino":
            "main(): none\n    x: Int = " + "("*300 + "1" + ")"*300 +
            "\n    print(x)\n"})
        self.assertEqual(tupla_c, tupla_s)


class TestAyuda(RustBase):
    def test_help(self):
        for flag in ["--help", "-h", "help"]:
            with self.subTest(flag=flag):
                rc, out, _err = run([self.tino, flag])
                self.assertEqual(rc, 0)
                self.assertTrue(out.startswith("usage: tino"), out[:200])

    def test_sin_argumentos(self):
        rc, _out, err = run([self.tino])
        self.assertEqual(rc, 2)
        self.assertTrue(err.startswith("usage: tino"), err[:200])


if __name__ == "__main__":
    unittest.main()
