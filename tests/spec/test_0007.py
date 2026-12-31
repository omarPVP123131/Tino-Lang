#!/usr/bin/env python3
"""Pruebas del interprete de referencia de concurrencia (RFC 0007):
tareas con spawn, canales con movimiento, Shared/Permit lineales,
analisis movido/vivo, scheduler FIFO determinista, deadlock y la
interaccion con contratos/certificado (sitio spawn)."""
import os
import sys
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "..", "reference"))

import tino_spec  # noqa: E402
import tino_verifier  # noqa: E402


def run(src):
    return tino_spec.run_source(src, "prog.tino")


def emitting(src):
    prev = tino_spec._CERT_ON
    tino_spec._CERT_ON = True
    try:
        res, _statics, _rt, code = tino_spec.run_source(src, "prog.tino")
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


class TestChannels(unittest.TestCase):
    def test_pingpong_rendezvous(self):
        res, _st, _rt, code = run("""
worker(c: Chan(Int)): none
    v: Int = recv(c)
    send(c, v + 1)

main(): none
    c: Chan(Int) = channel(0)
    spawn worker(c)
    send(c, 41)
    r: Int = recv(c)
    print(r)
""")
        self.assertEqual((code, res), (0, ["42"]))

    def test_producer_consumer_zero(self):
        # capacidad 0: cita directa; el orden lo fija el scheduler FIFO
        res, _st, _rt, code = run("""
prod(c: Chan(Int)): none
    send(c, 1)
    print(10)
    send(c, 2)
    print(20)

cons(c: Chan(Int)): none
    print(recv(c))
    print(recv(c))

main(): none
    c: Chan(Int) = channel(0)
    spawn prod(c)
    spawn cons(c)
""")
        self.assertEqual((code, res), (0, ["1", "10", "20", "2"]))

    def test_producer_consumer_with_capacity(self):
        res, _st, _rt, code = run("""
producer(c: Chan(Int)): none
    send(c, 1)
    send(c, 2)
    send(c, 3)

consumer(c: Chan(Int)): none
    print(recv(c))
    print(recv(c))
    print(recv(c))

main(): none
    c: Chan(Int) = channel(2)
    spawn producer(c)
    spawn consumer(c)
""")
        self.assertEqual((code, res), (0, ["1", "2", "3"]))

    def test_two_senders_fifo(self):
        res, _st, _rt, code = run("""
emisor(c: Chan(Int), v: Int): none
    send(c, v)

main(): none
    c: Chan(Int) = channel(0)
    spawn emisor(c, 1)
    spawn emisor(c, 2)
    print(recv(c))
    print(recv(c))
""")
        self.assertEqual((code, res), (0, ["1", "2"]))

    def test_channel_of_channels(self):
        res, _st, _rt, code = run("""
inner(c: Chan(Int)): none
    send(c, 33)

main(): none
    outer: Chan(Chan(Int)) = channel(1)
    c2: Chan(Int) = channel(1)
    spawn inner(c2)
    send(outer, c2)
    got: Chan(Int) = recv(outer)
    print(recv(got))
""")
        self.assertEqual((code, res), (0, ["33"]))

    def test_main_finishes_first(self):
        res, _st, _rt, code = run("""
slow(c: Chan(Int)): none
    v: Int = recv(c)
    print(v * 10)

main(): none
    c: Chan(Int) = channel(1)
    spawn slow(c)
    send(c, 5)
    print(0)
""")
        self.assertEqual((code, res), (0, ["0", "50"]))

    def test_deadlock_simple(self):
        res, _st, rt, code = run("""
main(): none
    c: Chan(Int) = channel(1)
    print(recv(c))
""")
        self.assertEqual(code, 1)
        self.assertEqual(rt, ["error: deadlock (line 4)"])
        self.assertEqual(res, [])

    def test_deadlock_sender(self):
        res, _st, rt, code = run("""
lector(): none
    print(0)

main(): none
    c: Chan(Int) = channel(1)
    spawn lector()
    send(c, 1)
    send(c, 2)
    print(9)
""")
        self.assertEqual(code, 1)
        self.assertEqual(res, ["0"])
        self.assertIn("deadlock (line 9)", rt[0])

    def test_capacity_negative(self):
        _res, _st, rt, code = run("""
main(): none
    c: Chan(Int) = channel(-1)
    print(1)
""")
        self.assertEqual(code, 1)
        self.assertEqual(rt, ["error: channel capacity (line 3)"])


class TestPermissions(unittest.TestCase):
    def test_permit_round_trip(self):
        res, _st, _rt, code = run("""
worker(p: Permit(Int), back: Chan(Permit(Int))): none
    set(p, get(p) + 1)
    send(back, p)

main(): none
    s: Shared(Int) = shared(10)
    back: Chan(Permit(Int)) = channel(1)
    spawn worker(permit(s), back)
    p: Permit(Int) = recv(back)
    print(get(p))
    s2: Shared(Int) = reclaim(p)
    print(get(s2))
""")
        self.assertEqual((code, res), (0, ["11", "11"]))

    def test_permit_loop_round_trip(self):
        res, _st, _rt, code = run("""
worker(p: Permit(Int), back: Chan(Permit(Int))): none
    set(p, get(p) + 10)
    send(back, p)

main(): none
    s: Shared(Int) = shared(0)
    back: Chan(Permit(Int)) = channel(1)
    p: Permit(Int) = permit(s)
    i: Int = 0
    while i < 3
        spawn worker(p, back)
        p = recv(back)
        i = i + 1
    s2: Shared(Int) = reclaim(p)
    print(get(s2))
""")
        self.assertEqual((code, res), (0, ["30"]))

    def test_get_set_with_handle(self):
        res, _st, _rt, code = run("""
main(): none
    s: Shared(Int) = shared(1)
    set(s, 41)
    print(get(s) + 1)
""")
        self.assertEqual((code, res), (0, ["42"]))

    def test_send_handle_by_channel(self):
        res, _st, _rt, code = run("""
main(): none
    c: Chan(Shared(Int)) = channel(1)
    s: Shared(Int) = shared(3)
    send(c, s)
    s2: Shared(Int) = recv(c)
    print(get(s2))
""")
        self.assertEqual((code, res), (0, ["3"]))

    def test_get_copy_independent(self):
        # get devuelve una copia: mutar el resultado no toca el bloque
        res, _st, _rt, code = run("""
main(): none
    s: Shared([Int]) = shared([1, 2])
    xs: [Int] = get(s)
    xs[0] = 99
    ys: [Int] = get(s)
    print(ys[0])
    print(ys[1])
""")
        self.assertEqual((code, res), (0, ["1", "2"]))


    def test_handle_after_permit_is_moved(self):
        _res, st, _rt, code = run("""
main(): none
    s: Shared(Int) = shared(1)
    p: Permit(Int) = permit(s)
    print(get(s))
""")
        self.assertEqual(code, 2)
        self.assertIn("use of moved value 's'", st[0])

    def test_assign_permit_moves(self):
        _res, st, _rt, code = run("""
main(): none
    s: Shared(Int) = shared(1)
    p: Permit(Int) = permit(s)
    q: Permit(Int) = p
    print(get(p))
""")
        self.assertEqual(code, 2)
        self.assertIn("use of moved value 'p'", st[0])

    def test_reclaim_consumes_the_permit(self):
        _res, st, _rt, code = run("""
main(): none
    s: Shared(Int) = shared(1)
    p: Permit(Int) = permit(s)
    s2: Shared(Int) = reclaim(p)
    print(get(p))
""")
        self.assertEqual(code, 2)
        self.assertIn("use of moved value 'p'", st[0])


class TestMovement(unittest.TestCase):
    def test_use_after_send(self):
        _res, st, _rt, code = run("""
main(): none
    c: Chan(Int) = channel(1)
    x: Int = 3
    send(c, x)
    print(x)
""")
        self.assertEqual(code, 2)
        self.assertIn("use of moved value 'x'", st[0])

    def test_use_after_move_in_initializer(self):
        _res, st, _rt, code = run("""
main(): none
    c: Chan(Int) = channel(1)
    x: Int = 3
    send(c, x)
    y: Int = x
    print(y)
""")
        self.assertEqual(code, 2)
        self.assertIn("use of moved value 'x'", st[0])

    def test_send_expression_not_moves(self):
        res, _st, _rt, code = run("""
main(): none
    c: Chan(Int) = channel(1)
    x: Int = 3
    send(c, x + 1)
    print(x)
    print(recv(c))
""")
        self.assertEqual((code, res), (0, ["3", "4"]))

    def test_move_in_a_branch(self):
        _res, st, _rt, code = run("""
main(): none
    c: Chan(Int) = channel(1)
    x: Int = 3
    b: Bool = true
    if b
        send(c, x)
    print(x)
""")
        self.assertEqual(code, 2)
        self.assertIn("use of moved value 'x'", st[0])

    def test_revive_in_both_branches(self):
        res, _st, _rt, code = run("""
main(): none
    c: Chan(Int) = channel(1)
    x: Int = 3
    b: Bool = true
    if b
        send(c, x)
        x = 9
    else
        x = 10
    print(x)
""")
        self.assertEqual((code, res), (0, ["9"]))

    def test_loop_fixed_point(self):
        _res, st, _rt, code = run("""
main(): none
    c: Chan(Int) = channel(3)
    x: Int = 1
    i: Int = 0
    while i < 2
        send(c, x)
        i = i + 1
""")
        self.assertEqual(code, 2)
        self.assertIn("use of moved value 'x'", st[0])

    def test_loop_revive_each_return(self):
        res, _st, _rt, code = run("""
main(): none
    c: Chan(Int) = channel(3)
    x: Int = 1
    i: Int = 0
    while i < 2
        send(c, x)
        x = recv(c)
        i = i + 1
    print(x)
""")
        self.assertEqual((code, res), (0, ["1"]))

    def test_capture_linear(self):
        _res, st, _rt, code = run("""
main(): none
    s: Shared(Int) = shared(1)
    f = (n: Int): none
        print(get(s) + n)
    f(2)
""")
        self.assertEqual(code, 2)
        self.assertIn("linear value 's' cannot be captured", st[0])

    def test_capture_moved(self):
        _res, st, _rt, code = run("""
main(): none
    c: Chan(Int) = channel(1)
    x: Int = 3
    send(c, x)
    f = (): none
        print(x)
    f()
""")
        self.assertEqual(code, 2)
        self.assertIn("use of moved value 'x'", st[0])

    def test_store_in_list(self):
        _res, st, _rt, code = run("""
main(): none
    s: Shared(Int) = shared(1)
    xs: [Shared(Int)] = [s]
    print(1)
""")
        self.assertEqual(code, 2)
        self.assertIn("linear value cannot be stored in a list", st[0])

    def test_linear_in_type_list_declared(self):
        # el rechazo no depende del literal: el tipo en si es invalido
        _res, st, _rt, code = run("""
f(xs: [Shared(Int)]): none
    print(1)

main(): none
    print(2)
""")
        self.assertEqual(code, 2)
        self.assertIn("linear value cannot be stored in a list", st[0])

    def test_store_in_map(self):
        _res, st, _rt, code = run("""
main(): none
    s: Shared(Int) = shared(1)
    m: [Int: Shared(Int)] = [1: s]
    print(1)
""")
        self.assertEqual(code, 2)
        self.assertIn("linear value cannot be stored in a map", st[0])

    def test_store_in_struct(self):
        _res, st, _rt, code = run("""
main(): none
    print(1)

Par = (s: Shared(Int), x: Int)
""")
        self.assertEqual(code, 2)
        self.assertIn("linear value cannot be stored in a struct", st[0])

    def test_change_with_type_linear(self):
        _res, st, _rt, code = run("""
bad(change p: Permit(Int)): none
    print(1)

main(): none
    print(2)
""")
        self.assertEqual(code, 2)
        self.assertIn("change parameter cannot have linear type", st[0])

    def test_change_linear_in_literal(self):
        _res, st, _rt, code = run("""
main(): none
    f = (change p: Shared(Int)): none
        set(p, 1)
    print(0)
""")
        self.assertEqual(code, 2)
        self.assertIn("change parameter cannot have linear type", st[0])

    def test_spawn_without_call(self):
        _res, st, _rt, code = run("""
worker(): none
    print(1)

main(): none
    spawn worker
""")
        self.assertEqual(code, 2)
        self.assertIn("spawn requires a call", st[0])

    def test_spawn_of_builtin(self):
        _res, st, _rt, code = run("""
main(): none
    spawn print(1)
""")
        self.assertEqual(code, 2)
        self.assertIn("spawn requires a call", st[0])

    def test_value_outside_of_the_channel(self):
        _res, st, _rt, code = run("""
main(): none
    c: Chan(Int) = channel(1)
    send(c, "hola")
""")
        self.assertEqual(code, 2)
        self.assertIn("cannot be a value of", st[0])

    def test_recv_on_not_channel(self):
        _res, st, _rt, code = run("""
main(): none
    n: Int = 1
    print(recv(n))
""")
        self.assertEqual(code, 2)
        self.assertIn("needs a channel", st[0])


class TestSpawn(unittest.TestCase):
    def test_spawn_literal_capture_by_copy(self):
        res, _st, _rt, code = run("""
main(): none
    base: Int = 5
    spawn (x: Int): none
        print(x + base)
    (41)
    print(0)
""")
        self.assertEqual((code, res), (0, ["0", "46"]))

    def test_spawn_from_a_task(self):
        res, _st, _rt, code = run("""
inner(c: Chan(Int)): none
    send(c, 7)

outer(c: Chan(Int)): none
    spawn inner(c)

main(): none
    c: Chan(Int) = channel(1)
    spawn outer(c)
    print(recv(c))
""")
        self.assertEqual((code, res), (0, ["7"]))

    def test_spawn_recursivo(self):
        res, _st, _rt, code = run("""
rec(n: Int, c: Chan(Int)): none
    if n == 0
        send(c, 0)
    else
        down: Chan(Int) = channel(1)
        spawn rec(n - 1, down)
        send(c, recv(down) + 1)

main(): none
    c: Chan(Int) = channel(1)
    spawn rec(50, c)
    print(recv(c))
""")
        self.assertEqual((code, res), (0, ["50"]))

    def test_error_in_task_aborts(self):
        res, _st, rt, code = run("""
worker(c: Chan(Int)): none
    print(1)
    print(1 / 0)

main(): none
    c: Chan(Int) = channel(1)
    spawn worker(c)
    print(0)
    print(recv(c))
""")
        self.assertEqual(code, 1)
        self.assertEqual(res, ["0", "1"])
        self.assertIn("division by zero", rt[0])


class TestLibraryShadowed(unittest.TestCase):
    def test_user_defines_send(self):
        # sin forma especial: no hay movimiento ni bloqueo
        res, _st, _rt, code = run("""
send(n: Int): Int
    return n + 100

main(): none
    x: Int = 1
    print(send(x))
    print(x)
""")
        self.assertEqual((code, res), (0, ["101", "1"]))

    def test_user_defines_spawn(self):
        res, _st, _rt, code = run("""
spawn(n: Int): Int
    return n * 3

main(): none
    print(spawn(4))
""")
        self.assertEqual((code, res), (0, ["12"]))


class TestContractsAndCertificate(unittest.TestCase):
    SPAWN_OK = """
worker(x: Int): Int
    requires x > 0
    print(x)
    return x

main(): none
    spawn worker(5)
    print(0)
"""

    def test_spawn_requires_proven(self):
        out, code, cert = emitting(self.SPAWN_OK)
        self.assertEqual((code, out), (0, ["0", "5"]))
        self.assertIn("site spawn worker", cert)
        self.assertIsNone(verify(cert, self.SPAWN_OK))

    def test_spawn_requires_not_proven(self):
        _res, st, _rt, code = run("""
worker(x: Int): Int
    requires x > 0
    print(x)
    return x

main(): none
    spawn worker(-1)
    print(0)
""")
        self.assertEqual(code, 2)
        self.assertIn("'requires' of 'worker'", st[0])

    def test_spawn_without_entry_not_verifies(self):
        _out, code, cert = emitting(self.SPAWN_OK)
        self.assertEqual(code, 0)
        stripped = drop_entries(
            cert, lambda b: b.startswith("site spawn"))
        reason = verify(stripped, self.SPAWN_OK)
        self.assertIsNotNone(reason)
        self.assertIn("is not covered", reason)

    def test_spawn_in_branch_certifies(self):
        src = """
worker(x: Int): Int
    requires x > 0
    print(x)
    return x

main(): none
    b: Bool = true
    if b
        spawn worker(3)
    print(0)
"""
        out, code, cert = emitting(src)
        self.assertEqual((code, out), (0, ["0", "3"]))
        self.assertIn("site spawn worker", cert)
        self.assertIsNone(verify(cert, src))

    def test_ensures_of_the_task_itself_proof_inside(self):
        # el resultado se descarta, pero el cuerpo sigue obligado
        _res, st, _rt, code = run("""
worker(): Int
    ensures result > 100
    return 1

main(): none
    spawn worker()
    print(0)
""")
        self.assertEqual(code, 2)
        self.assertIn("'ensures' of 'worker'", st[0])

    def test_get_opaque_with_bounds_of_the_type(self):
        src = """
leer(s: Shared(0..10)): Int
    ensures result >= 0 and result <= 10
    return get(s)

main(): none
    s: Shared(Int) = shared(4)
    print(get(s))
"""
        out, code, cert = emitting(src)
        self.assertEqual((code, out), (0, ["4"]))
        self.assertIsNone(verify(cert, src))


if __name__ == "__main__":
    unittest.main()
