"""Pruebas de regresion de la caza de bugs, lado compilador (Rust).

Tickets: T-0002 (impresion de listas), T-0005 (.len Unicode),
T-0006 (literal entero fuera de rango), T-0009 (diagnosticos),
T-0010 (--help), T-0008 (profundidad del parser).
"""
import hashlib
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from test_0008_rust import RustBase, SPEC, run  # noqa: E402


LISTS = [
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


class TestListsAndLen(RustBase):
    def test_lists_print_equal(self):
        for name, files in LISTS:
            with self.subTest(program=name):
                _src, _exe, _cert, tuple_c, tuple_s = \
                    self.run_both(files)
                self.assertEqual(tuple_c, tuple_s)

    def test_len_text_counts_points_of_code(self):
        _src, _exe, _cert, tuple_c, tuple_s = self.run_both({"main.tino":
            "main(): none\n"
            "    print(\"áéí\".len)\n"
            "    print(\"😀xy\".len)\n"
            "    s: Text = \"á😀z\"\n"
            "    print(s.len)\n"
            "    print(text(b\"\\xc3\\xa9\").len)\n"})
        self.assertEqual(tuple_c, tuple_s)
        self.assertEqual(tuple_c[1], "3\n3\n3\n1\n")


class TestDiagnosticsComplete(RustBase):
    """El stderr completo (no solo la primera linea) coincide."""

    def _both_errors(self, files):
        src, _exe, _cert, rc_c, err_c = self.compile(files)
        rc_s, _out_s, err_s = run([sys.executable, SPEC, src])
        return rc_c, err_c, rc_s, err_s

    def test_escape_invalid(self):
        rc_c, err_c, rc_s, err_s = self._both_errors({"main.tino":
            "main(): none\n    b: Bytes = b\"\\xZZ\"\n    print(b)\n"})
        self.assertEqual((rc_c, rc_s), (2, 2))
        self.assertEqual(err_c, err_s)

    def test_print_fn_has_help(self):
        rc_c, err_c, rc_s, err_s = self._both_errors({"main.tino":
            "doble(x: Int): Int\n    return x * 2\n"
            "main(): none\n    print(doble)\n"})
        self.assertEqual((rc_c, rc_s), (2, 2))
        self.assertEqual(err_c, err_s)
        self.assertIn("= help: call it first or pass a value", err_c)

    def test_permit_on_permit_without_spaces_extra(self):
        """T-0020: el help de `permit` no trae una racha de espacios."""
        rc_c, err_c, rc_s, err_s = self._both_errors({"main.tino":
            "main(): none\n    s: Shared(Int) = shared(1)\n"
            "    p: Permit(Int) = permit(s)\n"
            "    q: Permit(Int) = permit(p)\n    print(get(q))\n"})
        self.assertEqual((rc_c, rc_s), (2, 2))
        self.assertEqual(err_c, err_s)
        self.assertIn("= note: 'permit' needs the owner handle "
                      "(Shared); a Permit is already a capability", err_c)

    def test_capture_linear(self):
        rc_c, err_c, rc_s, err_s = self._both_errors({"main.tino":
            "main(): none\n    s: Shared(Int) = shared(1)\n"
            "    f = (n: Int): none\n        print(get(s) + n)\n    f(2)\n"})
        self.assertEqual((rc_c, rc_s), (2, 2))
        self.assertEqual(err_c, err_s)


class TestRejectionsHonest(RustBase):
    """Sin tags en runtime, imprimir uniones/Any/funciones en listas es
    un error estatico declarado (nunca un puntero impreso). El espec
    si los imprime: brecha registrada en T-0002."""

    def _rejects(self, files, primera):
        src, exe, _cert, rc, err = self.compile(files)
        self.assertEqual(rc, 2, err)
        self.assertFalse(os.path.exists(exe))
        self.assertTrue(err.splitlines()[0].startswith(primera), err[:300])
        rc_s, _o, _and = run([sys.executable, SPEC, src])
        self.assertEqual(rc_s, 0)  # el espec si lo ejecuta hoy

    def test_any_list(self):
        self._rejects({"main.tino":
            "main(): none\n    xs: [Any] = [1, \"a\"]\n    print(xs)\n"},
            "error: the compiler cannot print a value of type")

    def test_fn_in_list(self):
        # T-0028 etapa B: el elemento funcion va por q_dyn
        # (<function>), como en el espec.
        _src, _exe, _c, tuple_c, tuple_s = self.run_both({"main.tino":
            "doble(n: Int): Int\n    return n * 2\n"
            "main(): none\n    print([doble])\n"})
        self.assertEqual(tuple_c, tuple_s)
        self.assertEqual(tuple_s[0], 0)


class TestLiteralsAndDepth(RustBase):
    def test_literal_outside_of_range(self):
        for lit in ["999999999999999999999999999999999999999999",
                    "9223372036854775808"]:
            with self.subTest(literal=lit[:20]):
                _src, _exe, _c, rc, err = self.compile({"main.tino":
                    "main(): none\n    print(%s)\n" % lit})
                self.assertEqual(rc, 2, err)
                self.assertTrue(err.startswith(
                    "error: integer literal out of range"), err[:300])

    def test_literal_in_range_still(self):
        _src, _exe, _c, tuple_c, tuple_s = self.run_both({"main.tino":
            "main(): none\n    print(9223372036854775806)\n"})
        self.assertEqual(tuple_c, tuple_s)

    def test_caret_change_no_variable(self):
        # T-0026 residuo 6: el espec subraya 1 caracter en el
        # diagnostico de 'change' sin variable, no el largo del
        # nombre (`xs` a dos carets en el compilador)
        text = ("f(change x: Int): none\n"
                "    x = 1\n"
                "main(): none\n"
                "    xs: [Int] = [1, 2]\n"
                "    f(change xs[0])\n")
        src, _exe, _c, rc, err = self.compile({"main.tino": text})
        self.assertEqual(rc, 2, err)
        rc_s, _o, err_s = run([sys.executable, SPEC, src])
        self.assertEqual(rc_s, 2)
        self.assertEqual(err, err_s)

    def test_int64_min_literal(self):
        # T-0026 residuo 5: -9223372036854775808 es el literal
        # Int64 min (la magnitud 2^63 viaja marcada del lexer y
        # el parser la pliega bajo el menos); el positivo pelon
        # sigue fuera de rango (rc 2, test de arriba).
        casos = {
            "min_directo": "main(): none\n    print(-9223372036854775808)\n",
            "min_asignado": (
                "main(): none\n"
                "    x: Int = -9223372036854775808\n"
                "    print(x)\n"
                "    print(x + 1)\n"
            ),
            "min_parentesis": (
                "main(): none\n"
                "    print(-(9223372036854775808))\n"
            ),
            "min_en_lista": (
                "main(): none\n"
                "    xs: [Int] = [-9223372036854775808]\n"
                "    print(xs)\n"
            ),
            "min_mas_uno": (
                "main(): none\n"
                "    print(-9223372036854775808 + 1)\n"
            ),
            "doble_negacion_desborda": (
                "main(): none\n"
                "    print(--9223372036854775808)\n"
            ),
            "resta_desborda": (
                "main(): none\n"
                "    print(-9223372036854775808 - 1)\n"
            ),
        }
        for name, text in casos.items():
            with self.subTest(program=name):
                _src, _exe, _c, tuple_c, tuple_s = self.run_both(
                    {"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)

    def test_depth_both_error_clean(self):
        for name, src_text in [
                ("parens", "main(): none\n    x: Int = " + "("*10000 +
                 "1" + ")"*10000 + "\n    print(x)\n"),
                ("lista", "main(): none\n    print(" + "["*5000 + "1" +
                 "]"*5000 + ")\n")]:
            with self.subTest(caso=name):
                src, _exe, _c, rc_c, err_c = self.compile(
                    {"main.tino": src_text})
                self.assertEqual(rc_c, 2, err_c[:300])
                rc_s, _o, err_s = run([sys.executable, SPEC, src])
                self.assertEqual(rc_s, 2)
                self.assertEqual(err_c.splitlines()[0],
                                 err_s.splitlines()[0])

    def test_300_levels_parity(self):
        _src, _exe, _c, tuple_c, tuple_s = self.run_both({"main.tino":
            "main(): none\n    x: Int = " + "("*300 + "1" + ")"*300 +
            "\n    print(x)\n"})
        self.assertEqual(tuple_c, tuple_s)


class TestHelp(RustBase):
    def test_help(self):
        for flag in ["--help", "-h", "help"]:
            with self.subTest(flag=flag):
                rc, out, _err = run([self.tino, flag])
                self.assertEqual(rc, 0)
                self.assertTrue(out.startswith("usage: tino"), out[:200])

    def test_without_arguments(self):
        rc, _out, err = run([self.tino])
        self.assertEqual(rc, 2)
        self.assertTrue(err.startswith("usage: tino"), err[:200])


class TestNegOverflowIdentical(RustBase):
    """T-0012: -INT64_MIN es overflow de runtime en ambos."""

    def test_neg_intmin(self):
        _src, _exe, _c, tuple_c, tuple_s = self.run_both({"main.tino":
            "main(): none\n    m: Int = -9223372036854775807 - 1\n"
            "    print(-m)\n"})
        self.assertEqual(tuple_c, tuple_s)
        self.assertEqual(tuple_c[0], 1)


class TestStructNested(RustBase):
    """T-0015: imprimir un struct via variable, dos structs con los
    mismos campos, y un campo tipeado por alias."""

    CASES = {
        "var_campo_struct1": "Q=(v: Int)\nP=(q: Q, nombre: Text)\n"
        "main(): none\n    p: P = P(q: Q(v: 9), nombre: \"n\")\n"
        "    print(p)\n",
        "var_campo_struct2": "Q=(v: Int, w: Int)\nP=(q: Q)\n"
        "main(): none\n    p: P = P(q: Q(v: 9, w: 2))\n    print(p)\n",
        "lista_de_struct_var": "Q=(v: Int)\nP=(q: Q)\n"
        "main(): none\n    ps: [P] = [P(q: Q(v: 9))]\n    print(ps)\n",
        "structs_gemelos": "P=(x: Int, y: Int)\nO=(x: Int, y: Int)\n"
        "main(): none\n    print(P(x: 1, y: 2))\n    print(O(x: 3, y: 4))\n"
        "    a: P = P(x: 5, y: 6)\n    b: O = O(x: 7, y: 8)\n"
        "    print(a)\n    print(b)\n",
        "campo_por_alias": "Q=(v: Int)\nR = Q\nP=(q: R)\n"
        "main(): none\n    print(P(q: Q(v: 3)))\n"
        "    p: P = P(q: Q(v: 4))\n    print(p)\n",
    }

    def test_structs_print_equal(self):
        for name, text in self.CASES.items():
            with self.subTest(program=name):
                _src, _exe, _c, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)


class TestSharedGuards(RustBase):
    """T-0014: un Shared/Permit mal tipeado falla en runtime con el
    mensaje del espec; nunca imprime basura ni segfaulta."""

    CASES = {
        "decl_text_a_int": "main(): none\n"
        "    s: Shared(Text) = shared(\"a\")\n"
        "    t: Shared(Int) = s\n    print(get(t))\n",
        "decl_int_a_text": "main(): none\n"
        "    s: Shared(Int) = shared(1)\n"
        "    t: Shared(Text) = s\n    print(get(t))\n",
        "asignacion": "main(): none\n"
        "    s: Shared(Int) = shared(1)\n"
        "    t: Shared(Text) = shared(\"x\")\n    t = s\n    print(get(t))\n",
        "argumento": "f(x: Shared(Text)): none\n    print(get(x))\n"
        "main(): none\n    f(shared(1))\n",
        "retorno": "f(): Shared(Text)\n    return shared(1)\n"
        "main(): none\n    print(get(f()))\n",
        "permit_mal": "main(): none\n"
        "    s: Shared(Int) = shared(1)\n"
        "    p: Permit(Text) = permit(s)\n    print(get(p))\n",
        "rango_fuera": "main(): none\n"
        "    s: Shared(0..10) = shared(20)\n    print(get(s))\n",
        "int_a_rango": "main(): none\n"
        "    s: Shared(Int) = shared(20)\n"
        "    t: Shared(0..10) = s\n    print(get(t))\n",
        "rango_a_int_ok": "main(): none\n"
        "    s: Shared(0..10) = shared(5)\n"
        "    t: Shared(Int) = s\n    print(get(t))\n",
        "mismo_tipo_ok": "main(): none\n"
        "    s: Shared(Int) = shared(1)\n"
        "    t: Shared(Int) = s\n    print(get(t))\n",
    }

    def test_guards_identical(self):
        for name, text in self.CASES.items():
            with self.subTest(program=name):
                _src, _exe, _c, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)


class TestChannelHuge(RustBase):
    """T-0013: la capacidad no asigna de golpe; la cola crece."""

    def test_capacity_huge_only_prints(self):
        _src, _exe, _c, tuple_c, tuple_s = self.run_both({"main.tino":
            "main(): none\n    print(channel(999999999))\n"
            "    c = channel(9223372036854775807)\n    print(c)\n"})
        self.assertEqual(tuple_c, tuple_s)
        self.assertEqual(tuple_c[1], "<channel>\n<channel>\n")

    def test_tail_grows_and_wraps(self):
        _src, _exe, _c, tuple_c, tuple_s = self.run_both({"main.tino":
            "main(): none\n    c: Chan(Int) = channel(100)\n"
            "    i: Int = 0\n    while i < 40\n"
            "        send(c, i + 0)\n        i = i + 1\n"
            "    print(recv(c))\n    print(recv(c))\n"
            "    send(c, 99)\n    print(recv(c))\n"})
        self.assertEqual(tuple_c, tuple_s)

    def test_sender_blocked_when_wakeup(self):
        _src, _exe, _c, tuple_c, tuple_s = self.run_both({"main.tino":
            "emisor(c: Chan(Int)): none\n"
            "    send(c, 1)\n    send(c, 2)\n    send(c, 3)\n"
            "main(): none\n    c: Chan(Int) = channel(2)\n"
            "    spawn emisor(c)\n"
            "    print(recv(c))\n    print(recv(c))\n    print(recv(c))\n"})
        self.assertEqual(tuple_c, tuple_s)


class TestCliWriting(RustBase):
    """T-0019: flags desconocidos son uso, no rutas; la salida que
    se nombra es la que falla, sin dejar artefactos huerfanos."""

    def test_flags_unknown(self):
        for flag in ["--version", "-V", "--nope"]:
            with self.subTest(flag=flag):
                rc, out, err = run([self.tino, flag])
                self.assertEqual(rc, 2)
                self.assertEqual(out, "")
                self.assertTrue(err.startswith("usage: tino"), err[:200])

    def test_help_subcommands(self):
        for sub in ["run", "verify", "install"]:
            with self.subTest(subcomando=sub):
                rc, out, _err = run([self.tino, sub, "--help"])
                self.assertEqual(rc, 0)
                self.assertTrue(out.startswith("usage: tino"), out[:200])

    def test_parent_missing_names_when_executable(self):
        src = self.write("ok.tino", "main(): none\n    print(1)\n")
        exe = os.path.join(self.tmp, "no-existe", "prog")
        rc, _out, err = run([self.tino, src, "-o", exe])
        self.assertEqual(rc, 2)
        self.assertIn("cannot write " + exe, err)
        self.assertFalse(os.path.exists(exe + ".tinocert"))

    def test_certificate_impossible_not_leaves_executable(self):
        src = self.write("ok.tino", "main(): none\n    print(1)\n")
        exe = os.path.join(self.tmp, "prog")
        os.mkdir(exe + ".tinocert")
        rc, _out, err = run([self.tino, src, "-o", exe])
        self.assertEqual(rc, 2)
        self.assertIn("cannot write " + exe + ".tinocert", err)
        self.assertFalse(os.path.exists(exe))


class TestGuardsChan(RustBase):
    """T-0025: reetiquetar un Chan valida lo ya encolado contra el
    nuevo elemento (con la cola vacia el reetiquetado sigue legal)."""

    CASES = {
        "texto_a_entero_con_cola": "main(): none\n"
        "    c: Chan(Text) = channel(2)\n    send(c, \"a\")\n"
        "    d: Chan(Int) = c\n    print(recv(d))\n",
        "texto_a_entero_vacio_ok": "main(): none\n"
        "    c: Chan(Text) = channel(2)\n    d: Chan(Int) = c\n"
        "    send(d, 3)\n    print(recv(d))\n",
        "rango_a_entero_ok": "main(): none\n"
        "    c: Chan(0..10) = channel(2)\n    send(c, 5)\n"
        "    d: Chan(Int) = c\n    print(recv(d))\n",
        "entero_a_rango_mal": "main(): none\n"
        "    c: Chan(Int) = channel(2)\n    send(c, 20)\n"
        "    d: Chan(0..10) = c\n    print(recv(d))\n",
        "asignacion_mala": "main(): none\n"
        "    c: Chan(Text) = channel(2)\n    send(c, \"a\")\n"
        "    d: Chan(Int) = channel(2)\n    d = c\n    print(recv(d))\n",
        "argumento_malo": "f(x: Chan(Int)): none\n    print(recv(x))\n"
        "main(): none\n    c: Chan(Text) = channel(2)\n"
        "    send(c, \"a\")\n    f(c)\n",
        "cola_envolta_mala_al_final": "main(): none\n"
        "    c: Chan(Int) = channel(2)\n    send(c, 1)\n    send(c, 2)\n"
        "    print(recv(c))\n    send(c, 30)\n"
        "    d: Chan(0..10) = c\n    print(recv(d))\n",
        "mismo_tipo_ok": "main(): none\n"
        "    c: Chan(Int) = channel(2)\n    send(c, 7)\n"
        "    print(recv(c))\n",
    }

    def test_guards_identical(self):
        for name, text in self.CASES.items():
            with self.subTest(program=name):
                _src, _exe, _c, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)


class TestNonePrintable(RustBase):
    """T-0022: none es un escalar imprimible (directo, en listas
    literales y tipadas, en campos de struct y en retorno)."""

    CASES = {
        "directo": "main(): none\n    print(none)\n",
        "lista_literal": "main(): none\n    print([none, none])\n",
        "literal_mixta": "main(): none\n    print([1, none, true])\n",
        "variable_anotada": "main(): none\n"
        "    x: none = none\n    print(x)\n",
        "variable_inferida": "main(): none\n    x = none\n    print(x)\n",
        "lista_anotada": "main(): none\n"
        "    xs: [none] = [none, none]\n    print(xs)\n",
        "lista_inferida": "main(): none\n    xs = [none]\n    print(xs)\n",
        "campo_struct": "P=(x: none, y: Int)\nmain(): none\n"
        "    print(P(x: none, y: 2))\n    p: P = P(x: none, y: 3)\n"
        "    print(p)\n",
        "multi_argumento": "main(): none\n    print(1, none, true)\n",
        "retorno": "f(): none\n    return none\nmain(): none\n"
        "    print(f())\n",
        "parametro": "f(a: none): none\n    print(a)\nmain(): none\n"
        "    f(none)\n",
        "igualdad": "main(): none\n    print(none == none)\n"
        "    print(none <> none)\n    print(1 == none)\n"
        "    print([none] == [none])\n",
    }

    def test_none_in_all_parts(self):
        for name, text in self.CASES.items():
            with self.subTest(program=name):
                _src, _exe, _c, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)


class TestEqualityContent(RustBase):
    """T-0021: ==/<> por contenido en Text, Bytes, structs y listas."""

    CASES = {
        "bytes": "main(): none\n    b: Bytes = b\"ab\"\n"
        "    print(b == b\"ab\")\n    print(b == b\"ac\")\n"
        "    print(b <> b\"ab\")\n",
        "texto": "main(): none\n    a: Text = \"hola\"\n"
        "    print(a == \"hola\")\n    print(a == \"holaa\")\n"
        "    print(\"x\" == a)\n",
        "texto_copia": "main(): none\n    a: Text = \"xy\"\n"
        "    b: Text = a\n    print(a == b)\n    print(a <> b)\n",
        "struct_directo": "P=(x: Int, y: Int)\nmain(): none\n"
        "    print(P(x: 1, y: 2) == P(x: 1, y: 2))\n"
        "    print(P(x: 1, y: 2) == P(x: 1, y: 3))\n"
        "    print(P(x: 1, y: 2) <> P(x: 9, y: 2))\n",
        "struct_variables": "P=(x: Int)\nmain(): none\n"
        "    p: P = P(x: 5)\n    q: P = P(x: 5)\n"
        "    print(p == q)\n    print(p == P(x: 6))\n",
        "struct_con_texto": "P=(s: Text, n: Int)\nmain(): none\n"
        "    print(P(s: \"a\", n: 1) == P(s: \"a\", n: 1))\n"
        "    print(P(s: \"a\", n: 1) == P(s: \"b\", n: 1))\n",
        "struct_anidado": "Q=(v: Int)\nP=(q: Q)\nmain(): none\n"
        "    print(P(q: Q(v: 9)) == P(q: Q(v: 9)))\n"
        "    print(P(q: Q(v: 9)) == P(q: Q(v: 8)))\n",
        "lista": "main(): none\n    a: [Int] = [1, 2, 3]\n"
        "    print(a == [1, 2, 3])\n    print(a == [1, 2])\n"
        "    print(a == [1, 2, 4])\n    print([1] == [1])\n"
        "    print([] == [])\n    print([1, 2] <> [1, 3])\n",
        "lista_de_structs": "P=(x: Int)\nmain(): none\n"
        "    print([P(x: 1)] == [P(x: 1)])\n"
        "    print([P(x: 1)] == [P(x: 2)])\n"
        "    ps: [P] = [P(x: 3), P(x: 4)]\n"
        "    print(ps == [P(x: 3), P(x: 4)])\n",
        "struct_con_lista": "P=(xs: [Int])\nmain(): none\n"
        "    print(P(xs: [1, 2]) == P(xs: [1, 2]))\n"
        "    print(P(xs: [1, 2]) == P(xs: [1, 3]))\n",
        "listas_anidadas": "main(): none\n"
        "    print([[1, 2], [3]] == [[1, 2], [3]])\n"
        "    print([[1, 2]] == [[1, 3]])\n"
        "    print([[1], [2, 3]] == [[1], [2, 3]])\n",
        "listas_de_texto": "main(): none\n"
        "    print([\"a\", \"b\"] == [\"a\", \"b\"])\n"
        "    print([\"a\"] == [\"b\"])\n",
        "tipos_cruzados": "main(): none\n    print(1 == \"1\")\n"
        "    print(\"1\" == b\"1\")\n    print(true == 1)\n"
        "    print([1] == 1)\n",
        "en_condicion": "main(): none\n    s: Text = \"si\"\n"
        "    if s == \"si\"\n        print(1)\n    if s <> \"no\"\n"
        "        print(2)\n",
    }

    def test_equality_by_content(self):
        for name, text in self.CASES.items():
            with self.subTest(program=name):
                _src, _exe, _c, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)


class TestDynamicEqualityT0028(RustBase):
    """T-0028: igualdad dinamica por clase de payload en
    contenedores (EqShape::Mix) y discriminacion por rangos
    acotados de la impresora mixta. En la raiz manda `_eq` del
    espec (Bool estricto contra no-Bool); dentro de un
    contenedor manda el `==` de Python (True == 1)."""

    CASES = {
        "imprimir_union_mapas_distinto_stride": (
            "main(): none\n"
            "    xs = [[[\"a\": 1, \"b\": 2.5], [\"a\": 1]]]\n"
            "    print(xs)\n"
        ),
        "mezcla_int_texto_escalar": (
            "main(): none\n"
            "    x: Int | Text = 1\n"
            "    print(x == 1)\n"
            "    print(x == \"a\")\n"
            "    print(x == x)\n"
        ),
        "mezcla_int_texto_en_lista": (
            "main(): none\n"
            "    x: Int | Text = \"a\"\n"
            "    print(x == \"a\")\n"
            "    print(x == 1)\n"
            "    print([x] == [\"a\"])\n"
            "    print([x] == [1])\n"
        ),
        "mezcla_real_texto": (
            "main(): none\n"
            "    x: Real | Text = 1.5\n"
            "    print(x == 1.5)\n"
            "    print(x == 1)\n"
            "    print([x] == [1.5])\n"
        ),
        "mezcla_bool_raiz_y_contenedor": (
            "main(): none\n"
            "    x: Int | Text = 1\n"
            "    print(x == true)\n"
            "    print([x] == [true])\n"
            "    print(true == 1)\n"
            "    print([0] == [false])\n"
            "    print([1, true] == [true, 1])\n"
        ),
        "mezcla_bool_texto": (
            "main(): none\n"
            "    x: Bool | Text = true\n"
            "    print(x == true)\n"
            "    print(x == 1)\n"
            "    print([x] == [1])\n"
        ),
        "heterogenea_directa": (
            "main(): none\n"
            "    print([1, \"a\"] == [1, \"a\"])\n"
            "    print([1, \"a\"] == [\"a\", 1])\n"
            "    print([1, \"a\"] <> [1, \"a\"])\n"
        ),
        "mezcla_bytes": (
            "main(): none\n"
            "    x: Int | Bytes = 1\n"
            "    print(x == 1)\n"
            "    print(x == b\"a\")\n"
        ),
        "mezcla_valor_mapa": (
            "main(): none\n"
            "    m: [Text: Int | Text] = [\"a\": 1, \"b\": \"x\"]\n"
            "    print(m == m)\n"
            "    print(m[\"b\"] == \"x\")\n"
            "    print(m[\"a\"] == 1)\n"
        ),
        "contenedores_heterogeneos": (
            "main(): none\n"
            "    print([[1], [\"a\"]] == [[1], [\"a\"]])\n"
        ),
        "contenedores_heterogeneos_falso": (
            "main(): none\n"
            "    print([[1], [\"a\"]] == [[1], [2]])\n"
            "    print([[1], [\"a\"]] == [[\"a\"], [1]])\n"
            "    print([[1], [\"a\"]] <> [[1], [\"b\"]])\n"
        ),
        "contenedores_heterogeneos_vars": (
            "main(): none\n"
            "    xs = [[1], [\"a\"]]\n"
            "    ys = [[1], [\"a\"]]\n"
            "    print(xs == ys)\n"
            "    print(xs <> ys)\n"
        ),
        "contenedores_heterogeneos_bool": (
            "main(): none\n"
            "    print([[true], [1]] == [[1], [true]])\n"
        ),
        "mapas_heterogeneos_union": (
            "main(): none\n"
            "    print([[\"a\": 1], [\"a\": \"b\"]] == "
            "[[\"a\": 1], [\"a\": \"b\"]])\n"
        ),
        "mapas_heterogeneos_union_falso": (
            "main(): none\n"
            "    print([[\"a\": 1], [\"a\": \"b\"]] == "
            "[[\"a\": 1], [\"a\": \"c\"]])\n"
            "    print([[\"a\": 1], [\"a\": \"b\"]] <> "
            "[[\"a\": 1], [\"a\": \"b\"]])\n"
        ),
        "mapas_heterogeneos_union_vars": (
            "main(): none\n"
            "    xs = [[\"a\": 1], [\"a\": \"b\"]]\n"
            "    ys = [[\"a\": 1], [\"a\": \"b\"]]\n"
            "    print(xs == ys)\n"
            "    print(xs <> ys)\n"
        ),
        "dos_clases_puntero_literal": (
            "main(): none\n"
            "    print([\"a\", [1]] == [\"a\", [1]])\n"
            "    print([\"a\", [1]] == [[1], \"a\"])\n"
            "    print([\"a\", [1]] <> [\"a\", [2]])\n"
        ),
        "dos_clases_puntero_anidado": (
            "main(): none\n"
            "    print([[\"a\", [1]]] == [[\"a\", [1]]])\n"
            "    print([1, \"a\", [2]] == [1, \"a\", [2]])\n"
            "    print([1, \"a\", [2]] == [1, \"a\", [3]])\n"
        ),
        "dos_clases_mapa_literal": (
            "main(): none\n"
            "    print([\"k\": \"a\", \"j\": [1]] == "
            "[\"k\": \"a\", \"j\": [1]])\n"
            "    print([\"k\": \"a\", \"j\": [1]] == "
            "[\"j\": [1], \"k\": \"a\"])\n"
            "    print([\"k\": \"a\", \"j\": [1]] == "
            "[\"j\": [1], \"k\": \"b\"])\n"
        ),
        "entero_grande_impresion": (
            "main(): none\n"
            "    xs = [10000000, \"a\"]\n"
            "    print(xs)\n"
            "    ys = [4200000, \"a\"]\n"
            "    print(ys)\n"
        ),
        "misma_variable_heterogenea": (
            "main(): none\n"
            "    xs = [1, \"a\", [2]]\n"
            "    print(xs == xs)\n"
            "    print(xs <> xs)\n"
        ),
        "misma_variable_mapa": (
            "main(): none\n"
            "    m = [\"a\": 1, \"b\": [2]]\n"
            "    print(m == m)\n"
            "    print(m <> m)\n"
        ),
        "misma_variable_nan": (
            "main(): none\n"
            "    x = 0.0 / 0.0\n"
            "    print(x == x)\n"
            "    print([x] == [x])\n"
        ),
        # T-0028 residual: el tag de forma distingue Bool (3)
        # de Int (0) al imprimir y comparar valores que fluyen
        # por variables, listas y mapas declarados `Int | Bool`.
        "imprimir_int_bool_lista": (
            "main(): none\n"
            "    xs: [Int | Bool] = [1, true]\n"
            "    print(xs)\n"
        ),
        "imprimir_int_bool_escalar": (
            "main(): none\n"
            "    xs: [Int | Bool] = [1, true]\n"
            "    print(xs[1])\n"
        ),
        "imprimir_int_bool_variable": (
            "main(): none\n"
            "    x: Int | Bool = true\n"
            "    print(x)\n"
            "    print(x == true)\n"
            "    print(x == 1)\n"
        ),
        "push_ensancha_a_pareado": (
            "main(): none\n"
            "    xs: [Int] = [1]\n"
            "    ys = push(xs, true)\n"
            "    print(ys)\n"
            "    zs: [Bool] = [true]\n"
            "    ws = push(zs, 5)\n"
            "    print(ws)\n"
        ),
        "conversion_bool_plano_a_mezcla": (
            "main(): none\n"
            "    xs: [Bool] = [true, false]\n"
            "    ys: [Int | Bool] = xs\n"
            "    print(ys)\n"
            "    print(ys[0] == true)\n"
            "    print(ys[0] == 1)\n"
        ),
        "asignar_indice_bool_mezcla": (
            "main(): none\n"
            "    xs: [Int | Bool] = [1, 2]\n"
            "    xs[0] = true\n"
            "    print(xs)\n"
            "    print(xs[0] == true)\n"
            "    print(xs[0] == 1)\n"
        ),
        "condicion_int_bool": (
            "main(): none\n"
            "    x: Int | Bool = true\n"
            "    if x\n"
            "        print(\"si\")\n"
            "    else\n"
            "        print(\"no\")\n"
            "    xs: [Int | Bool] = [false]\n"
            "    if xs[0]\n"
            "        print(\"si\")\n"
            "    else\n"
            "        print(\"no\")\n"
        ),
    }

    def test_dynamic_equality_parity(self):
        for name, text in self.CASES.items():
            with self.subTest(program=name):
                _src, _exe, _c, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)
                self.assertEqual(tuple_s[0], 0)

    # Etapa C de la palabra de clase: un valor puntero de otra
    # clase no pertenece al destino (el rango de punteros solo
    # no discrimina: `[1]` colaba como Text y salia basura).
    FITS_CASES = {
        "fit_lista_a_texto": (
            "main(): none\n"
            "    x: Int | Text | [Int] = [1]\n"
            "    y: Text = x\n"
            "    print(y)\n"
        ),
        "fit_texto_a_lista": (
            "main(): none\n"
            "    x: Int | Text | [Int] = \"a\"\n"
            "    y: [Int] = x\n"
            "    print(y)\n"
        ),
        "fit_struct_a_texto": (
            "P = (x: Int)\n"
            "main(): none\n"
            "    x: P | Text = P(x: 1)\n"
            "    y: Text = x\n"
            "    print(y)\n"
        ),
        "fit_funcion_a_texto": (
            "doble(n: Int): Int\n    return n * 2\n"
            "main(): none\n"
            "    x: (Int): Int | Text = doble\n"
            "    y: Text = x\n"
            "    print(y)\n"
        ),
        "fit_bytes_a_texto": (
            "main(): none\n"
            "    x: Bytes | Text = b\"ab\"\n"
            "    y: Text = x\n"
            "    print(y)\n"
        ),
        "fit_lista_a_struct_id": (
            "P = (x: Int)\n"
            "main(): none\n"
            "    x: Int | Text | [Int] = [1]\n"
            "    y: P = x\n"
            "    print(y)\n"
        ),
        "fit_ok_lista": (
            "main(): none\n"
            "    x: Int | Text | [Int] = [1]\n"
            "    y: [Int] = x\n"
            "    print(y)\n"
        ),
        "fit_param_lista_a_texto": (
            "f(a: Int | Text | [Int]): none\n"
            "    y: Text = a\n"
            "    print(y)\n"
            "main(): none\n"
            "    f([1])\n"
        ),
        "literal_con_elemento_dinamico": (
            "main(): none\n"
            "    x: Text | [Int] = \"a\"\n"
            "    print([x, 1] == [\"a\", 1])\n"
        ),
    }

    def test_fits_clase_dinamica(self):
        for name, text in self.FITS_CASES.items():
            with self.subTest(program=name):
                _src, _exe, _c, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)

    # Sin forma estatica cerrable (ramas contenedoras de varias
    # clases sin palabra de clase en el heap): rc 2 honesto de
    # compilacion, nunca salida falsa. Lo escalar `Int | Bool`
    # salio de aqui al tag 3 (T-0028 residual).
    HONEST = {
        "bool_en_contenedor_dinamico": (
            "main(): none\n"
            "    x: [Int | Bool] | [Text] = [1]\n"
            "    print(x == [1])\n"
        ),
    }

    def test_dynamic_equality_honest_rc2(self):
        for name, text in self.HONEST.items():
            with self.subTest(program=name):
                src, exe, _cert, rc, err = self.compile(
                    {"main.tino": text}, name="prog_" + name)
                self.assertEqual(rc, 2, err)
                self.assertFalse(os.path.exists(exe))
                rc_s, _o, _e = run([sys.executable, SPEC, src])
                self.assertNotEqual(rc_s, 2)


    def test_dyn_print_parity(self):
        # imprimir_lista_heterogenea salio de HONEST al despacho
        # por clase (q_dyn, T-0028 etapa B): imprime como el espec.
        _src, _exe, _c, tuple_c, tuple_s = self.run_both({"main.tino":
            "main(): none\n"
            "    xs = [1, \"a\", [2]]\n"
            "    print(xs)\n"})
        self.assertEqual(tuple_c, tuple_s)
        self.assertEqual(tuple_s[0], 0)


class TestCasesDispatchT0037(RustBase):
    """T-0037: despacho de `cases`. Regresiones de la caida en
    cascada entre brazos en posicion de sentencia (sin salto al
    final del cuerpo cuando no se_hace falta el valor), patrones
    numericos comparados por forma (Int contra Real y uniones
    numericas, tambien con enteros grandes 2^53), patrones de
    texto/bytes/atomos, y la guarda runtime del patron (el
    chequeo marca `guard` con subset3 "unknown"; si el literal
    no cabe en el tipo del scrutinee, rc 1 estilo dyn-fail).
    Sin discriminacion de forma en runtime (Int | Bool, Any,
    uniones con none o con ramas de variantes): rc 2 honesto."""

    CASES = {
        "variantes_en_funcion": (
            "Color = Red | Blue | Green\n"
            "m(c: Color): Text\n"
            "    cases c\n"
            "        Red\n"
            "            \"r\"\n"
            "        Blue\n"
            "            \"b\"\n"
            "        other\n"
            "            \"g\"\n"
            "main(): none\n"
            "    print(m(Red))\n"
            "    print(m(Blue))\n"
            "    print(m(Green))\n"
        ),
        "bool_exhaustivo_sin_other": (
            "t(b: Bool): Text\n"
            "    cases b\n"
            "        true\n"
            "            \"si\"\n"
            "        false\n"
            "            \"no\"\n"
            "main(): none\n"
            "    print(t(true))\n"
            "    print(t(false))\n"
        ),
        "int_en_main_sentencia": (
            "main(): none\n"
            "    x = 9\n"
            "    cases x\n"
            "        1\n"
            "            print(\"uno\")\n"
            "        other\n"
            "            print(\"otro\")\n"
        ),
        "int_en_bucle": (
            "main(): none\n"
            "    i = 0\n"
            "    while i < 3\n"
            "        i = i + 1\n"
            "        cases i\n"
            "            1\n"
            "                print(\"uno\")\n"
            "            other\n"
            "                print(\"varios\")\n"
        ),
        "int_valor_de_cola": (
            "f(x: Int): Text\n"
            "    cases x\n"
            "        1\n"
            "            \"uno\"\n"
            "        other\n"
            "            \"otro\"\n"
            "main(): none\n"
            "    print(f(1))\n"
            "    print(f(9))\n"
        ),
        "patron_texto": (
            "f(s: Text): Text\n"
            "    cases s\n"
            "        \"a\"\n"
            "            \"es a\"\n"
            "        other\n"
            "            \"otra\"\n"
            "main(): none\n"
            "    print(f(\"a\"))\n"
            "    print(f(\"b\"))\n"
            "    print(f(\"\"))\n"
        ),
        "patron_bytes": (
            "f(s: Bytes): Text\n"
            "    cases s\n"
            "        b\"a\"\n"
            "            \"es a\"\n"
            "        other\n"
            "            \"otra\"\n"
            "main(): none\n"
            "    print(f(b\"a\"))\n"
            "    print(f(b\"b\"))\n"
        ),
        "patron_float": (
            "f(x: Real): Text\n"
            "    cases x\n"
            "        1.5\n"
            "            \"uno y medio\"\n"
            "        other\n"
            "            \"otro\"\n"
            "main(): none\n"
            "    print(f(1.5))\n"
            "    print(f(2.5))\n"
        ),
        "patron_negativo": (
            "f(x: Int): Text\n"
            "    cases x\n"
            "        -1\n"
            "            \"menos uno\"\n"
            "        other\n"
            "            \"otro\"\n"
            "main(): none\n"
            "    print(f(-1))\n"
            "    print(f(2))\n"
        ),
        "patron_int_en_real": (
            "f(x: Real): Text\n"
            "    cases x\n"
            "        2\n"
            "            \"casa\"\n"
            "        other\n"
            "            \"otro\"\n"
            "main(): none\n"
            "    print(f(2.0))\n"
            "    print(f(3.0))\n"
        ),
        "patron_int_neg_en_real": (
            "f(x: Real): Text\n"
            "    cases x\n"
            "        -2\n"
            "            \"casa\"\n"
            "        other\n"
            "            \"otro\"\n"
            "main(): none\n"
            "    print(f(-2.0))\n"
        ),
        "patron_int_grande_en_real": (
            "f(x: Real): Text\n"
            "    cases x\n"
            "        9007199254740993\n"
            "            \"casa\"\n"
            "        other\n"
            "            \"otro\"\n"
            "main(): none\n"
            "    print(f(9007199254740992.0))\n"
        ),
        "union_patron_int_ambas_formas": (
            "f(x: Int | Real): Text\n"
            "    cases x\n"
            "        2\n"
            "            \"casa\"\n"
            "        other\n"
            "            \"otro\"\n"
            "main(): none\n"
            "    print(f(2))\n"
            "    print(f(2.0))\n"
            "    print(f(3))\n"
        ),
        "union_patron_float_ambas_formas": (
            "f(x: Int | Real): Text\n"
            "    cases x\n"
            "        2.0\n"
            "            \"casa\"\n"
            "        other\n"
            "            \"otro\"\n"
            "main(): none\n"
            "    print(f(2))\n"
            "    print(f(2.0))\n"
            "    print(f(3.0))\n"
        ),
        "retorno_en_brazos": (
            "f(x: Int): [Int]\n"
            "    cases x\n"
            "        1\n"
            "            return [1]\n"
            "        other\n"
            "            return [2]\n"
            "main(): none\n"
            "    print(f(1))\n"
            "    print(f(9))\n"
        ),
        "return_dentro_de_brazo": (
            "f(x: Int): Text\n"
            "    cases x\n"
            "        1\n"
            "            return \"uno\"\n"
            "        other\n"
            "            return \"otro\"\n"
            "    return \"nunca\"\n"
            "main(): none\n"
            "    print(f(1))\n"
            "    print(f(5))\n"
        ),
        "scrutinee_llamada": (
            "g(): Int\n"
            "    print(7)\n"
            "    return 9\n"
            "f(x: Int): Text\n"
            "    cases g()\n"
            "        1\n"
            "            \"uno\"\n"
            "        other\n"
            "            \"otro\"\n"
            "main(): none\n"
            "    print(f(0))\n"
        ),
        "where_patron_que_cabe": (
            "Positivo = x: Int where x > 0\n"
            "f(x: Positivo): Text\n"
            "    cases x\n"
            "        5\n"
            "            \"casa\"\n"
            "        other\n"
            "            \"otro\"\n"
            "main(): none\n"
            "    print(f(5))\n"
        ),
        "rango_float_entero_que_cabe": (
            "Age = 0..150\n"
            "f(x: Age): Text\n"
            "    cases x\n"
            "        100.0\n"
            "            \"casa\"\n"
            "        other\n"
            "            \"otro\"\n"
            "main(): none\n"
            "    print(f(100))\n"
        ),
    }

    def test_cases_parity(self):
        for name, text in self.CASES.items():
            with self.subTest(program=name):
                _src, _exe, _c, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)
                self.assertEqual(tuple_s[0], 0)

    # La guarda del patron falla en runtime (rc 1) o el chequeo
    # rechaza el patron (rc 2): tupla completa identica al espec.
    CASES_RC = {
        "guarda_float_en_int": (
            "f(x: Int): Text\n"
            "    cases x\n"
            "        1.5\n"
            "            \"casa\"\n"
            "        other\n"
            "            \"otro\"\n"
            "main(): none\n"
            "    print(f(1))\n"
        ),
        "guarda_float_cero_en_int": (
            "f(x: Int): none\n"
            "    cases x\n"
            "        0.0\n"
            "            print(\"casa\")\n"
            "        other\n"
            "            print(\"otro\")\n"
            "main(): none\n"
            "    f(1)\n"
        ),
        "guarda_float_en_union_sin_real": (
            "f(x: Int | Text): Text\n"
            "    cases x\n"
            "        1.5\n"
            "            \"casa\"\n"
            "        other\n"
            "            \"otro\"\n"
            "main(): none\n"
            "    print(f(1))\n"
        ),
        "guarda_float_en_rango": (
            "Age = 0..150\n"
            "f(x: Age): Text\n"
            "    cases x\n"
            "        1.5\n"
            "            \"casa\"\n"
            "        other\n"
            "            \"otro\"\n"
            "main(): none\n"
            "    print(f(5))\n"
        ),
        "guarda_int_en_lista": (
            "f(x: [Int]): Text\n"
            "    cases x\n"
            "        2\n"
            "            \"casa\"\n"
            "        other\n"
            "            \"otro\"\n"
            "main(): none\n"
            "    print(f([2]))\n"
        ),
        "guarda_int_neg_en_lista": (
            "f(x: [Int]): Text\n"
            "    cases x\n"
            "        -2\n"
            "            \"casa\"\n"
            "        other\n"
            "            \"otro\"\n"
            "main(): none\n"
            "    print(f([-2]))\n"
        ),
        "guarda_texto_en_lista": (
            "f(x: [Text]): Text\n"
            "    cases x\n"
            "        \"a\"\n"
            "            \"casa\"\n"
            "        other\n"
            "            \"otro\"\n"
            "main(): none\n"
            "    print(f([\"a\"]))\n"
        ),
        "guarda_bytes_en_lista": (
            "f(x: [Bytes]): Text\n"
            "    cases x\n"
            "        b\"a\"\n"
            "            \"casa\"\n"
            "        other\n"
            "            \"otro\"\n"
            "main(): none\n"
            "    print(f([b\"a\"]))\n"
        ),
        "guarda_despues_de_primer_brazo": (
            "f(x: Int): Text\n"
            "    cases x\n"
            "        2\n"
            "            \"dos\"\n"
            "        1.5\n"
            "            \"casa\"\n"
            "        other\n"
            "            \"otro\"\n"
            "main(): none\n"
            "    print(f(2))\n"
            "    print(f(3))\n"
        ),
        "guarda_where_int_fuera": (
            "Positivo = x: Int where x > 0\n"
            "f(x: Positivo): Text\n"
            "    cases x\n"
            "        0\n"
            "            \"casa\"\n"
            "        other\n"
            "            \"otro\"\n"
            "main(): none\n"
            "    print(f(5))\n"
        ),
        "guarda_where_real_cero": (
            "Pos = x: Real where x > 0.0\n"
            "f(x: Pos): Text\n"
            "    cases x\n"
            "        0.0\n"
            "            \"casa\"\n"
            "        other\n"
            "            \"otro\"\n"
            "main(): none\n"
            "    print(f(1.5))\n"
        ),
    }

    def test_cases_parity_errores(self):
        for name, text in self.CASES_RC.items():
            with self.subTest(program=name):
                _src, _exe, _c, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)
                self.assertEqual(tuple_s[0], 1)

    # Patrones que el chequeo rechaza (rc 2): stderr completo
    # identico al espec, con su linea `= help:`.
    CASES_RC2 = {
        "patron_negativo_flotante_invalido": (
            "f(x: Real): Text\n"
            "    cases x\n"
            "        -1.5\n"
            "            \"neg\"\n"
            "        other\n"
            "            \"otro\"\n"
            "main(): none\n"
            "    print(f(-1.5))\n"
        ),
        "patron_expresion_invalida": (
            "f(x: Real): Text\n"
            "    cases x\n"
            "        0.0 / 0.0\n"
            "            \"casa\"\n"
            "        other\n"
            "            \"otro\"\n"
            "main(): none\n"
            "    print(f(1.5))\n"
        ),
    }

    def test_cases_parity_rechazo(self):
        for name, text in self.CASES_RC2.items():
            with self.subTest(program=name):
                src, _exe, _cert, rc_c, err_c = self.compile(
                    {"main.tino": text})
                rc_s, _out_s, err_s = run([sys.executable, SPEC, src])
                self.assertEqual((rc_c, err_c), (rc_s, err_s))
                self.assertEqual(rc_c, 2)
                self.assertIn("= help: use a variant name, a number, "
                              "true/false, or text", err_c)

    # Sin discriminacion de forma en runtime para el scrutinee
    # (Int | Bool, Bool | Real, Any, Real | none, Int | variantes):
    # rc 2 honesto de compilacion, nunca salida falsa ni crash.
    HONEST = {
        "patron_int_en_int_bool": (
            "f(x: Int | Bool): Text\n"
            "    cases x\n"
            "        1\n"
            "            \"casa\"\n"
            "        other\n"
            "            \"otro\"\n"
            "main(): none\n"
            "    print(f(true))\n"
            "    print(f(1))\n"
        ),
        "patron_bool_en_int_bool": (
            "f(x: Int | Bool): Text\n"
            "    cases x\n"
            "        true\n"
            "            \"casa\"\n"
            "        other\n"
            "            \"otro\"\n"
            "main(): none\n"
            "    print(f(1))\n"
            "    print(f(true))\n"
        ),
        "patron_int_en_bool_real": (
            "f(x: Bool | Real): Text\n"
            "    cases x\n"
            "        1\n"
            "            \"casa\"\n"
            "        other\n"
            "            \"otro\"\n"
            "main(): none\n"
            "    print(f(true))\n"
            "    print(f(1.0))\n"
        ),
        "patron_float_en_bool_real": (
            "f(x: Bool | Real): Text\n"
            "    cases x\n"
            "        1.0\n"
            "            \"casa\"\n"
            "        other\n"
            "            \"otro\"\n"
            "main(): none\n"
            "    print(f(true))\n"
            "    print(f(1.0))\n"
        ),
        "scrutinee_any_texto": (
            "f(x: Any): Text\n"
            "    cases x\n"
            "        \"a\"\n"
            "            \"casa\"\n"
            "        other\n"
            "            \"otro\"\n"
            "main(): none\n"
            "    print(f(2))\n"
        ),
        "scrutinee_any_real": (
            "f(x: Any): Text\n"
            "    cases x\n"
            "        1.5\n"
            "            \"casa\"\n"
            "        other\n"
            "            \"otro\"\n"
            "main(): none\n"
            "    print(f(1.5))\n"
        ),
        "patron_int_en_int_variantes": (
            "Color = Red | Blue\n"
            "f(x: Int | Color): Text\n"
            "    cases x\n"
            "        0\n"
            "            \"casa\"\n"
            "        other\n"
            "            \"otro\"\n"
            "main(): none\n"
            "    print(f(0))\n"
            "    print(f(Red))\n"
        ),
        "patron_real_en_real_none": (
            "f(x: Real | none): Text\n"
            "    cases x\n"
            "        1.5\n"
            "            \"casa\"\n"
            "        other\n"
            "            \"otro\"\n"
            "main(): none\n"
            "    print(f(none))\n"
            "    print(f(1.5))\n"
        ),
    }

    def test_cases_honest_rc2(self):
        for name, text in self.HONEST.items():
            with self.subTest(program=name):
                src, exe, _cert, rc, err = self.compile(
                    {"main.tino": text}, name="prog_" + name)
                self.assertEqual(rc, 2, err)
                self.assertFalse(os.path.exists(exe))
                rc_s, _o, _e = run([sys.executable, SPEC, src])
                self.assertEqual(rc_s, 0)


class TestAudit14T0038(RustBase):
    """T-0038 (auditoria audit14): `cases` dentro de `each`
    segfaultaba (el scrutinee compartia `lp1` con el cursor del
    bucle; ahora slot dedicado `lp3`); la clausura recursiva por
    autocaptura segfaultaba (captura sin enlace cargaba [rbp+0];
    espejo de `_fill_caps`: se liga antes y se parchea al guardar);
    la mutacion de una captura persistia entre llamadas (snapshot
    por llamada: copia superficial del objeto cierre al entrar,
    como `dict(fd.caps)` del espec; la mutacion por camino de un
    agregado capturado si persiste, como en el espec). De paso:
    el error de fnlit multilinea subraya 1 caracter como el espec
    y la compuerta de imprimir `Any` no aparece en cascada junto
    a errores genuinos del checker."""

    PARITY = {
        "skip_en_cases": (
            "main(): none\n"
            "    each v in [1, 2, 3]\n"
            "        cases v\n"
            "            2\n"
            "                skip\n"
            "            other\n"
            "                print(v)\n"
        ),
        "stop_en_cases_en_each": (
            "main(): none\n"
            "    each v in [1, 2, 3, 4]\n"
            "        cases v\n"
            "            3\n"
            "                stop\n"
            "            other\n"
            "                print(v)\n"
            "    print(\"done\")\n"
        ),
        "each_en_cases_anidado": (
            "main(): none\n"
            "    x = 2\n"
            "    cases x\n"
            "        2\n"
            "            each v in [10, 20, 30]\n"
            "                cases v\n"
            "                    20\n"
            "                        skip\n"
            "                    other\n"
            "                        print(v)\n"
            "        other\n"
            "            print(0)\n"
        ),
        "cases_en_each_real": (
            "main(): none\n"
            "    each v in [1.5, 2.0, 3.5]\n"
            "        cases v\n"
            "            2.0\n"
            "                print(\"two\")\n"
            "            other\n"
            "                print(v)\n"
        ),
        "clausura_recursiva": (
            "main(): none\n"
            "    f = (n: Int): Int\n"
            "        if n <= 1\n"
            "            return 1\n"
            "        return n * f(n - 1)\n"
            "    print(f(15))\n"
            "    print(f(5))\n"
        ),
        "autocaptura_reasignada_captura_la_anterior": (
            "main(): none\n"
            "    f = (n: Int): Int\n"
            "        return 1000 + n\n"
            "    f = (n: Int): Int\n"
            "        if n <= 1\n"
            "            return 1\n"
            "        return n * f(n - 1)\n"
            "    print(f(3))\n"
        ),
        "recursiva_en_lista": (
            "main(): none\n"
            "    f = (n: Int): Int\n"
            "        if n <= 1\n"
            "            return 1\n"
            "        return n * f(n - 1)\n"
            "    fs = [f]\n"
            "    print(fs[0](5))\n"
            "    g = fs[0]\n"
            "    print(g(4))\n"
        ),
        "captura_mutacion_no_persiste": (
            "main(): none\n"
            "    n = 0\n"
            "    inc = (): Int\n"
            "        n = n + 1\n"
            "        return n\n"
            "    print(inc())\n"
            "    print(n)\n"
            "    n = 100\n"
            "    print(inc())\n"
        ),
        "captura_mutacion_via_otra_clausura": (
            "main(): none\n"
            "    n = 0\n"
            "    g = (): Int\n"
            "        n = n + 1\n"
            "        return n\n"
            "    h = (): Int\n"
            "        return g()\n"
            "    print(h())\n"
            "    print(h())\n"
            "    print(g())\n"
        ),
        "captura_camino_si_persiste": (
            "main(): none\n"
            "    xs = [1, 2]\n"
            "    g = (): Int\n"
            "        xs[0] = xs[0] + 10\n"
            "        return xs[0]\n"
            "    print(g())\n"
            "    print(g())\n"
            "    print(xs[0])\n"
        ),
        "captura_real_mutada": (
            "main(): none\n"
            "    x = 2.5\n"
            "    g = (): Real\n"
            "        x = 3\n"
            "        return x\n"
            "    print(g())\n"
            "    print(g())\n"
            "    print(x)\n"
        ),
        "captura_real_forma_entera": (
            "main(): none\n"
            "    x: Real = 2.0\n"
            "    g = (): Bool\n"
            "        x = 7\n"
            "        return x == 7.0\n"
            "    print(g())\n"
            "    print(g())\n"
            "    print(x)\n"
        ),
        "recursiva_con_captura_mutada": (
            "main(): none\n"
            "    n = 0\n"
            "    f = (k: Int): Int\n"
            "        n = n + 1\n"
            "        if k <= 0\n"
            "            return n\n"
            "        return f(k - 1)\n"
            "    print(f(3))\n"
            "    print(f(3))\n"
            "    print(n)\n"
        ),
        "anidada_dentro_de_recursiva": (
            "main(): none\n"
            "    base = 100\n"
            "    f = (k: Int): Int\n"
            "        g = (m: Int): Int\n"
            "            return base + m + k\n"
            "        if k <= 0\n"
            "            return g(1)\n"
            "        return f(k - 1) + g(2)\n"
            "    print(f(2))\n"
            "    print(f(0))\n"
        ),
        "mutacion_y_luego_interna": (
            "main(): none\n"
            "    n = 10\n"
            "    g = (): Int\n"
            "        n = n + 5\n"
            "        h = (): Int\n"
            "            return n\n"
            "        return h()\n"
            "    print(g())\n"
            "    print(g())\n"
            "    print(n)\n"
        ),
    }

    REJECTED = {
        "autocaptura_tipada_es_desconocida": (
            "main(): none\n"
            "    f: (Int): Int = (n: Int): Int\n"
            "        if n <= 1\n"
            "            return 1\n"
            "        return n * f(n - 1)\n"
            "    print(f(5))\n"
        ),
        "fnlit_multilinea_en_lista": (
            "main(): none\n"
            "    fs = [(x: Int): Int\n"
            "        return x + 1, (x: Int): Int\n"
            "        return x * 2]\n"
            "    print(fs[0](10))\n"
        ),
        "spawn_forma_call_canal": (
            "prod(c: Chan([Int])): none\n"
            "    send(c, [1, 2])\n"
            "main(): none\n"
            "    c = channel(1)\n"
            "    spawn(prod(c))\n"
            "    print(recv(c))\n"
        ),
        "spawn_forma_call_clausura": (
            "main(): none\n"
            "    c = channel(1)\n"
            "    f = (): none\n"
            "        send(c, 42)\n"
            "    spawn(f())\n"
            "    print(recv(c))\n"
        ),
    }

    def test_parity(self):
        for name, text in self.PARITY.items():
            with self.subTest(program=name):
                _src, _exe, _cert, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_s[0], 0)
                self.assertEqual(tuple_c, tuple_s)

    def _both_errors(self, files):
        src, _exe, _cert, rc_c, err_c = self.compile(files)
        rc_s, _out_s, err_s = run([sys.executable, SPEC, src])
        return rc_c, err_c, rc_s, err_s

    def test_rejected_same_as_spec(self):
        for name, text in self.REJECTED.items():
            with self.subTest(program=name):
                rc_c, err_c, rc_s, err_s = self._both_errors(
                    {"main.tino": text})
                self.assertEqual((rc_c, rc_s), (2, 2))
                self.assertEqual(err_c, err_s)

    def test_any_print_gate_alone_still_honest(self):
        """Sin errores genuinos, la compuerta sigue siendo el
        rechazo honesto (el espec si imprime `Any`)."""
        _src, exe, _cert, rc, err = self.compile({"main.tino":
            "main(): none\n"
            "    c = channel(1)\n"
            "    print(recv(c))\n"}, name="prog_recv_any")
        self.assertEqual(rc, 2, err)
        self.assertFalse(os.path.exists(exe))
        self.assertIn("cannot print a value of type Any", err)


class TestChannelInference(RustBase):
    """Inferencia del elemento de canal desde los `send`
    (check_block2): un canal inferido `Chan(Any)` se refina a
    la union de los tipos enviados por nombre directo, sin
    escapes ni `send`/`recv` de usuario. La pasada refinada
    limpia retira la compuerta `Any` de imprimir/recibir."""

    CASES = {
        "envio_int_directo": (
            "main(): none\n"
            "    x = channel(1)\n"
            "    send(x, 5)\n"
            "    print(recv(x))\n"
        ),
        "envio_texto_directo": (
            "main(): none\n"
            "    x = channel(1)\n"
            "    send(x, \"a\")\n"
            "    print(recv(x))\n"
        ),
        "envio_bool_directo": (
            "main(): none\n"
            "    x = channel(1)\n"
            "    send(x, true)\n"
            "    print(recv(x))\n"
        ),
        "recv_a_variable": (
            "main(): none\n"
            "    x = channel(1)\n"
            "    send(x, 5)\n"
            "    y = recv(x)\n"
            "    print(y)\n"
        ),
        "recv_en_comparacion": (
            "main(): none\n"
            "    x = channel(1)\n"
            "    send(x, 5)\n"
            "    print(recv(x) == 5)\n"
        ),
        "envios_heterogeneos": (
            "main(): none\n"
            "    x = channel(2)\n"
            "    send(x, 5)\n"
            "    send(x, \"a\")\n"
            "    print(recv(x))\n"
        ),
        "cadena_dos_canales": (
            "main(): none\n"
            "    x = channel(1)\n"
            "    y = channel(1)\n"
            "    send(x, 5)\n"
            "    send(y, recv(x))\n"
            "    print(recv(y))\n"
        ),
        "cadena_tres_canales": (
            "main(): none\n"
            "    x = channel(1)\n"
            "    y = channel(1)\n"
            "    z = channel(1)\n"
            "    send(x, 5)\n"
            "    send(y, recv(x))\n"
            "    send(z, recv(y))\n"
            "    print(recv(z))\n"
        ),
        "cadena_heterogenea": (
            "main(): none\n"
            "    x = channel(2)\n"
            "    y = channel(2)\n"
            "    send(x, 5)\n"
            "    send(x, \"a\")\n"
            "    send(y, recv(x))\n"
            "    send(y, recv(x))\n"
            "    print(recv(y))\n"
            "    print(recv(y))\n"
        ),
        "dos_recv_en_orden": (
            "main(): none\n"
            "    x = channel(2)\n"
            "    send(x, 5)\n"
            "    send(x, 6)\n"
            "    print(recv(x))\n"
            "    print(recv(x))\n"
        ),
        # T-0033: canal inferido pasado a un parametro `Chan(T)`
        # declarado (directo o `spawn`): el refinado incorpora
        # el elemento declarado del parametro.
        "canal_via_llamada_directa": (
            "emisor(c: Chan(Int)): none\n"
            "    send(c, 3)\n"
            "main(): none\n"
            "    c = channel(1)\n"
            "    emisor(c)\n"
            "    print(recv(c))\n"
        ),
        "canal_directo_y_parametro": (
            "emisor(c: Chan(Int)): none\n"
            "    send(c, 3)\n"
            "main(): none\n"
            "    c = channel(2)\n"
            "    send(c, 7)\n"
            "    emisor(c)\n"
            "    print(recv(c))\n"
            "    print(recv(c))\n"
        ),
        # T-0032: reetiquetado de un canal inferido a `Chan(T)`
        # con la cola compatible o vacia: paridad (la guarda
        # camina la cola y acepta).
        "canal_decl_compatible": (
            "main(): none\n"
            "    c = channel(1)\n"
            "    send(c, \"a\")\n"
            "    d: Chan(Text) = c\n"
            "    print(recv(d))\n"
        ),
        "canal_decl_vacio": (
            "main(): none\n"
            "    c = channel(1)\n"
            "    d: Chan(Text) = c\n"
            "    send(d, \"a\")\n"
            "    print(recv(d))\n"
        ),
        "canal_arg_vacio": (
            "emisor(c: Chan(Text)): none\n"
            "    send(c, \"a\")\n"
            "    print(recv(c))\n"
            "main(): none\n"
            "    c = channel(1)\n"
            "    emisor(c)\n"
        ),
        "canal_via_spawn": (
            "emisor(c: Chan(Int)): none\n"
            "    send(c, 3)\n"
            "main(): none\n"
            "    x = channel(1)\n"
            "    spawn emisor(x)\n"
            "    print(recv(x))\n"
        ),
    }

    def test_channel_inference_parity(self):
        for name, text in self.CASES.items():
            with self.subTest(program=name):
                _src, _exe, _c, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)
                self.assertEqual(tuple_s[0], 0)

    # Con escape (alias, almacenado, envio de un `recv` sin
    # refinar) o sin envios no hay elemento cerrable: rc 2
    # honesto de compilacion, nunca salida falsa.
    HONEST = {
        "canal_con_alias": (
            "main(): none\n"
            "    x = channel(1)\n"
            "    y = x\n"
            "    send(y, 5)\n"
            "    print(recv(x))\n"
        ),
        "canal_en_lista": (
            "main(): none\n"
            "    x = channel(1)\n"
            "    xs = [x]\n"
            "    send(xs[0], 5)\n"
            "    print(recv(x))\n"
        ),
        "envio_desde_otro_recv": (
            "main(): none\n"
            "    x = channel(1)\n"
            "    z = channel(1)\n"
            "    send(x, recv(z))\n"
            "    print(recv(x))\n"
        ),
        "sin_envios": (
            "main(): none\n"
            "    x = channel(1)\n"
            "    print(recv(x))\n"
        ),
        # T-0033: el callee reenvia el parametro a otro canal:
        # su elemento ya no acota lo que puede llegar, asi que
        # no hay refinado (rc 2 honesto, nunca salida falsa).
        "parametro_reenviado": (
            "otro(d: Chan(Text)): none\n"
            "    send(d, \"a\")\n"
            "emisor(c: Chan(Int)): none\n"
            "    otro(c)\n"
            "main(): none\n"
            "    c = channel(1)\n"
            "    emisor(c)\n"
            "    print(recv(c))\n"
        ),
        # T-0033: el mismo canal va a parametros con elementos
        # distintos: no hay un unico elemento que cerrar.
        "parametros_de_elementos_distintos": (
            "emisor_i(c: Chan(Int)): none\n"
            "    send(c, 3)\n"
            "emisor_t(c: Chan(Text)): none\n"
            "    send(c, \"a\")\n"
            "main(): none\n"
            "    c = channel(2)\n"
            "    emisor_i(c)\n"
            "    emisor_t(c)\n"
            "    print(recv(c))\n"
        ),
    }

    # El espec rechaza en estatico la aritmetica y los unarios
    # sobre un `recv` de canal inferido (`Any`): el refinado no
    # los vuelve validos. Paridad estatica exacta (rc 2 y
    # primera linea de error identicas).
    STATIC = {
        "aritmetica_recv": (
            "main(): none\n"
            "    x = channel(1)\n"
            "    send(x, 5)\n"
            "    print(recv(x) + 1)\n"
        ),
        "aritmetica_recv_via_var": (
            "main(): none\n"
            "    x = channel(1)\n"
            "    send(x, 5)\n"
            "    y = recv(x)\n"
            "    print(y + 1)\n"
        ),
        "negativo_recv": (
            "main(): none\n"
            "    x = channel(1)\n"
            "    send(x, 5)\n"
            "    print(-recv(x))\n"
        ),
        "not_recv": (
            "main(): none\n"
            "    x = channel(1)\n"
            "    send(x, true)\n"
            "    print(not recv(x))\n"
        ),
        "ambos_recv_aritmetica": (
            "main(): none\n"
            "    x = channel(1)\n"
            "    z = channel(1)\n"
            "    send(x, 5)\n"
            "    send(z, 6)\n"
            "    print(recv(x) + recv(z))\n"
        ),
    }

    def test_channel_any_arithmetic_static(self):
        for name, text in self.STATIC.items():
            with self.subTest(program=name):
                src, exe, _cert, rc, err_c = self.compile(
                    {"main.tino": text}, name="prog_" + name)
                self.assertEqual(rc, 2, err_c)
                self.assertFalse(os.path.exists(exe))
                rc_s, out_s, err_s = run([sys.executable, SPEC, src])
                self.assertEqual(rc_s, 2)
                self.assertEqual(out_s, "")
                self.assertEqual(err_c.splitlines()[0],
                                 err_s.splitlines()[0])

    def test_channel_inference_honest_rc2(self):
        for name, text in self.HONEST.items():
            with self.subTest(program=name):
                src, exe, _cert, rc, err = self.compile(
                    {"main.tino": text}, name="prog_" + name)
                self.assertEqual(rc, 2, err)
                self.assertFalse(os.path.exists(exe))
                rc_s, _o, _e = run([sys.executable, SPEC, src])
                self.assertNotEqual(rc_s, 2)


    def test_channel_param_refine_module(self):
        # T-0033 via `use`: el callee vive en otro archivo
        # (llamada directa y `spawn`).
        lib = (
            "emite(c: Chan(Int)): none\n"
            "    send(c, 9)\n"
        )
        mains = {
            "mod_directo": (
                "use \"lib.tino\"\n"
                "main(): none\n"
                "    c = channel(1)\n"
                "    emite(c)\n"
                "    print(recv(c))\n"
            ),
            "mod_spawn": (
                "use \"lib.tino\"\n"
                "main(): none\n"
                "    c = channel(1)\n"
                "    spawn emite(c)\n"
                "    print(recv(c))\n"
            ),
        }
        for name, main in mains.items():
            with self.subTest(program=name):
                _src, _exe, _c, tuple_c, tuple_s = self.run_both(
                    {"main.tino": main, "lib.tino": lib})
                self.assertEqual(tuple_c, tuple_s)
                self.assertEqual(tuple_s[0], 0)


    def test_chan_any_retag_fit_runtime(self):
        # T-0032: un canal inferido (`Chan(Any)`) reetiquetado a
        # `Chan(T)` por declaracion, argumento o retorno, con la
        # cola de otra clase, NO debe segfaultar: la guarda
        # camina la cola y falla rc 1 con el mensaje de ajuste
        # antes de que nadie toque el payload. El espec, por
        # dinamico, imprime el valor real (rc 0): divergencia
        # honesta documentada, nunca crash ni salida falsa.
        cases = {
            "decl_entero_a_texto": (
                "main(): none\n"
                "    c = channel(1)\n"
                "    send(c, 5)\n"
                "    d: Chan(Text) = c\n"
                "    print(recv(d))\n"
            ),
            "arg_con_escape": (
                "emisor(c: Chan(Text)): none\n"
                "    print(recv(c))\n"
                "main(): none\n"
                "    c = channel(1)\n"
                "    y = c\n"
                "    send(y, 5)\n"
                "    emisor(c)\n"
            ),
            "retorno_entero_a_texto": (
                "fabrica(): Chan(Text)\n"
                "    c = channel(1)\n"
                "    send(c, 5)\n"
                "    y = c\n"
                "    return c\n"
                "main(): none\n"
                "    d = fabrica()\n"
                "    print(recv(d))\n"
            ),
            "decl_entero_a_lista": (
                "main(): none\n"
                "    c = channel(1)\n"
                "    send(c, 5)\n"
                "    d: Chan([Int]) = c\n"
                "    print(recv(d))\n"
            ),
            "decl_float_a_texto": (
                "main(): none\n"
                "    c = channel(1)\n"
                "    send(c, 1.5)\n"
                "    d: Chan(Text) = c\n"
                "    print(recv(d))\n"
            ),
        }
        for name, text in cases.items():
            with self.subTest(program=name):
                src, exe, _cert, rc, err = self.compile(
                    {"main.tino": text}, name="prog_" + name)
                self.assertEqual(rc, 0, err)
                rc_c, out_c, err_c = run([exe])
                self.assertEqual(rc_c, 1, err_c)
                self.assertEqual(out_c, "")
                self.assertIn("does not fit Chan(", err_c)
                rc_s, _o, _e = run([sys.executable, SPEC, src])
                self.assertEqual(rc_s, 0)


class TestValueSemanticsT0034(RustBase):
    """T-0034: semantica de valor del espec. Asignaciones,
    argumentos, retornos, capturas y construcciones copian los
    agregados: mutar una fuente nunca se ve en otro contenedor
    que la haya embebido, ni al reves. La copia va en la
    construccion de literales/registros, en el guardado por
    ruta (hoja pareada; plana y mapa ya copiaban), en `push` y
    en las fronteras cuando el valor viene de una union
    (`[Int]|none` de una lectura de mapa)."""

    CASES = {
        "literal_snapshot": (
            "main(): none\n"
            "    inner = [1, 2]\n"
            "    outer = [inner]\n"
            "    inner[0] = 99\n"
            "    print(outer[0][0])\n"
            "    print(inner[0])\n"
        ),
        "ruta_por_lista": (
            "main(): none\n"
            "    inner = [1, 2]\n"
            "    outer = [inner]\n"
            "    outer[0][0] = 7\n"
            "    print(inner[0])\n"
            "    print(outer[0][0])\n"
        ),
        "mapa_en_lista": (
            "main(): none\n"
            "    inner = [1, 2]\n"
            "    m = [\"a\": 1]\n"
            "    outer = [m]\n"
            "    m[\"a\"] = 99\n"
            "    print(outer[0][\"a\"])\n"
        ),
        "construccion_profunda": (
            "main(): none\n"
            "    inner = [[1]]\n"
            "    outer = [inner]\n"
            "    inner[0][0] = 99\n"
            "    print(outer[0][0][0])\n"
        ),
        "registro_embebe": (
            "Punto = (x: Int, y: [Int])\n"
            "main(): none\n"
            "    inner = [1, 2]\n"
            "    p = Punto(x: 1, y: inner)\n"
            "    inner[0] = 99\n"
            "    print(p.y[0])\n"
        ),
        "registro_ruta": (
            "Punto = (x: Int, y: [Int])\n"
            "main(): none\n"
            "    inner = [1, 2]\n"
            "    p = Punto(x: 1, y: inner)\n"
            "    p.y[0] = 99\n"
            "    print(inner[0])\n"
        ),
        "push_valor": (
            "main(): none\n"
            "    inner = [1, 2]\n"
            "    base: [[Int]] = []\n"
            "    r = push(base, inner)\n"
            "    inner[0] = 99\n"
            "    print(r[0][0])\n"
        ),
        "push_elementos": (
            "main(): none\n"
            "    xs = [[1]]\n"
            "    r = push(xs, [2])\n"
            "    r[0][0] = 99\n"
            "    print(xs[0][0])\n"
        ),
        "lectura_mapa_declarada": (
            "main(): none\n"
            "    inner = [1, 2]\n"
            "    m = [\"k\": inner]\n"
            "    v: [Int] = m[\"k\"]\n"
            "    v[0] = 99\n"
            "    print(inner[0])\n"
        ),
        "asignacion_profunda": (
            "main(): none\n"
            "    a = [[1, 2]]\n"
            "    b = a\n"
            "    b[0][0] = 99\n"
            "    print(a[0][0])\n"
            "    print(b[0][0])\n"
        ),
        "argumento_union": (
            "toca(change xs: [Int]): none\n"
            "    xs[0] = 99\n"
            "main(): none\n"
            "    inner = [1, 2]\n"
            "    m = [\"k\": inner]\n"
            "    toca(m[\"k\"])\n"
            "    print(inner[0])\n"
        ),
        "retorno_union": (
            "fabrica(): [Int]\n"
            "    inner = [1, 2]\n"
            "    m = [\"k\": inner]\n"
            "    return m[\"k\"]\n"
            "main(): none\n"
            "    v = fabrica()\n"
            "    v[0] = 99\n"
            "    print(v[0])\n"
        ),
        "hoja_pareada": (
            "main(): none\n"
            "    inner = [1, 2]\n"
            "    outer: [[Int] | none] = [inner, none]\n"
            "    outer[0] = inner\n"
            "    inner[0] = 99\n"
            "    w: [Int] = outer[0]\n"
            "    print(w[0])\n"
        ),
        "retorno_embebe": (
            "fabrica(x: [Int]): [[Int]]\n"
            "    return [x]\n"
            "main(): none\n"
            "    inner = [1, 2]\n"
            "    o = fabrica(inner)\n"
            "    inner[0] = 99\n"
            "    print(o[0][0])\n"
        ),
    }

    def test_value_semantics_parity(self):
        for name, text in self.CASES.items():
            with self.subTest(program=name):
                _src, _exe, _c, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)
                self.assertEqual(tuple_s[0], 0)


class TestOverflowMsgT0035(RustBase):
    """T-0035: el mensaje de overflow binario con operandos no
    constantes se formatea en runtime (a/b apilados antes del
    op, impresos a stderr por el bloque de fallo dedicado);
    antes rendia `?`. Tuplas completas (rc, stdout, stderr)
    contra el espec."""

    CASES = {
        "resta_min_variable": (
            "main(): none\n"
            "    m = -9223372036854775808\n"
            "    print(0 - m)\n"
        ),
        "suma_max_variable": (
            "main(): none\n"
            "    m = 9223372036854775807\n"
            "    print(m + 1)\n"
        ),
        "mult_variable": (
            "main(): none\n"
            "    m = 4611686018427387904\n"
            "    print(m * 2)\n"
        ),
        "ambas_variables": (
            "main(): none\n"
            "    a = 9223372036854775807\n"
            "    b = 1\n"
            "    print(a + b)\n"
        ),
        "mezcla_const_variable": (
            "main(): none\n"
            "    m = 1\n"
            "    print(9223372036854775807 + m)\n"
        ),
        "operando_de_llamada": (
            "grande(): Int\n"
            "    return 9223372036854775807\n"
            "main(): none\n"
            "    print(grande() + 1)\n"
        ),
        "underflow_variable": (
            "main(): none\n"
            "    a = -9223372036854775808\n"
            "    print(a - 1)\n"
        ),
        "dentro_de_funcion": (
            "doble(x: Int): Int\n"
            "    return x * 2\n"
            "main(): none\n"
            "    print(doble(4611686018427387904))\n"
        ),
        "stdout_previo": (
            "main(): none\n"
            "    print(1)\n"
            "    m = -9223372036854775808\n"
            "    print(0 - m)\n"
        ),
        "anidado_sin_overflow": (
            "main(): none\n"
            "    x = 40\n"
            "    y = 2\n"
            "    print((x + 1) * (y + 3))\n"
            "    print(x * y + 1)\n"
        ),
        "constantes_intactas": (
            "main(): none\n"
            "    print(9223372036854775807 + 1)\n"
        ),
    }

    def test_overflow_msg_parity(self):
        for name, text in self.CASES.items():
            with self.subTest(program=name):
                _src, _exe, _c, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)


class TestDivOverflowT0036(RustBase):
    """T-0036: `MIN / -1` atrapa overflow como el espec (antes
    envolvia en silencio a `MIN`); `MIN % -1 = 0` cabe y se
    conserva. La negacion de `MIN` ya atrapaba. Tuplas
    completas (rc, stdout, stderr) contra el espec."""

    CASES = {
        "div_min_entre_menos1": (
            "main(): none\n"
            "    m = -9223372036854775808\n"
            "    print(m / -1)\n"
        ),
        "mod_min_entre_menos1": (
            "main(): none\n"
            "    m = -9223372036854775808\n"
            "    print(m % -1)\n"
        ),
        "neg_min": (
            "main(): none\n"
            "    m = -9223372036854775808\n"
            "    print(-m)\n"
        ),
        "div_signos": (
            "main(): none\n"
            "    print(7 / 2)\n"
            "    print(-7 / 2)\n"
            "    print(7 % 2)\n"
            "    print(-7 % 2)\n"
        ),
        "div_cero": (
            "main(): none\n"
            "    print(1 / 0)\n"
        ),
        "mod_cero": (
            "main(): none\n"
            "    print(1 % 0)\n"
        ),
    }

    def test_div_overflow_parity(self):
        for name, text in self.CASES.items():
            with self.subTest(program=name):
                _src, _exe, _c, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)


class TestNestedEachT0031(RustBase):
    """T-0031: `each` anidado en `each`. Los slots lp1/lp2
    (cursor/fin) son fijos de todo `each`: el compilador salva
    los del bucle envolvente en la pila al entrar a un `each` y
    los restaura al salir, asi que el anidamiento (y `stop`/
    `skip` internos) no pisa el estado externo."""

    CASES = {
        "anidado_simple": (
            "main(): none\n"
            "    each a in [1, 2]\n"
            "        each b in [10, 20]\n"
            "            print(a + b)\n"
        ),
        "anidado_acumulador": (
            "main(): none\n"
            "    total = 0\n"
            "    each a in [1, 2, 3]\n"
            "        each b in [1, 2]\n"
            "            total = total + a * b\n"
            "    print(total)\n"
        ),
        "triple_anidado": (
            "main(): none\n"
            "    total = 0\n"
            "    each a in [1, 2]\n"
            "        each b in [1, 2]\n"
            "            each c in [1, 2]\n"
            "                total = total + a * 100 + b * 10 + c\n"
            "    print(total)\n"
        ),
        "stop_interno": (
            "main(): none\n"
            "    total = 0\n"
            "    each a in [1, 2, 3]\n"
            "        each b in [1, 2, 3]\n"
            "            if b == 2\n"
            "                stop\n"
            "            total = total + a * 10 + b\n"
            "    print(total)\n"
        ),
        "skip_interno": (
            "main(): none\n"
            "    total = 0\n"
            "    each a in [1, 2]\n"
            "        each b in [1, 2, 3]\n"
            "            if b == 2\n"
            "                skip\n"
            "            total = total + a * 10 + b\n"
            "    print(total)\n"
        ),
        "stop_externo_tras_interno": (
            "main(): none\n"
            "    total = 0\n"
            "    each a in [1, 2, 3]\n"
            "        each b in [1, 2]\n"
            "            total = total + b\n"
            "        if a == 2\n"
            "            stop\n"
            "    print(total)\n"
        ),
        "externo_sobre_mapa": (
            "main(): none\n"
            "    total = 0\n"
            "    each a in [1, 2]\n"
            "        each k in [\"x\": 5, \"y\": 6]\n"
            "            total = total + a\n"
            "    print(total)\n"
        ),
        "interno_vacio": (
            "main(): none\n"
            "    total = 0\n"
            "    vacia: [Int] = []\n"
            "    each a in [1, 2]\n"
            "        each b in vacia\n"
            "            total = total + b\n"
            "        total = total + a\n"
            "    print(total)\n"
        ),
        "lista_pareada_real": (
            "main(): none\n"
            "    total: Real = 0.0\n"
            "    each a in [1.5, 2.5]\n"
            "        each b in [1, 2]\n"
            "            total = total + a\n"
            "    print(total)\n"
        ),
        "canal_deadlock_paridad": (
            "main(): none\n"
            "    c = channel(2)\n"
            "    each a in [1, 2]\n"
            "        each b in [10, 20]\n"
            "            send(c, a + b)\n"
            "    print(recv(c))\n"
            "    print(recv(c))\n"
        ),
        "each_en_while": (
            "main(): none\n"
            "    total = 0\n"
            "    i: Int = 0\n"
            "    while i < 3\n"
            "        each b in [1, 2]\n"
            "            total = total + b\n"
            "        i = i + 1\n"
            "    print(total)\n"
        ),
        "while_en_each": (
            "main(): none\n"
            "    total = 0\n"
            "    each a in [1, 2, 3]\n"
            "        j: Int = 0\n"
            "        while j < 2\n"
            "            total = total + a\n"
            "            j = j + 1\n"
            "    print(total)\n"
        ),
    }

    def test_nested_each_parity(self):
        for name, text in self.CASES.items():
            with self.subTest(program=name):
                _src, _exe, _c, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)


class TestPrintTextTopLevel(RustBase):
    """T-0001: print(Text) usa render (RFC 0003 §7): entrecomillado."""

    CASES = {
        "directo": "main(): none\n    print(\"casa\")\n",
        "multi_argumento": "main(): none\n    print(\"a\", 1, \"b\")\n",
        "variable": "main(): none\n    s: Text = \"hola\"\n    print(s)\n",
        "escapes": "main(): none\n    print(\"a\\\"b\\\\c\\nd\")\n",
        "vacio": "main(): none\n    print(\"\")\n",
        "retorno": "f(): Text\n    return \"hi\"\nmain(): none\n"
        "    print(f())\n",
        "fragmento": "\"casa\"\n",
        "fragmento_escape": "\"a\\\"b\"\n",
    }

    def test_text_quoted(self):
        for name, text in self.CASES.items():
            with self.subTest(program=name):
                _src, _exe, _c, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)
        self.assertEqual(tuple_c[1], '"a\\"b"\n')


class TestAnchorsPosition(RustBase):
    """T-0011: el ancla canonica es el nodo culpable (stderr completo)."""

    def _both_errors(self, files):
        src, _exe, _cert, rc_c, err_c = self.compile(files)
        rc_s, _out_s, err_s = run([sys.executable, SPEC, src])
        return rc_c, err_c, rc_s, err_s

    CASES = {
        "sentencia_expresion": "main(): none\n    1 + 2\n",
        "fin_fn_lit": "main(): none\n    f = (): Text\n        1\n"
        "    print(f())\n",
        "lineal_en_lista": "main(): none\n"
        "    xs: [Shared(Int)] = [shared(1)]\n",
        "lineal_en_shared": "main(): none\n"
        "    s: Shared(Shared(Int)) = shared(1)\n",
        "lineal_en_mapa": "main(): none\n"
        "    m: [Text: Permit(Int)] = [\"a\": permit(shared(1))]\n",
        "lineal_en_campo": "P = (s: Shared(Int))\nmain(): none\n"
        "    print(1)\n",
        "lineal_en_parametro": "f(x: [Shared(Int)]): none\n"
        "    print(1)\nmain(): none\n    f([shared(1)])\n",
    }

    def test_anchors_equal(self):
        for name, text in self.CASES.items():
            with self.subTest(program=name):
                rc_c, err_c, rc_s, err_s = \
                    self._both_errors({"main.tino": text})
                self.assertEqual((rc_c, err_c), (rc_s, err_s))


class TestGuardsList(RustBase):
    """T-0023: guardas de pertenencia de lista y mensajes no constantes."""

    CASES = {
        "push_mal": "main(): none\n    xs: [Int] = [1]\n"
        "    ys: [Int] = push(xs, \"a\")\n    print(ys)\n",
        "push_ok": "main(): none\n    xs: [Int] = [1]\n"
        "    ys: [Int] = push(xs, 2)\n    print(ys)\n",
        "push_entero_en_textos": "main(): none\n    xs: [Text] = [\"a\"]\n"
        "    ys: [Text] = push(xs, 1)\n    print(ys)\n",
        "push_variable_mal": "f(s: Text): none\n    xs: [Int] = [1]\n"
        "    ys: [Int] = push(xs, s)\n    print(ys)\nmain(): none\n"
        "    f(\"a\")\n",
        "retorno_literal_mal": "f(b: Bool): [Int]\n    if b\n"
        "        return [1]\n    return [\"neg\"]\nmain(): none\n"
        "    print(f(false))\n",
        "retorno_variable_mal": "f(xs: [Text]): [Int]\n    return xs\n"
        "main(): none\n    print(f([\"a\"]))\n",
        "retorno_variable_ok": "f(xs: [Int]): [Int]\n    return xs\n"
        "main(): none\n    print(f([1]))\n",
        "anidada_mal": "main(): none\n    xs: [Int] = [1]\n"
        "    ys: [[Int]] = [xs, push(xs, \"a\")]\n    print(ys)\n",
        "rango_mal": "main(): none\n    xs: [1..5] = [1]\n"
        "    ys: [1..5] = push(xs, 9)\n    print(ys)\n",
        "bytes_literal_mal": "f(b: Bool): [Int]\n    if b\n"
        "        return [1]\n    return [b\"\\xff\"]\nmain(): none\n"
        "    print(f(false))\n",
    }

    def test_guards_of_list(self):
        for name, text in self.CASES.items():
            with self.subTest(program=name):
                _src, _exe, _c, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)

    def test_struct_literal_rejection_pair(self):
        """El ctor con campo disjunto es estatico en ambos (rc 2 par)."""
        text = ("P = (x: Int)\nf(b: Bool): [Int]\n    if b\n"
                 "        return [1]\n    return [P(x: \"a\")]\n"
                 "main(): none\n    print(f(false))\n")
        src, _exe, _cert, rc_c, err_c = self.compile({"main.tino": text})
        rc_s, _out_s, err_s = run([sys.executable, SPEC, src])
        self.assertEqual((rc_c, err_c), (rc_s, err_s))



class TestMapsT0003(RustBase):
    """T-0003: mapas en el compilador (paridad con el interprete)."""

    def test_print_and_access(self):
        src = self.write("m1.tino", (
            'main(): none\n'
            '    m: [Text: Int] = ["a": 1, "b": 2]\n'
            '    print(m)\n'
            '    print(m["a"])\n'
            '    print(m["z"])\n'
            '    print(m.len)\n'))
        rc, out, err = run([self.tino, "run", src])
        self.assertEqual((rc, out), (0, '["a": 1, "b": 2]\n1\nnone\n2\n'), err)

    def test_copy_and_relocation(self):
        src = self.write("m2.tino", (
            'main(): none\n'
            '    m: [Text: Int] = ["a": 1]\n'
            '    n = m\n'
            '    m["b"] = 2\n'
            '    m["c"] = 3\n'
            '    print(m)\n'
            '    print(n)\n'))
        rc, out, err = run([self.tino, "run", src])
        self.assertEqual((rc, out), (0, '["a": 1, "b": 2, "c": 3]\n["a": 1]\n'), err)

    def test_each_and_equality(self):
        src = self.write("m3.tino", (
            'main(): none\n'
            '    m: [Text: Int] = ["a": 1, "b": 2]\n'
            '    each k in m\n'
            '        print(k)\n'
            '    print(m == ["b": 2, "a": 1])\n'))
        rc, out, err = run([self.tino, "run", src])
        self.assertEqual((rc, out), (0, '"a"\n"b"\ntrue\n'), err)

    def test_field_of_key_missing(self):
        src = self.write("m4.tino", (
            'P = (x: Int)\n'
            'main(): none\n'
            '    m: [Text: P] = ["a": P(x: 1)]\n'
            '    m["z"].x = 9\n'))
        rc, out, err = run([self.tino, "run", src])
        self.assertEqual(rc, 1, err)
        self.assertIn("field access needs a struct (line 4)", err)

    def test_parameter_immutable_anchor_last_step(self):
        files = {"main.tino": (
            'f(m: [Text: Int]): none\n'
            '    m["b"] = 2\n\n'
            'main(): none\n'
            '    f(["a": 1])\n')}
        src, _exe, _cert, rc_c, err_c = self.compile(files)
        rc_s, _out_s, err_s = run([sys.executable, SPEC, src])
        self.assertEqual(rc_c, 2, err_c)
        self.assertEqual(rc_s, 2, err_s)
        self.assertEqual(err_c, err_s)
        self.assertIn(":2:6", err_c)

class TestRealT0003(RustBase):
    """T-0003: Real en el compilador (paridad con el interprete).

    El espec conserva la forma del valor (un Int en contexto Real
    imprime como entero: `x: Real = 2` -> `2`, pero `2.0` -> `2.0`);
    el compilado guarda crudo y discrimina la forma en sus
    consumidores (impresora, aritmetica, negacion, igualdad).
    """

    CASES = {
        "formato_y_especiales": (
            "main(): none\n"
            "    print(1.5)\n"
            "    print(0.1 + 0.2)\n"
            "    print(1e20)\n"
            "    print(1.5e-7)\n"
            "    print(100.0)\n"
            "    print(2.0)\n"
            "    print(0.0)\n"
            "    print(-0.0)\n"
            "    print(1.0 / 0.0)\n"
            "    print(-1.0 / 0.0)\n"
            "    print(0.0 / 0.0)\n"
        ),
        "forma_entera": (
            "main(): none\n"
            "    x: Real = 2\n"
            "    print(x)\n"
            "    print(x + 0)\n"
            "    print(x + 0.0)\n"
            "    print(x * 3)\n"
            "    print(x * 3.0)\n"
            "    print(-x)\n"
            "    print(x / 2)\n"
            "    print(x % 2)\n"
        ),
        "aritmetica_y_comparacion": (
            "main(): none\n"
            "    print(5.5 % 2.0)\n"
            "    print(-5.5 % 2.0)\n"
            "    print(5 % 2.0)\n"
            "    print(5.5 % -2.0)\n"
            "    print(100000000000000000000.0 % 3.0)\n"
            "    print(3.0 / 2)\n"
            "    print(3 / 2)\n"
            "    print(1.5 < 2)\n"
            "    print(2.0 == 2)\n"
            "    print(2.5 >= 2.5)\n"
        ),
        "mod_cero_es_error": (
            "main(): none\n"
            "    print(4.0 % 2.0)\n"
            "    print(1.5 % 0.0)\n"
        ),
        "listas_reales_y_mixtas": (
            "main(): none\n"
            "    xs: [Real] = [1, 2.5]\n"
            "    print(xs)\n"
            "    print(xs[0])\n"
            "    ys = [1, 1.5]\n"
            "    print(ys)\n"
            "    print(ys[1])\n"
            "    zs = [[1, 2.5], [3]]\n"
            "    print(zs)\n"
            "    ws: [Real] = [1.5]\n"
            "    ws = push(ws, 2)\n"
            "    print(ws)\n"
        ),
        "mapas_reales_y_llaves": (
            "main(): none\n"
            "    m: [Text: Real] = [\"a\": 1, \"b\": 2.5]\n"
            "    print(m)\n"
            "    print(m[\"a\"])\n"
            "    n = [\"a\": 1, \"b\": 1.5]\n"
            "    print(n)\n"
            "    k: [Real: Text] = [1: \"a\", 2.5: \"b\"]\n"
            "    print(k[1])\n"
            "    print(k[1.0])\n"
            "    print(k[2.5])\n"
        ),
        "funciones_y_retorno": (
            "f(a: Real): Real\n"
            "    return a + 1.0\n"
            "g(): Real\n"
            "    return 2\n"
            "h(a: [Real]): Real\n"
            "    return a[0] + a[1]\n"
            "main(): none\n"
            "    print(f(2))\n"
            "    print(f(2.5))\n"
            "    print(g())\n"
            "    print(h([1, 2]))\n"
        ),
        "struct_real": (
            "P = (x: Real, y: Int)\n"
            "main(): none\n"
            "    p = P(x: 1, y: 2)\n"
            "    print(p.x)\n"
            "    p.x = 2.5\n"
            "    print(p)\n"
        ),
        "igualdad_numerica_profunda": (
            "P = (x: Int)\n"
            "Q = (x: Int)\n"
            "main(): none\n"
            "    print([1, 1.5] == [1.0, 1.5])\n"
            "    print([[\"a\": 1]] == [[\"a\": 1.0]])\n"
            "    print(P(x: 1) == Q(x: 1))\n"
            "    print(P(x: 1) == P(x: 1))\n"
            "    x: Real = 0.0 / 0.0\n"
            "    print([x] == [x])\n"
        ),
        "where_sobre_real": (
            "Pos = x: Real where x > 0.0\n"
            "main(): none\n"
            "    y: Pos = 1.5\n"
            "    print(y)\n"
            "    ys: [Pos] = [1.5, 2]\n"
            "    print(ys)\n"
        ),
        # T-0026 fase 1 (contenedores): [Real] exacto va pareado
        # (payload, tag) en el heap; el literal adopta el layout del
        # destino y las guardas deciden con el tipo inferido.
        "listas_pareadas_contenedores": (
            "main(): none\n"
            "    xs: [Real] = [0.0, 9007199254740993, 2.5]\n"
            "    print(xs)\n"
            "    print(xs[0])\n"
            "    print(xs[1])\n"
            "    print(-xs[1])\n"
            "    each v in xs\n"
            "        print(v)\n"
            "    ys: [Real] = []\n"
            "    ys = push(ys, 0.0)\n"
            "    ys = push(ys, 9007199254740993)\n"
            "    print(ys)\n"
            "    ys[0] = 9007199254740993\n"
            "    print(ys[0])\n"
            "    print(ys)\n"
        ),
        "igualdad_literal_contra_real": (
            "main(): none\n"
            "    xs: [Real] = [0.0, 2]\n"
            "    print(xs == [0.0, 2])\n"
            "    print([0.0, 2] == xs)\n"
            "    print(xs == [0.0])\n"
        ),
        "push_disjunto_lista_real": (
            "main(): none\n"
            "    ys: [Real] = [2.5]\n"
            "    ys = push(ys, \"x\")\n"
            "    print(ys)\n"
        ),
        "argumento_y_retorno_real": (
            "f(x: [Real]): none\n"
            "    print(x)\n"
            "g(): [Real]\n"
            "    return [0.0, 2]\n"
            "main(): none\n"
            "    f([0.0, 2])\n"
            "    print(g())\n"
        ),
        "guarda_bool_en_lista_real": (
            "main(): none\n"
            "    xs: [Real] = [true]\n"
            "    print(xs)\n"
        ),
    }

    def test_real_parity(self):
        for name, text in self.CASES.items():
            with self.subTest(program=name):
                _src, _exe, _cert, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)


class TestNumericFormT0026(RustBase):
    """T-0026 (fase honesta): la forma numerica se rastrea en tiempo de
    compilacion por variable y por retorno; donde se demuestra, el
    consumidor no discrimina por rango (los bits 0 son el flotante
    +0.0 y 9007199254740993 es un entero, no un f64 subnormal). Los
    flujos de forma desconocida conservan la discriminacion por
    rango heredada hasta que lleguen los tags por tipo.
    La fase 1 etiqueta los locales Real (tag junto al payload):
    las asignaciones mixtas en bucles ya no dependen del rango.
    Los parametros y retornos Real llevan su tag en la pila de la
    llamada y de vuelta en rcx: print, la negacion y la aritmetica
    encadenada discriminan por el tag, no por el rango."""

    CASES = {
        "var_flotante_cero": (
            "main(): none\n"
            "    x: Real = 0.0\n"
            "    print(x)\n"
            "    print(-x)\n"
            "    print(x + 0)\n"
            "    print(x + 0.0)\n"
        ),
        "var_entero_grande": (
            "main(): none\n"
            "    y: Real = 9007199254740993\n"
            "    print(y)\n"
            "    print(y + 0)\n"
            "    print(y + 0.0)\n"
            "    print(-y)\n"
        ),
        "retornos_con_forma": (
            "f(): Real\n"
            "    return 0.0\n"
            "g(): Real\n"
            "    return 9007199254740993\n"
            "h(): Real\n"
            "    return 2.5\n"
            "main(): none\n"
            "    print(f())\n"
            "    print(g())\n"
            "    print(h())\n"
        ),
        "parametro_desconocido_valores_normales": (
            "f(a: Real): none\n"
            "    print(a)\n"
            "main(): none\n"
            "    f(2.5)\n"
            "    f(2)\n"
        ),
        "asignacion_mixta_normales": (
            "main(): none\n"
            "    z: Real = 2\n"
            "    z = 2.5\n"
            "    print(z)\n"
            "    w: Real = 0.0\n"
            "    if true\n"
            "        w = 3\n"
            "    print(w)\n"
        ),
        "lista_literal_con_formas": (
            "main(): none\n"
            "    print([0.0, 2, 2.5])\n"
        ),
        "bucle_asignacion_mixta": (
            "main(): none\n"
            "    w: Real = 0.0\n"
            "    each n in [1]\n"
            "        print(w)\n"
            "        w = 2\n"
            "    print(w)\n"
            "    x: Real = 9007199254740993\n"
            "    print(x)\n"
            "    y: Real = 0.0\n"
            "    print(y - x)\n"
            "    print(-y)\n"
        ),
        "parametro_entero_grande_y_cero": (
            "f(a: Real): none\n"
            "    print(a)\n"
            "    print(-a)\n"
            "    print(a + 0.0)\n"
            "main(): none\n"
            "    f(0.0)\n"
            "    f(9007199254740993)\n"
            "    f(2.5)\n"
        ),
        "retorno_mixto_y_negacion": (
            "mix(b: Bool): Real\n"
            "    if b\n"
            "        return 0.0\n"
            "    return 9007199254740993\n"
            "main(): none\n"
            "    print(mix(true))\n"
            "    print(-mix(true))\n"
            "    print(-mix(false))\n"
            "    z: Real = -mix(true)\n"
            "    print(z)\n"
        ),
        "retorno_aritmetica_param": (
            "incfn(a: Real): Real\n"
            "    return a + 1\n"
            "main(): none\n"
            "    print(incfn(9007199254740993))\n"
            "    print(incfn(0.0))\n"
            "    print(-incfn(9007199254740993))\n"
        ),
    }

    def test_numeric_form_parity(self):
        for name, text in self.CASES.items():
            with self.subTest(program=name):
                _src, _exe, _cert, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)

    def test_spawn_real_parity(self):
        # el arreglo de argumentos de la tarea lleva tags
        # ([tag_mask][payloads][tags]): spawn con parametros Real
        # conserva la forma (entera grande y 0.0 flotante), mezcla
        # parametros etiquetados y planos, y convierte layouts
        cases = {
            "real_entero_y_flotante": (
                "worker(a: Real): none\n"
                "    print(a)\n"
                "main(): none\n"
                "    spawn worker(9007199254740993)\n"
                "    spawn worker(0.0)\n"
                "    print(\"ok\")\n"
            ),
            "mixto_y_lista": (
                "f(a: Int, b: Real, c: Text): none\n"
                "    print(a)\n"
                "    print(b)\n"
                "    print(c)\n"
                "g(xs: [Real]): none\n"
                "    print(xs)\n"
                "main(): none\n"
                "    spawn f(3, 0.0, \"hola\")\n"
                "    v: [Int] = [1, 2]\n"
                "    spawn g(v)\n"
            ),
            "fnlit_real": (
                "main(): none\n"
                "    f = (x: Real): none\n"
                "        print(x)\n"
                "    spawn f(1.5)\n"
            ),
        }
        for name, text in cases.items():
            with self.subTest(program=name):
                _src, _exe, _cert, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)



class TestMapPresenceT0027(RustBase):
    """T-0027 (fase honesta): print(m[k]) directo distingue el valor
    0 presente de la clave ausente porque la lectura lleva la
    presencia explicita; el valor guardado en una variable opcional
    sigue pendiente de los tags por tipo."""

    CASES = {
        "cero_presente_y_ausente": (
            "main(): none\n"
            "    m: [Text: Int] = [\"a\": 0, \"b\": 2]\n"
            "    print(m[\"a\"])\n"
            "    print(m[\"b\"])\n"
            "    print(m[\"zz\"])\n"
            "    print(m)\n"
        ),
        "falso_presente": (
            "main(): none\n"
            "    b: [Text: Bool] = [\"a\": false]\n"
            "    print(b[\"a\"])\n"
            "    print(b[\"zz\"])\n"
        ),
    }

    def test_map_presence_parity(self):
        for name, text in self.CASES.items():
            with self.subTest(program=name):
                _src, _exe, _cert, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)


class TestScalarPresenceT0027(RustBase):
    """T-0027 fase 2: presencia escalar para `T | none` (variables,
    parametros, retornos, campos, elementos de lista y valores de
    mapa) con tag de clase 2; igualdad y guardas por presencia."""

    CASES = {
        "var_int_none": (
            "main(): none\n"
            "    x: Int | none = none\n"
            "    print(x)\n"
            "    print(x == none)\n"
            "    x = 0\n"
            "    print(x)\n"
            "    print(x == none)\n"
            "    print(x == 0)\n"
        ),
        "var_bool_none": (
            "main(): none\n"
            "    b: Bool | none = false\n"
            "    print(b)\n"
            "    print(b == none)\n"
            "    print(b == false)\n"
        ),
        "elem_none_a_int_guarda": (
            "main(): none\n"
            "    ys: [Int | none] = [none]\n"
            "    y: Int = ys[0]\n"
            "    print(y)\n"
        ),
        "elem_none_a_bool_guarda": (
            "main(): none\n"
            "    ys: [Bool | none] = [none]\n"
            "    y: Bool = ys[0]\n"
            "    print(y)\n"
        ),
        "suma_con_none": (
            "main(): none\n"
            "    x: Int | none = none\n"
            "    print(x + 1)\n"
        ),
        "each_sobre_bool_none": (
            "main(): none\n"
            "    xs: [Bool | none] = [false, none]\n"
            "    each v in xs\n"
            "        print(v)\n"
        ),
        "each_sobre_mapa_pareado": (
            "main(): none\n"
            "    m: [Text: Int | none] = [\"a\": 0, \"b\": none]\n"
            "    each k in m\n"
            "        print(k)\n"
        ),
        "copia_entre_listas_de_presencia": (
            "main(): none\n"
            "    xs: [Int | none] = [0, none]\n"
            "    ys = xs\n"
            "    print(ys)\n"
        ),
        "struct_campo_none": (
            "P = (x: Int | none)\n"
            "main(): none\n"
            "    p = P(x: 0)\n"
            "    print(p)\n"
            "    print(p.x == none)\n"
            "    print(p.x)\n"
        ),
        "retorno_call_none": (
            "f(): Int | none\n"
            "    return none\n"
            "main(): none\n"
            "    g: Int | none = f()\n"
            "    print(g)\n"
            "    print(g == none)\n"
        ),
        "retorno_call_valores": (
            "f(): Int | none\n"
            "    return 5\n"
            "g(): Int | none\n"
            "    return 0\n"
            "main(): none\n"
            "    a: Int | none = f()\n"
            "    b: Int | none = g()\n"
            "    print(a)\n"
            "    print(b)\n"
            "    print(b == none)\n"
        ),
        "call_a_parametro": (
            "f(): Int | none\n"
            "    return none\n"
            "h(x: Int | none): none\n"
            "    print(x)\n"
            "main(): none\n"
            "    h(f())\n"
        ),
        "call_encadenado": (
            "f(): Int | none\n"
            "    return none\n"
            "k(): Int | none\n"
            "    return f()\n"
            "main(): none\n"
            "    print(k())\n"
            "    g: Int | none = k()\n"
            "    print(g)\n"
        ),
        "call_guarda_int": (
            "f(): Int | none\n"
            "    return none\n"
            "main(): none\n"
            "    x: Int = f()\n"
            "    print(x)\n"
        ),
        "call_igualdad_none": (
            "f(): Int | none\n"
            "    return none\n"
            "main(): none\n"
            "    print(f() == none)\n"
            "    print(f() == 0)\n"
        ),
        "lista_presencia_igualdad": (
            "main(): none\n"
            "    a: [Int | none] = [none, 2]\n"
            "    b: [Int | none] = [none, 2]\n"
            "    c: [Int | none] = [0, 2]\n"
            "    print(a == b)\n"
            "    print(a == c)\n"
        ),
        "lista_texto_none_variable": (
            "main(): none\n"
            "    k: Text | none = none\n"
            "    xs: [Text | none] = [k, \"a\"]\n"
            "    print(xs)\n"
        ),
        "mapa_valor_texto_none_variable": (
            "main(): none\n"
            "    k: Text | none = none\n"
            "    m: [Text: Text | none] = [\"a\": k, \"b\": \"x\"]\n"
            "    print(m)\n"
        ),
        "struct_campo_none_ausente": (
            "P = (x: Int | none)\n"
            "main(): none\n"
            "    p = P(x: none)\n"
            "    print(p.x)\n"
            "    print(p.x == none)\n"
            "    q = P(x: 0)\n"
            "    print(q.x)\n"
            "    print(q.x == none)\n"
            "    print(q.x == 0)\n"
        ),
        "lista_texto_none_guarda": (
            "main(): none\n"
            "    a: [Text | none] = [none, \"x\"]\n"
            "    ys: [Text] = a\n"
            "    print(ys)\n"
        ),
        "mapa_texto_none_guarda": (
            "main(): none\n"
            "    a: [Text: Text | none] = [\"k\": none]\n"
            "    m: [Text: Text] = a\n"
            "    print(m)\n"
        ),
    }

    def test_scalar_presence_parity(self):
        for name, text in self.CASES.items():
            with self.subTest(program=name):
                _src, _exe, _cert, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)


class TestPairedMapsT0026(RustBase):
    """T-0026 (contenedores): mapas de valor Real exacto van
    pareados (clave, payload, tag) con paso 24; la variable que
    recibe una lectura conserva el tag (binder: VarDecl y Assign
    sin declaracion) y la igualdad escalar conoce la presencia
    (ausente == ausente, nunca igual a un presente)."""

    CASES = {
        "mapa_real_y_variable": (
            "main(): none\n"
            "    m: [Text: Real] = [\"a\": 0.0, \"b\": 9007199254740993]\n"
            "    print(m)\n"
            "    print(m[\"a\"])\n"
            "    print(m[\"b\"])\n"
            "    y = m[\"b\"]\n"
            "    print(y)\n"
        ),
        "presencia_en_variables": (
            "main(): none\n"
            "    m: [Text: Real] = [\"a\": 0.0, \"b\": 2]\n"
            "    ya = m[\"a\"]\n"
            "    yb = m[\"b\"]\n"
            "    yz = m[\"zz\"]\n"
            "    print(ya)\n"
            "    print(yb)\n"
            "    print(yz)\n"
            "    print(m[\"a\"])\n"
            "    print(m[\"zz\"])\n"
        ),
        "igualdad_con_presencia": (
            "main(): none\n"
            "    m: [Text: Real] = [\"a\": 0.0, \"b\": 9007199254740993]\n"
            "    print(m[\"a\"] == m[\"zz\"])\n"
            "    print(m[\"zz\"] == m[\"zz\"])\n"
            "    print(m[\"b\"] == m[\"a\"])\n"
            "    print(m[\"a\"] == m[\"b\"])\n"
            "    print(m[\"a\"] == 0.0)\n"
            "    print(m[\"b\"] == 9007199254740992.0)\n"
            "    print(m[\"zz\"] == none)\n"
            "    print(none == m[\"zz\"])\n"
            "    z = m[\"zz\"]\n"
            "    print(z == z)\n"
            "    print(z <> m[\"a\"])\n"
            "    print(z == none)\n"
        ),
        "crecimiento_y_sobrescritura": (
            "main(): none\n"
            "    m: [Text: Real] = [\"a\": 0.0, \"b\": 2]\n"
            "    m[\"c\"] = 9007199254740993\n"
            "    m[\"d\"] = 4.5\n"
            "    m[\"e\"] = 0\n"
            "    m[\"b\"] = 0.0\n"
            "    print(m)\n"
            "    print(m[\"c\"])\n"
            "    print(m[\"e\"])\n"
        ),
        "igualdad_de_mapas": (
            "main(): none\n"
            "    a: [Text: Int] = [\"x\": 1]\n"
            "    b: [Text: Real] = [\"x\": 1.0]\n"
            "    print(a == b)\n"
            "    print(b == a)\n"
            "    print([[\"a\": 1]] == [[\"a\": 1.0]])\n"
            "    c: [Text: Real] = [\"x\": 9007199254740993]\n"
            "    print(b == c)\n"
            "    print(c == c)\n"
        ),
        "vacia_contra_mapa_no_cabe": (
            "main(): none\n"
            "    m: [Text: Real] = []\n"
            "    print(m)\n"
        ),
        "mapa_contra_lista_no_cabe": (
            "main(): none\n"
            "    xs: [Int] = [\"a\": 1]\n"
            "    print(xs)\n"
        ),
    }

    def test_paired_maps_parity(self):
        for name, text in self.CASES.items():
            with self.subTest(program=name):
                _src, _exe, _cert, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)


class TestStructsT0026(RustBase):
    """T-0026 (contenedores): campo struct `Real` exacto (tambien
    via alias y `Where`) va pareado (payload, tag) en el layout:
    el constructor reserva y guarda ambos, la lectura deja el
    tag en rcx, la asignacion de campo guarda el par, la copia
    copia el tag y la igualdad de structs convierte por tag."""

    CASES = {
        "campo_real_basico": (
            "P = (x: Real)\n"
            "main(): none\n"
            "    p = P(x: 0.0)\n"
            "    print(p)\n"
            "    print(p.x)\n"
            "    q = P(x: 9007199254740993)\n"
            "    print(q)\n"
            "    print(q.x)\n"
        ),
        "mixto_escritura_y_copia": (
            "P = (x: Real, n: Int, s: Text, y: Real)\n"
            "main(): none\n"
            "    p = P(x: 0.0, n: 7, s: \"hi\", y: 9007199254740993)\n"
            "    print(p)\n"
            "    print(p.x)\n"
            "    print(p.y)\n"
            "    p.x = 2\n"
            "    p.y = 3.5\n"
            "    print(p)\n"
            "    q = p\n"
            "    q.x = 9007199254740993\n"
            "    print(q)\n"
            "    print(p)\n"
            "    print(p == q)\n"
            "    r = P(x: 2, n: 7, s: \"hi\", y: 3.5)\n"
            "    print(p == r)\n"
            "    print(p.x == 2.0)\n"
            "    print(p.x == q.x)\n"
            "    print(p.y == 3.5)\n"
        ),
        "anidado_retorno_y_lista": (
            "P = (x: Real)\n"
            "Q = (p: P, n: Int)\n"
            "mk(v: Real): Q\n"
            "    return Q(p: P(x: v), n: 1)\n"
            "main(): none\n"
            "    q = mk(0.0)\n"
            "    print(q)\n"
            "    print(q.p.x)\n"
            "    q.p.x = 9007199254740993\n"
            "    print(q)\n"
            "    print(q.p.x == 9007199254740992.0)\n"
            "    ps = [P(x: 0.0), P(x: 9007199254740993)]\n"
            "    print(ps)\n"
            "    print(ps[1])\n"
            "    print(ps[0] == P(x: 0.0))\n"
            "    each pt in ps\n"
            "        print(pt.x)\n"
        ),
        "alias_y_where": (
            "Pos = x: Real where x > 0.0\n"
            "R = Real\n"
            "P = (x: Pos, y: R)\n"
            "main(): none\n"
            "    a = P(x: 9007199254740993, y: 0.0)\n"
            "    print(a)\n"
            "    print(a.x)\n"
            "    print(a.y)\n"
            "    print(a == P(x: 9007199254740993, y: 0.0))\n"
        ),
    }

    def test_struct_fields_parity(self):
        for name, text in self.CASES.items():
            with self.subTest(program=name):
                _src, _exe, _cert, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)


class TestBinTaggedT0026(RustBase):
    """T-0026 (transporte): la aritmetica y las comparaciones de
    orden con un operando de lectura pareada (indexada o campo
    de struct) convierten por tag dinamico (carrier con tags en
    r9/r8), no por rango: el entero crudo 9007199254740993 ya no
    se lee como flotante subnormal ni `0.0` como entero."""

    CASES = {
        "aritmetica_indexada": (
            "main(): none\n"
            "    xs: [Real] = [9007199254740993, 0.0]\n"
            "    print(xs[0] + 0.0)\n"
            "    print(xs[0] * 1.0)\n"
            "    print(xs[1] + 1)\n"
            "    print(-xs[0])\n"
        ),
        "aritmetica_de_campos": (
            "P = (x: Real, y: Real)\n"
            "main(): none\n"
            "    p = P(x: 9007199254740993, y: 0.0)\n"
            "    print(p.x + 0.0)\n"
            "    print(p.x * 2)\n"
            "    print(p.x + p.y)\n"
            "    print(p.y + 1)\n"
            "    print(p.x > 1.0)\n"
            "    print(p.x < 1.0)\n"
            "    print(p.y == 0)\n"
            "    print(p.y + 0)\n"
            "    print(-p.x)\n"
            "    v: Real = p.x\n"
            "    print(v + 0.0)\n"
            "    print(v * 1.0)\n"
            "    xs: [Real] = [p.x, 0.0]\n"
            "    print(xs[0] + 0.0)\n"
            "    print(xs[1] * 3)\n"
            "    print(p.x % 2)\n"
            "    print(p.x / 2)\n"
        ),
    }

    def test_bin_tagged_parity(self):
        for name, text in self.CASES.items():
            with self.subTest(program=name):
                _src, _exe, _cert, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)


class TestCapturesT0026(RustBase):
    """T-0026 (transporte): las capturas fnlit llevan tag cuando
    la variable capturada es `Real` exacto o `Real or none`: la
    lectura deja el tag en rcx desde la region de tags del objeto
    cierre, la asignacion dentro del literal escribe payload y
    tag en la copia capturada (foto al crear: el exterior no se
    entera), y los agregados capturados se copian en profundidad.
    Incluye el arreglo del checker: las referencias de un fnlit
    anidado se propagan a las capturas del externo."""

    CASES = {
        "captura_real_y_asignacion": (
            "main(): none\n"
            "    x: Real = 9007199254740993\n"
            "    f = (): Real\n"
            "        return -x\n"
            "    print(f())\n"
            "    print(f())\n"
            "    base = 100\n"
            "    add = (n: Int): Int\n"
            "        return base + n\n"
            "    print(add(5))\n"
            "    base = 200\n"
            "    print(add(5))\n"
            "    m = 5\n"
            "    inc = (): none\n"
            "        m = m + 1\n"
            "    inc()\n"
            "    print(m)\n"
        ),
        "asignacion_con_tag_dentro": (
            "main(): none\n"
            "    x: Real = 0.0\n"
            "    f = (): none\n"
            "        x = 9007199254740993\n"
            "        print(x)\n"
            "    f()\n"
            "    f()\n"
            "    print(x)\n"
        ),
        "presencia_capturada": (
            "main(): none\n"
            "    m: [Text: Real] = [\"a\": 0.0]\n"
            "    za = m[\"a\"]\n"
            "    zz = m[\"zz\"]\n"
            "    f = (): none\n"
            "        print(zz == none)\n"
            "        print(za == 0)\n"
            "        print(za == zz)\n"
            "        print(zz)\n"
            "        w = za\n"
            "        print(w)\n"
            "    f()\n"
        ),
        "agregado_capturado_copia": (
            "main(): none\n"
            "    xs: [Real] = [0.0, 9007199254740993]\n"
            "    f = (): none\n"
            "        print(xs[0])\n"
            "        xs[1] = 2.5\n"
            "        print(xs[1])\n"
            "    f()\n"
            "    print(xs)\n"
            "    m: [Text: Real] = [\"a\": 1.5]\n"
            "    g = (): none\n"
            "        m[\"b\"] = 9007199254740993\n"
            "        print(m)\n"
            "    g()\n"
            "    print(m)\n"
        ),
        "anidado_y_parametro": (
            "g(v: Real): Real\n"
            "    f = (): Real\n"
            "        return v\n"
            "    return f()\n"
            "main(): none\n"
            "    print(g(9007199254740993))\n"
            "    print(g(0.0))\n"
            "    x: Real = 9007199254740993\n"
            "    h = (): Real\n"
            "        inner = (): Real\n"
            "            return x\n"
            "        return inner()\n"
            "    print(h())\n"
            "    print(-x)\n"
        ),
    }

    def test_captures_parity(self):
        for name, text in self.CASES.items():
            with self.subTest(program=name):
                _src, _exe, _cert, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)


class TestMultipleErrors(RustBase):
    """T-0024 (RFC 0002 §8): todos los errores de la corrida, en ambos."""

    def _both_errors(self, files):
        src, _exe, _cert, rc_c, err_c = self.compile(files)
        rc_s, _out_s, err_s = run([sys.executable, SPEC, src])
        return rc_c, err_c, rc_s, err_s

    CASES = {
        "tres_del_ticket": "main(): none\n    print(uno)\n"
        "    print(dos)\n    x: Int = \"a\"\n    print(x)\n",
        "asignacion_implicita": "main(): none\n    a = desconocido\n"
        "    b: Int = \"x\"\n    print(a)\n    print(b)\n",
        "dos_funciones": "f(): none\n    print(uno)\ng(): none\n"
        "    print(dos)\nmain(): none\n    print(1)\n",
        "bloque_anidado": "main(): none\n    if true\n"
        "        print(uno)\n        print(dos)\n    print(tres)\n",
        "fragmento": "uno\n1 + true\ndos\n",
        "error_unico_sin_cascada": "main(): none\n    print(uno)\n"
        "    print(1)\n",
    }

    def test_all_the_errors(self):
        for name, text in self.CASES.items():
            with self.subTest(program=name):
                rc_c, err_c, rc_s, err_s = \
                    self._both_errors({"main.tino": text})
                self.assertEqual((rc_c, err_c), (rc_s, err_s))

    def test_three_messages_exact(self):
        _rc_c, err_c, _rc_s, _err_s = self._both_errors(
            {"main.tino": self.CASES["tres_del_ticket"]})
        self.assertEqual(err_c.count("error:"), 3)


class TestAuditTail(RustBase):
    """Cola de la auditoria 2026-12-21 (docs/audit/2026-12-21-qa-audit.md):
    guardas Bool<->Int, orden Text/Bytes/Bool, igualdad nominal de
    structs por constructor e impresion de uniones mixtas."""

    def test_guards_bool_int(self):
        cases = [
            ("push_bool_literal",
             'main(): none\n    xs: [Int] = [1]\n'
             '    ys: [Int] = push(xs, true)\n    print(ys)\n'),
            ("push_bool_var",
             'main(): none\n    xs: [Int] = [1]\n    b: Bool = true\n'
             '    ys: [Int] = push(xs, b)\n    print(ys)\n'),
            ("push_int_en_bool",
             'main(): none\n    xs: [Bool] = [true]\n'
             '    ys: [Bool] = push(xs, 5)\n    print(ys)\n'),
            ("decl_literal_mixta",
             'main(): none\n    xs: [Int] = [1, true]\n    print(xs)\n'),
            ("var_bool_a_int",
             'main(): none\n    zs: [Bool] = [true]\n'
             '    ys: [Int] = zs\n    print(ys)\n'),
            ("var_int_a_bool",
             'main(): none\n    xs: [Int] = [5]\n'
             '    zs: [Bool] = xs\n    print(zs)\n'),
            ("retorno_bool_como_int",
             'f(): [Int]\n    return [true]\n'
             'main(): none\n    print(f())\n'),
            ("asignar_bool_a_int",
             'main(): none\n    ys: [Int] = [1]\n'
             '    zs: [Bool] = [true]\n    ys = zs\n    print(ys)\n'),
            ("bool_en_real",
             'main(): none\n    xs: [Real] = [true]\n    print(xs)\n'),
            ("real_en_int",
             'main(): none\n    xs: [Int] = [1.5]\n    print(xs)\n'),
            ("condicion_entero_no_bool",
             'main(): none\n    x: Int | Bool = 0\n'
             '    if x\n        print("si")\n'),
            ("condicion_real_no_bool",
             'main(): none\n    x: Bool | Real = 1.5\n'
             '    if x\n        print("si")\n'),
            ("condicion_none_no_bool",
             'main(): none\n    x: Bool | none = none\n'
             '    if x\n        print("si")\n'),
            ("condicion_bucle_entero",
             'main(): none\n    x: Int | Bool = 3\n'
             '    while x\n        print("si")\n'),
        ]
        for name, text in cases:
            with self.subTest(program=name):
                _src, _exe, _cert, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)

    def test_ordering_text_bytes_bool(self):
        cases = [
            ("unicode",
             'main(): none\n    print("é" < "z")\n'
             '    print("á" < "é")\n    print("á" <= "á")\n'),
            ("bytes_extremos",
             'main(): none\n    print(b"\\xff" > b"a")\n'
             '    print(b"\\x00" < b"a")\n    print(b"ab" <= b"ab")\n'),
            ("vacio_y_prefijos",
             'main(): none\n    print("" < "a")\n'
             '    print("ab" < "abc")\n    print("abc" > "ab")\n'),
            ("bool_ops",
             'main(): none\n    print(false <= false)\n'
             '    print(true >= false)\n    print(true < false)\n'),
            ("texto_vars",
             'main(): none\n    a: Text = "x"\n    print(a <= "x")\n'
             '    print(a < "y")\n    print(a > "w")\n'),
            ("bytes_vars",
             'main(): none\n    a: Bytes = b"k"\n    b: Bytes = b"ka"\n'
             '    print(a < b)\n    print(b > a)\n'),
            ("bucle_con_orden",
             'main(): none\n    s: Text = "a"\n    n: Int = 0\n'
             '    while n < 3\n        if s < "b"\n            s = "b"\n'
             '        else\n            s = s + "a"\n        n = n + 1\n'
             '    print(n)\n    print(s)\n'),
        ]
        for name, text in cases:
            with self.subTest(program=name):
                _src, _exe, _cert, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)

    def test_equality_struct_alias(self):
        cases = [
            ("decl_alias_ctor_definicion",
             'P = (x: Int)\nR = P\nmain(): none\n'
             '    r: R = P(x: 1)\n    print(r == P(x: 1))\n'),
            ("alias_intermedio",
             'P = (x: Int)\nR = P\nS = R\nmain(): none\n'
             '    r: S = P(x: 1)\n    print(r == P(x: 1))\n'),
            ("ctor_alias_distinto",
             'P = (x: Int)\nR = P\nmain(): none\n'
             '    print(P(x: 1) == R(x: 1))\n'),
            ("homonimos_distintos",
             'P = (x: Int)\nQ = (x: Int)\nmain(): none\n'
             '    print(P(x: 1) == Q(x: 1))\n'),
            ("reasignar_ctor_alias",
             'P = (x: Int)\nR = P\nmain(): none\n'
             '    r: R = P(x: 1)\n    r = R(x: 1)\n'
             '    print(r == P(x: 1))\n    print(r == R(x: 1))\n'),
            ("reasignar_desde_var",
             'P = (x: Int)\nR = P\nmain(): none\n'
             '    r: R = P(x: 1)\n    q: P = P(x: 1)\n    r = q\n'
             '    print(r == P(x: 1))\n'),
        ]
        for name, text in cases:
            with self.subTest(program=name):
                _src, _exe, _cert, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)

    def test_printing_mixed(self):
        cases = [
            ("escalar_union",
             'main(): none\n    x: Int | Text = "a"\n    print(x)\n'),
            ("var_lista_union",
             'main(): none\n    xs: [Int | Text] = [1, "a"]\n'
             '    print(xs)\n'),
            ("literal_mixta",
             'main(): none\n    print([1, "a", 2, "b"])\n'),
            ("elemento_union",
             'main(): none\n    xs: [Int | Text] = [1, "a"]\n'
             '    print(xs[0])\n    print(xs[1])\n'),
            ("bool_texto",
             'main(): none\n    xs: [Bool | Text] = [true, "a", false]\n'
             '    print(xs)\n'),
            ("anidada",
             'main(): none\n    xs: [[Int | Text]] = [[1, "a"], ["b"]]\n'
             '    print(xs)\n'),
            ("struct_campo_mixto",
             'P = (xs: [Int | Text])\nmain(): none\n'
             '    p: P = P(xs: [1, "a"])\n    print(p)\n'),
            ("mapa_valor_union",
             'main(): none\n'
             '    m: [Text: Int | Text] = ["a": 1, "b": "x"]\n    print(m)\n'),
            ("dos_ramas_puntero",
             'P = (x: Int)\nmain(): none\n'
             '    xs: [P | Text] = [P(x: 1), "a"]\n    print(xs)\n'),
        ]
        for name, text in cases:
            with self.subTest(program=name):
                _src, _exe, _cert, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)

class TestUndispatchableUnionsT0029(RustBase):
    """T-0029: las uniones sin despacho por clase ya no imprimen
    basura en silencio: las de firma identica (mapas/listas) y las
    escalar+puntero despachan; el resto es rc 2 honesto, tambien en
    el valor de los mensajes de guarda. Incluye el segfault de
    `emit_fits_h` ante un `none` vivo en ramas contenedor."""

    PARITY = {
        "mapas_identicos_inferidos": (
            "main(): none\n"
            "    xs = [[\"a\": 1], [\"b\": 2]]\n"
            "    print(xs)\n"
        ),
        "mapas_identicos_declarados": (
            "main(): none\n"
            "    xs: [[Text: Int] | [Text: Int]] = "
            "[[\"a\": 1], [\"b\": 2]]\n"
            "    print(xs)\n"
        ),
        "escalar_o_mapa": (
            "main(): none\n"
            "    xs: [Int | [Text: Int]] = [1, [\"a\": 2]]\n"
            "    print(xs)\n"
        ),
                "dos_structs": (
            "P = (x: Int)\nQ = (y: Text)\nmain(): none\n"
            "    xs: [P | Q] = [P(x: 1), Q(y: \"a\")]\n"
            "    print(xs)\n"
        ),
        "listas_distinto_elemento": (
            "main(): none\n"
            "    xs = [[1], [\"a\"]]\n"
            "    print(xs)\n"
        ),
        "mapas_distintas_firmas": (
            "main(): none\n"
            "    xs = [[\"a\": 1, \"b\": 2.5], [\"a\": 1]]\n"
            "    print(xs)\n"
        ),
        "guarda_con_origen_no_despachable": (
            "main(): none\n"
            "    xs: [[Text: Int] | [Text: Real]] = [[\"a\": 1]]\n"
            "    y: Int = xs[0]\n"
            "    print(y)\n"
        ),
        "mapa_o_none_en_lista": (
            "main(): none\n"
            "    xs: [[Text: Int] | none] = [[\"a\": 1], none]\n"
            "    print(xs)\n"
        ),
        "lista_o_none_en_lista_no_segfault": (
            "main(): none\n"
            "    xs: [[Int] | none] = [[1], none]\n"
            "    print(xs)\n"
        ),
        "lista_o_none_como_valor_de_mapa": (
            "main(): none\n"
            "    m: [Text: [Int] | none] = [\"a\": [1], \"b\": none]\n"
            "    print(m)\n"
        ),
    }

    REJECTED = {}

    def test_dispatchable_unions_parity(self):
        for name, text in self.PARITY.items():
            with self.subTest(program=name):
                _src, _exe, _cert, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)

    def test_undispatchable_unions_honest_rc2(self):
        for name, text in self.REJECTED.items():
            with self.subTest(program=name):
                src, exe, _cert, rc, err = self.compile(
                    {"main.tino": text})
                self.assertEqual(rc, 2, err)
                self.assertFalse(os.path.exists(exe))
                self.assertTrue(
                    err.splitlines()[0].startswith(
                        "error: the compiler cannot print a value of type"),
                    err[:300])
                rc_s, _o, _e = run([sys.executable, SPEC, src])
                self.assertNotEqual(rc_s, 2)


class TestStructNominalIdT0030(RustBase):
    """T-0030: la identidad nominal del struct viaja en la palabra
    0 del valor (id del constructor que lo construyo), asi que la
    igualdad nominal sigue al valor por parametros, retornos,
    contenedores y campos, no solo por declaracion/asignacion
    directa. Antes: salida falsa rc 0 en esos flujos."""

    PARITY = {
        "por_parametro": (
            "P = (x: Int)\nR = P\nf(v: R): Bool\n"
            "    return v == P(x: 1)\nmain(): none\n"
            "    print(f(P(x: 1)))\n"
        ),
        "por_retorno": (
            "P = (x: Int)\nR = P\nf(): R\n"
            "    return P(x: 1)\nmain(): none\n"
            "    print(f() == P(x: 1))\n"
        ),
        "por_retorno_de_var": (
            "P = (x: Int)\nf(): P\n"
            "    v = P(x: 1)\n    return v\nmain(): none\n"
            "    print(f() == P(x: 1))\n"
        ),
        "por_lista": (
            "P = (x: Int)\nR = P\nmain(): none\n"
            "    xs: [R] = [P(x: 1)]\n"
            "    print(xs[0] == P(x: 1))\n"
        ),
        "por_mapa": (
            "P = (x: Int)\nR = P\nmain(): none\n"
            "    m: [Text: R] = [\"a\": P(x: 1)]\n"
            "    print(m[\"a\"] == P(x: 1))\n"
        ),
        "por_campo_de_struct": (
            "P = (x: Int)\nS = (p: P)\nR = P\nmain(): none\n"
            "    s = S(p: P(x: 1))\n"
            "    print(s.p == P(x: 1))\n"
        ),
        "constructor_distinto_mismos_campos": (
            "P = (x: Int)\nQ = (x: Int)\nmain(): none\n"
            "    print(P(x: 1) == Q(x: 1))\n"
        ),
        "ctor_por_alias": (
            "P = (x: Int)\nR = P\ng(v: R): Bool\n"
            "    return v == R(x: 1)\nmain(): none\n"
            "    print(g(R(x: 1)))\n    print(g(P(x: 1)))\n"
        ),
    }

    def test_nominal_id_flows(self):
        for name, text in self.PARITY.items():
            with self.subTest(program=name):
                _src, _exe, _cert, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)


class TestStructPrinterGuards(RustBase):
    """Guardas e impresion de structs (cierre de residuos de
    T-0029): la pertenencia contra destino struct camina los
    campos (id nominal + campos), el impresor despacha por el
    id del constructor del valor (no por el tipo estatico), las
    uniones escalar|struct imprimen por clase admitiendo la
    pila, y ningun `none` se pierde al re-tipificar un literal
    (la construccion conserva la presencia para que la guarda
    falle como el espec). Incluye el espejo fiel de `widen`
    (alias desplegados en tipos almacenados)."""

    PARITY = {
        "decl_struct_no_struct": (
            "P = (x: Int)\nmain(): none\n"
            "    p: P = 1\n    print(p)\n"
        ),
        "decl_lista_struct_malo": (
            "P = (x: Int)\nmain(): none\n"
            "    xs: [P] = [1]\n    print(xs)\n"
        ),
        "imprime_nombre_del_ctor": (
            "P = (x: Int)\nQ = (x: Int)\nmain(): none\n"
            "    q: Q = P(x: 1)\n    print(q)\n"
        ),
        "imprime_ctor_int_en_real": (
            "P = (x: Real)\nQ = (x: Int)\nmain(): none\n"
            "    p: P = Q(x: 1)\n    print(p)\n"
        ),
        "lista_real_o_texto": (
            "main(): none\n"
            "    xs: [Real | Text] = [1.5, \"a\"]\n    print(xs)\n"
        ),
        "escalar_real_o_texto": (
            "main(): none\n"
            "    v: Real | Text = 1.5\n    print(v)\n"
            "    v = \"a\"\n    print(v)\n"
        ),
        "union_dos_structs_escalar": (
            "P = (x: Int)\nQ = (y: Text)\nmain(): none\n"
            "    v: P | Q = Q(y: \"a\")\n    print(v)\n"
        ),
        "union_struct_escalar": (
            "P = (x: Int)\nmain(): none\n"
            "    v: P | Int = P(x: 1)\n    print(v)\n"
            "    v = 3\n    print(v)\n"
        ),
        "lista_struct_o_escalar": (
            "P = (x: Int)\nmain(): none\n"
            "    xs: [P | Int] = [P(x: 1), 2]\n    print(xs)\n"
        ),
        "guarda_assign_render_desplegado": (
            "P = (x: Int)\nmain(): none\n"
            "    p: P = P(x: 1)\n    p = 2\n    print(p)\n"
        ),
        "assign_none_a_lista_presencia": (
            "main(): none\n"
            "    xs: [Int | none] = [0]\n    xs = [none]\n"
            "    print(xs)\n"
        ),
        "return_none_a_lista_int": (
            "f(): [Int]\n    return [none]\nmain(): none\n"
            "    print(f())\n"
        ),
        "arg_none_a_lista_int": (
            "f(xs: [Int]): Int\n    return xs.len\nmain(): none\n"
            "    print(f([none]))\n"
        ),
        "decl_mapa_none": (
            "main(): none\n"
            "    m: [Text: Int] = [\"a\": none]\n    print(m)\n"
        ),
        "none_por_indice_a_presencia": (
            "main(): none\n"
            "    xs: [Int | none] = [none]\n"
            "    x: Int | none = none\n    x = xs[0]\n"
            "    print(x)\n"
        ),
    }

    STATIC = {
        "binop_render_desplegado": (
            "P = (x: Int)\nmain(): none\n"
            "    p = P(x: 1)\n    print(p + 1)\n"
        ),
        "campo_sobre_union": (
            "P = (x: Int)\nmain(): none\n"
            "    v: P | Int = P(x: 1)\n    print(v.x)\n"
        ),
    }

    def test_struct_printer_guards_parity(self):
        for name, text in self.PARITY.items():
            with self.subTest(program=name):
                _src, _exe, _cert, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)

    HONEST = {
        # dos clases escalares tras el puntero: el despacho no
        # distingue true de 1 (antes imprimia 1 en silencio)
        "escalar_int_bool_texto": (
            "main(): none\n"
            "    v: Int | Bool | Text = true\n    print(v)\n"
        ),
        "lista_int_bool_texto": (
            "main(): none\n"
            "    xs: [Int | Bool | Text] = [true, \"a\"]\n"
            "    print(xs)\n"
        ),
    }

    def test_multi_scalar_honest_rc2(self):
        for name, text in self.HONEST.items():
            with self.subTest(program=name):
                src, exe, _cert, rc, err = self.compile(
                    {"main.tino": text}, name="prog_" + name)
                self.assertEqual(rc, 2, err)
                self.assertFalse(os.path.exists(exe))
                rc_s, _o, _e = run([sys.executable, SPEC, src])
                self.assertNotEqual(rc_s, 2)

    def test_static_render_desplegado(self):
        for name, text in self.STATIC.items():
            with self.subTest(program=name):
                src, exe, _cert, rc, err = self.compile(
                    {"main.tino": text})
                self.assertEqual(rc, 2, err)
                self.assertFalse(os.path.exists(exe))
                rc_s, out_s, err_s = run([sys.executable, SPEC, src])
                self.assertEqual(rc_s, 2)
                self.assertEqual(err_s, err)
                self.assertEqual(out_s, "")


class TestFitsFormsT0026(RustBase):
    """T-0026 (residuo 7, fits): la pertenencia `fit_in` decide
    por FORMA (un 1.5 no cabe en Int/[Int]/0..10 ni un 0.0 en
    Bool) y el mensaje de la guarda imprime el valor con su
    forma (1.5, [0.0], [1.5] en un rango), discriminando por el
    tag del candidato y no por el rango de sus bits. Un flotante
    entero SI cabe en un rango y se imprime flotante ([2.0]).
    Lo que pierde presencia/form en listas/mapas/campos sin
    parear es rc 2 honesto (sin tags no hay salida falsa)."""

    RC1 = {
        "int_cero_float": (
            "main(): none\n"
            "    x: Real = 0.0\n"
            "    y: Int = x\n"
            "    print(y)\n"
        ),
        "lista_de_real_escalar": (
            "main(): none\n"
            "    x: Real = 1.5\n"
            "    y: [Int] = x\n"
            "    print(y)\n"
        ),
        "mapa_float_a_int": (
            "main(): none\n"
            "    m: [Text: Real] = [\"a\": 1.5]\n"
            "    y: Int = m[\"a\"]\n"
            "    print(y)\n"
        ),
        "bool_cero_float_lista": (
            "main(): none\n"
            "    x: Real = 0.0\n"
            "    ys: [Bool] = [x]\n"
            "    print(ys)\n"
        ),
        "lista_float_en_int": (
            "main(): none\n"
            "    x: Real = 1.5\n"
            "    ys: [Int] = [x]\n"
            "    print(ys)\n"
        ),
        "rango_float_frac_lista": (
            "main(): none\n"
            "    x: Real = 1.5\n"
            "    ys: [0..10] = [x]\n"
            "    print(ys)\n"
        ),
        "rango_float_frac": (
            "main(): none\n"
            "    x: Real = 2.5\n"
            "    y: 0..10 = x\n"
            "    print(y)\n"
        ),
        "rango_float_neg": (
            "main(): none\n"
            "    x: Real = -2.0\n"
            "    y: 0..10 = x\n"
            "    print(y)\n"
        ),
        "mapa_literal_float": (
            "main(): none\n"
            "    m: [Text: Int] = [\"a\": 1.5]\n"
            "    print(m)\n"
        ),
        "nulo_literal_en_int": (
            "main(): none\n"
            "    ys: [Int] = [none]\n"
            "    print(ys)\n"
        ),
        "struct_campo_float": (
            "P = (v: Int)\n"
            "main(): none\n"
            "    x: Real = 1.5\n"
            "    p: P = P(v: x)\n"
            "    print(p)\n"
        ),
        "union_float_a_text": (
            "main(): none\n"
            "    x: Real | Text = 1.5\n"
            "    y: Text = x\n"
            "    print(y)\n"
        ),
        "entero_grande_en_bool_lista": (
            "main(): none\n"
            "    x: Int = 9007199254740993\n"
            "    ys: [Bool] = [x]\n"
            "    print(ys)\n"
        ),
    }

    PARITY = {
        "float_en_rango_lista": (
            "main(): none\n"
            "    x: Real = 2.0\n"
            "    ys: [0..10] = [x]\n"
            "    print(ys)\n"
        ),
        "rango_desde_real": (
            "main(): none\n"
            "    x: Real = 2.0\n"
            "    r: 0..10 = x\n"
            "    print(r)\n"
        ),
    }

    HONEST = {
        "nulo_en_lista_var": (
            "main(): none\n"
            "    x: Int | none = none\n"
            "    ys: [Int] = [x]\n"
            "    print(ys)\n"
        ),
        "nulo_en_lista_conversion": (
            "main(): none\n"
            "    zs: [Int | none] = [none]\n"
            "    ys: [Int] = zs\n"
            "    print(ys)\n"
        ),
        "nulo_en_mapa": (
            "main(): none\n"
            "    x: Int | none = none\n"
            "    m: [Text: Int] = [\"a\": x]\n"
            "    print(m)\n"
        ),
        "nulo_en_mapa_conversion": (
            "main(): none\n"
            "    m1: [Text: Int | none] = [\"a\": none]\n"
            "    m2: [Text: Int] = m1\n"
            "    print(m2)\n"
        ),
        "nulo_en_campo_struct": (
            "P = (v: Int)\n"
            "main(): none\n"
            "    x: Int | none = none\n"
            "    p: P = P(v: x)\n"
            "    print(p)\n"
        ),
    }

    def test_fits_rc1_exact(self):
        for name, text in self.RC1.items():
            with self.subTest(program=name):
                src, exe, _cert, rc, err = self.compile(
                    {"main.tino": text}, name="prog_" + name)
                self.assertEqual(rc, 0, err)
                self.assertEqual(
                    run([exe]), run([sys.executable, SPEC, src]))

    def test_fits_parity(self):
        for name, text in self.PARITY.items():
            with self.subTest(program=name):
                _src, _exe, _cert, tuple_c, tuple_s = self.run_both(
                    {"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)

    def test_presencia_perdida_honest_rc2(self):
        # La conversion pareado -> plano ahora es en runtime:
        # el programa compila, y solo un valor en vivo no
        # representable (tag != 0) cae en el rc 2 honesto, sin
        # salida falsa. Estos casos fallan antes de imprimir.
        for name, text in self.HONEST.items():
            with self.subTest(program=name):
                src, exe, _cert, rc, err = self.compile(
                    {"main.tino": text}, name="prog_" + name)
                self.assertEqual(rc, 0, err)
                self.assertTrue(os.path.exists(exe))
                rc_r, out_r, err_r = run([exe])
                self.assertEqual(rc_r, 2, err_r)
                self.assertEqual(out_r, "")
                self.assertIn("does not support this yet", err_r)
                rc_s, _o, _e = run([sys.executable, SPEC, src])
                self.assertNotEqual(rc_s, 2)


class TestMixedRealUnionT0026(RustBase):
    """T-0026 (residuo 8, uniones mixtas con `Real`): `Real | Text`
    lleva tag de forma en escalares (locales, parametros y
    retornos), asi que un entero disfrazado de `Real` se imprime
    entero (3, 9007199254740993) y no como double subnormal, y
    las guardas deciden por forma con el mensaje exacto. En
    contenedores sin parear (elementos de lista/mapa, campo de
    struct, clave de mapa) el tag no viaja: lo flotante y lo
    puntero siguen en paridad y lo entero es rc 2 honesto."""

    RC1 = {
        "flotante_de_mixta_a_int": (
            "main(): none\n"
            "    y: Real | Text = 1.5\n"
            "    z: Int = y\n"
            "    print(z)\n"
        ),
        "texto_de_mixta_a_int": (
            "main(): none\n"
            "    y: Real | Text = \"a\"\n"
            "    z: Int = y\n"
            "    print(z)\n"
        ),
        "grande_de_mixta_a_text": (
            "main(): none\n"
            "    y: Real | Text = 9007199254740993\n"
            "    z: Text = y\n"
            "    print(z)\n"
        ),
    }

    PARITY = {
        "escalar_entero": (
            "main(): none\n"
            "    y: Real | Text = 3\n"
            "    print(y)\n"
        ),
        "escalar_entero_grande": (
            "main(): none\n"
            "    y: Real | Text = 9007199254740993\n"
            "    print(y)\n"
        ),
        "escalar_flotante": (
            "main(): none\n"
            "    y: Real | Text = 3.5\n"
            "    print(y)\n"
            "    y = 0.0\n"
            "    print(y)\n"
        ),
        "reasignaciones": (
            "main(): none\n"
            "    y: Real | Text = 3\n"
            "    y = \"a\"\n"
            "    print(y)\n"
            "    y = 2.5\n"
            "    print(y)\n"
            "    y = 9007199254740993\n"
            "    print(y)\n"
        ),
        "parametro_mixto": (
            "f(v: Real | Text): none\n"
            "    print(v)\n"
            "main(): none\n"
            "    f(3)\n"
            "    f(3.5)\n"
            "    f(\"a\")\n"
            "    f(9007199254740993)\n"
        ),
        "retorno_entero": (
            "g(): Real | Text\n"
            "    return 3\n"
            "main(): none\n"
            "    print(g())\n"
        ),
        "retorno_texto": (
            "g(): Real | Text\n"
            "    return \"a\"\n"
            "main(): none\n"
            "    print(g())\n"
        ),
        "grande_de_mixta_a_int": (
            "main(): none\n"
            "    y: Real | Text = 9007199254740993\n"
            "    z: Int = y\n"
            "    print(z)\n"
        ),
        "lista_flotante_y_texto": (
            "main(): none\n"
            "    xs: [Real | Text] = [1.5, \"a\"]\n"
            "    print(xs)\n"
            "    print(xs[0])\n"
            "    print(xs[1])\n"
        ),
        "literal_directa_con_variable": (
            "main(): none\n"
            "    y: Real | Text = 9007199254740993\n"
            "    print([y, \"b\", 1.5])\n"
        ),
        # Copiar una lista `[Real]` a `[Real | Text]` baja los
        # tags sin perder forma: todo elemento escalar es
        # flotante (T-0028); lo entero sigue honesto abajo.
        "copia_desde_lista_real": (
            "h(x: [Real]): none\n"
            "    ys: [Real | Text] = x\n"
            "    print(ys)\n"
            "main(): none\n"
            "    h([1.5])\n"
        ),
        "push_desde_real_a_mixta": (
            "main(): none\n"
            "    ys = push([2.5], \"x\")\n"
            "    print(ys)\n"
            "    zs: [Real] = [2.5]\n"
            "    ws: [Real | Text] = push(zs, \"x\")\n"
            "    print(ws)\n"
        ),
    }

    HONEST = {
        "entero_en_lista": (
            "main(): none\n"
            "    xs: [Real | Text] = [3]\n"
            "    print(xs)\n"
        ),
        "entero_grande_en_lista": (
            "main(): none\n"
            "    xs: [Real | Text] = [9007199254740993]\n"
            "    print(xs)\n"
        ),
        "entero_en_mapa": (
            "main(): none\n"
            "    m: [Text: Real | Text] = [\"a\": 3]\n"
            "    print(m)\n"
        ),
        "entero_en_campo": (
            "P = (v: Real | Text)\n"
            "main(): none\n"
            "    p: P = P(v: 3)\n"
            "    print(p)\n"
        ),
        "entero_asignado_en_lista": (
            "main(): none\n"
            "    xs: [Real | Text] = [1.5]\n"
            "    xs[0] = 3\n"
            "    print(xs)\n"
        ),
        "entero_asignado_en_mapa": (
            "main(): none\n"
            "    m: [Text: Real | Text] = [\"a\": 1.5]\n"
            "    m[\"a\"] = 3\n"
            "    print(m)\n"
        ),
        "entero_asignado_en_campo": (
            "P = (v: Real | Text)\n"
            "main(): none\n"
            "    p: P = P(v: 1.5)\n"
            "    p.v = 3\n"
            "    print(p)\n"
        ),
        "entero_como_clave": (
            "main(): none\n"
            "    m: [Real | Text: Int] = [3: 1]\n"
            "    print(m)\n"
        ),
    }

    def test_mixta_rc1_exact(self):
        for name, text in self.RC1.items():
            with self.subTest(program=name):
                src, exe, _cert, rc, err = self.compile(
                    {"main.tino": text}, name="prog_" + name)
                self.assertEqual(rc, 0, err)
                self.assertEqual(
                    run([exe]), run([sys.executable, SPEC, src]))

    def test_mixta_parity(self):
        for name, text in self.PARITY.items():
            with self.subTest(program=name):
                _src, _exe, _cert, tuple_c, tuple_s = self.run_both(
                    {"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)

    def test_mixta_entero_en_contenedor_honest_rc2(self):
        for name, text in self.HONEST.items():
            with self.subTest(program=name):
                src, exe, _cert, rc, err = self.compile(
                    {"main.tino": text}, name="prog_" + name)
                self.assertEqual(rc, 2, err)
                self.assertFalse(os.path.exists(exe))
                rc_s, _o, _e = run([sys.executable, SPEC, src])
                self.assertNotEqual(rc_s, 2)


class TestMergedContainerSigs(RustBase):
    """Uniones de contenedores con la misma clase de layout
    (todas listas con igual pareado de elemento, o todos mapas
    con igual pareado de valor): un unico impresor con el tipo
    fusionado despacha por posicion, como `[Int | Text]`. Con
    clases distintas (mapas de 16 y 24 bytes) despacha la forma
    guardada en la palabra de clase (T-0028 etapa D2). Incluye
    la regresion del bucle infinito: el binder
    duplicaba el `none` al unir asignaciones y la impresora
    opt saltaba a si misma."""

    PARITY = {
        "lista_union_escalar": (
            "main(): none\n"
            "    v: [Int] | [Text] = [\"a\"]\n"
            "    print(v)\n"
            "    v = [1]\n"
            "    print(v)\n"
        ),
        "mapa_union_declarado": (
            "main(): none\n"
            "    m: [Text: Int] | [Text: Text] = [\"a\": \"x\"]\n"
            "    print(m)\n"
        ),
        "lista_de_mapa_union": (
            "main(): none\n"
            "    xs: [[Text: Int] | [Text: Text]] = "
            "[[\"a\": 1], [\"b\": \"y\"]]\n"
            "    print(xs)\n"
        ),
        "mapa_union_con_none": (
            "main(): none\n"
            "    m: [Text: Int] | [Text: Text] | none = "
            "[\"a\": \"x\"]\n"
            "    print(m)\n"
        ),
        "mapa_union_none_asignado": (
            "main(): none\n"
            "    m: [Text: Int] | [Text: Text] | none = "
            "[\"a\": \"x\"]\n"
            "    print(m)\n"
            "    m = none\n"
            "    print(m)\n"
        ),
        "guarda_mapa_union": (
            "main(): none\n"
            "    xs: [[Text: Int] | [Text: Text]] = [[\"a\": 1]]\n"
            "    y: Int = xs[0]\n"
            "    print(y)\n"
        ),
        # mapas de 16 y 24 bytes: la forma viaja en la palabra
        # de clase y q_dyn_map despacha por stride (T-0028 D2)
        "mapas_layout_distinto": (
            "main(): none\n"
            "    xs = [[\"a\": 1], [\"a\": 2.5]]\n"
            "    print(xs)\n"
        ),
        "guarda_lista_union": (
            "main(): none\n"
            "    v: [Int] | [Text] = [\"a\"]\n"
            "    y: Int = v\n"
            "    print(y)\n"
        ),
        "sin_colision_de_impresoras": (
            "main(): none\n"
            "    xs = [[1], [\"a\"]]\n"
            "    ys = [[true], [\"b\"]]\n"
            "    print(xs)\n"
            "    print(ys)\n"
        ),
        "valor_mapa_union_lista": (
            "main(): none\n"
            "    m: [Text: [Int] | [Text]] = "
            "[\"a\": [1], \"b\": [\"x\"]]\n"
            "    print(m)\n"
        ),
        "anidado_profundo": (
            "main(): none\n"
            "    xs = [[[1]], [[\"a\"]]]\n"
            "    print(xs)\n"
        ),
        "campo_struct_union": (
            "P = (xs: [Int] | [Text])\n"
            "main(): none\n"
            "    p = P(xs: [\"a\"])\n"
            "    print(p)\n"
        ),
        "parametro_union": (
            "f(v: [Int] | [Text]): none\n"
            "    print(v)\n"
            "main(): none\n"
            "    f([\"a\"])\n"
            "    f([1])\n"
        ),
    }

    HONEST = {
        # el fusionado Int|Bool no se distingue sin tags
        "listas_int_bool": (
            "main(): none\n"
            "    v: [Int] | [Bool] = [true]\n"
            "    print(v)\n"
        ),
        "triple_multiclase": (
            "main(): none\n"
            "    v: [Int] | [Text] | [Bool] = [true]\n"
            "    print(v)\n"
        ),
    }

    def test_merged_container_parity(self):
        for name, text in self.PARITY.items():
            with self.subTest(program=name):
                _src, _exe, _cert, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)

    def test_merged_container_honest_rc2(self):
        for name, text in self.HONEST.items():
            with self.subTest(program=name):
                src, exe, _cert, rc, err = self.compile(
                    {"main.tino": text}, name="prog_" + name)
                self.assertEqual(rc, 2, err)
                self.assertFalse(os.path.exists(exe))
                rc_s, _o, _e = run([sys.executable, SPEC, src])
                self.assertNotEqual(rc_s, 2)


class TestNumericUnionsT0026(RustBase):
    """T-0026 (uniones numericas): los elementos/campos/valores
    `Int | Real` (y las uniones con `Real` en general) viajan
    pareados (payload, tag) como el `Real` exacto: impresion por
    tag en escalares, listas, mapas y campos de struct, y copia
    con conversion de layout plano<->pareado en asignaciones,
    retornos, argumentos y constructores. Las uniones de listas
    de pareado mixto se construyen planas uniformes."""

    CASES = {
        "campo_struct_union": (
            "P = (x: Int | Real)\n"
            "main(): none\n"
            "    p = P(x: 0.0)\n"
            "    print(p)\n"
            "    print(p.x)\n"
        ),
        "mapa_union": (
            "main(): none\n"
            "    m: [Text: Int | Real] = [\"a\": 0.0, \"b\": 2]\n"
            "    print(m)\n"
            "    print(m[\"a\"])\n"
        ),
        "copia_int_a_real": (
            "main(): none\n"
            "    a: [Int] = [1, 2]\n"
            "    b: [Real] = a\n"
            "    print(b)\n"
        ),
        "lista_union_a_real": (
            "main(): none\n"
            "    xs: [Int | Real] = [0.0, 2, 2.5]\n"
            "    print(xs == [0.0, 2, 2.5])\n"
            "    print(xs == [0, 2.0, 2.5])\n"
            "    ys: [Real] = xs\n"
            "    print(ys)\n"
        ),
        "inferida_con_none": (
            "main(): none\n"
            "    x: Int | Real = 0.0\n"
            "    print(x)\n"
            "    y: Int | Real = 2\n"
            "    print(y)\n"
            "    z = [0.0, none, 2]\n"
            "    print(z)\n"
        ),
        "retorno_conv": (
            "g(): [Real]\n"
            "    a: [Int] = [1, 2]\n"
            "    return a\n"
            "main(): none\n"
            "    print(g())\n"
        ),
        "argumento_conv": (
            "h(xs: [Real]): none\n"
            "    print(xs)\n"
            "main(): none\n"
            "    a: [Int] = [1, 2]\n"
            "    h(a)\n"
        ),
        "ctor_conv": (
            "P = (xs: [Real])\n"
            "main(): none\n"
            "    a: [Int] = [1, 2]\n"
            "    p = P(xs: a)\n"
            "    print(p)\n"
        ),
        "literal_mixto_anidado": (
            "main(): none\n"
            "    zs = [[1, 2.5], [3]]\n"
            "    print(zs)\n"
        ),
        "real_a_int_error": (
            "main(): none\n"
            "    b: [Real] = [0.0, 2]\n"
            "    a: [Int] = b\n"
            "    print(a)\n"
        ),
    }

    def test_numeric_union_parity(self):
        for name, text in self.CASES.items():
            with self.subTest(program=name):
                _src, _exe, _cert, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)


class TestExactCompareT0026(RustBase):
    """T-0026 (auditoria): las comparaciones numericas son EXACTAS
    como las del espec (semantica de Python): con ambas formas
    enteras comparan como enteros y la mezcla entero/float no
    redondea el entero (9007199254740993 > 9007199254740992.0
    es true); la igualdad con alguna forma float promociona a
    float. El writeback de `change` lleva el tag de vuelta. Lo
    Los payloads de canal viajan con tag (cola de tags del canal;
    el recv de presencia recupera el tipo del elemento del canal).
    Las claves de mapa numericas (Real exacta o union numerica
    con Real sin none) tambien viajan con tag en la entrada
    (paso 16/24/32 segun pareados de valor y clave): la igualdad
    es entre formas y el reemplazo conserva la forma de la
    primera insercion. La presencia en claves y las claves con forma `Real`\n    hacia clave simple siguen rc 2 (residual f1)."""

    PARITY = {
        "orden_var_entero": (
            "main(): none\n"
            "    x: Real = 9007199254740993\n"
            "    print(x > 9007199254740992)\n"
            "    print(x >= 9007199254740993)\n"
            "    print(x <= 9007199254740992)\n"
            "    print(x == 9007199254740992)\n"
            "    print(x <> 9007199254740992)\n"
        ),
        "orden_var_float": (
            "main(): none\n"
            "    x: Real = 9007199254740992.0\n"
            "    print(x > 9007199254740992)\n"
            "    print(x == 9007199254740992)\n"
            "    print(x < 9007199254740993)\n"
            "    print(x >= 9007199254740992.0)\n"
        ),
        "orden_param": (
            "f(v: Real): Bool\n"
            "    return v > 9007199254740992\n"
            "main(): none\n"
            "    print(f(9007199254740993))\n"
            "    print(f(9007199254740992.0))\n"
            "    print(f(9007199254740991))\n"
        ),
        "orden_literales": (
            "main(): none\n"
            "    print(9007199254740993 > 9007199254740992.0)\n"
            "    print(9007199254740993 == 9007199254740992.0)\n"
            "    print(9007199254740993 <> 9007199254740992.0)\n"
            "    print(3 > 2.5)\n"
            "    print(-3 < -2.5)\n"
        ),
        "orden_var_var": (
            "main(): none\n"
            "    a: Real = 9007199254740993\n"
            "    b: Real = 9007199254740992\n"
            "    print(a > b)\n"
            "    print(a == b)\n"
            "    print(b < a)\n"
            "    print(a >= b)\n"
        ),
        "orden_var_none": (
            "main(): none\n"
            "    x: Real | none = 9007199254740993\n"
            "    print(x > 9007199254740992)\n"
            "    print(x == 9007199254740992.0)\n"
        ),
        "orden_negativos": (
            "main(): none\n"
            "    x: Real = -9007199254740993\n"
            "    print(x < -9007199254740992)\n"
            "    print(x == -9007199254740992.0)\n"
            "    print(x < -9007199254740992.0)\n"
            "    print(-x > 9007199254740992)\n"
        ),
        "orden_borde_i64": (
            "main(): none\n"
            "    x: Real = 9223372036854775807\n"
            "    print(x > 9223372036854775807.0)\n"
            "    print(x < 9223372036854775808.0)\n"
            "    print(x == 9223372036854775807.0)\n"
        ),
        "orden_union": (
            "main(): none\n"
            "    x: Int | Real = 9007199254740993\n"
            "    print(x > 9007199254740992)\n"
            "    print(x == 9007199254740992)\n"
            "    print(x == 9007199254740992.0)\n"
        ),
        "igualdad_promocion": (
            "main(): none\n"
            "    x: Real = 2\n"
            "    print(x == 2.0)\n"
            "    print(x == 2)\n"
            "    y: Real = 0.0\n"
            "    print(y == 0)\n"
            "    print(y >= 0.0)\n"
            "    print(y < 1)\n"
        ),
        "orden_indexada": (
            "main(): none\n"
            "    xs: [Real] = [9007199254740993]\n"
            "    print(xs[0] > 9007199254740992)\n"
            "    print(xs[0] == 9007199254740992)\n"
            "    print(xs[0] == 9007199254740992.0)\n"
        ),
        "orden_campo": (
            "P = (x: Real)\n"
            "main(): none\n"
            "    a = P(x: 9007199254740993)\n"
            "    print(a.x > 9007199254740992)\n"
            "    print(a.x == 9007199254740992)\n"
            "    print(a.x == 9007199254740992.0)\n"
        ),
        "orden_llamada": (
            "f(): Real\n"
            "    return 9007199254740993\n"
            "main(): none\n"
            "    print(f() > 9007199254740992)\n"
            "    print(f() == 9007199254740992)\n"
            "    print(f() == 9007199254740992.0)\n"
        ),
        "orden_cada": (
            "main(): none\n"
            "    x: Real = 9007199254740993\n"
            "    each v in [x]\n"
            "        print(v > 9007199254740992)\n"
            "        print(v == 9007199254740992)\n"
        ),
        "orden_operando_bin": (
            "main(): none\n"
            "    x: Real = 9007199254740993\n"
            "    print((x + 1) > 9007199254740993)\n"
            "    print((x + 0.5) > 9007199254740992.0)\n"
        ),
        "change_tag": (
            "inc(change x: Real): none\n"
            "    x = 0.0\n"
            "main(): none\n"
            "    v: Real = 9007199254740993\n"
            "    inc(change v)\n"
            "    print(v)\n"
        ),
        "change_tag_arit": (
            "inc1(change x: Real): none\n"
            "    x = x + 1.0\n"
            "main(): none\n"
            "    v: Real = 9007199254740993\n"
            "    inc1(change v)\n"
            "    print(v)\n"
        ),
        "change_union": (
            "inc(change x: Real): none\n"
            "    x = 0.0\n"
            "main(): none\n"
            "    v: Int | Real = 9007199254740993\n"
            "    inc(change v)\n"
            "    print(v)\n"
        ),
        "change_retorno": (
            "lee(change x: Real): Real\n"
            "    return x\n"
            "main(): none\n"
            "    v: Real = 9007199254740993\n"
            "    print(lee(change v))\n"
            "    print(v)\n"
        ),
        "where_r9": (
            "Pos = x: Real where x > 0.0\n"
            "main(): none\n"
            "    y: Pos = 1.5\n"
            "    print(y)\n"
            "    ys: [Pos] = [1.5, 2]\n"
            "    print(ys)\n"
        ),
        "where_rechaza": (
            "Big = x: Real where x > 2.0\n"
            "main(): none\n"
            "    y: Big = 1.5\n"
            "    print(y)\n"
        ),
        "pred_big_acepta": (
            "Big = x: Real where x > 9007199254740992\n"
            "main(): none\n"
            "    y: Big = 9007199254740993\n"
            "    print(y)\n"
        ),
        "pred_big_float_acepta": (
            "Big = x: Real where x > 9007199254740992.0\n"
            "main(): none\n"
            "    y: Big = 9007199254740993\n"
            "    print(y)\n"
        ),
        "pred_big_rechaza": (
            "Big = x: Real where x < 9007199254740992\n"
            "main(): none\n"
            "    y: Big = 9007199254740993\n"
            "    print(y)\n"
        ),
        "pred_big_igualdad_rechaza": (
            "Big = x: Real where x == 9007199254740992\n"
            "main(): none\n"
            "    y: Big = 9007199254740993\n"
            "    print(y)\n"
        ),
        "pred_float_rechaza": (
            "Big = x: Real where x > 2.0\n"
            "main(): none\n"
            "    y: Big = 1.5\n"
            "    print(y)\n"
        ),
        "pred_lista_big": (
            "Big = x: Real where x > 9007199254740992\n"
            "main(): none\n"
            "    ys: [Big] = [9007199254740993, 9007199254740995]\n"
            "    print(ys)\n"
        ),
        "pred_lista_big_rechaza": (
            "Big = x: Real where x > 9007199254740992\n"
            "main(): none\n"
            "    ys: [Big] = [9007199254740991]\n"
            "    print(ys)\n"
        ),
        "pred_mapa_big": (
            "Big = x: Real where x > 9007199254740992\n"
            "main(): none\n"
            "    m: [Text: Big] = [\"a\": 9007199254740993]\n"
            "    print(m)\n"
        ),
        "pred_struct_big": (
            "Big = x: Real where x > 9007199254740992\n"
            "P = (x: Big)\n"
            "main(): none\n"
            "    a: P = P(x: 9007199254740993)\n"
            "    print(a)\n"
        ),
        "pred_llamada_big": (
            "f(): Real\n"
            "    return 9007199254740993\n"
            "Big = x: Real where x > 9007199254740992\n"
            "main(): none\n"
            "    y: Big = f()\n"
            "    print(y)\n"
        ),
        "pred_bin_big": (
            "Big = x: Real where x > 9007199254740992\n"
            "main(): none\n"
            "    x: Real = 9007199254740992\n"
            "    y: Big = x + 1\n"
            "    print(y)\n"
        ),
        "pred_var_big": (
            "Big = x: Real where x > 9007199254740992\n"
            "main(): none\n"
            "    x: Real = 9007199254740993\n"
            "    y: Big = x\n"
            "    print(y)\n"
        ),
        "pred_float_var": (
            "Pos = x: Real where x > 0.0\n"
            "main(): none\n"
            "    x: Real = 1.5\n"
            "    y: Pos = x\n"
            "    print(y)\n"
        ),
        "pred_lista_float_big": (
            "Big = x: Real where x < 9007199254740994.0\n"
            "main(): none\n"
            "    ys: [Big] = [9007199254740992.0]\n"
            "    print(ys)\n"
        ),
        "pred_in_expr": (
            "Big = x: Real where x > 9007199254740992\n"
            "main(): none\n"
            "    x: Real = 9007199254740993\n"
            "    print(x in Big)\n"
            "    z: Real = 5\n"
            "    print(z in Big)\n"
        ),
        "pred_neg_rechaza": (
            "Neg = x: Real where -x < 9007199254740992\n"
            "main(): none\n"
            "    y: Neg = -9007199254740993\n"
            "    print(y)\n"
        ),
        "pred_y_big": (
            "Big = x: Real where x > 9007199254740992 and x < 9007199254740994.0\n"
            "main(): none\n"
            "    y: Big = 9007199254740993\n"
            "    print(y)\n"
        ),
        "pred_asign_big": (
            "Big = x: Real where x > 9007199254740992\n"
            "main(): none\n"
            "    y: Big = 9007199254740995\n"
            "    y = 9007199254740993\n"
            "    print(y)\n"
        ),
        "pred_asign_big_rechaza": (
            "Big = x: Real where x > 9007199254740992\n"
            "main(): none\n"
            "    y: Big = 9007199254740995\n"
            "    y = 9007199254740991\n"
            "    print(y)\n"
        ),
        "change_captura": (
            "inc(change x: Real): none\n"
            "    x = 0.0\n"
            "main(): none\n"
            "    v: Real = 9007199254740993\n"
            "    g = (): none\n"
            "        inc(change v)\n"
            "    g()\n"
            "    print(v)\n"
        ),
        "change_captura_presencia": (
            "h(change v: Int | none): none\n"
            "    v = none\n"
            "main(): none\n"
            "    y: Int | none = 5\n"
            "    g = (): none\n"
            "        h(change y)\n"
            "        print(y)\n"
            "    g()\n"
            "    print(y)\n"
        ),
        "change_captura_mixta": (
            "h(change v: Real | Text): none\n"
            "    v = 9007199254740993\n"
            "main(): none\n"
            "    y: Real | Text = \"a\"\n"
            "    g = (): none\n"
            "        h(change y)\n"
            "        print(y)\n"
            "    g()\n"
            "    print(y)\n"
        ),
        "change_captura_doble": (
            "h(change a: Real, change b: Real): none\n"
            "    a = 1.5\n"
            "    b = 9007199254740993\n"
            "main(): none\n"
            "    x: Real = 3\n"
            "    y: Real = 0.0\n"
            "    g = (): none\n"
            "        h(change y, change x)\n"
            "        print(x)\n"
            "        print(y)\n"
            "    g()\n"
            "    print(x)\n"
            "    print(y)\n"
        ),
        "change_captura_retorno_tag": (
            "lee(change v: Real): Real\n"
            "    r: Real = v\n"
            "    v = 0.0\n"
            "    return r\n"
            "main(): none\n"
            "    y: Real = 9007199254740993\n"
            "    g = (): none\n"
            "        print(lee(change y))\n"
            "        print(y)\n"
            "    g()\n"
            "    print(y)\n"
        ),
        "change_captura_anidada": (
            "h(change v: Real): none\n"
            "    v = 1.5\n"
            "main(): none\n"
            "    y: Real = 3\n"
            "    g = (): none\n"
            "        k = (): none\n"
            "            h(change y)\n"
            "            print(y)\n"
            "        k()\n"
            "        print(y)\n"
            "    g()\n"
            "    print(y)\n"
        ),
        "chan_real": (
            "main(): none\n"
            "    c: Chan(Real) = channel(1)\n"
            "    send(c, 9007199254740993)\n"
            "    print(recv(c))\n"
            "    send(c, 0.0)\n"
            "    print(recv(c))\n"
        ),
        "chan_union": (
            "main(): none\n"
            "    c: Chan(Int | Real) = channel(1)\n"
            "    send(c, 0.0)\n"
            "    print(recv(c))\n"
        ),
        "chan_presencia": (
            "emisor(c: Chan(Int | none), v: Int | none): none\n"
            "    send(c, v)\n"
            "main(): none\n"
            "    c: Chan(Int | none) = channel(1)\n"
            "    spawn emisor(c, 5)\n"
            "    spawn emisor(c, none)\n"
            "    print(recv(c))\n"
            "    print(recv(c))\n"
        ),
        "chan_rendez": (
            "productor(c: Chan(Real)): none\n"
            "    send(c, 9007199254740993)\n"
            "    send(c, 0.0)\n"
            "\n"
            "main(): none\n"
            "    c: Chan(Real) = channel(0)\n"
            "    spawn productor(c)\n"
            "    print(recv(c))\n"
            "    print(recv(c))\n"
        ),
        "chan_conv_ok": (
            "main(): none\n"
            "    c: Chan(Real) = channel(1)\n"
            "    send(c, 9007199254740993)\n"
            "    d: Chan(Int) = c\n"
            "    print(recv(d))\n"
        ),
        "chan_conv_fallo": (
            "main(): none\n"
            "    c: Chan(Real) = channel(1)\n"
            "    send(c, 0.0)\n"
            "    d: Chan(Int) = c\n"
            "    print(recv(d))\n"
        ),
        "chan_presencia_var": (
            "emisor(c: Chan(Int | none), v: Int | none): none\n"
            "    send(c, v)\n"
            "\n"
            "main(): none\n"
            "    c: Chan(Int | none) = channel(2)\n"
            "    spawn emisor(c, none)\n"
            "    x: Int | none = recv(c)\n"
            "    print(x)\n"
            "    print(x == none)\n"
        ),
        "mapa_clave_real": (
            "main(): none\n"
            "    m: [Real: Int] = [0.0: 1, 1.5: 2]\n"
            "    print(m)\n"
        ),
        "mapa_clave_union": (
            "main(): none\n"
            "    m: [Int | Real: Text] = [0.0: \"a\"]\n"
            "    print(m)\n"
        ),
        "mapa_clave_bigint": (
            "main(): none\n"
            "    m: [Real: Int] = [9007199254740993: 1, 3: 2]\n"
            "    print(m)\n"
            "    print(m[0.0])\n"
        ),
        "mapa_clave_reemplazo": (
            "main(): none\n"
            "    m: [Real: Int] = [0.0: 1, 0: 2, 3: 4]\n"
            "    print(m)\n"
            "    n: [Int | Real: Text] = [0: \"entero\"]\n"
            "    n[0.0] = \"flotante\"\n"
            "    print(n)\n"
            "    print(n[0])\n"
            "    print(n[0.0])\n"
        ),
        "mapa_clave_ambos_pareados": (
            "main(): none\n"
            "    m: [Real: Real] = [0.0: 1.5, 2: 3]\n"
            "    print(m)\n"
            "    m[2.0] = 9.5\n"
            "    m[7] = 0.5\n"
            "    print(m)\n"
            "    print(m[0])\n"
            "    print(m[2.5])\n"
        ),
        "mapa_clave_copia": (
            "main(): none\n"
            "    a: [Int | Real: Int] = [0.0: 1, 3: 2]\n"
            "    b: [Real: Int] = a\n"
            "    print(b)\n"
            "    b[0] = 9\n"
            "    print(b)\n"
            "    print(a)\n"
        ),
        "mapa_clave_each": (
            "main(): none\n"
            "    m: [Real: Int] = [0.0: 1, 3: 2, 2.5: 10]\n"
            "    s: Int = 0\n"
            "    each k in m\n"
            "        s = s + m[k]\n"
            "    print(s)\n"
            "    print(m)\n"
        ),
        "mapa_clave_anidado": (
            "main(): none\n"
            "    m: [Real: [Int]] = [0.0: [1, 2], 3: [30]]\n"
            "    m[3][0] = 99\n"
            "    print(m)\n"
            "    m[0.0][1] = 22\n"
            "    print(m)\n"
        ),
        "mapa_clave_igualdad": (
            "main(): none\n"
            "    a: [Real: Int] = [0.0: 1, 3: 2]\n"
            "    b: [Real: Int] = [0: 1, 3.0: 2]\n"
            "    c: [Real: Int] = [0.0: 9, 3: 2]\n"
            "    print(a == b)\n"
            "    print(a == c)\n"
            "    print(a == a)\n"
        ),
        "mapa_clave_real_none": (
            "main(): none\n"
            "    m: [Real | none: Int] = [none: 1, 0.0: 2]\n"
            "    print(m)\n"
        ),
        "mapa_clave_presencia_int": (
            "main(): none\n"
            "    m: [Int | none: Text] = [none: \"ausente\", 0: \"cero\"]\n"
            "    print(m)\n"
            "    print(m[0])\n"
            "    k: Int | none = none\n"
            "    print(m[k])\n"
        ),
        "mapa_clave_presencia_texto": (
            "main(): none\n"
            "    k: Text | none = none\n"
            "    m: [Text | none: Int] = [k: 1, \"a\": 2]\n"
            "    print(m)\n"
            "    print(m[k])\n"
            "    print(m[\"a\"])\n"
        ),
        "mapa_clave_presencia_bool": (
            "main(): none\n"
            "    m: [Bool | none: Int] = [none: 1, true: 2, false: 3]\n"
            "    print(m)\n"
            "    print(m[false])\n"
        ),
        "mapa_clave_presencia_reemplazo": (
            "main(): none\n"
            "    m: [Int | none: Text] = [none: \"a\", 0: \"b\", none: \"c\"]\n"
            "    print(m)\n"
            "    print(m[0])\n"
        ),
        "mapa_clave_presencia_asignacion": (
            "main(): none\n"
            "    m: [Int | none: Text] = [none: \"ausente\", 0: \"cero\"]\n"
            "    m[0] = \"w\"\n"
            "    print(m)\n"
            "    k: Int | none = 0\n"
            "    m[k] = \"v\"\n"
            "    print(m)\n"
        ),
        "mapa_clave_presencia_each": (
            "main(): none\n"
            "    m: [Int | none: Text] = [none: \"ausente\", 0: \"cero\"]\n"
            "    each k in m\n"
            "        print(k)\n"
            "        print(m[k])\n"
        ),
        "mapa_clave_presencia_igualdad": (
            "main(): none\n"
            "    a: [Int | none: Text] = [none: \"x\", 0: \"y\"]\n"
            "    b: [Int | none: Text] = [0: \"y\", none: \"x\"]\n"
            "    c: [Int | none: Text] = [0: \"x\", none: \"y\"]\n"
            "    print(a == b)\n"
            "    print(a == c)\n"
        ),
        "mapa_clave_presencia_valor_real": (
            "main(): none\n"
            "    m: [Int | none: Real] = [none: 1.5, 0: 2]\n"
            "    print(m)\n"
            "    print(m[0])\n"
        ),
        "mapa_clave_union_none": (
            "main(): none\n"
            "    m: [Int | Real | none: Text] = [none: \"a\", 0.0: \"b\", 0: \"c\", 2: \"d\"]\n"
            "    print(m)\n"
        ),
        "mapa_clave_presencia_struct": (
            "P = (m: [Int | none: Text])\n"
            "main(): none\n"
            "    p = P(m: [none: \"a\", 0: \"b\"])\n"
            "    k: Int | none = none\n"
            "    p.m[k] = \"z\"\n"
            "    print(p)\n"
            "    print(p.m[0])\n"
        ),
        "lista_real_param_cero": (
            "f(k: Real): none\n"
            "    xs: [Int] = [k]\n"
            "    print(xs)\n"
            "main(): none\n"
            "    f(0.0)\n"
        ),
        "lista_real_param_dos": (
            "f(k: Real): none\n"
            "    xs: [Int] = [k]\n"
            "    print(xs)\n"
            "main(): none\n"
            "    f(2.0)\n"
        ),
        "lista_union_real_cero": (
            "f(k: Int | Real): none\n"
            "    xs: [Int] = [k, 7]\n"
            "    print(xs)\n"
            "main(): none\n"
            "    f(0.0)\n"
        ),
        "lista_union_entera_pasa": (
            "f(k: Int | Real): none\n"
            "    xs: [Int] = [k, 7]\n"
            "    print(xs)\n"
            "main(): none\n"
            "    f(3)\n"
        ),
        "lista_real_a_bool": (
            "f(k: Real): none\n"
            "    xs: [Bool] = [k]\n"
            "    print(xs)\n"
            "main(): none\n"
            "    f(0.0)\n"
        ),
        "lista_real_a_texto": (
            "f(k: Real): none\n"
            "    xs: [Text] = [k]\n"
            "    print(xs)\n"
            "main(): none\n"
            "    f(2.0)\n"
        ),
        "mapa_valor_real_param": (
            "f(k: Real): none\n"
            "    m: [Text: Int] = [\"a\": k]\n"
            "    print(m)\n"
            "main(): none\n"
            "    f(0.0)\n"
        ),
        "mapa_valor_real_param2": (
            "f(k: Real): none\n"
            "    m: [Text: Int] = [\"a\": k]\n"
            "    print(m)\n"
            "main(): none\n"
            "    f(2.0)\n"
        ),
        "lista_real_local_funcion": (
            "g(x: Real): Real\n"
            "    return(x)\n"
            "f(k: Real): none\n"
            "    y: Real = g(k)\n"
            "    xs: [Int] = [y]\n"
            "    print(xs)\n"
            "main(): none\n"
            "    f(0.0)\n"
        ),
        "lista_anidada_lista_real": (
            "main(): none\n"
            "    ys: [Real] = [0.0]\n"
            "    xs: [[Int]] = [ys]\n"
            "    print(xs)\n"
        ),
        "lista_entero_grande_union": (
            "f(k: Int | Real): none\n"
            "    xs: [Int] = [k]\n"
            "    print(xs)\n"
            "main(): none\n"
            "    f(9007199254740993)\n"
        ),
        "mapa_clave_plana_a_pareada": (
            "main(): none\n"
            "    m: [Int: Int] = [1: 2]\n"
            "    n: [Int | Real: Int] = m\n"
            "    print(n)\n"
            "    print(n[1])\n"
            "    print(n[1.0])\n"
        ),
        "mapa_clave_plana_a_presencia": (
            "main(): none\n"
            "    m: [Int: Int] = [1: 2, 0: 3]\n"
            "    n: [Int | none: Int] = m\n"
            "    print(n)\n"
            "    print(n[1])\n"
            "    print(n[0])\n"
        ),
        "mapa_clave_plana_retorno": (
            "f(): [Int | Real: Int]\n"
            "    m: [Int: Int] = [1: 2]\n"
            "    return(m)\n"
            "main(): none\n"
            "    print(f())\n"
        ),
        "mapa_clave_plana_arg": (
            "g(n: [Int | Real: Int]): none\n"
            "    print(n)\n"
            "main(): none\n"
            "    m: [Int: Int] = [1: 2]\n"
            "    g(m)\n"
        ),
        "mapa_clave_plana_anidada": (
            "main(): none\n"
            "    xs: [[Int: Int]] = [[1: 2]]\n"
            "    ys: [[Int | Real: Int]] = xs\n"
            "    print(ys)\n"
        ),
        "mapa_clave_pareada_a_plana": (
            "main(): none\n"
            "    m: [Int | Real: Int] = [1: 2]\n"
            "    n: [Int: Int] = m\n"
            "    print(n)\n"
        ),
        "copia_lista_presencia_presente": (
            "main(): none\n"
            "    xs: [Int | none] = [1, 2]\n"
            "    ys: [Int] = xs\n"
            "    print(ys)\n"
            "    print(ys[0] + ys[1])\n"
        ),
        "copia_lista_presencia_vacia": (
            "main(): none\n"
            "    xs: [Int | none] = []\n"
            "    ys: [Int] = xs\n"
            "    print(ys)\n"
        ),
        "copia_lista_presencia_retorno": (
            "f(): [Int]\n"
            "    xs: [Int | none] = [1, 2]\n"
            "    return xs\n"
            "main(): none\n"
            "    print(f())\n"
        ),
        "copia_lista_presencia_arg": (
            "g(ys: [Int]): none\n"
            "    print(ys)\n"
            "main(): none\n"
            "    xs: [Int | none] = [1, 2]\n"
            "    g(xs)\n"
        ),
        "copia_lista_presencia_asignacion": (
            "main(): none\n"
            "    xs: [Int | none] = [1, 2]\n"
            "    ys: [Int] = [9]\n"
            "    ys = xs\n"
            "    print(ys)\n"
        ),
        "copia_lista_presencia_anidada": (
            "main(): none\n"
            "    xs: [[Int | none]] = [[1], [2]]\n"
            "    ys: [[Int]] = xs\n"
            "    print(ys)\n"
        ),
        "copia_lista_presencia_campo": (
            "S = (m: [Int | none])\n"
            "main(): none\n"
            "    s: S = S(m: [1, 2])\n"
            "    ys: [Int] = s.m\n"
            "    print(ys)\n"
        ),
        "copia_lista_bool_presencia_presente": (
            "main(): none\n"
            "    xs: [Bool | none] = [true]\n"
            "    ys: [Bool] = xs\n"
            "    print(ys)\n"
        ),
        "copia_lista_bool_presencia_rc1": (
            "main(): none\n"
            "    xs: [Bool | none] = [true, none]\n"
            "    ys: [Bool] = xs\n"
            "    print(ys)\n"
        ),
        "copia_lista_real_none_a_int_rc1": (
            "main(): none\n"
            "    xs: [Real | none] = [0.0, 1]\n"
            "    ys: [Int] = xs\n"
            "    print(ys)\n"
        ),
        "copia_mapa_valor_presencia_presente": (
            "main(): none\n"
            "    m: [Text: Int | none] = [\"a\": 1]\n"
            "    n: [Text: Int] = m\n"
            "    print(n)\n"
            "    print(n[\"a\"])\n"
        ),
        "copia_mapa_valor_bool_rc1": (
            "main(): none\n"
            "    m: [Text: Bool | none] = [\"a\": none]\n"
            "    n: [Text: Bool] = m\n"
            "    print(n)\n"
        ),
        "copia_mapa_clave_presencia_presente": (
            "main(): none\n"
            "    m: [Int | none: Text] = [1: \"a\"]\n"
            "    n: [Int: Text] = m\n"
            "    print(n)\n"
            "    print(n[1])\n"
        ),
        "mapa_clave_real_entera_var": (
            "main(): none\n"
            "    x: Real = 2\n"
            "    m: [Int: Text] = [x: \"a\"]\n"
            "    print(m)\n"
        ),
        "mapa_clave_real_param_entera": (
            "f(k: Real): none\n"
            "    m: [Int: Int] = [k: 1]\n"
            "    print(m)\n"
            "main(): none\n"
            "    f(3)\n"
        ),
        "lista_literal_none_presente": (
            "main(): none\n"
            "    x: Int | none = 5\n"
            "    xs: [Int] = [x]\n"
            "    print(xs)\n"
        ),
        "mapa_literal_none_presente": (
            "main(): none\n"
            "    x: Int | none = 5\n"
            "    m: [Text: Int] = [\"a\": x]\n"
            "    print(m)\n"
        ),
        "indice_none_presente": (
            "main(): none\n"
            "    xs: [Int] = [1]\n"
            "    x: Int | none = 5\n"
            "    xs[0] = x\n"
            "    print(xs)\n"
        ),
        "mapa_valor_none_presente": (
            "main(): none\n"
            "    m: [Text: Int] = [\"a\": 1]\n"
            "    x: Int | none = 7\n"
            "    m[\"a\"] = x\n"
            "    print(m)\n"
        ),
        "campo_none_presente": (
            "P = (x: Int)\n"
            "main(): none\n"
            "    p = P(x: 1)\n"
            "    v: Int | none = 9\n"
            "    p.x = v\n"
            "    print(p)\n"
        ),
        "ctor_none_presente": (
            "P = (x: Int)\n"
            "main(): none\n"
            "    v: Int | none = 4\n"
            "    p = P(x: v)\n"
            "    print(p)\n"
        ),
        "retorno_none_presente": (
            "f(): Int\n"
            "    v: Int | none = 5\n"
            "    return v\n"
            "main(): none\n"
            "    print(f())\n"
        ),
        "arg_none_presente": (
            "g(v: Int): none\n"
            "    print(v)\n"
            "main(): none\n"
            "    x: Int | none = 5\n"
            "    g(x)\n"
        ),
        "clave_mapa_none_presente": (
            "main(): none\n"
            "    m: [Int: Text] = [1: \"a\"]\n"
            "    k: Int | none = 1\n"
            "    m[k] = \"b\"\n"
            "    print(m)\n"
        ),
    }

    # Conversion pareado -> plano: el programa compila y un
    # valor en vivo no representable (tag de presencia o forma
    # flotante hacia un layout sin tag) cae en runtime rc 2
    # honesto, antes de cualquier salida. El espec lo ejecuta
    # (rc 0) conservando la forma que el layout plano no puede
    # representar.
    RUNTIME_HONEST = {
        "mapa_clave_real_literal": (
            "main(): none\n"
            "    m: [Int: Int] = [0.0: 1]\n"
            "    print(m)\n"
        ),
        "mapa_clave_real_param": (
            "f(k: Real): none\n"
            "    m: [Int: Int] = [k: 1]\n"
            "    print(m)\n"
            "main(): none\n"
            "    f(0.0)\n"
        ),
        "mapa_copia_presencia_a_plano": (
            "main(): none\n"
            "    m: [Int | none: Text] = [none: \"a\", 0: \"b\"]\n"
            "    n: [Int: Text] = m\n"
            "    print(n)\n"
        ),
        "lista_copia_presencia_a_plano": (
            "main(): none\n"
            "    xs: [Int | none] = [none, 2]\n"
            "    ys: [Int] = xs\n"
            "    print(ys)\n"
        ),
        "copia_lista_presencia_ausente": (
            "main(): none\n"
            "    xs: [Int | none] = [1, none, 2]\n"
            "    ys: [Int] = xs\n"
            "    print(ys)\n"
        ),
        "copia_mapa_valor_presencia_ausente": (
            "main(): none\n"
            "    m: [Text: Int | none] = [\"a\": 1, \"b\": none]\n"
            "    n: [Text: Int] = m\n"
            "    print(n)\n"
        ),
        "copia_mapa_clave_real_ausente": (
            "main(): none\n"
            "    m: [Int | Real: Text] = [1.5: \"a\"]\n"
            "    n: [Int: Text] = m\n"
            "    print(n)\n"
        ),
        "copia_mapa_clave_presencia_ausente": (
            "main(): none\n"
            "    m: [Int | none: Text] = [none: \"a\", 1: \"b\"]\n"
            "    n: [Int: Text] = m\n"
            "    print(n)\n"
        ),
        "lista_literal_none_ausente": (
            "main(): none\n"
            "    x: Int | none = none\n"
            "    xs: [Int] = [x]\n"
            "    print(xs)\n"
        ),
        "mapa_literal_none_ausente": (
            "main(): none\n"
            "    x: Int | none = none\n"
            "    m: [Text: Int] = [\"a\": x]\n"
            "    print(m)\n"
        ),
        "indice_none_ausente": (
            "main(): none\n"
            "    xs: [Int] = [1]\n"
            "    x: Int | none = none\n"
            "    xs[0] = x\n"
            "    print(xs)\n"
        ),
        "mapa_valor_none_ausente": (
            "main(): none\n"
            "    m: [Text: Int] = [\"a\": 1]\n"
            "    x: Int | none = none\n"
            "    m[\"a\"] = x\n"
            "    print(m)\n"
        ),
        "campo_none_ausente": (
            "P = (x: Int)\n"
            "main(): none\n"
            "    p = P(x: 1)\n"
            "    v: Int | none = none\n"
            "    p.x = v\n"
            "    print(p)\n"
        ),
        "ctor_none_ausente": (
            "P = (x: Int)\n"
            "main(): none\n"
            "    v: Int | none = none\n"
            "    p = P(x: v)\n"
            "    print(p)\n"
        ),
        "retorno_none_ausente": (
            "f(): Int\n"
            "    v: Int | none = none\n"
            "    return v\n"
            "main(): none\n"
            "    print(f())\n"
        ),
        "arg_none_ausente": (
            "g(v: Int): none\n"
            "    print(v)\n"
            "main(): none\n"
            "    x: Int | none = none\n"
            "    g(x)\n"
        ),
        "clave_mapa_none_ausente": (
            "main(): none\n"
            "    m: [Int: Text] = [1: \"a\"]\n"
            "    k: Int | none = none\n"
            "    m[k] = \"b\"\n"
            "    print(m)\n"
        ),
    }

    def test_exact_compare_parity(self):
        for name, text in self.PARITY.items():
            with self.subTest(program=name):
                _src, _exe, _cert, tuple_c, tuple_s = \
                    self.run_both({"main.tino": text})
                self.assertEqual(tuple_c, tuple_s)

    def test_exact_compare_runtime_honest_rc2(self):
        for name, text in self.RUNTIME_HONEST.items():
            with self.subTest(program=name):
                src, exe, _cert, rc, err = self.compile(
                    {"main.tino": text}, name="prog_" + name)
                self.assertEqual(rc, 0, err)
                self.assertTrue(os.path.exists(exe))
                rc_r, out_r, err_r = run([exe])
                self.assertEqual(rc_r, 2, err_r)
                self.assertEqual(out_r, "")
                self.assertIn("does not support this yet", err_r)
                rc_s, _o, _e = run([sys.executable, SPEC, src])
                self.assertNotEqual(rc_s, 2)


class TestDeterministicOutputT0039(RustBase):
    # T-0039: mismo programa, mismo binario en cada proceso
    # (el orden de impresoras de structs no sale de un HashMap).
    def test_mismo_hash_varias_corridas(self):
        prog = (
            "Punto = (x: Int, y: Int)\n"
            "Inner = (v: Int)\n"
            "Outer = (i: Inner)\n"
            "main(): none\n"
            "    print(Punto(x: 1, y: 2))\n"
            "    print(Outer(i: Inner(v: 5)))\n"
        )
        hashes = set()
        for i in range(5):
            _src, exe, _cert, rc, err = self.compile(
                {"main.tino": prog}, name=f"det_{i}")
            self.assertEqual(rc, 0, err)
            with open(exe, "rb") as fh:
                hashes.add(hashlib.sha256(fh.read()).hexdigest())
        self.assertEqual(len(hashes), 1, hashes)

class TestExternHonestRFC0009(RustBase):
    # RFC 0009 paso ffi-spec: 'extern' se parsea en ambos lados y se
    # rechaza con el mismo error estatico hasta que exista el ABI.
    EXTERN_CASES = {
        "basico": {"main.tino":
            "extern \"libfoo.so\"\n"
            "    suma(a: Int, b: Int): Int\n"
            "main(): none\n"
            "    print(suma(1, 2))\n"},
        "varias_firmas": {"main.tino":
            "extern \"libm.so\"\n"
            "    raiz(x: Real): Real\n"
            "    avisa(codigo: Int)\n"
            "main(): none\n"
            "    print(1)\n"},
        "en_funcion": {"main.tino":
            "main(): none\n"
            "    extern \"libfoo.so\"\n"
            "        suma(a: Int): Int\n"},
        "en_modulo": {
            "main.tino":
                "use \"lib.tino\"\n"
                "main(): none\n"
                "    print(doble(2))\n",
            "lib.tino":
                "extern \"libfoo.so\"\n"
                "    doble(n: Int): Int\n"
                "doble(n: Int): Int\n"
                "    return n * 2\n"},
        "sin_bloque": {"main.tino":
            "extern \"libfoo.so\"\n"
            "main(): none\n"
            "    print(1)\n"},
        "firma_mala": {"main.tino":
            "extern \"libfoo.so\"\n"
            "    suma(a: Int\n"
            "main(): none\n"
            "    print(1)\n"},
        "firma_no_id": {"main.tino":
            "extern \"libfoo.so\"\n"
            "    5\n"
            "main(): none\n"
            "    print(1)\n"},
        "firma_reservada": {"main.tino":
            "extern \"libfoo.so\"\n"
            "    Int(a: Int): Int\n"
            "main(): none\n"
            "    print(1)\n"},
    }

    def test_extern_honesto(self):
        for name, files in self.EXTERN_CASES.items():
            with self.subTest(program=name):
                src, _exe, _cert, rc, err = self.compile(files)
                self.assertEqual(rc, 2, err)
                self.assertEqual(
                    run([sys.executable, SPEC, src]), (2, "", err))

    def test_extern_como_identificador(self):
        # 'extern' no es reservada: sin literal de ruta es un nombre mas
        files = {"main.tino":
                 "main(): none\n"
                 "    extern: Int = 5\n"
                 "    print(extern)\n"}
        _src, _exe, _c, tuple_c, tuple_s = self.run_both(files)
        self.assertEqual(tuple_c, tuple_s)


class TestSpecCtorLookahead(RustBase):
    # T-0040: el lookahead de constructor del espec no exigia '(';
    # `id op id:` se mal-parseaba como constructor.
    def test_mapa_con_clave_comparada(self):
        files = {"main.tino":
                 "main(): none\n"
                 "    a: Int = 1\n"
                 "    b: Int = 2\n"
                 "    m = [a == b: 10, true: 20]\n"
                 "    print(m)\n"}
        _src, _exe, _c, tuple_c, tuple_s = self.run_both(files)
        self.assertEqual(tuple_c, tuple_s)

    def test_ctor_real_sigue(self):
        files = {"main.tino":
                 "Punto = (x: Int, y: Int)\n"
                 "main(): none\n"
                 "    print(Punto(x: 1, y: 2))\n"}
        _src, _exe, _c, tuple_c, tuple_s = self.run_both(files)
        self.assertEqual(tuple_c, tuple_s)

    def test_if_con_literal_dos_puntos(self):
        for rhs in ("none", "true"):
            with self.subTest(rhs=rhs):
                files = {"main.tino":
                         "main(): none\n"
                         "    x: Int = 1\n"
                         f"    if x == {rhs}:\n"
                         "        print(1)\n"}
                src, _exe, _cert, rc, err = self.compile(files)
                self.assertEqual(rc, 2, err)
                self.assertEqual(
                    run([sys.executable, SPEC, src]), (2, "", err))


if __name__ == "__main__":
    unittest.main()
