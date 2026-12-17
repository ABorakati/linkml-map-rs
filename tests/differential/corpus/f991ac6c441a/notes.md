# Differential case f991ac6c441a

- found by: lazy: derived-spec timing / class-less target slot
- `yaml`: both_error (message match: same)
- `json`: both_error (message match: same)
- `jsonl`: both_error (message match: same)
- `tsv`: both_error (message match: same)
- `csv`: both_error (message match: same)

The identifier check (`_require_identifiers`) comes before `derived_specification` is read, so it wins over the induce error.
