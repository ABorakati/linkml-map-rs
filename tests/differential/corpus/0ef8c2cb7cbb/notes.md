# Differential case 0ef8c2cb7cbb

- found by: lazy: derived-spec timing / class-less target slot
- `yaml`: both_error (message match: same)
- `json`: both_error (message match: same)
- `jsonl`: both_error (message match: same)
- `tsv`: both_error (message match: same)
- `csv`: both_error (message match: same)

An enum source type reads `derived_specification` before the value is mapped, so even `[]` fails.
