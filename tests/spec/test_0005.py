#!/usr/bin/env python3
"""Pruebas del intérprete de referencia contra los criterios del RFC 0005
(contratos demostrables: fragmento, demostrador y obligaciones)."""
import os
import sys
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "..", "reference"))

import tino_spec  # noqa: E402


def run(src):
    return tino_spec.run_source(src, "prog.tino")


class TestDemostrables(unittest.TestCase):
    def test_relacion_lineal_withdraw(self):
        # el ejemplo del RFC 0005, seccion 1: requires/ensures relacionales
        # con parametro 'change' (final) y old() (entrada)
        res, st, rt, code = run("""
withdraw(change balance: Int, amount: Int): Int
  requires amount > 0
  requires amount <= balance
  ensures result == balance
  ensures result < old(balance)
  ensures result >= 0
  balance = balance - amount
  return balance
main()
  b = 100
  r = withdraw(change b, 30)
  print(r, b)
""")
        self.assertEqual((code, res), (0, ["70 70"]))

    def test_intervalo_por_tipo(self):
        # el intervalo del tipo del parametro demuestra el requires al llamar
        # y el ensures al retornar
        res, st, rt, code = run("""
positivo(x: Int): Int
  requires x > 0
  x
g(n: 1..1000000): Int
  positivo(n)
main()
  print(g(21))
""")
        self.assertEqual((code, res), (0, ["21"]))

    def test_ensures_por_intervalo_de_tipo(self):
        res, st, rt, code = run("""
f(amount: 1..1000000): Int
  ensures result > 0
  amount
main()
  print(f(21))
""")
        self.assertEqual((code, res), (0, ["21"]))

    def test_por_rama_absoluto(self):
        # la condicion de cada rama entra como restriccion
        res, st, rt, code = run("""
absoluto(x: Int): Int
  ensures result >= 0
  if x >= 0
    return x
  return 0 - x
main()
  print(absoluto(0 - 5), absoluto(7))
""")
        self.assertEqual((code, res), (0, ["5 7"]))

    def test_while_refinamiento(self):
        # dentro de 'while n > 0 ...' el requires estricto es demostrable
        res, st, rt, code = run("""
f(x: Int): Int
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
""")
        self.assertEqual((code, res), (0, ["150"]))

    def test_recursion_factorial(self):
        res, st, rt, code = run("""
factorial(n: Int): Int
  requires n >= 0
  ensures result >= 1
  if n <= 0
    return 1
  return n * factorial(n - 1)
main()
  print(factorial(5))
""")
        self.assertEqual((code, res), (0, ["120"]))

    def test_result_refinado_al_llamar(self):
        # las cotas de 'result' del callee acotan la llamada en el llamador
        res, st, rt, code = run("""
absoluto(x: Int): Int
  ensures result >= 0
  if x >= 0
    return x
  return 0 - x
suma_abs(x: Int): Int
  ensures result >= 0
  a = absoluto(x)
  b = absoluto(x)
  a + b
main()
  print(suma_abs(0 - 7))
""")
        self.assertEqual((code, res), (0, ["14"]))

    def test_bool_negar(self):
        res, st, rt, code = run("""
negar(change flag: Bool): Bool
  requires flag == true
  ensures result == false
  flag = not flag
  return flag
main()
  b = true
  r = negar(change b)
  print(r, b)
""")
        self.assertEqual((code, res), (0, ["false false"]))

    def test_atomo(self):
        res, st, rt, code = run("""
Color = Rojo | Azul
es_rojo(c: Color): Bool
  requires c == Rojo
  ensures result == true
  true
main()
  print(es_rojo(Rojo))
""")
        self.assertEqual((code, res), (0, ["true"]))

    def test_len_literal_y_local(self):
        res, st, rt, code = run("""
primero(xs: [Int]): Int
  requires xs.len > 0
  xs[0]
main()
  print(primero([9, 8]))
""")
        self.assertEqual((code, res), (0, ["9"]))
        res, st, rt, code = run("""
f(change xs: [Int]): Int
  requires xs.len > 0
  ensures old(xs).len > 0
  xs[0]
main()
  ys = [7, 8]
  print(f(change ys))
""")
        self.assertEqual((code, res), (0, ["7"]))

    def test_len_texto(self):
        res, st, rt, code = run("""
largo(s: Text): Int
  requires s.len >= 0
  ensures result >= 0
  s.len
main()
  print(largo("hola"))
""")
        self.assertEqual((code, res), (0, ["4"]))

    def test_in_rango(self):
        res, st, rt, code = run("""
f(x: Int): Int
  requires x in 1..10
  x * 3
g(n: 1..10): Int
  f(n)
main()
  print(g(4))
""")
        self.assertEqual((code, res), (0, ["12"]))

    def test_where_en_el_tipo(self):
        res, st, rt, code = run("""
Positivo = x: Int where x > 0
f(n: Positivo): Int
  requires n > 0
  n
main()
  print(f(3))
""")
        self.assertEqual((code, res), (0, ["3"]))

    def test_fnlit_llama_contrato(self):
        res, st, rt, code = run("""
f(x: Int): Int
  requires x > 0
  x + 1
main()
  doble = (y: 1..100): Int
        f(y) * 2
  print(doble(21))
""")
        self.assertEqual((code, res), (0, ["44"]))

    def test_main_con_contrato(self):
        res, st, rt, code = run("""
main()
  ensures result == none
  print(1)
""")
        self.assertEqual((code, res), (0, ["1"]))

    def test_sin_contratos_no_cambia(self):
        res, st, rt, code = run("""
f(x: Int): Int
  x - 100
main()
  print(f(3))
""")
        self.assertEqual((code, res), (0, ["-97"]))


class TestErroresDeLlamada(unittest.TestCase):
    def test_refutado_en_la_llamada(self):
        res, st, rt, code = run("""
withdraw(change balance: Int, amount: Int): Int
  requires amount > 0
  balance = balance - amount
  return balance
main()
  b = 100
  r = withdraw(change b, 0 - 5)
  print(r)
""")
        self.assertEqual(code, 2)
        self.assertIn("'requires' of 'withdraw' is provably false here",
                      st[0])

    def test_no_demostrable_golden(self):
        res, st, rt, code = run("""
f(x: Int): Int
  requires x > 0
  x
g(n: Int): Int
  f(n)
main()
  print(g(3))
""")
        self.assertEqual(code, 2)
        self.assertEqual(st[0],
            "error: cannot prove 'requires' of 'f' at this call\n"
            "  --> prog.tino:6:3\n"
            "   |\n"
            "  6 |   f(n)\n"
            "   |   ^\n"
            "   = help: make the argument values provably satisfy it: "
            "narrow their types or values")

    def test_tras_change_se_resetea(self):
        # tras withdraw(change b, ...), b pierde su forma: ya no se puede
        # demostrar f(b) aunque b valga 40 en ejecucion
        res, st, rt, code = run("""
withdraw(change balance: Int, amount: Int): Int
  requires amount > 0
  requires amount <= balance
  ensures result >= 0
  balance = balance - amount
  return balance
f(x: Int): Int
  requires x > 0
  x
main()
  b = 50
  r = withdraw(change b, 10)
  print(f(b))
""")
        self.assertEqual(code, 2)
        self.assertIn("cannot prove 'requires' of 'f' at this call", st[0])

    def test_solo_entero_desconocido(self):
        # x >= 0 y x <> 0 no implican x >= 1 sobre los racionales:
        # desconocido honesto, no demostrable
        res, st, rt, code = run("""
f(x: Int): Int
  requires x >= 1
  x
g(n: Int): Int
  requires n >= 0
  requires n <> 0
  f(n)
main()
  print(g(3))
""")
        self.assertEqual(code, 2)
        self.assertIn("cannot prove 'requires' of 'f' at this call", st[0])

    def test_atomo_refutado(self):
        res, st, rt, code = run("""
Color = Rojo | Azul
es_rojo(c: Color): Bool
  requires c == Rojo
  true
main()
  print(es_rojo(Azul))
""")
        self.assertEqual(code, 2)
        self.assertIn("'requires' of 'es_rojo' is provably false here",
                      st[0])

    def test_fnlit_no_demostrable(self):
        res, st, rt, code = run("""
f(x: Int): Int
  requires x > 0
  x
main()
  g = (y: Int): Int
        f(y)
  print(g(1))
""")
        self.assertEqual(code, 2)
        self.assertIn("cannot prove 'requires' of 'f' at this call", st[0])


class TestErroresDeRetorno(unittest.TestCase):
    def test_no_demostrable_golden(self):
        res, st, rt, code = run("""
mal(x: Int): Int
  ensures result >= 0
  return x
main()
  print(mal(3))
""")
        self.assertEqual(code, 2)
        self.assertEqual(st[0],
            "error: cannot prove 'ensures' of 'mal' at this return\n"
            "  --> prog.tino:4:3\n"
            "   |\n"
            "  4 |   return x\n"
            "   |   ^^^^^^\n"
            "   = help: return a value that provably satisfies it, "
            "or strengthen 'requires'")

    def test_refutado_en_el_retorno(self):
        res, st, rt, code = run("""
mal(x: Int): Int
  ensures result < 0
  return 5
main()
  print(mal(3))
""")
        self.assertEqual(code, 2)
        self.assertIn("'ensures' of 'mal' is provably false at this return",
                      st[0])

    def test_implicito_no_demostrable(self):
        res, st, rt, code = run("""
mal(x: Int): Int
  ensures result < 0
  x + 1
main()
  print(mal(3))
""")
        self.assertEqual(code, 2)
        self.assertIn("cannot prove 'ensures' of 'mal' at the end of "
                      "the function", st[0])

    def test_implicito_refutado(self):
        res, st, rt, code = run("""
mal(x: Int): Int
  ensures result > 0
  x - x
main()
  print(mal(3))
""")
        self.assertEqual(code, 2)
        self.assertIn("'ensures' of 'mal' is provably false at the end "
                      "of the function", st[0])

    def test_old_no_demostrable(self):
        res, st, rt, code = run("""
f(change x: Int): Int
  ensures old(x) > 100
  x = 1
  return x
main()
  b = 5
  print(f(change b))
""")
        self.assertEqual(code, 2)
        self.assertIn("cannot prove 'ensures' of 'f' at this return",
                      st[0])


class TestFragmento(unittest.TestCase):
    def test_division_golden(self):
        res, st, rt, code = run("""
f(x: Int): Int
  requires x / 2 > 0
  x
main()
  print(f(4))
""")
        self.assertEqual(code, 2)
        self.assertEqual(st[0],
            "error: contract is outside the provable fragment\n"
            "  --> prog.tino:3:14\n"
            "   |\n"
            "  3 |   requires x / 2 > 0\n"
            "   |              ^\n"
            "   = note: division and modulo are not allowed in contracts\n"
            "   = help: contracts may use parameters, result, old(p), "
            "literals, +, -, *, comparisons, and, or, not, 'in' with a "
            "range, and .len")

    def test_modulo(self):
        res, st, rt, code = run("""
f(x: Int): Int
  requires x % 2 == 0
  x
main()
  print(f(4))
""")
        self.assertEqual(code, 2)
        self.assertIn("division and modulo are not allowed in contracts",
                      st[0])

    def test_indice(self):
        res, st, rt, code = run("""
f(xs: [Int]): Int
  requires xs[0] > 0
  xs[0]
main()
  print(f([1]))
""")
        self.assertEqual(code, 2)
        self.assertIn("indexing is not allowed in contracts", st[0])

    def test_llamada(self):
        res, st, rt, code = run("""
g(x: Int): Int
  x
f(x: Int): Int
  requires g(x) > 0
  x
main()
  print(f(1))
""")
        self.assertEqual(code, 2)
        self.assertIn("calls are not allowed in contracts", st[0])

    def test_campo_no_len(self):
        res, st, rt, code = run("""
Punto = (x: Int, y: Int)
f(p: Punto): Int
  requires p.x > 0
  p.x
main()
  print(f(Punto(x: 1, y: 2)))
""")
        self.assertEqual(code, 2)
        self.assertIn("only '.len' is allowed in contracts", st[0])

    def test_result_en_requires(self):
        res, st, rt, code = run("""
f(x: Int): Int
  requires result > 0
  x
main()
  print(f(3))
""")
        self.assertEqual(code, 2)
        self.assertIn("'result' is only allowed in 'ensures'", st[0])

    def test_old_en_requires(self):
        res, st, rt, code = run("""
f(x: Int): Int
  requires old(x) > 0
  x
main()
  print(f(3))
""")
        self.assertEqual(code, 2)
        self.assertIn("'old' is only allowed in 'ensures'", st[0])

    def test_old_desconocido(self):
        res, st, rt, code = run("""
f(x: Int): Int
  ensures old(zmx) > 0
  x
main()
  print(f(3))
""")
        self.assertEqual(code, 2)
        self.assertIn("unknown name 'zmx'", st[0])

    def test_real(self):
        res, st, rt, code = run("""
f(x: Real): Int
  requires x > 0
  1
main()
  print(f(3.5))
""")
        self.assertEqual(code, 2)
        self.assertIn("contracts over Real, Text and Bytes are not "
                      "allowed yet", st[0])

    def test_texto(self):
        res, st, rt, code = run("""
f(s: Text): Bool
  requires s == "a"
  true
main()
  print(f("a"))
""")
        self.assertEqual(code, 2)
        self.assertIn("contracts over Real, Text and Bytes are not "
                      "allowed yet", st[0])

    def test_opcional(self):
        res, st, rt, code = run("""
f(x: Int | none): Int
  requires x > 0
  1
main()
  print(f(3))
""")
        self.assertEqual(code, 2)
        self.assertIn("contracts over optional values are not "
                      "allowed yet", st[0])

    def test_in_no_rango(self):
        res, st, rt, code = run("""
f(x: Int): Int
  requires x in Int
  x
main()
  print(f(3))
""")
        self.assertEqual(code, 2)
        self.assertIn("only ranges are allowed after 'in' in contracts",
                      st[0])

    def test_literal_lista(self):
        res, st, rt, code = run("""
f(xs: [Int]): Bool
  requires xs == [1]
  true
main()
  print(f([1]))
""")
        self.assertEqual(code, 2)
        self.assertIn("this expression is not allowed in contracts",
                      st[0])

    def test_len_change_en_ensures(self):
        res, st, rt, code = run("""
f(change xs: [Int]): Int
  ensures xs.len > 0
  xs[0]
main()
  print(f([3]))
""")
        self.assertEqual(code, 2)
        self.assertIn("'len' of a 'change' parameter is only allowed "
                      "through 'old(p)' in 'ensures'", st[0])

    def test_clausula_no_bool(self):
        res, st, rt, code = run("""
f(x: Int): Int
  requires x + 1
  x
main()
  print(f(3))
""")
        self.assertEqual(code, 2)
        self.assertIn("cannot be a value of Bool", st[0])
        self.assertIn("'requires' must be a Bool expression", st[0])

    def test_fuera_de_sitio_cuerpo(self):
        res, st, rt, code = run("""
f(x: Int): Int
  y = x + 1
  requires x > 0
  y
main()
  print(f(3))
""")
        self.assertEqual(code, 2)
        self.assertIn("'requires' must come right after a function "
                      "header", st[0])
        self.assertIn("anonymous functions cannot have contracts", st[0])

    def test_fuera_de_sitio_fnlit(self):
        res, st, rt, code = run("""
main()
  g = (x: Int): Int
        requires x > 0
        x
  print(g(1))
""")
        self.assertEqual(code, 2)
        self.assertIn("'requires' must come right after a function "
                      "header", st[0])

    def test_como_valor(self):
        res, st, rt, code = run("""
f(x: Int): Int
  requires x > 0
  x
main()
  g = f
  print(g(3))
""")
        self.assertEqual(code, 2)
        self.assertIn("function 'f' has contracts and cannot be used "
                      "as a value", st[0])
        self.assertIn("call 'f' by name", st[0])

    def test_result_reservado(self):
        res, st, rt, code = run("""
f(result: Int): Int
  result
main()
  print(f(3))
""")
        self.assertEqual(code, 2)
        self.assertIn("'result' is a reserved name", st[0])


if __name__ == "__main__":
    unittest.main()
