# Differential case 5cdd155d4ce7

- found by: lazy: derived-spec timing / class-less target slot
- `yaml`: both_error (message match: overlap)
- `json`: both_error (message match: overlap)
- `jsonl`: both_error (message match: overlap)
- `tsv`: both_error (message match: overlap)
- `csv`: both_error (message match: overlap)

Single-object mapping: `map_object` reads `derived_specification`, so join synthesis fails.
