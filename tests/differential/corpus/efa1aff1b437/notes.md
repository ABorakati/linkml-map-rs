# Differential case efa1aff1b437

- found by: lazy: derived-spec timing / class-less target slot
- `yaml`: both_error (message match: overlap)
- `json`: both_error (message match: overlap)
- `jsonl`: both_error (message match: overlap)
- `tsv`: both_error (message match: overlap)
- `csv`: both_error (message match: overlap)

`derived_specification` is read when the first chunk is pulled, before "No input data for any class derivation".
