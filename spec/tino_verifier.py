#!/usr/bin/env python3
"""Verificador independiente de certificados (RFC 0006).

Escribe contra las reglas, no contra el compilador: trae su propio
parser (del espec), la traducción del fragmento y la reproducción del
estado de flujo por el camino registrado en cada obligación. No
demuestra (nada de Fourier-Motzkin), no tipa el programa completo y
no lo ejecuta: fundamenta cada hipótesis en la fuente y comprueba
los objetos de Farkas solo con aritmética exacta acotada.
"""
import hashlib
import sys
from fractions import Fraction

import tino_spec as ts

_I128 = (1 << 127) - 1


class _Bad(Exception):
    pass


class _BadPath(Exception):
    pass


class _Found(Exception):
    def __init__(self, cs, env, node=None):
        self.cs = cs
        self.env = env
        self.node = node


# ---------------- parseo del certificado ----------------

def _parse_row(s):
    lhs, sep, rhs = s.partition(" <= ")
    if not sep:
        raise _Bad()
    try:
        r = int(rhs)
    except ValueError:
        raise _Bad()
    coeffs = {}
    if lhs.strip() != "0":
        for term in lhs.split(" "):
            cs_, star, at = term.partition("*")
            if not star or not at:
                raise _Bad()
            try:
                c = int(cs_)
            except ValueError:
                raise _Bad()
            if c == 0 or at in coeffs:
                raise _Bad()
            coeffs[at] = c
    return (coeffs, r)


def _rowkey(row):
    c, r = row
    return (tuple(sorted(c.items())), r)


def _parse_cert(text):
    if not text.endswith("\n"):
        raise _Bad()
    lines = text.split("\n")[:-1]
    if len(lines) < 5 or lines[0] not in ("TINO-CERT-1", "TINO-CERT-2") \
            or lines[-1] != "end":
        raise _Bad()
    if any(l == "" for l in lines):
        raise _Bad()

    def hexline(i, tag):
        p = tag + " "
        if not lines[i].startswith(p):
            raise _Bad()
        v = lines[i][len(p):]
        if v == "none" and tag == "target-sha256":
            return None
        if len(v) != 64 or any(ch not in "0123456789abcdef" for ch in v):
            raise _Bad()
        return v

    src_hash = hexline(1, "source-sha256")
    tgt_hash = hexline(2, "target-sha256")
    module_hashes = None
    i = 3
    if lines[0] == "TINO-CERT-2":
        if not lines[i].startswith("modules "):
            raise _Bad()
        try:
            m = int(lines[i][8:])
        except ValueError:
            raise _Bad()
        if m < 0:
            raise _Bad()
        module_hashes = []
        i += 1
        for k in range(1, m + 1):
            parts = lines[i].split(" ")
            if len(parts) != 3 or parts[0] != "module" \
                    or parts[1] != str(k):
                raise _Bad()
            h = parts[2]
            if len(h) != 64 or any(ch not in "0123456789abcdef"
                                   for ch in h):
                raise _Bad()
            module_hashes.append(h)
            i += 1
    p = "entries "
    if not lines[i].startswith(p):
        raise _Bad()
    try:
        n = int(lines[i][len(p):])
    except ValueError:
        raise _Bad()
    if n < 0:
        raise _Bad()
    entries = []
    i += 1
    for k in range(n):
        if i + 3 >= len(lines) or lines[i] != f"entry e{k}":
            raise _Bad()
        parts = lines[i + 1].split(" ")
        if len(parts) != 4 or parts[0] != "site" \
                or parts[1] not in ("call", "return", "finproof", "spawn"):
            raise _Bad()
        lc = parts[3].split(":")
        if len(lc) != 2:
            raise _Bad()
        try:
            ln, col = int(lc[0]), int(lc[1])
        except ValueError:
            raise _Bad()
        ptoks = lines[i + 2].split(" ")
        if len(ptoks) < 2 or ptoks[0] != "path":
            raise _Bad()
        ctx, decs = ptoks[1], ptoks[2:]
        for d in decs:
            _v_dec_kind(d)  # valida formato
        if not lines[i + 3].startswith("goal "):
            raise _Bad()
        goal = _parse_row(lines[i + 3][5:])
        i += 4
        hyps = []
        while i < len(lines) and lines[i].startswith("hyp "):
            rest = lines[i][4:]
            origin, sp, row_s = rest.partition(" ")
            if not sp:
                raise _Bad()
            _v_origin(origin)
            hyps.append((origin, _parse_row(row_s)))
            i += 1
        if i >= len(lines) or not lines[i].startswith("weights "):
            raise _Bad()
        try:
            weights = [int(x) for x in lines[i][8:].split(" ")]
        except ValueError:
            raise _Bad()
        if not weights:
            raise _Bad()
        i += 1
        entries.append({
            "id": k, "kind": parts[1], "name": parts[2], "line": ln,
            "col": col, "ctx": ctx, "path": decs, "goal": goal,
            "hyps": hyps, "weights": weights,
            "key": (parts[1], parts[2], ln, col),
        })
    if i != len(lines) - 1:
        raise _Bad()
    return src_hash, tgt_hash, entries, module_hashes


def _v_dec_kind(d):
    parts = d.split(":")
    if parts[0] == "if" and len(parts) == 3 and parts[2] in ("T", "F"):
        int(parts[1])
        return
    if parts[0] in ("while", "loop") and len(parts) == 3 and parts[2] == "in":
        int(parts[1])
        return
    if parts[0] == "cases" and len(parts) == 3:
        int(parts[1])
        int(parts[2])
        return
    if parts[0] == "fnlit" and len(parts) == 2:
        int(parts[1])
        return
    raise _Bad()


def _v_origin(o):
    if o.startswith("clause:") and len(o) > 7:
        return
    if o.startswith("branch:"):
        p = o.split(":")
        if len(p) == 3 and p[2] in ("T", "F"):
            int(p[1])
            return
        raise _Bad()
    for pre in ("interval:", "fin:", "eps:"):
        if o.startswith(pre) and len(o) > len(pre):
            return
    raise _Bad()


# ---------------- tipos ligeros (solo para el replay) ----------------

class _V:
    def __init__(self, aliases, funcs):
        self.aliases = aliases
        self.funcs = funcs  # nombre -> fd
        self.bounds = {}    # id(fd) -> intervalo de resultado
        self.aux = {}       # (linea, col) -> entradas finproof


def _typeof(node, env, V):
    if not isinstance(node, dict):
        return ts.t_any()
    k = node.get("k")
    if k == "lit":
        v = node["v"]
        if isinstance(v, bool):
            return ts.t_base("Bool")
        if isinstance(v, int):
            return ts.t_range(v, v)
        if isinstance(v, float):
            return ts.t_base("Real")
        if isinstance(v, str):
            return ts.t_base("Text")
        if isinstance(v, bytes):
            return ts.t_base("Bytes")
        return ts.t_none()
    if k == "var":
        return env.get(node["name"], ts.t_any())
    if k == "old":
        return env.get(node["name"], ts.t_any())
    if k == "neg":
        ta = ts.resolve(_typeof(node["a"], env, V), V.aliases)
        if ta.get("k") == "range" and ta.get("lo") is not None \
                and ta.get("hi") is not None:
            return ts.t_range(-ta["hi"], -ta["lo"], ta.get("closed", True))
        return ts.t_base("Int") if ts.is_intish(ta, V.aliases) else ts.t_any()
    if k == "field":
        if node.get("name") == "len":
            iv = ts.cp_interval_type(ts.t_base("Int"), V.aliases)
            return ts.t_range(iv[0], iv[1])
        to = ts.resolve(_typeof(node["a"], env, V), V.aliases)
        if to.get("k") == "struct":
            for f, ft in to["fields"]:
                if f == node["name"]:
                    return ft
        return ts.t_any()
    if k == "index":
        to = ts.resolve(_typeof(node["a"], env, V), V.aliases)
        if to.get("k") == "list":
            return to["elem"]
        if to.get("k") == "map":
            return to["val"]
        return ts.t_any()
    if k == "call":
        f = node.get("f") or {}
        if f.get("k") == "var":
            nm = f["name"]
            if nm not in V.funcs and nm not in env \
                    and nm in ts.LIB_BUILTINS:
                cargs = node.get("args", [])
                if nm == "channel":
                    return {"k": "chan", "elem": ts.t_any()}
                if nm in ("send", "set"):
                    return ts.t_none()
                if nm == "recv" and cargs:
                    r = ts.resolve(_typeof(cargs[0], env, V), V.aliases)
                    return r["elem"] if r.get("k") == "chan" else ts.t_any()
                if nm == "shared" and cargs:
                    return {"k": "shared",
                            "elem": _typeof(cargs[0], env, V)}
                if nm == "permit" and cargs:
                    r = ts.resolve(_typeof(cargs[0], env, V), V.aliases)
                    if r.get("k") == "shared":
                        return {"k": "permit", "elem": r["elem"]}
                    return ts.t_any()
                if nm == "reclaim" and cargs:
                    r = ts.resolve(_typeof(cargs[0], env, V), V.aliases)
                    if r.get("k") == "permit":
                        return {"k": "shared", "elem": r["elem"]}
                    return ts.t_any()
                if nm == "get" and cargs:
                    r = ts.resolve(_typeof(cargs[0], env, V), V.aliases)
                    if r.get("k") in ("shared", "permit"):
                        return r["elem"]
                    return ts.t_any()
                if nm == "push" and cargs:
                    r = ts.resolve(_typeof(cargs[0], env, V), V.aliases)
                    elem = r["elem"] if r.get("k") == "list" \
                        else ts.t_any()
                    if len(cargs) > 1:
                        t1 = _typeof(cargs[1], env, V)
                        if ts.subset3(t1, elem, V.aliases) != "yes":
                            elem = ts.union_node(elem, t1)
                    return {"k": "list", "elem": elem}
                if nm == "read":
                    return {"k": "base", "name": "Bytes"}
                if nm == "save":
                    return ts.t_none()
                if nm == "text":
                    return {"k": "base", "name": "Text"}
                return ts.t_any()
            fd = V.funcs.get(f["name"])
            if fd is not None:
                return fd["ret"] if fd.get("ret") is not None else ts.t_none()
        return ts.t_none() if f.get("name") == "print" else ts.t_any()
    if k == "fnlit":
        return ts.func_type_of({"params": node["params"],
                                "ret": node.get("ret")})
    if k == "if":
        tt = _typeof_block(node["then"], env, V)
        te = _typeof_block(node["else_"], env, V) if node.get("else_") \
            else ts.t_none()
        return ts.union_node(tt, te)
    if k == "list":
        if not node["elems"]:
            return {"k": "list", "elem": ts.t_any()}
        u = None
        for e in node["elems"]:
            t = _typeof(e, env, V)
            u = t if u is None else ts.union_node(u, t)
        return {"k": "list", "elem": u}
    if k == "bin":
        op = node["op"]
        if op in ("and", "or", "==", "<>", "<", "<=", ">", ">="):
            return ts.t_base("Bool")
        ta = _typeof(node["a"], env, V)
        tb = _typeof(node["b"], env, V)
        ra = ts.resolve(ta, V.aliases)
        rb = ts.resolve(tb, V.aliases)
        if op == "+" and ra.get("k") == "base" and ra.get("name") == "Text" \
                and rb.get("k") == "base" and rb.get("name") == "Text":
            return ts.t_base("Text")
        if ts.is_intish(ta, V.aliases) and ts.is_intish(tb, V.aliases):
            ia = ts.interval(ta, V.aliases)
            ib = ts.interval(tb, V.aliases)
            if ia and ib:
                res = ts._int_op_bounds(op, ia, ib)
                if res is not None:
                    return ts.t_range(res[0], res[1])
            sa = ts.choose_size(ta, V.aliases)
            sb = ts.choose_size(tb, V.aliases)
            bits = max(sa[0], sb[0])
            if sa[4] and sb[4]:
                return ts.t_range(0, (1 << bits) - 1)
            return ts.t_range(-(1 << (bits - 1)), (1 << (bits - 1)) - 1)
        return ts.t_any()
    if k == "un":
        return ts.t_base("Bool")
    return ts.t_any()


def _typeof_block(stmts, env, V):
    env2 = dict(env)
    last = ts.t_none()
    for st in stmts or []:
        if isinstance(st, dict) and st.get("k") in ("vardecl", "assign") \
                and st.get("name"):
            env2[st["name"]] = _typeof(st["init"], env2, V)
        elif isinstance(st, dict) and st.get("k") == "exprstmt":
            last = _typeof(st["e"], env2, V)
        elif isinstance(st, dict) and st.get("k") == "return":
            last = _typeof(st["e"], env2, V) if st.get("e") else ts.t_none()
    return last


# ---------------- estado de flujo (espejo del productor) ----------------

def _v_new_cs():
    return {"atoms": {}, "counter": 0, "forms": {}, "viv": {},
            "decl_iv": {}, "fin": {}, "decl_fin": {}, "cons": [],
            "len_entry": {}, "entry_atoms": {}, "atom_param": {},
            "entry_fin": {}, "len_atoms": {}, "lens": {},
            "opaque_of": {}, "opaque_ver": {}}


def _v_copy_cs(cs):
    if cs is None:
        return None
    return {"atoms": dict(cs["atoms"]), "counter": cs["counter"],
            "forms": {k: {"c": dict(f["c"]), "k": f["k"], "e": f["e"]}
                      for k, f in cs["forms"].items()},
            "viv": dict(cs["viv"]), "decl_iv": dict(cs["decl_iv"]),
            "fin": dict(cs["fin"]), "decl_fin": dict(cs["decl_fin"]),
            "cons": list(cs["cons"]), "len_entry": dict(cs["len_entry"]),
            "entry_atoms": dict(cs["entry_atoms"]),
            "atom_param": dict(cs["atom_param"]),
            "entry_fin": dict(cs["entry_fin"]),
            "len_atoms": dict(cs["len_atoms"]),
            "lens": dict(cs["lens"]),
            "opaque_of": dict(cs["opaque_of"]),
            "opaque_ver": dict(cs["opaque_ver"])}


def _v_opaque(cs, iv, varname=None):
    if cs is None:
        return {"c": {}, "k": 0, "e": (None, None)}
    at = f"o{cs['counter']}"
    cs["counter"] += 1
    cs["atoms"][at] = iv
    if varname is not None:
        ver = cs["opaque_ver"].get(varname, 0)
        cs["opaque_ver"][varname] = ver + 1
        cs["opaque_of"][at] = (varname, ver)
    return {"c": {at: 1}, "k": 0, "e": (0, 0)}


def _v_len_interval(node, cs, aliases):
    if not isinstance(node, dict):
        return (0, None)
    k = node.get("k")
    if k == "list":
        n = len(node["elems"])
        return (n, n)
    if k == "map":
        n = len(node["pairs"])
        return (n, n)
    if k == "lit" and isinstance(node["v"], str):
        n = len(node["v"])
        return (n, n)
    if k == "var" and cs is not None and node["name"] in cs["lens"]:
        return cs["lens"][node["name"]]
    if k == "var" and cs is not None and node["name"] in cs["len_entry"]:
        return cs["len_entry"][node["name"]]
    if k == "old" and cs is not None and node["name"] in cs["len_entry"]:
        return cs["len_entry"][node["name"]]
    return (0, None)


def _v_result_bounds(fd, V):
    key = id(fd)
    if key not in V.bounds:
        try:
            V.bounds[key] = ts.cp_solve_result_bounds(fd, V.aliases)
        except Exception:
            V.bounds[key] = ts.cp_interval_type(
                fd["ret"] if fd.get("ret") is not None else ts.t_none(),
                V.aliases)
    return V.bounds[key]


def _v_interval_eval(node, cs, aliases, env, V):
    if not isinstance(node, dict):
        return (None, None)
    k = node.get("k")
    if k == "lit":
        v = node["v"]
        if isinstance(v, int) and not isinstance(v, bool):
            return (ts._cp_satbound(v), ts._cp_satbound(v))
        return (None, None)
    if k == "var":
        if cs is not None and node["name"] in cs["viv"]:
            return cs["viv"][node["name"]]
        return ts.cp_interval_type(_typeof(node, env, V), aliases)
    if k == "neg":
        return ts.cp_iv_neg(_v_interval_eval(node["a"], cs, aliases, env, V))
    if k == "field" and node.get("name") == "len":
        return _v_len_interval(node["a"], cs, aliases)
    if k == "bin":
        op = node["op"]
        ia = _v_interval_eval(node["a"], cs, aliases, env, V)
        ib = _v_interval_eval(node["b"], cs, aliases, env, V)
        if op == "+":
            return ts.cp_iv_add(ia, ib)
        if op == "-":
            return ts.cp_iv_sub(ia, ib)
        if op == "*":
            return ts.cp_iv_mul(ia, ib)
        if op in ("/", "%"):
            return ts.cp_iv_divmod(op, ia, ib)
        return ts.cp_interval_type(_typeof(node, env, V), aliases)
    if k == "call":
        iv = ts.cp_interval_type(_typeof(node, env, V), aliases)
        f = node.get("f") or {}
        if f.get("k") == "var" and f["name"] in V.funcs:
            iv = ts.cp_iv_inter(iv, _v_result_bounds(V.funcs[f["name"]], V))
        return iv
    return ts.cp_interval_type(_typeof(node, env, V), aliases)


def _v_int_form(node, cs, aliases, env, V):
    try:
        return _v_int_form_r(node, cs, aliases, env, V)
    except ts._CpSat:
        return _v_opaque(cs, _v_interval_eval(node, cs, aliases, env, V))


def _v_int_form_r(node, cs, aliases, env, V):
    k = node.get("k")
    if k == "lit":
        v = node["v"]
        if isinstance(v, int) and not isinstance(v, bool):
            return ts.cp_fconst(v)
        return _v_opaque(cs, _v_interval_eval(node, cs, aliases, env, V))
    if k == "var":
        if cs is not None and node["name"] in cs["forms"]:
            return ts.cp_fcopy(cs["forms"][node["name"]])
        if cs is not None and node["name"] in cs["viv"]:
            iv = cs["viv"][node["name"]]
        else:
            iv = ts.cp_interval_type(_typeof(node, env, V), aliases)
        return _v_opaque(cs, iv, node["name"])
    if k == "neg":
        return ts.cp_fscale(_v_int_form_r(node["a"], cs, aliases, env, V), -1)
    if k == "bin" and node["op"] in ("+", "-", "*"):
        lf = _v_int_form_r(node["a"], cs, aliases, env, V)
        rf = _v_int_form_r(node["b"], cs, aliases, env, V)
        if node["op"] == "+":
            return ts.cp_fadd(lf, rf)
        if node["op"] == "-":
            return ts.cp_fsub(lf, rf)
        if not lf["c"]:
            return ts.cp_fscale(rf, lf["k"])
        if not rf["c"]:
            return ts.cp_fscale(lf, rf["k"])
        return _v_opaque(cs, _v_interval_eval(node, cs, aliases, env, V))
    return _v_opaque(cs, _v_interval_eval(node, cs, aliases, env, V))


def _v_contract_len(obj, cmap):
    if isinstance(obj, dict):
        if obj.get("k") == "var":
            nm = obj["name"]
            if nm == "result":
                return cmap.get("result_len", (0, None))
            return cmap.get("len_iv", {}).get(nm, (0, None))
        if obj.get("k") == "old":
            return cmap.get("len_iv", {}).get(obj["name"], (0, None))
    return (0, None)


def _v_contract_form(node, cmap, V):
    try:
        return _v_contract_form_r(node, cmap, V)
    except ts._CpSat:
        return _v_opaque(cmap.get("cs"), (None, None))


def _v_contract_form_r(node, cmap, V):
    cs = cmap.get("cs")
    k = node.get("k")
    if k == "lit":
        v = node["v"]
        if isinstance(v, int) and not isinstance(v, bool):
            return ts.cp_fconst(v)
        return _v_opaque(cs, (None, None))
    if k == "var":
        nm = node["name"]
        if nm == "result":
            f = cmap.get("result_f")
            return ts.cp_fcopy(f) if f is not None else _v_opaque(cs, (None, None))
        f = cmap.get("params_f", {}).get(nm)
        if f is not None:
            return ts.cp_fcopy(f)
        return _v_opaque(cs, (None, None))
    if k == "old":
        f = cmap.get("old_f", {}).get(node["name"])
        return ts.cp_fcopy(f) if f is not None else _v_opaque(cs, (None, None))
    if k == "neg":
        return ts.cp_fscale(_v_contract_form_r(node["a"], cmap, V), -1)
    if k == "field" and node.get("name") == "len":
        obj = node["a"]
        _nm = None
        if obj.get("k") == "var" and obj["name"] != "result":
            _nm = obj["name"]
        elif obj.get("k") == "old":
            _nm = obj["name"]
        _lf = cmap.get("len_form", {})
        if _nm is not None and _nm in _lf:
            return ts.cp_fcopy(_lf[_nm])
        return _v_opaque(cs, _v_contract_len(obj, cmap))
    if k == "bin" and node["op"] in ("+", "-", "*"):
        lf = _v_contract_form_r(node["a"], cmap, V)
        rf = _v_contract_form_r(node["b"], cmap, V)
        if node["op"] == "+":
            return ts.cp_fadd(lf, rf)
        if node["op"] == "-":
            return ts.cp_fsub(lf, rf)
        if not lf["c"]:
            return ts.cp_fscale(rf, lf["k"])
        if not rf["c"]:
            return ts.cp_fscale(lf, rf["k"])
        return _v_opaque(cs, ts.cp_iv_mul(ts.cp_form_interval(lf, cs),
                                          ts.cp_form_interval(rf, cs)))
    return _v_opaque(cs, (None, None))


def _v_bool_form(node, cmap, V):
    k = node.get("k") if isinstance(node, dict) else None
    if k == "lit":
        v = node.get("v")
        if v is True:
            return ts.cp_fconst(1)
        if v is False:
            return ts.cp_fconst(0)
        if isinstance(v, int) and not isinstance(v, bool):
            return ts.cp_fconst(v)
        return None
    if k == "var":
        nm = node["name"]
        if nm == "result":
            f = cmap.get("result_f")
            if f is not None:
                return ts.cp_fcopy(f)
            return {"c": {"result": 1}, "k": 0, "e": (0, 0)}
        f = cmap.get("params_f", {}).get(nm)
        if f is not None:
            return ts.cp_fcopy(f)
        f = cmap.get("params_bf", {}).get(nm)
        if f is not None:
            return ts.cp_fcopy(f)
        return {"c": {f"b:{nm}": 1}, "k": 0, "e": (0, 0)}
    if k == "old":
        f = cmap.get("old_f", {}).get(node["name"])
        if f is not None:
            return ts.cp_fcopy(f)
        return {"c": {f"b:old:{node['name']}": 1}, "k": 0, "e": (0, 0)}
    if k == "un" and node.get("op") == "not":
        f = _v_bool_form(node["a"], cmap, V)
        return None if f is None else ts.cp_fsub(ts.cp_fconst(1), f)
    if k == "neg":
        f = _v_bool_form(node["a"], cmap, V)
        return None if f is None else ts.cp_fscale(f, -1)
    return _v_contract_form(node, cmap, V)


def _v_bool_expr_form(arg, cs, aliases, env, V):
    k = arg.get("k") if isinstance(arg, dict) else None
    if k == "lit":
        v = arg.get("v")
        if v is True:
            return ts.cp_fconst(1)
        if v is False:
            return ts.cp_fconst(0)
        if isinstance(v, int) and not isinstance(v, bool):
            return ts.cp_fconst(v)
        return None
    if k == "var":
        if cs is not None and arg["name"] in cs["forms"]:
            return ts.cp_fcopy(cs["forms"][arg["name"]])
        return {"c": {f"b:{arg['name']}": 1}, "k": 0, "e": (0, 0)}
    if k == "un" and arg.get("op") == "not":
        f = _v_bool_expr_form(arg["a"], cs, aliases, env, V)
        return None if f is None else ts.cp_fsub(ts.cp_fconst(1), f)
    if k == "neg":
        f = _v_bool_expr_form(arg["a"], cs, aliases, env, V)
        return None if f is None else ts.cp_fscale(f, -1)
    return _v_int_form(arg, cs, aliases, env, V)


def _v_finset_body(node, cs, aliases, env, V):
    k = node.get("k")
    if k == "lit":
        return frozenset({node["v"]})
    if k == "var":
        nm = node["name"]
        if cs is not None and nm in cs["fin"]:
            return cs["fin"][nm]
        return ts.cp_finset_type(_typeof(node, env, V), aliases)
    if k == "un" and node["op"] == "not":
        s = _v_finset_body(node["a"], cs, aliases, env, V)
        if s is None:
            return None
        return frozenset({not x for x in s if isinstance(x, bool)})
    if k == "bin" and node["op"] in ("and", "or"):
        a = _v_finset_body(node["a"], cs, aliases, env, V)
        b = _v_finset_body(node["b"], cs, aliases, env, V)
        if a is None or b is None:
            return None
        if node["op"] == "and":
            return frozenset({(x and y) for x in a for y in b
                              if isinstance(x, bool) and isinstance(y, bool)})
        return frozenset({(x or y) for x in a for y in b
                          if isinstance(x, bool) and isinstance(y, bool)})
    if (k == "bin" and node["op"] in ("<", "<=", ">", ">=", "==", "<>")) \
            or k == "in":
        t = _v_bool_body(node, cs, aliases, env, V)
        if t is True:
            return frozenset({True})
        if t is False:
            return frozenset({False})
        return frozenset({True, False})
    return ts.cp_finset_type(_typeof(node, env, V), aliases)


def _v_bool_body(node, cs, aliases, env, V):
    k = node.get("k")
    if k == "lit":
        v = node["v"]
        return v if isinstance(v, bool) else None
    if k == "var":
        nm = node["name"]
        if cs is not None and nm in cs["fin"]:
            return _v_trit(cs["fin"][nm])
        return _v_trit(ts.cp_finset_type(_typeof(node, env, V), aliases))
    if k == "un" and node["op"] == "not":
        return _v_flip3(_v_bool_body(node["a"], cs, aliases, env, V))
    if k == "bin" and node["op"] in ("and", "or"):
        a = _v_bool_body(node["a"], cs, aliases, env, V)
        b = _v_bool_body(node["b"], cs, aliases, env, V)
        return _v_and3(a, b) if node["op"] == "and" else _v_or3(a, b)
    if k == "bin" and node["op"] in ("<", "<=", ">", ">=", "==", "<>"):
        ca = ts.cp_cat(_typeof(node["a"], env, V), aliases)
        cb = ts.cp_cat(_typeof(node["b"], env, V), aliases)
        if ca == "int" and cb == "int":
            fa = _v_int_form(node["a"], cs, aliases, env, V)
            fb = _v_int_form(node["b"], cs, aliases, env, V)
            return _v_finproof_cmp(fa, fb, node["op"], node, cs, aliases, env, V)
        if node["op"] in ("==", "<>"):
            fa = _v_finset_body(node["a"], cs, aliases, env, V)
            fb = _v_finset_body(node["b"], cs, aliases, env, V)
            if fa is None or fb is None:
                return None
            res = {(x == y) for x in fa for y in fb}
            r = True if res == {True} else False if res == {False} else None
            return (not r) if (node["op"] == "<>" and r is not None) else r
        return None
    if k == "in":
        rt = ts.resolve(node["type"], aliases)
        if rt["k"] != "range":
            return None
        lo = rt["lo"]
        hi = rt["hi"] if rt["closed"] else rt["hi"] - 1
        f = _v_int_form(node["a"], cs, aliases, env, V)
        t1 = _v_finproof_cmp(f, ts.cp_fconst(lo), ">=", node, cs, aliases, env, V, half=0)
        t2 = _v_finproof_cmp(f, ts.cp_fconst(hi), "<=", node, cs, aliases, env, V, half=1)
        return _v_and3(t1, t2)
    return _v_trit(ts.cp_finset_type(_typeof(node, env, V), aliases))


def _v_trit(s):
    if s is None:
        return None
    if s == {True}:
        return True
    if s == {False}:
        return False
    return None


def _v_and3(a, b):
    if a is False or b is False:
        return False
    if a is True and b is True:
        return True
    return None


def _v_or3(a, b):
    if a is True or b is True:
        return True
    if a is False and b is False:
        return False
    return None


def _v_flip3(a):
    return None if a is None else (not a)


def _v_refine_viv(cs, exprs, aliases, env, V):
    if cs is None:
        return
    atoms = []
    for (e, pol) in exprs:
        atoms += ts.cp_flatten_atoms(e, pol, aliases)
    if not atoms:
        return
    for _ in range(len(cs["viv"]) + 2):
        changed = False
        for at in atoms:
            if "in" in at:
                if not at["pol"]:
                    continue
                a = at["in"]
                if a.get("k") != "var" or a["name"] not in cs["viv"]:
                    continue
                rt = ts.resolve(at["type"], aliases)
                if rt["k"] != "range":
                    continue
                hiv = rt["hi"] if rt["closed"] else rt["hi"] - 1
                new = ts.cp_iv_inter(cs["viv"][a["name"]],
                                     (ts._cp_satbound(rt["lo"]),
                                      ts._cp_satbound(hiv)))
                if new != cs["viv"][a["name"]]:
                    cs["viv"][a["name"]] = new
                    changed = True
                continue
            op, l, r = at["op"], at["l"], at["r"]
            for side, other, rev in ((l, r, False), (r, l, True)):
                if side.get("k") != "var":
                    continue
                nm = side["name"]
                if nm not in cs["viv"] or ts.cp_node_mentions(other, nm):
                    continue
                oiv = _v_interval_eval(other, cs, aliases, env, V)
                eff = ts._cp_flip_op(op) if rev else op
                if eff == "<>":
                    continue
                new = ts.cp_iv_tighten(cs["viv"][nm], eff, oiv)
                if new != cs["viv"][nm]:
                    cs["viv"][nm] = new
                    changed = True
        if not changed:
            break


def _v_refine_fin_from(cs, expr, pol, aliases, env, V):
    if cs is None:
        return
    items = []
    ts._cp_bool_conjuncts(expr, pol, items)
    if not items:
        return
    for _ in range(2):
        changed = False
        for item in items:
            if item[0] == "varbool":
                _k, node, want_true = item
                nm = node.get("name")
                if nm not in cs["fin"] or cs["fin"][nm] is None:
                    continue
                want = frozenset({True}) if want_true else frozenset({False})
                new = cs["fin"][nm] & want
                if new != cs["fin"][nm]:
                    cs["fin"][nm] = new
                    changed = True
            else:
                _k, a, b, eff = item
                for side, other in ((a, b), (b, a)):
                    if side.get("k") != "var":
                        continue
                    nm = side["name"]
                    if nm not in cs["fin"] or cs["fin"][nm] is None:
                        continue
                    ofs = _v_finset_body(other, cs, aliases, env, V)
                    if ofs is None:
                        continue
                    new = (cs["fin"][nm] & ofs) if eff \
                        else (cs["fin"][nm] - ofs)
                    if new != cs["fin"][nm]:
                        cs["fin"][nm] = new
                        changed = True
        if not changed:
            break


def _v_set_var(cs, name, expr, expr_ty, declared_ty, subset_yes, aliases, env, V):
    if cs is None:
        return
    cat = ts.cp_cat(expr_ty, aliases) if expr_ty is not None else "other"
    dcat = ts.cp_cat(declared_ty, aliases) if declared_ty is not None else None
    if cat == "int" or dcat == "int":
        if declared_ty is not None:
            decl_iv = ts.cp_interval_type(declared_ty, aliases)
        elif name in cs["decl_iv"]:
            decl_iv = cs["decl_iv"][name]
        else:
            decl_iv = ts.cp_interval_type(ts.widen(expr_ty, aliases), aliases)
        f = _v_int_form(expr, cs, aliases, env, V)
        fi = ts.cp_form_interval(f, cs)
        viv = ts.cp_iv_inter(fi, decl_iv)
        cs["forms"][name] = f if subset_yes else _v_opaque(cs, viv, name)
        cs["viv"][name] = viv
        cs["decl_iv"][name] = decl_iv
        cs["fin"].pop(name, None)
        cs["decl_fin"].pop(name, None)
    elif cat in ts._CP_FINCATS or dcat in ts._CP_FINCATS:
        fs = _v_finset_body(expr, cs, aliases, env, V)
        if declared_ty is not None:
            dfs = ts.cp_finset_type(declared_ty, aliases)
        elif name in cs["decl_fin"]:
            dfs = cs["decl_fin"][name]
        else:
            dfs = ts.cp_finset_type(ts.widen(expr_ty, aliases), aliases)
        if fs is not None and dfs is not None:
            fs = fs & dfs
        cs["fin"][name] = fs
        cs["decl_fin"][name] = dfs
        cs["forms"].pop(name, None)
        cs["viv"].pop(name, None)
        cs["decl_iv"].pop(name, None)
    elif cat in ("list", "map", "text") or dcat in ("list", "map", "text"):
        cs["lens"][name] = _v_len_interval(expr, cs, aliases)
        cs["forms"].pop(name, None)
        cs["viv"].pop(name, None)
        cs["decl_iv"].pop(name, None)
        cs["fin"].pop(name, None)
        cs["decl_fin"].pop(name, None)
    else:
        cs["forms"].pop(name, None)
        cs["viv"].pop(name, None)
        cs["decl_iv"].pop(name, None)
        cs["fin"].pop(name, None)
        cs["decl_fin"].pop(name, None)
        cs["lens"].pop(name, None)


def _v_reset_var(cs, name):
    if cs is None:
        return
    if name in cs["decl_iv"]:
        iv = cs["decl_iv"][name]
        cs["forms"][name] = _v_opaque(cs, iv, name)
        cs["viv"][name] = iv
    if name in cs["decl_fin"]:
        cs["fin"][name] = cs["decl_fin"][name]
    if name in cs["lens"]:
        cs["lens"][name] = (0, None)


def _v_set_loop_var(cs, name, elem_ty, aliases):
    cat = ts.cp_cat(elem_ty, aliases)
    if cat == "int":
        iv = ts.cp_interval_type(elem_ty, aliases)
        cs["forms"][name] = _v_opaque(cs, iv, name)
        cs["viv"][name] = iv
        cs["decl_iv"][name] = iv
    elif cat in ts._CP_FINCATS:
        fs = ts.cp_finset_type(elem_ty, aliases)
        cs["fin"][name] = fs
        cs["decl_fin"][name] = fs
    elif cat in ("list", "map", "text"):
        cs["lens"][name] = (0, None)


def _v_merge_many(states, pre, aliases):
    res = _v_copy_cs(pre)
    for s in states:
        for at, iv in s["atoms"].items():
            res["atoms"][at] = iv
        res["counter"] = max(res["counter"], s["counter"])
        res["opaque_of"].update(s["opaque_of"])
        for _vn, _vc in s["opaque_ver"].items():
            res["opaque_ver"][_vn] = max(res["opaque_ver"].get(_vn, 0), _vc)
    for nm in list(pre["forms"].keys()):
        fl = [s["forms"].get(nm) for s in states]
        vl = [s["viv"].get(nm, pre["viv"].get(nm)) for s in states]
        if fl and all(f is not None and f == fl[0] for f in fl):
            res["forms"][nm] = ts.cp_fcopy(fl[0])
            res["viv"][nm] = vl[0]
        else:
            hull = None
            for v in vl:
                if v is not None:
                    hull = v if hull is None else ts.cp_iv_hull(hull, v)
            if hull is None:
                hull = pre["viv"].get(nm, (None, None))
            res["forms"][nm] = _v_opaque(res, hull, nm)
            res["viv"][nm] = hull
    if len(states) == 1:
        res["cons"] = list(states[0]["cons"])
    for nm in list(pre["fin"].keys()):
        vals = [s["fin"].get(nm, pre["fin"][nm]) for s in states]
        if any(v is None for v in vals):
            res["fin"][nm] = None
        else:
            u = frozenset()
            for v in vals:
                u = u | v
            res["fin"][nm] = u
    for nm in list(pre["lens"].keys()):
        hull = None
        for s_ in states:
            v = s_["lens"].get(nm, pre["lens"][nm])
            hull = v if hull is not None else ts.cp_iv_hull(hull, v)
        if hull is not None:
            res["lens"][nm] = hull
    return res


def _v_apply_branch(cs, cond, pol, aliases, env, V):
    def ff(e):
        return _v_int_form(e, cs, aliases, env, V)
    cs["cons"] = list(cs["cons"]) + [
        (f, "branch:%d:%s" % (cond.get("line", 1), "T" if pol else "F"))
        for f in ts.cp_extract_cons(cond, ff, aliases, pol)]
    _v_refine_viv(cs, [(cond, pol)], aliases, env, V)
    _v_refine_fin_from(cs, cond, pol, aliases, env, V)


def _v_entry_maps(params, cs, aliases):
    params_f = {}
    params_fin = {}
    for prm in params:
        nm = prm["name"]
        ty = prm["type"]
        cat = ts.cp_cat(ty, aliases)
        if cat == "int":
            at = f"p:{nm}"
            iv = ts.cp_interval_type(ty, aliases)
            cs["atoms"][at] = iv
            cs["entry_atoms"][nm] = at
            cs["atom_param"][at] = nm
            f = {"c": {at: 1}, "k": 0, "e": (0, 0)}
            cs["forms"][nm] = f
            cs["viv"][nm] = iv
            cs["decl_iv"][nm] = iv
            params_f[nm] = f
        elif cat in ts._CP_FINCATS:
            fs = ts.cp_finset_type(ty, aliases)
            cs["fin"][nm] = fs
            cs["decl_fin"][nm] = fs
            cs["entry_fin"][nm] = fs
            params_fin[nm] = fs
        elif cat in ("list", "map", "text"):
            cs["len_entry"][nm] = (0, None)
            cs["lens"][nm] = (0, None)
            at = f"len:{nm}"
            cs["atoms"][at] = (0, None)
            cs["len_atoms"][nm] = at
    return params_f, params_fin


def _v_init_fundef_cs(fd, aliases, V):
    cs = _v_new_cs()
    params_f, params_fin = _v_entry_maps(fd["params"], cs, aliases)
    cmap = {"cs": cs, "aliases": aliases, "params_f": params_f,
            "params_fin": params_fin, "old_f": dict(params_f),
            "old_fin": dict(params_fin), "result_f": None,
            "result_fin": None, "len_iv": dict(cs["len_entry"]),
            "len_form": {nm: {"c": {at: 1}, "k": 0, "e": (0, 0)}
                         for nm, at in cs["len_atoms"].items()},
            "result_len": (0, None), "cons": []}
    cons = []
    for cl in fd.get("requires", []):
        cons += [(f, "clause:" + fd["name"]) for f in ts.cp_extract_cons(
            cl, lambda e: _v_contract_form(e, cmap, V), aliases, True)]
    cs["cons"] = cons
    env = {p["name"]: p["type"] for p in fd["params"]}
    _v_refine_viv(cs, [(cl, True) for cl in fd.get("requires", [])],
                  aliases, env, V)
    for cl in fd.get("requires", []):
        _v_refine_fin_from(cs, cl, True, aliases, env, V)
    for nm in cs["entry_fin"]:
        if nm in cs["fin"]:
            cs["entry_fin"][nm] = cs["fin"][nm]
    return cs


def _v_init_fnlit_cs(e, outer_cs, outer_env, aliases):
    cs = _v_new_cs()
    _v_entry_maps(e["params"], cs, aliases)
    pnames = {p["name"] for p in e["params"]}
    for nm in outer_env:
        if nm in pnames:
            continue
        if outer_cs is not None and nm in outer_cs["forms"]:
            iv = outer_cs["viv"].get(
                nm, ts.cp_form_interval(outer_cs["forms"][nm], outer_cs))
            cs["forms"][nm] = _v_opaque(cs, iv, nm)
            cs["viv"][nm] = iv
            cs["decl_iv"][nm] = outer_cs["decl_iv"].get(nm, iv)
        elif outer_cs is not None and nm in outer_cs["fin"]:
            cs["fin"][nm] = outer_cs["fin"][nm]
            cs["decl_fin"][nm] = outer_cs["decl_fin"].get(nm)
        if outer_cs is not None and nm in outer_cs["len_entry"]:
            cs["len_entry"][nm] = outer_cs["len_entry"][nm]
            _at = f"len:{nm}"
            cs["atoms"][_at] = outer_cs["len_entry"][nm]
            cs["len_atoms"][nm] = _at
        if outer_cs is not None and nm in outer_cs["lens"]:
            cs["lens"][nm] = outer_cs["lens"][nm]
    return cs


# ---------------- filas de emisión (espejo de _cert_entry) ----------------

def _v_gcd(a, b):
    while b:
        a, b = b, a % b
    return a


def _v_canon(coeffs, rhs):
    items = [(a, Fraction(v)) for a, v in coeffs.items() if v != 0]
    r = Fraction(rhs)
    lcm = 1
    for _a, c in items:
        lcm = lcm * c.denominator // _v_gcd(lcm, c.denominator)
    lcm = lcm * r.denominator // _v_gcd(lcm, r.denominator)
    ints = [(a, int(c * lcm)) for a, c in items]
    ri = int(r * lcm)
    g = 0
    for _a, v in ints:
        g = _v_gcd(g, abs(v))
    g = _v_gcd(g, abs(ri))
    if g > 1:
        ints = [(a, v // g) for a, v in ints]
        ri //= g
    return (dict(ints), ri)


def _v_finset_of(at, cs, fin_extra):
    if fin_extra and at in fin_extra and fin_extra[at] is not None:
        return fin_extra[at]
    if cs is None:
        return None
    if at.startswith("b:"):
        nm = at[2:]
        if nm.startswith("old:"):
            return cs["entry_fin"].get(nm[4:])
        return cs["fin"].get(nm)
    if at.startswith("p:"):
        return cs["entry_fin"].get(at[2:])
    _ov = cs["opaque_of"].get(at)
    if _ov is not None:
        return cs["fin"].get(_ov[0])
    return cs["fin"].get(at)


def _v_entry_rows(goal_form, cons, cs, fin_extra):
    """(meta canonica, conjunto {(origen, fila)}) del sistema de emision."""
    err = []

    def form_row(f):
        coeffs = dict(f["c"])
        elo, ehi = f["e"]
        if (elo, ehi) != (0, 0):
            eid = f"e{len(err)}"
            err.append((eid, elo, ehi))
            coeffs[eid] = coeffs.get(eid, 0) + 1
        return (coeffs, -f["k"])

    hyp_forms = [(origin, form_row(f)) for (f, origin) in (cons or [])]
    grow = form_row(goal_form)
    vars_set = set(grow[0])
    for _o, (c, _r) in hyp_forms:
        vars_set.update(c)
    eps_ids = {eid for (eid, _lo, _hi) in err}
    rows = [(origin, c, r) for origin, (c, r) in hyp_forms]
    for at in sorted(vars_set):
        if at in eps_ids:
            continue
        iv = cs["atoms"].get(at, (None, None)) if cs is not None \
            else (None, None)
        if iv[1] is not None:
            rows.append((f"interval:{at}", {at: 1}, iv[1]))
        if iv[0] is not None:
            rows.append((f"interval:{at}", {at: -1}, -iv[0]))
    for at in sorted(vars_set):
        if at in eps_ids:
            continue
        fs = _v_finset_of(at, cs, fin_extra)
        if not fs:
            continue
        vals = []
        ok = True
        for v in fs:
            if isinstance(v, bool):
                vals.append(1 if v else 0)
            elif isinstance(v, int):
                vals.append(v)
            else:
                ok = False
                break
        if not ok or not vals:
            continue
        rows.append((f"fin:{at}", {at: 1}, max(vals)))
        rows.append((f"fin:{at}", {at: -1}, -min(vals)))
    for (eid, elo, ehi) in err:
        if ehi is not None:
            rows.append((f"eps:{eid}", {eid: 1}, ehi))
        if elo is not None:
            rows.append((f"eps:{eid}", {eid: -1}, -elo))
    seen = set()
    hyp_rows = []
    for origin, c, r in rows:
        cc, rr = _v_canon(c, r)
        key = (tuple(sorted(cc.items())), rr)
        if key in seen:
            continue
        seen.add(key)
        hyp_rows.append((origin, cc, rr))
    goal_row = _v_canon(grow[0], grow[1])
    eps_map = {}
    op_map = {}

    def rename(at):
        if at in eps_ids:
            if at not in eps_map:
                eps_map[at] = len(eps_map)
            return f"e{eps_map[at]}"
        if cs is not None and at in cs["opaque_of"]:
            vn, ver = cs["opaque_of"][at]
            return f"{vn}${ver}"
        if at.startswith("o") and at[1:].isdigit():
            if at not in op_map:
                op_map[at] = len(op_map)
            return f"o${op_map[at]}"
        if at.startswith("p:"):
            return "old:" + at[2:]
        if at.startswith("b:"):
            return at[2:]
        return at

    def ren_row(row):
        c, r = row
        return ({rename(a): v for a, v in c.items()}, r)

    goal_r = ren_row(goal_row)
    hyp_set = set()
    for origin, c, r in hyp_rows:
        o2 = origin
        for pre in ("interval:", "fin:", "eps:"):
            if o2.startswith(pre):
                o2 = pre + rename(o2[len(pre):])
                break
        hyp_set.add((o2, _rowkey(ren_row((c, r)))))
    return goal_r, hyp_set


def _v_arith_ok(entry):
    weights = entry["weights"]
    if len(weights) != 1 + len(entry["hyps"]):
        return False
    if weights[0] <= 0 or any(w < 0 for w in weights):
        return False
    accs = {}
    acc_r = 0
    rows = [entry["goal"]] + [row for (_o, row) in entry["hyps"]]
    for idx, (c, r) in enumerate(rows):
        w = weights[idx]
        if abs(w) > _I128:
            return False
        for a, v in c.items():
            p = w * v
            if abs(p) > _I128:
                return False
            accs[a] = accs.get(a, 0) + p
            if abs(accs[a]) > _I128:
                return False
        pr = w * r
        if abs(pr) > _I128:
            return False
        acc_r += pr
        if abs(acc_r) > _I128:
            return False
    return all(v == 0 for v in accs.values()) and acc_r < 0


def _v_entry_grounded(entry, exp_hyps):
    """Devuelve None si fundamenta, o el indice de la hipotesis que no."""
    for i, (origin, row) in enumerate(entry["hyps"]):
        if (origin, _rowkey(row)) not in exp_hyps:
            return i
    return None


def _v_cmp_goals(fa, fb, op):
    D = ts.cp_fsub(fa, fb)
    nD = ts.cp_fscale(D, -1)

    def neg(X):
        return ts._cp_form_plus(ts.cp_fscale(X, -1), 1)

    if op == "<=":
        return [neg(D)], [D]
    if op == "<":
        D1 = ts._cp_form_plus(D, 1)
        return [neg(D1)], [D1]
    if op == ">=":
        return [neg(nD)], [nD]
    if op == ">":
        E1 = ts._cp_form_plus(nD, 1)
        return [neg(E1)], [E1]
    if op == "==":
        return [neg(D), neg(nD)], [D, nD]
    if op == "<>":
        return [D, nD], [neg(D), neg(nD)]
    return [], []


def _v_finproof_cmp(fa, fb, op, node, cs, aliases, env, V, half=None):
    """Trit de una comparacion asignada, consumiendo entradas finproof."""
    cands = V.aux.get((node.get("line", 1), node.get("col", 1)), [])
    if not cands:
        return None
    true_goals, false_goals = _v_cmp_goals(fa, fb, op)
    if half == 0:
        wants = [(true_goals[0], True)] if true_goals else []
        wants += [(false_goals[0], False)] if false_goals else []
    elif half == 1:
        wants = [(true_goals[0], True)] if true_goals else []
        wants += [(false_goals[0], False)] if false_goals else []
    else:
        wants = [(g, True) for g in true_goals] \
            + [(g, False) for g in false_goals]
    cons = list(cs["cons"]) if cs is not None else []
    for goal_form, want in wants:
        exp_goal, exp_hyps = _v_entry_rows(goal_form, cons, cs, None)
        for e in cands:
            if _rowkey(e["goal"]) == _rowkey(exp_goal) \
                    and _v_entry_grounded(e, exp_hyps) is None \
                    and _v_arith_ok(e):
                return want
    return None


# ---------------- replay del flujo ----------------

def _find_id(obj, tid, seen=None):
    if isinstance(obj, dict):
        if id(obj) == tid:
            return True
        return any(_find_id(v, tid) for v in obj.values())
    if isinstance(obj, (list, tuple)):
        return any(_find_id(v, tid) for v in obj)
    return False


class _Decs:
    """Registra las decisiones derivadas de la ascendencia del sitio;
    el verificador las compara con el path del certificado."""

    def __init__(self):
        self.decs = []

    def expect(self, s):
        self.decs.append(s)


def _v_walk_block(stmts, cs, env, V, target_id, dq):
    """Devuelve el estado al final del bloque; restaura cs/env a la
    foto de entrada (como check_block). Lanza _Found al hallar el sitio."""
    snap_cs = _v_copy_cs(cs)
    snap_env = dict(env)
    try:
        for st in stmts or []:
            _v_stmt(st, cs, env, V, target_id, dq)
        end = _v_copy_cs(cs)
        return end
    finally:
        cs.clear()
        cs.update(snap_cs)
        env.clear()
        env.update(snap_env)


_STMT_KINDS = {"vardecl", "assign", "exprstmt", "return", "if", "each",
               "while", "loop", "cases", "stop", "skip", "spawn"}


def _v_walk_any(obj, cs, env, V, target_id, dq):
    if isinstance(obj, dict):
        if obj.get("k") == "fnlit":
            return
        if obj.get("k") in _STMT_KINDS:
            _v_stmt(obj, cs, env, V, target_id, dq)
            return
        _v_expr(obj, cs, env, V, target_id, dq)
    elif isinstance(obj, (list, tuple)):
        for v in obj:
            _v_walk_any(v, cs, env, V, target_id, dq)


def _v_expr(e, cs, env, V, target_id, dq):
    if not isinstance(e, dict):
        return
    k = e.get("k")
    if k == "call":
        for a in e.get("args", []):
            _v_expr(a, cs, env, V, target_id, dq)
        if id(e) == target_id:
            raise _Found(_v_copy_cs(cs), dict(env), e)
        f = e.get("f") or {}
        if f.get("k") == "var":
            fd = V.funcs.get(f["name"])
            if fd is not None:
                for prm, a in zip(fd["params"], e.get("args", [])):
                    if prm.get("change") and a.get("k") == "var":
                        _v_reset_var(cs, a["name"])
        return
    if k == "fnlit":
        if _find_id(e, target_id):
            dq.expect(f"fnlit:{e.get('line', 1)}")
            cs2 = _v_init_fnlit_cs(e, cs, env, V.aliases)
            env2 = dict(env)
            for prm in e["params"]:
                env2[prm["name"]] = prm["type"]
            _v_walk_block(e["body"], cs2, env2, V, target_id, dq)
        return
    if k == "if":
        _v_expr(e["cond"], cs, env, V, target_id, dq)
        _v_if_common(e["cond"], e.get("line", 1), e["then"], e["else_"],
                     cs, env, V, target_id, dq)
        return
    # generico: recorrer hijos en orden (efectos y busqueda del sitio)
    for key in ("a", "b", "obj", "index", "then", "else_"):
        if key in e and key not in ("then", "else_"):
            _v_walk_any(e[key], cs, env, V, target_id, dq)
    for key in ("elems", "pairs"):
        if key in e:
            _v_walk_any(e[key], cs, env, V, target_id, dq)
    if k == "field" and "a" not in e:
        _v_walk_any(e.get("obj"), cs, env, V, target_id, dq)


def _v_if_common(cond, line, then_stmts, else_stmts, cs, env, V, target_id, dq):
    pre = _v_copy_cs(cs)
    in_then = _find_id(then_stmts, target_id)
    in_else = _find_id(else_stmts, target_id) if else_stmts is not None else False
    if in_then or in_else:
        if in_then:
            dq.expect(f"if:{line}:T")
            cs_then = _v_copy_cs(pre)
            _v_apply_branch(cs_then, cond, True, V.aliases, env, V)
            _v_walk_block(then_stmts, cs_then, env, V, target_id, dq)
        else:
            dq.expect(f"if:{line}:F")
            cs_else = _v_copy_cs(pre)
            _v_apply_branch(cs_else, cond, False, V.aliases, env, V)
            _v_walk_block(else_stmts, cs_else, env, V, target_id, dq)
        raise _BadPath()  # el sitio debio hallarse dentro del brazo
    # sitio fuera: espejo del chequeador (ambos brazos y fusion)
    cs_then = _v_copy_cs(pre)
    _v_apply_branch(cs_then, cond, True, V.aliases, env, V)
    end_then = _v_walk_block(then_stmts, cs_then, env, V, target_id, dq)
    then_ret = ts.returns_always(then_stmts)
    if else_stmts is None:
        fall = _v_copy_cs(pre)
        _v_apply_branch(fall, cond, False, V.aliases, env, V)
        states = [fall] if then_ret else [end_then, fall]
    else:
        cs_else = _v_copy_cs(pre)
        _v_apply_branch(cs_else, cond, False, V.aliases, env, V)
        end_else = _v_walk_block(else_stmts, cs_else, env, V, target_id, dq)
        else_ret = ts.returns_always(else_stmts)
        if then_ret and not else_ret:
            states = [end_else]
        elif else_ret and not then_ret:
            states = [end_then]
        else:
            states = [end_then, end_else]
    merged = _v_merge_many(states, pre, V.aliases)
    cs.clear()
    cs.update(merged)


def _v_target_exprs(tgt, cs, env, V, target_id, dq):
    cur = tgt
    while isinstance(cur, dict) and cur.get("k") in ("field", "index"):
        if cur.get("k") == "index":
            _v_expr(cur["index"], cs, env, V, target_id, dq)
        cur = cur.get("obj") or cur.get("a")
    if isinstance(cur, dict) and cur.get("k") == "var" and id(cur) == target_id:
        raise _Found(_v_copy_cs(cs), dict(env), cur)


def _v_stmt(st, cs, env, V, target_id, dq):
    k = st.get("k")
    if k == "vardecl":
        _v_expr(st["init"], cs, env, V, target_id, dq)
        ti = _typeof(st["init"], env, V)
        r = ts.subset3(ti, st["type"], V.aliases)
        env[st["name"]] = ts.widen(st["type"], V.aliases)
        _v_set_var(cs, st["name"], st["init"], ti, st["type"], r == "yes",
                   V.aliases, env, V)
        return
    if k == "assign":
        tgt = st["target"]
        root = tgt
        while isinstance(root, dict) and root.get("k") in ("field", "index"):
            root = root.get("obj") or root.get("a")
        plain = tgt.get("k") == "var"
        name = root.get("name") if isinstance(root, dict) else None
        if plain and name not in env and st["init"].get("k") == "fnlit":
            env[name] = ts.func_type_of({"params": st["init"]["params"],
                                         "ret": st["init"].get("ret")})
        _v_expr(st["init"], cs, env, V, target_id, dq)
        if not plain:
            _v_target_exprs(tgt, cs, env, V, target_id, dq)
            return
        if name in env:
            ti = _typeof(st["init"], env, V)
            r = ts.subset3(ti, env[name], V.aliases)
            _v_set_var(cs, name, st["init"], ti, None, r == "yes",
                       V.aliases, env, V)
        else:
            ti = _typeof(st["init"], env, V)
            env[name] = ts.widen(ti, V.aliases)
            _v_set_var(cs, name, st["init"], ti, None, True,
                       V.aliases, env, V)
        return
    if k == "spawn":
        _v_expr(st["e"], cs, env, V, target_id, dq)
        return
    if k == "exprstmt":
        _v_expr(st["e"], cs, env, V, target_id, dq)
        return
    if k == "return":
        if st.get("e") is not None:
            _v_expr(st["e"], cs, env, V, target_id, dq)
        if id(st) == target_id:
            raise _Found(_v_copy_cs(cs), dict(env), st)
        return
    if k == "if":
        _v_expr(st["cond"], cs, env, V, target_id, dq)
        _v_if_common(st["cond"], st.get("line", 1), st["then"], st["else_"],
                     cs, env, V, target_id, dq)
        return
    if k in ("each", "while", "loop"):
        _v_loop(st, k, cs, env, V, target_id, dq)
        return
    if k == "cases":
        _v_cases(st, cs, env, V, target_id, dq)
        return
    # stop/skip y desconocidos: sin efecto de estado
    return


def _v_loop(st, k, cs, env, V, target_id, dq):
    if k == "each":
        _v_expr(st["seq"], cs, env, V, target_id, dq)
        rs = ts.resolve(_typeof(st["seq"], env, V), V.aliases)
        elem = rs.get("elem") if rs.get("k") == "list" else rs.get("key") \
            if rs.get("k") == "map" else ts.t_any()
    elif k == "while":
        _v_expr(st["cond"], cs, env, V, target_id, dq)
        elem = None
    else:
        elem = None
    assigned = ts.cp_assigned_vars(st["body"])
    in_body = _find_id(st["body"], target_id)
    if in_body:
        dq.expect(f"{k if k != 'each' else 'loop'}:{st.get('line', 1)}:in")
        entry = _v_copy_cs(cs)
        for _vname in assigned:
            _v_reset_var(entry, _vname)
        env2 = dict(env)
        if k == "each":
            _v_set_loop_var(entry, st["var"], elem, V.aliases)
            env2[st["var"]] = ts.widen(elem, V.aliases)
        elif k == "while":
            _v_apply_branch(entry, st["cond"], True, V.aliases, env, V)
        _v_walk_block(st["body"], entry, env2, V, target_id, dq)
        raise _BadPath()
    post = _v_copy_cs(cs)
    for _vname in assigned:
        _v_reset_var(post, _vname)
    cs.clear()
    cs.update(post)


def _v_cases(st, cs, env, V, target_id, dq):
    _v_expr(st["scrut"], cs, env, V, target_id, dq)
    pre = _v_copy_cs(cs)
    arms = st["arms"]
    other = st.get("other")
    for idx, arm in enumerate(arms):
        if _find_id(arm["body"], target_id):
            dq.expect(f"cases:{st.get('line', 1)}:{idx}")
            _v_walk_block(arm["body"], _v_copy_cs(pre), env, V, target_id, dq)
            raise _BadPath()
    if other is not None and _find_id(other, target_id):
        dq.expect(f"cases:{st.get('line', 1)}:{len(arms)}")
        _v_walk_block(other, _v_copy_cs(pre), env, V, target_id, dq)
        raise _BadPath()
    end_states = []
    for arm in arms:
        end = _v_walk_block(arm["body"], _v_copy_cs(pre), env, V, target_id, dq)
        end_states.append((end, ts.returns_always(arm["body"])))
    if other is not None:
        end = _v_walk_block(other, _v_copy_cs(pre), env, V, target_id, dq)
        end_states.append((end, ts.returns_always(other)))
    states = [s for (s, _ret) in end_states if not _ret]
    if not states:
        states = [pre]
    merged = _v_merge_many(states, pre, V.aliases)
    cs.clear()
    cs.update(merged)


def _v_replay(site, items, V):
    """(cs, env) en el sitio, o _BadPath. site: dict con ctx y node;
    site["path"] es el path del certificado (o None si no hay
    entradas): se compara con el derivado de la ascendencia."""
    dq = _Decs()
    cert_path = site.get("path")
    target_id = id(site["node"]) if site["node"] is not None else None
    try:
        if site["ctx"] == "top":
            cs = _v_new_cs()
            env = {}
            for it in items:
                if it.get("k") in ("fundef", "decl"):
                    continue
                _v_walk_any(it, cs, env, V, target_id, dq)
            raise _BadPath()
        fd = V.funcs[site["ctx"]]
        cs = _v_init_fundef_cs(fd, V.aliases, V)
        env = {p["name"]: p["type"] for p in fd["params"]}
        if site["node"] is None:
            end = _v_walk_block(fd["body"], cs, env, V, -1, dq)
            if cert_path is not None and dq.decs != list(cert_path):
                raise _BadPath()
            return end, env, fd
        _v_walk_block(fd["body"], cs, env, V, target_id, dq)
        raise _BadPath()
    except _Found as f:
        if cert_path is not None and dq.decs != list(cert_path):
            raise _BadPath()
        return f.cs, f.env, V.funcs.get(site["ctx"])


# ---------------- sitios y evaluacion de clausulas ----------------

def _enumerate_sites(items, funcs):
    sites = {}

    def visit(obj, ctx, in_fnlit):
        if isinstance(obj, dict):
            kk = obj.get("k")
            if kk == "fundef":
                nctx = obj["name"]
                for st in obj["body"]:
                    visit(st, nctx, 0)
                if obj.get("ensures") and not ts.returns_always(obj["body"]):
                    key = ("return", obj["name"], obj.get("line", 1),
                           obj.get("col", 1))
                    sites[key] = {"key": key, "kind": "return",
                                  "name": obj["name"], "line": key[2],
                                  "col": key[3], "ctx": nctx, "node": None,
                                  "fd": obj}
                return
            if kk == "fnlit":
                for st in obj["body"]:
                    visit(st, ctx, in_fnlit + 1)
                return
            if kk == "spawn":
                e = obj.get("e") or {}
                if e.get("k") == "call":
                    f = e.get("f") or {}
                    if f.get("k") == "var":
                        fd2 = funcs.get(f["name"])
                        if fd2 is not None and fd2.get("requires"):
                            key = ("spawn", f["name"], f.get("line", 1),
                                   f.get("col", 1))
                            sites[key] = {"key": key, "kind": "spawn",
                                          "name": f["name"], "line": key[2],
                                          "col": key[3], "ctx": ctx,
                                          "node": e, "fd": fd2}
                    visit(f, ctx, in_fnlit)
                    for _a in e.get("args", []):
                        visit(_a, ctx, in_fnlit)
                else:
                    visit(e, ctx, in_fnlit)
                return
            if kk == "call":
                f = obj.get("f") or {}
                if f.get("k") == "var":
                    fd = funcs.get(f["name"])
                    if fd is not None and fd.get("requires"):
                        key = ("call", f["name"], f.get("line", 1),
                               f.get("col", 1))
                        sites[key] = {"key": key, "kind": "call",
                                      "name": f["name"], "line": key[2],
                                      "col": key[3], "ctx": ctx,
                                      "node": obj, "fd": fd}
            if kk == "return" and in_fnlit == 0 and ctx in funcs \
                    and funcs[ctx].get("ensures"):
                key = ("return", ctx, obj.get("line", 1), obj.get("col", 1))
                sites[key] = {"key": key, "kind": "return", "name": ctx,
                              "line": key[2], "col": key[3], "ctx": ctx,
                              "node": obj, "fd": funcs[ctx]}
            for key2, val in obj.items():
                if key2 in ("requires", "ensures"):
                    continue
                visit(val, ctx, in_fnlit)
        elif isinstance(obj, (list, tuple)):
            for v in obj:
                visit(v, ctx, in_fnlit)

    for it in items:
        visit(it, "top", 0)
    return sites


def _v_implicit_result(fd, cs, aliases, env, V):
    body = fd["body"]
    last = body[-1] if body else None
    ret_ty = fd["ret"] if fd.get("ret") is not None else ts.t_none()
    if last is not None and last.get("k") == "exprstmt":
        e = last["e"]
        if e.get("k") == "lit" and e["v"] is ts.NONE_VALUE:
            return None, frozenset({ts.NONE_VALUE}), (0, None)
        return (_v_int_form(e, cs, aliases, env, V),
                _v_finset_body(e, cs, aliases, env, V),
                _v_len_interval(e, cs, aliases))
    return (_v_opaque(cs, ts.cp_interval_type(ret_ty, aliases)), None,
            (0, None))


def _v_leaf_goals(node, cmap, V, env_c):
    """Hojas de la clausula como (fa, fb, op, fin_extra)."""
    out = []
    k = node.get("k")
    if k == "bin" and node["op"] in ("and", "or"):
        out += _v_leaf_goals(node["a"], cmap, V, env_c)
        out += _v_leaf_goals(node["b"], cmap, V, env_c)
        return out
    if k == "un" and node["op"] == "not":
        return _v_leaf_goals(node["a"], cmap, V, env_c)
    if k == "bin" and node["op"] in ("<", "<=", ">", ">=", "==", "<>"):
        ca = ts.cp_cat(_typeof(node["a"], env_c, V), V.aliases)
        cb = ts.cp_cat(_typeof(node["b"], env_c, V), V.aliases)
        if ca == "int" and cb == "int":
            fa = _v_contract_form(node["a"], cmap, V)
            fb = _v_contract_form(node["b"], cmap, V)
        else:
            fa = _v_bool_form(node["a"], cmap, V)
            fb = _v_bool_form(node["b"], cmap, V)
        fe = {}
        if fa is not None and fb is not None:
            for at in list(fa["c"]) + list(fb["c"]):
                if at == "result":
                    fe[at] = cmap.get("result_fin")
        out.append((fa, fb, node["op"], fe))
        return out
    if k == "in":
        rt = ts.resolve(node["type"], V.aliases)
        if rt["k"] == "range":
            f = _v_contract_form(node["a"], cmap, V)
            lo = rt["lo"]
            hi = rt["hi"] if rt["closed"] else rt["hi"] - 1
            fe = {}
            if f is not None and "result" in f["c"]:
                fe["result"] = cmap.get("result_fin")
            out.append((f, ts.cp_fconst(lo), ">=", fe))
            out.append((f, ts.cp_fconst(hi), "<=", fe))
        return out
    if k in ("var", "old"):
        fa = _v_bool_form(node, cmap, V)
        fe = {}
        if fa is not None and "result" in fa["c"]:
            fe["result"] = cmap.get("result_fin")
        out.append((fa, ts.cp_fconst(1), "==", fe))
        return out
    return out


def _v_collect_goals(clauses, cmap, V, env_c):
    """Mapa rowkey(meta) -> (meta, conjunto de hipotesis esperadas)."""
    needed = {}
    for cl in clauses:
        for (fa, fb, op, fe) in _v_leaf_goals(cl, cmap, V, env_c):
            if fa is None or fb is None:
                continue
            tg, fg = _v_cmp_goals(fa, fb, op)
            for g in tg + fg:
                exp_goal, exp_hyps = _v_entry_rows(
                    g, cmap.get("cons", []), cmap.get("cs"), fe)
                needed[_rowkey(exp_goal)] = (exp_goal, exp_hyps)
    return needed


def _v_dir_value(entries_by_goal, goal_forms, cons, cs, fe, V):
    """True si alguna meta tiene entrada fundamentada y valida."""
    for g in goal_forms:
        exp_goal, exp_hyps = _v_entry_rows(g, cons, cs, fe)
        for e in entries_by_goal.get(_rowkey(exp_goal), []):
            if _v_entry_grounded(e, exp_hyps) is None and _v_arith_ok(e):
                return True
    return False


def _v_contract_finset(node, cmap, V, by_goal, env_c):
    """Espejo de cp_contract_finset del productor."""
    k = node.get("k")
    if k == "lit":
        return frozenset({node["v"]})
    if k == "var":
        nm = node["name"]
        if nm == "result":
            return cmap.get("result_fin")
        pf = cmap.get("params_fin", {})
        if nm in pf:
            return pf[nm]
        r = ts.resolve(_typeof(node, env_c, V), V.aliases)
        if r.get("k") == "name":
            return frozenset({r["name"]})
        return None
    if k == "old":
        return cmap.get("old_fin", {}).get(node["name"])
    if k in ("bin", "un", "in"):
        t = _v_leaf_value(node, cmap, by_goal, V, env_c)
        if t is True:
            return frozenset({True})
        if t is False:
            return frozenset({False})
        return frozenset({True, False})
    return None


def _v_leaf_value(node, cmap, by_goal, V, env_c):
    k = node.get("k")
    if k == "lit":
        v = node["v"]
        return v if isinstance(v, bool) else None
    if k == "un" and node["op"] == "not":
        return _v_flip3(_v_leaf_value(node["a"], cmap, by_goal, V, env_c))
    if k == "bin" and node["op"] in ("and", "or"):
        a = _v_leaf_value(node["a"], cmap, by_goal, V, env_c)
        b = _v_leaf_value(node["b"], cmap, by_goal, V, env_c)
        return _v_and3(a, b) if node["op"] == "and" else _v_or3(a, b)
    if k == "in":
        rt = ts.resolve(node["type"], V.aliases)
        if rt["k"] != "range":
            return None
        lo = rt["lo"]
        hi = rt["hi"] if rt["closed"] else rt["hi"] - 1
        f = _v_contract_form(node["a"], cmap, V)
        fe = {}
        if f is not None and "result" in f["c"]:
            fe["result"] = cmap.get("result_fin")
        cs = cmap.get("cs")
        cons = cmap.get("cons", [])
        t1 = _v_cmp_leaf_value(f, ts.cp_fconst(lo), ">=", cons, cs, fe, by_goal, V)
        t2 = _v_cmp_leaf_value(f, ts.cp_fconst(hi), "<=", cons, cs, fe, by_goal, V)
        return _v_and3(t1, t2)
    if k == "bin" and node["op"] in ("<", "<=", ">", ">=", "==", "<>"):
        ca = ts.cp_cat(_typeof(node["a"], env_c, V), V.aliases)
        cb = ts.cp_cat(_typeof(node["b"], env_c, V), V.aliases)
        if ca == "int" and cb == "int":
            fa = _v_contract_form(node["a"], cmap, V)
            fb = _v_contract_form(node["b"], cmap, V)
        elif node["op"] in ("==", "<>"):
            fa_s = _v_contract_finset(node["a"], cmap, V, by_goal, env_c)
            fb_s = _v_contract_finset(node["b"], cmap, V, by_goal, env_c)
            if fa_s is not None and fb_s is not None:
                res = {(x == y) for x in fa_s for y in fb_s}
                r = True if res == {True} else False if res == {False} \
                    else None
                if r is not None:
                    return (not r) if node["op"] == "<>" else r
            fa = _v_bool_form(node["a"], cmap, V)
            fb = _v_bool_form(node["b"], cmap, V)
        else:
            return None
        fe = {}
        if fa is not None and fb is not None:
            for at in list(fa["c"]) + list(fb["c"]):
                if at == "result":
                    fe[at] = cmap.get("result_fin")
        return _v_cmp_leaf_value(fa, fb, node["op"], cmap.get("cons", []),
                                 cmap.get("cs"), fe, by_goal, V)
    if k in ("var", "old"):
        t = _v_trit(_v_contract_finset(node, cmap, V, by_goal, env_c))
        if t is not None:
            return t
        fa = _v_bool_form(node, cmap, V)
        fe = {}
        if fa is not None and "result" in fa["c"]:
            fe["result"] = cmap.get("result_fin")
        return _v_cmp_leaf_value(fa, ts.cp_fconst(1), "==",
                                 cmap.get("cons", []), cmap.get("cs"), fe,
                                 by_goal, V)
    if k in ("bin", "un", "in"):
        return None
    return _v_trit(_v_contract_finset(node, cmap, V, by_goal, env_c))


def _v_cmp_leaf_value(fa, fb, op, cons, cs, fe, by_goal, V):
    if fa is None or fb is None:
        return None
    D = ts.cp_fsub(fa, fb)
    nD = ts.cp_fscale(D, -1)

    def neg(X):
        return ts._cp_form_plus(ts.cp_fscale(X, -1), 1)

    def dtrue(X):
        return _v_dir_value(by_goal, [neg(X)], cons, cs, fe, V)

    def dfalse(X):
        return _v_dir_value(by_goal, [X], cons, cs, fe, V)

    if op == "<=":
        if dtrue(D):
            return True
        return False if dfalse(D) else None
    if op == "<":
        D1 = ts._cp_form_plus(D, 1)
        if dtrue(D1):
            return True
        return False if dfalse(D1) else None
    if op == ">=":
        if dtrue(nD):
            return True
        return False if dfalse(nD) else None
    if op == ">":
        E1 = ts._cp_form_plus(nD, 1)
        if dtrue(E1):
            return True
        return False if dfalse(E1) else None
    if op == "==":
        if dtrue(D) and dtrue(nD):
            return True
        if dfalse(D) or dfalse(nD):
            return False
        return None
    if op == "<>":
        if dfalse(D) or dfalse(nD):
            return True
        if dtrue(D) and dtrue(nD):
            return False
        return None
    return None


def _v_clauses_value(clauses, cmap, by_goal, V, env_c):
    status = True
    for cl in clauses:
        t = _v_leaf_value(cl, cmap, by_goal, V, env_c)
        if t is False:
            return False
        if t is None:
            status = None
    return status


def _v_build_cmap(site, cs, env, V):
    fd = site["fd"]
    aliases = V.aliases
    if site["kind"] in ("call", "spawn"):
        callnode = site["node"]
        params_f = {}
        params_fin = {}
        len_iv = {}
        params_bf = {}
        for prm, arg in zip(fd["params"], callnode["args"]):
            nm = prm["name"]
            if ts.cp_cat(prm["type"], aliases) == "int":
                params_f[nm] = _v_int_form(arg, cs, aliases, env, V)
            params_fin[nm] = _v_finset_body(arg, cs, aliases, env, V)
            len_iv[nm] = _v_len_interval(arg, cs, aliases)
            params_bf[nm] = _v_bool_expr_form(arg, cs, aliases, env, V)
        return {"cs": cs, "aliases": aliases, "params_f": params_f,
                "params_fin": params_fin, "params_bf": params_bf,
                "old_f": {}, "old_fin": {}, "result_f": None,
                "result_fin": None, "len_iv": len_iv,
                "result_len": (0, None), "cons": list(cs["cons"])}, fd.get("requires", [])
    # return (explicito o implicito)
    node = site["node"]
    if node is None:
        rf, rfin, rlen = _v_implicit_result(fd, cs, aliases, env, V)
    else:
        e = node["e"]
        if e.get("k") == "lit" and e["v"] is ts.NONE_VALUE:
            rf, rfin, rlen = None, frozenset({ts.NONE_VALUE}), (0, None)
        else:
            rf = _v_int_form(e, cs, aliases, env, V)
            rfin = _v_finset_body(e, cs, aliases, env, V)
            rlen = _v_len_interval(e, cs, aliases)
    old_f = {}
    for nm, at in cs["entry_atoms"].items():
        old_f[nm] = {"c": {at: 1}, "k": 0, "e": (0, 0)}
    params_fin = dict(cs["entry_fin"])
    params_fin.update(cs["fin"])
    cmap = {"cs": cs, "aliases": aliases, "params_f": dict(cs["forms"]),
            "params_fin": params_fin, "params_bf": {},
            "old_f": old_f, "old_fin": dict(cs["entry_fin"]),
            "result_f": rf, "result_fin": rfin,
            "len_iv": dict(cs["len_entry"]), "result_len": rlen,
            "len_form": {nm: {"c": {at: 1}, "k": 0, "e": (0, 0)}
                         for nm, at in cs["len_atoms"].items()},
            "cons": list(cs["cons"])}
    return cmap, fd.get("ensures", [])


# ---------------- verificacion completa ----------------

def _collect_items(items):
    aliases = {}
    for it in items:
        if it["k"] == "decl" and it["name"] not in aliases:
            aliases[it["name"]] = it["type"]
    ts.ATOMS = ts.collect_atoms(aliases)
    funcs = {}
    for it in items:
        if it["k"] == "fundef":
            funcs[it["name"]] = it
    return aliases, funcs


def _parse_source(src_bytes):
    text = src_bytes.decode("utf-8")  # UnicodeDecodeError -> malformed
    toks = ts.tokenize(text)
    items = ts.Parser(toks).parse_program()
    aliases, funcs = _collect_items(items)
    return items, aliases, funcs


def _expand_items(main_display, main_text, loader):
    """Carga los modulos del principal (DFS, deduplicado por clave) y
    devuelve (items_expandidos, archivos) en orden de carga. Espejo de
    la expansion del interprete: el verificador no cree en la lista del
    certificado; la comprueba contra su propia carga."""
    files = []
    parsed = []
    index = {}

    def load(display, raw, key):
        idx = len(files)
        text = raw.decode("utf-8") if isinstance(
            raw, (bytes, bytearray)) else raw
        files.append((display, text))
        index[key] = idx
        items = ts.Parser(ts.tokenize(text)).parse_program()
        parsed.append(items)
        for it in items:
            if it["k"] != "use":
                continue
            k2, _disp2, raw2 = loader(it["path"], display)
            if k2 not in index:
                load(_disp2, raw2, k2)
        return idx

    main_key = ("__main__", main_display)
    try:
        main_key, _disp0, _raw0 = loader(main_display, "")
    except Exception:
        pass
    load(main_display, main_text, main_key)
    items_all = []
    for idx in range(len(files)):
        if idx == 0:
            items_all.extend(it for it in parsed[0] if it["k"] != "use")
        else:
            for it in parsed[idx]:
                if it["k"] == "use":
                    continue
                if it["k"] not in ("fundef", "decl") or (
                        it["k"] == "fundef" and it.get("name") == "main"):
                    raise _Bad()
                items_all.append(it)
    return items_all, files


def verify(cert_text, source_bytes, target_bytes=None, loader=None,
           source_name="__main__.tino"):
    """None si verifica; la razon (seccion 5 del RFC 0006) si no."""
    try:
        src_hash, tgt_hash, entries, module_hashes = _parse_cert(cert_text)
    except _Bad:
        return "malformed certificate"
    if hashlib.sha256(source_bytes).hexdigest() != src_hash:
        return "source hash mismatch"
    if target_bytes is not None:
        if tgt_hash is None \
                or hashlib.sha256(target_bytes).hexdigest() != tgt_hash:
            return "target hash mismatch"
    try:
        text = source_bytes.decode("utf-8")
        main_items = ts.Parser(ts.tokenize(text)).parse_program()
        uses_main = any(it["k"] == "use" for it in main_items)
        if module_hashes is not None or uses_main:
            if loader is None:
                return "malformed certificate"
            items, files = _expand_items(source_name, text, loader)
            if module_hashes is None:
                # v1 con `use` que se deduplica al principal (p. ej.
                # autoimportacion): sin modulos reales, es v1 legitimo.
                if len(files) != 1:
                    return "malformed certificate"
            elif len(files) - 1 != len(module_hashes):
                return "malformed certificate"
            else:
                for k, h in enumerate(module_hashes, 1):
                    if hashlib.sha256(
                            files[k][1].encode("utf-8")).hexdigest() != h:
                        return "module hash mismatch"
            aliases, funcs = _collect_items(items)
        else:
            items, aliases, funcs = _parse_source(source_bytes)
    except Exception:
        return "malformed certificate"
    V = _V(aliases, funcs)
    V.aux = {}
    for e in entries:
        if e["kind"] == "finproof":
            V.aux.setdefault((e["line"], e["col"]), []).append(e)
    sites = _enumerate_sites(items, funcs)
    by_site = {}
    for e in entries:
        if e["kind"] != "finproof":
            by_site.setdefault(e["key"], []).append(e)
    ordered = sorted(sites.values(),
                     key=lambda s: (s["line"], s["col"], s["kind"], s["name"]))
    for site in ordered:
        ents = by_site.get(site["key"], [])
        loc = f"{site['name']}' at {site['line']}:{site['col']}"
        _paths = {tuple(e["path"]) for e in ents}
        if len(_paths) > 1:
            return f"obligation of '{loc}: invalid path"
        if any(e["ctx"] != site["ctx"] for e in ents):
            return f"obligation of '{loc}: invalid path"
        site = dict(site)
        site["path"] = list(next(iter(_paths))) if _paths else None
        try:
            cs_site, env_site, _fd = _v_replay(site, items, V)
        except _BadPath:
            return f"obligation of '{loc}: invalid path"
        cmap, clauses = _v_build_cmap(site, cs_site, env_site, V)
        env_c = {}
        for prm in site["fd"]["params"]:
            env_c[prm["name"]] = prm["type"]
        env_c["result"] = site["fd"]["ret"] if site["fd"].get("ret") \
            is not None else ts.t_none()
        needed = _v_collect_goals(clauses, cmap, V, env_c)
        by_goal = {}
        for e in ents:
            by_goal.setdefault(_rowkey(e["goal"]), []).append(e)
        for e in ents:
            if _rowkey(e["goal"]) not in needed:
                return "goal does not match any leaf of the clause"
            exp_goal, exp_hyps = needed[_rowkey(e["goal"])]
            bad = _v_entry_grounded(e, exp_hyps)
            if bad is not None:
                return f"hypothesis {bad} is not grounded in the source"
            if not _v_arith_ok(e):
                return "weights do not derive a contradiction"
        if _v_clauses_value(clauses, cmap, by_goal, V, env_c) is not True:
            if not ents:
                return f"obligation of '{loc} is not covered"
            return f"obligation of '{loc}: clause is not proven"
    for e in entries:
        if e["kind"] != "finproof" and e["key"] not in sites:
            return "goal does not match any leaf of the clause"
    return None


def main(argv):
    if len(argv) not in (3, 4):
        print("usage: tino_verifier.py <cert> <source> [target]",
              file=sys.stderr)
        return 2
    paths = argv[1:]
    blobs = []
    for p in paths:
        try:
            with open(p, "rb") as fh:
                blobs.append(fh.read())
        except OSError as ex:
            print(f"error: cannot read {p}: {ex.strerror or ex}",
                  file=sys.stderr)
            return 1
    reason = verify(blobs[0].decode("utf-8", errors="replace"), blobs[1],
                    blobs[2] if len(blobs) > 2 else None)
    if reason is not None:
        print(f"error: certificate does not verify: {reason}",
              file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
