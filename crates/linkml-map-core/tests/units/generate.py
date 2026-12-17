#!/usr/bin/env python3
"""Regenerate `units_cases.json`, the differential corpus for `src/engine/units.rs`.

Each case is `[value, from_unit, to_unit, system, outcome]`, where `system` is
the unit system upstream's `perform_unit_conversion` picks (`"ucum"`, `"other"`
for `None`, the symbol / abbreviation / descriptive-name metaslots, or `"iec"`)
and `outcome` is what upstream linkml-map 0.6.0's
`functions.unit_conversion.convert_units` did: `{"ok": repr(float)}` or
`{"err": exception class name, "msg": str(exception)}`. Usage:

    /path/to/upstream-venv/bin/python generate.py

The units are every spelling the Rust unit table knows, plus a few that only
one of the two registries accepts, paired within each physical dimension and
across a few dimensions.
"""

import json
import warnings
from pathlib import Path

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
    out = Path(__file__).with_name("units_cases.json")
    with out.open("w", encoding="utf-8") as fh:
        fh.write("[\n")
        fh.write(",\n".join(json.dumps(c, ensure_ascii=False) for c in cases))
        fh.write("\n]\n")
    print(f"wrote {len(cases)} cases to {out}")


if __name__ == "__main__":
    main()
