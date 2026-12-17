#!/usr/bin/env python3
"""Generate `src/engine/units/tables.rs`, the unit data `engine::units` reads.

Run it under the upstream venv (linkml-map 0.6.0 with pint and ucumvert):

    /path/to/upstream-venv/bin/python gen_tables.py

It writes the data as the two registries upstream builds hold it after
loading, so nothing is transcribed by hand:

- `pint.UnitRegistry()` (pint's `default_en.txt` and `constants_en.txt`), the
  registry of every unit given as a `symbol`, `abbreviation` or
  `descriptive_name`;
- `ucumvert.PintUcumRegistry()` (the same plus ucumvert's `pint_ucum_defs.txt`),
  the registry `functions.unit_conversion.REGISTRIES[UnitSystem.UCUM]`.

For each registry: every key of `_units` (names, symbols, aliases and the
prefixed units pint registered while loading) with its definition (the
converter's scale, offset and logarithm parameters, the reference units with
their exponents, whether it is a base unit), every key of `_prefixes` in dict
order (pint tries the prefixes in that order), and `_dimensions`. Python's
`int` and `float` are kept apart (`I` and `F`): pint computes conversion
factors with them and `int ** int` is exact where `float ** int` rounds.

From ucumvert: the atoms and prefixes of its lark grammar (`ucum_grammar.lark`,
generated from the UCUM essence file it ships, which this script checks), and
what its transformer's `simple_unit` returns for every atom and every prefixed metric
atom: the grammar makes these a finite set, and `simple_unit` is where
ucumvert hands UCUM names to pint (`ureg(name)`), so the Rust port reads the
outcome (a quantity, or the exception `simple_unit` raises) instead of
re-implementing pint's expression evaluator for them.
"""

import importlib.metadata as md
import re
import tempfile
from pathlib import Path

import pint
import ucumvert
from pint.facets.nonmultiplicative.definitions import LogarithmicConverter, OffsetConverter
from pint.facets.plain.definitions import ScaleConverter
from pint.facets.plain.definitions import DerivedDimensionDefinition
from ucumvert import PintUcumRegistry
from lark import Token
from ucumvert.parser import update_lark_ucum_grammar_file

OUT = Path(__file__).resolve().parents[2] / "src" / "engine" / "units" / "tables.rs"


def num(v):
    if isinstance(v, bool):
        raise TypeError(v)
    if isinstance(v, int):
        assert -(2**127) <= v < 2**127, v
        return f"I({v})"
    assert isinstance(v, float), (type(v), v)
    r = repr(v)
    if "e" not in r and "." not in r:
        r += ".0"
    return f"F({r})"


def rstr(s):
    out = []
    for ch in s:
        if ch in '"\\':
            out.append("\\" + ch)
        elif 32 <= ord(ch) < 127:
            out.append(ch)
        else:
            out.append(f"\\u{{{ord(ch):x}}}")
    return '"' + "".join(out) + '"'


def items(container):
    return "&[" + ", ".join(f"({rstr(k)}, {num(v)})" for k, v in container.items()) + "]"


def converter(c):
    if type(c) is ScaleConverter:
        return f"Conv::Scale({num(c.scale)})"
    if type(c) is OffsetConverter:
        return f"Conv::Offset({num(c.scale)}, {num(c.offset)})"
    if type(c) is LogarithmicConverter:
        return f"Conv::Log({num(c.scale)}, {num(c.logbase)}, {num(c.logfactor)})"
    raise TypeError(type(c))


class Defs:
    """Unit definitions shared by both registries, deduplicated by content."""

    def __init__(self):
        self.rows = []
        self.index = {}

    def add(self, d):
        key = (d.name, converter(d.converter), items(d.reference) if d.reference is not None else None, d.is_base)
        if key not in self.index:
            self.index[key] = len(self.rows)
            ref = f"Some({key[2]})" if key[2] is not None else "None"
            self.rows.append(
                f"    UnitDef {{ name: {rstr(d.name)}, conv: {key[1]}, reference: {ref}, is_base: {str(d.is_base).lower()} }},"
            )
        return self.index[key]


def registry_tables(reg, defs):
    units = sorted(((k, defs.add(d)) for k, d in reg._units.items()), key=lambda kv: kv[0].encode())
    prefixes = [(k, p.name, num(p.converter.scale)) for k, p in reg._prefixes.items()]
    dims = []
    for k, d in sorted(reg._dimensions.items(), key=lambda kv: kv[0].encode()):
        ref = f"Some({items(d.reference)})" if isinstance(d, DerivedDimensionDefinition) else "None"
        dims.append(f"    ({rstr(k)}, {ref}),")
    return units, prefixes, dims


def grammar_atoms():
    """The terminals of ucumvert's grammar, checked against its generator."""

    def terminals(text):
        flat = re.sub(r"\n[ \t]+", " ", text)
        out = {}
        for name in ("PREFIX_SHORT", "PREFIX_LONG", "UNIT_METRIC", "UNIT_NON_METRIC"):
            body = re.search(rf"^{name}: (.*)$", flat, re.M).group(1)
            out[name] = re.findall(r'"([^"]*)"', body)
        return out

    shipped = terminals(Path(ucumvert.__file__).with_name("ucum_grammar.lark").read_text())
    with tempfile.TemporaryDirectory() as tmp:
        regenerated = Path(tmp) / "g.lark"
        update_lark_ucum_grammar_file(grammar_file=regenerated)
        assert terminals(regenerated.read_text()) == shipped, "ucum_grammar.lark is not from ucum-essence.xml"
    return shipped


def simple_units(terms):
    """`UcumToPintTransformer.simple_unit` for every atom and prefixed metric atom."""
    keys = [("", a) for a in terms["UNIT_METRIC"] + terms["UNIT_NON_METRIC"]]
    keys += [(p, a) for p in terms["PREFIX_SHORT"] + terms["PREFIX_LONG"] for a in terms["UNIT_METRIC"]]

    def outcomes(order):
        transformer = PintUcumRegistry()._from_ucum_transformer.__self__
        out = {}
        for prefix, atom in order:
            args = [Token("UNIT_METRIC", atom)] if not prefix else [Token("PREFIX_SHORT", prefix), Token("UNIT_METRIC", atom)]
            try:
                q = transformer.simple_unit(args)
                out[prefix, atom] = ("ok", num(q.magnitude), items(q._units))
            except Exception as exc:  # noqa: BLE001 - recorded, raised again by the port
                out[prefix, atom] = ("err", type(exc).__name__, str(exc))
        return out

    first = outcomes(keys)
    # Each outcome is the same whatever was parsed before it.
    assert outcomes(list(reversed(keys))) == first, "simple_unit depends on parse history"
    rows = []
    for key in sorted(keys, key=lambda k: (k[0].encode(), k[1].encode())):
        o = first[key]
        if o[0] == "ok":
            body = f"SimpleUnit::Quantity({o[1]}, {o[2]})"
        else:
            body = f"SimpleUnit::Raises({rstr(o[1])}, {rstr(o[2])})"
        rows.append(f"    ({rstr(key[0])}, {rstr(key[1])}, {body}),")
    return rows


def main():
    default = pint.UnitRegistry()
    ucum = PintUcumRegistry()
    defs = Defs()
    d_units, d_prefixes, d_dims = registry_tables(default, defs)
    u_units, u_prefixes, u_dims = registry_tables(ucum, defs)
    assert d_prefixes == u_prefixes, "the registries differ in their prefixes"
    terms = grammar_atoms()
    lines = [
        "// @generated by tests/units/gen_tables.py: do not edit.",
        f"// pint {md.version('pint')}, ucumvert {md.version('ucumvert')}, lark {md.version('lark')}.",
        "",
        "use super::registry::{Conv, DimEntry, SimpleUnit, TNum::{F, I}, UnitDef};",
        "",
        f"pub(super) static UNIT_DEFS: [UnitDef; {len(defs.rows)}] = [",
        *defs.rows,
        "];",
        "",
    ]
    for label, units, dims in (("DEFAULT", d_units, d_dims), ("UCUM", u_units, u_dims)):
        lines += [
            f"/// `_units` of the {label.lower()} registry: key and index into [`UNIT_DEFS`], sorted by key.",
            f"pub(super) static {label}_UNITS: [(&str, u16); {len(units)}] = [",
            *(f"    ({rstr(k)}, {i})," for k, i in units),
            "];",
            "",
            f"/// `_dimensions` of the {label.lower()} registry, sorted: a derived dimension has its reference.",
            f"pub(super) static {label}_DIMS: [DimEntry; {len(dims)}] = [",
            *dims,
            "];",
            "",
        ]
    lines += [
        "/// `_prefixes` in dict order: key, canonical name, scale.",
        f"pub(super) static PREFIXES: [(&str, &str, super::registry::TNum); {len(d_prefixes)}] = [",
        *(f"    ({rstr(k)}, {rstr(n)}, {v})," for k, n, v in d_prefixes),
        "];",
        "",
    ]
    for name, atoms in terms.items():
        lines += [
            f"/// ucumvert's `{name}` terminal.",
            f"pub(super) static {name}: [&str; {len(atoms)}] = [{', '.join(rstr(a) for a in atoms)}];",
            "",
        ]
    rows = simple_units(terms)
    lines += [
        "/// `UcumToPintTransformer.simple_unit([prefix, atom])` (`prefix` empty for",
        "/// an atom alone), sorted by prefix then atom.",
        f"pub(super) static SIMPLE_UNITS: [(&str, &str, SimpleUnit); {len(rows)}] = [",
        *rows,
        "];",
        "",
    ]
    OUT.write_text("\n".join(lines))
    print(f"wrote {OUT}: {len(defs.rows)} definitions, {len(d_units)} + {len(u_units)} unit keys")


if __name__ == "__main__":
    main()
