category: types: a `typeof` chain that names a type the imports closure does not define

Found by the port/meta imports campaign (seed 41, the `builtin: none` knob): no schema imports `linkml:types`, and the
imported `src_common.yaml` declares `MyStr: {typeof: string}`. Upstream's `SchemaView.type_ancestors` calls
`get_type(parent, strict=True)` for every type on the chain (`utils/schemaview.py` L1189-1199, linkml-runtime 1.12.1),
so `string` raises `ValueError: No such type: "string"`; here it is reached from map-data's pre-flight validation
(`validator.py` L604-623 `_slot_is_string_typed`, for the #289 arithmetic warning, which the port does not have), and
`coercible_datatype` and the CSV numeric-slot detection would raise the same way. `SchemaProvider::type_ancestors` keeps
the undefined parent's name instead, so Rust transforms the row. Not new: before the metamodel schemas were loaded,
`string` was always a type here. Delete this file once it matches.
