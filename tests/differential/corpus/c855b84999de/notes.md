# Differential case c855b84999de

- found by: lazy: derived-spec timing / class-less target slot
- `yaml`: both_error (message match: overlap)
- `json`: both_error (message match: overlap)
- `jsonl`: both_error (message match: overlap)
- `tsv`: both_error (message match: overlap)
- `csv`: both_error (message match: overlap)

Join synthesis fails when the first chunk is pulled, before "No input data for any class derivation".
