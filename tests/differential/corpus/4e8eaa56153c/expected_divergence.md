category: unrepresentable-python-object: reading a list-method attribute on a multivalued reference in unrestricted eval

`order_ref` is a multivalued reference (`[]` in the input), so `target = src.order_ref.count` evaluates
to Python's bound `<built-in method count of list object at 0x...>` in upstream `asteval`.
Upstream then emits `!!python/name:None.count ''` in YAML and `<built-in method count of list object at 0x...>`
(with a non-deterministic pointer address) in CSV/TSV, while failing in JSON/JSONL with
`TypeError: Object of type builtin_function_or_method is not JSON serializable`.

Rust cannot represent a Python builtin method in `Value` and fails cleanly with
`eval error: unrepresentable value: a Python function` across all formats.
`tests/differential/gen.py` now avoids generating `target = src.<mv_ref>.<list_method>` under `knownfree`.
