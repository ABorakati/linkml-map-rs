category: rust-gap (YAML of a ProxyObject)

`x: {expr: '{boss}'}` over indexed input yields a `ProxyObject`, which upstream keeps in the target object. JSON
now matches: the engine keeps the proxy and the JSON writer raises the proxy's `ValueError: No such slot _asdict
...`, as simplejson's `_asdict` probe does upstream.

YAML is not matched: upstream dumps the proxy as a `!!python/object` holding the whole `ObjectIndex`, the input
objects and linkml-runtime's `SchemaView` (with its `SchemaDefinition`) in PyYAML's anchor order, which only a
port of those Python objects could reproduce; Rust's YAML writer refuses the proxy (`unrepresentable value: a
Python ProxyObject`, `linkml-map-io/src/writers.rs::refuse_proxy`). CSV/TSV (not in this case) write its `repr`,
an address, and are refused alike.

See notes.md (what differs per format) and observed_rust/ (Rust's output when found).
Delete this file once the Rust output matches expected/.
