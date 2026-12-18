"""Differential fuzzing of how a LinkML schema fails to construct: upstream linkml-runtime vs the Rust port.

Every mutation of a seed schema (a field of any metamodel class set to a value of another type, an unknown key, a
missing name or id, a collection in another form, a duplicate name, a bad CURIE, URI or NCName, ...) is loaded

* ``--construct``: by ``YAMLLoader().load(path, target_class=SchemaDefinition)`` in process, with and without
  ``linkml.utils.rawloader``'s ``MissingRequiredField`` patch, and by the Rust loader
  (``crates/linkml-map-schemaview/examples/schema_load.rs``, built in release mode); the exception (class and
  ``str``) or the loaded object, with the type of every value, must be the same;
* ``--cli N``: for ``N`` of them (one or more per distinct upstream outcome), through every command that loads a
  schema (``map-data -s`` / ``--target-schema``, ``validate-spec`` with ``--source-schema`` and with the spec's
  ``source_schema``, ``derive-schema``, ``invert``, ``compile``), as the root schema and as a local import, by the
  upstream CLI and ``linkml-tr-rs``; exit code, stdout and stderr (upstream's traceback reduced to its
  ``Error: Type: str(exc)`` line) must be the same.

Run under the upstream venv::

    $UPSTREAM_PY tests/differential/schema_load_fuzz.py --construct 3000 --cli 60 --seed 1

Environment: ``UPSTREAM_BIN`` (upstream ``linkml-map``), ``LINKML_TR_RS`` (Rust CLI), ``SCHEMA_LOAD_BIN`` (the
example binary; default ``$CARGO_TARGET_DIR/release/examples/schema_load``).
"""

from __future__ import annotations

import argparse
import collections
import concurrent.futures
import dataclasses
import datetime
import json
import os
import random
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

import yaml

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
TABLE = json.loads((REPO / "crates/linkml-map-schemaview/src/pyinit/table.json").read_text())

# ── the seed schema ──────────────────────────────────────────────────────────

SEED = {
    "id": "https://example.org/s",
    "name": "s",
    "title": "Seed",
    "description": "A seed schema",
    "version": "1.0",
    "license": "CC0",
    "prefixes": {"linkml": "https://w3id.org/linkml/", "ex": {"prefix_prefix": "ex", "prefix_reference": "https://example.org/"}},
    "default_prefix": "ex",
    "default_range": "string",
    "imports": ["linkml:types"],
    "emit_prefixes": ["ex"],
    "default_curi_maps": ["semweb_context"],
    "see_also": ["https://example.org/doc"],
    "subsets": {"core": {"description": "core subset"}},
    "settings": {"sep": "-"},
    "local_names": {"src": {"local_name_value": "v"}},
    "types": {"code": {"typeof": "string", "uri": "xsd:string", "pattern": "^[A-Z]+$"}},
    "enums": {
        "Colour": {
            "permissible_values": {"RED": {"description": "red", "meaning": "ex:Red"}, "GREEN": None},
            "annotations": {"a": "b"},
        }
    },
    "slots": {
        "id": {"identifier": True, "range": "string"},
        "colour": {"range": "Colour", "multivalued": False, "any_of": [{"range": "Colour"}]},
    },
    "classes": {
        "Person": {
            "description": "a person",
            "slots": ["id", "colour"],
            "attributes": {
                "age": {"range": "integer", "minimum_value": 0, "unit": {"ucum_code": "a"}},
                "nick": {"aliases": ["n"], "structured_aliases": [{"literal_form": "nk"}]},
            },
            "extensions": {"e": "v"},
            "rules": [{"preconditions": {"slot_conditions": {"id": {"range": "string"}}}}],
            "slot_usage": {"colour": {"required": True}},
            "in_subset": ["core"],
            "unique_keys": {"k": {"unique_key_slots": ["id"]}},
            "examples": [{"value": "x"}],
        },
        "Agent": {"abstract": True, "mixins": [], "is_a": None},
    },
}

#: ``(path in the seed, metamodel class at that path)``: where mutations land
LOCATIONS = [
    ((), "SchemaDefinition"),
    (("classes", "Person"), "ClassDefinition"),
    (("classes", "Agent"), "ClassDefinition"),
    (("classes", "Person", "attributes", "age"), "SlotDefinition"),
    (("classes", "Person", "slot_usage", "colour"), "SlotDefinition"),
    (("classes", "Person", "unique_keys", "k"), "UniqueKey"),
    (("slots", "id"), "SlotDefinition"),
    (("slots", "colour"), "SlotDefinition"),
    (("enums", "Colour"), "EnumDefinition"),
    (("enums", "Colour", "permissible_values", "RED"), "PermissibleValue"),
    (("types", "code"), "TypeDefinition"),
    (("subsets", "core"), "SubsetDefinition"),
    (("prefixes", "ex"), "Prefix"),
    (("local_names", "src"), "LocalName"),
    (("classes", "Person", "attributes", "age", "unit"), "UnitOfMeasure"),
    (("classes", "Person", "attributes", "nick", "structured_aliases", 0), "StructuredAlias"),
    (("classes", "Person", "rules", 0), "ClassRule"),
    (("classes", "Person", "rules", 0, "preconditions"), "AnonymousClassExpression"),
    (("slots", "colour", "any_of", 0), "AnonymousSlotExpression"),
]

#: the collections of the seed, and their key fields
COLLECTIONS = [
    ((), "prefixes", "prefix_prefix"),
    ((), "subsets", "name"),
    ((), "types", "name"),
    ((), "enums", "name"),
    ((), "slots", "name"),
    ((), "classes", "name"),
    ((), "settings", "setting_key"),
    (("classes", "Person"), "attributes", "name"),
    (("classes", "Person"), "slot_usage", "name"),
    (("classes", "Person"), "unique_keys", "unique_key_name"),
    (("enums", "Colour"), "permissible_values", "text"),
    (("enums", "Colour"), "annotations", "tag"),
    ((), "local_names", "local_name_source"),
    (("classes", "Person"), "extensions", "tag"),
    (("classes", "Person", "rules", 0, "preconditions"), "slot_conditions", "name"),
]

STRINGS = [
    "", "abc", "a b", "1abc", "_x", "x:y", "ex:Thing", "linkml:types", "https://example.org/a", "http://x", "not a uri",
    "_:x", "_:xy", "_:x:y", "a#b", "é", "ünï", "a\u0300", "\u0300a", "a\u02b0", "\u2160x", "x\u0660", "a\u00b7b", "a%b",
    "a(b)", "-a", ".a", "a.b", "2020-01-01", "2020-01-01T10:00:00", "2020-01-01 10:00:00+01:00", "2020-W01-1", "True",
    "true", "yes", "1", "0", "False", "OPTIONAL", "PRESENT", "ABSENT", "UNCOMMITTED", "skos:exactMatch", "CODE",
    "string", "integer", "Person", "Colour", "core", "id", "x\ny", "a\tb", "'q'", "\"dq\"", "://x", "ex:", ":x", "x/y",
    "[a]", "{a}", "12", " 12 ", "1_000", "1.5", "\U0001F600", "a\u200bb",
]


def palette(rng: random.Random):
    """A value of any type YAML loads."""
    kind = rng.randrange(12)
    if kind < 4:
        return rng.choice(STRINGS)
    if kind == 4:
        return rng.choice([None, True, False])
    if kind == 5:
        return rng.choice([0, 1, -5, 7, 10**30, 1.5, 0.0, -2.0, float("inf"), float("nan"), 1e20])
    if kind == 6:
        return rng.choice([datetime.date(2020, 1, 1), datetime.datetime(2020, 1, 1, 10, 0),  # noqa: DTZ001  (a naive datetime)
                           datetime.datetime(2020, 1, 1, 10, 0, tzinfo=datetime.timezone.utc)])
    if kind == 7:
        return rng.choice([[], [1], ["a"], ["a", "b"], [None], [[1]], [["x", "y"]], ["ex:a", "1x"], [{"a": 1}], [True]])
    if kind == 8:
        return rng.choice([{}, {"a": 1}, {"name": "x"}, {1: 2}, {"_if_missing": 1}, {"a": None}, {"": 1},
                           {"a": {"b": 1}}, {"name": None}, {"text": "x"}, {"a-b": [1]}, {True: "x"}])
    if kind == 9:
        return [palette(rng) for _ in range(rng.randrange(1, 3))]
    if kind == 10:
        return {rng.choice(STRINGS + ["name", "id", "text", "tag", "value"]): palette(rng) for _ in range(rng.randrange(1, 3))}
    return rng.choice(STRINGS)


def get_at(doc, path):
    for p in path:
        if isinstance(doc, list) and isinstance(p, int) and p < len(doc) or isinstance(doc, dict) and p in doc:
            doc = doc[p]
        else:
            return None
    return doc


def mutate(doc: dict, rng: random.Random) -> str:
    """Apply one mutation to ``doc`` in place; return what it did."""
    kind = rng.randrange(10)
    if kind <= 4:
        path, cls = rng.choice(LOCATIONS)
        target = get_at(doc, path)
        if not isinstance(target, dict):
            return "noop"
        fields = [f for f, _ in TABLE["classes"][cls]["fields"]]
        field = rng.choice(fields) if rng.random() < 0.93 else rng.choice(["foo", "Name", "class_uri ", "_x", 1, "<<"])
        value = palette(rng)
        target[field] = value
        return f"{'/'.join(map(str, path))}.{field} = {value!r}"
    if kind == 5:
        path, cls = rng.choice(LOCATIONS)
        target = get_at(doc, path)
        if isinstance(target, dict):
            for f in ("name", "id", "text", "prefix_reference", "prefix_prefix"):
                if f in target and rng.random() < 0.7:
                    del target[f]
                    return f"del {'/'.join(map(str, path))}.{f}"
        return "noop"
    if kind == 6:
        path, coll, key = rng.choice(COLLECTIONS)
        parent = get_at(doc, path)
        if not isinstance(parent, dict) or not isinstance(parent.get(coll), dict):
            return "noop"
        items = parent[coll]
        form = rng.randrange(6)
        if form == 0:  # list of objects with the key
            parent[coll] = [{key: k, **(v if isinstance(v, dict) else {})} for k, v in items.items()]
        elif form == 1:  # list of bare keys
            parent[coll] = list(items.keys())
        elif form == 2:  # list of one-key dicts
            parent[coll] = [{k: v} for k, v in items.items()]
        elif form == 3:  # duplicate key in list form
            lst = [{key: k, **(v if isinstance(v, dict) else {})} for k, v in items.items()]
            parent[coll] = lst + lst[:1]
        elif form == 4:  # list-of-lists form
            parent[coll] = [[k, palette(rng)] for k in items]
        else:  # a key that does not match the object's own
            k = next(iter(items))
            v = items[k] if isinstance(items[k], dict) else {}
            items[k] = {**v, key: palette(rng)}
        return f"{coll} form {form}"
    if kind == 7:
        path, coll, key = rng.choice(COLLECTIONS)
        parent = get_at(doc, path)
        if isinstance(parent, dict):
            parent[coll] = palette(rng)
            return f"{coll} = {parent[coll]!r}"
        return "noop"
    if kind == 8:
        path, coll, key = rng.choice(COLLECTIONS)
        parent = get_at(doc, path)
        if isinstance(parent, dict) and isinstance(parent.get(coll), dict):
            parent[coll][palette_key(rng)] = palette(rng)
            return f"{coll}[?] = ..."
        return "noop"
    # replace the whole document
    choice = rng.choice([None, {}, [], "ab", 5, [doc], [{"id": "http://x", "name": "a"}], ["x"], True, 1.5,
                         datetime.date(2020, 1, 1), {"name": "only"}, {"id": "only:x"}, {"id": "http://x/y#z"},
                         {"id": 5}, {"id": ["a"]}, {"name": "x y", "id": "http://x"}, {"id": "http://x/"}])
    doc.clear()
    doc["__replace__"] = choice
    return f"document = {choice!r}"


def palette_key(rng):
    return rng.choice(STRINGS + [1, True, None, 1.5, datetime.date(2020, 1, 1)])


class _Dumper(yaml.SafeDumper):
    pass


def _repr_float(dumper, value):
    # PyYAML writes nan/inf as .nan/.inf, which it reads back as floats
    return yaml.SafeDumper.represent_float(dumper, value)


_Dumper.add_representer(float, _repr_float)


def dump(doc) -> str:
    if "__replace__" in doc:
        doc = doc["__replace__"]
    if doc is None:
        return ""
    return yaml.dump(doc, Dumper=_Dumper, sort_keys=False, allow_unicode=True)


def text_mutate(text: str, rng: random.Random) -> tuple[str, str]:
    """A mutation of the YAML text itself: a repeated key, a merge key, an anchor and alias, a tag, an empty list
    element."""
    lines = text.splitlines(keepends=True)
    keyed = [i for i, ln in enumerate(lines) if re.match(r"^\s*[\w-]+:", ln)]
    if not keyed:
        return text, "noop"
    i = rng.choice(keyed)
    indent = re.match(r"^(\s*)", lines[i]).group(1)
    kind = rng.randrange(5)
    if kind == 0:
        lines.insert(i + 1, lines[i])
    elif kind == 1:
        lines.insert(i, f"{indent}<<: {{description: merged}}\n")
    elif kind == 2:
        lines[i] = re.sub(r":(\s|$)", r": &a\1", lines[i], count=1)
        lines.append("see_also: *a\n")
    elif kind == 3:
        lines[i] = re.sub(r":(\s|$)", r": !!str\1", lines[i], count=1)
    else:
        lines.insert(i, f"{indent}x_list: [a, , b]\n")
    return "".join(lines), f"text {kind} at line {i + 1}"


def gen_cases(n: int, seed: int):
    rng = random.Random(seed)
    for i in range(n):
        doc = json.loads(json.dumps(SEED))
        steps = [mutate(doc, rng) for _ in range(rng.choice([1, 1, 1, 2, 3]))]
        text = dump(doc)
        if rng.random() < 0.08:
            text, step = text_mutate(text, rng)
            steps.append(step)
        yield i, text, steps


# ── the upstream oracle ──────────────────────────────────────────────────────


def _upstream():
    from linkml_runtime.linkml_model.meta import SchemaDefinition
    from linkml_runtime.loaders.yaml_loader import YAMLLoader

    before = SchemaDefinition.__dict__.get("MissingRequiredField")
    from linkml.utils import (
        rawloader,  # noqa: F401  (patches SchemaDefinition.MissingRequiredField)
    )

    patched = SchemaDefinition.__dict__["MissingRequiredField"]

    def load(path: str, with_rawloader: bool):
        if with_rawloader:
            SchemaDefinition.MissingRequiredField = patched
        elif before is None:
            if "MissingRequiredField" in SchemaDefinition.__dict__:
                del SchemaDefinition.MissingRequiredField
        else:
            SchemaDefinition.MissingRequiredField = before
        try:
            schema = YAMLLoader().load(path, target_class=SchemaDefinition)
            # the loader records the file it read, which the Rust backends do themselves
            schema.source_file = None
            return {"schema": canon(schema)}
        except Exception as e:  # noqa: BLE001
            return {"error": f"{type(e).__name__}: {e}"}

    return load


def canon(x):
    """The type-annotated rendering ``pyinit::canonical`` gives the Rust loader's objects."""
    from jsonasobj2 import JsonObj
    from linkml_runtime.utils.enumerations import EnumDefinitionImpl
    from linkml_runtime.utils.yamlutils import YAMLRoot

    if x is None:
        return None
    if isinstance(x, bool):
        return x
    if isinstance(x, EnumDefinitionImpl):
        return {"enum": type(x).__name__, "code": x.code.text}
    if isinstance(x, YAMLRoot):
        return {"class": type(x).__name__, "fields": [[f.name, canon(getattr(x, f.name))] for f in dataclasses.fields(x)]}
    if isinstance(x, JsonObj):
        return {"JsonObj": [[k, canon(v)] for k, v in x._items()]}
    if isinstance(x, dict):
        return {"dict": [[canon(k), canon(v)] for k, v in x.items()]}
    if isinstance(x, list):
        return [canon(v) for v in x]
    if isinstance(x, int | float):
        return {"t": type(x).__name__, "v": int.__repr__(x) if isinstance(x, int) else float.__repr__(x)}
    if isinstance(x, str):
        return {"t": type(x).__name__, "v": str.__str__(x)}
    if isinstance(x, datetime.datetime):
        return {"t": "datetime.datetime", "v": str(x)}
    if isinstance(x, datetime.date):
        return {"t": "datetime.date", "v": str(x)}
    return {"t": type(x).__name__, "v": repr(x)}


def schema_load_bin() -> str:
    env = os.environ.get("SCHEMA_LOAD_BIN")
    if env:
        return env
    target = os.environ.get("CARGO_TARGET_DIR", str(REPO / "target"))
    return str(Path(target) / "release" / "examples" / "schema_load")


def run_construct(n: int, seed: int, show: int) -> int:
    load = _upstream()
    tmp = Path(tempfile.mkdtemp(prefix="slf-"))
    try:
        cases = {}
        for i, text, steps in gen_cases(n, seed):
            p = tmp / f"m{i}.yaml"
            p.write_text(text)
            cases[str(p)] = (text, steps)
        rust = collections.defaultdict(dict)
        files = list(cases)
        for start in range(0, len(files), 500):
            out = subprocess.run([schema_load_bin(), *files[start:start + 500]], capture_output=True, text=True, timeout=600,
                                 check=False)
            if out.returncode != 0:
                print(out.stderr[-3000:], file=sys.stderr)
            for line in out.stdout.splitlines():
                r = json.loads(line)
                rust[r["file"]][r.get("rawloader")] = r
        mism = collections.Counter()
        examples = collections.defaultdict(list)
        outcomes = collections.Counter()
        for f, (text, steps) in cases.items():
            for rl in (False, True):
                up = load(f, rl)
                rs = rust[f].get(rl, {"error": "<missing>"})
                rs = {k: v for k, v in rs.items() if k in ("schema", "error")}
                if "schema" in rs:  # (as upstream's, see ``_upstream``)
                    rs["schema"]["fields"] = [[k, None if k == "source_file" else v] for k, v in rs["schema"]["fields"]]
                key = up.get("error", "OK").split(":")[0]
                outcomes[key] += 1
                if up != rs:
                    sig = (key, rs.get("error", "OK").split(":")[0])
                    mism[sig] += 1
                    if len(examples[sig]) < show:
                        examples[sig].append((text, steps, rl, up, rs))
        total = 2 * len(cases)
        print(f"construct: {total} loads, {sum(mism.values())} mismatches; upstream outcomes {dict(outcomes.most_common())}")
        for sig, count in mism.most_common():
            print(f"\n== upstream {sig[0]} / rust {sig[1]}: {count}")
            for text, steps, rl, up, rs in examples[sig]:
                print(f"-- steps {steps} rawloader={rl}")
                if os.environ.get("SLF_TEXT"):
                    print(text[:1500])
                if "schema" in up and "schema" in rs:
                    where, x, y = first_difference(up["schema"], rs["schema"])
                    print(f"   at {where}:\n   up: {json.dumps(x)[:400]}\n   rs: {json.dumps(y)[:400]}")
                else:
                    print(f"   up: {short(up)}\n   rs: {short(rs)}")
        return sum(mism.values())
    finally:
        shutil.rmtree(tmp)


def short(r):
    if "error" in r:
        return r["error"][:400]
    return json.dumps(r["schema"])[:400]


def first_difference(a, b, path="$"):
    """The first place two renderings differ, as ``(path, a's part, b's part)``."""
    if type(a) is not type(b):
        return path, a, b
    if isinstance(a, dict):
        for k in list(a) + [k for k in b if k not in a]:
            if a.get(k) != b.get(k):
                return first_difference(a.get(k), b.get(k), f"{path}.{k}")
    elif isinstance(a, list):
        for i, (x, y) in enumerate(zip(a, b)):
            if x != y:
                label = x[0] if isinstance(x, list) and len(x) == 2 and isinstance(x[0], str) else i
                return first_difference(x, y, f"{path}[{label}]")
        if len(a) != len(b):
            return f"{path}.len", len(a), len(b)
    return path, a, b


# ── the CLI ──────────────────────────────────────────────────────────────────

SPEC = """class_derivations:
  Person:
    populated_from: Person
    slot_derivations:
      id: {}
"""


def up_stderr(err: str) -> str:
    if "Traceback (most recent call last):" not in err:
        return err.rstrip("\n")
    head = err.split("Traceback (most recent call last):", 1)[0]
    lines = [ln for ln in err.splitlines() if ln.strip()]
    last = ""
    for i in range(len(lines) - 1, -1, -1):
        if re.match(r"^[A-Za-z_][\w.]*(Error|Exception|Warning|Exit|Interrupt)\b", lines[i]):
            last = "\n".join(lines[i:])
            break
    # the class without its module, as `harness.parse_upstream_traceback` reads it
    last = re.sub(r"^(?:[A-Za-z_]\w*\.)+(?=[A-Za-z_]\w*(?::|$))", "", last)
    return (head + "Error: " + last).rstrip("\n")


def cli_commands(d: Path, schema: str) -> dict[str, list[str]]:
    (d / "spec.yaml").write_text(SPEC)
    (d / "spec_src.yaml").write_text(f"source_schema: {schema}\n" + SPEC)
    (d / "good.yaml").write_text(dump(json.loads(json.dumps(SEED))))
    (d / "data.yaml").write_text("id: P1\n")
    return {
        "map-data -s": ["map-data", "-T", "spec.yaml", "-s", schema, "--source-type", "Person", "data.yaml"],
        "map-data --target-schema": ["map-data", "-T", "spec.yaml", "-s", "good.yaml", "--source-type", "Person",
                                     "--target-schema", schema, "data.yaml"],
        "validate-spec --source-schema": ["validate-spec", "--source-schema", schema, "spec.yaml"],
        "validate-spec spec source_schema": ["validate-spec", "spec_src.yaml"],
        "derive-schema": ["derive-schema", "-T", "spec.yaml", schema],
        "invert": ["invert", "-T", "spec.yaml", schema],
        "compile": ["compile", "-T", "spec.yaml", "-s", schema],
    }


def run_cli_case(text: str, as_import: bool) -> list[tuple[str, tuple, tuple]]:
    up_bin = os.environ.get("UPSTREAM_BIN", str(Path(sys.executable).parent / "linkml-map"))
    rs_bin = os.environ.get("LINKML_TR_RS", str(Path(os.environ.get("CARGO_TARGET_DIR", REPO / "target")) / "release/linkml-tr-rs"))
    d = Path(tempfile.mkdtemp(prefix="slc-"))
    try:
        if as_import:
            (d / "imp.yaml").write_text(text)
            root = json.loads(json.dumps(SEED))
            root["imports"] = ["linkml:types", "imp"]
            (d / "schema.yaml").write_text(dump(root))
        else:
            (d / "schema.yaml").write_text(text)
        out = []
        for name, args in cli_commands(d, "schema.yaml").items():
            res = []
            for exe in (up_bin, rs_bin):
                p = subprocess.run([exe, *args], capture_output=True, cwd=d, timeout=120, check=False)
                err = p.stderr.decode(errors="replace")
                err = up_stderr(err) if exe == up_bin else err.rstrip("\n")
                res.append((p.returncode, p.stdout.decode(errors="replace"), err.replace(str(d), "<d>")))
            if res[0] != res[1]:
                out.append((name, res[0], res[1]))
        return out
    finally:
        shutil.rmtree(d)


def run_cli(n: int, seed: int, show: int) -> int:
    load = _upstream()
    rng = random.Random(seed + 1)
    tmp = Path(tempfile.mkdtemp(prefix="slp-"))
    picked = []
    seen = collections.Counter()
    try:
        for i, text, steps in gen_cases(n * 20, seed):
            p = tmp / "s.yaml"
            p.write_text(text)
            r = load(str(p), True)
            sig = re.sub(r"['\"].*", "", r.get("error", "OK"))[:60]
            if seen[sig] < 2 or rng.random() < 0.02:
                seen[sig] += 1
                picked.append((text, steps))
            if len(picked) >= n:
                break
    finally:
        shutil.rmtree(tmp)
    bad = 0
    jobs = [(k, text, steps, as_import) for k, (text, steps) in enumerate(picked) for as_import in (False, True)]
    with concurrent.futures.ThreadPoolExecutor(int(os.environ.get("SLF_JOBS", "3"))) as pool:
        results = pool.map(lambda job: run_cli_case(job[1], job[3]), jobs)
        for (k, text, steps, as_import), diffs in zip(jobs, results):
            if diffs:
                bad += 1
                if bad <= show:
                    print(f"\n### case {k} import={as_import} steps={steps}\n{text[:800]}")
                    for name, up, rs in diffs:
                        print(f"  {name}:\n    up {up!r:.700}\n    rs {rs!r:.700}")
    print(f"cli: {2 * len(picked)} runs ({len(picked)} schemas, root and import), {bad} with differences")
    return bad


# ── corpus cases ─────────────────────────────────────────────────────────────

CORPUS_SPEC = """class_derivations:
  Person:
    populated_from: Person
    slot_derivations:
      id: {}
      name: {}
"""
CORPUS_SCHEMA = """id: https://example.org/s
name: s
imports:
- linkml:types
default_range: string
classes:
  Person:
    attributes:
      id:
        identifier: true
      name: {}
"""

#: ``map-data`` cases: (name, source schema, the local import ``imp.yaml`` the source schema then imports, if any)
CORPUS_CASES = [
    # coerced by `__post_init__`: the schema loads
    ("coerced_values", CORPUS_SCHEMA.replace("name: s\n", "name: s\ndescription: 5\nversion: 1.5\n").replace(
        "      name: {}\n", "      name:\n        description: 6\n        required: 'false'\n        rank: '3'\n"), None),
    # the root is loaded before `_pre_flight_validate` imports `linkml.utils.rawloader`
    ("root_without_id", CORPUS_SCHEMA.replace("id: https://example.org/s\n", ""), None),
    ("root_without_name", CORPUS_SCHEMA.replace("name: s\n", ""), None),
    # the imports closure is read in `_pre_flight_validate`, after it
    ("import_without_id", None, "name: imp\n"),
    ("import_without_name", None, "id: https://example.org/imp/last\n"),
    ("unknown_keyword_in_attribute", CORPUS_SCHEMA.replace("      name: {}\n", "      name:\n        rnage: string\n"),
     None),
    ("not_a_boolean_json_obj", CORPUS_SCHEMA.replace("        identifier: true\n", "        identifier:\n          a-b: 1\n"),
     None),
    ("bad_ncname_in_import", None, "id: https://example.org/imp\nname: 'a b'\n"),
    ("not_a_datetime", CORPUS_SCHEMA + "created_on: 12:34\n", None),
    ("permissible_value_list_duplicate", CORPUS_SCHEMA + "enums:\n  E:\n    permissible_values:\n    - text: a\n    - text: a\n",
     None),
    ("a_list_document", "- " + CORPUS_SCHEMA.replace("\n", "\n  ").rstrip() + "\n", None),
    ("empty_import", None, "{}\n"),
    # an `Extension` built from a bare tag has no value
    ("extensions_without_values", CORPUS_SCHEMA + "subsets:\n  core:\n    extensions: [a, b]\n", None),
]


def record_corpus() -> None:
    """Record :data:`CORPUS_CASES` with ``harness.save_corpus_case`` (upstream run as a subprocess: whether
    ``linkml.utils.rawloader`` has been imported is per process)."""
    sys.path.insert(0, str(HERE))
    import harness as H

    for name, schema, imp in CORPUS_CASES:
        with H.tmp_case_dir() as d:
            root = schema if schema is not None else CORPUS_SCHEMA.replace("- linkml:types\n", "- linkml:types\n- imp\n")
            (d / "schema.yaml").write_text(root)
            if imp is not None:
                (d / "imp.yaml").write_text(imp)
            (d / "spec.yaml").write_text(CORPUS_SPEC)
            (d / "data").mkdir()
            (d / "data" / "Person.yaml").write_text("id: P1\nname: Al\n")
            case = H.Case(root=str(d), input="data/Person.yaml", source_type="Person", formats=["yaml", "json"],
                          extra=["imp.yaml"] if imp is not None else [])
            res = H.compare_case(case, "subprocess")
            dest = H.save_corpus_case(case, res, H.REPO / "tests/differential/corpus",
                                      note=f"recorded by schema_load_fuzz.py --record: {name}", seed="schema_load_fuzz.py")
            print(f"{name:40} {dest.name} {','.join(sorted({r.kind for r in res}))}")


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--construct", type=int, default=0, help="number of mutated schemas to load directly")
    ap.add_argument("--cli", type=int, default=0, help="number of mutated schemas to run through every command")
    ap.add_argument("--seed", type=int, default=1)
    ap.add_argument("--show", type=int, default=2, help="examples to print per mismatch class")
    ap.add_argument("--record", action="store_true", help="record the map-data corpus cases (CORPUS_CASES)")
    args = ap.parse_args()
    if args.record:
        record_corpus()
    bad = 0
    if args.construct:
        bad += run_construct(args.construct, args.seed, args.show)
    if args.cli:
        bad += run_cli(args.cli, args.seed, args.show)
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
