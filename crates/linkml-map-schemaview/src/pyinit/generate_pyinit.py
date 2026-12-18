"""Generate the tables `pyinit` reads from the pinned upstream venv (linkml-runtime 1.12.1, Python 3.12).

* ``table.json``: every metamodel class of ``linkml_runtime.linkml_model`` (``meta``, ``extensions``,
  ``annotations``, ``units``) with its dataclass fields (and their defaults) and the statements of its generated
  ``__post_init__``, flattened along the ``super().__post_init__`` chain; the MRO of every value type and class those
  statements construct; and the names each enumeration answers to.
* ``unicode_tables.rs``: the ``unicodedata`` ranges the NCName check (rdflib's ``is_ncname``), ``str.isidentifier``
  (``JsonObj``'s ``repr``), ``str.isspace`` and ``int()`` read.

Run from this directory under the upstream venv::

    $UPSTREAM_PY generate_pyinit.py

An unknown ``__post_init__`` statement stops the run: `Loader::run_ops` must learn it first.
"""

from __future__ import annotations

import ast
import builtins
import dataclasses
import inspect
import json
import re
import sys
import textwrap
import unicodedata
from pathlib import Path

from linkml_runtime.linkml_model import annotations, extensions, meta, units
from linkml_runtime.utils.enumerations import EnumDefinitionImpl
from linkml_runtime.utils.yamlutils import YAMLRoot

HERE = Path(__file__).resolve().parent
MODULES = (meta, extensions, annotations, units)

#: the statements of a generated `__post_init__`, as `ast.unparse` writes them
STATEMENTS = [
    ("required", r"if self\._is_empty\(self\.(\w+)\):\n    self\.MissingRequiredField\('(\w+)'\)", (1,)),
    ("coerce", r"if not isinstance\(self\.(\w+), (\w+)\):\n    self\.\1 = \2\(self\.\1\)", (1, 2)),
    ("opt", r"if self\.(\w+) is not None and \(not isinstance\(self\.\1, (\w+)\)\):\n    self\.\1 = \2\(self\.\1\)",
     (1, 2)),
    ("opt_obj",
     r"if self\.(\w+) is not None and \(not isinstance\(self\.\1, (\w+)\)\):\n    self\.\1 = \2\(\*\*as_dict\(self\.\1\)\)",
     (1, 2)),
    ("wrap", r"if not isinstance\(self\.(\w+), list\):\n    self\.\1 = \[self\.\1\] if self\.\1 is not None else \[\]",
     (1,)),
    ("list", r"self\.(\w+) = \[v if isinstance\(v, (\w+)\) else \2\(v\) for v in self\.\1\]", (1, 2)),
    ("list_obj", r"self\.(\w+) = \[v if isinstance\(v, (\w+)\) else \2\(\*\*as_dict\(v\)\) for v in self\.\1\]",
     (1, 2)),
]
INLINED = (r"self\._normalize_inlined_as_(dict|list)\(slot_name='(\w+)', slot_type=(\w+), key_name='(\w+)', "
           r"keyed=(True|False)\)")


def lookup(name: str):
    for module in MODULES:
        if hasattr(module, name):
            return getattr(module, name)
    return getattr(builtins, name)


def statements(cls) -> list[list] | None:
    """The statements of ``cls``'s own ``__post_init__`` (``["super"]`` for its ``super()`` call)."""
    fn = cls.__dict__.get("__post_init__")
    if fn is None:
        return None
    tree = ast.parse(textwrap.dedent(inspect.getsource(fn)))
    ops = []
    for statement in tree.body[0].body:
        s = ast.unparse(statement)
        for kind, pattern, groups in STATEMENTS:
            m = re.fullmatch(pattern, s)
            if m:
                ops.append([kind, *(m.group(g) for g in groups)])
                break
        else:
            m = re.fullmatch(INLINED, s)
            if m:
                ops.append(["inlined", m.group(2), m.group(3), m.group(4), m.group(5) == "True", m.group(1) == "list"])
            elif s == "if self.default_prefix is None:\n    self.default_prefix = sfx(str(self.id))":
                ops.append(["default_prefix"])
            elif s == "super().__post_init__(**kwargs)":
                ops.append(["super"])
            elif m := re.match(r"if self\.(\w+) is not None and \(not isinstance\(self\.\1, \(int, Bool\)\)\):", s):
                ops.append(["int_or_bool", m.group(1)])
            else:
                raise SystemExit(f"unknown statement in {cls.__name__}.__post_init__: {s}")
    return ops


def post_init(cls) -> list[list]:
    """The statements ``cls.__post_init__`` runs: the first ``__post_init__`` along the MRO, then, at each
    ``super().__post_init__``, the next one."""
    out = []
    for base in cls.__mro__:
        if not (isinstance(base, type) and issubclass(base, YAMLRoot)) or base is YAMLRoot:
            continue
        ops = statements(base)
        if ops is None:
            continue
        if ["super"] not in ops:
            return out + ops
        out += ops[: ops.index(["super"])]
    return out


def mro_names(t) -> list[str]:
    return [b.__name__ for b in t.__mro__ if b is not object]


def table() -> dict:
    classes, constructors = {}, set()
    for module in MODULES:
        for c in vars(module).values():
            if not (isinstance(c, type) and issubclass(c, YAMLRoot) and c.__module__ == module.__name__
                    and dataclasses.is_dataclass(c)):
                continue
            fields = []
            for f in dataclasses.fields(c):
                if not f.init:
                    continue
                if f.default_factory is not dataclasses.MISSING:
                    default = type(f.default_factory()).__name__  # list / dict
                elif f.default is None:
                    default = "None"
                elif f.default is dataclasses.MISSING:
                    default = "REQUIRED"
                else:
                    raise SystemExit(f"unexpected default {c.__name__}.{f.name} = {f.default!r}")
                fields.append([f.name, default])
            ops = post_init(c)
            constructors.update(op[2] for op in ops if op[0] in ("coerce", "opt", "list"))
            classes[c.__name__] = {"fields": fields, "ops": ops, "module": c.__module__}
    types = {n: mro_names(lookup(n)) for n in sorted(constructors)}
    enums = {}
    for n in sorted(constructors):
        t = lookup(n)
        if isinstance(t, type) and issubclass(t, EnumDefinitionImpl):
            enums[n] = sorted({k for klass in t.__mro__ for k in klass.__dict__})
    for n in classes:
        types[n] = mro_names(lookup(n))
    return {"classes": classes, "types": types, "enums": enums}


def ranges(pred) -> list[tuple[int, int]]:
    out, start = [], None
    for cp in range(0x110000):
        ok = pred(cp)
        if ok and start is None:
            start = cp
        if not ok and start is not None:
            out.append((start, cp - 1))
            start = None
    if start is not None:
        out.append((start, 0x10FFFF))
    return out


def unicode_tables() -> str:
    start = {"Ll", "Lu", "Lo", "Lt", "Nl"}
    name = start | {"Mc", "Me", "Mn", "Lm", "Nd"}

    def category(cp: int) -> str:
        return unicodedata.category(chr(cp))

    def fmt(const: str, rs, doc: str) -> str:
        body = "".join(f"    (0x{a:04X}, 0x{b:04X}),\n" for a, b in rs)
        return f"/// {doc}\npub(super) const {const}: &[(u32, u32)] = &[\n{body}];\n\n"

    decimal = []
    for cp in range(0x110000):
        value = unicodedata.decimal(chr(cp), None)
        if value is None:
            continue
        if decimal and decimal[-1][1] == cp - 1 and unicodedata.decimal(chr(cp - 1)) + 1 == value:
            decimal[-1][1] = cp
        else:
            decimal.append([cp, cp, value])
    out = [
        (f"//! Generated by `generate_pyinit.py` from Python {sys.version.split()[0]}'s `unicodedata` (Unicode "
         f"{unicodedata.unidata_version}): do not edit.\n\n"),
        fmt("NAME_START", ranges(lambda cp: category(cp) in start),
            "`unicodedata.category(c)` is in rdflib's `NAME_START_CATEGORIES` (Ll, Lu, Lo, Lt, Nl)."),
        fmt("NAME_CHAR", ranges(lambda cp: category(cp) in name),
            "`unicodedata.category(c)` is in rdflib's `NAME_CATEGORIES` (the start categories, Mc, Me, Mn, Lm, Nd)."),
        fmt("ID_START", ranges(lambda cp: chr(cp).isidentifier()), "`c.isidentifier()`: XID_Start, or `_`."),
        fmt("ID_CONTINUE", ranges(lambda cp: ("a" + chr(cp)).isidentifier()),
            "`('a' + c).isidentifier()`: XID_Continue."),
        fmt("SPACE", ranges(lambda cp: chr(cp).isspace()), "`c.isspace()` (`Py_UNICODE_ISSPACE`)."),
    ]
    body = "".join(f"    (0x{a:04X}, 0x{b:04X}, {v}),\n" for a, b, v in decimal)
    out.append("/// `unicodedata.decimal(c)` (`Py_UNICODE_TODECIMAL`): runs of consecutive digits, as (first, last, "
               f"value of first).\npub(super) const DECIMAL: &[(u32, u32, u32)] = &[\n{body}];\n")
    return "".join(out)


def main() -> None:
    (HERE / "table.json").write_text(json.dumps(table(), indent=None, separators=(",", ":")))
    (HERE / "unicode_tables.rs").write_text(unicode_tables())


if __name__ == "__main__":
    main()
