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
import hashlib
import os
import sys
import threading
from collections import deque

# el limite de 1000 llamadas del RFC 0003 se mide en llamadas de Tino;
# cada una ocupa varios cuadros de Python, asi que se amplia el propio
# interprete para que nunca truene antes que el contador del lenguaje
sys.setrecursionlimit(50000)

# ---------------------------------------------------------------- palabras

RESERVED = {
    # las 16 palabras del RFC 0001 §3 (0002 §1): se reservan aunque el
    # fragmento 0002 no las use todavía — llegan con el RFC 0003
    "if", "else", "each", "in", "while", "loop", "return", "stop", "skip",
    "change", "cases", "other", "where", "not", "and", "or",
    # RFC 0005: contratos
    "requires", "ensures", "result", "old",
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

CONC_BUILTINS = frozenset(("spawn", "channel", "send", "recv",
                           "shared", "permit", "reclaim", "get",
                           "set"))
# RFC 0008: palabras de biblioteca = concurrencia (0007) + biblioteca
# general (push/read/save/text), mismas reglas de sombreado.
LIB_BUILTINS = CONC_BUILTINS | {"push", "read", "save", "text"}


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


# Contexto del archivo que se esta analizando/chequeando, para que los
# errores de varios archivos (RFC 0008) se lean con su ruta y sus lineas.
_ERR_FILE = None
_ERR_LINES = None
_FILE_LINES = {}


def _err_set(display, text):
    global _ERR_FILE, _ERR_LINES
    _ERR_FILE = display
    _ERR_LINES = _FILE_LINES.get(display)
    if _ERR_LINES is None and text is not None:
        _ERR_LINES = text.split("\n")
        _FILE_LINES[display] = _ERR_LINES


def _err_context(node):
    global _ERR_FILE, _ERR_LINES
    f = node.get("file") if isinstance(node, dict) else None
    _ERR_FILE = f
    _ERR_LINES = _FILE_LINES.get(f) if f else None


class StaticError(Exception):
    def __init__(self, msg, line, col, length=1, note=None, help=None):
        super().__init__(msg)
        self.msg, self.line, self.col, self.length = msg, line, col, length
        self.note, self.help = note, help
        self.file = _ERR_FILE
        self.src_lines = _ERR_LINES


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
    indents = [0]      # pila de sangrias (RFC 0003, bloques)
    bracket = 0        # profundidad de ( y [ : dentro, las lineas continuan
    two_char = {"==", "<=", ">=", "<>", ".."}
    one_char = "+-*/%()[]|&:,.<>="
    while i < n:
        c = src[i]
        if c == "\n":
            if bracket == 0:
                toks.append(("nl", "\n", line, col))
            i += 1
            line += 1
            col = 1
            if bracket == 0:
                # la siguiente linea con contenido manda su indentacion
                p = i
                scan_line = line
                indent = None
                while p < n:
                    q = p
                    while q < n and src[q] == " ":
                        q += 1
                    if q < n and src[q] == "\t":
                        raise StaticError(
                            "tabs are not allowed for indentation",
                            scan_line, q - p + 1, 1,
                            help="use spaces for indentation")
                    if q >= n:
                        break
                    if src[q] == "\n":
                        p = q + 1
                        scan_line += 1
                        continue
                    if src[q] == "#":
                        while q < n and src[q] != "\n":
                            q += 1
                        if q < n:
                            p = q + 1
                            scan_line += 1
                        continue
                    indent = q - p
                    break
                if indent is not None:
                    top = indents[-1]
                    if indent > top:
                        indents.append(indent)
                        toks.append(("indent", None, scan_line, 1))
                    elif indent < top:
                        while indents[-1] > indent:
                            indents.pop()
                            toks.append(("dedent", None, scan_line, 1))
                        if indents[-1] != indent:
                            raise StaticError(
                                "inconsistent indentation", scan_line, 1, 1,
                                help="align the block with its header")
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
                        if len(h) != 2 or any(
                                c not in "0123456789abcdefABCDEF" for c in h):
                            raise StaticError("bad escape", line, col, 2)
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
            if c in "([":
                bracket += 1
            elif c in ")]":
                bracket = max(0, bracket - 1)
            toks.append(("op", c, line, col))
            i += 1
            col += 1
            continue
        raise StaticError(f"unknown symbol '{c}'", line, col, 1)
    while len(indents) > 1:
        indents.pop()
        toks.append(("dedent", None, line, col))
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
        self.in_contract = False
        self._depth = 0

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
            if t[0] == "dedent":
                raise StaticError("unexpected dedent", t[2], t[3], 1)
            if t[0] == "indent":
                raise StaticError("unexpected indentation", t[2], t[3], 1)
            if t[0] == "id" and t[1] == "use" and self.peek(1)[0] == "text":
                utok = self.next()
                ptok = self.next()
                items.append(_node("use", utok[2], path=ptok[1],
                                   col=utok[3]))
                self.expect_end()
            elif t[0] == "id" and t[1] == "extern" \
                    and self.peek(1)[0] == "text":
                items.append(self.parse_extern())
            elif (t[0] == "id" and self.peek(1)[0] == "op"
                    and self.peek(1)[1] == "(" and self._fundef_ahead()):
                items.append(self.parse_fundef())
            elif (t[0] == "id" and t[1] == "return"
                    and not (self.peek(1)[0] == "op"
                             and self.peek(1)[1] in ("=", ":"))):
                raise StaticError("'return' outside of a function", t[2], t[3],
                                  6)
            elif (t[0] == "id" and t[1] in ("stop", "skip")
                    and not (self.peek(1)[0] == "op"
                             and self.peek(1)[1] in ("=", ":"))):
                raise StaticError(f"'{t[1]}' outside of a loop", t[2], t[3],
                                  len(t[1]))
            elif (t[0] == "id" and self.peek(1)[0] == "op"
                    and self.peek(1)[1] == ":"):
                raise StaticError(
                    "variable declaration outside of a function", t[2], t[3],
                    len(t[1]),
                    help="declare it inside 'main' or another function")
            elif t[0] == "id" and self.peek(1)[0] == "op" and self.peek(1)[1] == "=":
                name_tok = self.next()
                self.next()  # '='
                if name_tok[1] in RESERVED:
                    raise StaticError(f"'{name_tok[1]}' is a reserved name",
                                      name_tok[2], name_tok[3], len(name_tok[1]),
                                      note="prelude names cannot be redefined "
                                           "(RFC 0002, section 1)",
                                      help="choose another name")
                if not self._type_ahead():
                    raise StaticError(
                        "variable declaration outside of a function",
                        name_tok[2], name_tok[3], len(name_tok[1]),
                        help="declare it inside 'main' or another function")
                ty = self.parse_type()
                items.append(_node("decl", name_tok[2], name=name_tok[1], type=ty,
                                   col=name_tok[3]))
                self.expect_end()
            else:
                items.append(self.parse_expr())
                self.expect_end()
            self.skip_nls()
        return items

    def _type_ahead(self):
        """True si lo que sigue a '=' puede empezar un tipo (0002)."""
        t = self.peek()
        if t[0] == "id":
            return True
        if t[0] == "op" and t[1] in ("[", "("):
            return True
        if t[0] == "int" and self.peek(1)[0] == "op" and self.peek(1)[1] == "..":
            return True
        return False

    def _fundef_ahead(self):
        """La posicion esta en 'id' y peek(1) es '(': ¿sigue forma de
        fundef (params) [: tipo] nl indent? (RFC 0003, seccion 2)."""
        p = self.pos + 2          # primer token dentro de '('
        depth = 1
        while p < len(self.toks):
            t = self.toks[p]
            if t[0] == "eof":
                return False
            if t[0] == "op" and t[1] == "(":
                depth += 1
            elif t[0] == "op" and t[1] == ")":
                depth -= 1
                if depth == 0:
                    break
            p += 1
        else:
            return False
        p += 1                    # despues del ')' que cierra
        if p < len(self.toks) and self.toks[p][0] == "op" \
                and self.toks[p][1] == ":":
            while p < len(self.toks) and self.toks[p][0] != "nl":
                p += 1
        if p >= len(self.toks) or self.toks[p][0] != "nl":
            return False
        p += 1
        return p < len(self.toks) and self.toks[p][0] == "indent"

    def parse_fundef(self):
        name_tok = self.next()          # id
        if name_tok[1] in RESERVED:
            raise StaticError(f"'{name_tok[1]}' is a reserved name",
                              name_tok[2], name_tok[3], len(name_tok[1]),
                              note="prelude names cannot be redefined "
                                   "(RFC 0002, section 1)",
                              help="choose another name")
        self.expect_op("(")
        params = self.parse_params()
        ret = None
        if self.peek()[0] == "op" and self.peek()[1] == ":":
            self.next()
            ret = self.parse_type()
        t = self.next()
        if t[0] != "nl":
            raise StaticError("expected end of line after function header",
                              t[2], t[3], 1)
        ind = self.next()
        if ind[0] != "indent":
            raise StaticError("expected an indented block after function header",
                              ind[2], ind[3], 1)
        reqs = []
        enss = []
        while self.peek()[0] == "id" \
                and self.peek()[1] in ("requires", "ensures"):
            kw = self.next()
            self.in_contract = True
            try:
                cexpr = self.parse_expr()
            finally:
                self.in_contract = False
            (reqs if kw[1] == "requires" else enss).append(cexpr)
            nt = self.next()
            if nt[0] != "nl":
                raise StaticError(
                    f"expected end of line after '{kw[1]}'", nt[2], nt[3], 1)
        body = self.parse_block()
        return _node("fundef", name_tok[2], name=name_tok[1], params=params,
                     ret=ret, body=body, col=name_tok[3],
                     requires=reqs, ensures=enss)

    def parse_extern(self):
        """Declaracion FFI (RFC 0009): extern "ruta" + firmas sangradas.

        Hasta que el ABI exista, el ensamblado de modulos la rechaza
        con error honesto; el nodo conserva ruta y firmas para ese
        frente."""
        kw = self.next()              # 'extern'
        ptok = self.next()            # ruta (Text)
        path = ptok[1]
        t = self.next()
        if t[0] != "nl":
            raise StaticError(
                "expected end of line after 'extern' declaration",
                t[2], t[3], 1)
        ind = self.next()
        if ind[0] != "indent":
            raise StaticError(
                "expected an indented block after 'extern' declaration",
                ind[2], ind[3], 1)
        sigs = []
        while True:
            self.skip_nls()
            if self.peek()[0] in ("dedent", "eof"):
                break
            ntok = self.next()
            if ntok[0] != "id":
                raise StaticError(
                    "expected function name in 'extern' declaration",
                    ntok[2], ntok[3], 1)
            if ntok[1] in RESERVED:
                raise StaticError(
                    f"'{ntok[1]}' is a reserved name",
                    ntok[2], ntok[3], len(ntok[1]),
                    note="prelude names cannot be redefined "
                         "(RFC 0002, section 1)",
                    help="choose another name")
            self.expect_op("(")
            params = self.parse_params()
            ret = None
            if self.peek()[0] == "op" and self.peek()[1] == ":":
                self.next()
                ret = self.parse_type()
            sigs.append(_node("sig", ntok[2], name=ntok[1],
                              params=params, ret=ret, col=ntok[3]))
            nt = self.next()
            if nt[0] != "nl":
                raise StaticError(
                    "expected end of line after 'extern' signature",
                    nt[2], nt[3], 1)
        if self.peek()[0] == "dedent":
            self.next()
        return _node("extern", kw[2], path=path, sigs=sigs, col=kw[3])

    def parse_params(self):
        params = []
        if self.peek()[0] == "op" and self.peek()[1] == ")":
            self.next()
            return params
        while True:
            change = False
            t = self.peek()
            if t[0] == "id" and t[1] == "change":
                self.next()
                change = True
            nt = self.next()
            if nt[0] != "id":
                raise StaticError("expected parameter name", nt[2], nt[3], 1)
            if nt[1] in RESERVED:
                raise StaticError(f"'{nt[1]}' is a reserved name", nt[2], nt[3],
                                  len(nt[1]),
                                  note="prelude names cannot be redefined "
                                       "(RFC 0002, section 1)",
                                  help="choose another name")
            self.expect_op(":")
            ty = self.parse_type()
            params.append({"name": nt[1], "type": ty, "change": change,
                           "line": nt[2], "col": nt[3], "len": len(nt[1])})
            if self.peek()[0] == "op" and self.peek()[1] == ",":
                self.next()
                continue
            break
        self.expect_op(")")
        return params

    def parse_block(self):
        stmts = []
        while True:
            self.skip_nls()
            if self.peek()[0] in ("dedent", "eof"):
                break
            st = self.parse_stmt()
            stmts.append(st)
            # fin de sentencia: nl propio, dedent de cierre, o — si la
            # sentencia era multiliena — el nl que ya consumio su
            # estructura anidada (bloques, literales de funcion)
            nt = self.peek()
            if nt[0] == "nl":
                self.next()
            elif nt[0] in ("dedent", "eof"):
                pass
            elif nt[2] > st.get("line", 0):
                pass
            else:
                raise StaticError(
                    f"expected end of line, found {show_tok(nt)}",
                    nt[2], nt[3], 1)
        if self.peek()[0] == "dedent":
            self.next()
        if not stmts:
            raise StaticError("expected at least one statement in the block",
                              self.peek()[2], self.peek()[3], 1)
        return stmts

    def _expect_body(self, header):
        t = self.next()
        if t[0] != "nl":
            raise StaticError(f"expected end of line after '{header}'",
                              t[2], t[3], 1)
        ind = self.next()
        if ind[0] != "indent":
            raise StaticError(f"expected an indented block after '{header}'",
                              ind[2], ind[3], 1)
        return self.parse_block()

    def parse_stmt(self):
        t = self.peek()
        if t[0] == "id":
            w = t[1]
            if w == "if":
                return self.parse_if(is_expr=False)
            if w == "each":
                return self.parse_each()
            if w == "while":
                return self.parse_while()
            if w == "loop":
                self.next()
                body = self._expect_body("loop")
                return _node("loop", t[2], body=body, col=t[3])
            if w in ("stop", "skip"):
                self.next()
                return _node(w, t[2], col=t[3])
            if w == "return":
                self.next()
                if self.peek()[0] in ("nl", "dedent", "eof"):
                    e = _node("lit", t[2], v=NONE_VALUE, col=t[3])
                else:
                    e = self.parse_expr()
                return _node("return", t[2], e=e, col=t[3])
            if w == "cases":
                return self.parse_cases()
            if w in ("requires", "ensures"):
                raise StaticError(
                    f"'{w}' must come right after a function header",
                    t[2], t[3], len(w),
                    help="contracts cannot appear in a body, and anonymous "
                         "functions cannot have contracts")
            if w == "use" and self.peek(1)[0] == "text":
                raise StaticError(
                    "'use' only at top level", t[2], t[3], 3,
                    help="move the 'use' to the top of the file")
            if w == "extern" and self.peek(1)[0] == "text":
                raise StaticError(
                    "'extern' only at top level", t[2], t[3], 6,
                    help="move the 'extern' to the top of the file")
            if w == "spawn" and (self.peek(1)[0] == "id" or
                                 (self.peek(1)[0] == "op"
                                  and self.peek(1)[1] == "(")):
                _sv = self.pos
                self.next()  # 'spawn'
                if self.peek()[0] == "id":
                    e = self.parse_expr()
                    return _node("spawn", t[2], e=e, col=t[3])
                try:
                    e = self.parse_expr()
                except StaticError:
                    self.pos = _sv
                    e = None
                if e is not None and (
                        (e["k"] == "call" and e["f"]["k"] == "fnlit")
                        or e["k"] == "fnlit"):
                    return _node("spawn", t[2], e=e, col=t[3])
                self.pos = _sv
            if self.peek(1)[0] == "op" and self.peek(1)[1] == ":":
                name_tok = self.next()
                self.next()  # ':'
                if name_tok[1] in RESERVED:
                    raise StaticError(f"'{name_tok[1]}' is a reserved name",
                                      name_tok[2], name_tok[3],
                                      len(name_tok[1]),
                                      note="prelude names cannot be redefined "
                                           "(RFC 0002, section 1)",
                                      help="choose another name")
                ty = self.parse_type()
                self.expect_op("=")
                init = self.parse_expr()
                return _node("vardecl", name_tok[2], name=name_tok[1], type=ty,
                             init=init, col=name_tok[3])
            # asignacion con camino (RFC 0004, seccion 2):
            #   NAME ('.' NAME | '[' expr ']')* '=' expr
            # si no hay '=' tras el camino, se retrocede y se parsea
            # la linea como expresion (los caminos de solo lectura).
            if (self.peek(1)[0] == "op"
                    and self.peek(1)[1] in ("=", ".", "[")):
                save = self.pos
                name_tok = self.next()
                target = _node("var", name_tok[2], name=name_tok[1],
                               col=name_tok[3])
                walked = True
                while True:
                    t = self.peek()
                    if t[0] == "op" and t[1] == ".":
                        self.next()
                        ft = self.next()
                        if ft[0] != "id":
                            walked = False
                            break
                        target = _node("field", target["line"], obj=target,
                                       name=ft[1], col=ft[3])
                    elif t[0] == "op" and t[1] == "[":
                        self.next()
                        idx = self.parse_expr()
                        self.expect_op("]")
                        target = _node("index", target["line"], obj=target,
                                       index=idx, col=t[3])
                    else:
                        break
                if (walked and self.peek()[0] == "op"
                        and self.peek()[1] == "="):
                    self.next()  # '='
                    if (target["k"] == "var"
                            and target["name"] in RESERVED):
                        raise StaticError(
                            f"'{target['name']}' is a reserved name",
                            target["line"], target["col"],
                            len(target["name"]),
                            note="prelude names cannot be redefined "
                                 "(RFC 0002, section 1)",
                            help="choose another name")
                    init = self.parse_expr()
                    return _node("assign", target["line"], target=target,
                                 init=init, col=target["col"])
                self.pos = save  # no es asignacion: se reanuda como expr
            if (self.peek(1)[0] == "op" and self.peek(1)[1] == "("
                    and self._fundef_ahead()):
                raise StaticError(
                    "nested function declarations are not allowed", t[2], t[3],
                    len(t[1]), help="move the function to the top level")
        e = self.parse_expr()
        if self.peek()[0] == "op" and self.peek()[1] == "=":
            eq = self.peek()
            ecol = e.get("col", 1)
            width = max(1, (eq[3] - ecol + 1) if eq[2] == e.get("line") else 1)
            raise StaticError(
                "invalid assignment target", e.get("line", t[2]), ecol, width,
                help="assign to a variable, a field like 'p.x', or an index "
                     "like 'xs[i]'")
        return _node("exprstmt", t[2], e=e)

    def parse_if(self, is_expr):
        if_tok = self.next()            # 'if'
        cond = self.parse_expr()
        t = self.next()
        if t[0] != "nl":
            raise StaticError("expected end of line after 'if'", t[2], t[3], 1)
        ind = self.next()
        if ind[0] != "indent":
            raise StaticError("expected an indented block under 'if'",
                              ind[2], ind[3], 1)
        then_body = self.parse_block()
        else_body = None
        if self.peek()[0] == "id" and self.peek()[1] == "else":
            self.next()
            t2 = self.next()
            if t2[0] != "nl":
                raise StaticError("expected end of line after 'else'",
                                  t2[2], t2[3], 1)
            ind2 = self.next()
            if ind2[0] != "indent":
                raise StaticError("expected an indented block under 'else'",
                                  ind2[2], ind2[3], 1)
            else_body = self.parse_block()
        elif is_expr:
            raise StaticError(
                "an 'if' used as a value needs an 'else' branch",
                if_tok[2], if_tok[3], 2,
                help="add an 'else' branch with the other value")
        return _node("if", if_tok[2], cond=cond, then=then_body,
                     else_=else_body, is_expr=is_expr, col=if_tok[3])

    def parse_each(self):
        t = self.next()                  # 'each'
        v = self.next()
        if v[0] != "id":
            raise StaticError("expected a loop variable after 'each'",
                              v[2], v[3], 1)
        if v[1] in RESERVED:
            raise StaticError(f"'{v[1]}' is a reserved name", v[2], v[3],
                              len(v[1]),
                              note="prelude names cannot be redefined "
                                   "(RFC 0002, section 1)",
                              help="choose another name")
        it = self.next()
        if not (it[0] == "id" and it[1] == "in"):
            raise StaticError("expected 'in' after the loop variable",
                              it[2], it[3], 2 if it[0] == "id" else 1)
        seq = self.parse_expr()
        body = self._expect_body("each")
        return _node("each", t[2], var=v[1], var_line=v[2], var_col=v[3],
                     seq=seq, body=body, col=t[3])

    def parse_while(self):
        t = self.next()                  # 'while'
        cond = self.parse_expr()
        body = self._expect_body("while")
        return _node("while", t[2], cond=cond, body=body, col=t[3])

    def parse_cases(self):
        t = self.next()                  # 'cases'
        scrut = self.parse_expr()
        body_t = self.next()
        if body_t[0] != "nl":
            raise StaticError("expected end of line after 'cases'",
                              body_t[2], body_t[3], 1)
        ind = self.next()
        if ind[0] != "indent":
            raise StaticError("expected an indented block under 'cases'",
                              ind[2], ind[3], 1)
        arms = []
        other = None
        while True:
            self.skip_nls()
            if self.peek()[0] in ("dedent", "eof"):
                break
            pt = self.peek()
            if pt[0] == "id" and pt[1] == "other":
                self.next()
                t_o = self.next()
                if t_o[0] != "nl":
                    raise StaticError("expected end of line after 'other'",
                                      t_o[2], t_o[3], 1)
                ind_o = self.next()
                if ind_o[0] != "indent":
                    raise StaticError(
                        "expected an indented block under 'other'",
                        ind_o[2], ind_o[3], 1)
                other = self.parse_block()
                self.skip_nls()
                break
            pat = self.parse_expr()
            self.expect_end()
            pind = self.next()
            if pind[0] != "indent":
                raise StaticError("expected an indented block under the case",
                                  pind[2], pind[3], 1)
            ablock = self.parse_block()
            arms.append({"pat": pat, "body": ablock})
        if self.peek()[0] == "dedent":
            self.next()
        if not arms and other is None:
            raise StaticError("expected at least one case", t[2], t[3], 1)
        return _node("cases", t[2], scrut=scrut, arms=arms, other=other,
                     col=t[3])

    def expect_end(self):
        t = self.next()
        if t[0] in ("nl", "eof"):
            return
        raise StaticError(f"expected end of line, found {show_tok(t)}", t[2], t[3],
                          len(str(t[1])) if t[1] is not None else 1)

    # ---------------- tipos

    def parse_type(self):
        self._depth += 1
        if self._depth > 1000:
            t = self.peek()
            raise StaticError("type too deeply nested", t[2], t[3], 1)
        try:
            return self._parse_type()
        finally:
            self._depth -= 1

    def _parse_type(self):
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
            if t[1] in ("Chan", "Shared", "Permit") \
                    and self.peek()[0] == "op" and self.peek()[1] == "(":
                self.next()
                inner = self.parse_type()
                self.expect_op(")")
                return _node(t[1].lower(), t[2], elem=inner, col=t[3])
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
        self._depth += 1
        if self._depth > 1000:
            t = self.peek()
            raise StaticError("expression too deeply nested", t[2], t[3], 1)
        try:
            return self.parse_or()
        finally:
            self._depth -= 1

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
        self._depth += 1
        if self._depth > 1000:
            t = self.peek()
            raise StaticError("expression too deeply nested", t[2], t[3], 1)
        try:
            return self._parse_not()
        finally:
            self._depth -= 1

    def _parse_not(self):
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
        self._depth += 1
        if self._depth > 1000:
            t = self.peek()
            raise StaticError("expression too deeply nested", t[2], t[3], 1)
        try:
            return self._parse_unary()
        finally:
            self._depth -= 1

    def _parse_unary(self):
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
            elif t[0] == "op" and t[1] == "(":
                self.next()
                args = []
                if not (self.peek()[0] == "op" and self.peek()[1] == ")"):
                    while True:
                        ct = self.peek()
                        if ct[0] == "id" and ct[1] == "change":
                            chg = self.next()   # 'change'
                            nxt = self.peek()
                            if (nxt[0] != "id" or nxt[1] in RESERVED
                                    or (self.peek(1)[0] == "op"
                                        and self.peek(1)[1] in (".", "(", "["))):
                                raise StaticError(
                                    "'change' argument must be a variable",
                                    nxt[2], nxt[3], 1)
                            vt = self.next()
                            vnode = _node("var", vt[2], name=vt[1],
                                          col=vt[3])
                            vnode["change_arg"] = True
                            args.append(vnode)
                        else:
                            args.append(self.parse_expr())
                        if self.peek()[0] == "op" and self.peek()[1] == ",":
                            self.next()
                            continue
                        break
                self.expect_op(")")
                e = _node("call", t[2], f=e, args=args, col=t[3])
            else:
                break
        return e

    def parse_primary(self):
        t = self.peek()
        if t[0] == "id" and t[1] == "if":
            return self.parse_if(is_expr=True)
        t = self.next()
        if t[0] in ("int", "float", "text", "bytes"):
            return _node("lit", t[2], v=t[1], col=t[3])
        if t[0] == "id":
            if t[1] == "true" or t[1] == "false":
                return _node("lit", t[2], v=(t[1] == "true"), col=t[3])
            if t[1] == "none":
                return _node("lit", t[2], v=NONE_VALUE, col=t[3])
            if t[1] == "old" and self.in_contract:
                self.expect_op("(")
                nt = self.next()
                if nt[0] != "id":
                    raise StaticError(
                        "expected a parameter name after 'old('",
                        t[2], t[3], 3)
                self.expect_op(")")
                return _node("old", t[2], name=nt[1], col=t[3])
            if (self.peek()[0] == "op" and self.peek()[1] == "("
                    and self.peek(1)[0] == "id"
                    and self.peek(2)[0] == "op" and self.peek(2)[1] == ":"):
                self.next()  # '('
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
            if ((self.peek()[0] == "id" and self.peek(1)[0] == "op"
                 and self.peek(1)[1] == ":")
                    or (self.peek()[0] == "id"
                        and self.peek()[1] == "change"
                        and self.peek(1)[0] == "id"
                        and self.peek(2)[0] == "op"
                        and self.peek(2)[1] == ":")
                    or (self.peek()[0] == "op" and self.peek()[1] == ")"
                        and self.peek(1)[0] == "op"
                        and self.peek(1)[1] == ":")):
                # literal de funcion: (p: T, ...): R  nl  INDENT  bloque
                params = self.parse_params()
                self.expect_op(":")
                ret = self.parse_type()
                body = self._expect_body("function literal")
                return _node("fnlit", t[2], params=params, ret=ret,
                             body=body, col=t[3])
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
    if t[0] == "indent":
        return "indentation"
    if t[0] == "dedent":
        return "end of block"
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
    # T | T = T: sin esto, el elemento de [xs, xs] o de dos structs
    # iguales queda como union y el segundo paso del camino falla
    if a is b:
        return a
    try:
        if a == b:
            return a
    except RecursionError:
        pass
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
    if k in ("chan", "shared", "permit"):
        return f"{k.capitalize()}({render(t['elem'], aliases)})"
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
    if k == "func":
        return isinstance(value, (FunctionRef, Closure))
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
    if k == "chan":
        return isinstance(value, ChanVal) and all(
            fit_in(x, t["elem"], aliases) for x in list(value.queue))
    if k in ("shared", "permit"):
        return isinstance(value, CapVal) and fit_in(
            value.block.value, t["elem"], aliases)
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
    if a["k"] == "none":
        if b["k"] == "none":
            return "yes"
        if b["k"] == "union":
            return "unknown"
        return "no"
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
    if a["k"] == "chan" and b["k"] == "chan":
        if resolve(a["elem"], aliases)["k"] == "any":
            return "yes"
        return includes(a["elem"], b["elem"], aliases, _seen)
    if a["k"] in ("shared", "permit") and b["k"] == a["k"]:
        _r1 = includes(a["elem"], b["elem"], aliases, _seen)
        _r2 = includes(b["elem"], a["elem"], aliases, _seen)
        if _r1 == "yes" and _r2 == "yes":
            return "yes"
        if _r1 == "no" or _r2 == "no":
            return "no"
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
    if ga in ("chan", "shared", "permit") \
            or gb in ("chan", "shared", "permit"):
        return "yes" if ga != gb else "unknown"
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

def _type_is_linear(t, aliases):
    """RFC 0007: Shared/Permit lo son (tambien dentro de uniones/alias)."""
    t = resolve(t, aliases)
    k = t["k"]
    if k in ("shared", "permit"):
        return True
    if k == "union":
        return _type_is_linear(t["a"], aliases) \
            or _type_is_linear(t["b"], aliases)
    if k == "where":
        return _type_is_linear(t["base"], aliases)
    return False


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
    if k in ("chan", "shared", "permit"):
        check_type(t["elem"], aliases, statics)
        if k != "chan" and _type_is_linear(t["elem"], aliases):
            _w = "a shared block" if k == "shared" else "a permit"
            raise StaticError(
                f"linear value cannot be stored in {_w}",
                t["elem"].get("line", 1), t["elem"].get("col", 1), 1,
                help="a block holds plain values, not capabilities")
        return
    if k == "list":
        check_type(t["elem"], aliases, statics)
        if _type_is_linear(t["elem"], aliases):
            raise StaticError(
                "linear value cannot be stored in a list",
                t["elem"].get("line", 1), t["elem"].get("col", 1), 1,
                help="move the value instead of storing it in a list")
        return
    if k == "map":
        check_type(t["key"], aliases, statics)
        check_type(t["val"], aliases, statics)
        for _sub in (t["key"], t["val"]):
            if _type_is_linear(_sub, aliases):
                raise StaticError(
                    "linear value cannot be stored in a map",
                    _sub.get("line", 1), _sub.get("col", 1), 1,
                    help="move the value instead of storing it in a map")
        return
    if k == "struct":
        for _f, _ft in t["fields"]:
            check_type(_ft, aliases, statics)
            if _type_is_linear(_ft, aliases):
                raise StaticError(
                    "linear value cannot be stored in a struct",
                    _ft.get("line", 1), _ft.get("col", 1), 1,
                    help="move the value instead of storing it in a struct")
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


# Contexto del chequeo de funciones (RFC 0003): se reemplaza en cada
# fundef/fnlit y se restaura al salir. "types" es el env plano que lee
# check_expr; "mut" guarda permisos por nombre.
CHECK = {"types": {}, "mut": {}, "blocks": [set()], "loop": 0,
         "ret": None, "refs": set(), "funcs": {}, "locals": set(),
         "in_fn": False, "cs": None, "cs_end": None, "fn": None}


def ck_save():
    c = CHECK
    return (c["types"], c["mut"], c["blocks"], c["loop"], c["ret"],
            c["refs"], c["funcs"], c["locals"], c["in_fn"],
            cp_copy_cs(c["cs"]) if c.get("cs") is not None else None,
            c.get("fn"))


def ck_restore(st):
    (CHECK["types"], CHECK["mut"], CHECK["blocks"], CHECK["loop"],
     CHECK["ret"], CHECK["refs"], CHECK["funcs"], CHECK["locals"],
     CHECK["in_fn"], CHECK["cs"], CHECK["fn"]) = st


def widen(t, aliases):
    """RFC 0003, seccion 3: los tipos cuyo conjunto son enteros se
    ensanchan a Int (recursivo dentro de estructuras); el resto tal cual."""
    if is_intish(t, aliases):
        return t_base("Int")
    r = resolve(t, aliases)
    if r["k"] == "list":
        return {"k": "list", "elem": widen(r["elem"], aliases)}
    if r["k"] in ("chan", "shared", "permit"):
        return {"k": r["k"], "elem": widen(r["elem"], aliases)}
    if r["k"] == "map":
        return {"k": "map", "key": widen(r["key"], aliases),
                "val": widen(r["val"], aliases)}
    if r["k"] == "struct":
        return {"k": "struct",
                "fields": [(f, widen(ft, aliases)) for f, ft in r["fields"]]}
    if r["k"] == "union":
        return union_node(widen(r["a"], aliases), widen(r["b"], aliases))
    return t


def pattern_key(pat):
    """Clave de un patron de 'cases' para duplicados/exhaustividad;
    en un solo espacio con finite_members (atomos, bool, literales)."""
    k = pat["k"]
    if k == "var":
        return pat["name"]
    if k == "lit":
        v = pat["v"]
        if v is NONE_VALUE:
            return "none"
        if v is True or v is False:
            return "true" if v else "false"
        return str(v)
    if k == "neg":
        return f"-{pat['a']['v']}"
    return "?"


def pattern_render(pat):
    k = pat["k"]
    if k == "var":
        return pat["name"]
    if k == "lit":
        return fmt(pat["v"])
    if k == "neg":
        return f"-{pat['a']['v']}"
    return "?"


def returns_always(stmts):
    """¿El bloque termina siempre con 'return' o un 'loop' infinito?"""
    if not stmts:
        return False
    last = stmts[-1]
    k = last["k"]
    if k == "return":
        return True
    if k == "if" and last["else_"] is not None:
        return (returns_always(last["then"])
                and returns_always(last["else_"]))
    if k == "loop":
        return returns_always(last["body"])
    if k == "cases":
        if last["other"] is None:
            return False
        return (returns_always(last["other"])
                and all(returns_always(a["body"]) for a in last["arms"]))
    return False


def block_value_node(stmts):
    if not stmts:
        return None
    return stmts[-1]


def anchor_node(node):
    """T-0011: ancla canonica del error = la expresion culpable. El nodo
    de sentencia exprstmt no lleva columna en el espec (vale 1); su
    expresion interna si. La guarda sigue yendo al nodo de sentencia
    (eval_block la aplica ahi)."""
    if node is not None and node.get("k") == "exprstmt":
        return node["e"]
    return node


def check_cond(node, aliases, statics, note):
    tc = check_expr(node, aliases, CHECK["types"], statics)
    boolt = t_base("Bool")
    r = subset3(tc, boolt, aliases)
    if r == "no":
        raise type_mismatch(node, tc, boolt, aliases, note)
    if r == "unknown":
        node["guard"] = boolt
    return tc


def pass_signatures(items, aliases, statics):
    """Firmas de todas las funciones antes de chequear cuerpos (permite
    la recursion mutua). Tambien valida la forma de 'main' (RFC 0003)."""
    funcs = {}
    for it in items:
        if it["k"] != "fundef":
            continue
        name = it["name"]
        _err_context(it)
        if name in funcs:
            raise StaticError(f"function '{name}' is already defined",
                              it["line"], it["col"], len(name),
                              help="remove one of the definitions")
        if name in aliases:
            raise StaticError(f"'{name}' is a type, not a function",
                              it["line"], it["col"], len(name),
                              note="types and functions share one namespace")
        for pr in it["params"]:
            check_type(pr["type"], aliases, statics)
        if it["ret"] is not None:
            check_type(it["ret"], aliases, statics)
        funcs[name] = it
    if "print" not in funcs:
        funcs["print"] = {"builtin": "print"}
    for _bn in CONC_BUILTINS:
        if _bn not in funcs:
            funcs[_bn] = {"builtin": _bn}
    for _bn in ("push", "read", "save", "text"):
        if _bn not in funcs:
            funcs[_bn] = {"builtin": _bn}
    if "main" in funcs:
        fd = funcs["main"]
        if fd["params"]:
            raise StaticError("main must take no arguments", fd["line"],
                              fd["col"], 4,
                              help="remove the parameters")
        if fd["ret"] is not None and resolve(fd["ret"], aliases)["k"] != "none":
            raise StaticError("main must return none", fd["line"], fd["col"],
                              4, help="remove the return type or use none")
    # RFC 0005: contratos de cada funcion (tipado, fragmento, cotas result)
    for _fd in funcs.values():
        if _fd.get("builtin") is None:
            cp_validate_contracts(_fd, funcs, aliases)
    return funcs


def check_fundef(fd, funcs, aliases, statics):
    _err_context(fd)
    snap = ck_save()
    CHECK["types"] = {}
    CHECK["mut"] = {}
    CHECK["blocks"] = [set()]
    CHECK["loop"] = 0
    CHECK["refs"] = set()
    CHECK["funcs"] = funcs
    CHECK["locals"] = set()
    CHECK["in_fn"] = True
    CHECK["ret"] = fd["ret"] if fd["ret"] is not None else t_none()
    seen = set()
    for pr in fd["params"]:
        if pr["name"] in seen:
            raise StaticError(f"duplicate parameter '{pr['name']}'",
                              pr["line"], pr["col"], pr["len"],
                              help="give each parameter a distinct name")
        seen.add(pr["name"])
        CHECK["types"][pr["name"]] = pr["type"]
        CHECK["mut"][pr["name"]] = {"change": pr["change"], "loop": False,
                                    "param": True}
        CHECK["blocks"][0].add(pr["name"])
        CHECK["locals"].add(pr["name"])
    CHECK["cs"] = cp_init_fundef_cs(fd, aliases)
    _cert_ctx_push(fd.get("name", "?"))
    CHECK["fn"] = {"fd": fd, "name": fd["name"],
                   "ensures": fd.get("ensures", [])}
    try:
        ret_ty = check_block(fd["body"], aliases, statics)
        _mv_function(fd["params"], fd["body"], {}, funcs, aliases)
        if not returns_always(fd["body"]):
            r = subset3(ret_ty, CHECK["ret"], aliases)
            node = block_value_node(fd["body"])
            if r == "no":
                raise type_mismatch(anchor_node(node), ret_ty, CHECK["ret"], aliases,
                                    "the function must end with a value "
                                    "of its return type")
            if r == "unknown" and node is not None:
                node["guard"] = CHECK["ret"]
        if fd.get("ensures") and not returns_always(fd["body"]):
            if CHECK.get("cs_end") is not None:
                CHECK["cs"] = CHECK["cs_end"]
            _rf, _rfin, _rlen = cp_implicit_result(
                fd, ret_ty, CHECK["cs"], aliases)
            _cert_site_push("return", fd["name"], fd["line"], fd["col"])
            try:
                _st = cp_prove_ensures(fd, CHECK["cs"], aliases,
                                       _rf, _rfin, _rlen)
            finally:
                _cert_site_pop()
            if _st is False:
                raise StaticError(
                    f"'ensures' of '{fd['name']}' is provably false at "
                    "the end of the function", fd["line"], fd["col"],
                    len(fd["name"]),
                    help="this return value can never satisfy it")
            if _st is None:
                raise StaticError(
                    f"cannot prove 'ensures' of '{fd['name']}' at the "
                    "end of the function", fd["line"], fd["col"],
                    len(fd["name"]),
                    help="return a value that provably satisfies it, "
                         "or strengthen 'requires'")
    finally:
        _cert_ctx_pop()
        ck_restore(snap)


def _recover_stmt(st, aliases):
    """T-0024: tras un error de sentencia, deja el entorno usable para
    seguir chequeando el resto del bloque sin cascadas: la variable
    declarada (o asignada en implicita) queda con su tipo declarado
    (vardecl) o Never (asignacion implicita: subconjunto de todo, no
    cascada ni en chequeos ni en impresiones)."""
    k = st["k"]
    if k == "vardecl":
        name = st["name"]
        if name not in CHECK["types"] and name not in CHECK["blocks"][-1]:
            CHECK["types"][name] = widen(st["type"], aliases)
            CHECK["mut"][name] = {"change": False, "loop": False,
                                  "param": False}
            CHECK["blocks"][-1].add(name)
            CHECK["locals"].add(name)
    elif k == "assign":
        tgt = st["target"]
        if tgt["k"] == "var":
            name = tgt["name"]
            if name not in CHECK["types"] and name not in CHECK["blocks"][-1]:
                CHECK["types"][name] = t_never()
                CHECK["mut"][name] = {"change": False, "loop": False,
                                      "param": False}
                CHECK["blocks"][-1].add(name)
                CHECK["locals"].add(name)


def check_block(stmts, aliases, statics):
    snap_t = CHECK["types"]
    snap_m = CHECK["mut"]
    snap_cs = cp_copy_cs(CHECK["cs"]) if CHECK.get("cs") is not None \
        else None
    CHECK["types"] = dict(snap_t)
    CHECK["mut"] = dict(snap_m)
    CHECK["blocks"].append(set())
    last_ty = t_none()
    degraded = False
    try:
        for st in stmts:
            try:
                last_ty = check_stmt(st, aliases, statics)
            except StaticError as e:
                # T-0024 (RFC 0002 §8): todos los errores de la corrida;
                # se anota y se sigue con la sentencia siguiente.
                statics.append(e)
                degraded = True
                _recover_stmt(st, aliases)
    finally:
        if snap_cs is not None:
            CHECK["cs_end"] = cp_copy_cs(CHECK["cs"])
            CHECK["cs"] = snap_cs
        CHECK["blocks"].pop()
        CHECK["types"] = snap_t
        CHECK["mut"] = snap_m
    return t_never() if degraded else last_ty


def path_target_type(tgt, root_ty, aliases):
    """Tipo del valor que queda al final del camino de escritura.
    Reglas identicas a la lectura del RFC 0002: campo de struct,
    indice de lista (Int) y llave de mapa. Devuelve el tipo; si el
    camino no es valido, levanta el mismo error que la lectura."""
    steps = []
    cur = tgt
    while cur["k"] in ("field", "index"):
        steps.append(cur)
        cur = cur["obj"]
    steps.reverse()
    ty = root_ty
    for stp in steps:
        rs = resolve(ty, aliases)
        if stp["k"] == "field":
            nm = stp["name"]
            if nm == "len":
                raise StaticError(
                    "invalid assignment target", stp["line"], stp["col"],
                    len(nm),
                    help="assign to a variable, a field like 'p.x', or an "
                         "index like 'xs[i]'")
            if rs["k"] != "struct":
                raise type_mismatch(stp["obj"], ty,
                                    {"k": "struct", "fields": []}, aliases,
                                    "field access needs a struct")
            for f, ft in rs["fields"]:
                if f == nm:
                    ty = ft
                    break
            else:
                raise StaticError(
                    f"struct has no field '{nm}'", stp["line"], stp["col"],
                    len(nm),
                    note="fields: " + ", ".join(
                        f for f, _ in rs["fields"]))
            continue
        # index
        idx_ty = check_expr(stp["index"], aliases, CHECK["types"], [])
        if rs["k"] == "list":
            intt = t_base("Int")
            r = subset3(idx_ty, intt, aliases)
            if r == "no":
                raise type_mismatch(stp["index"], idx_ty, intt, aliases,
                                    "list index must be Int")
            if r == "unknown":
                stp["index"]["guard"] = intt
            ty = rs["elem"]
            continue
        if rs["k"] == "map":
            r = subset3(idx_ty, rs["key"], aliases)
            if r == "no":
                raise type_mismatch(stp["index"], idx_ty, rs["key"], aliases,
                                    "map key does not fit the key type")
            if r == "unknown":
                stp["index"]["guard"] = rs["key"]
            ty = rs["val"]
            continue
        raise type_mismatch(stp["obj"], ty,
                            {"k": "list", "elem": t_any()}, aliases,
                            "only lists and maps can be indexed")
    return ty


def check_stmt(st, aliases, statics):
    k = st["k"]
    if k == "vardecl":
        check_type(st["type"], aliases, statics)
        ti = check_expr(st["init"], aliases, CHECK["types"], statics)
        r = subset3(ti, st["type"], aliases)
        if r == "no":
            raise type_mismatch(st["init"], ti, st["type"], aliases,
                                "value does not fit the declared type")
        if r == "unknown":
            st["init"]["guard"] = st["type"]
        name = st["name"]
        if name in CHECK["blocks"][-1]:
            raise StaticError(
                f"variable '{name}' is already declared", st["line"],
                st["col"], st.get("len", len(name)),
                note="each name is declared once per block",
                help="use another name or remove the first declaration")
        CHECK["types"][name] = widen(st["type"], aliases)
        CHECK["mut"][name] = {"change": False, "loop": False, "param": False}
        CHECK["blocks"][-1].add(name)
        CHECK["locals"].add(name)
        cp_set_var(name, st["init"], ti, st["type"], r == "yes", aliases)
        return t_none()
    if k == "assign":
        tgt = st["target"]
        # la raiz del camino es la variable (RFC 0004, seccion 4)
        root = tgt
        while root["k"] in ("field", "index"):
            root = root["obj"]
        name = root["name"]
        plain = tgt["k"] == "var"
        # un literal de funcion se declara antes de chequear su cuerpo
        # (permite la recursion directa; el tipo solo depende de la firma)
        if (plain and name not in CHECK["types"]
                and st["init"]["k"] == "fnlit"):
            CHECK["types"][name] = func_type_of(
                {"params": st["init"]["params"], "ret": st["init"]["ret"]})
            CHECK["mut"][name] = {"change": False, "loop": False,
                                  "param": False}
            CHECK["blocks"][-1].add(name)
            CHECK["locals"].add(name)
        ti = check_expr(st["init"], aliases, CHECK["types"], statics)
        if name in CHECK["types"]:
            mi = CHECK["mut"].get(name)
            if mi is None:
                mi = {"change": False, "loop": False, "param": False}
            if mi["param"] and not mi["change"]:
                raise StaticError(
                    f"cannot assign to immutable parameter '{name}'",
                    st["line"], st["col"], len(name),
                    help=f"declare it as 'change {name}: T' to allow "
                         "assignment")
            if mi["loop"]:
                raise StaticError(
                    f"cannot assign to loop variable '{name}'", st["line"],
                    st["col"], len(name),
                    help="use a variable declared before the loop")
            want = CHECK["types"][name]
            if not plain:
                want = path_target_type(tgt, want, aliases)
            r = subset3(ti, want, aliases)
            if r == "no":
                raise type_mismatch(st["init"], ti, want, aliases,
                                    "value does not fit the variable's type")
            if r == "unknown":
                st["init"]["guard"] = want
            if plain:
                cp_set_var(name, st["init"], ti, None, r == "yes",
                           aliases)
            return t_none()
        if not plain:
            # un camino exige una variable ya declarada (sin declaracion
            # implicita: no se declara un campo ni un indice)
            raise StaticError(
                f"assignment to undeclared variable '{name}'",
                root["line"], root["col"], len(name),
                help="declare the variable first")
        # declaracion implicita con inferencia
        CHECK["types"][name] = widen(ti, aliases)
        CHECK["mut"][name] = {"change": False, "loop": False, "param": False}
        CHECK["blocks"][-1].add(name)
        CHECK["locals"].add(name)
        cp_set_var(name, st["init"], ti, None, True, aliases)
        return t_none()
    if k == "spawn":
        _sp_fd = CHECK["funcs"].get("spawn")
        if _sp_fd is not None and _sp_fd.get("builtin") is None:
            raise StaticError(
                "'spawn' is a user-defined function and cannot be used "
                "as a statement", st["line"], st["col"], 5,
                help="rename the function or remove the spawn statement")
        e = st["e"]
        if e["k"] != "call":
            raise StaticError(
                "spawn requires a call", st["line"], st["col"], 5,
                help="spawn a call by name or a function literal: "
                     "spawn f(args)")
        for _a in e["args"]:
            if _a.get("change_arg"):
                raise StaticError(
                    "cannot pass 'change' to a spawned task",
                    _a.get("line", st["line"]), _a.get("col", st["col"]), 1,
                    help="a task receives copies; send the result back "
                         "through a channel")
        _cf = e["f"]
        if _cf.get("k") == "var" and _cf["name"] not in CHECK["types"]:
            _cfd = CHECK["funcs"].get(_cf["name"])
            if _cfd is not None and _cfd.get("builtin") is not None:
                raise StaticError(
                    "spawn requires a call", st["line"], st["col"], 5,
                    help="only user functions and function literals can "
                         "be spawned")
        check_call(e, aliases, statics, site_kind="spawn")
        return t_none()
    if k == "exprstmt":
        return check_expr(st["e"], aliases, CHECK["types"], statics)
    if k == "if":
        check_cond(st["cond"], aliases, statics,
                   "'if' needs a Bool condition")
        if CHECK.get("cs") is None:
            then_ty = check_block(st["then"], aliases, statics)
            if st["else_"] is None:
                return t_none()
            else_ty = check_block(st["else_"], aliases, statics)
            return union_node(then_ty, else_ty)
        pre_cs = cp_copy_cs(CHECK["cs"])
        cs_then = cp_copy_cs(pre_cs)
        cp_apply_branch(cs_then, st["cond"], True, aliases,
                        f"if:{st['line']}:T")
        CHECK["cs"] = cs_then
        then_ty = check_block(st["then"], aliases, statics)
        end_then = CHECK.get("cs_end") or cs_then
        then_ret = returns_always(st["then"])
        if st["else_"] is None:
            fall_cs = cp_copy_cs(pre_cs)
            cp_apply_branch(fall_cs, st["cond"], False, aliases,
                            f"if:{st['line']}:F")
            _states = [fall_cs] if then_ret else [end_then, fall_cs]
            CHECK["cs"] = cp_merge_many(_states, pre_cs, aliases)
            return t_none()
        cs_else = cp_copy_cs(pre_cs)
        cp_apply_branch(cs_else, st["cond"], False, aliases,
                        f"if:{st['line']}:F")
        CHECK["cs"] = cs_else
        else_ty = check_block(st["else_"], aliases, statics)
        end_else = CHECK.get("cs_end") or cs_else
        if then_ret and not returns_always(st["else_"]):
            _states = [end_else]
        elif returns_always(st["else_"]) and not then_ret:
            _states = [end_then]
        else:
            _states = [end_then, end_else]
        CHECK["cs"] = cp_merge_many(_states, pre_cs, aliases)
        return union_node(then_ty, else_ty)
    if k == "each":
        ts = check_expr(st["seq"], aliases, CHECK["types"], statics)
        rs = resolve(ts, aliases)
        if rs["k"] not in ("list", "map"):
            raise StaticError(
                f"'each' needs a list or a map, found {render(ts, aliases)}",
                st["line"], st["col"], 4,
                help="iterate over a list or over the keys of a map")
        elem = rs["elem"] if rs["k"] == "list" else rs["key"]
        pre_cs = cp_copy_cs(CHECK["cs"]) \
            if CHECK.get("cs") is not None else None
        assigned = cp_assigned_vars(st["body"]) if pre_cs else set()
        if pre_cs is not None:
            entry_cs = cp_copy_cs(pre_cs)
            for _v in assigned:
                cp_reset_var(entry_cs, _v)
            cp_set_loop_var(entry_cs, st["var"], elem, aliases)
            if "path" in entry_cs:
                entry_cs["path"].append(f"loop:{st['line']}:in")
            CHECK["cs"] = entry_cs
        snap_t = CHECK["types"]
        snap_m = CHECK["mut"]
        CHECK["types"] = dict(snap_t)
        CHECK["mut"] = dict(snap_m)
        CHECK["types"][st["var"]] = widen(elem, aliases)
        CHECK["mut"][st["var"]] = {"change": False, "loop": True,
                                   "param": False}
        CHECK["loop"] += 1
        try:
            check_block(st["body"], aliases, statics)
        finally:
            CHECK["loop"] -= 1
            CHECK["types"] = snap_t
            CHECK["mut"] = snap_m
        if pre_cs is not None:
            post_cs = cp_copy_cs(pre_cs)
            for _v in assigned:
                cp_reset_var(post_cs, _v)
            CHECK["cs"] = post_cs
        return t_none()
    if k == "while":
        check_cond(st["cond"], aliases, statics,
                   "'while' needs a Bool condition")
        pre_cs = cp_copy_cs(CHECK["cs"]) \
            if CHECK.get("cs") is not None else None
        assigned = cp_assigned_vars(st["body"]) if pre_cs else set()
        if pre_cs is not None:
            entry_cs = cp_copy_cs(pre_cs)
            for _v in assigned:
                cp_reset_var(entry_cs, _v)
            cp_apply_branch(entry_cs, st["cond"], True, aliases,
                            f"while:{st['line']}:in")
            CHECK["cs"] = entry_cs
        CHECK["loop"] += 1
        try:
            check_block(st["body"], aliases, statics)
        finally:
            CHECK["loop"] -= 1
        if pre_cs is not None:
            post_cs = cp_copy_cs(pre_cs)
            for _v in assigned:
                cp_reset_var(post_cs, _v)
            CHECK["cs"] = post_cs
        return t_none()
    if k == "loop":
        pre_cs = cp_copy_cs(CHECK["cs"]) \
            if CHECK.get("cs") is not None else None
        assigned = cp_assigned_vars(st["body"]) if pre_cs else set()
        if pre_cs is not None:
            entry_cs = cp_copy_cs(pre_cs)
            for _v in assigned:
                cp_reset_var(entry_cs, _v)
            if "path" in entry_cs:
                entry_cs["path"].append(f"loop:{st['line']}:in")
            CHECK["cs"] = entry_cs
        CHECK["loop"] += 1
        try:
            check_block(st["body"], aliases, statics)
        finally:
            CHECK["loop"] -= 1
        if pre_cs is not None:
            post_cs = cp_copy_cs(pre_cs)
            for _v in assigned:
                cp_reset_var(post_cs, _v)
            CHECK["cs"] = post_cs
        return t_none()
    if k == "cases":
        return check_cases(st, aliases, statics)
    if k in ("stop", "skip"):
        if CHECK["loop"] == 0:
            raise StaticError(f"'{k}' outside of a loop", st["line"],
                              st["col"], len(k))
        return t_none()
    if k == "return":
        if not CHECK["in_fn"]:
            raise StaticError("'return' outside of a function", st["line"],
                              st["col"], 6)
        te = check_expr(st["e"], aliases, CHECK["types"], statics)
        r = subset3(te, CHECK["ret"], aliases)
        if r == "no":
            raise type_mismatch(st["e"], te, CHECK["ret"], aliases,
                                "the returned value does not fit the "
                                "declared return type")
        if r == "unknown":
            st["e"]["guard"] = CHECK["ret"]
        _fn = CHECK.get("fn")
        if _fn and _fn.get("ensures") and CHECK.get("cs") is not None:
            _e = st["e"]
            if _e["k"] == "lit" and _e["v"] is NONE_VALUE:
                _rf, _rfin, _rlen = None, frozenset({NONE_VALUE}), (0, None)
            else:
                _rf = cp_int_form(_e, CHECK["cs"], aliases)
                _rfin = cp_finset_body(_e, CHECK["cs"], aliases)
                _rlen = cp_len_interval(_e, CHECK["cs"], aliases)
            _cert_site_push("return", _fn["name"], st["line"], st["col"])
            try:
                _st = cp_prove_ensures(_fn["fd"], CHECK["cs"], aliases,
                                       _rf, _rfin, _rlen)
            finally:
                _cert_site_pop()
            if _st is False:
                raise StaticError(
                    f"'ensures' of '{_fn['name']}' is provably false "
                    "at this return", st["line"], st["col"], 6,
                    help="this return value can never satisfy it")
            if _st is None:
                raise StaticError(
                    f"cannot prove 'ensures' of '{_fn['name']}' at "
                    "this return", st["line"], st["col"], 6,
                    help="return a value that provably satisfies it, "
                         "or strengthen 'requires'")
        return t_none()
    raise StaticError(f"unsupported statement '{k}'", st.get("line", 1),
                      st.get("col", 1), 1)


def finite_members(t, aliases, _seen=None):
    """Conjunto de valores de un tipo finito (variantes, Bool, atomos);
    None si el tipo es infinito (Int, Text, ...)."""
    if _seen is None:
        _seen = set()
    if id(t) in _seen:
        return None
    _seen = _seen | {id(t)}
    t = resolve(t, aliases)
    if t["k"] == "name":
        return {t["name"]}
    if t["k"] == "union":
        a = finite_members(t["a"], aliases, _seen)
        b = finite_members(t["b"], aliases, _seen)
        if a is not None and b is not None:
            return a | b
        return None
    if t["k"] == "base" and t["name"] == "Bool":
        return {"true", "false"}
    return None


def check_cases(st, aliases, statics):
    tsc = check_expr(st["scrut"], aliases, CHECK["types"], statics)
    rsc = resolve(tsc, aliases)
    seen = set()
    for arm in st["arms"]:
        pat = arm["pat"]
        pk = pat["k"]
        if pk == "var" and pat["name"] in CHECK["types"]:
            raise StaticError(
                "case pattern must be an atom, integer, boolean, or text "
                "literal", pat["line"], pat["col"], len(pat["name"]),
                help="use a variant name such as 'Red'")
        if pk == "var":
            if pat["name"] not in ATOMS:
                raise StaticError(
                    f"unknown name '{pat['name']}'", pat["line"], pat["col"],
                    len(pat["name"]), help="declare it or check the spelling")
            tp = {"k": "name", "name": pat["name"]}
        elif pk == "lit":
            tp = check_expr(pat, aliases, CHECK["types"], statics)
        elif pk == "neg" and pat["a"]["k"] == "lit" \
                and isinstance(pat["a"]["v"], int) \
                and not isinstance(pat["a"]["v"], bool):
            tp = check_expr(pat, aliases, CHECK["types"], statics)
        else:
            raise StaticError(
                "case pattern must be an atom, integer, boolean, or text "
                "literal", pat.get("line", st["line"]),
                pat.get("col", st["col"]), 1,
                help="use a variant name, a number, true/false, or text")
        r = subset3(tp, tsc, aliases)
        if r == "no":
            shared = (f"no value is shared with {render(tsc, aliases)}")
            raise StaticError(
                f"case {render(tp, aliases)} cannot be a value of "
                f"{render(tsc, aliases)}", pat["line"], pat["col"], 1,
                note=shared)
        if r == "unknown":
            pat["guard"] = tsc
        key = pattern_key(pat)
        if key in seen:
            raise StaticError(f"duplicate case '{pattern_render(pat)}'",
                              pat["line"], pat["col"], 1,
                              note="each value is matched only once")
        seen.add(key)
    # exhaustividad
    other = st["other"]
    finite = finite_members(tsc, aliases)
    if finite is not None:
        if other is None:
            missing = sorted(finite - {k for k in seen})
            if missing:
                raise StaticError(
                    f"cases does not cover '{render(tsc, aliases)}'",
                    st["line"], st["col"], 5,
                    note="missing: " + ", ".join(missing),
                    help="add the missing cases or an 'other' branch")
    else:
        if other is None:
            raise StaticError(
                f"cases on {render(tsc, aliases)} needs 'other'",
                st["line"], st["col"], 5,
                note="no finite set of patterns covers every value",
                help="add an 'other' branch")
    CHECK["loop"] += 1
    value = None
    pre_cs = cp_copy_cs(CHECK["cs"]) \
        if CHECK.get("cs") is not None else None
    end_states = []
    try:
        for _ai, arm in enumerate(st["arms"]):
            if pre_cs is not None:
                CHECK["cs"] = cp_copy_cs(pre_cs)
                if "path" in CHECK["cs"]:
                    CHECK["cs"]["path"].append(
                        f"cases:{st['line']}:{_ai}")
            vt = check_block(arm["body"], aliases, statics)
            if pre_cs is not None:
                end_states.append(
                    (CHECK.get("cs_end") or cp_copy_cs(pre_cs),
                     returns_always(arm["body"])))
            value = vt if value is None else union_node(value, vt)
        if other is not None:
            if pre_cs is not None:
                CHECK["cs"] = cp_copy_cs(pre_cs)
                if "path" in CHECK["cs"]:
                    CHECK["cs"]["path"].append(
                        f"cases:{st['line']}:{len(st['arms'])}")
            vt = check_block(other, aliases, statics)
            if pre_cs is not None:
                end_states.append(
                    (CHECK.get("cs_end") or cp_copy_cs(pre_cs),
                     returns_always(other)))
            value = vt if value is None else union_node(value, vt)
    finally:
        CHECK["loop"] -= 1
    if pre_cs is not None:
        _states = [s for (s, _ret) in end_states if not _ret]
        if not _states:
            _states = [pre_cs]
        CHECK["cs"] = cp_merge_many(_states, pre_cs, aliases)
    if value is None:
        value = t_none()
    # como ultimo elemento del bloque, 'cases' aporta sus valores de rama
    # (mismo criterio que un 'if' con 'else'); si no, es sentencia: none
    return value


def func_type_of(fd):
    if fd.get("builtin") is not None:
        return {"k": "func", "builtin": fd["builtin"], "args": [],
                "changes": [], "pnames": [], "ret": t_none()}
    return {"k": "func",
            "args": [pr["type"] for pr in fd["params"]],
            "changes": [pr["change"] for pr in fd["params"]],
            "pnames": [pr["name"] for pr in fd["params"]],
            "ret": fd["ret"] if fd["ret"] is not None else t_none()}


def check_if_expr(e, aliases, statics):
    check_cond(e["cond"], aliases, statics, "'if' needs a Bool condition")
    if CHECK.get("cs") is None:
        then_ty = check_block(e["then"], aliases, statics)
        if e["else_"] is None:
            return t_none()
        else_ty = check_block(e["else_"], aliases, statics)
        return union_node(then_ty, else_ty)
    pre_cs = cp_copy_cs(CHECK["cs"])
    cs_then = cp_copy_cs(pre_cs)
    cp_apply_branch(cs_then, e["cond"], True, aliases,
                    f"if:{e['line']}:T")
    CHECK["cs"] = cs_then
    then_ty = check_block(e["then"], aliases, statics)
    end_then = CHECK.get("cs_end") or cs_then
    then_ret = returns_always(e["then"])
    if e["else_"] is None:
        fall_cs = cp_copy_cs(pre_cs)
        cp_apply_branch(fall_cs, e["cond"], False, aliases,
                        f"if:{e['line']}:F")
        _states = [fall_cs] if then_ret else [end_then, fall_cs]
        CHECK["cs"] = cp_merge_many(_states, pre_cs, aliases)
        return t_none()
    cs_else = cp_copy_cs(pre_cs)
    cp_apply_branch(cs_else, e["cond"], False, aliases,
                    f"if:{e['line']}:F")
    CHECK["cs"] = cs_else
    else_ty = check_block(e["else_"], aliases, statics)
    end_else = CHECK.get("cs_end") or cs_else
    if then_ret and not returns_always(e["else_"]):
        _states = [end_else]
    elif returns_always(e["else_"]) and not then_ret:
        _states = [end_then]
    else:
        _states = [end_then, end_else]
    CHECK["cs"] = cp_merge_many(_states, pre_cs, aliases)
    return union_node(then_ty, else_ty)


def _conc_arity(name, e, want):
    if len(e["args"]) != want:
        raise StaticError(
            f"wrong number of arguments for '{name}': expected {want}, "
            f"found {len(e['args'])}", e["line"], e["col"], 1,
            note="wrong call signature",
            help="check the number of arguments")


def _conc_chan_arg(a, aliases, statics, who):
    ta = check_expr(a, aliases, CHECK["types"], statics)
    r = resolve(ta, aliases)
    if r["k"] != "chan":
        raise type_mismatch(a, ta, {"k": "chan", "elem": t_any()}, aliases,
                            f"'{who}' needs a channel")
    return ta, r


def _conc_cap_arg(a, aliases, statics, who):
    ta = check_expr(a, aliases, CHECK["types"], statics)
    r = resolve(ta, aliases)
    if r["k"] not in ("shared", "permit"):
        raise type_mismatch(a, ta, {"k": "shared", "elem": t_any()}, aliases,
                            f"'{who}' needs a shared block or a permit")
    return ta, r


def check_conc_call(name, e, aliases, statics):
    """Palabras de biblioteca de concurrencia (RFC 0007, seccion 6)."""
    for _a in e["args"]:
        if _a.get("change_arg"):
            raise StaticError(
                f"'{name}' does not accept 'change' arguments",
                _a.get("line", e["line"]), _a.get("col", e["col"]), 1)
    args = e["args"]
    if name == "channel":
        _conc_arity(name, e, 1)
        ta = check_expr(args[0], aliases, CHECK["types"], statics)
        intt = t_base("Int")
        r = subset3(ta, intt, aliases)
        if r == "no":
            raise type_mismatch(args[0], ta, intt, aliases,
                                "channel capacity must be Int")
        if r == "unknown":
            args[0]["guard"] = intt
        return {"k": "chan", "elem": t_any()}
    if name == "send":
        _conc_arity(name, e, 2)
        _ta, rc = _conc_chan_arg(args[0], aliases, statics, "send")
        tv = check_expr(args[1], aliases, CHECK["types"], statics)
        r = subset3(tv, rc["elem"], aliases)
        if r == "no":
            raise type_mismatch(args[1], tv, rc["elem"], aliases,
                                "sent value does not fit the channel type")
        if r == "unknown":
            args[1]["guard"] = rc["elem"]
        return t_none()
    if name == "recv":
        _conc_arity(name, e, 1)
        _ta, rc = _conc_chan_arg(args[0], aliases, statics, "recv")
        return rc["elem"]
    if name == "shared":
        _conc_arity(name, e, 1)
        tv = check_expr(args[0], aliases, CHECK["types"], statics)
        if _type_is_linear(tv, aliases):
            raise StaticError(
                "linear value cannot be stored in a shared block",
                args[0].get("line", e["line"]), args[0].get("col", e["col"]),
                1, help="a block holds plain values, not capabilities")
        return {"k": "shared", "elem": tv}
    if name == "permit":
        _conc_arity(name, e, 1)
        ta, r = _conc_cap_arg(args[0], aliases, statics, "permit")
        if r["k"] != "shared":
            raise type_mismatch(
                args[0], ta, {"k": "shared", "elem": t_any()}, aliases,
                "'permit' needs the owner handle (Shared); a Permit is "
                "already a capability")
        return {"k": "permit", "elem": r["elem"]}
    if name == "reclaim":
        _conc_arity(name, e, 1)
        ta, r = _conc_cap_arg(args[0], aliases, statics, "reclaim")
        if r["k"] != "permit":
            raise type_mismatch(
                args[0], ta, {"k": "permit", "elem": t_any()}, aliases,
                "'reclaim' needs a Permit")
        return {"k": "shared", "elem": r["elem"]}
    if name == "get":
        _conc_arity(name, e, 1)
        _ta, r = _conc_cap_arg(args[0], aliases, statics, "get")
        return r["elem"]
    if name == "set":
        _conc_arity(name, e, 2)
        _ta, r = _conc_cap_arg(args[0], aliases, statics, "set")
        tv = check_expr(args[1], aliases, CHECK["types"], statics)
        rr = subset3(tv, r["elem"], aliases)
        if rr == "no":
            raise type_mismatch(args[1], tv, r["elem"], aliases,
                                "stored value does not fit the block type")
        if rr == "unknown":
            args[1]["guard"] = r["elem"]
        return t_none()
    if name == "spawn":
        raise StaticError(
            "'spawn' is a statement, not a call: use 'spawn f(args)'",
            e.get("line", 1), e.get("col", 1), 5)
    raise StaticError(
        f"'{name}' is not a concurrency builtin",
        e.get("line", 1), e.get("col", 1), len(name))


def check_lib_call(name, e, aliases, statics):
    """Palabras de biblioteca generales (RFC 0008, seccion 2)."""
    for _a in e["args"]:
        if _a.get("change_arg"):
            raise StaticError(
                f"'{name}' does not accept 'change' arguments",
                _a.get("line", e["line"]), _a.get("col", e["col"]), 1)
    args = e["args"]
    textt = t_base("Text")
    bytest = t_base("Bytes")
    if name == "push":
        _conc_arity(name, e, 2)
        ta = check_expr(args[0], aliases, CHECK["types"], statics)
        r = resolve(ta, aliases)
        if r["k"] == "list":
            elem = r["elem"]
        elif r["k"] == "any":
            elem = t_any()
            args[0]["guard"] = {"k": "list", "elem": t_any()}
        else:
            raise type_mismatch(args[0], ta, {"k": "list", "elem": t_any()},
                                aliases, "'push' needs a list")
        tv = check_expr(args[1], aliases, CHECK["types"], statics)
        if _type_is_linear(tv, aliases):
            raise StaticError(
                "linear value cannot be stored in a list",
                args[1].get("line", e["line"]),
                args[1].get("col", e["col"]), 1,
                help="move the value instead of storing it in a list")
        if subset3(tv, elem, aliases) == "yes":
            out_elem = elem
        else:
            out_elem = union_node(elem, tv)
        return {"k": "list", "elem": out_elem}
    if name == "read":
        _conc_arity(name, e, 1)
        ta = check_expr(args[0], aliases, CHECK["types"], statics)
        rr = subset3(ta, textt, aliases)
        if rr == "no":
            raise type_mismatch(args[0], ta, textt, aliases,
                                "'read' needs a Text path")
        if rr == "unknown":
            args[0]["guard"] = textt
        return bytest
    if name == "save":
        _conc_arity(name, e, 2)
        ta = check_expr(args[0], aliases, CHECK["types"], statics)
        rr = subset3(ta, textt, aliases)
        if rr == "no":
            raise type_mismatch(args[0], ta, textt, aliases,
                                "'save' needs a Text path")
        if rr == "unknown":
            args[0]["guard"] = textt
        tv = check_expr(args[1], aliases, CHECK["types"], statics)
        rr = subset3(tv, bytest, aliases)
        if rr == "no":
            raise type_mismatch(args[1], tv, bytest, aliases,
                                "'save' needs Bytes data")
        if rr == "unknown":
            args[1]["guard"] = bytest
        return t_none()
    if name == "text":
        _conc_arity(name, e, 1)
        ta = check_expr(args[0], aliases, CHECK["types"], statics)
        rr = subset3(ta, bytest, aliases)
        if rr == "no":
            raise type_mismatch(args[0], ta, bytest, aliases,
                                "'text' needs Bytes")
        if rr == "unknown":
            args[0]["guard"] = bytest
        return textt
    raise StaticError(
        f"'{name}' is not a library builtin",
        e.get("line", 1), e.get("col", 1), len(name))


def check_call(e, aliases, statics, site_kind="call"):
    contracted_fd = None
    tf = None
    if e["f"].get("k") == "var":
        _nm = e["f"]["name"]
        if _nm not in CHECK["types"]:
            _fd0 = CHECK["funcs"].get(_nm)
            if _fd0 is not None and _fd0.get("builtin") is None:
                tf = func_type_of(_fd0)
                e["f"]["ty"] = tf
                if _fd0.get("requires"):
                    contracted_fd = _fd0
    if tf is None:
        tf = check_expr(e["f"], aliases, CHECK["types"], statics)
    rf = resolve(tf, aliases)
    if rf["k"] != "func":
        raise StaticError(
            f"cannot call a value of type {render(tf, aliases)}",
            e["line"], e["col"], 1, help="only functions can be called")
    # print: builtin variadic
    if rf.get("builtin") == "print":
        for a in e["args"]:
            ta = check_expr(a, aliases, CHECK["types"], statics)
            if resolve(ta, aliases)["k"] == "func":
                raise StaticError(
                    "cannot print a function", a.get("line", e["line"]),
                    a.get("col", e["col"]), 1,
                    help="call it first or pass a value")
        return t_none()
    _bf = rf.get("builtin")
    if _bf is not None and _bf != "print" and _bf in LIB_BUILTINS \
            and e["f"].get("k") == "var" and e["f"]["name"] == _bf:
        if _bf in CONC_BUILTINS:
            return check_conc_call(_bf, e, aliases, statics)
        return check_lib_call(_bf, e, aliases, statics)
    args_t = rf["args"]
    fname = (e["f"]["name"] if e["f"].get("k") == "var" else "function")
    if len(e["args"]) != len(args_t):
        raise StaticError(
            f"wrong number of arguments for '{fname}': expected "
            f"{len(args_t)}, found {len(e['args'])}", e["line"], e["col"], 1,
            note="wrong call signature",
            help="check the number of arguments")
    seen_change = set()
    change_resets = []
    for i, (a, want) in enumerate(zip(e["args"], args_t)):
        ta = check_expr(a, aliases, CHECK["types"], statics)
        if a.get("change_arg"):
            if a["k"] != "var":
                raise StaticError(
                    "'change' argument must be a variable", a.get(
                        "line", e["line"]), a.get("col", e["col"]), 1)
            nm = a["name"]
            if nm in seen_change:
                raise StaticError(
                    f"variable '{nm}' passed with 'change' twice",
                    a.get("line", e["line"]), a.get("col", e["col"]),
                    len(nm), help="pass it once")
            seen_change.add(nm)
            mi = CHECK["mut"].get(nm)
            if mi is None or (mi["param"] and not mi["change"]) \
                    or mi["loop"]:
                help_txt = ("use a variable declared before the loop"
                            if mi and mi["loop"] else
                            f"declare it as 'change {nm}: T' to allow "
                            "assignment")
                raise StaticError(
                    f"variable '{nm}' cannot be passed with 'change'",
                    a.get("line", e["line"]), a.get("col", e["col"]),
                    len(nm), help=help_txt)
            changes = rf.get("changes") or []
            if i < len(changes) and not changes[i]:
                pns = rf.get("pnames") or ["?"]
                raise StaticError(
                    f"cannot pass 'change' to parameter '{pns[i]}': it is "
                    "not declared with 'change'",
                    a.get("line", e["line"]), a.get("col", e["col"]), 1,
                    help=f"declare it as 'change {pns[i]}: "
                         f"{render(want, aliases)}'")
            if i < len(changes) and changes[i]:
                change_resets.append(nm)
        r = subset3(ta, want, aliases)
        if r == "no":
            raise type_mismatch(a, ta, want, aliases,
                                f"argument {i + 1} does not fit the "
                                "parameter type")
        if r == "unknown":
            a["guard"] = want
    if contracted_fd is not None and CHECK.get("cs") is not None:
        _cert_site_push(site_kind, fname, e["f"]["line"], e["f"]["col"])
        try:
            _st = cp_prove_call(contracted_fd, e["args"], CHECK["cs"],
                                aliases)
        finally:
            _cert_site_pop()
        if _st is False:
            raise StaticError(
                f"'requires' of '{fname}' is provably false here",
                e["f"]["line"], e["f"]["col"], len(fname),
                help="these argument values can never satisfy it")
        if _st is None:
            raise StaticError(
                f"cannot prove 'requires' of '{fname}' at this call",
                e["f"]["line"], e["f"]["col"], len(fname),
                help="make the argument values provably satisfy it: "
                     "narrow their types or values")
    if CHECK.get("cs") is not None:
        for _nm in change_resets:
            cp_reset_var(CHECK["cs"], _nm)
    return rf["ret"]


def check_fnlit(e, aliases, statics):
    outer_t = CHECK["types"]
    outer_m = CHECK["mut"]
    outer_blocks = CHECK["blocks"]
    outer_refs = CHECK["refs"]
    outer_locals = CHECK["locals"]
    outer_loop = CHECK["loop"]
    outer_ret = CHECK["ret"]
    outer_infn = CHECK["in_fn"]
    outer_funcs = CHECK["funcs"]
    outer_cs = CHECK.get("cs")
    outer_fn = CHECK.get("fn")
    CHECK["types"] = dict(outer_t)
    CHECK["mut"] = dict(outer_m)
    CHECK["blocks"] = [set()]
    CHECK["refs"] = set()
    CHECK["locals"] = set()
    CHECK["loop"] = 0
    CHECK["in_fn"] = True
    CHECK["cs"] = cp_init_fnlit_cs(e, outer_cs, outer_t, aliases)
    CHECK["fn"] = None
    CHECK["ret"] = e["ret"] if e["ret"] is not None else t_none()
    seen = set()
    for pr in e["params"]:
        check_type(pr["type"], aliases, statics)
        if pr["name"] in seen:
            raise StaticError(f"duplicate parameter '{pr['name']}'",
                              pr["line"], pr["col"], pr["len"],
                              help="give each parameter a distinct name")
        seen.add(pr["name"])
        CHECK["types"][pr["name"]] = pr["type"]
        CHECK["mut"][pr["name"]] = {"change": pr["change"], "loop": False,
                                    "param": True}
        CHECK["blocks"][0].add(pr["name"])
        CHECK["locals"].add(pr["name"])
    try:
        ret_ty = check_block(e["body"], aliases, statics)
        if not returns_always(e["body"]):
            r = subset3(ret_ty, CHECK["ret"], aliases)
            node = block_value_node(e["body"])
            if r == "no":
                raise type_mismatch(anchor_node(node), ret_ty, CHECK["ret"], aliases,
                                    "the function must end with a value "
                                    "of its return type")
            if r == "unknown" and node is not None:
                node["guard"] = CHECK["ret"]
        # capturas: variables libres del entorno exterior (por copia)
        body_refs = CHECK["refs"]
        e["captures"] = sorted(
            (body_refs & set(outer_t)) - CHECK["locals"])
    finally:
        refs = CHECK["refs"]
        CHECK["types"] = outer_t
        CHECK["mut"] = outer_m
        CHECK["blocks"] = outer_blocks
        CHECK["refs"] = outer_refs | refs
        CHECK["locals"] = outer_locals
        CHECK["loop"] = outer_loop
        CHECK["ret"] = outer_ret
        CHECK["in_fn"] = outer_infn
        CHECK["funcs"] = outer_funcs
        CHECK["cs"] = outer_cs
        CHECK["fn"] = outer_fn
    return func_type_of({"params": e["params"], "ret": e["ret"]})


def _mv_err(node, name):
    return StaticError(f"use of moved value '{name}'", node.get("line", 1),
                       node.get("col", 1), len(name))


def _mv_use(node, env, moved):
    nm = node["name"]
    if nm in env and nm in moved:
        raise _mv_err(node, nm)


def _mv_function(params, body, cap_env, funcs, aliases):
    """RFC 0007, seccion 4: analisis movido/vivo de un cuerpo."""
    env = dict(cap_env)
    for pr in params:
        if pr.get("change") and _type_is_linear(pr["type"], aliases):
            raise StaticError(
                "change parameter cannot have linear type",
                pr.get("line", 1), pr.get("col", 1),
                pr.get("len", len(pr["name"])),
                help="linear values (Shared/Permit) move; they cannot "
                     "be written back")
        env[pr["name"]] = pr["type"]
    _mv_block(body, env, set(), funcs, aliases)


def _mv_block(stmts, env, moved, funcs, aliases):
    snap_env = dict(env)
    entry_moved = set(moved)
    declared = set()
    for st in stmts or []:
        _mv_stmt(st, env, moved, funcs, aliases, declared)
    env.clear()
    env.update(snap_env)
    for nm in declared:
        if nm in entry_moved:
            moved.add(nm)
        else:
            moved.discard(nm)


def _mv_maybe_move_src(init, env, moved, aliases):
    if init.get("k") == "var":
        nm = init["name"]
        if nm in env and _type_is_linear(env[nm], aliases):
            moved.add(nm)


def _mv_path_use(tgt, env, moved, funcs, aliases):
    cur = tgt
    while cur.get("k") in ("field", "index"):
        if cur["k"] == "index":
            _mv_expr(cur["index"], env, moved, funcs, aliases)
        cur = cur["obj"]
    if cur.get("k") == "var":
        _mv_use(cur, env, moved)


def _mv_stmt(st, env, moved, funcs, aliases, declared):
    k = st["k"]
    if k == "vardecl":
        _mv_expr(st["init"], env, moved, funcs, aliases)
        _mv_maybe_move_src(st["init"], env, moved, aliases)
        env[st["name"]] = widen(st["type"], aliases)
        declared.add(st["name"])
        moved.discard(st["name"])
        return
    if k == "assign":
        tgt = st["target"]
        if tgt["k"] == "var":
            nm = tgt["name"]
            is_new = nm not in env
            _mv_expr(st["init"], env, moved, funcs, aliases)
            _mv_maybe_move_src(st["init"], env, moved, aliases)
            if is_new:
                ti = st["init"].get("ty")
                env[nm] = widen(ti, aliases) if ti is not None else t_any()
                declared.add(nm)
            moved.discard(nm)
            return
        _mv_path_use(tgt, env, moved, funcs, aliases)
        _mv_expr(st["init"], env, moved, funcs, aliases)
        return
    if k == "exprstmt":
        _mv_expr(st["e"], env, moved, funcs, aliases)
        return
    if k == "spawn":
        _mv_expr(st["e"], env, moved, funcs, aliases)
        return
    if k == "if":
        _mv_if_like(st["cond"], st["then"], st["else_"], env, moved,
                    funcs, aliases)
        return
    if k == "while":
        _mv_loop(st.get("cond"), st["body"], env, moved, funcs, aliases)
        return
    if k == "loop":
        _mv_loop(None, st["body"], env, moved, funcs, aliases)
        return
    if k == "each":
        _mv_each(st, env, moved, funcs, aliases)
        return
    if k == "cases":
        _mv_cases(st, env, moved, funcs, aliases)
        return
    if k == "return":
        _mv_expr(st["e"], env, moved, funcs, aliases)
        return
    if k in ("stop", "skip"):
        return
    for key, v in st.items():
        if key in ("ty", "guard", "type"):
            continue
        _mv_any(v, env, moved, funcs, aliases)


def _mv_if_like(cond, then_stmts, else_stmts, env, moved, funcs, aliases):
    _mv_expr(cond, env, moved, funcs, aliases)
    pre = set(moved)
    moved.clear()
    moved.update(pre)
    _mv_block(then_stmts, env, moved, funcs, aliases)
    then_moved = set(moved)
    then_ret = returns_always(then_stmts)
    if else_stmts is None:
        merged = set(pre) if then_ret else (pre | then_moved)
    else:
        moved.clear()
        moved.update(pre)
        _mv_block(else_stmts, env, moved, funcs, aliases)
        else_moved = set(moved)
        else_ret = returns_always(else_stmts)
        if then_ret and not else_ret:
            merged = else_moved
        elif else_ret and not then_ret:
            merged = then_moved
        else:
            merged = then_moved | else_moved
    moved.clear()
    moved.update(merged)


def _mv_loop(cond, body, env, moved, funcs, aliases):
    pre = set(moved)

    def _pass(entry):
        moved.clear()
        moved.update(entry)
        if cond is not None:
            _mv_expr(cond, env, moved, funcs, aliases)
        _mv_block(body, env, moved, funcs, aliases)
        return set(moved)

    end1 = _pass(pre)
    entry2 = pre | end1
    if entry2 != pre:
        result = pre | _pass(entry2)
    else:
        result = entry2
    moved.clear()
    moved.update(result)


def _mv_each(st, env, moved, funcs, aliases):
    _mv_expr(st["seq"], env, moved, funcs, aliases)
    sty = resolve(st["seq"].get("ty") or t_any(), aliases)
    if sty["k"] == "list":
        elem = sty["elem"]
    elif sty["k"] == "map":
        elem = sty["key"]
    else:
        elem = t_any()
    pre = set(moved)
    var = st["var"]

    def _pass(entry):
        moved.clear()
        moved.update(entry)
        had = var in env
        old_ty = env.get(var)
        was_moved = var in moved
        env[var] = widen(elem, aliases)
        moved.discard(var)
        _mv_block(st["body"], env, moved, funcs, aliases)
        if had:
            env[var] = old_ty
        else:
            env.pop(var, None)
        if was_moved:
            moved.add(var)
        else:
            moved.discard(var)
        return set(moved)

    end1 = _pass(pre)
    entry2 = pre | end1
    if entry2 != pre:
        result = pre | _pass(entry2)
    else:
        result = entry2
    moved.clear()
    moved.update(result)


def _mv_cases(st, env, moved, funcs, aliases):
    _mv_expr(st["scrut"], env, moved, funcs, aliases)
    pre = set(moved)
    ends = []
    for arm in st["arms"]:
        moved.clear()
        moved.update(pre)
        _mv_block(arm["body"], env, moved, funcs, aliases)
        ends.append((set(moved), returns_always(arm["body"])))
    if st.get("other") is not None:
        moved.clear()
        moved.update(pre)
        _mv_block(st["other"], env, moved, funcs, aliases)
        ends.append((set(moved), returns_always(st["other"])))
    merged = set(pre)
    for _end, _ret in ends:
        if not _ret:
            merged |= _end
    moved.clear()
    moved.update(merged)


def _mv_find_var(obj, name):
    if isinstance(obj, dict):
        if obj.get("k") == "var" and obj.get("name") == name:
            return obj
        for v in obj.values():
            r = _mv_find_var(v, name)
            if r is not None:
                return r
    elif isinstance(obj, (list, tuple)):
        for v in obj:
            r = _mv_find_var(v, name)
            if r is not None:
                return r
    return None


def _mv_fnlit(e, env, moved, funcs, aliases):
    caps = {}
    for nm in e.get("captures", []):
        if nm not in env:
            continue
        node = _mv_find_var(e["body"], nm) or e
        if nm in moved:
            raise _mv_err(node, nm)
        if _type_is_linear(env[nm], aliases):
            raise StaticError(
                f"linear value '{nm}' cannot be captured",
                node.get("line", 1), node.get("col", 1), len(nm),
                help="pass it as an argument (it moves) instead of "
                     "capturing it")
        caps[nm] = env[nm]
    _mv_function(e["params"], e["body"], caps, funcs, aliases)


def _mv_arg(a, env, moved, funcs, aliases, move_pos):
    if a.get("k") == "var":
        nm = a["name"]
        if nm in env:
            if nm in moved:
                raise _mv_err(a, nm)
            if move_pos:
                moved.add(nm)
        return
    _mv_expr(a, env, moved, funcs, aliases)


def _mv_call(e, env, moved, funcs, aliases):
    f = e["f"]
    args = e["args"]
    fname = f["name"] if f.get("k") == "var" else None
    if fname is not None and fname in env:
        _mv_use(f, env, moved)
    elif f.get("k") != "var":
        _mv_expr(f, env, moved, funcs, aliases)
    bname = None
    if fname is not None and fname not in env:
        _fd = funcs.get(fname)
        if _fd is not None and _fd.get("builtin") in CONC_BUILTINS:
            bname = _fd["builtin"]
    sig = None
    if bname is None:
        if fname is not None and fname not in env:
            _fd = funcs.get(fname)
            if _fd is not None and _fd.get("builtin") is None:
                sig = func_type_of(_fd)
        if sig is None and f.get("ty") is not None:
            _r = resolve(f["ty"], aliases)
            if _r["k"] == "func":
                sig = _r
    for i, a in enumerate(args):
        mv = False
        if bname is not None:
            if bname == "send" and i == 1:
                mv = True
            elif bname in ("permit", "reclaim") and i == 0:
                mv = True
        elif sig is not None and not a.get("change_arg") \
                and i < len(sig["args"]):
            mv = _type_is_linear(sig["args"][i], aliases)
        _mv_arg(a, env, moved, funcs, aliases, mv)


def _mv_expr(e, env, moved, funcs, aliases):
    if not isinstance(e, dict):
        return
    k = e.get("k")
    if k == "var":
        _mv_use(e, env, moved)
        return
    if k in ("lit", "old"):
        return
    if k == "fnlit":
        _mv_fnlit(e, env, moved, funcs, aliases)
        return
    if k == "call":
        _mv_call(e, env, moved, funcs, aliases)
        return
    if k == "if":
        _mv_if_like(e["cond"], e["then"], e["else_"], env, moved, funcs,
                    aliases)
        return
    for key, v in e.items():
        if key in ("ty", "guard", "type"):
            continue
        _mv_any(v, env, moved, funcs, aliases)


def _mv_any(obj, env, moved, funcs, aliases):
    if isinstance(obj, dict):
        if "k" in obj:
            _mv_expr(obj, env, moved, funcs, aliases)
            return
        for key, v in obj.items():
            if key in ("ty", "guard", "type"):
                continue
            _mv_any(v, env, moved, funcs, aliases)
    elif isinstance(obj, (list, tuple)):
        for v in obj:
            _mv_any(v, env, moved, funcs, aliases)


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
    if k == "old":
        nm = e["name"]
        if nm in env:
            return env[nm]
        raise StaticError(f"unknown name '{nm}'", e.get("line", 1),
                          e.get("col", 1), len(nm),
                          help="declare it or check the spelling")
    if k == "var":
        if e["name"] in env:
            CHECK["refs"].add(e["name"])
            return env[e["name"]]
        if e["name"] in aliases:
            raise StaticError(f"'{e['name']}' is a type, not a value", e["line"],
                              e.get("col", 1), len(e["name"]),
                              note="types cannot be used as values")
        if e["name"] in CHECK["funcs"]:
            _fd = CHECK["funcs"][e["name"]]
            if _fd.get("requires") or _fd.get("ensures"):
                raise StaticError(
                    f"function '{e['name']}' has contracts and cannot "
                    "be used as a value", e["line"], e["col"],
                    len(e["name"]),
                    help=f"call '{e['name']}' by name, or remove its "
                         "contracts")
            return func_type_of(_fd)
        if e["name"] in ATOMS:
            return {"k": "name", "name": e["name"]}
        raise StaticError(f"unknown name '{e['name']}'", e["line"], e.get("col", 1),
                          len(e["name"]), help="declare it or check the spelling")
    if k == "call":
        return check_call(e, aliases, statics)
    if k == "fnlit":
        return check_fnlit(e, aliases, statics)
    if k == "if":
        return check_if_expr(e, aliases, statics)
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
        for x, _t in zip(e["elems"], types):
            if _type_is_linear(_t, aliases):
                raise StaticError(
                    "linear value cannot be stored in a list",
                    x.get("line", e.get("line", 1)),
                    x.get("col", e.get("col", 1)), 1,
                    help="move the value instead of storing it in a list")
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
            if _type_is_linear(tk, aliases) \
                    or _type_is_linear(tv, aliases):
                _bad = kx if _type_is_linear(tk, aliases) else vx
                raise StaticError(
                    "linear value cannot be stored in a map",
                    _bad.get("line", e.get("line", 1)),
                    _bad.get("col", e.get("col", 1)), 1,
                    help="move the value instead of storing it in a map")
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
        if resolve(ta, aliases)["k"] == "func" or \
                resolve(tb, aliases)["k"] == "func":
            raise StaticError(
                "functions cannot be compared", e["line"], e["col"], 1,
                help="compare their results instead")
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



# ---------------------------------------------------------------- contratos (RFC 0005)
# Demostrador de predicados: intervalos + formas lineales + Fourier-Motzkin
# sobre los racionales. Tres resultados: True (demostrado), False (refutado),
# None (desconocido). Topes de la norma: LIM=2^63, 12 atomos, 48 restricciones.

from fractions import Fraction

_CP_LIM = 1 << 63
_CP_FMCAP = 1 << 124
_CP_MAXV = 12
_CP_MAXR = 48
_CP_HELP_FRAG = ("contracts may use parameters, result, old(p), literals, "
                 "+, -, *, comparisons, and, or, not, 'in' with a range, "
                 "and .len")
_CP_RTB = "contracts over Real, Text and Bytes are not allowed yet"
_CP_OPT = "contracts over optional values are not allowed yet"
_CP_GEN = "this expression is not allowed in contracts"
_CP_FINCATS = ("bool", "atom", "none", "fin", "boolnone")


class _CpSat(Exception):
    pass


class _CpCap(Exception):
    pass


def _cp_satbound(v):
    if v is None or abs(v) > _CP_LIM:
        return None
    return v


def _cp_chk(v):
    if abs(v) > _CP_LIM:
        raise _CpSat()
    return v


def cp_new_cs():
    cs = {"atoms": {}, "counter": 0, "forms": {}, "viv": {},
          "decl_iv": {}, "fin": {}, "decl_fin": {}, "cons": [],
          "len_entry": {}, "entry_atoms": {}, "atom_param": {},
          "entry_fin": {}, "len_atoms": {}, "lens": {},
          "opaque_of": {}, "opaque_ver": {}}
    if _CERT_ON:
        cs["path"] = []
    return cs


def cp_copy_cs(cs):
    if cs is None:
        return None
    res = {"atoms": dict(cs["atoms"]), "counter": cs["counter"],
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
    if "path" in cs:
        res["path"] = list(cs["path"])
    return res


# ---------------- intervalos (extremos en Z o None = abierto)

def cp_iv_add(a, b):
    return (_cp_satbound(None if a[0] is None or b[0] is None else a[0] + b[0]),
            _cp_satbound(None if a[1] is None or b[1] is None else a[1] + b[1]))


def cp_iv_neg(a):
    return (_cp_satbound(None if a[1] is None else -a[1]),
            _cp_satbound(None if a[0] is None else -a[0]))


def cp_iv_sub(a, b):
    return cp_iv_add(a, cp_iv_neg(b))


def cp_iv_mul(a, b):
    if a == (0, 0) or b == (0, 0):
        return (0, 0)
    if a[0] is None or a[1] is None or b[0] is None or b[1] is None:
        return (None, None)
    vals = [a[0] * b[0], a[0] * b[1], a[1] * b[0], a[1] * b[1]]
    return (_cp_satbound(min(vals)), _cp_satbound(max(vals)))


def cp_iv_hull(a, b):
    return (None if a[0] is None or b[0] is None else min(a[0], b[0]),
            None if a[1] is None or b[1] is None else max(a[1], b[1]))


def cp_iv_inter(a, b):
    lo = b[0] if a[0] is None else a[0] if b[0] is None else max(a[0], b[0])
    hi = b[1] if a[1] is None else a[1] if b[1] is None else min(a[1], b[1])
    return (lo, hi)


def cp_iv_tighten(iv, op, oiv):
    lo, hi = iv
    if op == "==":
        return cp_iv_inter(iv, oiv)
    if op == "<=":
        if oiv[1] is not None:
            hi = oiv[1] if hi is None else min(hi, oiv[1])
    elif op == "<":
        if oiv[1] is not None:
            b = oiv[1] - 1
            hi = b if hi is None else min(hi, b)
    elif op == ">=":
        if oiv[0] is not None:
            lo = oiv[0] if lo is None else max(lo, oiv[0])
    elif op == ">":
        if oiv[0] is not None:
            b = oiv[0] + 1
            lo = b if lo is None else max(lo, b)
    return (_cp_satbound(lo), _cp_satbound(hi))


def cp_iv_divmod(op, a, b):
    if b[0] is None or b[1] is None or b[0] <= 0 <= b[1] \
            or a[0] is None or a[1] is None:
        return (None, None)
    if op == "/":
        vals = []
        for x in (a[0], a[1]):
            for y in (b[0], b[1]):
                q = abs(x) // abs(y)
                if (x < 0) != (y < 0):
                    q = -q
                vals.append(q)
        return (_cp_satbound(min(vals) - 1), _cp_satbound(max(vals) + 1))
    m = max(abs(b[0]), abs(b[1])) - 1
    return (_cp_satbound(-m), _cp_satbound(m))


def _cp_flip_op(op):
    return {"<": ">=", "<=": ">", ">": "<=", ">=": "<",
            "==": "<>", "<>": "=="}.get(op, op)


def cp_const_int(node):
    """Valor entero de una expresion constante, o None si no lo es."""
    if not isinstance(node, dict):
        return None
    k = node.get("k")
    if k == "lit":
        v = node["v"]
        if isinstance(v, int) and not isinstance(v, bool) \
                and abs(v) <= _CP_LIM:
            return v
        return None
    if k == "neg":
        v = cp_const_int(node["a"])
        return None if v is None else -v
    if k == "bin" and node["op"] in ("+", "-", "*"):
        a = cp_const_int(node["a"])
        b = cp_const_int(node["b"])
        if a is None or b is None:
            return None
        r = a + b if node["op"] == "+" else a - b if node["op"] == "-" \
            else a * b
        return r if abs(r) <= _CP_LIM else None
    return None


def cp_flatten_atoms(node, pol, aliases):
    """Atomos de comparacion de un predicado, con polaridad aplicada.
    Devuelve items {"op","l","r"} o {"in","type","pol"}."""
    out = []
    if not isinstance(node, dict):
        return out
    k = node.get("k")
    if k == "bin" and node["op"] == "and":
        if pol:
            out += cp_flatten_atoms(node["a"], True, aliases)
            out += cp_flatten_atoms(node["b"], True, aliases)
        return out
    if k == "bin" and node["op"] == "or":
        if not pol:
            out += cp_flatten_atoms(node["a"], False, aliases)
            out += cp_flatten_atoms(node["b"], False, aliases)
        return out
    if k == "un" and node["op"] == "not":
        return cp_flatten_atoms(node["a"], not pol, aliases)
    if k == "bin" and node["op"] in ("<", "<=", ">", ">=", "==", "<>"):
        op = node["op"] if pol else _cp_flip_op(node["op"])
        out.append({"op": op, "l": node["a"], "r": node["b"]})
        return out
    if k == "in":
        out.append({"in": node["a"], "type": node["type"], "pol": pol})
        return out
    return out


def cp_interval_type(t, aliases):
    """Intervalo de un tipo (categorias enteras); (None, None) si no aplica."""
    if t is None:
        return (None, None)
    t = resolve(t, aliases)
    k = t["k"]
    if k == "range":
        lo = t["lo"]
        hi = t["hi"] if t["closed"] else t["hi"] - 1
        if lo > hi:
            return (None, None)
        return (_cp_satbound(lo), _cp_satbound(hi))
    if k == "base" and t["name"] == "Int":
        return (-(1 << 63), (1 << 63) - 1)
    if k == "where":
        iv = cp_interval_type(t["base"], aliases)
        var = t["var"]
        for at in cp_flatten_atoms(t["pred"], True, aliases):
            if "in" in at:
                a = at["in"]
                if at["pol"] and a.get("k") == "var" and a["name"] == var:
                    rt = resolve(at["type"], aliases)
                    if rt["k"] == "range":
                        hiv = rt["hi"] if rt["closed"] else rt["hi"] - 1
                        iv = cp_iv_tighten(iv, ">=", (rt["lo"], rt["lo"]))
                        iv = cp_iv_tighten(iv, "<=", (hiv, hiv))
                continue
            op, l, r = at["op"], at["l"], at["r"]
            for side, other, rev in ((l, r, False), (r, l, True)):
                if side.get("k") == "var" and side["name"] == var:
                    c = cp_const_int(other)
                    if c is not None:
                        eff = _cp_flip_op(op) if rev else op
                        iv = cp_iv_tighten(iv, eff, (c, c))
        return iv
    if k == "union":
        if _has_none(t, aliases):
            return (None, None)
        return cp_iv_hull(cp_interval_type(t["a"], aliases),
                          cp_interval_type(t["b"], aliases))
    if k == "inter":
        if _has_none(t, aliases):
            return (None, None)
        return cp_iv_inter(cp_interval_type(t["a"], aliases),
                           cp_interval_type(t["b"], aliases))
    return (None, None)


def cp_leaf_cats(t, aliases, _seen=None):
    if t is None:
        return {"other"}
    if _seen is None:
        _seen = set()
    if id(t) in _seen:
        return {"other"}
    _seen = _seen | {id(t)}
    t = resolve(t, aliases)
    k = t["k"]
    if k == "base":
        return {{"Int": "int", "Bool": "bool", "Real": "real",
                 "Text": "text", "Bytes": "bytes"}.get(t["name"], "other")}
    if k == "range":
        return {"int"}
    if k == "where":
        return cp_leaf_cats(t["base"], aliases, _seen)
    if k == "name":
        return {"atom"}
    if k == "none":
        return {"none"}
    if k == "union":
        return cp_leaf_cats(t["a"], aliases, _seen) \
            | cp_leaf_cats(t["b"], aliases, _seen)
    if k == "inter":
        return cp_leaf_cats(t["a"], aliases, _seen) \
            & cp_leaf_cats(t["b"], aliases, _seen) or {"other"}
    return {k}


def cp_cat(t, aliases):
    s = cp_leaf_cats(t, aliases)
    if len(s) == 1:
        return next(iter(s))
    if s == {"int", "none"}:
        return "intnone"
    if s == {"bool", "none"}:
        return "boolnone"
    if s <= {"atom", "none"} or s <= {"bool", "atom", "none"}:
        return "fin"
    return "other"


def cp_finset_type(t, aliases, _seen=None):
    """Conjunto finito de valores de un tipo, o None si es infinito/top."""
    if t is None:
        return None
    if _seen is None:
        _seen = set()
    if id(t) in _seen:
        return None
    _seen = _seen | {id(t)}
    t = resolve(t, aliases)
    k = t["k"]
    if k == "base" and t["name"] == "Bool":
        return frozenset({True, False})
    if k == "name":
        return frozenset({t["name"]})
    if k == "none":
        return frozenset({NONE_VALUE})
    if k == "union":
        a = cp_finset_type(t["a"], aliases, _seen)
        b = cp_finset_type(t["b"], aliases, _seen)
        return None if a is None or b is None else a | b
    if k == "inter":
        a = cp_finset_type(t["a"], aliases, _seen)
        b = cp_finset_type(t["b"], aliases, _seen)
        return None if a is None or b is None else a & b
    if k == "where":
        base = cp_finset_type(t["base"], aliases, _seen)
        if base is None:
            return None
        out = set()
        for v in base:
            ev = Atom(v) if isinstance(v, str) else v
            try:
                val, _ = eval_node(t["pred"], {t["var"]: ev}, aliases)
            except Exception:
                val = False
            if val is True:
                out.add(v)
        return frozenset(out)
    return None


# ---------------- formas lineales

def cp_fconst(k):
    _cp_chk(k)
    return {"c": {}, "k": k, "e": (0, 0)}


def cp_fcopy(f):
    return {"c": dict(f["c"]), "k": f["k"], "e": f["e"]}


def _cp_eadd(x, y):
    return None if x is None or y is None else _cp_chk(x + y)


def cp_fadd(a, b):
    c = dict(a["c"])
    for at, v in b["c"].items():
        nv = _cp_chk(c.get(at, 0) + v)
        if nv:
            c[at] = nv
        elif at in c:
            del c[at]
    return {"c": c, "k": _cp_chk(a["k"] + b["k"]),
            "e": (_cp_eadd(a["e"][0], b["e"][0]),
                  _cp_eadd(a["e"][1], b["e"][1]))}


def cp_fscale(a, m):
    if m == 0:
        return {"c": {}, "k": 0, "e": (0, 0)}
    _cp_chk(m)
    c = {}
    for at, v in a["c"].items():
        nv = _cp_chk(v * m)
        if nv:
            c[at] = nv
    elo, ehi = a["e"]
    if m > 0:
        e = (None if elo is None else _cp_chk(m * elo),
             None if ehi is None else _cp_chk(m * ehi))
    else:
        e = (None if ehi is None else _cp_chk(m * ehi),
             None if elo is None else _cp_chk(m * elo))
    return {"c": c, "k": _cp_chk(a["k"] * m), "e": e}


def cp_fsub(a, b):
    return cp_fadd(a, cp_fscale(b, -1))


def cp_opaque(cs, iv, varname=None):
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


def cp_form_interval(f, cs):
    acc = (f["k"], f["k"])
    if cs is not None:
        for at, c in f["c"].items():
            iv = cs["atoms"].get(at, (None, None))
            pn = cs["atom_param"].get(at)
            if pn is not None and pn in cs["viv"]:
                iv = cs["viv"][pn]
            acc = cp_iv_add(acc, cp_iv_mul((c, c), iv))
    else:
        if f["c"]:
            return (None, None)
    return cp_iv_add(acc, f["e"])


def cp_lookup_named(callnode):
    f = callnode.get("f") if isinstance(callnode, dict) else None
    if f and f.get("k") == "var":
        nm = f["name"]
        if nm not in CHECK.get("types", {}):
            fd = CHECK.get("funcs", {}).get(nm)
            if fd is not None and fd.get("builtin") is None:
                return fd
    return None


def cp_len_interval(node, cs, aliases):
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


def cp_interval_eval(node, cs, aliases):
    """Intervalo de una expresion Int usando el estado de flujo."""
    if not isinstance(node, dict):
        return (None, None)
    k = node.get("k")
    if k == "lit":
        v = node["v"]
        if isinstance(v, int) and not isinstance(v, bool):
            return (_cp_satbound(v), _cp_satbound(v))
        return (None, None)
    if k == "var":
        if cs is not None and node["name"] in cs["viv"]:
            return cs["viv"][node["name"]]
        return cp_interval_type(node.get("ty"), aliases)
    if k == "neg":
        return cp_iv_neg(cp_interval_eval(node["a"], cs, aliases))
    if k == "field" and node.get("name") == "len":
        return cp_len_interval(node["a"], cs, aliases)
    if k == "bin":
        op = node["op"]
        ia = cp_interval_eval(node["a"], cs, aliases)
        ib = cp_interval_eval(node["b"], cs, aliases)
        if op == "+":
            return cp_iv_add(ia, ib)
        if op == "-":
            return cp_iv_sub(ia, ib)
        if op == "*":
            return cp_iv_mul(ia, ib)
        if op in ("/", "%"):
            return cp_iv_divmod(op, ia, ib)
        return cp_interval_type(node.get("ty"), aliases)
    if k == "call":
        iv = cp_interval_type(node.get("ty"), aliases)
        fd = cp_lookup_named(node)
        if fd is not None and fd.get("result_bounds"):
            iv = cp_iv_inter(iv, fd["result_bounds"])
        return iv
    ty = node.get("ty")
    return cp_interval_type(ty, aliases) if ty is not None else (None, None)


def cp_int_form(node, cs, aliases):
    try:
        return _cp_int_form(node, cs, aliases)
    except _CpSat:
        return cp_opaque(cs, cp_interval_eval(node, cs, aliases))


def _cp_int_form(node, cs, aliases):
    k = node.get("k")
    if k == "lit":
        v = node["v"]
        if isinstance(v, int) and not isinstance(v, bool):
            return cp_fconst(v)
        return cp_opaque(cs, cp_interval_eval(node, cs, aliases))
    if k == "var":
        if cs is not None and node["name"] in cs["forms"]:
            return cp_fcopy(cs["forms"][node["name"]])
        if cs is not None and node["name"] in cs["viv"]:
            iv = cs["viv"][node["name"]]
        else:
            iv = cp_interval_type(node.get("ty"), aliases)
        return cp_opaque(cs, iv, node["name"])
    if k == "neg":
        return cp_fscale(_cp_int_form(node["a"], cs, aliases), -1)
    if k == "bin" and node["op"] in ("+", "-", "*"):
        lf = _cp_int_form(node["a"], cs, aliases)
        rf = _cp_int_form(node["b"], cs, aliases)
        if node["op"] == "+":
            return cp_fadd(lf, rf)
        if node["op"] == "-":
            return cp_fsub(lf, rf)
        if not lf["c"]:
            return cp_fscale(rf, lf["k"])
        if not rf["c"]:
            return cp_fscale(lf, rf["k"])
        return cp_opaque(cs, cp_interval_eval(node, cs, aliases))
    return cp_opaque(cs, cp_interval_eval(node, cs, aliases))


# ---------------- Fourier-Motzkin

def _cp_trit_of_set(s):
    if s is None:
        return None
    if s == {True}:
        return True
    if s == {False}:
        return False
    return None


def _cp_feasible(forms_le0, cs):
    rows = []
    vars_set = set()
    err_bounds = []

    def add_form(f):
        coeffs = dict(f["c"])
        elo, ehi = f["e"]
        if (elo, ehi) != (0, 0):
            eid = f"e{len(err_bounds)}"
            err_bounds.append((eid, elo, ehi))
            coeffs[eid] = coeffs.get(eid, 0) + 1
        for at in coeffs:
            vars_set.add(at)
        rows.append((coeffs, -f["k"]))

    for f in forms_le0:
        add_form(f)
    for at in sorted(vars_set):
        if at.startswith("e") and at[1:].isdigit():
            continue
        iv = cs["atoms"].get(at, (None, None)) if cs is not None \
            else (None, None)
        if iv[1] is not None:
            rows.append(({at: 1}, iv[1]))
        if iv[0] is not None:
            rows.append(({at: -1}, -iv[0]))
    for (eid, elo, ehi) in err_bounds:
        if ehi is not None:
            rows.append(({eid: 1}, ehi))
        if elo is not None:
            rows.append(({eid: -1}, -elo))
    seen = set()
    urows = []
    for c, r in rows:
        if abs(r) > _CP_FMCAP:
            raise _CpCap()
        for v in c.values():
            if abs(v) > _CP_FMCAP:
                raise _CpCap()
        key = (tuple(sorted(c.items())), r)
        if key not in seen:
            seen.add(key)
            urows.append((c, r))
    if len(vars_set) > _CP_MAXV or len(urows) > _CP_MAXR:
        raise _CpCap()
    return _cp_fm(urows, vars_set)


def _cp_fm(rows, vars_set):
    rows = [({k: Fraction(v) for k, v in c.items() if v != 0}, Fraction(r))
            for c, r in rows]
    for v in sorted(vars_set):
        pos = []
        neg = []
        zero = []
        for c, r in rows:
            cv = c.get(v, 0)
            if cv > 0:
                pos.append((c, r))
            elif cv < 0:
                neg.append((c, r))
            else:
                zero.append((c, r))
        new = list(zero)
        for pc, pr in pos:
            ap = pc[v]
            for nc, nr in neg:
                an = nc[v]
                mp = -an
                mn = ap
                c = {}
                for key in set(pc) | set(nc):
                    if key == v:
                        continue
                    val = mp * pc.get(key, 0) + mn * nc.get(key, 0)
                    if val:
                        if abs(val.numerator) > _CP_FMCAP \
                                or val.denominator > _CP_FMCAP:
                            raise _CpCap()
                        c[key] = val
                rhs = mp * pr + mn * nr
                if abs(rhs.numerator) > _CP_FMCAP \
                        or rhs.denominator > _CP_FMCAP:
                    raise _CpCap()
                new.append((c, rhs))
                if len(new) > _CP_MAXR:
                    raise _CpCap()
        rows = new
    return all(r >= 0 for c, r in rows)


def _cp_form_plus(f, delta):
    return {"c": dict(f["c"]), "k": f["k"] + delta, "e": f["e"]}


# ---------------- certificado (RFC 0006): registro de testigos ----------------
_CERT_ON = False
_CERT_SITES = []
_CERT_ENTRIES = []
_CERT_CTX = []
_CERT_TEXT = None
_CERT_MODULES = None
_CERT_I128 = (1 << 127) - 1


def _gcd2(a, b):
    while b:
        a, b = b, a % b
    return a


def _cert_begin():
    global _CERT_TEXT
    if _CERT_SITES:
        del _CERT_SITES[:]
    if _CERT_ENTRIES:
        del _CERT_ENTRIES[:]
    if _CERT_CTX:
        del _CERT_CTX[:]
    _CERT_TEXT = None


def _cert_ctx_push(name):
    if _CERT_ON:
        _CERT_CTX.append(name)


def _cert_ctx_pop():
    if _CERT_ON and _CERT_CTX:
        _CERT_CTX.pop()


def _cert_site_push(kind, name, line, col):
    if not _CERT_ON:
        return
    cs = CHECK.get("cs")
    path = list(cs["path"]) if cs is not None and "path" in cs else []
    ctx = _CERT_CTX[-1] if _CERT_CTX else "top"
    _CERT_SITES.append({"kind": kind, "name": name, "line": line,
                        "col": col, "ctx": ctx, "path": path})


def _cert_site_pop():
    if _CERT_ON and _CERT_SITES:
        _CERT_SITES.pop()


def _cert_canon(coeffs, rhs):
    items = [(a, Fraction(v)) for a, v in coeffs.items() if v != 0]
    r = Fraction(rhs)
    lcm = 1
    for _a, c in items:
        lcm = lcm * c.denominator // _gcd2(lcm, c.denominator)
    lcm = lcm * r.denominator // _gcd2(lcm, r.denominator)
    ints = [(a, int(c * lcm)) for a, c in items]
    ri = int(r * lcm)
    g = 0
    for _a, v in ints:
        g = _gcd2(g, abs(v))
    g = _gcd2(g, abs(ri))
    if g > 1:
        ints = [(a, v // g) for a, v in ints]
        ri //= g
    return (dict(ints), ri)


def _cert_finset_of(at, cs, fin_extra):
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


def _cert_tracked_fm(rows, vars_set):
    """Como _cp_fm pero siguiendo los pesos de cada fila. Devuelve los
    pesos de una fila constante negativa, o None si es factible."""
    n = len(rows)
    cur = []
    for idx, (c, r) in enumerate(rows):
        w = [Fraction(0)] * n
        w[idx] = Fraction(1)
        cur.append((dict(c), r, w))
    for v in sorted(vars_set):
        pos, neg, zero = [], [], []
        for item in cur:
            cv = item[0].get(v, 0)
            if cv > 0:
                pos.append(item)
            elif cv < 0:
                neg.append(item)
            else:
                zero.append(item)
        new = list(zero)
        for pc, pr, pw in pos:
            ap = pc[v]
            for nc, nr, nw in neg:
                an = nc[v]
                mp = -an
                mn = ap
                c = {}
                for key in set(pc) | set(nc):
                    if key == v:
                        continue
                    val = mp * pc.get(key, 0) + mn * nc.get(key, 0)
                    if val:
                        if abs(val.numerator) > _CP_FMCAP \
                                or val.denominator > _CP_FMCAP:
                            raise _CpCap()
                        c[key] = val
                rhs = mp * pr + mn * nr
                if abs(rhs.numerator) > _CP_FMCAP \
                        or rhs.denominator > _CP_FMCAP:
                    raise _CpCap()
                new.append((c, rhs,
                            [mp * a + mn * b for a, b in zip(pw, nw)]))
                if len(new) > 2048:
                    raise _CpCap()
        cur = new
    for c, r, w in cur:
        if not c and r < 0:
            return w
    return None


def _cert_entry(goal_form, cons, cs, fin_extra):
    """Entrada Farkas canonica para (goal_form <= 0) contra cons, o None
    si el sistema de emision no es infactible. Lanza StaticError si los
    pesos no caben en la aritmetica del verificador (RFC 0006, sec. 2)."""
    site = _CERT_SITES[-1]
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
        fs = _cert_finset_of(at, cs, fin_extra)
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
        cc, rr = _cert_canon(c, r)
        key = (tuple(sorted(cc.items())), rr)
        if key in seen:
            continue
        seen.add(key)
        hyp_rows.append((origin, cc, rr))
    goal_row = _cert_canon(grow[0], grow[1])
    fm_rows = [({a: Fraction(v) for a, v in c.items()}, Fraction(r))
               for (_o, c, r) in hyp_rows]
    fm_rows.append(({a: Fraction(v) for a, v in goal_row[0].items()},
                    Fraction(goal_row[1])))
    try:
        w = _cert_tracked_fm(fm_rows, vars_set)
    except _CpCap:
        raise StaticError("certificate exceeds verifier bounds",
                          site["line"], site["col"], 1,
                          help="simplify the contracts so their proofs "
                               "fit the verifier limits")
    if w is None:
        return None
    order_w = [w[-1]] + list(w[:-1])
    lcm = 1
    for x in order_w:
        lcm = lcm * x.denominator // _gcd2(lcm, x.denominator)
    ints = [int(x * lcm) for x in order_w]
    g = 0
    for v in ints:
        g = _gcd2(g, abs(v))
    if g > 1:
        ints = [v // g for v in ints]
    if ints[0] <= 0 or any(v < 0 for v in ints):
        return None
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
    hyps_r = []
    for origin, c, r in hyp_rows:
        o2 = origin
        for pre in ("interval:", "fin:", "eps:"):
            if o2.startswith(pre):
                o2 = pre + rename(o2[len(pre):])
                break
        hyps_r.append((o2, ren_row((c, r))))
    seq = [goal_r] + [row for (_o, row) in hyps_r]
    accs = {}
    acc_r = 0
    bad = False
    for idx, (c, r) in enumerate(seq):
        wgt = ints[idx]
        if abs(wgt) > _CERT_I128:
            bad = True
            break
        for a, v in c.items():
            p = wgt * v
            if abs(p) > _CERT_I128:
                bad = True
                break
            accs[a] = accs.get(a, 0) + p
            if abs(accs[a]) > _CERT_I128:
                bad = True
                break
        if bad:
            break
        pr = wgt * r
        if abs(pr) > _CERT_I128:
            bad = True
            break
        acc_r += pr
        if abs(acc_r) > _CERT_I128:
            bad = True
            break
    if bad:
        raise StaticError("certificate exceeds verifier bounds",
                          site["line"], site["col"], 1,
                          help="simplify the contracts so their proofs "
                               "fit the verifier limits")
    return {"site": (site["kind"], site["name"], site["line"],
                     site["col"]),
            "ctx": site["ctx"], "path": list(site["path"]),
            "goal": goal_r, "hyps": hyps_r, "weights": ints}


def _cert_hook(goal_form, cons, cs, fin_extra):
    if not _CERT_ON or not _CERT_SITES:
        return
    e = _cert_entry(goal_form, cons, cs, fin_extra)
    if e is not None:
        _CERT_ENTRIES.append(e)


def _cert_bool_form(node, cmap):
    k = node.get("k") if isinstance(node, dict) else None
    if k == "lit":
        v = node.get("v")
        if v is True:
            return cp_fconst(1)
        if v is False:
            return cp_fconst(0)
        if isinstance(v, int) and not isinstance(v, bool):
            return cp_fconst(v)
        return None
    if k == "var":
        nm = node["name"]
        if nm == "result":
            f = cmap.get("result_f")
            if f is not None:
                return cp_fcopy(f)
            return {"c": {"result": 1}, "k": 0, "e": (0, 0)}
        f = cmap.get("params_f", {}).get(nm)
        if f is not None:
            return cp_fcopy(f)
        f = cmap.get("params_bf", {}).get(nm)
        if f is not None:
            return cp_fcopy(f)
        return {"c": {f"b:{nm}": 1}, "k": 0, "e": (0, 0)}
    if k == "old":
        f = cmap.get("old_f", {}).get(node["name"])
        if f is not None:
            return cp_fcopy(f)
        return {"c": {f"b:old:{node['name']}": 1}, "k": 0, "e": (0, 0)}
    if k == "un" and node.get("op") == "not":
        f = _cert_bool_form(node["a"], cmap)
        return None if f is None else cp_fsub(cp_fconst(1), f)
    if k == "neg":
        f = _cert_bool_form(node["a"], cmap)
        return None if f is None else cp_fscale(f, -1)
    return cp_contract_int_form(node, cmap)


def _cert_bool_expr_form(arg, cs, aliases):
    k = arg.get("k") if isinstance(arg, dict) else None
    if k == "lit":
        v = arg.get("v")
        if v is True:
            return cp_fconst(1)
        if v is False:
            return cp_fconst(0)
        if isinstance(v, int) and not isinstance(v, bool):
            return cp_fconst(v)
        return None
    if k == "var":
        if cs is not None and arg["name"] in cs["forms"]:
            return cp_fcopy(cs["forms"][arg["name"]])
        return {"c": {f"b:{arg['name']}": 1}, "k": 0, "e": (0, 0)}
    if k == "un" and arg.get("op") == "not":
        f = _cert_bool_expr_form(arg["a"], cs, aliases)
        return None if f is None else cp_fsub(cp_fconst(1), f)
    if k == "neg":
        f = _cert_bool_expr_form(arg["a"], cs, aliases)
        return None if f is None else cp_fscale(f, -1)
    return cp_int_form(arg, cs, aliases)


def _cert_fin_cmp(fa, fb, op, t, cmap):
    """Emite las entradas Farkas de una hoja decidida por conjuntos
    finitos (sin FM en el productor original)."""
    if not _CERT_ON or not _CERT_SITES or fa is None or fb is None:
        return
    cs = cmap.get("cs")
    cons = cmap.get("cons", [])
    fin_extra = {}
    for at in list(fa["c"]) + list(fb["c"]):
        if at == "result":
            fin_extra[at] = cmap.get("result_fin")
    D = cp_fsub(fa, fb)
    nD = cp_fscale(D, -1)

    def neg(X):
        return _cp_form_plus(cp_fscale(X, -1), 1)

    goals = []
    if op == "<=":
        goals = [neg(D)] if t else [D]
    elif op == "<":
        D1 = _cp_form_plus(D, 1)
        goals = [neg(D1)] if t else [D1]
    elif op == ">=":
        goals = [neg(nD)] if t else [nD]
    elif op == ">":
        E1 = _cp_form_plus(nD, 1)
        goals = [neg(E1)] if t else [E1]
    elif op == "==":
        goals = [neg(D), neg(nD)] if t else [("ref", D), ("ref", nD)]
    elif op == "<>":
        goals = [("ref", D), ("ref", nD)] if t else [neg(D), neg(nD)]
    else:
        return
    for g in goals:
        if isinstance(g, tuple):
            e = _cert_entry(g[1], cons, cs, fin_extra)
            if e is not None:
                _CERT_ENTRIES.append(e)
                break
        else:
            e = _cert_entry(g, cons, cs, fin_extra)
            if e is not None:
                _CERT_ENTRIES.append(e)



def _cert_aux_cmap(cs, aliases):
    return {"cs": cs, "aliases": aliases,
            "params_f": dict(cs["forms"]) if cs is not None else {},
            "params_fin": dict(cs["fin"]) if cs is not None else {},
            "old_f": {},
            "old_fin": dict(cs["entry_fin"]) if cs is not None else {},
            "result_f": None, "result_fin": None,
            "len_iv": dict(cs["len_entry"]) if cs is not None else {},
            "len_form": {nm: {"c": {at: 1}, "k": 0, "e": (0, 0)}
                         for nm, at in cs["len_atoms"].items()}
            if cs is not None else {},
            "result_len": (0, None),
            "cons": list(cs["cons"]) if cs is not None else []}


def _cert_aux_push(node, cs):
    path = list(cs["path"]) if cs is not None and "path" in cs else []
    ctx = _CERT_CTX[-1] if _CERT_CTX else "top"
    a = node.get("a") or {}
    nm = a["name"] if a.get("k") == "var" else "-"
    _CERT_SITES.append({"kind": "finproof", "name": nm,
                        "line": node.get("line", 1),
                        "col": node.get("col", 1),
                        "ctx": ctx, "path": path})


def _cert_aux_cmp(fa, fb, op, t, node, cs, aliases):
    if not _CERT_ON or _CERT_SITES or cs is None:
        return
    _cert_aux_push(node, cs)
    try:
        _cert_fin_cmp(fa, fb, op, t, _cert_aux_cmap(cs, aliases))
    finally:
        _CERT_SITES.pop()

def _cert_row_text(row):
    c, r = row
    if not c:
        return f"0 <= {r}"
    terms = " ".join(f"{c[a]}*{a}" for a in sorted(c))
    return f"{terms} <= {r}"


def _cert_build(src_bytes):
    global _CERT_TEXT
    import hashlib
    _seen = set()
    _uniq = []
    for e in _CERT_ENTRIES:
        _gk = (tuple(sorted(e["goal"][0].items())), e["goal"][1])
        _hk = tuple(sorted((o, tuple(sorted(r[0].items())), r[1])
                            for o, r in e["hyps"]))
        _kk = (e["site"], e["ctx"], tuple(e["path"]), _gk, _hk,
               tuple(e["weights"]))
        if _kk in _seen:
            continue
        _seen.add(_kk)
        _uniq.append(e)
    sites = {}
    for e in _uniq:
        sites.setdefault(e["site"], []).append(e)
    keys = sorted(sites.keys(), key=lambda k: (k[2], k[3], k[0], k[1]))
    if _CERT_MODULES:
        lines = ["TINO-CERT-2",
                 f"source-sha256 {hashlib.sha256(src_bytes).hexdigest()}",
                 "target-sha256 none",
                 f"modules {len(_CERT_MODULES)}"]
        for _k, _h in enumerate(_CERT_MODULES, 1):
            lines.append(f"module {_k} {_h}")
        lines.append(f"entries {len(_uniq)}")
    else:
        lines = ["TINO-CERT-1",
                 f"source-sha256 {hashlib.sha256(src_bytes).hexdigest()}",
                 "target-sha256 none",
                 f"entries {len(_uniq)}"]
    n = 0
    for k in keys:
        kind, name, ln, col = k
        for e in sites[k]:
            lines.append(f"entry e{n}")
            n += 1
            lines.append(f"site {kind} {name} {ln}:{col}")
            lines.append("path " + e["ctx"]
                         + "".join(" " + d for d in e["path"]))
            lines.append("goal " + _cert_row_text(e["goal"]))
            for origin, row in e["hyps"]:
                lines.append(f"hyp {origin} {_cert_row_text(row)}")
            lines.append("weights "
                         + " ".join(str(w) for w in e["weights"]))
    lines.append("end")
    _CERT_TEXT = "\n".join(lines) + "\n"


def cp_prove_le(E, cons, cs):
    """True: E<=0 demostrado. False: refutado. None: desconocido."""
    plain = [f for (f, _o) in cons] if cons else []
    try:
        negE = _cp_form_plus(cp_fscale(E, -1), 1)
        if not _cp_feasible(plain + [negE], cs):
            _cert_hook(negE, cons, cs, None)
            return True
        if not _cp_feasible(plain + [E], cs):
            _cert_hook(E, cons, cs, None)
            return False
        return None
    except (_CpCap, _CpSat):
        return None


def cp_prove_cmp(fa, fb, op, cons, cs):
    try:
        D = cp_fsub(fa, fb)
        if op == "<=":
            return cp_prove_le(D, cons, cs)
        if op == "<":
            return cp_prove_le(_cp_form_plus(D, 1), cons, cs)
        if op == ">=":
            return cp_prove_le(cp_fscale(D, -1), cons, cs)
        if op == ">":
            return cp_prove_le(_cp_form_plus(cp_fscale(D, -1), 1),
                               cons, cs)
        if op in ("==", "<>"):
            a = cp_prove_le(D, cons, cs)
            b = cp_prove_le(cp_fscale(D, -1), cons, cs)
            if a is True and b is True:
                r = True
            elif a is False or b is False:
                r = False
            else:
                r = None
            if op == "<>" and r is not None:
                return not r
            return r
    except _CpSat:
        return None
    return None


def _cp_and3(a, b):
    if a is False or b is False:
        return False
    if a is True and b is True:
        return True
    return None


def _cp_or3(a, b):
    if a is True or b is True:
        return True
    if a is False and b is False:
        return False
    return None


def _cp_flip3(a):
    return None if a is None else (not a)


# ---------------- conjuntos finitos en el cuerpo (para el estado de flujo)

def cp_finset_body(node, cs, aliases):
    k = node.get("k")
    if k == "lit":
        return frozenset({node["v"]})
    if k == "var":
        nm = node["name"]
        if cs is not None and nm in cs["fin"]:
            return cs["fin"][nm]
        return cp_finset_type(node.get("ty"), aliases)
    if k == "un" and node["op"] == "not":
        s = cp_finset_body(node["a"], cs, aliases)
        if s is None:
            return None
        return frozenset({not x for x in s if isinstance(x, bool)})
    if k == "bin" and node["op"] in ("and", "or"):
        a = cp_finset_body(node["a"], cs, aliases)
        b = cp_finset_body(node["b"], cs, aliases)
        if a is None or b is None:
            return None
        if node["op"] == "and":
            return frozenset({(x and y) for x in a for y in b
                              if isinstance(x, bool) and isinstance(y, bool)})
        return frozenset({(x or y) for x in a for y in b
                          if isinstance(x, bool) and isinstance(y, bool)})
    if k == "bin" and node["op"] in ("<", "<=", ">", ">=", "==", "<>") \
            or k == "in":
        t = cp_bool_body(node, cs, aliases)
        if t is True:
            return frozenset({True})
        if t is False:
            return frozenset({False})
        return frozenset({True, False})
    return cp_finset_type(node.get("ty"), aliases)


def cp_bool_body(node, cs, aliases):
    k = node.get("k")
    cons = list(cs["cons"]) if cs is not None else []
    if k == "lit":
        v = node["v"]
        return v if isinstance(v, bool) else None
    if k == "var":
        nm = node["name"]
        if cs is not None and nm in cs["fin"]:
            return _cp_trit_of_set(cs["fin"][nm])
        return _cp_trit_of_set(cp_finset_type(node.get("ty"), aliases))
    if k == "un" and node["op"] == "not":
        return _cp_flip3(cp_bool_body(node["a"], cs, aliases))
    if k == "bin" and node["op"] in ("and", "or"):
        a = cp_bool_body(node["a"], cs, aliases)
        b = cp_bool_body(node["b"], cs, aliases)
        return _cp_and3(a, b) if node["op"] == "and" else _cp_or3(a, b)
    if k == "bin" and node["op"] in ("<", "<=", ">", ">=", "==", "<>"):
        ca = cp_cat(node["a"].get("ty"), aliases)
        cb = cp_cat(node["b"].get("ty"), aliases)
        if ca == "int" and cb == "int":
            _fa = cp_int_form(node["a"], cs, aliases)
            _fb = cp_int_form(node["b"], cs, aliases)
            _t = cp_prove_cmp(_fa, _fb, node["op"], cons, cs)
            if _t is not None:
                _cert_aux_cmp(_fa, _fb, node["op"], _t, node, cs, aliases)
            return _t
        if node["op"] in ("==", "<>"):
            fa = cp_finset_body(node["a"], cs, aliases)
            fb = cp_finset_body(node["b"], cs, aliases)
            if fa is None or fb is None:
                return None
            res = {(x == y) for x in fa for y in fb}
            r = True if res == {True} else False if res == {False} \
                else None
            return (not r) if (node["op"] == "<>" and r is not None) else r
        return None
    if k == "in":
        rt = resolve(node["type"], aliases)
        if rt["k"] != "range":
            return None
        lo = rt["lo"]
        hi = rt["hi"] if rt["closed"] else rt["hi"] - 1
        f = cp_int_form(node["a"], cs, aliases)
        try:
            t1 = cp_prove_cmp(f, cp_fconst(lo), ">=", cons, cs)
            t2 = cp_prove_cmp(f, cp_fconst(hi), "<=", cons, cs)
        except _CpSat:
            return None
        _t = _cp_and3(t1, t2)
        if _t is not None and _CERT_ON and not _CERT_SITES and cs is not None:
            _cert_aux_push(node, cs)
            try:
                _cmap = _cert_aux_cmap(cs, aliases)
                if t1 is not None:
                    _cert_fin_cmp(f, cp_fconst(lo), ">=", t1, _cmap)
                if t2 is not None:
                    _cert_fin_cmp(f, cp_fconst(hi), "<=", t2, _cmap)
            finally:
                _CERT_SITES.pop()
        return _t
    return _cp_trit_of_set(cp_finset_type(node.get("ty"), aliases))


# ---------------- evaluacion de contratos (con sustituciones)

def cp_contract_int_form(node, cmap):
    try:
        return _cp_cif(node, cmap)
    except _CpSat:
        return cp_opaque(cmap.get("cs"), (None, None))


def _cp_cif(node, cmap):
    cs = cmap.get("cs")
    k = node.get("k")
    if k == "lit":
        v = node["v"]
        if isinstance(v, int) and not isinstance(v, bool):
            return cp_fconst(v)
        return cp_opaque(cs, (None, None))
    if k == "var":
        nm = node["name"]
        if nm == "result":
            f = cmap.get("result_f")
            return cp_fcopy(f) if f is not None \
                else cp_opaque(cs, (None, None))
        f = cmap.get("params_f", {}).get(nm)
        if f is not None:
            return cp_fcopy(f)
        return cp_opaque(cs, (None, None))
    if k == "old":
        f = cmap.get("old_f", {}).get(node["name"])
        return cp_fcopy(f) if f is not None else cp_opaque(cs, (None, None))
    if k == "neg":
        return cp_fscale(_cp_cif(node["a"], cmap), -1)
    if k == "field" and node.get("name") == "len":
        obj = node["a"]
        _nm = None
        if obj.get("k") == "var" and obj["name"] != "result":
            _nm = obj["name"]
        elif obj.get("k") == "old":
            _nm = obj["name"]
        _lf = cmap.get("len_form", {})
        if _nm is not None and _nm in _lf:
            return cp_fcopy(_lf[_nm])
        return cp_opaque(cs, cp_contract_len(obj, cmap))
    if k == "bin" and node["op"] in ("+", "-", "*"):
        lf = _cp_cif(node["a"], cmap)
        rf = _cp_cif(node["b"], cmap)
        if node["op"] == "+":
            return cp_fadd(lf, rf)
        if node["op"] == "-":
            return cp_fsub(lf, rf)
        if not lf["c"]:
            return cp_fscale(rf, lf["k"])
        if not rf["c"]:
            return cp_fscale(lf, rf["k"])
        return cp_opaque(cs, cp_iv_mul(cp_form_interval(lf, cs),
                                       cp_form_interval(rf, cs)))
    return cp_opaque(cs, (None, None))


def cp_contract_len(obj, cmap):
    if isinstance(obj, dict):
        if obj.get("k") == "var":
            nm = obj["name"]
            if nm == "result":
                return cmap.get("result_len", (0, None))
            return cmap.get("len_iv", {}).get(nm, (0, None))
        if obj.get("k") == "old":
            return cmap.get("len_iv", {}).get(obj["name"], (0, None))
    return (0, None)


def cp_contract_finset(node, cmap):
    k = node.get("k")
    if k == "lit":
        return frozenset({node["v"]})
    if k == "var":
        nm = node["name"]
        if nm == "result":
            return cmap.get("result_fin")
        fs = cmap.get("params_fin", {}).get(nm)
        if fs is not None or nm in cmap.get("params_fin", {}):
            return fs
        ty = node.get("ty")
        if ty is not None and resolve(ty, cmap.get("aliases", {}))["k"] \
                == "name":
            return frozenset({resolve(ty, cmap["aliases"])["name"]})
        return None
    if k == "old":
        return cmap.get("old_fin", {}).get(node["name"])
    if k in ("bin", "un", "in"):
        t = cp_contract_bool(node, cmap)
        if t is True:
            return frozenset({True})
        if t is False:
            return frozenset({False})
        return frozenset({True, False})
    return None


def cp_contract_bool(node, cmap):
    cs = cmap.get("cs")
    cons = cmap.get("cons", [])
    aliases = cmap.get("aliases", {})
    k = node.get("k")
    if k == "lit":
        v = node["v"]
        return v if isinstance(v, bool) else None
    if k == "var":
        nm = node["name"]
        if nm == "result":
            t = _cp_trit_of_set(cmap.get("result_fin"))
            if t is not None:
                _cert_fin_cmp(_cert_bool_form(node, cmap), cp_fconst(1),
                              "==", t, cmap)
            return t
        if nm in cmap.get("params_fin", {}):
            t = _cp_trit_of_set(cmap["params_fin"][nm])
            if t is not None:
                _cert_fin_cmp(_cert_bool_form(node, cmap), cp_fconst(1),
                              "==", t, cmap)
            return t
        return _cp_trit_of_set(cp_contract_finset(node, cmap))
    if k == "old":
        t = _cp_trit_of_set(cmap.get("old_fin", {}).get(node["name"]))
        if t is not None:
            _cert_fin_cmp(_cert_bool_form(node, cmap), cp_fconst(1),
                          "==", t, cmap)
        return t
    if k == "un" and node["op"] == "not":
        return _cp_flip3(cp_contract_bool(node["a"], cmap))
    if k == "bin" and node["op"] in ("and", "or"):
        a = cp_contract_bool(node["a"], cmap)
        b = cp_contract_bool(node["b"], cmap)
        return _cp_and3(a, b) if node["op"] == "and" else _cp_or3(a, b)
    if k == "bin" and node["op"] in ("<", "<=", ">", ">=", "==", "<>"):
        ca = cp_cat(node["a"].get("ty"), aliases)
        cb = cp_cat(node["b"].get("ty"), aliases)
        if ca == "int" and cb == "int":
            return cp_prove_cmp(cp_contract_int_form(node["a"], cmap),
                                cp_contract_int_form(node["b"], cmap),
                                node["op"], cons, cs)
        if node["op"] in ("==", "<>"):
            fa = cp_contract_finset(node["a"], cmap)
            fb = cp_contract_finset(node["b"], cmap)
            if fa is None or fb is None:
                return None
            res = {(x == y) for x in fa for y in fb}
            r = True if res == {True} else False if res == {False} \
                else None
            if r is not None:
                _cert_fin_cmp(_cert_bool_form(node["a"], cmap),
                              _cert_bool_form(node["b"], cmap),
                              node["op"],
                              (not r) if node["op"] == "<>" else r, cmap)
            return (not r) if (node["op"] == "<>" and r is not None) \
                else r
        return None
    if k == "in":
        rt = resolve(node["type"], aliases)
        if rt["k"] != "range":
            return None
        lo = rt["lo"]
        hi = rt["hi"] if rt["closed"] else rt["hi"] - 1
        f = cp_contract_int_form(node["a"], cmap)
        try:
            t1 = cp_prove_cmp(f, cp_fconst(lo), ">=", cons, cs)
            t2 = cp_prove_cmp(f, cp_fconst(hi), "<=", cons, cs)
        except _CpSat:
            return None
        return _cp_and3(t1, t2)
    return _cp_trit_of_set(cp_contract_finset(node, cmap))


def cp_prove_clauses(clauses, cmap):
    """True: todas demostradas. False: alguna refutada. None: desconocido."""
    status = True
    for cl in clauses:
        t = cp_contract_bool(cl, cmap)
        if t is False:
            return False
        if t is None:
            status = None
    return status


def cp_extract_cons(node, form_func, aliases, pol=True):
    """Restricciones (formas <= 0) de los atomos de un predicado."""
    out = []
    if not isinstance(node, dict):
        return out
    k = node.get("k")
    if k == "bin" and node["op"] == "and":
        if pol:
            out += cp_extract_cons(node["a"], form_func, aliases, True)
            out += cp_extract_cons(node["b"], form_func, aliases, True)
        return out
    if k == "bin" and node["op"] == "or":
        if not pol:
            out += cp_extract_cons(node["a"], form_func, aliases, False)
            out += cp_extract_cons(node["b"], form_func, aliases, False)
        return out
    if k == "un" and node["op"] == "not":
        return cp_extract_cons(node["a"], form_func, aliases, not pol)
    if k == "bin" and node["op"] in ("<", "<=", ">", ">=", "==", "<>"):
        op = node["op"] if pol else _cp_flip_op(node["op"])
        if op == "<>":
            return out
        try:
            fa = form_func(node["a"])
            fb = form_func(node["b"])
            if fa is None or fb is None:
                return out
            D = cp_fsub(fa, fb)
            if op == "<=":
                out.append(D)
            elif op == "<":
                out.append(_cp_form_plus(D, 1))
            elif op == ">=":
                out.append(cp_fscale(D, -1))
            elif op == ">":
                out.append(_cp_form_plus(cp_fscale(D, -1), 1))
            elif op == "==":
                out.append(D)
                out.append(cp_fscale(D, -1))
        except _CpSat:
            return out
        return out
    if k == "in" and pol:
        rt = resolve(node["type"], aliases)
        if rt["k"] != "range":
            return out
        lo = rt["lo"]
        hi = rt["hi"] if rt["closed"] else rt["hi"] - 1
        try:
            f = form_func(node["a"])
            if f is None:
                return out
            out.append(_cp_form_plus(cp_fscale(f, -1), lo))
            out.append(_cp_form_plus(f, -hi))
        except _CpSat:
            return out
        return out
    return out


def cp_node_mentions(node, nm):
    if isinstance(node, dict):
        if node.get("k") == "var" and node.get("name") == nm:
            return True
        return any(cp_node_mentions(v, nm) for v in node.values())
    if isinstance(node, (list, tuple)):
        return any(cp_node_mentions(v, nm) for v in node)
    return False


def cp_refine_viv(cs, exprs, aliases):
    """Refina viv[] con atomos 'variable <cmp> expresion' hasta punto fijo."""
    if cs is None:
        return
    atoms = []
    for (e, pol) in exprs:
        atoms += cp_flatten_atoms(e, pol, aliases)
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
                rt = resolve(at["type"], aliases)
                if rt["k"] != "range":
                    continue
                hiv = rt["hi"] if rt["closed"] else rt["hi"] - 1
                new = cp_iv_inter(cs["viv"][a["name"]],
                                  (_cp_satbound(rt["lo"]),
                                   _cp_satbound(hiv)))
                if new != cs["viv"][a["name"]]:
                    cs["viv"][a["name"]] = new
                    changed = True
                continue
            op, l, r = at["op"], at["l"], at["r"]
            for side, other, rev in ((l, r, False), (r, l, True)):
                if side.get("k") != "var":
                    continue
                nm = side["name"]
                if nm not in cs["viv"] or cp_node_mentions(other, nm):
                    continue
                oiv = cp_interval_eval(other, cs, aliases)
                eff = _cp_flip_op(op) if rev else op
                if eff == "<>":
                    continue
                new = cp_iv_tighten(cs["viv"][nm], eff, oiv)
                if new != cs["viv"][nm]:
                    cs["viv"][nm] = new
                    changed = True
        if not changed:
            break


def _cp_bool_conjuncts(node, pol, out):
    if not isinstance(node, dict):
        return
    k = node.get("k")
    if k == "bin" and node["op"] == "and" and pol:
        _cp_bool_conjuncts(node["a"], True, out)
        _cp_bool_conjuncts(node["b"], True, out)
        return
    if k == "bin" and node["op"] == "or" and not pol:
        _cp_bool_conjuncts(node["a"], False, out)
        _cp_bool_conjuncts(node["b"], False, out)
        return
    if k == "un" and node["op"] == "not":
        _cp_bool_conjuncts(node["a"], not pol, out)
        return
    if k == "var":
        out.append(("varbool", node, pol))
        return
    if k == "bin" and node["op"] in ("==", "<>"):
        eff = (node["op"] == "==") == pol
        out.append(("eq", node["a"], node["b"], eff))


def cp_refine_fin_from(cs, expr, pol, aliases):
    """Refina cs['fin'] con coyunturas Bool/atomos de un predicado."""
    if cs is None:
        return
    items = []
    _cp_bool_conjuncts(expr, pol, items)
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
                want = frozenset({True}) if want_true \
                    else frozenset({False})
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
                    ofs = cp_finset_body(other, cs, aliases)
                    if ofs is None:
                        continue
                    new = (cs["fin"][nm] & ofs) if eff \
                        else (cs["fin"][nm] - ofs)
                    if new != cs["fin"][nm]:
                        cs["fin"][nm] = new
                        changed = True
        if not changed:
            break


# ---------------- estado de flujo: altas, resets, fusiones, ramas

def cp_set_var(name, expr, expr_ty, declared_ty, subset_yes, aliases):
    cs = CHECK.get("cs")
    if cs is None:
        return
    cat = cp_cat(expr_ty, aliases) if expr_ty is not None else "other"
    dcat = cp_cat(declared_ty, aliases) if declared_ty is not None \
        else None
    if cat == "int" or dcat == "int":
        if declared_ty is not None:
            decl_iv = cp_interval_type(declared_ty, aliases)
        elif name in cs["decl_iv"]:
            decl_iv = cs["decl_iv"][name]
        else:
            decl_iv = cp_interval_type(widen(expr_ty, aliases), aliases)
        f = cp_int_form(expr, cs, aliases)
        fi = cp_form_interval(f, cs)
        viv = cp_iv_inter(fi, decl_iv)
        cs["forms"][name] = f if subset_yes else cp_opaque(cs, viv, name)
        cs["viv"][name] = viv
        cs["decl_iv"][name] = decl_iv
        cs["fin"].pop(name, None)
        cs["decl_fin"].pop(name, None)
    elif cat in _CP_FINCATS or dcat in _CP_FINCATS:
        fs = cp_finset_body(expr, cs, aliases)
        if declared_ty is not None:
            dfs = cp_finset_type(declared_ty, aliases)
        elif name in cs["decl_fin"]:
            dfs = cs["decl_fin"][name]
        else:
            dfs = cp_finset_type(widen(expr_ty, aliases), aliases)
        if fs is not None and dfs is not None:
            fs = fs & dfs
        cs["fin"][name] = fs
        cs["decl_fin"][name] = dfs
        cs["forms"].pop(name, None)
        cs["viv"].pop(name, None)
        cs["decl_iv"].pop(name, None)
    elif cat in ("list", "map", "text") \
            or dcat in ("list", "map", "text"):
        cs["lens"][name] = cp_len_interval(expr, cs, aliases)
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


def cp_reset_var(cs, name):
    if cs is None:
        return
    if name in cs["decl_iv"]:
        iv = cs["decl_iv"][name]
        cs["forms"][name] = cp_opaque(cs, iv, name)
        cs["viv"][name] = iv
    if name in cs["decl_fin"]:
        cs["fin"][name] = cs["decl_fin"][name]
    if name in cs["lens"]:
        cs["lens"][name] = (0, None)


def cp_set_loop_var(cs, name, elem_ty, aliases):
    cat = cp_cat(elem_ty, aliases)
    if cat == "int":
        iv = cp_interval_type(elem_ty, aliases)
        cs["forms"][name] = cp_opaque(cs, iv, name)
        cs["viv"][name] = iv
        cs["decl_iv"][name] = iv
    elif cat in _CP_FINCATS:
        fs = cp_finset_type(elem_ty, aliases)
        cs["fin"][name] = fs
        cs["decl_fin"][name] = fs
    elif cat in ("list", "map", "text"):
        cs["lens"][name] = (0, None)


def cp_merge_many(states, pre, aliases):
    res = cp_copy_cs(pre)
    for s in states:
        for at, iv in s["atoms"].items():
            res["atoms"][at] = iv
        res["counter"] = max(res["counter"], s["counter"])
        res["opaque_of"].update(s["opaque_of"])
        for _vn, _vc in s["opaque_ver"].items():
            res["opaque_ver"][_vn] = max(
                res["opaque_ver"].get(_vn, 0), _vc)
    for nm in list(pre["forms"].keys()):
        fl = [s["forms"].get(nm) for s in states]
        vl = [s["viv"].get(nm, pre["viv"].get(nm)) for s in states]
        if fl and all(f is not None and f == fl[0] for f in fl):
            res["forms"][nm] = cp_fcopy(fl[0])
            res["viv"][nm] = vl[0]
        else:
            hull = None
            for v in vl:
                if v is not None:
                    hull = v if hull is None else cp_iv_hull(hull, v)
            if hull is None:
                hull = pre["viv"].get(nm, (None, None))
            res["forms"][nm] = cp_opaque(res, hull, nm)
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
            hull = v if hull is None else cp_iv_hull(hull, v)
        if hull is not None:
            res["lens"][nm] = hull
    return res


def cp_apply_branch(cs, cond, pol, aliases, dec=None):
    def ff(e):
        return cp_int_form(e, cs, aliases)
    cs["cons"] = list(cs["cons"]) + [
        (f, "branch:%d:%s" % (cond.get("line", 1), "T" if pol else "F"))
        for f in cp_extract_cons(cond, ff, aliases, pol)]
    if dec is not None and "path" in cs:
        cs["path"].append(dec)
    cp_refine_viv(cs, [(cond, pol)], aliases)
    cp_refine_fin_from(cs, cond, pol, aliases)


def cp_assigned_vars(stmts):
    out = set()

    def walk(obj):
        if isinstance(obj, dict):
            k = obj.get("k")
            if k == "fnlit":
                return
            if k == "assign":
                root = obj.get("target")
                while isinstance(root, dict) \
                        and root.get("k") in ("field", "index"):
                    root = root.get("obj") or root.get("a")
                if isinstance(root, dict) and root.get("k") == "var":
                    out.add(root["name"])
            if k == "call":
                for a in obj.get("args", []):
                    if isinstance(a, dict) and a.get("change_arg") \
                            and a.get("k") == "var":
                        out.add(a["name"])
            for v in obj.values():
                walk(v)
        elif isinstance(obj, (list, tuple)):
            for v in obj:
                walk(v)

    walk(stmts)
    return out


def _cp_entry_maps(params, aliases, cs):
    params_f = {}
    params_fin = {}
    for prm in params:
        nm = prm["name"]
        ty = prm["type"]
        cat = cp_cat(ty, aliases)
        if cat == "int":
            at = f"p:{nm}"
            iv = cp_interval_type(ty, aliases)
            cs["atoms"][at] = iv
            cs["entry_atoms"][nm] = at
            cs["atom_param"][at] = nm
            f = {"c": {at: 1}, "k": 0, "e": (0, 0)}
            cs["forms"][nm] = f
            cs["viv"][nm] = iv
            cs["decl_iv"][nm] = iv
            params_f[nm] = f
        elif cat in _CP_FINCATS:
            fs = cp_finset_type(ty, aliases)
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


def cp_init_fundef_cs(fd, aliases):
    cs = cp_new_cs()
    params_f, params_fin = _cp_entry_maps(fd["params"], aliases, cs)
    cmap = {"cs": cs, "aliases": aliases, "params_f": params_f,
            "params_fin": params_fin, "old_f": dict(params_f),
            "old_fin": dict(params_fin), "result_f": None,
            "result_fin": None, "len_iv": dict(cs["len_entry"]),
            "len_form": {nm: {"c": {at: 1}, "k": 0, "e": (0, 0)}
                         for nm, at in cs["len_atoms"].items()},
            "result_len": (0, None), "cons": []}
    cons = []
    for cl in fd.get("requires", []):
        cons += [(f, "clause:" + fd["name"]) for f in cp_extract_cons(
            cl, lambda e: cp_contract_int_form(e, cmap), aliases, True)]
    cs["cons"] = cons
    cp_refine_viv(cs, [(cl, True) for cl in fd.get("requires", [])],
                  aliases)
    for cl in fd.get("requires", []):
        cp_refine_fin_from(cs, cl, True, aliases)
    for nm in cs["entry_fin"]:
        if nm in cs["fin"]:
            cs["entry_fin"][nm] = cs["fin"][nm]
    return cs


def cp_init_fnlit_cs(e, outer_cs, outer_t, aliases):
    cs = cp_new_cs()
    _cp_entry_maps(e["params"], aliases, cs)
    pnames = {p["name"] for p in e["params"]}
    for nm, ty in outer_t.items():
        if nm in pnames:
            continue
        if outer_cs is not None and nm in outer_cs["forms"]:
            iv = outer_cs["viv"].get(
                nm, cp_form_interval(outer_cs["forms"][nm], outer_cs))
            cs["forms"][nm] = cp_opaque(cs, iv, nm)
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
    if "path" in cs and outer_cs is not None and "path" in outer_cs:
        cs["path"] = list(outer_cs["path"]) + [
            f"fnlit:{e.get('line', 1)}"]
    return cs


def cp_prove_call(fd, argnodes, cs, aliases):
    params_f = {}
    params_fin = {}
    len_iv = {}
    for prm, arg in zip(fd["params"], argnodes):
        nm = prm["name"]
        if cp_cat(prm["type"], aliases) == "int":
            params_f[nm] = cp_int_form(arg, cs, aliases)
        params_fin[nm] = cp_finset_body(arg, cs, aliases)
        len_iv[nm] = cp_len_interval(arg, cs, aliases)
    cmap = {"cs": cs, "aliases": aliases, "params_f": params_f,
            "params_fin": params_fin, "old_f": {}, "old_fin": {},
            "result_f": None, "result_fin": None, "len_iv": len_iv,
            "result_len": (0, None), "cons": list(cs["cons"])}
    if _CERT_ON:
        cmap["params_bf"] = {
            prm["name"]: _cert_bool_expr_form(arg, cs, aliases)
            for prm, arg in zip(fd["params"], argnodes)}
    return cp_prove_clauses(fd.get("requires", []), cmap)


def cp_prove_ensures(fd, cs, aliases, result_f, result_fin, result_len):
    if cs is None or not fd.get("ensures"):
        return True
    old_f = {}
    for nm, at in cs["entry_atoms"].items():
        old_f[nm] = {"c": {at: 1}, "k": 0, "e": (0, 0)}
    params_fin = dict(cs["entry_fin"])
    params_fin.update(cs["fin"])
    cmap = {"cs": cs, "aliases": aliases,
            "params_f": dict(cs["forms"]), "params_fin": params_fin,
            "old_f": old_f, "old_fin": dict(cs["entry_fin"]),
            "result_f": result_f, "result_fin": result_fin,
            "len_iv": dict(cs["len_entry"]), "result_len": result_len,
            "len_form": {nm: {"c": {at: 1}, "k": 0, "e": (0, 0)}
                         for nm, at in cs["len_atoms"].items()},
            "cons": list(cs["cons"])}
    return cp_prove_clauses(fd.get("ensures", []), cmap)


def cp_implicit_result(fd, ret_ty, cs, aliases):
    body = fd["body"]
    last = body[-1] if body else None
    if last is not None and last.get("k") == "exprstmt":
        e = last["e"]
        if e.get("k") == "lit" and e["v"] is NONE_VALUE:
            return None, frozenset({NONE_VALUE}), (0, None)
        return (cp_int_form(e, cs, aliases),
                cp_finset_body(e, cs, aliases),
                cp_len_interval(e, cs, aliases))
    return (cp_opaque(cs, cp_interval_type(ret_ty, aliases)), None,
            (0, None))


# ---------------- validacion de contratos en las firmas (pase de firmas)

def _cp_frag_len(node):
    k = node.get("k")
    if k == "var":
        return len(node["name"])
    if k == "old":
        return 4 + len(node["name"]) + 1
    if k == "lit":
        v = node["v"]
        if v is NONE_VALUE:
            return 4
        if v is True:
            return 4
        if v is False:
            return 5
        return max(1, len(fmt(v)))
    if k == "bin":
        return len(node["op"])
    if k == "un":
        return len(node["op"])
    if k == "neg":
        return 1
    if k == "in":
        return 2
    if k == "field":
        return len(node["name"])
    if k == "call":
        f = node.get("f")
        return len(f["name"]) if isinstance(f, dict) \
            and f.get("k") == "var" else 1
    return 1


def cp_solve_result_bounds(fd, aliases):
    ret_t = fd["ret"] if fd["ret"] is not None else t_none()
    iv = cp_interval_type(ret_t, aliases)
    if not fd.get("ensures"):
        return iv
    mini = cp_new_cs()
    params_f, _ = _cp_entry_maps(fd["params"], aliases, mini)
    mini["atoms"]["R"] = iv
    cmap = {"cs": mini, "aliases": aliases, "params_f": params_f,
            "params_fin": {}, "old_f": dict(params_f), "old_fin": {},
            "result_f": {"c": {"R": 1}, "k": 0, "e": (0, 0)},
            "result_fin": None, "len_iv": dict(mini["len_entry"]),
            "result_len": (0, None), "cons": []}
    lo, hi = iv
    for clause in fd["ensures"]:
        for at in cp_flatten_atoms(clause, True, aliases):
            if "in" in at:
                a = at["in"]
                if at["pol"] and a.get("k") == "var" \
                        and a["name"] == "result":
                    rt = resolve(at["type"], aliases)
                    if rt["k"] == "range":
                        hiv = rt["hi"] if rt["closed"] else rt["hi"] - 1
                        lo = rt["lo"] if lo is None else max(lo, rt["lo"])
                        hi = hiv if hi is None else min(hi, hiv)
                continue
            op = at["op"]
            if op == "<>":
                continue
            try:
                fa = cp_contract_int_form(at["l"], cmap)
                fb = cp_contract_int_form(at["r"], cmap)
                D = cp_fsub(fa, fb)
            except _CpSat:
                continue
            if set(D["c"].keys()) - {"R"}:
                continue
            les = []
            if op in ("<=", "=="):
                les.append(D)
            if op == "<":
                les.append(_cp_form_plus(D, 1))
            if op in (">=", "=="):
                les.append(cp_fscale(D, -1))
            if op == ">":
                les.append(_cp_form_plus(cp_fscale(D, -1), 1))
            for E in les:
                c = E["c"].get("R", 0)
                elo = E["e"][0]
                if c == 0 or elo is None:
                    continue
                thr = Fraction(-E["k"] - elo, c)
                if c > 0:
                    b = thr.numerator // thr.denominator
                    hi = b if hi is None else min(hi, b)
                else:
                    b = -((-thr.numerator) // thr.denominator)
                    lo = b if lo is None else max(lo, b)
    return (_cp_satbound(lo), _cp_satbound(hi))


def cp_validate_contracts(fd, funcs, aliases):
    _err_context(fd)
    params = {p["name"]: (p["type"], p["change"]) for p in fd["params"]}
    ret_t = fd["ret"] if fd["ret"] is not None else t_none()

    def frag_err(node, note):
        raise StaticError("contract is outside the provable fragment",
                          node.get("line", 1), node.get("col", 1),
                          _cp_frag_len(node), note=note,
                          help=_CP_HELP_FRAG)

    def bad_cat(node):
        cat = cp_cat(node.get("ty"), aliases)
        if cat in ("real", "text", "bytes"):
            frag_err(node, _CP_RTB)
        if cat == "intnone":
            frag_err(node, _CP_OPT)

    def val(node, kind):
        k = node["k"]
        ty = node.get("ty")
        if k == "lit":
            v = node["v"]
            if isinstance(v, float):
                frag_err(node, _CP_RTB)
            if isinstance(v, (str, bytes)):
                frag_err(node, _CP_RTB)
            return
        if k == "var":
            nm = node["name"]
            if nm == "result":
                if kind == "requires":
                    frag_err(node, "'result' is only allowed in 'ensures'")
                cat = cp_cat(ty, aliases)
                if cat in ("real", "text", "bytes"):
                    frag_err(node, _CP_RTB)
                if cat == "intnone":
                    frag_err(node, _CP_OPT)
                if cat in ("list", "map", "struct", "func"):
                    frag_err(node, _CP_GEN)
                return
            if nm in params:
                cat = cp_cat(params[nm][0], aliases)
                if cat in ("real", "text", "bytes") or cat == "intnone" \
                        or cat in ("list", "map", "struct", "func"):
                    bad_cat(node)
                    frag_err(node, _CP_GEN)
                return
            if ty is not None:
                rt = resolve(ty, aliases)
                if rt["k"] == "name":
                    return
                if rt["k"] == "func":
                    frag_err(node, "functions cannot be used in contracts")
            frag_err(node, _CP_GEN)
        if k == "old":
            if kind == "requires":
                frag_err(node, "'old' is only allowed in 'ensures', "
                               "applied to a parameter")
            cat = cp_cat(ty, aliases)
            if cat in ("real", "text", "bytes") or cat == "intnone" \
                    or cat in ("list", "map", "struct", "func"):
                bad_cat(node)
                frag_err(node, _CP_GEN)
            return
        if k == "bin":
            op = node["op"]
            if op in ("/", "%"):
                frag_err(node, "division and modulo are not allowed "
                               "in contracts")
            val(node["a"], kind)
            val(node["b"], kind)
            if op in ("and", "or"):
                for side in (node["a"], node["b"]):
                    if subset3(side["ty"], t_base("Bool"), aliases) \
                            != "yes":
                        frag_err(side, _CP_GEN)
                return
            ca = cp_cat(node["a"].get("ty"), aliases)
            cb = cp_cat(node["b"].get("ty"), aliases)
            if op in ("<", "<=", ">", ">="):
                if ca != "int" or cb != "int":
                    bad_cat(node["a"] if ca != "int" else node["b"])
                    frag_err(node, _CP_GEN)
            elif op in ("==", "<>"):
                if ca == "int" and cb == "int":
                    pass
                elif ca in _CP_FINCATS and cb in _CP_FINCATS:
                    pass
                else:
                    bad_cat(node["a"] if ca not in ("int",) + _CP_FINCATS
                            else node["b"])
                    frag_err(node, _CP_GEN)
            else:
                if ca != "int" or cb != "int":
                    bad_cat(node["a"] if ca != "int" else node["b"])
                    frag_err(node, _CP_GEN)
            return
        if k == "un":
            val(node["a"], kind)
            return
        if k == "neg":
            val(node["a"], kind)
            cat = cp_cat(node["a"].get("ty"), aliases)
            if cat != "int":
                bad_cat(node["a"])
                frag_err(node, _CP_GEN)
            return
        if k == "in":
            val(node["a"], kind)
            if resolve(node["type"], aliases)["k"] != "range":
                frag_err(node, "only ranges are allowed after 'in' "
                               "in contracts")
            return
        if k == "field":
            if node["name"] != "len":
                frag_err(node, "only '.len' is allowed in contracts")
            obj = node["a"]
            lennote = ("'.len' in contracts applies to a parameter "
                       "or 'old(parameter)'")
            if obj["k"] == "var":
                nm = obj["name"]
                if nm == "result":
                    if kind == "requires":
                        frag_err(obj, "'result' is only allowed "
                                      "in 'ensures'")
                    if cp_cat(obj.get("ty"), aliases) \
                            not in ("list", "map", "text"):
                        frag_err(obj, lennote)
                    return
                if nm in params:
                    if cp_cat(params[nm][0], aliases) \
                            not in ("list", "map", "text"):
                        frag_err(obj, lennote)
                    if kind == "ensures" and params[nm][1]:
                        frag_err(obj, "'len' of a 'change' parameter "
                                      "is only allowed through "
                                      "'old(p)' in 'ensures'")
                    return
                frag_err(obj, lennote)
            elif obj["k"] == "old":
                if kind == "requires":
                    frag_err(obj, "'old' is only allowed in 'ensures', "
                                  "applied to a parameter")
                nm = obj["name"]
                if nm not in params or cp_cat(params[nm][0], aliases) \
                        not in ("list", "map", "text"):
                    frag_err(obj, lennote)
                return
            else:
                frag_err(obj, lennote)
            return
        if k == "call":
            frag_err(node, "calls are not allowed in contracts")
        if k == "index":
            frag_err(node, "indexing is not allowed in contracts")
        frag_err(node, _CP_GEN)

    for kind in ("requires", "ensures"):
        for clause in fd.get(kind, []):
            env = {nm: ty for nm, (ty, _ch) in params.items()}
            env["result"] = ret_t
            old_refs = CHECK["refs"]
            old_funcs = CHECK["funcs"]
            old_cs = CHECK.get("cs")
            old_types = CHECK["types"]
            old_mut = CHECK["mut"]
            CHECK["refs"] = set()
            CHECK["funcs"] = funcs
            CHECK["cs"] = None
            CHECK["types"] = dict(env)
            CHECK["mut"] = {nm: {"change": ch, "loop": False,
                                  "param": True}
                            for nm, (_ty, ch) in params.items()}
            try:
                t = check_expr(clause, aliases, env, [])
            finally:
                CHECK["refs"] = old_refs
                CHECK["funcs"] = old_funcs
                CHECK["cs"] = old_cs
                CHECK["types"] = old_types
                CHECK["mut"] = old_mut
            if subset3(t, t_base("Bool"), aliases) != "yes":
                raise type_mismatch(clause, t, t_base("Bool"), aliases,
                                    f"'{kind}' must be a Bool expression")
            val(clause, kind)
    fd["result_bounds"] = cp_solve_result_bounds(fd, aliases)


# ---------------------------------------------------------------- evaluacion (seccion 6)

class _Return(Exception):
    def __init__(self, value):
        self.value = value


class _Stop(Exception):
    pass


class _Skip(Exception):
    pass


class FunctionRef:
    """Referencia a una funcion nombrada (se guarda como valor)."""
    __slots__ = ("name",)

    def __init__(self, name):
        self.name = name


class Closure:
    """Literal de funcion con capturas por copia (RFC 0003, seccion 5)."""
    __slots__ = ("params", "ret", "body", "caps", "names")

    def __init__(self, params, ret, body, caps, names=()):
        self.params = params
        self.ret = ret
        self.body = body
        self.caps = caps
        self.names = names


FUNCS = {}     # nombre -> nodo fundef o {"builtin": "print"} (por corrida)
OUTPUT = []    # lineas de 'print' en orden de aparicion
DEPTH = 0      # profundidad de llamadas; limite 1000 (RFC 0003, seccion 8)
_MISSING = object()


def call_function(fd, args, caller_env, line, aliases, arg_nodes=None,
                  count=True):
    """Ejecuta un fundef o un literal; aplica el limite de pila, el valor
    de retorno y la escritura de parametros 'change' (seccion 4)."""
    global DEPTH
    if isinstance(fd, dict) and fd.get("builtin") == "print":
        OUTPUT.append(" ".join(fmt(v) for v in args))
        return NONE_VALUE
    if isinstance(fd, Closure):
        params, body = fd.params, fd.body
        scope = dict(fd.caps)
    else:
        params, body = fd["params"], fd["body"]
        scope = {}
    if len(args) != len(params):
        raise RuntimeFail(
            f"function takes {len(params)} arguments but {len(args)} were "
            f"given (line {line})")
    for i, pr in enumerate(params):
        av = args[i]
        an = arg_nodes[i] if arg_nodes is not None else None
        if pr["change"] and not (an is not None and an.get("change_arg")):
            # firma 'change' pero sin 'change' en la llamada: el callee
            # trabaja sobre una copia; sus escrituras no salen (0003, 4)
            scope[pr["name"]] = cpy(av)
        else:
            scope[pr["name"]] = av
    if count:
        DEPTH += 1
        if DEPTH > 1000:
            DEPTH -= 1
            raise RuntimeFail(f"call stack overflow (line {line})")
    try:
        try:
            v = eval_block(body, scope, aliases)
        except _Return as r:
            v = r.value
    finally:
        if count:
            DEPTH -= 1
    if arg_nodes is not None:
        for pr, an in zip(params, arg_nodes):
            if pr["change"] and an is not None and an.get("change_arg"):
                caller_env[an["name"]] = scope[pr["name"]]
    return v


class ChanVal:
    """Handle de canal (RFC 0007, seccion 2): cola acotada FIFO."""
    __slots__ = ("cap", "queue", "send_waiters", "recv_waiters")

    def __init__(self, cap):
        self.cap = cap
        self.queue = deque()
        self.send_waiters = deque()
        self.recv_waiters = deque()


class BlockVal:
    """El bloque mutable tras una capacidad Shared/Permit (seccion 3)."""
    __slots__ = ("value",)

    def __init__(self, value):
        self.value = value


class CapVal:
    """Capacidad viva (handle Shared o Permit) sobre un BlockVal."""
    __slots__ = ("block",)

    def __init__(self, block):
        self.block = block


class _Task:
    __slots__ = ("tid", "thread", "run_evt", "sched_evt", "state", "exc",
                 "depth", "block_line", "result", "pending")

    def __init__(self, tid):
        self.tid = tid
        self.thread = None
        self.run_evt = threading.Event()
        self.sched_evt = threading.Event()
        self.state = "ready"
        self.exc = None
        self.depth = 0
        self.block_line = 1
        self.result = None
        self.pending = None


class _Sched:
    """Scheduler FIFO cooperativo (RFC 0007, seccion 5.1)."""

    def __init__(self):
        self.ready = deque()
        self.tasks = []
        self.next_id = 0

    def new_task(self, fn):
        t = _Task(self.next_id)
        self.next_id += 1

        def _run():
            t.run_evt.wait()
            t.run_evt.clear()
            try:
                fn()
            except BaseException as ex:
                t.exc = ex
            t.state = "done"
            t.depth = DEPTH
            t.sched_evt.set()

        th = threading.Thread(target=_run, daemon=True)
        t.thread = th
        th.start()
        self.tasks.append(t)
        self.ready.append(t)
        return t


_CUR_SCHED = None
_CUR_TASK = None


def _sched_wake(t):
    if t.state == "blocked":
        t.state = "ready"
        _CUR_SCHED.ready.append(t)


def _sched_block(line):
    global DEPTH
    t = _CUR_TASK
    t.depth = DEPTH
    t.state = "blocked"
    t.block_line = line
    t.sched_evt.set()
    t.run_evt.wait()
    t.run_evt.clear()
    DEPTH = t.depth
    t.state = "run"


def _chan_send(ch, v, line):
    t = _CUR_TASK
    if ch.recv_waiters:
        rt = ch.recv_waiters.popleft()
        rt.result = v
        _sched_wake(rt)
        return
    if len(ch.queue) < ch.cap:
        ch.queue.append(v)
        return
    t.pending = (ch, v)
    ch.send_waiters.append(t)
    _sched_block(line)
    t.pending = None


def _chan_recv(ch, line):
    t = _CUR_TASK
    if ch.queue:
        v = ch.queue.popleft()
        if ch.send_waiters:
            st = ch.send_waiters.popleft()
            ch.queue.append(st.pending[1])
            st.pending = None
            _sched_wake(st)
        return v
    if ch.cap == 0 and ch.send_waiters:
        st = ch.send_waiters.popleft()
        v = st.pending[1]
        st.pending = None
        _sched_wake(st)
        return v
    ch.recv_waiters.append(t)
    _sched_block(line)
    v = t.result
    t.result = None
    return v


def _run_scheduler(main_fn):
    global _CUR_SCHED, _CUR_TASK, DEPTH
    try:
        threading.stack_size(64 * 1024 * 1024)
    except (ValueError, RuntimeError):
        pass
    sched = _Sched()
    _CUR_SCHED = sched
    sched.new_task(main_fn)
    try:
        while True:
            alive = [t for t in sched.tasks if t.state != "done"]
            if not alive:
                break
            if not sched.ready:
                first = min(alive, key=lambda t: t.tid)
                raise RuntimeFail(f"deadlock (line {first.block_line})")
            t = sched.ready.popleft()
            if t.state == "done":
                continue
            _CUR_TASK = t
            t.state = "run"
            DEPTH = t.depth
            t.run_evt.set()
            t.sched_evt.wait()
            t.sched_evt.clear()
            t.depth = DEPTH
            if t.state == "done" and t.exc is not None:
                raise t.exc
    finally:
        _CUR_SCHED = None
        _CUR_TASK = None


def _eval_lib_builtin(name, e, env, aliases):
    line = e.get("line", 1)
    vals = [eval_node(a, env, aliases)[0] for a in e["args"]]
    if name == "channel":
        if vals[0] < 0:
            raise RuntimeFail(f"channel capacity (line {line})")
        return ChanVal(vals[0])
    if name == "send":
        _chan_send(vals[0], vals[1], line)
        return NONE_VALUE
    if name == "recv":
        return _chan_recv(vals[0], line)
    if name == "shared":
        return CapVal(BlockVal(cpy(vals[0])))
    if name == "permit":
        return vals[0]
    if name == "reclaim":
        return vals[0]
    if name == "get":
        return cpy(vals[0].block.value)
    if name == "set":
        vals[0].block.value = cpy(vals[1])
        return NONE_VALUE
    if name == "push":
        xs = vals[0]
        if not isinstance(xs, list):
            raise RuntimeFail(
                f"value {fmt(xs)} does not fit [Any] (line {line})")
        return xs + [vals[1]]
    if name == "read":
        try:
            with open(vals[0], "rb") as fh:
                return fh.read()
        except OSError:
            raise RuntimeFail(f"cannot read '{vals[0]}' (line {line})")
    if name == "save":
        try:
            with open(vals[0], "wb") as fh:
                fh.write(vals[1])
        except OSError:
            raise RuntimeFail(f"cannot write '{vals[0]}' (line {line})")
        return NONE_VALUE
    if name == "text":
        try:
            return vals[0].decode("utf-8")
        except UnicodeDecodeError:
            raise RuntimeFail(f"invalid UTF-8 (line {line})")
    raise AssertionError(name)


_eval_conc_builtin = _eval_lib_builtin


def eval_call(e, env, aliases):
    _f = e["f"]
    if _f.get("k") == "var":
        _nm = _f["name"]
        if _nm in LIB_BUILTINS and _nm not in env:
            _fd = FUNCS.get(_nm)
            if isinstance(_fd, dict) and _fd.get("builtin") == _nm:
                return _eval_lib_builtin(_nm, e, env, aliases)
    callee, _ = eval_node(e["f"], env, aliases)
    line = e.get("line", 1)
    args = [eval_node(a, env, aliases)[0] for a in e["args"]]
    if isinstance(callee, FunctionRef):
        fd = FUNCS.get(callee.name)
        if fd is None:
            raise RuntimeFail(f"unknown name '{callee.name}' (line {line})")
    elif isinstance(callee, Closure):
        fd = callee
    else:
        raise RuntimeFail(f"cannot call a value (line {line})")
    return call_function(fd, args, env, line, aliases, arg_nodes=e["args"])


def eval_block(stmts, env, aliases):
    # RFC 0003, seccion 3: una declaracion en un bloque anidado sombrea
    # la exterior solo durante ese bloque; al salir se restaura el valor
    # previo (o desaparece si no habia). Las asignaciones a variables
    # ya declaradas fuera si persisten.
    declared = []
    for st in stmts:
        if st.get("k") == "vardecl" and st["name"] not in \
                [name for name, _prev in declared]:
            declared.append((st["name"], env.get(st["name"], _MISSING)))
    v = NONE_VALUE
    try:
        for st in stmts:
            v = eval_stmt(st, env, aliases)
            if "guard" in st and not fit_in(v, st["guard"], aliases):
                raise RuntimeFail(
                    f"value {fmt(v)} does not fit "
                    f"{render(st['guard'], aliases, True)} "
                    f"(line {st.get('line', 1)})")
    finally:
        for name, prev in reversed(declared):
            if prev is _MISSING:
                env.pop(name, None)
            else:
                env[name] = prev
    return v


def _list_real(coll, idx, line):
    """Indice real de una lista (lectura y escritura): valida el tipo y
    el rango con el mismo mensaje del RFC 0002, seccion de indice."""
    if not isinstance(idx, int) or isinstance(idx, bool):
        raise RuntimeFail(
            f"list index must be Int, got {fmt(idx)} "
            f"(line {line})")
    n = len(coll)
    real = idx if idx >= 0 else n + idx
    if real < 0 or real >= n:
        raise RuntimeFail(
            f"index {idx} out of range for list of length {n} "
            f"(line {line})")
    return real


def cpy(v):
    """Copia de valor (RFC 0004, seccion 3): los agregados son arboles;
    la asignacion guarda un valor independiente. Escalares, texto, bytes,
    atomos y cierres son inmutables: se reutilizan."""
    if isinstance(v, list):
        return [cpy(x) for x in v]
    if isinstance(v, StructVal):
        return StructVal(v.typename, {k: cpy(x)
                                      for k, x in v.fields.items()})
    if isinstance(v, dict):          # mapa
        return {k: cpy(x) for k, x in v.items()}
    return v


def _fill_caps(v, env):
    """Completa las capturas de un cierre recien guardado con los valores
    actuales del entorno (copia; RFC 0003, 5 y RFC 0004, 3). Corre despues
    de guardar para permitir la autocaptura de un literal recursivo."""
    if isinstance(v, Closure):
        for n in v.names:
            if n not in v.caps and n in env:
                v.caps[n] = cpy(env[n])


def _path_value(t, env, aliases):
    """Valor de un camino de asignacion visto como lectura."""
    if t["k"] == "var":
        if t["name"] in env:
            return env[t["name"]]
        raise RuntimeFail(
            f"unknown name '{t['name']}' (line {t.get('line', 1)})")
    base = _path_value(t["obj"], env, aliases)
    if t["k"] == "field":
        if not isinstance(base, StructVal):
            raise RuntimeFail(
                f"field access needs a struct (line {t.get('line', 1)})")
        if t["name"] not in base.fields:
            raise RuntimeFail(
                f"struct has no field '{t['name']}' "
                f"(line {t.get('line', 1)})")
        return base.fields[t["name"]]
    idx, _ = eval_node(t["index"], env, aliases)
    if isinstance(base, list):
        real = _list_real(base, idx, t.get("line", 1))
        return base[real]
    if isinstance(base, dict):
        if idx in base:
            return base[idx]
        return NONE_VALUE
    raise RuntimeFail(
        f"only lists and maps can be indexed (line {t.get('line', 1)})")


def _target_place(t, env, aliases):
    """(contenedor, clave) del nodo hoja del camino de escritura.
    El camino intermedio se resuelve con las mismas reglas de lectura."""
    if t["k"] == "var":
        return env, t["name"]
    base = _path_value(t["obj"], env, aliases)
    if t["k"] == "field":
        if not isinstance(base, StructVal):
            raise RuntimeFail(
                f"field access needs a struct (line {t.get('line', 1)})")
        if t["name"] not in base.fields:
            raise RuntimeFail(
                f"struct has no field '{t['name']}' "
                f"(line {t.get('line', 1)})")
        return base.fields, t["name"]
    idx, _ = eval_node(t["index"], env, aliases)
    if isinstance(base, list):
        real = _list_real(base, idx, t.get("line", 1))
        return base, real
    if isinstance(base, dict):
        return base, idx          # mapa: inserta o actualiza
    raise RuntimeFail(
        f"only lists and maps can be indexed (line {t.get('line', 1)})")


def eval_stmt(st, env, aliases):
    k = st["k"]
    if k == "vardecl":
        v, _ = eval_node(st["init"], env, aliases)
        env[st["name"]] = cpy(v)
        _fill_caps(v, env)
        return NONE_VALUE
    if k == "assign":
        v, _ = eval_node(st["init"], env, aliases)
        cont, key = _target_place(st["target"], env, aliases)
        cont[key] = cpy(v)
        # el gancho de capturas corre DESPUES de guardar: permite la
        # autocaptura del literal recursivo (fact se ve a si mismo)
        _fill_caps(v, env)
        return NONE_VALUE
    if k == "spawn":
        e = st["e"]
        line = e.get("line", st.get("line", 1))
        callee, _ = eval_node(e["f"], env, aliases)
        if isinstance(callee, FunctionRef):
            fd = FUNCS.get(callee.name)
            if fd is None:
                raise RuntimeFail(
                    f"unknown name '{callee.name}' (line {line})")
        else:
            fd = callee
        args = [eval_node(a, env, aliases)[0] for a in e["args"]]
        def _spawned(_fd=fd, _args=args, _line=line, _env=env):
            call_function(_fd, _args, _env, _line, aliases)
        _CUR_SCHED.new_task(_spawned)
        return NONE_VALUE
    if k == "exprstmt":
        v, _ = eval_node(st["e"], env, aliases)
        return v
    if k == "if":
        return _eval_if(st, env, aliases)
    if k == "each":
        sv, _ = eval_node(st["seq"], env, aliases)
        if isinstance(sv, dict):
            items = list(sv.keys())
        else:
            items = list(sv)      # copia instantanea (RFC 0003, seccion 6)
        prev = env.get(st["var"], _MISSING)
        try:
            for it in items:
                env[st["var"]] = it
                try:
                    eval_block(st["body"], env, aliases)
                except _Skip:
                    continue
                except _Stop:
                    break
        finally:
            if prev is _MISSING:
                env.pop(st["var"], None)
            else:
                env[st["var"]] = prev
        return NONE_VALUE
    if k == "while":
        while True:
            cv, _ = eval_node(st["cond"], env, aliases)
            if not cv:
                break
            try:
                eval_block(st["body"], env, aliases)
            except _Skip:
                continue
            except _Stop:
                break
        return NONE_VALUE
    if k == "loop":
        while True:
            try:
                eval_block(st["body"], env, aliases)
            except _Skip:
                continue
            except _Stop:
                break
        return NONE_VALUE
    if k == "cases":
        sv, _ = eval_node(st["scrut"], env, aliases)
        for arm in st["arms"]:
            pat = arm["pat"]
            if pat["k"] == "var":
                pv = Atom(pat["name"])
            else:
                pv, _ = eval_node(pat, env, aliases)
            if _eq(sv, pv):
                return eval_block(arm["body"], env, aliases)
        if st["other"] is not None:
            return eval_block(st["other"], env, aliases)
        raise RuntimeFail(
            f"no case matched (line {st.get('line', 1)})")
    if k == "stop":
        raise _Stop()
    if k == "skip":
        raise _Skip()
    if k == "return":
        v, _ = eval_node(st["e"], env, aliases)
        raise _Return(v)
    raise RuntimeFail(
        f"cannot evaluate statement '{k}' (line {st.get('line', 1)})")


def _eval_if(st, env, aliases):
    cv, _ = eval_node(st["cond"], env, aliases)
    if cv:
        return eval_block(st["then"], env, aliases)
    if st["else_"] is not None:
        return eval_block(st["else_"], env, aliases)
    return NONE_VALUE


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
        if e["name"] in FUNCS:
            return FunctionRef(e["name"]), None
        if e["name"] in ATOMS:
            return Atom(e["name"]), None
        raise RuntimeFail(f"unknown name '{e['name']}' (line {e.get('line', 1)})")
    if k == "call":
        return eval_call(e, env, aliases), None
    if k == "fnlit":
        names = e.get("captures", [])
        # captura por copia (RFC 0003 seccion 5; RFC 0004 seccion 3)
        caps = {name: cpy(env[name]) for name in names if name in env}
        return Closure(e["params"], e["ret"], e["body"], caps, names), None
    if k == "if":
        return _eval_if(e, env, aliases), None
    if k == "un":
        v, _ = eval_node(e["a"], env, aliases)
        return (not v), None
    if k == "neg":
        v, _ = eval_node(e["a"], env, aliases)
        if isinstance(v, int) and not isinstance(v, bool) \
                and v == -(2 ** 63):
            raise RuntimeFail(
                f"overflow: -({v}) does not fit Int64 "
                f"(line {e.get('line', 1)})")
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
            real = _list_real(coll, idx, e.get("line", 1))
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
    if isinstance(v, FunctionRef):
        return f"<function {v.name}>"
    if isinstance(v, Closure):
        return "<function>"
    if isinstance(v, Atom):
        return v.name
    if isinstance(v, StructVal):
        inner = ", ".join(f"{f}: {fmt(val)}" for f, val in v.fields.items())
        return f"{v.typename}({inner})"
    if isinstance(v, ChanVal):
        return "<channel>"
    if isinstance(v, CapVal):
        return "<shared>"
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



# ---------------------------------------------------------------- modulos (RFC 0008)

def _fs_fetch(written, importer_display):
    """fetch de modulos desde disco: (clave canonica, display, bytes)."""
    joined = os.path.normpath(os.path.join(
        os.path.dirname(importer_display), written))
    with open(joined, "rb") as fh:
        raw = fh.read()
    return os.path.realpath(joined), joined, raw


def _tag_file(o, disp):
    if isinstance(o, dict):
        if "line" in o:
            o["file"] = disp
        for v in o.values():
            _tag_file(v, disp)
    elif isinstance(o, (list, tuple)):
        for x in o:
            _tag_file(x, disp)


def _ffi_not_yet(it):
    """RFC 0009 (paso ffi-spec): 'extern' se parsea, pero hasta que
    el ABI exista ninguna declaracion FFI es valida."""
    _err_context(it)
    raise StaticError(
        "'extern' declarations are not implemented yet",
        it["line"], it.get("col", 1), 6,
        help="remove the 'extern' declaration until the FFI lands "
             "(RFC 0009)")


def _expand(main_display, main_src, fetch):
    """Carga el programa principal y sus modulos (DFS en profundidad,
    deduplicado por clave canonica; los ciclos terminan por el conjunto
    de visitados). Devuelve (items_expandidos, archivos) con
    archivos = [(display, texto)] en orden de carga, el principal
    primero. Un modulo solo puede aportar declaraciones."""
    files = []
    parsed = []
    index = {}

    def load(display, raw, key):
        idx = len(files)
        files.append((display, raw if isinstance(raw, str) else None))
        index[key] = idx
        if isinstance(raw, bytes):
            try:
                text = raw.decode("utf-8")
            except UnicodeDecodeError as ex:
                files[idx] = (display,
                              raw.decode("utf-8", errors="replace"))
                _FILE_LINES[display] = files[idx][1].split("\n")
                line = raw[:ex.start].count(b"\n") + 1
                nl = raw.rfind(b"\n", 0, ex.start)
                _err_set(display, None)
                raise StaticError(
                    "source is not valid UTF-8", line, ex.start - nl, 1,
                    note=f"invalid byte 0x{raw[ex.start]:02x}",
                    help="Tino source must be UTF-8 encoded "
                         "(RFC 0002, section 2)")
            files[idx] = (display, text)
            raw = text
        _FILE_LINES[display] = raw.split("\n")
        _err_set(display, raw)
        items = Parser(tokenize(raw)).parse_program()
        parsed.append(items)
        for it in items:
            if it["k"] != "use":
                continue
            try:
                k2, disp2, raw2 = fetch(it["path"], display)
            except Exception:
                _err_set(display, raw)
                raise StaticError(
                    f"cannot read module '{it['path']}'", it["line"],
                    it.get("col", 1), len(it["path"]) + 6,
                    help="check the path relative to this file")
            if k2 not in index:
                load(disp2, raw2, k2)
        return idx

    main_key = ("__main__", main_display)
    try:
        # La clave del principal debe ser la canonica del cargador:
        # si el principal se importa a si mismo, es el mismo modulo
        # (RFC 0008: deduplicacion por ruta canonica) y no una copia.
        main_key, _disp0, _raw0 = fetch(main_display, "")
    except Exception:
        pass
    load(main_display, main_src, main_key)
    items_all = []
    for idx, (disp, text) in enumerate(files):
        for it in parsed[idx]:
            _tag_file(it, disp)
        if idx == 0:
            for it in parsed[0]:
                if it["k"] == "extern":
                    _ffi_not_yet(it)
            items_all.extend(it for it in parsed[0] if it["k"] != "use")
        else:
            _err_set(disp, text)
            for it in parsed[idx]:
                if it["k"] == "use":
                    continue
                if it["k"] == "extern":
                    _ffi_not_yet(it)
                if it["k"] not in ("fundef", "decl") or (
                        it["k"] == "fundef" and it.get("name") == "main"):
                    raise StaticError(
                        "only declarations may be imported", it["line"],
                        it.get("col", 1), 1,
                        help="a module file holds only declarations; "
                             "move the statements into a function")
                items_all.append(it)
    return items_all, files

def run_source(src, filename="program.tino", fetch=None):
    global ATOMS, _CERT_MODULES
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
    _FILE_LINES.clear()
    _FILE_LINES[filename] = src_lines
    _err_set(filename, src)
    _CERT_MODULES = None
    if _CERT_ON:
        _cert_begin()
    statics = []
    items = []
    _loaded_files = [(filename, src)]
    try:
        items, _loaded_files = _expand(
            filename, src, fetch if fetch is not None else _fs_fetch)
    except StaticError as e:
        statics.append(e)

    aliases = {}
    # pase 1: registrar todos los nombres de tipo (permite referencias hacia adelante)
    for it in items:
        if it["k"] == "decl":
            _err_context(it)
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
            _err_context(it)
            try:
                check_type(it["type"], aliases, statics)
            except StaticError as e:
                statics.append(e)

    # pase 4 (RFC 0003): firmas de funciones y forma del programa
    fundefs = [it for it in items if it["k"] == "fundef"]
    top_exprs = [it for it in items
                 if it["k"] not in ("decl", "fundef")]
    funcs = {}
    sig_ok = False
    try:
        funcs = pass_signatures(items, aliases, statics)
        sig_ok = True
    except StaticError as e:
        statics.append(e)
    has_main = "main" in funcs
    if has_main and top_exprs:
        first = top_exprs[0]
        statics.append(StaticError(
            "program has top-level expressions and 'main'",
            first.get("line", 1), first.get("col", 1), 1,
            help="move the expressions into 'main'"))

    # pase 5: cuerpos de las funciones (T-0024: cada cuerpo se chequea
    # aunque haya errores previos; el catch es por funcion)
    if sig_ok:
        for fd in fundefs:
            try:
                check_fundef(fd, funcs, aliases, statics)
            except StaticError as e:
                statics.append(e)

    # pase 6: expresiones del fragmento (solo sin 'main')
    exprs = []
    if sig_ok and not has_main:
        CHECK["funcs"] = funcs
        CHECK["types"] = {}
        CHECK["mut"] = {}
        CHECK["blocks"] = [set()]
        CHECK["loop"] = 0
        CHECK["ret"] = None
        CHECK["refs"] = set()
        CHECK["locals"] = set()
        CHECK["in_fn"] = False
        CHECK["cs"] = cp_new_cs()
        CHECK["fn"] = None
        CHECK["cs_end"] = None
        for it in top_exprs:
            _err_context(it)
            try:
                it["ty"] = check_expr(it, aliases, {}, statics)
                exprs.append(it)
            except StaticError as e:
                statics.append(e)

    if not statics and _CERT_ON:
        try:
            if len(_loaded_files) > 1:
                _CERT_MODULES = [
                    hashlib.sha256(t.encode("utf-8")).hexdigest()
                    for _d, t in _loaded_files[1:]]
            _cert_build(src.encode("utf-8") if isinstance(src, str)
                        else src)
        except StaticError as e:
            statics.append(e)

    if statics:
        rendered = [render_static(e, e.file or filename,
                                  e.src_lines or src_lines)
                    for e in statics]
        return [], rendered, [], 2

    # ejecucion (RFC 0003): 'main' manda; sin 'main', el fragmento imprime
    # los resultados de sus expresiones. 'print' acumula en OUTPUT.
    FUNCS.clear()
    FUNCS.update(funcs)
    OUTPUT.clear()
    global DEPTH
    DEPTH = 0
    if has_main:
        def _root_fn():
            call_function(FUNCS["main"], [], {}, funcs["main"].get("line", 1),
                          aliases, count=False)
    else:
        def _root_fn():
            for e in exprs:
                v, _ = eval_node(e, {}, aliases)
                OUTPUT.append(fmt(v))
    try:
        _run_scheduler(_root_fn)
    except RuntimeFail as ex:
        return list(OUTPUT), [], [f"error: {ex.body}"], 1
    return list(OUTPUT), [], [], 0


def main(argv):
    usage = ("usage: tino_spec.py [--emit-cert PATH] [--verify PATH] "
             "<file.tino>")
    emit_cert = None
    verify_path = None
    files = []
    i = 1
    while i < len(argv):
        a = argv[i]
        if a in ("-h", "--help", "help"):
            print(usage)
            return 0
        elif a == "--emit-cert" and i + 1 < len(argv):
            emit_cert = argv[i + 1]
            i += 2
        elif a == "--verify" and i + 1 < len(argv):
            verify_path = argv[i + 1]
            i += 2
        elif a.startswith("-"):
            print(usage, file=sys.stderr)
            return 2
        else:
            files.append(a)
            i += 1
    if len(files) != 1:
        print(usage, file=sys.stderr)
        return 2
    path = files[0]
    try:
        with open(path, "rb") as fh:
            src = fh.read()
    except OSError as ex:
        print(f"error: cannot read {path}: {ex.strerror or ex}",
              file=sys.stderr)
        return 2
    if verify_path is not None:
        import tino_verifier
        try:
            with open(verify_path, "rb") as fh:
                cert_b = fh.read()
        except OSError as ex:
            print(f"error: cannot read {verify_path}: {ex.strerror or ex}",
                  file=sys.stderr)
            return 1
        reason = tino_verifier.verify(
            cert_b.decode("utf-8", errors="replace"), src, None,
            loader=_fs_fetch, source_name=path)
        if reason is not None:
            print(f"error: certificate does not verify: {reason}",
                  file=sys.stderr)
            return 1
    global _CERT_ON
    if emit_cert is not None:
        _CERT_ON = True
    results, statics, runtime_errs, code = run_source(src, path)
    for s in statics:
        print(s, file=sys.stderr)
    for r in runtime_errs:
        print(r, file=sys.stderr)
    for line in results:
        print(line)
    if emit_cert is not None and code != 2 and _CERT_TEXT is not None:
        try:
            with open(emit_cert, "w", encoding="utf-8") as fh:
                fh.write(_CERT_TEXT)
        except OSError as ex:
            print(f"error: cannot write {emit_cert}: {ex.strerror or ex}",
                  file=sys.stderr)
            return 2
    return code


if __name__ == "__main__":
    sys.exit(main(sys.argv))
