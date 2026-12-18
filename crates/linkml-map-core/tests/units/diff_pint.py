#!/usr/bin/env python3
"""Differential rows for pint unit expressions, for `units_match_upstream_diff_file`.

Draws random unit-conversion inputs (real pint unit names and prefixes joined by
`* / ** ^ <> ( )`, numbers, spaces, `$ ! % ' # [ ]` and other bad tokens, and
pairs that share a dimension so that many of them convert), runs upstream
linkml-map's `convert_units(value, from, to, None)` on each, and writes the rows
`[value, from, to, "other", outcome]` that the Rust test replays:

    /path/to/upstream-venv/bin/python diff_pint.py ROWS.json [N] [SEED]
    UNITS_DIFF_CASES=ROWS.json cargo test -p linkml-map-core --test units_upstream \\
        -- --ignored --nocapture

Run it under the upstream venv (pint 0.25.3 is the oracle). The rows are generated,
not committed.
"""

import json
import random
import sys
import warnings

import pint

from linkml_map.functions.unit_conversion import convert_units

warnings.filterwarnings("ignore")

OPS = ["*", "*", "*", "/", "/", "**", "^", "<>", "<>", " ", " ", " * ", " / ", "·", "⋅", "×",
       " per ", "(", ")", "  ", "%", "$", "!", "+", "-", ",", "'", "#", "@", "[", "]", "{", "}"]
BAD = ["$", "!", "%", "‰", "°", "²", "³", "⁻¹", "⁰", "·", "⋅", "µ", "×", "^", "1e3", "2", "0.5",
       "10", "3.", ".5", "nan", "pi", "dimensionless", "squared", "sq", "cubed", "cubic", "square",
       "[in_i]", "{cells}", "#", "'", "?", "=", "~", "`", "US$", "Ω", "μ", "ångström", "é"]
ADJ = ["squared", "cubed", "sq", "cubic", "square"]
SUFFIX = ["**2", "^3", "**-1", "²", "⁻¹", "⁻²", "**(1/2)", "**0.5", "⋅²", "**-1.", "⁻"]


def main():
    out_path = sys.argv[1]
    n = int(sys.argv[2]) if len(sys.argv) > 2 else 2000
    rng = random.Random(int(sys.argv[3]) if len(sys.argv) > 3 else 20261218)
    ureg = pint.UnitRegistry()
    names = sorted(k for k in ureg._units if k.isascii() and k.isidentifier())
    symbols = sorted(k for k in ureg._units if k not in names and len(k) < 8)
    prefixes = sorted(ureg._prefixes, key=len)

    def atom():
        r = rng.random()
        if r < 0.55:
            name = rng.choice(names)
        elif r < 0.7:
            name = rng.choice(symbols)
        elif r < 0.85:
            name = rng.choice(prefixes) + rng.choice(names)
        elif r < 0.92:
            name = rng.choice(BAD)
        else:
            name = str(rng.choice([1, 2, 3, 10, 0, 1000]))
            if rng.random() < 0.3:
                name += rng.choice(["e3", ".5", "j"])
        if rng.random() < 0.15:
            name += rng.choice(SUFFIX)
        if rng.random() < 0.05:
            name = rng.choice(ADJ) + " " + name
        return name

    def expr():
        s = ""
        if rng.random() < 0.08:
            s += rng.choice(["(", "", "2 ", "-", "+", "10 ", "1/"])
        s += atom()
        for _ in range(rng.choice([0, 0, 1, 1, 2, 3])):
            s += rng.choice(OPS) + (atom() if rng.random() < 0.9 else "(" + atom() + ")")
        if rng.random() < 0.05:
            s += rng.choice([" ", ")", "*", "/", "**", "<>", "$", "("])
        return s

    def dims(s):
        try:
            return str(ureg.parse_units(s).dimensionality)
        except Exception:  # noqa: BLE001 - only units that parse are grouped
            return None

    pool = [expr() for _ in range(6000)]
    groups = {}
    for s in pool:
        d = dims(s)
        if d is not None and d != "dimensionless":
            groups.setdefault(d, []).append(s)
    keys = sorted(k for k, g in groups.items() if len(g) > 1)
    cases = []
    while len(cases) < n * 2 // 3:
        g = groups[rng.choice(keys)]
        cases.append([2.25, rng.choice(g), rng.choice(g), "other"])
    while len(cases) < n:
        a = rng.choice(pool)
        b = rng.choice(pool) if rng.random() < 0.6 else rng.choice(names)
        cases.append([rng.choice([2.25, 1.0, -40.0, 0.0]), a, b, "other"])

    rows = []
    for v, a, b, s in cases:
        try:
            outcome = {"ok": repr(float(convert_units(v, a, b, system=None)))}
        except Exception as exc:  # noqa: BLE001 - every exception is an outcome
            outcome = {"err": type(exc).__name__, "msg": str(exc)}
        rows.append([v, a, b, s, outcome])
    with open(out_path, "w", encoding="utf-8") as fh:
        json.dump(rows, fh, ensure_ascii=False)
    print(f"wrote {len(rows)} rows to {out_path}")


if __name__ == "__main__":
    main()
