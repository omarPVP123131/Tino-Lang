#!/usr/bin/env python3
"""Prueba de mutación del demostrador (criterio 7 del RFC 0002).

Copia el intérprete con una mutación semántica (o un mensaje de oro roto)
y exige que la suite pruebas/spec/test_spec.py la mate. Antes corre un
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
SPEC = os.path.join(REPO, "spec", "tino_spec.py")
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
]


def construir(src_text, raiz):
    os.makedirs(os.path.join(raiz, "spec"))
    os.makedirs(os.path.join(raiz, "pruebas", "spec"))
    with open(os.path.join(raiz, "spec", "tino_spec.py"), "w") as fh:
        fh.write(src_text)
    shutil.copy(SUITE, os.path.join(raiz, "pruebas", "spec", "test_spec.py"))
    t3 = os.path.join(HERE, "test_0003.py")
    if os.path.exists(t3):
        shutil.copy(t3, os.path.join(raiz, "pruebas", "spec", "test_0003.py"))
    t4 = os.path.join(HERE, "test_0004.py")
    if os.path.exists(t4):
        shutil.copy(t4, os.path.join(raiz, "pruebas", "spec", "test_0004.py"))
    return os.path.join(raiz, "pruebas", "spec", "test_spec.py")


def correr_suite(src_text, raiz):
    construir(src_text, raiz)
    spec_dir = os.path.join(raiz, "pruebas", "spec")
    p = subprocess.run(
        [sys.executable, "-m", "unittest", "test_spec", "test_0003", "test_0004"],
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
