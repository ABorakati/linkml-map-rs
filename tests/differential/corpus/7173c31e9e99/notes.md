# Differential case 7173c31e9e99

- `yaml`: match
- `json`: match
- `jsonl`: match
- `tsv`: match
- `csv`: match

Upstream reads the one line as a single object and writes it with `dump_output`. Rust now does the same by default; going through the stream writers is the opt-in `--rust-extensions`. Formerly a `rust-extension` divergence; recategorised as a match.
