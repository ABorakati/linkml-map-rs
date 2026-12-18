# Suggested upstream issues (not filed)

Upstream bugs and quirks found while porting `linkml/linkml-map` `v0.6.0-rc1` (October 2026) and `v0.6.0`
(November 2026) to Rust and fuzzing the two implementations against each other. None has been filed. The Rust port reproduces each behaviour
(marked `// PARITY:` in the code) unless a note says otherwise, so fixing one upstream means changing the port
when we re-pin.

The pin-drift reviews [`upstream-sync-2026-10-27.md`](upstream-sync-2026-10-27.md) and
[`upstream-sync-2026-11-26.md`](upstream-sync-2026-11-26.md) have the porting context.

## Security-relevant

- **Format-string escape in restricted mode.** `LinkMLEvaluator._eval_attribute` bypasses simpleeval's
  `DISALLOW_METHODS` and attribute allow-list, so `'{0.__class__.__mro__}'.format(x)` reaches private attributes.
  (The Rust port refuses this.)
- **Unrestricted mode exposes Python builtins** such as `open()` to spec expressions (`open(1)` closes the
  process's stdout).

## Expression evaluation

- `ZeroDivisionError` escapes the SQL-style null wrappers and aborts the row, even under `unrestricted_eval`,
  unlike every other arithmetic error.
- The `(TypeError, ValueError)` retry in `_null_propagating_arithmetic` re-raises on the second attempt for floats
  and bitwise operators; `1 in "1"` raises from inside the `except` handler while `"a" in 5` gives `None`.
- `_unrestricted_eval` swallows every error, so a typo such as `src.evnts` silently gives `None`; after a
  restricted failure a single (non-statement) expression always yields `None`, because the fallback returns
  `symtable["target"]`, which is never assigned.
- Restricted mode evaluates only the first statement of a block and returns it as the result.
- The restricted evaluator refuses attribute access on a comprehension variable (`[x.a for x in xs]`) while asteval
  allows it; a slot with the same name as the loop variable shadows the variable in `_eval_attribute`.
- `_distributed_getattr` on a plain dict never looks up the key (`{"a": 1}.a` raises `AttributeError`), while a
  `DynObj` returns the value, so behaviour depends on the slot's range; a `DynObj` is always truthy, even when empty.
- `_distributing` distributes over the first argument only (`contains(x, ['a'])` with a list `x`); `case()`
  unpacks a two-character string as a pair.
- `to_camel("")` raises `IndexError` and `last({...})` raises `KeyError` (not covered by `_null_safe`).
- simpleeval's `_eval_formattedvalue` ignores `!r`/`!s`/`!a` and the implicit `!r` of `{x=}`; `_eval_joinedstr`
  never accumulates `length`, so `MAX_STRING_LENGTH` is checked per part.
- `safe_power` rejects `9223372036854775807 ** 0`; `2**1000000` evaluates but cannot be printed past 4,300 digits;
  `round(x, n)` with a data-supplied huge `n` hangs.
- A bare function name such as `upper` evaluates to the function object.
- The validator's safe names omit `list`/`tuple`/`dict`/`set`, although the evaluator provides them.

## asteval (unrestricted statement blocks)

- `safe_pow`/`safe_lshift` compare their right operand with `exp > MAX_EXPONENT` for any `numbers.Number`, so a
  `complex` exponent (`2 ** 1j`) or shift count is a `TypeError` ('>' not supported between 'complex' and 'int').
- `safe_getattr` calls `getattr(obj, attr)` without a default, so any missing attribute raises, contradicting the
  `getattr(obj, attr, None)` that follows.
- `raise_exception` leaves `_interrupt` set after a handled error, silently skipping later statements in a loop
  body.
- `ExceptionHolder.exc_info` is empty for errors raised directly, so a typed `except` fails after `raise`.
- A function call replaces the symtable with a pre-call snapshot, so assignments to globals inside a function are
  lost.
- `while` with `continue` never re-tests the condition and loops forever.
- `{**m}` builds `{None: m}`; starred expressions are unsupported.

## Spec loading and validation

- `ReferenceValidator` treats an `Any`-ranged slot as single-valued, so a constant `value: [a, b]` (and
  `overrides`, `target_definition`, a copy directive's `include`/`exclude`/`add`) is silently truncated to its first
  element; `[[...]]` raises `NotImplementedError: List of Lists`.
- `value_mappings` with an empty-string value crashes spec loading (`TypeError: 'str' object does not support item
  assignment`).
  More generally, `ReferenceValidator.ensure_expanded_dict` treats a short-form key/value mapping whose values are all
  falsy (`{a: 0}`, `{a: false}`, `{a: ''}`, `{a: []}`) as already expanded and fails in `_add_pk`, while `{a: 1}`
  loads. This covers `value_mappings`, `expression_mappings`, `expression_to_value_mappings`,
  `expression_to_expression_mappings` and `prefixes`.
- `load_specification` normalises the caller's dict in place (the constructor deep-copies); `Transformer`'s third
  positional field is the private `_derived_specification`, so `ObjectTransformer(spec, sv, tv)` silently
  mis-binds.
- `_check_range_exists` relies on `all_types()` including the `linkml:types` builtins, so a schema without that
  import warns on `range: integer`.
- An undeclared target slot raises `ValueError` mid-row once a target schema is given, but `validate-spec` does not
  catch it.
- `_with_inherited_fields` extends list fields on every call (not idempotent), copies `is_a` from a mixin's
  ancestor, and copies every unset scalar.
- `pivot_operation` derivations are flagged by `missing_identifiers` though the runtime skips them.
- `_is_coerce_to_multivalued` lists `MultiValuedDict` twice (probably a typo for `MultiValuedList`).

## Transformation engine

- `perform_unit_conversion` ignores `unit_conversion` on a slot with no `populated_from` (`source_obj.get(None)`)
  and writes a `None` key when `target_magnitude_slot` is set without `target_unit_slot`; `convert_units` with an
  offset unit (for example `Cel` to `K`) as the source raises "Ambiguous operation with offset unit" for every
  magnitude except exactly 1 (`magnitude * ureg.parse_units(from_unit)`; pint's `Unit.__mul__` skips the offset check
  for 1). UCUM `ft` is a femtometric ton, so a spec writing `ft` for feet converts to grams.
- `perform_unit_conversion` converts a unit given only by `source_unit` or by a structured value in UCUM (`system`
  starts as `UnitSystem.UCUM`), so `source_unit: inch` fails ("'inch' is not a valid UCUM unit") while a schema
  `unit: {symbol: inch}` on the same slot converts in pint.
- An `expression_mappings` entry with no value (`{K: {key: K}}`) passes spec loading, then fails at map time with
  `'NoneType' object has no attribute 'strip'` from `_eval_expr`; a non-string value fails pre-flight with a bare
  `TypeError: compile() arg 1 must be a string`.
- A `uri` / `curie` range rewrites a value only in `map_object`'s type branch, so only a type-ranged source slot is
  rewritten (never a `value`, an `expr` or `uriorcurie`), and a value the converter cannot rewrite (an unknown
  prefix, a URI given for `uri`, a CURIE given for `curie`) silently becomes `None`. The converter holds only the
  schema's own `prefixes` and the specification's, not those of imports or `default_curi_maps`.
- `Decimal.normalize()` in content-id canonicalisation rounds to 28 digits, so ids for values differing beyond
  digit 28 merge; it also raises `decimal.Overflow` above exponent 999999 and silently rounds below -1000026.
- `--source-type X` with directory input forces `X` on every class derivation, so a second block over another table
  fails with "No such slot".
- Slot-level `sources` is nearly dead code. `induce_missing_values` writes `populated_from = <slot name>` on every slot
  derivation of the specification that sets none of `populated_from`, `expr`, `value` or `class_derivations`, and
  `_derive_slot` tries `populated_from` before `sources`, so `sources: [a, b]` on an ordinary slot silently reads the
  slot's own name (or, when the source class lacks it, fails with a bare `ValueError: No such slot ...` from
  `derived_specification` that escapes the `TransformationError` wrapper). The arm runs only for slot derivations
  induction never sees: those inherited through `is_a`/`mixins` (`_class_derivation_ancestors` reads the raw
  specification, not the derived one), those inside nested `class_derivations`, and ones whose `populated_from` or
  `expr` is `""`. The model still documents `sources` as "deprecated, use `populated_from`" while `populated_from`
  cannot take a list (#193).
- `_resolve_sources` does not check the `_AMBIGUOUS` sentinel that `_merge_rows` stores for a column both joined
  tables have, as every `populated_from` path does. A single ambiguous source leaks the sentinel into the output: YAML
  writes `!!python/object/apply:linkml_map.transformer.object_transformer._AmbiguousType []`, JSON raises `TypeError`,
  CSV/TSV write `<AMBIGUOUS>`. It also skips `_nullify_missing_values`, `value_mappings`/`expression_mappings` and
  `offset`, which the `populated_from` arm applies, and its debug message prints `slot_derivation.populated_from`
  (always `None` there).
- `induce_missing_values` tests `populated_from is None and expr is None and value is None` while `_derive_slot` tests
  truthiness, so a slot derivation with `populated_from: ""` or `expr: ""` is never induced and then matches no arm
  (`sources`, the implicit same-name copy).
- `induce_missing_values` raises eagerly: a bare slot derivation (no `populated_from`/`expr`/`value`/`range`) the source
  class lacks fails `derived_specification` with a bare `ValueError: No such slot ...` before any row, for an empty
  table, for an `is_a` template no block reads, and outside the `TransformationError` wrapper that names the derivation.
- `_derive_nested_objects` (09667a6, `v0.6.0`) drops a nested object when `all(v is None for v in obj.values())`, and
  `all()` over an empty dict is `True`. A nested class derivation that has no slot derivations, or only
  `hide: true` ones, therefore silently produces nothing (a single-valued slot gets `None`, a multivalued one `[]`)
  instead of `{}` or a message. Nothing tells the author that the derivation was dropped. Test the
  dict for emptiness separately (or warn) so the intent of 09667a6 ("slots all come out `None`") does not also cover
  "no visible slots". Found while porting 09667a6; reproduced against `v0.6.0`
  (`crates/linkml-map-schemaview/tests/empty_nested_objects.rs::an_object_with_no_slots_or_only_hidden_ones_is_empty`).

- `_reshape_collection` with `dictionary_key` runs `del v1[dictionary_key]` on the items it has just keyed. When
  `map_object` hands the items back unchanged (a string-ranged slot, for example) these are the source row's own
  dicts, so a later slot that reads the same source field sees the items without the key, and a second keyed slot
  over the field raises `KeyError`. The port keys a copy (an ignored `bug:` test records the difference).

## Foreign keys (`ObjectIndex`, `ProxyObject`)

- **A foreign key is dereferenced only for single-object input.** `cli.py::_map_data_single` (a YAML / JSON file)
  calls `tr.index(...)`; `_map_data_streaming` (a `.tsv` / `.csv` file or a directory, including a YAML or JSON
  table) never does, so there `{boss.label}` raises `'str' object has no attribute 'label'`, `src.boss.label` in a
  statement block silently gives `None`, and `populated_from: boss.label` gives `None` (with a logged warning). The
  same spec on the same data therefore succeeds or fails depending on the input kind. Dereferencing through the join
  engine or an index over the directory's tables would make the two paths agree.
- **`populated_from: boss.label` and `{boss.label}` resolve differently even with an index.** The path form looks up
  `(class, str(fk_value))` in `_source_object_cache`, whose keys hold the identifier as it is in the data, so an
  object with an integer identifier is never found; the expression form goes through `ProxyObject._map`, which looks
  up `(class, raw value)` and does find it (and does not find `"2"` for the integer `2`). The path form also reads
  the first object's attributes with `getattr` on the raw object, so it follows one reference only
  (`boss.boss.label` is `None`) where `{boss.boss.label}` follows each.
- **`ProxyObject` leaks.** With an index every slot read through `get_ctxt_obj_and_dict` becomes a `ProxyObject`:
  `{boss}` evaluates to the proxy (YAML output is a `!!python/object` dump of the whole index and the schema view;
  JSON output fails), `str({boss})` is `ProxyFor: {...}` and `{boss} == "B"` is false, so an expression that reads a
  reference without an attribute behaves differently with and without `index()`. An unknown attribute raises
  (`No such slot zzz as an attribute of Person ancestors or as a slot definition in the schema`) where a `DynObj`
  gives `None`.
- `ObjectIndex._index` keys the cache by `(class name, identifier)` with the last writer winning, and an object
  with no identifier slot by `str(obj)`; an object lacking its identifier slot value is keyed `(class, None)`, and
  `ProxyObject._map` would resolve a null reference to it (`_map(None, "Person")` finds `("Person", None)`), yet
  the expression `{boss.label}` with `boss: null` still gives `None`.
- `ObjectTransformer.index(dict)` with no `target` unpacks `[target] = [tree-root classes]`, so a schema with no or
  several tree roots fails with "not enough values to unpack" instead of a message naming `target`.
- `dynamic_object` raises on a key the schema does not know (`induced_slot`), so one stray key in a single-object
  input aborts the whole run at `index()`, before any row is mapped and even for a spec that reads no reference,
  while the same key in a table or directory row is ignored.

- `ProxyObject.__setattr__` writes through to the shadowed object, and a reference is blessed from the index's
  own `_source_object_cache` entry, so an unrestricted statement block that assigns to a referenced object
  (`src.org.label = ...`) changes the index for every later slot and row. The port's index is read-only and shared
  between parallel workers, so the assignment stays local to the block (an ignored `bug:` test records the
  difference).

## Join engine and lookup index

- Ambiguous merged-row columns (`_AMBIGUOUS`) are only checked at four read sites, so other reads (offset, `sources`,
  unit conversion, inline paths) leak the sentinel; for a nested derivation the per-row path passes `_AMBIGUOUS` to
  `lookup_row` as a key while the set-based engine resolves the same join from the primary row, so results depend on
  which path ran; `Bindings.__getitem__` hands `DynObj(**None)` for a join miss in `rows_by_table`.
- The two "Conflicting join specs" raise sites (`join_engine._collect_joins` and `engine._collect_all_joins`) word
  the message differently, only the join-engine one gives the "use distinct join names" advice, and
  `_collect_joins` prints an unresolved key as `None` where the per-row path raises a different `ValueError`.
- A table named after a SQL reserved word (for example `Order`) breaks the per-row `LookupIndex`, whose
  `CREATE TABLE` does not quote the name; a lookup key named like one (`order`, `at`) breaks its `CREATE INDEX`
  alike. The join engine quotes both and accepts them, so the same spec works or fails depending on which path
  takes the block.
- ~~`_perform_join_resolution` tests `field_path in class_induced_slots(joined_class)`, comparing a string with
  `SlotDefinition` objects, so it is always false and joined values are never range-, cardinality-, datatype- or
  enum-coerced.~~ **Resolved upstream** by #403 (closes #402, `0617b59`, in `v0.6.0`): the test is now
  `field_path in class_slots(joined_class)`, so joined values are coerced to the target like any other
  `populated_from`. Ported; see [`upstream-sync-2026-11-26.md`](upstream-sync-2026-11-26.md).
- `_resolve_joined_row` queries `lookup_index.lookup_row(table_name=<join alias>)`, so a join's `class_named` has no
  effect on which table is read: `transform_spec` registers `if join_name in data_loader` and the join engine reads
  `data_loader` under the join name too, so `joins: {org: {class_named: Org, ...}}` reads `org.tsv` and, with no
  such file, fails with DuckDB's `CatalogException: Table with name org does not exist!` at the first row that has a
  key (`class_named` only picks the schema class for the slot lookup that never matches, above). Either read the
  table under `class_named` or document that the join name must be the file stem. A join named like a single input
  file's table reads that file on the engine path but raises `ValueError: Cannot search for files when loader is in
  single-file mode.` on the per-row path.
- `DynObj.__getattr__` returns `None` for every missing attribute, hiding typos such as `Person.x` or `src.x`.
- The set-based join engine's row order depends on DuckDB internals (a `LEFT JOIN` probe returns matches first,
  caches small outputs, and changes order with several joins and with file size). An `ORDER BY` on the primary row
  number would make it deterministic and equal to the per-row fallback.
- The join engine hands the transformer a different primary row than the per-row path: every column goes through
  `_parse_numeric` and JSON is cast to `VARCHAR`, so `"007"` becomes `7` only when a block has joins.
  `LookupIndex.lookup_row` likewise coerces text cells to numbers.
- The join engine lets DuckDB infer the type of every JSON column (`read_json_auto`) and casts it back to `VARCHAR`, so
  the text changes with the inference: `-9223372036854775809` reads back as `-9223372036854775808` (a `DOUBLE`; up to
  `2^64 - 1` it is a `HUGEINT` and stays exact), `2020-01-01T10:00:00Z` as `2020-01-01 10:00:00`, `7F0D...` UUIDs in
  lower case, `10:00` as `10:00:00`, and the text `epoch` or `infinity` in a date-shaped column as `1900-01-01`
  (`StrpTimeFormat::ParseResult::TryToDate` ignores `is_special`). A column is typed from the first 20,480 records,
  vector by vector (2,048): a candidate type dropped in one vector is never reconsidered, so 2,048 dates followed by
  one UUID make the column a `UUID` and the read raises `Could not convert string '2020-01-01' to INT128`. A newline-
  delimited file's last line (no final newline) is a vector of its own. Reading the columns as `VARCHAR`
  (`columns=` from `DESCRIBE`, or `all_varchar`-style options) would make the JSON path as predictable as the CSV one.
- A joined table whose name is a SQL keyword (for example `Order`) fails, because the table name is interpolated
  into SQL; a join over a table with no file fails with DuckDB's `CatalogException` instead of naming the join.
- `read_json_auto`'s default `sample_size` (20,480 rows) silently drops columns that first appear later in
  Parquet/DuckDB output; ISO timestamp typing differs between duckdb 1.5.2 and 2.0.0.

## Input and output

- `map-data -f json`/`jsonl` crashes on YAML-loaded dates (`TypeError: Object of type date is not JSON
  serializable`), for example on upstream's own `personinfo_basic` example.
- `_DecimalDumper` does not exempt `Decimal` from YAML aliasing, so one value copied into two slots is written as
  `&id001` / `*id001`.
- `_DelimitedFileLoader` keeps `None` for missing trailing cells while dropping empty ones, and keeps a BOM in the
  first header; `data_loaders._NUMERIC_TYPE_NAMES` coerces decimal source columns to float (not exact for TSV).
- Pure-Python `yaml.safe_load` rejects tab-indented JSON, so `cli.py` falls back to `json.loads`, and `1e5`
  parses as a string whenever YAML accepts the document.
- `DataLoader._find_file` matches lowercase extensions only while `get_available_identifiers` lowercases them, so
  `X.TSV` is listed as available but never found; `.jsonl` is omitted, and the "no input" error prints `found []`
  with no hint.
- A slot expression that evaluates to a `complex` (`(-8) ** 0.5`, `1j`) reaches the writers: `map-data -f json`/`jsonl`
  abort part-way with `TypeError: Object of type complex is not JSON serializable`, while `-f yaml` writes
  `!!python/complex '1.7e-16+2.83j'` (the full `yaml.Dumper`, which also emits `!!python/tuple`/`!!set`, and a file
  `safe_load` then refuses) and the delimited writers write `str(z)`. An integer above 4300 digits likewise aborts
  every writer with CPython's `ValueError: Exceeds the limit (4300 digits)`.
- `-O` is silently ignored for single-object input; `chunked(it, 0)` (`--chunk-size 0`) drops all output without reading any row, and a negative size
  surfaces as `islice`'s `ValueError` (click's `INT` should be `IntRange(min=1)`). The port mirrors both.
- A failed `-f parquet`/`duckdb` run leaves `<output>.staging.jsonl` beside the output: `MultiStreamWriter.write_all`
  has no `finally`, and `finalize_path` unlinks the staging file only after a successful conversion (an empty one
  is left even when the run fails before any row, such as "No input data for any class derivation"). The port
  mirrors this.

## derive-schema (`SchemaMapper`)

- `_copy_dict` aliases source objects into the target, so merge and rewire mutate the source schema.
- `_derive_enum` shallow-copies and mutates the source enum, builds a `ClassDefinition` when the enum is missing,
  and `mirror_source` is a no-op; an explicit `permissible_value_derivations: null` crashes it and `transform_enum`.
- `target_definition.attributes`/`slot_usage` is never applied to a copied class.
- `exclude` without `copy_all` raises `KeyError`; `_rewire_parent` raises `AttributeError` for a non-source parent.
- `derive-schema` ignores `source_schema_patches`.

## invert (`TransformationSpecificationInverter`)

Details in [`invert-parity.md`](invert-parity.md).

- The `if inverted_ed.expr:` guard tests the freshly built inverse instead of `ed.expr`, so it never fires and the
  strict "Cannot invert slot derivation" branch (`elif self.strict`) is dead.
- An unresolvable source slot raises `AttributeError: 'NoneType' object has no attribute 'range'` instead of
  `NonInvertibleSpecificationError`.
- Unit inversion uses only `ucum_code` then `symbol`, ignoring `iec61360code`, `abbreviation` and `descriptive_name`.
- `re.match(r"^\w+$", expr)` accepts a trailing newline (should be `fullmatch`).
- Two slots mapped to the same target silently overwrite each other; `value_mappings`, nested derivations and `hide`
  are dropped without warning.
- `_pre_flight_validate` can raise on a broken source schema although it is documented as informational.

## Not linkml-map (third-party)

- PyYAML cannot round-trip U+0085, and misreads a double-quoted scalar folded across lines with `\` at a line end.
- `text-unidecode`'s Artistic/GPL licence prevents vendoring its tables into an Apache-2.0 port of `slugify`.
- **`hbreader` fetches remote schema imports without verifying TLS certificates** (security-relevant):
  `hbopen` calls `urlopen(req, context=ssl._create_unverified_context())`, so `SchemaView` accepts an
  `https:` import from any certificate, and a network attacker can substitute the schema. The Rust port verifies
  certificates instead (a deliberate divergence, `crates/linkml-map-core/src/schema/urllib/client.rs`).
- `hbopen` passes a URL through `quote(url, '/:')`, so a remote import with a query (`?x=1`), a fragment or a
  percent-escape (`%20` becomes `%2520`) requests a different path from the one written, and a `data:` URL can never
  be opened (its `,` becomes `%2C`: `ValueError: not enough values to unpack`). Reproduced in the port.
- `SchemaView.type_ancestors` raises `ValueError: No such type: "X"` when a `typeof` chain names a type the imports
  closure lacks (a schema without `linkml:types` declaring `typeof: string`), which `linkml-map`'s `coercible_datatype`,
  numeric-column detection and the validator's `_slot_is_string_typed` (run by `map-data`'s pre-flight and by
  `validate-spec`) let escape. Reproduced in the port (`linkml_map_core::schema::checked_type_ancestors`; corpus case
  `17c2c9da1d2f`).
