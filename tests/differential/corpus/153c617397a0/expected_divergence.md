category: rust-gap (JSON transform error text from DuckDB's read_json)

The join reads `Person.json` and `Order.json` with DuckDB's `read_json`. Upstream fails with
`Could not convert string '2020-01-01' to INT128` in `record/value 1` and a two-line tail that names `sample_size`,
`union_by_name` and the other options. The type it names (INT128) is the one DuckDB's reader inferred for the column.
The Rust join emulation (`crates/linkml-map-pipeline/src/join_rows.rs::transform_error`) infers UUID for the same
column and words the error `JSON transform error in file, in record/value: Failed to cast value to UUID`, without
the file name, the record number or the tail. Matching needs DuckDB's read_json type inference for the column,
which is not modelled. Delete this file once the Rust output matches expected/.
