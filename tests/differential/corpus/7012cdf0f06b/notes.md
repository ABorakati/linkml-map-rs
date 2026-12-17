# Differential case 7012cdf0f06b

- `yaml`: both_error (message match: overlap)
- `json`: both_error (message match: overlap)
- `jsonl`: both_error (message match: overlap)
- `tsv`: both_error (message match: overlap)
- `csv`: both_error (message match: overlap)

Single-object input: `yaml.safe_load` raises ComposerError on a second document, then `json.loads` raises JSONDecodeError.
