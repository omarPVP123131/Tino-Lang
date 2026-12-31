#!/usr/bin/env python3
"""Pruebas del certificado y el verificador (RFC 0006, paso spec).

La emisión debe producir certificados que el verificador independiente
acepta tal cual (misma deduplicación y canonización), y el verificador
debe rechazar cualquier manipulación del texto, de la fuente o de los
pesos.
"""
import os
import sys
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "..", "reference"))

import tino_spec  # noqa: E402
import tino_verifier  # noqa: E402

EJEMPLO = """f(x: Int): Int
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

MIENTRAS = """f(x: Int): Int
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


def emitting(src):
    prev = tino_spec._CERT_ON
    tino_spec._CERT_ON = True
    try:
        res, statics, _rt, code = tino_spec.run_source(src, "prog.tino")
        return res, code, tino_spec._CERT_TEXT
    finally:
        tino_spec._CERT_ON = prev


def verify(cert, src):
    return tino_verifier.verify(cert, src.encode("utf-8"))


def drop_entries(cert, pred):
    """Quita los bloques de entrada cuyo sitio cumple pred; recuenta."""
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
    # renumera las entradas conservadas
    k = 0
    lines = text.split("\n")
    for idx, ln in enumerate(lines):
        if ln.startswith("entry e"):
            lines[idx] = f"entry e{k}"
            k += 1
    return "\n".join(lines)


class TestEmision(unittest.TestCase):
    def test_ejemplo_emite_y_verifica(self):
        out, code, cert = emitting(EJEMPLO)
        self.assertEqual((code, out), (0, ["1"]))
        self.assertIsNotNone(cert)
        self.assertTrue(cert.startswith("TINO-CERT-1\n"))
        self.assertTrue(cert.endswith("end\n"))
        self.assertIn("entries 3\n", cert)
        self.assertIsNone(verify(cert, EJEMPLO))

    def test_finproof(self):
        out, code, cert = emitting(FINPROOF)
        self.assertEqual((code, out), (0, ["true"]))
        self.assertIn("site finproof", cert)
        self.assertIsNone(verify(cert, FINPROOF))
        stripped = drop_entries(
            cert, lambda b: b.startswith("site finproof"))
        self.assertIsNotNone(verify(stripped, FINPROOF))

    def test_bucle_y_retorno_implicito(self):
        _out, code, cert = emitting(MIENTRAS)
        self.assertEqual(code, 0)
        self.assertIsNone(verify(cert, MIENTRAS))

    def test_error_estatico_no_emite(self):
        src = """f(x: Int): Int
    requires x > 0
    ensures result > 100
    return x
main()
    print(1)
"""
        _out, code, cert = emitting(src)
        self.assertEqual(code, 2)
        self.assertIsNone(cert)

    def test_sin_cert_no_hay_texto(self):
        # con _CERT_ON apagado el texto queda a None (comportamiento
        # histórico del intérprete intacto)
        tino_spec._CERT_ON = False
        tino_spec._CERT_TEXT = None
        _res, _st, _rt, code = tino_spec.run_source(EJEMPLO, "p.tino")
        self.assertEqual(code, 0)
        self.assertIsNone(tino_spec._CERT_TEXT)


class TestRechazos(unittest.TestCase):
    def setUp(self):
        _out, _code, cert = emitting(EJEMPLO)
        self.cert = cert

    def test_peso_manipulado(self):
        bad = self.cert.replace("weights 1 1 0 0", "weights 1 0 0 0", 1)
        self.assertNotEqual(bad, self.cert)
        self.assertIsNotNone(verify(bad, EJEMPLO))

    def test_hipotesis_manipulada(self):
        bad = self.cert.replace("hyp clause:g -1*old:y <= -1",
                                "hyp clause:g -2*old:y <= -1", 1)
        self.assertNotEqual(bad, self.cert)
        self.assertIsNotNone(verify(bad, EJEMPLO))

    def test_fuente_manipulada(self):
        reason = verify(self.cert, EJEMPLO.replace("x > 0", "x > 1", 1))
        self.assertIsNotNone(reason)
        self.assertIn("source hash", reason)

    def test_entrada_borrada(self):
        stripped = drop_entries(
            self.cert,
            lambda b: b.startswith("site call f"))
        self.assertIsNotNone(verify(stripped, EJEMPLO))

    def test_malformado(self):
        self.assertEqual(verify(self.cert[:40], EJEMPLO),
                         "malformed certificate")
        self.assertEqual(verify(self.cert.replace("\nend\n", "\n"),
                                EJEMPLO), "malformed certificate")

    def test_path_manipulado(self):
        bad = self.cert.replace("path g\n", "path g if:3:T\n", 1)
        self.assertNotEqual(bad, self.cert)
        self.assertIsNotNone(verify(bad, EJEMPLO))


if __name__ == "__main__":
    unittest.main()
