#!/usr/bin/env python3
"""Pruebas del intérprete de referencia contra los criterios del RFC 0002."""
import os
import sys
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "..", "reference"))

import tino_spec  # noqa: E402


def run(src):
    return tino_spec.run_source(src, "prog.tino")


class TestRFC0002(unittest.TestCase):
    def test_arithmetic_basic(self):
        res, st, rt, code = run("1 + 2 * 3")
        self.assertEqual(code, 0)
        self.assertEqual(res, ["7"])

    def test_precedence_and_parentheses(self):
        res, st, rt, code = run("(1 + 2) * 3")
        self.assertEqual(res, ["9"])

    def test_limits_of_range(self):
        src = "0 in 0..150\n150 in 0..150\n151 in 0..150"
        res, st, rt, code = run(src)
        self.assertEqual(code, 0, (st, rt))
        self.assertEqual(res, ["true", "true", "false"])

    def test_bytes(self):
        # el RFC 0002 (seccion 5) da len para [T], Text y [K: V], no para Bytes
        res, st, rt, code = run('b"hola" in Bytes\nb"hola" in Text')
        self.assertEqual(code, 0, (st, rt))
        self.assertEqual(res, ["true", "false"])

    def test_text_concat(self):
        res, st, rt, code = run('"hola" + " mundo"')
        self.assertEqual(res, ['"hola mundo"'])

    def test_booleanos(self):
        res, st, rt, code = run("true and false or not false")
        self.assertEqual(res, ["true"])

    def test_inequality(self):
        res, st, rt, code = run("3 <> 4")
        self.assertEqual(res, ["true"])

    def test_symbol_equal_not(self):
        res, st, rt, code = run("3 != 4")
        self.assertEqual(code, 2)
        self.assertIn('unknown symbol "!="', st[0])
        self.assertIn('"<>"', st[0])

    def test_range_as_type(self):
        res, st, rt, code = run("30 in 0..150")
        self.assertEqual(res, ["true"])
        res, st, rt, code = run("300 in 0..150")
        self.assertEqual(res, ["false"])

    def test_comprehension_where(self):
        src = "Even = n: Int where n % 2 == 0\n4 in Even\n5 in Even"
        res, st, rt, code = run(src)
        self.assertEqual(code, 0)
        self.assertEqual(res, ["true", "false"])

    def test_union_of_variants(self):
        # un atomo vale solo si aparece en alguna union; Rojo existe en Extra
        src = ("Color = Red | Verde | Azul\nExtra = Red | Rojo\n"
               "Red in Color\nVerde in Color\nRojo in Color")
        res, st, rt, code = run(src)
        self.assertEqual(code, 0, (st, rt))
        self.assertEqual(res, ["true", "true", "false"])

    def test_nothing_optional(self):
        res, st, rt, code = run("none")
        self.assertEqual(res, ["none"])

    def test_map_absence_and_fallback(self):
        src = 'm = ["ana": 10]\nm["luis"]\nm["luis"] or 0\nm["ana"]'
        # sin asignacion en el 0002: mapa literal directo
        src = '["ana": 10]["luis"]\n["ana": 10]["luis"] or 0\n["ana": 10]["ana"]'
        res, st, rt, code = run(src)
        self.assertEqual(code, 0, (st, rt))
        self.assertEqual(res, ["none", "0", "10"])

    def test_index_of_list_ok(self):
        res, st, rt, code = run("[10, 20, 30][1]")
        self.assertEqual(res, ["20"])

    def test_index_outside_of_range(self):
        res, st, rt, code = run("[1, 2, 3][7]")
        self.assertEqual(code, 1)
        self.assertIn("index 7 out of range for list of length 3 (line 1)", rt[0])

    def test_index_negative(self):
        res, st, rt, code = run("[10, 20, 30][-1]")
        self.assertEqual(res, ["30"])

    def test_overflow_integer(self):
        # 100+100: los literales [100,100] caben en Int8; 200 no cabe (seccion 9)
        res, st, rt, code = run("100 + 100")
        self.assertEqual(code, 1, (st, rt))
        self.assertIn("overflow: 100 + 100 does not fit Int8", rt[0])

    def test_division_between_zero(self):
        res, st, rt, code = run("1 / 0")
        self.assertEqual(code, 1)
        self.assertIn("division by zero (line 1)", rt[0])

    def test_real_inf_is_defined(self):
        res, st, rt, code = run("1.0 / 0.0")
        self.assertEqual(code, 0, (st, rt))
        self.assertEqual(res, ["inf"])

    def test_struct_constructor(self):
        src = "Punto = (x: Real, y: Real)\nPunto(x: 1.5, y: 2.5)"
        res, st, rt, code = run(src)
        self.assertEqual(code, 0, (st, rt))
        self.assertEqual(res, ["Punto(x: 1.5, y: 2.5)"])

    def test_struct_field(self):
        src = "Punto = (x: Real, y: Real)\nPunto(x: 1.5, y: 2.5).x"
        res, st, rt, code = run(src)
        self.assertEqual(res, ["1.5"])

    def test_guard_in_predicate(self):
        # [3,3] no se puede demostrar dentro de Even -> guarda en ejecucion (Check)
        src = "Even = n: Int where n % 2 == 0\nC = (a: Even)\nC(a: 3)"
        res, st, rt, code = run(src)
        self.assertEqual(code, 1, (st, rt))
        self.assertIn("value 3 does not fit Even", rt[0])

    def test_constant_outside_of_range_is_static(self):
        # la seccion 7: constante fuera de rango constante la mata el demostrador
        src = "Age = 0..150\nC = (a: Age)\nC(a: 300)"
        res, st, rt, code = run(src)
        self.assertEqual(code, 2, (st, rt))
        self.assertIn("cannot be a value of Age", st[0])

    def test_disjoint_error_static(self):
        src = 'Age = 0..150\nC = (a: Age)\nC(a: "hola")'
        res, st, rt, code = run(src)
        self.assertEqual(code, 2)
        self.assertIn("cannot be a value of Age", st[0])
        self.assertIn("share no value", st[0])

    def test_reserved_0003(self):
        # 0002 §1: las 16 palabras del 0001 §3 se reservan ya
        for w in ("if", "each", "while", "loop", "return", "stop", "skip",
                  "change", "cases", "other", "else"):
            _res, st, _rt, code = run(f"{w} = Int")
            self.assertEqual(code, 2, w)
            self.assertEqual(len(st), 1, w)
            self.assertIn(f"'{w}' is a reserved name", st[0])

    def test_reserved_as_name(self):
        res, st, rt, code = run("true = Int")
        self.assertEqual(code, 2)
        self.assertIn("'true' is a reserved name", st[0])

    def test_identifier_not_ascii(self):
        res, st, rt, code = run("edad\u00e1 = 3")
        self.assertEqual(code, 2)
        self.assertIn("identifiers must be ASCII", st[0])

    def test_several_errors_in_a_run(self):
        src = "1 + true\n\"a\" - 1\nfalse + 1"
        res, st, rt, code = run(src)
        self.assertEqual(code, 2)
        self.assertGreaterEqual(len(st), 3, st)

    def test_size_proven(self):
        aliases = {}
        age = {"k": "range", "lo": 0, "hi": 150, "closed": True}
        bits, name, lo, hi, _ = tino_spec.choose_size(age, aliases)
        self.assertEqual(name, "UInt8")
        big = {"k": "range", "lo": -10**12, "hi": 10**12, "closed": True}
        self.assertEqual(tino_spec.choose_size(big, aliases)[1], "Int64")

    def test_utf8_invalid_in_source(self):
        res, st, rt, code = run(b'# comentario\n"x" + \xff\n')
        self.assertEqual(code, 2)
        self.assertIn("not valid UTF-8", st[0])

    def test_long_list(self):
        src = "[" + ", ".join(str(i) for i in range(50)) + "].len"
        res, st, rt, code = run(src)
        self.assertEqual(res, ["50"])

    def test_union_as_type_of_list(self):
        src = 'Color = Red | Verde\n[Red, Verde, Red].len'
        res, st, rt, code = run(src)
        self.assertEqual(code, 0, (st, rt))
        self.assertEqual(res, ["3"])

    def test_atoms_as_values(self):
        src = "Color = Red | Verde\nRed"
        res, st, rt, code = run(src)
        self.assertEqual(res, ["Red"])

    def test_comparison_of_text(self):
        res, st, rt, code = run('"a" < "b"')
        self.assertEqual(res, ["true"])

    def test_integer_in_real(self):
        # incrustacion Int -> Real (seccion 5)
        res, st, rt, code = run("1 + 2.5")
        self.assertEqual(res, ["3.5"])


if __name__ == "__main__":
    unittest.main(verbosity=2)
