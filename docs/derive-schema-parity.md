# `derive-schema` parity with upstream (2026-10-27)

`linkml-tr-rs derive-schema` now writes byte-identical YAML to upstream
`linkml-map derive-schema` (v0.6.0-rc1) on every pair in `tests/derive_schema/cases.json`:
the vendored examples and golden fixtures, the 55 compliance combos, the legacy "attic"
specs, and hand-written feature cases (`tests/derive_schema/inputs/`). It was also fuzzed against
upstream in-process (about 2,000 random schema/spec pairs, success output and failure/success both
compared) with no remaining mismatches.

## How it works

`crates/linkml-map-core/src/inference/`:

| File | Upstream |
|------|----------|
| `schema_mapper.rs` | `linkml_map/inference/schema_mapper.py` (`SchemaMapper`, same method names) |
| `schema_view.rs` | the parts of `linkml_runtime.SchemaView` it calls (`imports_closure` incl. `from_schema` injection, `get_class`, `get_slot`, `get_enum`) |
| `metamodel.rs` + `metamodel.json` | `linkml_runtime` dataclasses: field order, `__post_init__` normalisation, `remove_empty_items` |

`metamodel.json` is generated from the installed `linkml_runtime` by `generate_metamodel.py`. The
derived schema is built from those dataclass-equivalents and dumped through the PyYAML emitter,
so key order, `name`/`text`/`tag` injection, `Bool(...)` coercion and dropped empties all match.
Containers are reference-counted because upstream relies on `copy()` being shallow.

Regenerate the corpus with `/home/user/upstream/upvenv/bin/python tests/derive_schema/generate.py
--discover` (`--only SUBSTRING` for a subset); the compliance inputs come from
`COMPLIANCE_EXPORT_DIR=tests/derive_schema/compliance cargo test -p linkml-map-conformance export_cases`.
The replay test is `crates/linkml-map-cli/tests/derive_schema_upstream_parity.rs`.

## Upstream behaviour reproduced on purpose (`PARITY:` in the code)

- `_copy_dict`: `exclude` on something never copied raises `KeyError`; a string `exclude` is a
  substring test.
- `copy(source_enum)` is shallow: permissible-value derivations write into the *source* enum's
  `permissible_values` (replacing PVs and dropping `meaning`); a missing source enum yields a
  `ClassDefinition`, so PV derivations or `mirror_source` then crash.
- `_derive_slot` with `target_definition` overwrites every field, set or not.
- `_derive_class`: for a class copied from a source class, `target_class.attributes = {}` /
  `.slot_usage = {}` become empty `JsonObj`s that `curr_v in ([], {})` does not match, so
  `target_definition` never fills them.
- `get_slot` is `lru_cache`d: a miss stays a miss even after a derivation merges the attribute
  into the shared source class.
- `_rewire_parent` raises when an `is_a`/mixin is not a source class; `dictionary_key` on a slot whose
  range is not a derived class raises `KeyError`.
- Spec loading: linkml's `ReferenceValidator` treats `range: Any` fields as single-valued, so
  `exclude: [a, b]` keeps only `a` (and `include`, `add`, `overrides`, `target_definition` likewise).
  Implemented in `normalise_spec_json` (`collapse_any_lists`).

## Remaining divergences

- Imports resolve as `SchemaView.imports_closure` does (`crates/linkml-map-core/src/schema/imports.rs`,
  shared with `map-data` and `validate-spec`): relative files, `file:` URLs, CURIE-mapped imports,
  `http(s):` URLs (fetched as `hbreader` fetches them) and the `linkml:` metamodel schemas, which are
  vendored from `linkml-runtime` 1.12.1 (`crates/linkml-map-core/src/schema/linkml_model/`), so a
  metamodel class or slot can be `populated_from` and is copied as upstream copies it. Remaining:
  - `https:` certificates are verified; `hbreader` uses an unverified SSL context, so upstream also
    accepts a self-signed or mismatched certificate. A failed fetch's `URLError` reason (other than a
    refused connection or an unknown host) and PyYAML's error text for an import `hbreader` takes
    for inline data are worded differently.
  - An `importmap` is not supported: no `linkml-map` 0.6.0 code path passes one to `SchemaView`
    (`cli/cli.py` L379, L494, L575, L622, L650; `transformer/transformer.py` L225-262;
    `session.py`; `utils/multi_file_transformer.py` L176), so only the default
    `{"linkml:": SCHEMA_DIRECTORY}` applies.
  - Invalid imports are rejected with upstream's `ValueError: <import> is not a valid URI or CURIE`
    by an approximation of `URIorCURIE.is_valid` (`schema::imports::is_uri_or_curie`).
- Schemas are parsed as YAML 1.2 (`serde_yaml_ng`); PyYAML's 1.1 scalars (`yes`/`no`, unquoted
  dates) can differ.
- Unknown fields in a spec are ignored; pydantic rejects them (`extra_forbidden`), so upstream
  fails on e.g. `tests/compliance/attic/mapping_norm.yaml`.
- Error text differs (Python tracebacks vs `Error: ...`); exit status agrees.
- `slot_derivation.value: [1, 2]` becomes `1` upstream (same `Any` collapse) and is not
  replicated for `value`, because it affects the engine; not checked here.
- The CLI takes upstream's positional `SCHEMA` argument and repeatable `-T` (files or directories,
  merged as upstream's `_load_specs`); `-s/--source-schema` is kept as an alias. As upstream, the
  pre-flight findings (`_pre_flight_validate`: the loader's deprecated-field findings, then the
  `validate-spec` checks of the loaded spec against `SCHEMA`) go to stderr first.

## `invert`

Implemented since: see [`invert-parity.md`](invert-parity.md).

## Suggested upstream issues (not filed)

- `ReferenceValidator` collapses a list in any `Any`-ranged field to its first element
  (`CopyDirective.include/exclude/add`, `overrides`, `target_definition`, `SlotDerivation.value`);
  empty lists become `null`.
- `SchemaMapper._copy_dict` aliases source elements into the target schema, so later merging
  and `_rewire_class` mutate the source `SchemaView`'s own schema.
- `_derive_enum` shallow-copies the enum (mutating the source's permissible values) and builds a
  `ClassDefinition` when the source enum is missing; `mirror_source` is a no-op because the dicts are shared.
- `_derive_class` never applies `target_definition.attributes`/`slot_usage` to a class derived from a
  source class (`JsonObj` vs `{}` comparison).
- `_copy_dict` with `exclude` but no `copy_all` raises `KeyError`.
- `_rewire_parent` crashes with `AttributeError` on a parent that is not a source class.
- `derive-schema` ignores `source_schema_patches`.
