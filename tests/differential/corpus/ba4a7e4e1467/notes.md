# Differential case ba4a7e4e1467

- `yaml`: match
- `json`: match
- `jsonl`: match
- `tsv`: both_error (message match: differs)
- `csv`: both_error (message match: differs)

Single-object input: a scalar is returned unchanged; TSV/CSV cannot flatten it.
