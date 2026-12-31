#!/usr/bin/env python3
"""Pruebas del intérprete de referencia contra los criterios del RFC 0003
(funciones, control y errores)."""
import os
import sys
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "..", "reference"))

import tino_spec  # noqa: E402


def run(src):
    return tino_spec.run_source(src, "prog.tino")


class TestFunciones(unittest.TestCase):
    def test_recursion(self):
        res, st, rt, code = run("""
main()
    print(fact(10))

fact(n: Int): Int
    if n <= 1
        1
    else
        n * fact(n - 1)
""")
        self.assertEqual((code, res), (0, ["3628800"]))

    def test_referencia_hacia_adelante(self):
        res, st, rt, code = run("""
main()
    print(a())

a(): Int
    b()

b(): Int
    7
""")
        self.assertEqual((code, res), (0, ["7"]))

    def test_retorno_por_ultimo_valor(self):
        res, st, rt, code = run("""
main()
    print(doble(4))

doble(n: Int): Int
    n * 2
""")
        self.assertEqual((code, res), (0, ["8"]))

    def test_return_explicito(self):
        res, st, rt, code = run("""
main()
    print(signo(-5))

signo(n: Int): Int
    if n < 0
        return -1
    if n > 0
        return 1
    0
""")
        self.assertEqual((code, res), (0, ["-1"]))

    def test_retorno_subconjunto_demostrado(self):
        res, st, rt, code = run("""
Age = 0..150
main()
    print(edad())

edad(): Age
    30
""")
        self.assertEqual((code, res), (0, ["30"]))

    def test_retorno_subconjunto_con_guarda(self):
        # no demostrable en estatico: la guarda falla al correr (0002 s6)
        res, st, rt, code = run("""
Age = 0..150
main()
    print(edad())

edad(): Age
    x: Int = 300
    x
""")
        self.assertEqual(code, 1)
        self.assertIn("value 300 does not fit Age", rt[0])

    def test_retorno_no_cabe_es_error_estatico(self):
        res, st, rt, code = run("""
Age = 0..150
main()
    print(edad())

edad(): Age
    300
""")
        self.assertEqual(code, 2)
        self.assertIn("300..300 cannot be a value of Age", st[0])

    def test_si_sin_else_como_ultimo_no_compila(self):
        res, st, rt, code = run("""
main()
    print(f())

f(): Int
    if 1 == 1
        1
""")
        self.assertEqual(code, 2)
        self.assertIn("none cannot be a value of Int", st[0])

    def test_main_sin_argumentos(self):
        res, st, rt, code = run("""
main(x: Int)
    print(x)
""")
        self.assertEqual(code, 2)
        self.assertIn("main must take no arguments", st[0])

    def test_main_retorna_none(self):
        res, st, rt, code = run("""
main(): Int
    1
""")
        self.assertEqual(code, 2)
        self.assertIn("main must return none", st[0])

    def test_funcion_duplicada(self):
        res, st, rt, code = run("""
f(): Int
    1
f(): Int
    2
main()
    print(f())
""")
        self.assertEqual(code, 2)
        self.assertIn("function 'f' is already defined", st[0])

    def test_aridad(self):
        res, st, rt, code = run("""
main()
    print(f(1, 2, 3))

f(a: Int, b: Int): Int
    a + b
""")
        self.assertEqual(code, 2)
        self.assertIn(
            "wrong number of arguments for 'f': expected 2, found 3", st[0])

    def test_no_se_puede_llamar_a_un_valor(self):
        res, st, rt, code = run("""
main()
    x = 3
    print(x(1))
""")
        self.assertEqual(code, 2)
        self.assertIn("cannot call a value of type Int", st[0])

    def test_funciones_no_se_comparan(self):
        res, st, rt, code = run("""
main()
    print(f == f)

f(): Int
    1
""")
        self.assertEqual(code, 2)
        self.assertIn("functions cannot be compared", st[0])

    def test_funcion_anidada_no(self):
        res, st, rt, code = run("""
main()
    g(): Int
        1
""")
        self.assertEqual(code, 2)
        self.assertIn("nested function declarations are not allowed", st[0])

    def test_declaracion_en_nivel_superior(self):
        res, st, rt, code = run("""
x: Int = 3
main()
    print(x)
""")
        self.assertEqual(code, 2)
        self.assertIn("variable declaration outside of a function", st[0])

    def test_programa_con_main_y_expresiones(self):
        res, st, rt, code = run("""
main()
    print(1)
2 + 2
""")
        self.assertEqual(code, 2)
        self.assertIn(
            "program has top-level expressions and 'main'", st[0])


class TestChange(unittest.TestCase):
    def test_escritura_que_vuelve(self):
        res, st, rt, code = run("""
main()
    n = 5
    inc(change n)
    print(n)

inc(change n: Int): Int
    n = n + 1
    n
""")
        self.assertEqual((code, res), (0, ["6"]))

    def test_sin_change_no_vuelve(self):
        # el permiso se concede en la firma Y en la llamada: sin el
        # 'change' de la llamada la escritura no vuelve al llamador
        res, st, rt, code = run("""
main()
    n = 5
    inc(n)
    print(n)

inc(change n: Int): Int
    n = n + 1
    n
""")
        self.assertEqual((code, res), (0, ["5"]))

    def test_parametro_inmutable(self):
        res, st, rt, code = run("""
main()
    print(f(1))

f(x: Int): Int
    x = 1
    x
""")
        self.assertEqual(code, 2)
        self.assertIn("cannot assign to immutable parameter 'x'", st[0])
        self.assertIn("declare it as 'change x: T'", st[0])

    def test_argumento_change_no_variable(self):
        res, st, rt, code = run("""
main()
    f(change 3)

f(change a: Int): Int
    a
""")
        self.assertEqual(code, 2)
        self.assertIn("'change' argument must be a variable", st[0])

    def test_change_dos_veces(self):
        res, st, rt, code = run("""
main()
    n = 1
    f(change n, change n)

f(change a: Int, change b: Int): Int
    a + b
""")
        self.assertEqual(code, 2)
        self.assertIn("variable 'n' passed with 'change' twice", st[0])

    def test_variable_de_bucle_inmutable(self):
        res, st, rt, code = run("""
main()
    each x in [1, 2]
        x = 5
""")
        self.assertEqual(code, 2)
        self.assertIn("cannot assign to loop variable 'x'", st[0])

    def test_change_a_parametro_sin_change(self):
        res, st, rt, code = run("""
main()
    n = 1
    f(change n)

f(a: Int): Int
    a
""")
        self.assertEqual(code, 2)
        self.assertIn(
            "cannot pass 'change' to parameter 'a': it is not declared "
            "with 'change'", st[0])

    def test_change_sobre_variable_inmutable_del_llamador(self):
        res, st, rt, code = run("""
main()
    g(1)

g(p: Int)
    f(change p)

f(change a: Int)
    a = a + 1
""")
        self.assertEqual(code, 2)
        self.assertIn("variable 'p' cannot be passed with 'change'", st[0])


class TestControl(unittest.TestCase):
    def test_each_con_stop_y_skip(self):
        res, st, rt, code = run("""
main()
    total = 0
    each x in [1, 2, 3, 4]
        if x == 3
            skip
        if x == 4
            stop
        total = total + x
    print(total)
""")
        self.assertEqual((code, res), (0, ["3"]))

    def test_while(self):
        res, st, rt, code = run("""
main()
    i = 0
    while i < 3
        i = i + 1
    print(i)
""")
        self.assertEqual((code, res), (0, ["3"]))

    def test_loop_con_stop(self):
        res, st, rt, code = run("""
main()
    i = 0
    loop
        i = i + 1
        if i == 5
            stop
    print(i)
""")
        self.assertEqual((code, res), (0, ["5"]))

    def test_stop_y_skip_anidados(self):
        res, st, rt, code = run("""
main()
    out = 0
    each x in [1, 2]
        each y in [10, 20]
            if y == 20
                skip
            if x == 2
                stop
            out = out + 1
    print(out)
""")
        # stop sale del bucle mas interno: 1 (x=1) + 0 (x=2 corta) = 1
        self.assertEqual((code, res), (0, ["1"]))

    def test_stop_fuera_de_bucle(self):
        res, st, rt, code = run("""
main()
    stop
""")
        self.assertEqual(code, 2)
        self.assertIn("'stop' outside of a loop", st[0])

    def test_return_fuera_de_funcion(self):
        res, st, rt, code = run("""
return 1
""")
        self.assertEqual(code, 2)
        self.assertIn("'return' outside of a function", st[0])

    def test_if_valor(self):
        res, st, rt, code = run("""
main()
    ages = [10, 20]
    r = if ages.len > 2
            1
    else
            2
    print(r)
""")
        self.assertEqual((code, res), (0, ["2"]))

    def test_if_valor_sin_else(self):
        res, st, rt, code = run("""
main()
    r = if 1 == 1
            1
""")
        self.assertEqual(code, 2)
        self.assertIn("needs an 'else' branch", st[0])

    def test_condicion_no_bool(self):
        res, st, rt, code = run("""
main()
    if 3
        print(1)
""")
        self.assertEqual(code, 2)
        self.assertIn("'if' needs a Bool condition", st[0])

    def test_cada_sentencia_en_su_linea(self):
        res, st, rt, code = run("""
main()
    x = 1 y = 2
""")
        self.assertEqual(code, 2)
        self.assertIn("expected end of line", st[0])


class TestCases(unittest.TestCase):
    def test_variantes(self):
        res, st, rt, code = run("""
Color = Red | Blue | Green
main()
    print(m(Red))
    print(m(Blue))
    print(m(Green))

m(c: Color): Text
    cases c
        Red
            "r"
        Blue
            "b"
        other
            "g"
""")
        self.assertEqual((code, res), (0, ['"r"', '"b"', '"g"']))

    def test_bool_sin_other(self):
        res, st, rt, code = run("""
main()
    print(t(true))
    print(t(false))

t(b: Bool): Text
    cases b
        true
            "si"
        false
            "no"
""")
        self.assertEqual((code, res), (0, ['"si"', '"no"']))

    def test_int_con_other(self):
        res, st, rt, code = run("""
main()
    print(n(1))
    print(n(9))

n(x: Int): Text
    cases x
        1
            "uno"
        other
            "otro"
""")
        self.assertEqual((code, res), (0, ['"uno"', '"otro"']))

    def test_falta_variante(self):
        res, st, rt, code = run("""
Color = Red | Blue
main()
    print(m(Red))

m(c: Color): Text
    cases c
        Red
            "r"
""")
        self.assertEqual(code, 2)
        self.assertIn("cases does not cover 'Color'", st[0])
        self.assertIn("missing: Blue", st[0])

    def test_int_sin_other(self):
        res, st, rt, code = run("""
main()
    print(n(1))

n(x: Int): Text
    cases x
        1
            "uno"
""")
        self.assertEqual(code, 2)
        self.assertIn("cases on Int needs 'other'", st[0])

    def test_case_duplicado(self):
        res, st, rt, code = run("""
Color = Red | Blue
main()
    print(m(Red))

m(c: Color): Text
    cases c
        Red
            "a"
        Red
            "b"
        other
            "o"
""")
        self.assertEqual(code, 2)
        self.assertIn("duplicate case 'Red'", st[0])

    def test_patron_fuera_de_tipo(self):
        res, st, rt, code = run("""
Color = Red | Blue
main()
    print(m(Red))

m(c: Color): Text
    cases c
        3
            "n"
        other
            "o"
""")
        self.assertEqual(code, 2)
        self.assertIn("cannot be a value of Color", st[0])

    def test_patron_local_no_es_literal(self):
        res, st, rt, code = run("""
main()
    print(m(1))

m(v: Int): Text
    x = 3
    cases v
        x
            "x"
        other
            "o"
""")
        self.assertEqual(code, 2)
        self.assertIn("case pattern must be an atom", st[0])


class TestPrint(unittest.TestCase):
    def test_todas_las_formas(self):
        res, st, rt, code = run("""
Color = Red | Blue
P = (x: Int, y: Int)
main()
    print(1, 2.5, true, false, "hola", b"\\x00\\xff", none,
          [1, 2], [1: "a"], P(x: 1, y: 2), Red)
""")
        self.assertEqual(code, 0)
        self.assertEqual(
            res[0],
            '1 2.5 true false "hola" b"\\x00\\xff" none [1, 2] [1: "a"] '
            'P(x: 1, y: 2) Red')

    def test_print_sin_argumentos(self):
        res, st, rt, code = run("""
main()
    print()
""")
        self.assertEqual((code, res), (0, [""]))

    def test_no_se_puede_imprimir_funcion(self):
        res, st, rt, code = run("""
main()
    print(f)

f(): Int
    1
""")
        self.assertEqual(code, 2)
        self.assertIn("cannot print a function", st[0])

    def test_print_sombreado_por_funcion(self):
        # 'print' se puede definir: manda la definicion del usuario
        # (el builtin no imprime nada, por eso stdout queda vacio)
        res, st, rt, code = run("""
main()
    print(7)

print(n: Int): none
    x = n + 100
""")
        self.assertEqual((code, res), (0, []))


class TestAnonimas(unittest.TestCase):
    def test_literal_y_llamada(self):
        res, st, rt, code = run("""
main()
    doble = (n: Int): Int
        n * 2
    print(doble(21))
""")
        self.assertEqual((code, res), (0, ["42"]))

    def test_captura_por_copia(self):
        res, st, rt, code = run("""
main()
    x = 1
    f = (): Int
        x
    x = 2
    print(f())
""")
        # cambio posterior a la original no afecta al literal
        self.assertEqual((code, res), (0, ["1"]))

    def test_recursion_del_literal(self):
        res, st, rt, code = run("""
main()
    fact = (n: Int): Int
        if n <= 1
            1
        else
            n * fact(n - 1)
    print(fact(5))
""")
        self.assertEqual((code, res), (0, ["120"]))

    def test_literal_como_valor(self):
        res, st, rt, code = run("""
main()
    f1 = (): Int
        1
    f2 = (): Int
        2
    fs = [f1, f2]
    print(fs.len)
""")
        self.assertEqual((code, res), (0, ["2"]))

    def test_no_se_puede_comparar_literal(self):
        res, st, rt, code = run("""
main()
    f = (): Int
        1
    print(f == f)
""")
        self.assertEqual(code, 2)
        self.assertIn("functions cannot be compared", st[0])


class TestPila(unittest.TestCase):
    def test_999_no_falla(self):
        res, st, rt, code = run("""
main()
    print(d(999))

d(n: Int): Int
    if n <= 0
        0
    else
        d(n - 1)
""")
        self.assertEqual((code, res), (0, ["0"]))

    def test_1000_falla_con_mensaje(self):
        res, st, rt, code = run("""
main()
    print(d(1000))

d(n: Int): Int
    if n <= 0
        0
    else
        d(n - 1)
""")
        self.assertEqual(code, 1)
        self.assertEqual(rt[0], "error: call stack overflow (line 9)")


class TestRegresion0002(unittest.TestCase):
    """Los 27 programas del corpus y la suite 0002 siguen intactos."""

    def test_fragmento_sigue_funcionando(self):
        res, st, rt, code = run("1 + 2 * 3")
        self.assertEqual((code, res), (0, ["7"]))

    def test_tipos_sigue_funcionando(self):
        res, st, rt, code = run("Age = 0..150\n30 in Age")
        self.assertEqual((code, res), (0, ["true"]))


if __name__ == "__main__":
    unittest.main(verbosity=2)
