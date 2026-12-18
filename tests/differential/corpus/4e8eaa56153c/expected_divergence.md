category: unmatchable (CSV/TSV print a memory address)

`target = src.order_ref.count` leaves the bound method `list.count` as the slot's value. Upstream keeps it in the
target object and only its writers meet it:

- JSON/JSONL: `json.dumps` calls `JSONEncoder.default`, which raises
  `TypeError: Object of type builtin_function_or_method is not JSON serializable`. Matched.
- YAML: the full `yaml.Dumper` (not `SafeDumper`) has no representer for the type but `represent_name`
  matches it (`yaml/representer.py`, `Representer.add_multi_representer(types.BuiltinFunctionType, ...)`), so it
  writes `!!python/name:<__module__>.<__name__> ''`; a bound method's `__module__` is `None`, hence
  `!!python/name:None.count ''`. Matched.
- CSV/TSV: the nested list is flattened with `str()`, which holds the method's `repr`,
  `<built-in method count of list object at 0x7f...>`. The address is CPython's `id()` of the list and differs
  from run to run (expected/csv.out and expected/tsv.out already differ from each other), so no port can match
  it: this part is unmatchable by construction.

Not matched, by design: where upstream would print an object's address the Rust writers refuse with
`unrepresentable value: a Python builtin_function_or_method` (`linkml_map_io::pycompat::checked_str`) rather than
print an address that cannot be CPython's.

See notes.md (what differs per format) and observed_rust/ (Rust's output when found).
