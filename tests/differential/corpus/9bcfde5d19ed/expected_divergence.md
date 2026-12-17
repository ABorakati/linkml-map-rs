category: unrepresentable-python-object: a bare reference slot (`{boss}`) evaluates to a ProxyObject, which upstream dumps as a Python object

Over single-object input upstream binds every slot through its object index, so `x: {expr: '{boss}'}` yields the
`linkml_runtime.index.object_index.ProxyObject` for the referenced `Person` (Rust models it as `Value::Proxy`; see
`crates/linkml-map-core/src/value/proxy.rs`). With no target range to coerce it, the proxy reaches the output:

- YAML: a `!!python/object:linkml_runtime.index.object_index.ProxyObject` dump of about 5,500 lines that holds the whole
  `ObjectIndex` and `SchemaView`, including a fresh `uuid`, a `_hash`, `<... object at 0x...>` addresses and absolute
  file paths. It differs from run to run (and machine to machine), so it cannot be matched; `expected/yaml.out` is one
  such run.
- CSV / TSV (not in this case): the proxy's `repr`, `<linkml_runtime.index.object_index.ProxyObject object at 0x...>`,
  with a different address each run.
- JSON / JSONL: simplejson probes `_asdict`, which `ProxyObject.__getattr__` refuses:
  `ValueError: No such slot _asdict as an attribute of Person ancestors or as a slot definition in the schema`.

Rust refuses a proxy left in a target object in every format, with
`eval error: unrepresentable value: a Python ProxyObject` (`ExprError::unrepresentable`, as for case `4e8eaa56153c`).
JSON therefore matches (both fail); YAML is the only divergence. Coercing the proxy matches upstream: a `string` range
gives `str(proxy)` (`ProxyFor: {...}`), `integer` the `int()` `TypeError`, `boolean` `true`.
