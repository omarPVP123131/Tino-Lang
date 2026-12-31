#!/usr/bin/env python3
"""Pruebas del intérprete de referencia contra los criterios del RFC 0004
(memoria: dueño único por bloque, semántica de valor, escritura en sitio)."""
import os
import sys
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "..", "reference"))

import tino_spec  # noqa: E402


def run(src):
    return tino_spec.run_source(src, "prog.tino")


class TestSemanticaDeValor(unittest.TestCase):
    def test_asignacion_copia_lista(self):
        # ys = xs copia: escribir en ys no se observa en xs (RFC 0004, 3)
        res, st, rt, code = run("""
main()
    xs = [1, 2, 3]
    ys = xs
    ys[0] = 99
    print(xs[0])
    print(ys[0])
""")
        self.assertEqual((code, res), (0, ["1", "99"]))

    def test_asignacion_copia_struct(self):
        res, st, rt, code = run("""
main()
    p = Punto(x: 1, y: 2)
    q = p
    q.x = 9
    print(p.x)
    print(q.x)

Punto = (x: Int, y: Int)
""")
        self.assertEqual((code, res), (0, ["1", "9"]))

    def test_copia_anidada_en_literal(self):
        # el literal [xs, xs] contiene el mismo valor dos veces; la
        # asignacion guarda dos arboles independientes
        res, st, rt, code = run("""
main()
    xs = [1]
    ys = [xs, xs]
    ys[0][0] = 9
    print(ys[1][0])
    print(xs[0])
""")
        self.assertEqual((code, res), (0, ["1", "1"]))

    def test_captura_es_copia(self):
        # el literal copia al crearse: escribir despues no le llega
        res, st, rt, code = run("""
main()
    xs = [1, 2]
    f = (): Int
        return xs[0]
    xs[0] = 7
    print(f())
""")
        self.assertEqual((code, res), (0, ["1"]))


class TestEscrituraEnSito(unittest.TestCase):
    def test_indice_lista(self):
        res, st, rt, code = run("""
main()
    xs = [1, 2, 3]
    xs[1] = 5
    print(xs[1])
""")
        self.assertEqual((code, res), (0, ["5"]))

    def test_indice_negativo(self):
        # misma regla que la lectura: -1 es el ultimo (RFC 0002)
        res, st, rt, code = run("""
main()
    xs = [1, 2, 3]
    xs[-1] = 9
    print(xs[2])
""")
        self.assertEqual((code, res), (0, ["9"]))

    def test_campo_struct(self):
        res, st, rt, code = run("""
main()
    p = Punto(x: 1, y: 2)
    p.x = 5
    print(p.x)
    print(p.y)

Punto = (x: Int, y: Int)
""")
        self.assertEqual((code, res), (0, ["5", "2"]))

    def test_camino_anidado(self):
        res, st, rt, code = run("""
main()
    c = Caja(x: Punto(x: 1, y: 2))
    c.x.y = 7
    print(c.x.y)

Punto = (x: Int, y: Int)
Caja = (x: Punto)
""")
        self.assertEqual((code, res), (0, ["7"]))

    def test_indice_de_struct_en_lista(self):
        res, st, rt, code = run("""
main()
    ps = [Punto(x: 1, y: 2), Punto(x: 3, y: 4)]
    ps[1].x = 30
    print(ps[1].x)

Punto = (x: Int, y: Int)
""")
        self.assertEqual((code, res), (0, ["30"]))

    def test_mapa_inserta_y_actualiza(self):
        res, st, rt, code = run("""
main()
    m = [1: "uno"]
    m[1] = "UNO"
    m[2] = "dos"
    print(m[1])
    print(m[2])
""")
        self.assertEqual((code, res), (0, ['"UNO"', '"dos"']))

    def test_cambio_escribe_en_el_llamador(self):
        # el permiso de change alcanza los caminos (RFC 0004, 6)
        res, st, rt, code = run("""
main()
    xs = [1, 2]
    dup(change xs)
    print(xs[0])

dup(change v: [Int])
    v[0] = 9
""")
        self.assertEqual((code, res), (0, ["9"]))

    def test_cambio_struct_en_el_llamador(self):
        res, st, rt, code = run("""
main()
    p = Punto(x: 1, y: 2)
    dup(change p)
    print(p.x)

dup(change q: Punto)
    q.x = 42

Punto = (x: Int, y: Int)
""")
        self.assertEqual((code, res), (0, ["42"]))

    def test_cada_sobre_copia(self):
        # el bucle recorre la copia instantanea: la escritura durante la
        # iteracion no cambia lo que el bucle ve (RFC 0003, 6)
        res, st, rt, code = run("""
main()
    xs = [1, 2, 3]
    total = 0
    each x in xs
        xs[0] = 99
        total = total + x
    print(total)
    print(xs[0])
""")
        self.assertEqual((code, res), (0, ["6", "99"]))


class TestPermisos(unittest.TestCase):
    def test_parametro_sin_change_indice(self):
        res, st, rt, code = run("""
main()
    print(f([1, 2]))

f(v: [Int]): Int
    v[0] = 9
    return v[0]
""")
        self.assertEqual(code, 2)
        self.assertIn("cannot assign to immutable parameter 'v'", st[0])

    def test_parametro_sin_change_campo(self):
        res, st, rt, code = run("""
main()
    print(f(Punto(x: 1, y: 2)).x)

f(p: Punto): Punto
    p.x = 9
    return p

Punto = (x: Int, y: Int)
""")
        self.assertEqual(code, 2)
        self.assertIn("cannot assign to immutable parameter 'p'", st[0])

    def test_variable_de_bucle(self):
        res, st, rt, code = run("""
main()
    each x in [[1], [2]]
        x[0] = 9
""")
        self.assertEqual(code, 2)
        self.assertIn("cannot assign to loop variable 'x'", st[0])

    def test_captura_no_sale(self):
        # escribir la captura dentro del literal toca solo la copia local
        res, st, rt, code = run("""
main()
    base = 1
    f = (): Int
        base = 5
        return base
    print(f())
    print(base)
""")
        self.assertEqual((code, res), (0, ["5", "1"]))

    def test_change_sin_change_en_llamada(self):
        # el permiso se pide en la firma Y en la llamada (RFC 0003, 4)
        res, st, rt, code = run("""
main()
    xs = [1, 2]
    dup(xs)
    print(xs[0])

dup(change v: [Int])
    v[0] = 9
""")
        self.assertEqual((code, res), (0, ["1"]))


class TestErrores(unittest.TestCase):
    def test_target_invalido_llamada(self):
        res, st, rt, code = run("""
main()
    f() = 1

f(): Int
    return 1
""")
        self.assertEqual(code, 2)
        self.assertIn("invalid assignment target", st[0])
        self.assertIn("assign to a variable", st[0])

    def test_target_invalido_literal(self):
        res, st, rt, code = run("""
main()
    1 = 2
""")
        self.assertEqual(code, 2)
        self.assertIn("invalid assignment target", st[0])

    def test_target_invalido_len(self):
        res, st, rt, code = run("""
main()
    xs = [1]
    xs.len = 3
""")
        self.assertEqual(code, 2)
        self.assertIn("invalid assignment target", st[0])

    def test_target_invalido_temporal(self):
        res, st, rt, code = run("""
main()
    Punto(x: 1, y: 2).x = 3

Punto = (x: Int, y: Int)
""")
        self.assertEqual(code, 2)
        self.assertIn("invalid assignment target", st[0])

    def test_campo_desconocido(self):
        res, st, rt, code = run("""
main()
    p = Punto(x: 1, y: 2)
    p.z = 5

Punto = (x: Int, y: Int)
""")
        self.assertEqual(code, 2)
        self.assertIn("struct has no field 'z'", st[0])
        self.assertIn("fields: x, y", st[0])

    def test_campo_sobre_no_struct(self):
        res, st, rt, code = run("""
main()
    x = 1
    x.y = 2
""")
        self.assertEqual(code, 2)
        self.assertIn("field access needs a struct", st[0])

    def test_indice_fuera_de_rango(self):
        # mismo mensaje que la lectura, en tiempo de ejecucion
        res, st, rt, code = run("""
main()
    xs = [1, 2]
    xs[5] = 3
""")
        self.assertEqual(code, 1)
        self.assertIn("index 5 out of range for list of length 2 (line 4)",
                      rt[0])

    def test_indice_tipo_malo(self):
        res, st, rt, code = run("""
main()
    xs = [1, 2]
    xs["a"] = 3
""")
        self.assertEqual(code, 2)
        self.assertIn("Text cannot be a value of Int", st[0])

    def test_texto_sin_escritura(self):
        res, st, rt, code = run("""
main()
    s = "hola"
    s[1] = "a"
""")
        self.assertEqual(code, 2)
        self.assertIn("Text cannot be a value of [Any]", st[0])

    def test_mapa_llave_mala(self):
        res, st, rt, code = run("""
main()
    m = [1: "a"]
    m["x"] = "b"
""")
        self.assertEqual(code, 2)
        self.assertIn("Text cannot be a value of Int", st[0])

    def test_raiz_no_declarada(self):
        # un camino no crea la variable raiz (sin declaracion implicita)
        res, st, rt, code = run("""
main()
    p.x = 1
""")
        self.assertEqual(code, 2)
        self.assertIn("assignment to undeclared variable 'p'", st[0])

    def test_indice_sobre_escalar(self):
        res, st, rt, code = run("""
main()
    x = 1
    x[0] = 2
""")
        self.assertEqual(code, 2)
        self.assertIn("Int cannot be a value of [Any]", st[0])


if __name__ == "__main__":
    unittest.main()
