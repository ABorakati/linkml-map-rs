category: rust-gap (an expression's value is a bound builtin method)

`target = src.order_ref.count` leaves the bound method `list.count` as the slot's value. Upstream keeps it in the
target object and only its writers meet it:

- JSON/JSONL: `json.dumps` calls `JSONEncoder.default`, which raises
  `TypeError: Object of type builtin_function_or_method is not JSON serializable`.
- YAML: the full `yaml.Dumper` (not `SafeDumper`) has no representer for the type but `represent_name`
  matches it (`yaml/representer.py`, `Representer.add_multi_representer(types.BuiltinFunctionType, ...)`), so it
  writes `!!python/name:<__module__>.<__name__> ''`; a bound method's `__module__` is `None`, hence
  `!!python/name:None.count ''`.
- CSV/TSV: the nested list is flattened with `str()`, which holds the method's `repr`,
  `<built-in method count of list object at 0x7f...>`. The address is CPython's `id()` of the list and differs
  from run to run (expected/csv.out and expected/tsv.out already differ from each other), so no port can match
  it: this part is unmatchable by construction.

Not matched: the engine's `Value` has no variant for a callable, so the asteval bridge
(`expr/asteval/mod.rs`, `unrepresentable_kind`) raises `TransformationError: unrepresentable value: a Python
function` as soon as the expression yields one, before any writer runs. The JSON/JSONL error class and message
differ for that reason (both sides fail). Matching JSON, JSONL and YAML needs a new `Value` variant carrying
`__module__` and `__name__` from the asteval value (`Py::Builtin`, `Py::Method`) through the engine to the
writers: 15 exhaustive matches in `linkml-map-core`, the JSON writers (the `TypeError` above), the PyYAML emitter
(`pyyaml.rs`, whose `Tag` is a closed `Copy` enum and would need a dynamic `python/name:` tag), the
CSV/TSV and columnar writers and the Python binding's conversion. The error must come from the writer, not from
the transform, so that what upstream writes before it is written too.

See notes.md (what differs per format) and observed_rust/ (Rust's output when found).
Delete this file once the Rust output matches expected/.
