# Differential case 0ef8c2cb7cbb

- found by: lazy: derived-spec timing / class-less target slot
- `yaml`: both_error (message match: overlap)
- `json`: both_error (message match: overlap)
- `jsonl`: both_error (message match: overlap)
- `tsv`: both_error (message match: overlap)
- `csv`: both_error (message match: overlap)

An enum source type reads `derived_specification` before the value is mapped, so even `[]` fails.
