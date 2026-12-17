# Differential case b1a981400d25

- found by: --chunk-size <= 0 parity
- `yaml`: both_error (message match: same)
- `json`: both_error (message match: same)
- `jsonl`: both_error (message match: same)
- `tsv`: both_error (message match: same)
- `csv`: both_error (message match: same)

A negative `--chunk-size` fails in `islice` before the failing derived specification is read.
