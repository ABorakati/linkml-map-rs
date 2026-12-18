category: rust-gap (an expression's value is a bound builtin method)

`target = src.order_ref.count` leaves the bound method `list.count` as the slot's value. Upstream keeps it in the
target object: JSON/JSONL refuse it (`TypeError: Object of type builtin_function_or_method is not JSON
serializable`), YAML dumps `!!python/name:None.count ''` and CSV/TSV write its `repr`, which holds a memory address.

Not matched: a `Value` has no variant for a callable, so the engine raises `unrepresentable value: a Python
function` when the expression yields one (`expr/pymethods.rs`, `Lookup::Method`). JSON, JSONL and YAML could be
matched only by carrying the method (its `__module__` and `__name__`) through the engine and every writer as a
new `Value` variant; CSV/TSV can never match (the address differs from run to run).

See notes.md (what differs per format) and observed_rust/ (Rust's output when found).
Delete this file once the Rust output matches expected/.
