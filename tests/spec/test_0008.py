#!/usr/bin/env python3
"""Pruebas del interprete de referencia de biblioteca y modulos
(RFC 0008): `use` con expansion de declaraciones (transitivo,
diamante, ciclos, colisiones), la biblioteca push/read/save/text con
su regla de sombreado, y el certificado v2 ligado por archivo."""
import os
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "..", "reference"))

import tino_spec as ts  # noqa: E402
import tino_verifier as tv  # noqa: E402


def drop_entries(cert, pred):
    """Quita los bloques de entrada cuyo sitio cumple pred; recuenta
    y renumera (mismo helper que test_0007.py)."""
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


class FileBase(unittest.TestCase):
    def setUp(self):
        self._td = tempfile.TemporaryDirectory()
        self.dir = self._td.name

    def tearDown(self):
        self._td.cleanup()

    def w(self, name, text):
        p = os.path.join(self.dir, name)
        with open(p, "w", encoding="utf-8") as fh:
            fh.write(text)
        return p

    def run_path(self, path):
        with open(path, "rb") as fh:
            return ts.run_source(fh.read(), path)

    def emit_path(self, path):
        prev = ts._CERT_ON
        ts._CERT_ON = True
        try:
            res = self.run_path(path)
            return res, ts._CERT_TEXT
        finally:
            ts._CERT_ON = prev

    def verify_path(self, cert, path):
        with open(path, "rb") as fh:
            src = fh.read()
        return tv.verify(cert, src, loader=ts._fs_fetch,
                         source_name=path)


class TestModules(FileBase):
    def test_use_basic(self):
        self.w("util.tino", """doble(x: Int): Int
    requires x > 0
    return x * 2
""")
        main = self.w("main.tino", """use "util.tino"

main(): none
    print(doble(21))
""")
        res, _st, _rt, code = self.run_path(main)
        self.assertEqual((code, res), (0, ["42"]))

    def test_use_transitive(self):
        self.w("b.tino", """base(): Int
    return 40
""")
        self.w("a.tino", """use "b.tino"

mas(): Int
    return base() + 2
""")
        main = self.w("main.tino", """use "a.tino"

main(): none
    print(mas())
""")
        res, _st, _rt, code = self.run_path(main)
        self.assertEqual((code, res), (0, ["42"]))

    def test_diamond_once(self):
        self.w("d.tino", """cuatro(): Int
    return 4
""")
        self.w("b.tino", """use "d.tino"

uno(): Int
    return cuatro() + 1
""")
        self.w("c.tino", """use "d.tino"

dos(): Int
    return cuatro() + 2
""")
        main = self.w("main.tino", """use "b.tino"
use "c.tino"

main(): none
    print(uno() * 10 + dos())
""")
        res, _st, _rt, code = self.run_path(main)
        self.assertEqual((code, res), (0, ["56"]))

    def test_cycle_mutual(self):
        self.w("a.tino", """use "b.tino"

fa(n: Int): Int
    if n == 0
        return 0
    return fb(n - 1) + 1
""")
        self.w("b.tino", """use "a.tino"

fb(n: Int): Int
    if n == 0
        return 0
    return fa(n - 1) + 1
""")
        main = self.w("main.tino", """use "a.tino"

main(): none
    print(fa(3))
""")
        res, _st, _rt, code = self.run_path(main)
        self.assertEqual((code, res), (0, ["3"]))

    def test_collision_function(self):
        self.w("c1.tino", "f(x: Int): Int\n    return x\n")
        self.w("c2.tino", "f(x: Int): Int\n    return x + 1\n")
        main = self.w("main.tino", """use "c1.tino"
use "c2.tino"

main(): none
    print(f(1))
""")
        _res, st, _rt, code = self.run_path(main)
        self.assertEqual(code, 2)
        self.assertIn("function 'f' is already defined", st[0])

    def test_collision_type(self):
        self.w("c1.tino", "Punto = (x: Int, y: Int)\n")
        self.w("c2.tino", "Punto = (a: Int, b: Int)\n")
        main = self.w("main.tino", """use "c1.tino"
use "c2.tino"

main(): none
    print(0)
""")
        _res, st, _rt, code = self.run_path(main)
        self.assertEqual(code, 2)
        self.assertIn("type 'Punto' is already defined", st[0])

    def test_module_with_statements(self):
        self.w("malo.tino", """print(1)

f(x: Int): Int
    return x
""")
        main = self.w("main.tino", """use "malo.tino"

main(): none
    print(0)
""")
        _res, st, _rt, code = self.run_path(main)
        self.assertEqual(code, 2)
        self.assertIn("only declarations may be imported", st[0])

    def test_module_with_main(self):
        self.w("prog.tino", """main(): none
    print(1)
""")
        main = self.w("main.tino", """use "prog.tino"

main(): none
    print(0)
""")
        _res, st, _rt, code = self.run_path(main)
        self.assertEqual(code, 2)
        self.assertIn("only declarations may be imported", st[0])

    def test_use_inside_of_function(self):
        main = self.w("main.tino", """main(): none
    use "util.tino"
    print(0)
""")
        _res, st, _rt, code = self.run_path(main)
        self.assertEqual(code, 2)
        self.assertIn("'use' only at top level", st[0])

    def test_module_missing(self):
        main = self.w("main.tino", """use "no-existe.tino"

main(): none
    print(0)
""")
        _res, st, _rt, code = self.run_path(main)
        self.assertEqual(code, 2)
        self.assertIn("cannot read module 'no-existe.tino'", st[0])

    def test_alias_and_struct_imported(self):
        self.w("geo.tino", """Punto = (x: Int, y: Int)
Origen = Punto
""")
        main = self.w("main.tino", """use "geo.tino"

main(): none
    p: Origen = Punto(x: 3, y: 4)
    print(p.x + p.y)
""")
        res, _st, _rt, code = self.run_path(main)
        self.assertEqual((code, res), (0, ["7"]))

    def test_contract_imported(self):
        self.w("util.tino", """doble(x: Int): Int
    requires x > 0
    return x * 2
""")
        main = self.w("main.tino", """use "util.tino"

main(): none
    print(doble(0))
""")
        _res, st, _rt, code = self.run_path(main)
        self.assertEqual(code, 2)
        self.assertIn("'requires' of 'doble'", st[0])

    def test_spawn_from_module(self):
        self.w("worker.tino", """toca(p: Permit(Int),
         back: Chan(Permit(Int))): none
    set(p, get(p) + 1)
    send(back, p)
""")
        main = self.w("main.tino", """use "worker.tino"

main(): none
    s: Shared(Int) = shared(10)
    back: Chan(Permit(Int)) = channel(1)
    spawn toca(permit(s), back)
    p: Permit(Int) = recv(back)
    print(get(p))
    s2: Shared(Int) = reclaim(p)
    print(get(s2))
""")
        res, _st, _rt, code = self.run_path(main)
        self.assertEqual((code, res), (0, ["11", "11"]))

    def test_error_in_module_shows_its_path(self):
        self.w("util.tino", """doble(x: Int): Int
    return x + "hola"
""")
        main = self.w("main.tino", """use "util.tino"

main(): none
    print(doble(1))
""")
        _res, st, _rt, code = self.run_path(main)
        self.assertEqual(code, 2)
        self.assertIn("util.tino", st[0])

    def test_shadowing_push_from_module(self):
        self.w("mia.tino", """push(xs: [Int], v: Int): [Int]
    return [v]
""")
        main = self.w("main.tino", """use "mia.tino"

main(): none
    xs: [Int] = push([1, 2, 3], 5)
    print(xs.len)
    print(xs[0])
""")
        res, _st, _rt, code = self.run_path(main)
        self.assertEqual((code, res), (0, ["1", "5"]))


class TestLibrary(FileBase):
    def run_inline(self, src):
        return ts.run_source(src, "prog.tino")

    def test_push_basic(self):
        res, _st, _rt, code = self.run_inline("""main(): none
    xs: [Int] = [1]
    xs = push(xs, 2)
    xs = push(xs, 3)
    print(xs.len)
    print(xs[0] + xs[1] * 10 + xs[2] * 100)
""")
        self.assertEqual((code, res), (0, ["3", "321"]))

    def test_push_pure_not_aliases(self):
        res, _st, _rt, code = self.run_inline("""main(): none
    xs: [Int] = [1]
    ys: [Int] = push(xs, 2)
    print(xs.len)
    print(ys.len)
""")
        self.assertEqual((code, res), (0, ["1", "2"]))

    def test_push_in_loop(self):
        res, _st, _rt, code = self.run_inline("""main(): none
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
""")
        self.assertEqual((code, res), (0, ["10", "5"]))

    def test_push_literal_widens(self):
        res, _st, _rt, code = self.run_inline("""main(): none
    xs: [Int] = push(push([1], 2), 3)
    print(xs.len)
    print(xs[2])
""")
        self.assertEqual((code, res), (0, ["3", "3"]))

    def test_push_needs_list(self):
        _res, st, _rt, code = self.run_inline("""main(): none
    print(push(1, 2).len)
""")
        self.assertEqual(code, 2)
        self.assertIn("'push' needs a list", st[0])

    def test_push_linear_rejected(self):
        _res, st, _rt, code = self.run_inline("""main(): none
    xs: [Int] = [1]
    print(push(xs, shared(1)).len)
""")
        self.assertEqual(code, 2)
        self.assertIn("linear value cannot be stored in a list", st[0])

    def test_read_save_text(self):
        datos = os.path.join(self.dir, "datos.bin")
        main = self.w("main.tino", f"""main(): none
    save("{datos}", b"hola")
    b: Bytes = read("{datos}")
    t: Text = text(b)
    print(t.len)
    print(t)
""")
        res, _st, _rt, code = self.run_path(main)
        self.assertEqual(code, 0)
        self.assertEqual(res, ["4", '"hola"'])
        with open(datos, "rb") as fh:
            self.assertEqual(fh.read(), b"hola")

    def test_save_overwrites(self):
        datos = os.path.join(self.dir, "datos.bin")
        main = self.w("main.tino", f"""main(): none
    save("{datos}", b"primero")
    save("{datos}", b"segundo!")
    print(text(read("{datos}")).len)
""")
        res, _st, _rt, code = self.run_path(main)
        self.assertEqual((code, res), (0, ["8"]))

    def test_read_missing(self):
        path = os.path.join(self.dir, "no.bin")
        main = self.w("main.tino", f"""main(): none
    print(text(read("{path}")).len)
""")
        _res, _st, rt, code = self.run_path(main)
        self.assertEqual(code, 1)
        self.assertEqual(len(rt), 1)
        self.assertIn(f"cannot read '{path}' (line 2)", rt[0])

    def test_text_invalid(self):
        _res, _st, rt, code = self.run_inline("""main(): none
    print(text(b"\\xff").len)
""")
        self.assertEqual(code, 1)
        self.assertIn("invalid UTF-8 (line 2)", rt[0])

    def test_types_erroneous(self):
        cases = [
            ("main(): none\n    b: Bytes = read(1)\n    print(0)\n",
             "'read' needs a Text path"),
            ("main(): none\n    print(text(\"x\").len)\n",
             "'text' needs Bytes"),
            ("main(): none\n    save(\"p\", \"texto\")\n",
             "'save' needs Bytes data"),
            ("main(): none\n    save(1, b\"x\")\n",
             "'save' needs a Text path"),
        ]
        for src, frag in cases:
            with self.subTest(caso=frag):
                _res, st, _rt, code = self.run_inline(src)
                self.assertEqual(code, 2)
                self.assertIn(frag, st[0])

    def test_shadowing_read_and_push(self):
        res, _st, _rt, code = self.run_inline("""read(ruta: Text): Bytes
    return b"xy"

push(xs: [Int], v: Int): [Int]
    return [v]

main(): none
    print(text(read("no-existe.bin")).len)
    xs: [Int] = push([1, 2], 9)
    print(xs.len)
""")
        self.assertEqual((code, res), (0, ["2", "1"]))


class TestCertificate(FileBase):
    def _program(self):
        self.w("util.tino", """doble(x: Int): Int
    requires x > 0
    return x * 2
""")
        return self.w("main.tino", """use "util.tino"

main(): none
    print(doble(21))
""")

    def test_v2_emitted_and_accepted(self):
        main = self._program()
        (_res, _st, _rt, code), cert = self.emit_path(main)
        self.assertEqual(code, 0)
        self.assertTrue(cert.startswith("TINO-CERT-2\n"))
        self.assertIn("modules 1\nmodule 1 ", cert)
        self.assertIn("site call doble", cert)
        self.assertIsNone(self.verify_path(cert, main))

    def test_v1_without_modules(self):
        main = self.w("main.tino", """f(x: Int): Int
    requires x > 0
    return x

main(): none
    print(f(1))
""")
        (_res, _st, _rt, code), cert = self.emit_path(main)
        self.assertEqual(code, 0)
        self.assertTrue(cert.startswith("TINO-CERT-1\n"))
        with open(main, "rb") as fh:
            src = fh.read()
        self.assertIsNone(tv.verify(cert, src))

    def test_module_tampered_rejects(self):
        main = self._program()
        (_res, _st, _rt, code), cert = self.emit_path(main)
        self.assertEqual(code, 0)
        with open(os.path.join(self.dir, "util.tino"), "a",
                  encoding="utf-8") as fh:
            fh.write("\n")
        self.assertEqual(self.verify_path(cert, main),
                         "module hash mismatch")

    def test_module_deleted_rejects(self):
        main = self._program()
        (_res, _st, _rt, code), cert = self.emit_path(main)
        self.assertEqual(code, 0)
        os.remove(os.path.join(self.dir, "util.tino"))
        self.assertIsNotNone(self.verify_path(cert, main))

    def test_hash_tampered_rejects(self):
        main = self._program()
        (_res, _st, _rt, code), cert = self.emit_path(main)
        self.assertEqual(code, 0)
        for ln in cert.splitlines():
            if ln.startswith("module 1 "):
                broken = cert.replace(ln, "module 1 0" + ln[len("module 1 0"):])
                break
        self.assertEqual(self.verify_path(broken, main),
                         "module hash mismatch")

    def test_spawn_in_module_without_entry(self):
        self.w("worker.tino", """trabaja(x: Int): Int
    requires x > 0
    return x
""")
        main = self.w("main.tino", """use "worker.tino"

main(): none
    spawn trabaja(5)
    print(0)
""")
        (_res, _st, _rt, code), cert = self.emit_path(main)
        self.assertEqual(code, 0)
        self.assertIn("site spawn trabaja", cert)
        self.assertIsNone(self.verify_path(cert, main))
        broken = drop_entries(cert, lambda b: b.startswith("site spawn"))
        razon = self.verify_path(broken, main)
        self.assertIsNotNone(razon)
        self.assertIn("is not covered", razon)


if __name__ == "__main__":
    unittest.main()
