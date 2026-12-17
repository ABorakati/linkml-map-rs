# Differential case 7584342e6345

- found by: lazy: derived-spec timing / class-less target slot
- `yaml`: both_error (message match: overlap)
- `json`: both_error (message match: overlap)
- `jsonl`: both_error (message match: overlap)
- `tsv`: both_error (message match: overlap)
- `csv`: both_error (message match: overlap)

`--continue-on-error` catches only `TransformationError`; the induce `ValueError` stays fatal.
