# Differential case 1cb645b88df2

- `yaml`: both_error (message match: same)
- `json`: both_error (message match: same)
- `jsonl`: both_error (message match: same)
- `tsv`: both_error (message match: same)
- `csv`: both_error (message match: same)

`--entity Person` names a `populated_from`, not a derivation: `_filter_spec_to_entity` matches `name` only, so it fails listing the names.
