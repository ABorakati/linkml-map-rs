category: upstream-quirk (the `_AMBIGUOUS` sentinel leaks into the output)

`label: {sources: [name]}` in a nested class derivation joined to a table that also has `name`: the merged row
holds upstream's `_AMBIGUOUS` sentinel for `name`, and `_resolve_sources` has no check for it, so the sentinel
becomes the slot's value. YAML writes `!!python/object/apply:linkml_map.transformer.object_transformer._AmbiguousType
[]`, JSON/JSONL refuse it (`TypeError: Object of type _AmbiguousType is not JSON serializable`) and CSV/TSV write
`<AMBIGUOUS>`.

Deliberate divergence: Rust raises the ambiguous-column error that `populated_from` raises for the same column
(`engine/sources.rs::resolve_sources`, PARITY note; modelled in Verus as `AmbiguousSourcePolicy` in
`linkml-map-verified/src/model.rs`, proof `example_lone_ambiguous_source_fa1c0134ade9`). Matching would need a
sentinel `Value` carried through the engine and every writer; suggested upstream issue (sources: an ambiguous
column alone is written as the sentinel).

See notes.md (what differs per format) and observed_rust/ (Rust's output when found).
Delete this file once the Rust output matches expected/.
