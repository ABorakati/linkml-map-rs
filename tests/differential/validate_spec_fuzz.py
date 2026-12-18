"""Differential fuzz of ``validate-spec`` against upstream.

Usage (under the pinned upstream venv)::

    python tests/differential/validate_spec_fuzz.py --rust BIN --seeds SPEC... [--plain] [--mutations N] [--seed S] [--out DIR] [--with-schemas]

Runs upstream in process (click's CliRunner) and the Rust binary as a subprocess on each seed spec
(``--plain``) and on ``N`` random mutations of them (wrong types, unknown and odd keys, deletions,
renames, list and compact-key forms, wrapping, ``null``, subtrees shared as YAML aliases), written to
a scratch directory.  A case matches when the exit code, stdout and stderr are upstream's; for an
exception that escapes, stderr must end with its ``Error: <Type>: <str(exc)>`` line.  The text after
``Could not load ... schema '...':`` is masked (it depends on the network).

With ``--with-schemas``, a seed whose directory holds ``schema.yaml`` (and ``target.yaml``) is
pointed at them (``source_schema: {name: schema.yaml}``, ``target_schema: {name: target.yaml}``,
dropped without one), and each spec runs in a scratch directory holding copies of them, so its
relative schema paths resolve and the semantic checks run against the schemas.  Each mismatch is written
to ``DIR/failNNNNN/`` (``spec.yaml``, ``up.txt``, ``rs.txt``, ``origin.txt``); the last line printed
is a JSON summary with the match rate.
"""
import argparse
import copy
import datetime
import json
import os
import random
import re
import shutil
import subprocess
import tempfile
from pathlib import Path

import yaml
from click.testing import CliRunner
from linkml_map.cli.cli import main as up_main

RUNNER = CliRunner()


def run_up(path):
    res = RUNNER.invoke(up_main, ["validate-spec", path], catch_exceptions=True)
    exc = res.exception
    err = res.stderr
    last = err.rstrip("\n").split("\n")[-1] if err.strip() else ""
    is_exc = False
    if exc is not None and not isinstance(exc, SystemExit):
        is_exc = True
        # the class as the traceback names it (``module.Class`` outside ``builtins``), as ``harness.py_class_name``
        module, name = type(exc).__module__, type(exc).__qualname__
        last = f"Error: {name if module in ('builtins', '__main__') else f'{module}.{name}'}: {exc}"
    return res.exit_code, res.stdout_bytes, err, last, is_exc


def run_rs(binary, path):
    p = subprocess.run([binary, "validate-spec", path], capture_output=True, timeout=60, check=False,
                       env={**os.environ, "RUST_BACKTRACE": "0"})
    err = p.stderr.decode("utf-8", "replace")
    last = err.rstrip("\n").split("\n")[-1] if err.strip() else ""
    return p.returncode, p.stdout, err, last


WRONG = [3, -1, 0, 1.5, 0.0, True, False, None, "x", "", "a b", "foo:bar", [], ["a"], [1, 2], [[1]], {}, {"a": 1},
         {"x y": 2}, datetime.date(2024, 1, 2), datetime.datetime(2024, 1, 2, 3, 4, 5),  # noqa: DTZ001 (a YAML timestamp without a zone)
         "2024-01-01", "true", "1",
         [None], [{"a": 1}], {"name": "n"}, {1: "a"}, {None: 1}, 10**30, "http://example.org/x"]
KEYS = ["foo", "bogus key", "x:y", 1, None, True, 1.5, datetime.date(2020, 1, 1), "name", "sources", "populated_from",
        "expr", "class_derivations", "slot_derivations", "object_derivations", "value_mappings", "type", "range",
        "unit", "joins", "copy_directives", "is_a", "mixins", "hide", "mirror_source", "permissible_value_derivations",
        "enum_derivations", "derived_from", "aggregation_operation", "cast_collection_as", "pivot_operation",
        "stringification", "offset", "inverse_of", "id", "version", "publication_date", "prefixes", "creator",
        "source_schema", "target_schema", "class_defaults", "mint_ids", "documentation", "license", "a_b", "_x",
        "1abc", "ab\n", "it's"]
ENUMISH = ["SUM", "sum", "LIST", "MultiValued", "bogus", "SingleValued", "MultiValuedList", "JSON", "YAML", "LONG_TO_WIDE"]


def paths(obj, prefix=(), seen=()):
    yield prefix, obj
    if id(obj) in seen:
        return
    seen = seen + (id(obj),)
    if isinstance(obj, dict):
        for k, v in list(obj.items()):
            yield from paths(v, prefix + (k,), seen)
    elif isinstance(obj, list):
        for i, v in enumerate(obj):
            yield from paths(v, prefix + (i,), seen)


def cyclic(obj, stack=()):
    if isinstance(obj, (dict, list)):
        if id(obj) in stack:
            return True
        stack = stack + (id(obj),)
        children = obj.values() if isinstance(obj, dict) else obj
        return any(cyclic(c, stack) for c in children)
    return False


def get_parent(root, path):
    cur = root
    for p in path[:-1]:
        cur = cur[p]
    return cur


def rand_value(rng, root):
    r = rng.random()
    if r < 0.6:
        return copy.deepcopy(rng.choice(WRONG))
    if r < 0.75:
        return rng.choice(ENUMISH)
    if r < 0.85:
        # share an existing subtree (YAML alias)
        nodes = [v for _, v in paths(root) if isinstance(v, (dict, list))]
        if nodes:
            return rng.choice(nodes)
    if r < 0.95:
        return {rng.choice(KEYS): copy.deepcopy(rng.choice(WRONG))}
    return [copy.deepcopy(rng.choice(WRONG)) for _ in range(rng.randint(1, 3))]


def mutate(rng, spec):
    spec = copy.deepcopy(spec)
    for _ in range(rng.randint(1, 3)):
        if cyclic(spec):
            break
        all_paths = [p for p, _ in paths(spec)]
        path = rng.choice(all_paths)
        node = spec
        for p in path:
            node = node[p]
        op = rng.random()
        try:
            if op < 0.35 and path:
                parent = get_parent(spec, path)
                parent[path[-1]] = rand_value(rng, spec)
            elif op < 0.55 and isinstance(node, dict):
                node[rng.choice(KEYS)] = rand_value(rng, spec) if rng.random() < 0.7 else copy.deepcopy(rng.choice(WRONG[:12]))
            elif op < 0.65 and path:
                parent = get_parent(spec, path)
                if isinstance(parent, dict):
                    del parent[path[-1]]
                else:
                    parent.pop(path[-1])
            elif op < 0.75 and isinstance(node, dict) and node:
                k = rng.choice(list(node))
                node[rng.choice(KEYS)] = node.pop(k)
            elif op < 0.83 and isinstance(node, dict) and node and path:
                # dict-of-bodies -> list form (explicit names or compact keys)
                parent = get_parent(spec, path)
                if rng.random() < 0.5:
                    parent[path[-1]] = [{k: v} for k, v in node.items()]
                else:
                    parent[path[-1]] = [dict(v, name=k) if isinstance(v, dict) else v for k, v in node.items()]
            elif op < 0.9 and path:
                parent = get_parent(spec, path)
                parent[path[-1]] = [node]
            elif op < 0.95 and isinstance(node, list) and node and path:
                parent = get_parent(spec, path)
                parent[path[-1]] = node[0]
            elif isinstance(node, dict) and node:
                k = rng.choice(list(node))
                node[k] = None
        except (KeyError, IndexError, TypeError):
            # an earlier step of this mutation reshaped the path
            continue
    return spec


def dump(obj):
    return yaml.safe_dump(obj, sort_keys=False, allow_unicode=True)


_NET = re.compile(r"(Could not load (?:source|target) schema '[^']*'): .*")


def mask(err):
    return _NET.sub(r"\1: <masked>", err)


def point_at_schemas(seed_path, data):
    """``data`` with its schema references pointed at the seed's ``schema.yaml`` / ``target.yaml``,
    and the directory holding them (``None`` when the seed has no ``schema.yaml``)."""
    d = Path(seed_path).parent
    if not (d / "schema.yaml").is_file() or not isinstance(data, dict):
        return data, None
    data = dict(data)
    data["source_schema"] = {"name": "schema.yaml"}
    if (d / "target.yaml").is_file():
        data["target_schema"] = {"name": "target.yaml"}
    else:
        data.pop("target_schema", None)
    return data, d


def compare(binary, path, text=None):
    up = run_up(path)
    rs = run_rs(binary, path)
    up_err = mask(up[2])
    if up[4]:
        up_err += up[3] + "\n"
    rs_err = mask(rs[2])
    # the "Error: Type: str(exc)" line (str(exc) may span lines) is the tail of stderr
    at = ("\n" + rs_err).rfind("\nError: ")
    rs_tail = rs_err[at:] if at >= 0 else rs[3]
    ok_last = (up[3] + "\n" == rs_tail) if up[4] else (mask(up[3]) == mask(rs[3]))
    ok = up[0] == rs[0] and up[1] == rs[1] and ok_last and up_err == rs_err
    return ok, up, rs


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--rust", required=True)
    ap.add_argument("--seeds", nargs="+", required=True)
    ap.add_argument("--mutations", type=int, default=0)
    ap.add_argument("--seed", type=int, default=0)
    ap.add_argument("--out", default="vspec-out")
    ap.add_argument("--plain", action="store_true", help="also compare the seeds unmutated")
    ap.add_argument("--with-schemas", action="store_true",
                    help="point each seed at the schema.yaml / target.yaml beside it and run it next to copies")
    args = ap.parse_args()
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    rng = random.Random(args.seed)
    seeds = []
    for s in args.seeds:
        try:
            data = yaml.safe_load(Path(s).read_text())
        except (OSError, yaml.YAMLError):
            data = None
        seeds.append((s, data))
    total = fails = 0
    tmp = Path(tempfile.mkdtemp(prefix="vspec-"))
    # The directory each seed's specs are written to: the scratch root, or (--with-schemas) one
    # per seed holding copies of its schemas.
    seed_dirs = {}
    if args.with_schemas:
        pointed = []
        for i, (s, data) in enumerate(seeds):
            data, schema_dir = point_at_schemas(s, data)
            if schema_dir is not None:
                sd = tmp / f"s{i}"
                sd.mkdir()
                for name in ("schema.yaml", "target.yaml"):
                    if (schema_dir / name).is_file():
                        shutil.copy(schema_dir / name, sd / name)
                seed_dirs[s] = sd
                pointed.append((s, data))
        seeds = pointed

    def record(name, text, up, rs, schema_dir=None):
        nonlocal fails
        fails += 1
        d = out / f"fail{fails:05d}"
        d.mkdir(exist_ok=True)
        (d / "spec.yaml").write_text(text)
        (d / "up.txt").write_text(f"rc={up[0]}\n--stdout--\n{up[1].decode()}\n--stderr--\n{up[2]}\n--last--\n{up[3]}\n")
        (d / "rs.txt").write_text(f"rc={rs[0]}\n--stdout--\n{rs[1].decode()}\n--stderr--\n{rs[2]}\n--last--\n{rs[3]}\n")
        (d / "origin.txt").write_text(name)
        for f in schema_dir.iterdir() if schema_dir else ():
            if f.name in ("schema.yaml", "target.yaml"):
                shutil.copy(f, d / f.name)

    if args.plain:
        for s, data in seeds:
            total += 1
            if s in seed_dirs:
                p = seed_dirs[s] / "plain.yaml"
                text = dump(data)
                p.write_text(text)
            else:
                p, text = Path(s), Path(s).read_text()
            ok, up, rs = compare(args.rust, str(p))
            if not ok:
                record(s, text, up, rs, seed_dirs.get(s))
    if args.mutations:
        usable = [(s, d) for s, d in seeds if isinstance(d, dict)]
        for i in range(args.mutations):
            s, d = rng.choice(usable)
            m = mutate(rng, d)
            if cyclic(m):
                continue
            try:
                text = dump(m)
            except yaml.YAMLError:
                continue
            p = seed_dirs.get(s, tmp) / f"m{i}.yaml"
            p.write_text(text)
            total += 1
            ok, up, rs = compare(args.rust, str(p))
            if not ok:
                record(f"{s} mutation {i}", text, up, rs, seed_dirs.get(s))
            p.unlink()
    print(json.dumps({"total": total, "fails": fails, "match_rate": (total - fails) / max(total, 1)}))


if __name__ == "__main__":
    main()
