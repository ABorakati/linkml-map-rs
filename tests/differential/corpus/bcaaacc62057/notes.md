# Differential case bcaaacc62057

- `yaml`: both_error
- `json`: both_error
- `jsonl`: both_error
- `tsv`: both_error
- `csv`: both_error

Upstream reads a `.jsonl` file as one YAML/JSON document and rejects two lines (JSONDecodeError: Extra data). Rust now does the same by default; streaming one record per line is the opt-in `--rust-extensions` (covered by `single_object_upstream_parity::jsonl_input_streams_line_by_line_with_the_extensions`). Formerly a `rust-extension` divergence; recategorised as a match.
