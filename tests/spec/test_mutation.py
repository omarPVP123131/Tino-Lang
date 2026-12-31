#!/usr/bin/env python3
"""Prueba de mutación del demostrador (criterio 7 del RFC 0002).

Copia el intérprete con una mutación semántica (o un mensaje de oro roto)
y exige que la suite tests/spec/test_spec.py la mate. Antes corre un
control SIN mutación sobre el mismo andamioje: si el control no pasa, la
plataforma no sirve y ningún resultado vale. Identificadores en ingles,
comentarios en espanol (P8).
"""
import os
import shutil
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.join(HERE, "..", "..")
SPEC = os.path.join(REPO, "reference", "tino_spec.py")
SUITE = os.path.join(HERE, "test_spec.py")

# (nombre, [(texto_viejo, texto_nuevo), ...]) — cada ancla debe ser unica
MUTACIONES = [
    # ---- RFC 0003: reglas nuevas del interprete ----
    ("pila_sin_limite", [
        ("if DEPTH > 1000:", "if False:"),
    ]),
    ("change_sin_escritura", [
        ('caller_env[an["name"]] = scope[pr["name"]]', "pass  # mut"),
    ]),
    ("captura_compartida", [
        ("caps = {name: cpy(env[name]) for name in names if name in env}",
         "caps = {name: env[name] for name in names if name in env}"),
        ("if n not in v.caps and n in env:", "if False:"),
    ]),
    ("guarda_desactivada", [
        ('if "guard" in e and not fit_in(v, e["guard"], aliases):', "if False:"),
    ]),
    ("desborde_desactivado", [
        ("if not (rsize[2] <= r <= rsize[3]):", "if False:"),
    ]),
    ("asignacion_sin_copia", [
        # RFC 0004, seccion 3: la asignacion guarda una copia; si se
        # comparte, ys = xs aliasa y las pruebas de independencia fallan
        ("cont[key] = cpy(v)", "cont[key] = v"),
    ]),
    ("change_sin_copia", [
        # RFC 0004, seccion 6: firma 'change' sin 'change' en la llamada
        # trabaja sobre una copia; si se comparte, la escritura sale
        ("scope[pr[\"name\"]] = cpy(av)", "scope[pr[\"name\"]] = av"),
    ]),
    ("tamano_siempre_64", [
        ("return best or SIZES[6]", "return SIZES[6]"),
    ]),
    ("union_es_interseccion", [
        ('return t_range(min(a["lo"], b["lo"]), max(a["hi"], b["hi"]),',
         'return t_range(max(a["lo"], b["lo"]), min(a["hi"], b["hi"]),'),
    ]),
    ("rango_sin_limite_superior", [
        ('return t["lo"] <= v <= t["hi"]', 'return t["lo"] <= v < t["hi"]'),
    ]),
    ("mensaje_desborde_roto", [
        ('f"overflow: {fmt(av)} {op} {fmt(bv)} does not fit {rsize[1]} "',
         'f"value too big: {fmt(av)} "'),
    ]),
    ("mensaje_indice_roto", [
        ('f"index {idx} out of range for list of length {n} "',
         'f"index {idx} bad for list of length {n} "'),
    ]),
    ("un_solo_error_estatico", [
        ("it['ty'] = check_expr(it, aliases, {}, statics)".replace("'", '"')
         + "\n                exprs.append(it)\n"
         + "            except StaticError as e:\n"
         + "                statics.append(e)",
         "it['ty'] = check_expr(it, aliases, {}, statics)".replace("'", '"')
         + "\n                exprs.append(it)\n"
         + "            except StaticError as e:\n"
         + "                statics.append(e)\n"
         + "                break"),
    ]),
    ("demostrador_dice_si_ante_disjuntos", [
        ('if disjoint(a, b, aliases, _seen) == "yes":\n        return "no"',
         'if disjoint(a, b, aliases, _seen) == "yes":\n        return "yes"'),
    ]),
    ("mensaje_ascii_roto", [
        ("""f"identifiers must be ASCII, found '{word}'", line, start_col,""",
         """f"bad identifier '{word}'", line, start_col,"""),
    ]),
    # ---- RFC 0005: contratos demostrables ----
    ("prueba_de_llamada_omitida", [
        ('    if contracted_fd is not None and CHECK.get("cs") is not None:',
         "    if False:  # mut"),
    ]),
    ("prueba_de_retorno_omitido", [
        ('        if _fn and _fn.get("ensures") and CHECK.get("cs") is not None:',
         "        if False:  # mut"),
    ]),
    ("fm_siempre_factible", [
        ("    return _cp_fm(urows, vars_set)", "    return True  # mut"),
    ]),
    ("fm_nunca_factible", [
        ("    return _cp_fm(urows, vars_set)", "    return False  # mut"),
    ]),
    ("fm_sin_cotas_de_atomos", [
        ("""        if iv[1] is not None:
            rows.append(({at: 1}, iv[1]))
        if iv[0] is not None:
            rows.append(({at: -1}, -iv[0]))""",
         """        if False:  # mut
            rows.append(({at: 1}, iv[1]))
        if False:  # mut
            rows.append(({at: -1}, -iv[0]))"""),
    ]),
    ("change_sin_reset", [
        ('            cp_reset_var(CHECK["cs"], _nm)', "            pass  # mut"),
    ]),
    ("old_es_el_final", [
        ('        old_f[nm] = {"c": {at: 1}, "k": 0, "e": (0, 0)}',
         '        old_f[nm] = dict(cs["forms"]).get(nm, {"c": {at: 1}, "k": 0, "e": (0, 0)})  # mut'),
    ]),
    ("fragmento_permite_division", [
        ('            if op in ("/", "%"):', "            if False:  # mut"),
    ]),
    ("funcion_contrato_como_valor", [
        ('            if _fd.get("requires") or _fd.get("ensures"):',
         "            if False:  # mut"),
    ]),
    ("clausula_fuera_de_sitio", [
        ('            if w in ("requires", "ensures"):',
         "            if False:  # mut"),
    ]),
    ("ensures_implicito_omitido", [
        ('        if fd.get("ensures") and not returns_always(fd["body"]):',
         "        if False:  # mut"),
    ]),
    ("requires_no_refina_bool", [
        ("""    for cl in fd.get("requires", []):
        cp_refine_fin_from(cs, cl, True, aliases)""",
         "    pass  # mut"),
    ]),
    ("result_en_requires_permitido", [
        ("""                if kind == "requires":
                    frag_err(node, "'result' is only allowed in 'ensures'")""",
         """                if False:  # mut
                    frag_err(node, "'result' is only allowed in 'ensures'")"""),
    ]),
    ("mensaje_requires_roto", [
        ("cannot prove 'requires' of '{fname}' at this call",
         "cannot prove 'requires' of '{fname}' when calling"),
    ]),
    # ---- RFC 0007: movimiento, permisos y scheduler ----
    ("uso_tras_movimiento_permitido", [
        ("    if nm in env and nm in moved:", "    if False:  # mut"),
    ]),
    ("permit_no_mueve_origen", [
        ('            elif bname in ("permit", "reclaim") and i == 0:',
         "            elif False:  # mut"),
    ]),
    ("send_no_mueve_valor", [
        ('            if bname == "send" and i == 1:', "            if False:  # mut"),
    ]),
    ("lineal_guardado_en_lista", [
        ('        if _type_is_linear(t["elem"], aliases):\n            raise StaticError(',
         "        if False:  # mut\n            raise StaticError("),
    ]),
    ("captura_lineal_permitida", [
        ("        if _type_is_linear(env[nm], aliases):",
         "        if False:  # mut"),
    ]),
    ("scheduler_lifo", [
        ("            t = sched.ready.popleft()",
         "            t = sched.ready.pop()  # mut"),
    ]),
    ("recv_cero_sin_rendezvous", [
        ("    if ch.cap == 0 and ch.send_waiters:", "    if False:  # mut"),
    ]),
    # Sin mutante de la copia de get: es un mutante equivalente. Todo
    # destino mutable copia al guardar (variable, change, captura) y
    # todo destino que aliasa (parametro normal) es inmutable, asi que
    # suprimir el cpy de get no cambia ninguna salida observable.
    ("mensaje_movido_roto", [
        ("f\"use of moved value '{name}'\"",
         "f\"moved value '{name}' was used\""),
    ]),
    # ---- RFC 0008: modulos y biblioteca ----
    ("push_aliasa_la_lista", [
        ("        return xs + [vals[1]]",
         "        xs.append(vals[1])\n        return xs  # mut"),
    ]),
    ("text_con_reemplazo", [
        ('            return vals[0].decode("utf-8")',
         '            return vals[0].decode("utf-8", "replace")  # mut'),
    ]),
    ("save_sin_truncar", [
        ('            with open(vals[0], "wb") as fh:',
         '            with open(vals[0], "ab") as fh:  # mut'),
    ]),
    ("modulos_sin_deduplicar", [
        ("            if k2 not in index:",
         "            if True:  # mut"),
    ]),
    ("modulo_con_sentencias_aceptado", [
        ('                if it["k"] not in ("fundef", "decl") or (',
         "                if False or (  # mut"),
    ]),
    ("certificado_siempre_v1", [
        ("    if _CERT_MODULES:",
         "    if False:  # mut"),
    ]),
    ("hash_de_modulo_vacio", [
        ('                    hashlib.sha256(t.encode("utf-8")).hexdigest()',
         '                    hashlib.sha256(b"").hexdigest()  # mut'),
    ]),

]


def construir(src_text, raiz):
    os.makedirs(os.path.join(raiz, "reference"))
    os.makedirs(os.path.join(raiz, "tests", "spec"))
    with open(os.path.join(raiz, "reference", "tino_spec.py"), "w") as fh:
        fh.write(src_text)
    # test_0007.py importa el verificador del espec (que importa el espec)
    shutil.copy(os.path.join(REPO, "reference", "tino_verifier.py"),
                os.path.join(raiz, "reference", "tino_verifier.py"))
    shutil.copy(SUITE, os.path.join(raiz, "pruebas", "spec", "test_spec.py"))
    t3 = os.path.join(HERE, "test_0003.py")
    if os.path.exists(t3):
        shutil.copy(t3, os.path.join(raiz, "pruebas", "spec", "test_0003.py"))
    t4 = os.path.join(HERE, "test_0004.py")
    if os.path.exists(t4):
        shutil.copy(t4, os.path.join(raiz, "pruebas", "spec", "test_0004.py"))
    t5 = os.path.join(HERE, "test_0005.py")
    if os.path.exists(t5):
        shutil.copy(t5, os.path.join(raiz, "pruebas", "spec", "test_0005.py"))
    t7 = os.path.join(HERE, "test_0007.py")
    if os.path.exists(t7):
        shutil.copy(t7, os.path.join(raiz, "pruebas", "spec", "test_0007.py"))
    t8 = os.path.join(HERE, "test_0008.py")
    if os.path.exists(t8):
        shutil.copy(t8, os.path.join(raiz, "pruebas", "spec", "test_0008.py"))
    return os.path.join(raiz, "pruebas", "spec", "test_spec.py")


def correr_suite(src_text, raiz):
    construir(src_text, raiz)
    spec_dir = os.path.join(raiz, "tests", "spec")
    p = subprocess.run(
        [sys.executable, "-m", "unittest", "test_spec", "test_0003", "test_0004",
         "test_0005", "test_0007", "test_0008"],
        cwd=spec_dir, capture_output=True, text=True, timeout=300)
    return p.returncode, p.stderr


def main():
    base = open(SPEC).read()
    raiz = tempfile.mkdtemp(prefix="tino_mut_")
    try:
        rc, err = correr_suite(base, os.path.join(raiz, "control"))
        if rc != 0:
            print("CONTROL FALLO — el andamiaje no sirve:")
            print(err[-2000:])
            return 1
        print("control (sin mutacion): PASA — la suite base esta verde "
              "en el arbol de prueba")
        muertos, vivos, rotos = [], [], []
        for nombre, edits in MUTACIONES:
            src = base
            for old, new in edits:
                n = src.count(old)
                if n != 1:
                    rotos.append(f"{nombre} (ancla x{n})")
                    src = None
                    break
                src = src.replace(old, new)
            if src is None:
                continue
            rc, err = correr_suite(src, os.path.join(raiz, nombre))
            if rc != 0:
                muertos.append(nombre)
                print(f"  {nombre}: MUERTO")
            else:
                vivos.append(nombre)
                print(f"  {nombre}: VIVO — la suite NO lo detecto")
        print(f"\nmutantes: {len(MUTACIONES)} | muertos: {len(muertos)} | "
              f"vivos: {len(vivos)} | anclas rotas: {len(rotos)}")
        if rotos:
            print("anclas rotas:", ", ".join(rotos))
        if vivos:
            print("vivos:", ", ".join(vivos))
        if vivos or rotos:
            return 1
        print("todos muertos: la suite tiene dientes (criterio 7 del RFC 0002)")
        return 0
    finally:
        shutil.rmtree(raiz, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
