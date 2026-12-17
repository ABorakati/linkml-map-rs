#!/usr/bin/env python3
"""Regenerate `units_cases.json`, the differential corpus for `src/engine/units/`.

Each case is `[value, from_unit, to_unit, system, outcome]`, where `system` is
the unit system upstream's `perform_unit_conversion` picks (`"ucum"`, `"other"`
for `None`, the symbol / abbreviation / descriptive-name metaslots, or `"iec"`)
and `outcome` is what upstream linkml-map 0.6.0's
`functions.unit_conversion.convert_units` did: `{"ok": repr(float)}` or
`{"err": exception class name, "msg": str(exception)}`. Usage:

    /path/to/upstream-venv/bin/python generate.py

The units are, first, common clinical and SI spellings, paired within each
physical dimension and across a few dimensions; then generated ones (a fixed
seed, so the file is reproducible): UCUM terms built from the grammar's atoms
and prefixes with products, quotients, exponents, annotations and
parentheses; pint expressions built from the default registry's names with
prefixes, plurals, `*`, `/`, `**`, `^`, `per` and parentheses; both with a
few characters inserted, deleted or replaced; and pairs drawn from a single
dimension, so that most of them convert. All cases run in one process, in
file order, as pint's registries remember the prefixed units they meet.
"""

import json
import random
import re
import warnings
from pathlib import Path

import pint
import ucumvert
from ucumvert import PintUcumRegistry

from linkml_map.functions.unit_conversion import UnitSystem, convert_units

warnings.filterwarnings("ignore")

GROUPS = {
    "length": "m meter metre km cm mm um µm micrometer nm in [in_i] inch ft [ft_i] foot",
    "mass": "g gram kg mg ug µg mcg ng pg ft",
    "volume": "L l liter litre dL dl cL cl mL ml uL ul µL nL nl",
    "temperature": "K kelvin degC celsius °C Cel degF fahrenheit °F [degF]",
    "time": "s sec second ms min h hr hour d day wk week year yr annum month a mo",
    "pressure": "Pa pascal kPa hPa mbar bar mmHg cmH2O mm[Hg] cm[H2O] m[H2O]",
    "amount": "mol mole mmol umol µmol nmol pmol fmol eq meq ueq Eq mEq",
    "activity": "IU [IU] iU mIU uIU µIU kIU MIU",
    "enzyme": "U [U] mU uU µU kU kat mkat ukat µkat nkat",
    "equivalents": "Eq eq mEq meq uEq µEq ueq",
    "count": "1 count {cells} {#} 10*3 10^3 10*6 10^6 10*9 10^9 10*12 10^12",
    "ratio": "mg/dL g/L mmol/L umol/L meq/L mEq/L 10*9/L 10*12/L m/s cm/s m.s-1 cm.s-1 "
    "nmol/mmol{Cre} nmol/mmol mmol{Cre} m{x} g/m2 kg/m2 mg/m/s",
}
CROSS = [
    ("m", "g"), ("mg", "mL"), ("Cel", "m"), ("m", "ml"), ("U", "umol/min"), ("meq", "mmol"),
    ("eq", "mol"), ("meq/L", "mmol/L"), ("mmol/L", "mg/dL"), ("IU", "mg"), ("[IU]", "U"),
    ("ft", "m"), ("Cel", "inch"), ("degC", "pinknoodles"), ("pinknoodles", "m"), ("m", "pinknoodles"), ("smoots", "m"), ("", "m"), ("m", ""),
]
SYSTEMS = {"ucum": UnitSystem.UCUM, "other": None, "iec": UnitSystem.IEC61360}


def outcome(value, src, dst, system):
    try:
        return {"ok": repr(float(convert_units(value, src, dst, system=system)))}
    except Exception as exc:  # noqa: BLE001 - every exception is an outcome
        return {"err": type(exc).__name__, "msg": str(exc)}


SEED = 20261217
GENERATED = 1200  # cases of each generated kind
VALUES = [2.25, 1.0, 0.0, -0.0, -40.0, 37.0, 1e300, 5e-324, 123456.789, 1 / 3]


def grammar_atoms(name):
    """The literals of a terminal of ucumvert's UCUM grammar."""
    src = (Path(ucumvert.__file__).parent / "ucum_grammar.lark").read_text(encoding="utf-8")
    m = re.search(name + r":(.*?)(?:\n\n|\n[A-Z_]+ ?:)", src, re.S)
    return re.findall(r'"((?:[^"\\]|\\.)*)"', m.group(1))


class Gen:
    """Random UCUM codes and pint expressions."""

    def __init__(self, rng):
        self.rng = rng
        self.prefixes = grammar_atoms("PREFIX_SHORT") + grammar_atoms("PREFIX_LONG")
        self.metric = grammar_atoms("UNIT_METRIC")
        self.non_metric = grammar_atoms("UNIT_NON_METRIC")
        names = sorted(pint.UnitRegistry()._units)
        self.pint = rng.sample(names, 300) + ["m", "g", "s", "L", "mol", "degC", "degF", "K", "dB", "Np", "%", "ppm"]

    def ucum_atom(self):
        r = self.rng.random()
        if r < 0.45:
            return self.rng.choice(self.metric)
        if r < 0.75:
            return self.rng.choice(self.prefixes) + self.rng.choice(self.metric)
        if r < 0.95:
            return self.rng.choice(self.non_metric)
        return str(self.rng.randint(1, 1000))

    def ucum_component(self, depth):
        rng = self.rng
        r = rng.random()
        if r < 0.08 and depth < 3:
            s = "(" + self.ucum_term(depth + 1) + ")"
        elif r < 0.12:
            s = "{" + rng.choice(["Cre", "cells", "", "a b", "#", "x|~"]) + "}"
        else:
            s = self.ucum_atom()
            if rng.random() < 0.3:
                s += rng.choice(["", "+", "-"]) + str(rng.randint(1, 12))
        if rng.random() < 0.1:
            s += "{" + rng.choice(["ann", "", "35Cel"]) + "}"
        return s

    def ucum_term(self, depth=0):
        rng = self.rng
        s = ("/" if rng.random() < 0.1 else "") + self.ucum_component(depth)
        for _ in range(rng.choice([0, 0, 1, 1, 2, 3])):
            s += rng.choice([".", "/"]) + self.ucum_component(depth)
        return s

    def pint_atom(self):
        rng = self.rng
        r = rng.random()
        if r < 0.6:
            return rng.choice(self.pint)
        if r < 0.85:
            return rng.choice(["k", "m", "u", "µ", "n", "c", "d", "kilo", "milli", "micro", "M", "da", "Ki"]) + rng.choice(self.pint)
        if r < 0.9:
            return rng.choice(self.pint) + "s"
        return rng.choice(["1", "2", "0.5", "1e3", "nan", "pi", "dimensionless", ""])

    def pint_expr(self, depth=0):
        rng = self.rng
        s = self.pint_atom()
        if rng.random() < 0.2:
            s += rng.choice(["**", "^", "**-", " ** "]) + rng.choice(["2", "3", "0.5", "-1", "(1/2)", "0"])
        for _ in range(rng.choice([0, 0, 1, 2])):
            op = rng.choice([" * ", "*", "/", " / ", " ", "·", " per "])
            s += op + ("(" + self.pint_expr(depth + 1) + ")" if depth < 2 and rng.random() < 0.15 else self.pint_atom())
        return s

    def mutate(self, s):
        rng = self.rng
        chars = list(s)
        noise = list("m.s/()[]{}+-0123456789*^ _'%gkLµ°·²⁻#\"") + ["**", " per ", " squared"]
        for _ in range(rng.randint(1, 3)):
            i = rng.randint(0, len(chars))
            op = rng.random()
            if op < 0.4:
                chars.insert(i, rng.choice(noise))
            elif chars and op < 0.7:
                del chars[min(i, len(chars) - 1)]
            elif chars:
                chars[min(i, len(chars) - 1)] = rng.choice(noise)
        return "".join(chars)

    def unit(self, system):
        s = self.ucum_term() if system == "ucum" else self.pint_expr()
        return self.mutate(s) if self.rng.random() < 0.25 else s


def generated_pairs():
    """Generated `(value, from, to, system)` cases (see the module docstring)."""
    rng = random.Random(SEED)
    gen = Gen(rng)
    pairs = []
    for _ in range(GENERATED):
        system = rng.choice(["ucum", "other"])
        a = gen.unit(system)
        b = gen.unit(system) if rng.random() < 0.8 else a
        pairs.append((rng.choice(VALUES), a, b, system))
    # Pairs within one dimension, found with registries of their own.
    regs = {"ucum": PintUcumRegistry().from_ucum, "other": pint.UnitRegistry().parse_units}
    groups = {}
    while sum(len(g) for g in groups.values()) < 3 * GENERATED:
        system = rng.choice(["ucum", "other"])
        unit = gen.ucum_term() if system == "ucum" else gen.pint_expr()
        try:
            dims = str(regs[system](unit).dimensionality)
        except Exception:  # noqa: BLE001, S112 - only units that parse are grouped
            continue
        groups.setdefault((system, dims), []).append(unit)
    keys = sorted(k for k, g in groups.items() if len(g) > 1)
    for _ in range(GENERATED):
        system, dims = rng.choice(keys)
        group = groups[system, dims]
        pairs.append((rng.choice(VALUES), rng.choice(group), rng.choice(group), system))
    return pairs


def main():
    pairs = []
    for name, toks in GROUPS.items():
        toks = toks.split()
        values = [0.0, 1.0, 37.0, -40.0] if name == "temperature" else [2.25]
        pairs += [(v, a, b) for a in toks for b in toks if a != b for v in values]
    pairs += [(2.25, a, b) for a, b in CROSS]
    cases = []
    for v, a, b in pairs:
        for sysname in ("ucum", "other"):
            cases.append([v, a, b, sysname, outcome(v, a, b, SYSTEMS[sysname])])
    for a, b in [("cm", "m"), ("inch", "cm"), ("pinknoodles", "m")]:
        cases.append([2.25, a, b, "iec", outcome(2.25, a, b, SYSTEMS["iec"])])
    for v, a, b, sysname in generated_pairs():
        cases.append([v, a, b, sysname, outcome(v, a, b, SYSTEMS[sysname])])
    out = Path(__file__).with_name("units_cases.json")
    with out.open("w", encoding="utf-8") as fh:
        fh.write("[\n")
        fh.write(",\n".join(json.dumps(c, ensure_ascii=False) for c in cases))
        fh.write("\n]\n")
    print(f"wrote {len(cases)} cases to {out}")


if __name__ == "__main__":
    main()
