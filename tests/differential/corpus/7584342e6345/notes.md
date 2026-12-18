# Differential case 7584342e6345

- found by: lazy: derived-spec timing / class-less target slot
- `yaml`: both_error (message match: same)
- `json`: both_error (message match: same)
- `jsonl`: both_error (message match: same)
- `tsv`: both_error (message match: same)
- `csv`: both_error (message match: same)

`--continue-on-error` catches only `TransformationError`; the induce `ValueError` stays fatal.
