#!/usr/bin/env python3
"""Referencia ejecutable de las reglas del RFC 0002 (valores, tipos, expresiones).

Traduccion literal y sin optimizar de las reglas del RFC:
  - analizador y parser de tipos y expresiones (nodos de tipo = diccionarios con 'k');
  - demostrador de subconjuntos con tres resultados (si / no-disjunto / desconocido);
  - chequeo con las reglas Lit, Var, Sub, Check, Error, con todos los errores por corrida;
  - evaluador con las guardas de la seccion 6 (falla con mensaje, nunca en silencio).
Identificadores en ingles, comentarios en espanol (P8). Sin dependencias: solo la
biblioteca estandar de Python. Codigos de salida: 0 ok, 1 fallo en ejecucion,
2 errores estaticos.
"""
import sys

# ---------------------------------------------------------------- palabras

RESERVED = {
    # las 16 palabras del RFC 0001 §3 (0002 §1): se reservan aunque el
    # fragmento 0002 no las use todavía — llegan con el RFC 0003
    "if", "else", "each", "in", "while", "loop", "return", "stop", "skip",
    "change", "cases", "other", "where", "not", "and", "or",
    # preludio que no se puede sombrear
    "true", "false", "none",
    "Int", "Real", "Bool", "Text", "Bytes", "Never", "Any",
}

SIZES = [  # (bits, nombre, lo, hi, es_sin_signo) — seccion 9
    (8, "Int8", -128, 127, False),
    (8, "UInt8", 0, 255, True),
    (16, "Int16", -32768, 32767, False),
    (16, "UInt16", 0, 65535, True),
    (32, "Int32", -2**31, 2**31 - 1, False),
    (32, "UInt32", 0, 2**32 - 1, True),
    (64, "Int64", -2**63, 2**63 - 1, False),
    (64, "UInt64", 0, 2**64 - 1, True),
]

NONE_VALUE = object()


class Atom:
    __slots__ = ("name",)

    def __init__(self, name):
        self.name = name

    def __eq__(self, other):
        return isinstance(other, Atom) and other.name == self.name

    def __hash__(self):
        return hash(("atom", self.name))


class StructVal:
    __slots__ = ("typename", "fields")

    def __init__(self, typename, fields):
        self.typename = typename
        self.fields = fields

    def __eq__(self, other):
        return (isinstance(other, StructVal) and other.typename == self.typename
                and self.fields == other.fields)


class StaticError(Exception):
    def __init__(self, msg, line, col, length=1, note=None, help=None):
        super().__init__(msg)
        self.msg, self.line, self.col, self.length = msg, line, col, length
        self.note, self.help = note, help


class RuntimeFail(Exception):
    def __init__(self, body):
        super().__init__(body)
        self.body = body


def t_base(name):
    return {"k": "base", "name": name}


def t_range(lo, hi, closed=True):
    return {"k": "range", "lo": lo, "hi": hi, "closed": closed}


def t_never():
    return {"k": "never"}


def t_any():
    return {"k": "any"}


def t_none():
    return {"k": "none"}


def t_union(a, b):
    return {"k": "union", "a": a, "b": b}


# ---------------------------------------------------------------- lexico

def tokenize(src):
    toks = []
    i, line, col = 0, 1, 1
    n = len(src)
    two_char = {"==", "<=", ">=", "<>", ".."}
    one_char = "+-*/%()[]|&:,.<>="
    while i < n:
        c = src[i]
        if c == "\n":
            toks.append(("nl", "\n", line, col))
            i += 1
            line += 1
            col = 1
            continue
        if c in " \t\r":
            i += 1
            col += 1
            continue
        if c == "#":
            while i < n and src[i] != "\n":
                i += 1
                col += 1
            continue
        if ord(c) > 127:
            j = i
            while j < n and ord(src[j]) > 127 and src[j] not in " \t\n":
                j += 1
            word = src[i:j]
            if word[0].isalpha() or word[0] == "_":
                raise StaticError(
                    f"identifiers must be ASCII, found '{word}'", line, col, len(word),
                    note="Tino code is ASCII-only (RFC 0002, section 1)",
                    help="rename the identifier using [A-Za-z][A-Za-z0-9_]*")
            raise StaticError(f"unknown character '{word[0]}'", line, col, 1)
        if c == '"' or (c == "b" and i + 1 < n and src[i + 1] == '"'):
            is_bytes = c == "b"
            start_col = col
            start_line = line
            if is_bytes:
                i += 1
                col += 1
            i += 1
            col += 1
            buf = []
            while True:
                if i >= n or src[i] == "\n":
                    raise StaticError("unterminated string", start_line, start_col, 1)
                ch = src[i]
                if ch == '"':
                    i += 1
                    col += 1
                    break
                if ch == "\\":
                    if i + 1 >= n:
                        raise StaticError("bad escape", line, col, 1)
                    e = src[i + 1]
                    mapping = {"n": "\n", "t": "\t", "\\": "\\", '"': '"'}
                    if e in mapping:
                        buf.append(mapping[e])
                    elif e == "x":
                        h = src[i + 2:i + 4]
                        buf.append(chr(int(h, 16)))
                        i += 2
                        col += 2
                    else:
                        raise StaticError(f"unknown escape '\\{e}'", line, col, 2)
                    i += 2
                    col += 2
                    continue
                buf.append(ch)
                i += 1
                col += 1
            text = "".join(buf)
            if is_bytes:
                toks.append(("bytes", text.encode("latin-1"), start_line, start_col))
            else:
                toks.append(("text", text, start_line, start_col))
            continue
        if c.isdigit():
            start_col = col
            j = i
            while j < n and src[j].isdigit():
                j += 1
            is_float = False
            if j < n and src[j] == "." and not (j + 1 < n and src[j + 1] == "."):
                is_float = True
                j += 1
                while j < n and src[j].isdigit():
                    j += 1
            if j < n and src[j] in "eE":
                k = j + 1
                if k < n and src[k] in "+-":
                    k += 1
                if k < n and src[k].isdigit():
                    is_float = True
                    j = k
                    while j < n and src[j].isdigit():
                        j += 1
            raw = src[i:j]
            col += j - i
            toks.append(("float" if is_float else "int",
                         float(raw) if is_float else int(raw), line, start_col))
            i = j
            continue
        if (c.isascii() and (c.isalpha() or c == "_")):
            start_col = col
            j = i
            while j < n and src[j].isascii() and (src[j].isalnum() or src[j] == "_"):
                j += 1
            if j < n and ord(src[j]) > 127 and (src[j].isalnum() or src[j] == "_"):
                k = j
                while k < n and ord(src[k]) > 127 and (src[k].isalnum() or src[k] == "_"):
                    k += 1
                word = src[i:k]
                raise StaticError(
                    f"identifiers must be ASCII, found '{word}'", line, start_col,
                    len(word),
                    note="Tino code is ASCII-only (RFC 0002, section 1)",
                    help="rename the identifier using [A-Za-z][A-Za-z0-9_]*")
            word = src[i:j]
            toks.append(("id", word, line, start_col))
            col += j - i
            i = j
            continue
        if src[i:i + 2] in two_char:
            toks.append(("op", src[i:i + 2], line, col))
            i += 2
            col += 2
            continue
        if src[i:i + 2] == "!=":
            raise StaticError('unknown symbol "!="', line, col, 2,
                              note='Tino spells inequality as "<>" (RFC 0002, section 5)',
                              help='write "<>" instead')
        if c in one_char:
            toks.append(("op", c, line, col))
            i += 1
            col += 1
            continue
        raise StaticError(f"unknown symbol '{c}'", line, col, 1)
    toks.append(("eof", None, line, col))
    return toks


# ---------------------------------------------------------------- parser

def _node(kind, line, **kw):
    d = {"k": kind, "line": line}
    d.update(kw)
    return d


class Parser:
    def __init__(self, toks):
        self.toks = toks
        self.pos = 0

    def peek(self, off=0):
        return self.toks[min(self.pos + off, len(self.toks) - 1)]

    def next(self):
        t = self.toks[self.pos]
        if t[0] != "eof":
            self.pos += 1
        return t

    def expect_op(self, op):
        t = self.next()
        if t[0] != "op" or t[1] != op:
            raise StaticError(f"expected '{op}', found {show_tok(t)}", t[2], t[3],
                              len(str(t[1])) if t[1] is not None else 1)
        return t

    def skip_nls(self):
        while self.peek()[0] == "nl":
            self.next()

    def parse_program(self):
        items = []
        self.skip_nls()
        while self.peek()[0] != "eof":
            t = self.peek()
            if t[0] == "id" and self.peek(1)[0] == "op" and self.peek(1)[1] == "=":
                name_tok = self.next()
                self.next()  # '='
                if name_tok[1] in RESERVED:
                    raise StaticError(f"'{name_tok[1]}' is a reserved name",
                                      name_tok[2], name_tok[3], len(name_tok[1]),
                                      note="prelude names cannot be redefined "
                                           "(RFC 0002, section 1)",
                                      help="choose another name")
                ty = self.parse_type()
                items.append(_node("decl", name_tok[2], name=name_tok[1], type=ty,
                                   col=name_tok[3]))
                self.expect_end()
            else:
                items.append(self.parse_expr())
                self.expect_end()
            self.skip_nls()
        return items

    def expect_end(self):
        t = self.next()
        if t[0] in ("nl", "eof"):
            return
        raise StaticError(f"expected end of line, found {show_tok(t)}", t[2], t[3],
                          len(str(t[1])) if t[1] is not None else 1)

    # ---------------- tipos

    def parse_type(self):
        t = self.parse_type_inter()
        while self.peek()[0] == "op" and self.peek()[1] == "|":
            self.next()
            r = self.parse_type_inter()
            t = _node("union", t["line"], a=t, b=r)
        return t

    def parse_type_inter(self):
        t = self.parse_type_primary()
        while self.peek()[0] == "op" and self.peek()[1] == "&":
            self.next()
            r = self.parse_type_primary()
            t = _node("inter", t["line"], a=t, b=r)
        return t

    def parse_type_primary(self):
        t = self.next()
        if t[0] == "op" and t[1] == "(":
            if self.peek()[0] == "id" and self.peek(1)[0] == "op" and \
                    self.peek(1)[1] == ":":
                fields = []
                while True:
                    f = self.next()
                    if f[0] != "id":
                        raise StaticError("expected field name", f[2], f[3], 1)
                    self.expect_op(":")
                    fty = self.parse_type()
                    fields.append((f[1], fty))
                    if self.peek()[0] == "op" and self.peek()[1] == ",":
                        self.next()
                        continue
                    break
                self.expect_op(")")
                return _node("struct", t[2], fields=fields)
            args = []
            if not (self.peek()[0] == "op" and self.peek()[1] == ")"):
                args.append(self.parse_type())
                while self.peek()[0] == "op" and self.peek()[1] == ",":
                    self.next()
                    args.append(self.parse_type())
            self.expect_op(")")
            if self.peek()[0] == "op" and self.peek()[1] == ":":
                self.next()
                ret = self.parse_type()
                return _node("func", t[2], args=args, ret=ret)
            if len(args) != 1:
                raise StaticError("grouped type needs exactly one type", t[2], t[3], 1)
            return args[0]
        if t[0] == "op" and t[1] == "[":
            first = self.parse_type()
            if self.peek()[0] == "op" and self.peek()[1] == ":":
                self.next()
                val = self.parse_type()
                self.expect_op("]")
                return _node("map", t[2], key=first, val=val)
            self.expect_op("]")
            return _node("list", t[2], elem=first)
        if t[0] == "int":
            if self.peek()[0] == "op" and self.peek()[1] == "..":
                self.next()
                hi_tok = self.next()
                if hi_tok[0] != "int":
                    raise StaticError("range end must be an integer", hi_tok[2],
                                      hi_tok[3], 1)
                closed = True
                if self.peek()[0] == "op" and self.peek()[1] == "<":
                    self.next()
                    closed = False
                return _node("range", t[2], lo=t[1], hi=hi_tok[1], closed=closed)
            raise StaticError("integer literal is not a type", t[2], t[3], 1,
                              help="use a..b for a range of integers")
        if t[0] == "id":
            if t[1] == "Int" or t[1] == "Real" or t[1] == "Bool" or \
                    t[1] == "Text" or t[1] == "Bytes":
                return _node("base", t[2], name=t[1])
            if t[1] == "Never":
                return _node("never", t[2])
            if t[1] == "Any":
                return _node("any", t[2])
            if t[1] == "none":
                return _node("none", t[2])
            if self.peek()[0] == "op" and self.peek()[1] == ":":
                self.next()
                base = self.parse_type()
                w = self.next()
                if not (w[0] == "id" and w[1] == "where"):
                    raise StaticError("expected 'where'", w[2], w[3], 1)
                pred = self.parse_expr()
                return _node("where", t[2], var=t[1], base=base, pred=pred)
            return _node("name", t[2], name=t[1], col=t[3])
        raise StaticError(f"expected a type, found {show_tok(t)}", t[2], t[3],
                          len(str(t[1])) if t[1] is not None else 1)

    # ---------------- expresiones

    def parse_expr(self):
        return self.parse_or()

    def parse_or(self):
        left = self.parse_and()
        while self.peek()[0] == "id" and self.peek()[1] == "or":
            op = self.next()
            right = self.parse_and()
            left = _node("bin", op[2], op="or", a=left, b=right, col=op[3])
        return left

    def parse_and(self):
        left = self.parse_not()
        while self.peek()[0] == "id" and self.peek()[1] == "and":
            op = self.next()
            right = self.parse_not()
            left = _node("bin", op[2], op="and", a=left, b=right, col=op[3])
        return left

    def parse_not(self):
        if self.peek()[0] == "id" and self.peek()[1] == "not":
            op = self.next()
            e = self.parse_not()
            return _node("un", op[2], op="not", a=e, col=op[3])
        return self.parse_cmp()

    def parse_cmp(self):
        left = self.parse_add()
        t = self.peek()
        if t[0] == "op" and t[1] in ("==", "<>", "<", "<=", ">", ">="):
            op = self.next()
            right = self.parse_add()
            return _node("bin", op[2], op=op[1], a=left, b=right, col=op[3])
        if t[0] == "id" and t[1] == "in":
            self.next()
            ty = self.parse_type()
            return _node("in", t[2], a=left, type=ty, col=t[3])
        return left

    def parse_add(self):
        left = self.parse_mul()
        while self.peek()[0] == "op" and self.peek()[1] in ("+", "-"):
            op = self.next()
            right = self.parse_mul()
            left = _node("bin", op[2], op=op[1], a=left, b=right, col=op[3])
        return left

    def parse_mul(self):
        left = self.parse_unary()
        while self.peek()[0] == "op" and self.peek()[1] in ("*", "/", "%"):
            op = self.next()
            right = self.parse_unary()
            left = _node("bin", op[2], op=op[1], a=left, b=right, col=op[3])
        return left

    def parse_unary(self):
        t = self.peek()
        if t[0] == "op" and t[1] == "-":
            self.next()
            e = self.parse_unary()
            return _node("neg", t[2], a=e, col=t[3])
        return self.parse_postfix()

    def parse_postfix(self):
        e = self.parse_primary()
        while True:
            t = self.peek()
            if t[0] == "op" and t[1] == ".":
                nxt = self.peek(1)
                if nxt[0] != "id":
                    raise StaticError("expected name after '.'", nxt[2], nxt[3], 1)
                self.next()
                self.next()
                e = _node("field", t[2], a=e, name=nxt[1], col=t[3])
            elif t[0] == "op" and t[1] == "[":
                self.next()
                idx = self.parse_expr()
                self.expect_op("]")
                e = _node("index", t[2], a=e, idx=idx, col=t[3])
            else:
                break
        return e

    def parse_primary(self):
        t = self.next()
        if t[0] in ("int", "float", "text", "bytes"):
            return _node("lit", t[2], v=t[1], col=t[3])
        if t[0] == "id":
            if t[1] == "true" or t[1] == "false":
                return _node("lit", t[2], v=(t[1] == "true"), col=t[3])
            if t[1] == "none":
                return _node("lit", t[2], v=NONE_VALUE, col=t[3])
            if self.peek()[0] == "op" and self.peek()[1] == "(":
                self.next()
                args = []
                while True:
                    f = self.next()
                    if f[0] != "id":
                        raise StaticError("expected field name in constructor",
                                          f[2], f[3], 1)
                    self.expect_op(":")
                    v = self.parse_expr()
                    args.append((f[1], v, f[2], f[3], len(f[1])))
                    if self.peek()[0] == "op" and self.peek()[1] == ",":
                        self.next()
                        continue
                    break
                self.expect_op(")")
                return _node("ctor", t[2], name=t[1], args=args, col=t[3])
            return _node("var", t[2], name=t[1], col=t[3])
        if t[0] == "op" and t[1] == "(":
            e = self.parse_expr()
            self.expect_op(")")
            return e
        if t[0] == "op" and t[1] == "[":
            if self.peek()[0] == "op" and self.peek()[1] == "]":
                self.next()
                return _node("list", t[2], elems=[], col=t[3])
            first = self.parse_expr()
            if self.peek()[0] == "op" and self.peek()[1] == ":":
                self.next()
                v = self.parse_expr()
                pairs = [(first, v)]
                while self.peek()[0] == "op" and self.peek()[1] == ",":
                    self.next()
                    k = self.parse_expr()
                    self.expect_op(":")
                    val = self.parse_expr()
                    pairs.append((k, val))
                self.expect_op("]")
                return _node("map", t[2], pairs=pairs, col=t[3])
            elems = [first]
            while self.peek()[0] == "op" and self.peek()[1] == ",":
                self.next()
                elems.append(self.parse_expr())
            self.expect_op("]")
            return _node("list", t[2], elems=elems, col=t[3])
        raise StaticError(f"expected an expression, found {show_tok(t)}", t[2], t[3],
                          len(str(t[1])) if t[1] is not None else 1)


def show_tok(t):
    if t[0] == "eof":
        return "end of input"
    if t[0] == "nl":
        return "end of line"
    if t[0] in ("int", "float"):
        return str(t[1])
    if t[0] == "text":
        return f'"{t[1]}"'
    if t[0] == "bytes":
        return "bytes literal"
    return f"'{t[1]}'"


# ---------------------------------------------------------------- tipos: resolver, mostrar, tamano

def resolve(t, aliases):
    """Expansion de alias. Un nombre sin definir queda como 'name' = atomo."""
    seen = set()
    while t["k"] == "name" and t["name"] in aliases:
        if id(t) in seen:
            raise StaticError("cyclic type definition", t.get("line", 1),
                              t.get("col", 1), len(t["name"]))
        seen.add(id(t))
        t = aliases[t["name"]]
    return t


def union_node(a, b):
    if a["k"] == "range" and b["k"] == "range":
        if a["lo"] > a["hi"]:
            return b
        if b["lo"] > b["hi"]:
            return a
        return t_range(min(a["lo"], b["lo"]), max(a["hi"], b["hi"]),
                       a["closed"] and b["closed"])
    if a["k"] == "never":
        return b
    if b["k"] == "never":
        return a
    return t_union(a, b)


def render(t, aliases=None, expand_alias=False):
    k = t["k"]
    if k == "name":
        if aliases is not None and t["name"] in aliases:
            inner = render(aliases[t["name"]], aliases, False)
            if expand_alias and inner != t["name"]:
                return f"{t['name']} ({inner})"
            return t["name"]
        return t["name"]
    if k == "base":
        return t["name"]
    if k == "range":
        if t["lo"] > t["hi"]:
            return "Never"
        return f"{t['lo']}..{t['hi']}" + ("" if t["closed"] else "..<")
    if k == "where":
        return f"{t['var']}: {render(t['base'], aliases)} where ..."
    if k == "union":
        if t["b"]["k"] == "none":
            return f"{render(t['a'], aliases)} or none"
        return f"{render(t['a'], aliases)} | {render(t['b'], aliases)}"
    if k == "inter":
        return f"{render(t['a'], aliases)} & {render(t['b'], aliases)}"
    if k == "none":
        return "none"
    if k == "list":
        return f"[{render(t['elem'], aliases)}]"
    if k == "map":
        return f"[{render(t['key'], aliases)}: {render(t['val'], aliases)}]"
    if k == "struct":
        inner = ", ".join(f"{f}: {render(ft, aliases)}" for f, ft in t["fields"])
        return f"({inner})"
    if k == "func":
        inner = ", ".join(render(a, aliases) for a in t["args"])
        return f"({inner}): {render(t['ret'], aliases)}"
    if k == "never":
        return "Never"
    if k == "any":
        return "Any"
    return str(t)


def interval(t, aliases):
    t = resolve(t, aliases)
    k = t["k"]
    if k == "range":
        return (t["lo"], t["hi"]) if t["lo"] <= t["hi"] else None
    if k == "base" and t["name"] == "Int":
        return (-2**63, 2**63 - 1)
    if k == "where":
        return interval(t["base"], aliases)
    if k == "union":
        ia, ib = interval(t["a"], aliases), interval(t["b"], aliases)
        if ia and ib:
            return (min(ia[0], ib[0]), max(ia[1], ib[1]))
        return None
    return None


def choose_size(t, aliases):
    iv = interval(t, aliases)
    if iv is None:
        return SIZES[6]
    lo, hi = iv
    best = None
    for bits, name, slo, shi, u in SIZES:
        if slo <= lo and hi <= shi:
            if best is None or bits < best[0]:
                best = (bits, name, slo, shi, u)
    return best or SIZES[6]


def fit_in(value, t, aliases):
    t = resolve(t, aliases)
    k = t["k"]
    if k == "any":
        return True
    if k == "never":
        return False
    if k == "name":  # atomo sin definir
        return isinstance(value, Atom) and value.name == t["name"]
    if k == "base":
        name = t["name"]
        if name == "Int":
            return isinstance(value, int) and not isinstance(value, bool)
        if name == "Real":
            return isinstance(value, (int, float)) and not isinstance(value, bool)
        if name == "Bool":
            return isinstance(value, bool)
        if name == "Text":
            return isinstance(value, str)
        if name == "Bytes":
            return isinstance(value, bytes)
        return False
    if k == "range":
        v = value
        if isinstance(v, bool):
            return False
        if isinstance(v, float):
            if not v.is_integer():
                return False
            v = int(v)
        if not isinstance(v, int):
            return False
        if t["lo"] > t["hi"]:
            return False
        if t["closed"]:
            return t["lo"] <= v <= t["hi"]
        return t["lo"] <= v < t["hi"]
    if k == "none":
        return value is NONE_VALUE
    if k == "where":
        if not fit_in(value, t["base"], aliases):
            return False
        env = {t["var"]: value}
        try:
            v, _ = eval_node(t["pred"], env, aliases)
        except RuntimeFail:
            return False
        return v is True
    if k == "union":
        return fit_in(value, t["a"], aliases) or fit_in(value, t["b"], aliases)
    if k == "inter":
        return fit_in(value, t["a"], aliases) and fit_in(value, t["b"], aliases)
    if k == "list":
        return isinstance(value, list) and all(
            fit_in(x, t["elem"], aliases) for x in value)
    if k == "map":
        return isinstance(value, dict) and all(
            fit_in(kk, t["key"], aliases) and fit_in(vv, t["val"], aliases)
            for kk, vv in value.items())
    if k == "struct":
        return (isinstance(value, StructVal) and
                [f for f, _ in t["fields"]] == list(value.fields.keys()) and
                all(fit_in(value.fields[f], ft, aliases) for f, ft in t["fields"]))
    return False


# ---------------------------------------------------------------- demostrador (seccion 4)

def subset3(a, b, aliases, _seen=None):
    if _seen is None:
        _seen = set()
    key = (id(a), id(b))
    if key in _seen:
        return "yes"
    _seen = _seen | {key}
    a, b = resolve(a, aliases), resolve(b, aliases)
    if b["k"] == "any" or a["k"] == "never":
        return "yes"
    if b["k"] == "never":
        return "no"
    if a["k"] == "any":
        return "no"
    if includes(a, b, aliases, _seen) == "yes":
        return "yes"
    if disjoint(a, b, aliases, _seen) == "yes":
        return "no"
    return "unknown"


def includes(a, b, aliases, _seen):
    a, b = resolve(a, aliases), resolve(b, aliases)
    if b["k"] == "any" or a["k"] == "never":
        return "yes"
    if b["k"] == "never":
        return "no"
    # incrustacion Int -> Real
    if b["k"] == "base" and b["name"] == "Real":
        if a["k"] == "range" or (a["k"] == "base" and a["name"] == "Int"):
            return "yes"
    if a["k"] == "range" and b["k"] == "range":
        if a["lo"] > a["hi"]:
            return "yes"
        if b["lo"] > b["hi"]:
            return "no"
        ok = b["lo"] <= a["lo"] and (a["hi"] <= b["hi"] if b["closed"]
                                     else a["hi"] < b["hi"])
        if ok and a["closed"]:
            return "yes"
        if a["closed"] and not b["closed"] and b["lo"] <= a["lo"] and a["hi"] < b["hi"]:
            return "yes"
        ia = (a["lo"], a["hi"])
        ib = (b["lo"], b["hi"])
        if _range_disjoint(ia, ib):
            return "no"
        return "unknown"
    if a["k"] == "range" and b["k"] == "base" and b["name"] == "Int":
        return "yes"
    if a["k"] == "base" and b["k"] == "base":
        return "yes" if a["name"] == b["name"] else "no"
    if a["k"] == "name":  # atomo
        if b["k"] == "name":
            return "yes" if a["name"] == b["name"] else "no"
        if b["k"] == "union":
            r1 = includes(a, b["a"], aliases, _seen)
            if r1 == "yes":
                return "yes"
            r2 = includes(a, b["b"], aliases, _seen)
            if r2 == "yes":
                return "yes"
            if r1 == "no" and r2 == "no":
                return "no"
            return "unknown"
        if b["k"] == "where":
            return "unknown"
        return "no"
    if a["k"] == "where":
        if includes(a["base"], b, aliases, _seen) == "yes":
            return "yes"
        if b["k"] == "where" and same_pred(a, b):
            return includes(a["base"], b["base"], aliases, _seen)
        return "unknown"
    if b["k"] == "where":
        return "unknown"
    if a["k"] == "union":
        if includes(a["a"], b, aliases, _seen) == "yes" and \
           includes(a["b"], b, aliases, _seen) == "yes":
            return "yes"
        return "unknown"
    if b["k"] == "union":
        if includes(a, b["a"], aliases, _seen) == "yes":
            return "yes"
        if includes(a, b["b"], aliases, _seen) == "yes":
            return "yes"
        return "unknown"
    if a["k"] == "inter":
        if includes(a["a"], b, aliases, _seen) == "yes":
            return "yes"
        if includes(a["b"], b, aliases, _seen) == "yes":
            return "yes"
        return "unknown"
    if b["k"] == "inter":
        if includes(a, b["a"], aliases, _seen) == "yes" and \
           includes(a, b["b"], aliases, _seen) == "yes":
            return "yes"
        return "unknown"
    if a["k"] == "list" and b["k"] == "list":
        return includes(a["elem"], b["elem"], aliases, _seen)
    if a["k"] == "map" and b["k"] == "map":
        if includes(b["key"], a["key"], aliases, _seen) == "yes" and \
           includes(a["val"], b["val"], aliases, _seen) == "yes":
            return "yes"
        return "unknown"
    if a["k"] == "struct" and b["k"] == "struct":
        fa = dict(a["fields"])
        fb = dict(b["fields"])
        if set(fa) != set(fb):
            return "no"
        ok = True
        for f in fa:
            if includes(fa[f], fb[f], aliases, _seen) != "yes":
                ok = False
        return "yes" if ok else "unknown"
    if a["k"] == "func" and b["k"] == "func":
        if len(a["args"]) != len(b["args"]):
            return "no"
        for x, y in zip(a["args"], b["args"]):
            if includes(y, x, aliases, _seen) != "yes":
                return "unknown"
        return includes(a["ret"], b["ret"], aliases, _seen)
    return "unknown"


def _tag(t):
    if t["k"] == "base":
        return {"Int": "int", "Real": "real", "Bool": "bool", "Text": "text",
                "Bytes": "bytes"}[t["name"]]
    if t["k"] == "range":
        return "int"
    if t["k"] == "where":
        return _tag(resolve(t["base"], {"__none__": None}))
    if t["k"] == "name":
        return "atom"
    return t["k"]


def disjoint(a, b, aliases, _seen):
    a, b = resolve(a, aliases), resolve(b, aliases)
    ga, gb = _tag(a), _tag(b)
    if ga == "atom" and gb == "atom":
        return "yes" if a["name"] != b["name"] else "no"
    if ga == "atom":
        if gb in ("int", "real", "bool", "text", "bytes", "list", "map",
                  "struct", "func", "none"):
            return "yes"
        return "unknown"
    if gb == "atom":
        if ga in ("int", "real", "bool", "text", "bytes", "list", "map",
                  "struct", "func", "none"):
            return "yes"
        return "unknown"
    if ga == "none" or gb == "none":
        other = gb if ga == "none" else ga
        if other in ("int", "real", "bool", "text", "bytes", "list", "map",
                     "struct", "func", "atom"):
            return "yes"
        return "unknown"
    if ga in ("bool", "text", "bytes") and gb in ("bool", "text", "bytes"):
        return "yes" if ga != gb else "no"
    if {ga, gb} <= {"int", "real"}:
        ia, ib = interval(a, aliases), interval(b, aliases)
        if ia and ib:
            return "yes" if _range_disjoint(ia, ib) else "no"
        return "no"
    if ga in ("bool", "text", "bytes") and gb in ("int", "real"):
        return "yes"
    if gb in ("bool", "text", "bytes") and ga in ("int", "real"):
        return "yes"
    if ga == "struct" and gb == "struct":
        fa = {f for f, _ in a["fields"]}
        fb = {f for f, _ in b["fields"]}
        return "yes" if fa != fb else "unknown"
    if ga == "func" and gb == "func":
        return "yes" if len(a["args"]) != len(b["args"]) else "unknown"
    if ga == "union" or gb == "union":
        if ga == "union":
            d1 = disjoint(a["a"], b, aliases, _seen)
            if d1 == "unknown":
                return "unknown"
            d2 = disjoint(a["b"], b, aliases, _seen)
            if d2 == "unknown":
                return "unknown"
            return "yes" if d1 == "yes" and d2 == "yes" else "no"
        d1 = disjoint(a, b["a"], aliases, _seen)
        if d1 == "unknown":
            return "unknown"
        d2 = disjoint(a, b["b"], aliases, _seen)
        if d2 == "unknown":
            return "unknown"
        return "yes" if d1 == "yes" and d2 == "yes" else "no"
    if ga == "where":
        return disjoint(a["base"], b, aliases, _seen)
    if gb == "where":
        return disjoint(a, b["base"], aliases, _seen)
    if ga == "inter" or gb == "inter":
        return "unknown"
    if ga in ("list", "map") or gb in ("list", "map"):
        return "unknown"
    return "unknown"


def _range_disjoint(ia, ib):
    if ia[0] > ia[1] or ib[0] > ib[1]:
        return ia[0] > ia[1] and ib[0] > ib[1]
    return ia[1] < ib[0] or ib[1] < ia[0]


def same_pred(a, b):
    return _canon(a["pred"]) == _canon(b["pred"]) and a["var"] == b["var"]


def _canon(n):
    k = n["k"]
    if k == "lit":
        return repr(n["v"])
    if k == "var":
        return n["name"]
    if k == "bin":
        return f"({_canon(n['a'])} {n['op']} {_canon(n['b'])})"
    if k == "un":
        return f"({n['op']} {_canon(n['a'])})"
    if k == "neg":
        return f"(- {_canon(n['a'])})"
    return "?" + k


# ---------------------------------------------------------------- chequeo (seccion 5)

def check_type(t, aliases, statics):
    """Valida un tipo. Los nombres sin definir solo valen como atomos en uniones."""
    k = t["k"]
    if k == "name":
        if t["name"] in aliases:
            return
        raise StaticError(f"unknown type '{t['name']}'", t.get("line", 1),
                          t.get("col", 1), len(t["name"]),
                          help="define it first with Name = ...")
    if k == "union":
        check_union_operand(t["a"], aliases, statics)
        check_union_operand(t["b"], aliases, statics)
        return
    if k == "where":
        check_type(t["base"], aliases, statics)
        env = {t["var"]: t["base"]}
        try:
            pt = check_expr(t["pred"], aliases, env, statics)
            if not (pt["k"] == "base" and pt["name"] == "Bool"):
                raise StaticError("where predicate must be Bool", t["pred"].get("line", 1),
                                  t["pred"].get("col", 1), 1)
        except StaticError as e:
            raise e
        return
    for field in ("a", "b", "base", "elem", "key", "val", "ret"):
        if field in t:
            check_type(t[field], aliases, statics)
    for _f, ft in t.get("fields", []):
        check_type(ft, aliases, statics)
    for arg in t.get("args", []):
        check_type(arg, aliases, statics)


def check_union_operand(t, aliases, statics):
    if t["k"] == "name" and t["name"] not in aliases:
        return  # atomo de variante
    if t["k"] == "union":
        check_type(t, aliases, statics)
        return
    check_type(t, aliases, statics)


def check_expr(e, aliases, env, statics):
    if "ty" in e:
        return e["ty"]
    t = _check_expr(e, aliases, env, statics)
    e["ty"] = t
    return t


def _check_expr(e, aliases, env, statics):
    k = e["k"]
    if k == "lit":
        v = e["v"]
        if isinstance(v, bool):
            return t_base("Bool")
        if isinstance(v, int):
            return t_range(v, v)
        if isinstance(v, float):
            return t_base("Real")
        if isinstance(v, str):
            return t_base("Text")
        if isinstance(v, bytes):
            return t_base("Bytes")
        if v is NONE_VALUE:
            return t_none()
        raise StaticError("unsupported literal", e.get("line", 1), e.get("col", 1), 1)
    if k == "var":
        if e["name"] in env:
            return env[e["name"]]
        if e["name"] in aliases:
            raise StaticError(f"'{e['name']}' is a type, not a value", e["line"],
                              e.get("col", 1), len(e["name"]),
                              note="types cannot be used as values")
        if e["name"] in ATOMS:
            return {"k": "name", "name": e["name"]}
        raise StaticError(f"unknown name '{e['name']}'", e["line"], e.get("col", 1),
                          len(e["name"]), help="declare it or check the spelling")
    if k == "un":
        ta = check_expr(e["a"], aliases, env, statics)
        boolt = t_base("Bool")
        r = subset3(ta, boolt, aliases)
        if r == "no":
            raise type_mismatch(e["a"], ta, boolt, aliases,
                                "'not' needs Bool")
        if r == "unknown":
            e["a"]["guard"] = boolt
        return boolt
    if k == "neg":
        ta = check_expr(e["a"], aliases, env, statics)
        if is_intish(ta, aliases):
            if ta["k"] == "range":
                return t_range(-ta["hi"], -ta["lo"], ta["closed"])
            return ta
        if is_realish(ta, aliases):
            return t_base("Real")
        raise type_mismatch(e["a"], ta, t_base("Int"), aliases,
                            "unary '-' needs a number")
    if k == "bin":
        return check_bin(e, aliases, env, statics)
    if k == "in":
        check_expr(e["a"], aliases, env, statics)
        check_type(e["type"], aliases, statics)
        return t_base("Bool")
    if k == "index":
        ta = check_expr(e["a"], aliases, env, statics)
        ti = check_expr(e["idx"], aliases, env, statics)
        tares = resolve(ta, aliases)
        intt = t_base("Int")
        if tares["k"] == "list":
            if subset3(ti, intt, aliases) == "no":
                raise type_mismatch(e["idx"], ti, intt, aliases,
                                    "list index must be Int")
            if subset3(ti, intt, aliases) == "unknown":
                e["idx"]["guard"] = intt
            return tares["elem"]
        if tares["k"] == "map":
            r = subset3(ti, tares["key"], aliases)
            if r == "no":
                raise type_mismatch(e["idx"], ti, tares["key"], aliases,
                                    "map key does not fit the key type")
            if r == "unknown":
                e["idx"]["guard"] = tares["key"]
            return union_node(tares["val"], t_none())
        raise type_mismatch(e["a"], ta, {"k": "list", "elem": t_any()}, aliases,
                            "only lists and maps can be indexed")
    if k == "field":
        ta = check_expr(e["a"], aliases, env, statics)
        tares = resolve(ta, aliases)
        if e["name"] == "len":
            if tares["k"] in ("list", "map") or (
                    tares["k"] == "base" and tares["name"] == "Text"):
                return t_base("Int")
            raise type_mismatch(e["a"], ta, {"k": "list", "elem": t_any()}, aliases,
                                "'len' needs a list, map or Text")
        if tares["k"] == "struct":
            for f, ft in tares["fields"]:
                if f == e["name"]:
                    return ft
            raise StaticError(
                f"struct has no field '{e['name']}'", e["line"], e.get("col", 1),
                len(e["name"]),
                note="fields: " + ", ".join(f for f, _ in tares["fields"]))
        raise type_mismatch(e["a"], ta, {"k": "struct", "fields": []}, aliases,
                            "field access needs a struct")
    if k == "ctor":
        if e["name"] not in aliases:
            raise StaticError(f"unknown type '{e['name']}' as constructor", e["line"],
                              e.get("col", 1), len(e["name"]),
                              help="define the struct first: Name = (field: Type, ...)")
        tdef = resolve(aliases[e["name"]], aliases)
        if tdef["k"] != "struct":
            raise StaticError(f"'{e['name']}' is not a struct type", e["line"],
                              e.get("col", 1), len(e["name"]))
        want = dict(tdef["fields"])
        seen = set()
        for fname, fexpr, line, col, ln in e["args"]:
            if fname in seen:
                statics.append(StaticError(f"duplicate field '{fname}'", line, col, ln))
                continue
            seen.add(fname)
            if fname not in want:
                statics.append(StaticError(
                    f"struct '{e['name']}' has no field '{fname}'", line, col, ln,
                    note="fields: " + ", ".join(want)))
                continue
            ft = check_expr(fexpr, aliases, env, statics)
            r = subset3(ft, want[fname], aliases)
            if r == "no":
                statics.append(type_mismatch(fexpr, ft, want[fname], aliases))
            elif r == "unknown":
                fexpr["guard"] = want[fname]
        for fname in want:
            if fname not in seen:
                raise StaticError(f"missing field '{fname}'", e["line"],
                                  e.get("col", 1), len(e["name"]),
                                  note="fields: " + ", ".join(want))
        return aliases[e["name"]]
    if k == "list":
        if not e["elems"]:
            return {"k": "list", "elem": t_never()}
        types = [check_expr(x, aliases, env, statics) for x in e["elems"]]
        u = types[0]
        for t in types[1:]:
            u = union_node(u, t)
        for x in e["elems"]:
            if subset3(x["ty"], u, aliases) == "unknown":
                x["guard"] = u
        return {"k": "list", "elem": u}
    if k == "map":
        if not e["pairs"]:
            return {"k": "map", "key": t_never(), "val": t_never()}
        kt = vt = None
        for kx, vx in e["pairs"]:
            tk = check_expr(kx, aliases, env, statics)
            tv = check_expr(vx, aliases, env, statics)
            kt = tk if kt is None else union_node(kt, tk)
            vt = tv if vt is None else union_node(vt, tv)
        for kx, vx in e["pairs"]:
            if subset3(kx["ty"], kt, aliases) == "unknown":
                kx["guard"] = kt
            if subset3(vx["ty"], vt, aliases) == "unknown":
                vx["guard"] = vt
        return {"k": "map", "key": kt, "val": vt}
    raise StaticError(f"cannot check expression '{k}'", e.get("line", 1),
                      e.get("col", 1), 1)


def check_bin(e, aliases, env, statics):
    op = e["op"]
    ta = check_expr(e["a"], aliases, env, statics)
    tb = check_expr(e["b"], aliases, env, statics)
    boolt = t_base("Bool")
    if op in ("and", "or"):
        if op == "or" and _has_none(ta, aliases) and not is_bool(ta, aliases):
            inner = strip_none(ta, aliases)
            r = subset3(tb, inner, aliases)
            if r == "yes":
                return inner
            # el respaldo no esta contenido: el resultado se ensancha a la union
            # (regla de union del RFC 0002, seccion 5; nunca puede fallar)
            return union_node(inner, tb)
        for side, node in ((ta, e["a"]), (tb, e["b"])):
            r = subset3(side, boolt, aliases)
            if r == "no":
                raise type_mismatch(node, side, boolt, aliases, f"'{op}' needs Bool")
            if r == "unknown":
                node["guard"] = boolt
        return boolt
    if op in ("==", "<>"):
        return boolt  # igualdad siempre permitida entre valores (el runtime decide)
    if op in ("<", "<=", ">", ">="):
        if subset3(ta, tb, aliases) == "no" and subset3(tb, ta, aliases) == "no":
            raise type_mismatch(e["b"], tb, ta, aliases,
                                "comparison between values that can never meet")
        return boolt
    if op in ("+", "-", "*", "/", "%"):
        if op == "+" and is_text(ta, aliases) and is_text(tb, aliases):
            return t_base("Text")
        if (is_realish(ta, aliases) or is_realish(tb, aliases)) and \
                is_numish(ta, aliases) and is_numish(tb, aliases):
            if is_real_only(ta, aliases) or is_real_only(tb, aliases) or \
                    (is_realish(ta, aliases) and is_realish(tb, aliases)):
                if not (is_intish(ta, aliases) and is_intish(tb, aliases)) or \
                        is_real_only(ta, aliases) or is_real_only(tb, aliases):
                    return t_base("Real")
        if is_intish(ta, aliases) and is_intish(tb, aliases):
            ia, ib = interval(ta, aliases), interval(tb, aliases)
            if ia and ib:
                res = _int_op_bounds(op, ia, ib)
                if res is not None:
                    return t_range(res[0], res[1])
            sa = choose_size(ta, aliases)
            sb = choose_size(tb, aliases)
            bits = max(sa[0], sb[0])
            if sa[4] and sb[4]:
                return t_range(0, (1 << bits) - 1)
            return t_range(-(1 << (bits - 1)), (1 << (bits - 1)) - 1)
        raise type_mismatch(e["b"], tb, ta, aliases,
                            f"'{op}' needs numbers or Text (+)")
    raise StaticError(f"unknown operator '{op}'", e.get("line", 1), e.get("col", 1), 1)


def _int_op_bounds(op, ia, ib):
    a0, a1 = ia
    b0, b1 = ib
    if op == "+":
        return (a0 + b0, a1 + b1)
    if op == "-":
        return (a0 - b1, a1 - b0)
    if op == "*":
        vals = [a0 * b0, a0 * b1, a1 * b0, a1 * b1]
        return (min(vals), max(vals))
    if op == "/":
        if b0 <= 0 <= b1:
            return None
        vals = []
        for a in (a0, a1):
            for b in (b0, b1):
                q = abs(a) // abs(b)
                vals.append(q if (a < 0) == (b < 0) else -q)
        return (min(vals), max(vals))
    if op == "%":
        if b0 <= 0 <= b1:
            return None
        m = max(abs(b0), abs(b1)) - 1
        return (-m, m)
    return None


def type_mismatch(node, got, want, aliases, note=None):
    if note is None:
        note = (f"{render(got, aliases, True)} and {render(want, aliases, True)} "
                f"share no value")
    return StaticError(
        f"{render(got, aliases, True)} cannot be a value of "
        f"{render(want, aliases, True)}",
        node.get("line", 1), node.get("col", 1), 1, note=note)


def is_bool(t, aliases):
    t = resolve(t, aliases)
    return t["k"] == "base" and t["name"] == "Bool"


def is_text(t, aliases):
    t = resolve(t, aliases)
    return t["k"] == "base" and t["name"] == "Text"


def is_intish(t, aliases):
    t = resolve(t, aliases)
    if t["k"] == "range":
        return True
    if t["k"] == "base" and t["name"] == "Int":
        return True
    if t["k"] == "where":
        return is_intish(t["base"], aliases)
    if t["k"] == "union":
        return is_intish(t["a"], aliases) and is_intish(t["b"], aliases)
    if t["k"] == "none":
        return True
    if t["k"] == "name":
        return False
    return False


def is_real_only(t, aliases):
    t = resolve(t, aliases)
    return t["k"] == "base" and t["name"] == "Real"


def is_realish(t, aliases):
    t = resolve(t, aliases)
    if t["k"] == "base" and t["name"] in ("Real", "Int"):
        return True
    if t["k"] == "range":
        return True
    if t["k"] == "where":
        return is_realish(t["base"], aliases)
    return False


def is_numish(t, aliases):
    return is_realish(t, aliases)


def _has_none(t, aliases):
    t = resolve(t, aliases)
    if t["k"] == "none":
        return True
    if t["k"] == "union":
        return _has_none(t["a"], aliases) or _has_none(t["b"], aliases)
    return False


def strip_none(t, aliases):
    t = resolve(t, aliases)
    if t["k"] == "none":
        return t_never()
    if t["k"] == "union":
        if _has_none(t["a"], aliases):
            return union_node(strip_none(t["a"], aliases), t["b"])
        return union_node(t["a"], strip_none(t["b"], aliases))
    return t


# ---------------------------------------------------------------- evaluacion (seccion 6)

def eval_node(e, env, aliases):
    """Evalua y aplica la guarda central del nodo (contexto Check del RFC)."""
    v, _t = _eval_inner(e, env, aliases)
    if "guard" in e and not fit_in(v, e["guard"], aliases):
        raise RuntimeFail(
            f"value {fmt(v)} does not fit {render(e['guard'], aliases, True)} "
            f"(line {e.get('line', 1)})")
    return v, e.get("ty")


def _eval_inner(e, env, aliases):
    k = e["k"]
    if k == "lit":
        return e["v"], e.get("ty")
    if k == "var":
        if e["name"] in env:
            return env[e["name"]], None
        if e["name"] in ATOMS:
            return Atom(e["name"]), None
        raise RuntimeFail(f"unknown name '{e['name']}' (line {e.get('line', 1)})")
    if k == "un":
        v, _ = eval_node(e["a"], env, aliases)
        return (not v), None
    if k == "neg":
        v, _ = eval_node(e["a"], env, aliases)
        return (-v), None
    if k == "bin":
        return eval_bin(e, env, aliases)
    if k == "in":
        v, _ = eval_node(e["a"], env, aliases)
        return (fit_in(v, e["type"], aliases)), None
    if k == "index":
        coll, _ = eval_node(e["a"], env, aliases)
        idx, _ = eval_node(e["idx"], env, aliases)
        if isinstance(coll, list):
            if not isinstance(idx, int) or isinstance(idx, bool):
                raise RuntimeFail(
                    f"list index must be Int, got {fmt(idx)} "
                    f"(line {e.get('line', 1)})")
            n = len(coll)
            real = idx if idx >= 0 else n + idx
            if real < 0 or real >= n:
                raise RuntimeFail(
                    f"index {idx} out of range for list of length {n} "
                    f"(line {e.get('line', 1)})")
            return coll[real], None
        if idx in coll:
            return coll[idx], None
        return NONE_VALUE, None
    if k == "field":
        base, _ = eval_node(e["a"], env, aliases)
        if e["name"] == "len":
            return len(base), None
        return base.fields[e["name"]], None
    if k == "ctor":
        fields = {}
        for fname, fexpr, _line, _col, _ln in e["args"]:
            v, _ = eval_node(fexpr, env, aliases)
            fields[fname] = v
        return StructVal(e["name"], fields), None
    if k == "list":
        return [eval_node(x, env, aliases)[0] for x in e["elems"]], None
    if k == "map":
        out = {}
        for kx, vx in e["pairs"]:
            kv, _ = eval_node(kx, env, aliases)
            vv, _ = eval_node(vx, env, aliases)
            try:
                out[kv] = vv
            except TypeError:
                raise RuntimeFail(
                    f"map key {fmt(kv)} is not hashable (line {kx.get('line', 1)})")
        return out, None
    raise RuntimeFail(f"cannot evaluate '{k}' (line {e.get('line', 1)})")


def eval_bin(e, env, aliases):
    op = e["op"]
    av, _ = eval_node(e["a"], env, aliases)
    bv, _ = eval_node(e["b"], env, aliases)
    line = e.get("line", 1)
    if op == "and":
        return (bool(av) and bool(bv)), None
    if op == "or":
        if av is not NONE_VALUE and not (isinstance(av, bool) and
                                         isinstance(bv, bool)):
            # modo respaldo: si a no es none, se queda con a
            if _has_none(e.get("ty") or {"k": "none"}, aliases) or \
                    not isinstance(av, bool):
                if not isinstance(av, bool) or not isinstance(bv, bool):
                    return av, None
        if isinstance(av, bool) and isinstance(bv, bool):
            return (av or bv), None
        if av is NONE_VALUE:
            return bv, None
        return av, None
    if op == "==":
        return _eq(av, bv), None
    if op == "<>":
        return (not _eq(av, bv)), None
    if op in ("<", "<=", ">", ">="):
        try:
            if op == "<":
                return av < bv, None
            if op == "<=":
                return av <= bv, None
            if op == ">":
                return av > bv, None
            return av >= bv, None
        except TypeError:
            raise RuntimeFail(
                f"cannot compare {type_name(av)} with {type_name(bv)} (line {line})")
    if op == "+" and isinstance(av, str) and isinstance(bv, str):
        return av + bv, None
    real = isinstance(av, float) or isinstance(bv, float)
    if real:
        try:
            if op == "+":
                r = av + bv
            elif op == "-":
                r = av - bv
            elif op == "*":
                r = av * bv
            elif op == "/":
                if bv == 0:
                    if av == 0:
                        return float("nan"), None
                    return (float("inf") if av > 0 else float("-inf")), None
                r = av / bv
            else:
                if bv == 0:
                    raise RuntimeFail(f"division by zero (line {line})")
                r = av % bv
            return r, None
        except OverflowError:
            sign = 1
            return float("inf") * sign, None
        except ZeroDivisionError:
            raise RuntimeFail(f"division by zero (line {line})")
    try:
        if op == "+":
            r = av + bv
        elif op == "-":
            r = av - bv
        elif op == "*":
            r = av * bv
        elif op == "/":
            if bv == 0:
                raise RuntimeFail(f"division by zero (line {line})")
            r = -(abs(av) // abs(bv)) if (av < 0) != (bv < 0) else av // bv
        else:
            if bv == 0:
                raise RuntimeFail(f"division by zero (line {line})")
            r = av % bv
    except TypeError:
        raise RuntimeFail(
            f"'{op}' needs numbers, got {type_name(av)} and {type_name(bv)} "
            f"(line {line})")
    ta = e["a"].get("ty")
    tb = e["b"].get("ty")
    sa = choose_size(ta, aliases) if ta else SIZES[6]
    sb = choose_size(tb, aliases) if tb else SIZES[6]
    bits = max(sa[0], sb[0])
    rsize = None
    if sa[4] and sb[4]:
        for s in SIZES:
            if s[0] == bits and s[4]:
                rsize = s
                break
    else:
        for s in SIZES:
            if s[0] == bits and not s[4]:
                rsize = s
                break
    if rsize is None:
        rsize = SIZES[6]
    if not (rsize[2] <= r <= rsize[3]):
        raise RuntimeFail(
            f"overflow: {fmt(av)} {op} {fmt(bv)} does not fit {rsize[1]} "
            f"(line {line})")
    return r, None


def _eq(a, b):
    if isinstance(a, bool) != isinstance(b, bool):
        return False
    if a is NONE_VALUE or b is NONE_VALUE:
        return a is b
    if isinstance(a, (Atom, StructVal)) or isinstance(b, (Atom, StructVal)):
        return a == b
    if isinstance(a, float) or isinstance(b, float):
        try:
            return float(a) == float(b)
        except (TypeError, ValueError):
            return False
    return a == b


def type_name(v):
    if v is NONE_VALUE:
        return "none"
    if isinstance(v, bool):
        return "Bool"
    if isinstance(v, int):
        return "Int"
    if isinstance(v, float):
        return "Real"
    if isinstance(v, str):
        return "Text"
    if isinstance(v, bytes):
        return "Bytes"
    if isinstance(v, list):
        return "list"
    if isinstance(v, dict):
        return "map"
    if isinstance(v, Atom):
        return v.name
    if isinstance(v, StructVal):
        return v.typename
    return str(type(v))


def fmt(v):
    if v is NONE_VALUE:
        return "none"
    if isinstance(v, bool):
        return "true" if v else "false"
    if isinstance(v, float):
        if v != v:
            return "nan"
        if v == float("inf"):
            return "inf"
        if v == float("-inf"):
            return "-inf"
        return repr(v)
    if isinstance(v, str):
        return '"' + v.replace("\\", "\\\\").replace('"', '\\"').replace("\n", "\\n") + '"'
    if isinstance(v, bytes):
        return "b\"" + "".join(
            chr(c) if 32 <= c < 127 and c not in (34, 92) else f"\\x{c:02x}"
            for c in v) + '"'
    if isinstance(v, list):
        return "[" + ", ".join(fmt(x) for x in v) + "]"
    if isinstance(v, dict):
        return "[" + ", ".join(f"{fmt(k)}: {fmt(val)}" for k, val in v.items()) + "]"
    if isinstance(v, Atom):
        return v.name
    if isinstance(v, StructVal):
        inner = ", ".join(f"{f}: {fmt(val)}" for f, val in v.fields.items())
        return f"{v.typename}({inner})"
    return str(v)


# ---------------------------------------------------------------- errores estaticos (seccion 8)

def render_static(err, filename, src_lines):
    out = [f"error: {err.msg}", f"  --> {filename}:{err.line}:{err.col}", "   |"]
    if 1 <= err.line <= len(src_lines):
        src = src_lines[err.line - 1]
        out.append(f"{err.line:>3} | {src}")
        pad = " " * (err.col - 1)
        out.append(f"   | {pad}{'^' * max(1, err.length)}")
    if err.note:
        out.append(f"   = note: {err.note}")
    if err.help:
        out.append(f"   = help: {err.help}")
    return "\n".join(out)


# ---------------------------------------------------------------- programa completo

ATOMS = set()


def collect_atoms(aliases):
    found = set()
    seen = set()

    def walk(t):
        if not isinstance(t, dict):
            return
        i = id(t)
        if i in seen:
            return
        seen.add(i)
        k = t.get("k")
        if k == "name":
            if t["name"] in aliases:
                walk(aliases[t["name"]])
            else:
                found.add(t["name"])
            return
        if k == "union":
            walk(t["a"])
            walk(t["b"])
            return
        for field in ("base", "elem", "key", "val", "ret", "a", "b"):
            if field in t and isinstance(t[field], dict):
                walk(t[field])
        for _f, ft in t.get("fields", []):
            walk(ft)
        for arg in t.get("args", []):
            walk(arg)

    for t in list(aliases.values()):
        walk(t)
    return found


def run_source(src, filename="program.tino"):
    global ATOMS
    if isinstance(src, bytes):
        try:
            src = src.decode("utf-8")
        except UnicodeDecodeError as ex:
            line = src[:ex.start].count(b"\n") + 1
            nl = src.rfind(b"\n", 0, ex.start)
            col = ex.start - nl
            disp = src.decode("utf-8", errors="replace").split("\n")
            err = StaticError(
                "source is not valid UTF-8", line, col, 1,
                note=f"invalid byte 0x{src[ex.start]:02x}",
                help="Tino source must be UTF-8 encoded (RFC 0002, section 2)")
            return [], [render_static(err, filename, disp)], [], 2
    src_lines = src.split("\n")
    statics = []
    items = []
    try:
        toks = tokenize(src)
        items = Parser(toks).parse_program()
    except StaticError as e:
        statics.append(e)

    aliases = {}
    # pase 1: registrar todos los nombres de tipo (permite referencias hacia adelante)
    for it in items:
        if it["k"] == "decl":
            if it["name"] in aliases:
                statics.append(StaticError(
                    f"type '{it['name']}' is already defined", it["line"],
                    it.get("col", 1), len(it["name"])))
                continue
            aliases[it["name"]] = it["type"]

    # pase 2: atomos de variantes (los nombres que nunca se definieron)
    ATOMS = collect_atoms(aliases)

    # pase 3: validar los tipos declarados (y sus predicados where)
    for it in items:
        if it["k"] == "decl":
            try:
                check_type(it["type"], aliases, statics)
            except StaticError as e:
                statics.append(e)

    # pase 4: chequear las expresiones
    exprs = []
    for it in items:
        if it["k"] != "decl":
            try:
                it["ty"] = check_expr(it, aliases, {}, statics)
                exprs.append(it)
            except StaticError as e:
                statics.append(e)

    if statics:
        rendered = [render_static(e, filename, src_lines) for e in statics]
        return [], rendered, [], 2

    results = []
    try:
        for e in exprs:
            v, _ = eval_node(e, {}, aliases)
            results.append(fmt(v))
    except RuntimeFail as ex:
        return results, [], [f"error: {ex.body}"], 1
    return results, [], [], 0


def main(argv):
    if len(argv) < 2:
        print("usage: tino_spec.py <file.tino>", file=sys.stderr)
        return 2
    path = argv[1]
    with open(path, "rb") as fh:
        src = fh.read()
    results, statics, runtime_errs, code = run_source(src, path)
    for s in statics:
        print(s, file=sys.stderr)
    for r in runtime_errs:
        print(r, file=sys.stderr)
    for line in results:
        print(line)
    return code


if __name__ == "__main__":
    sys.exit(main(sys.argv))
