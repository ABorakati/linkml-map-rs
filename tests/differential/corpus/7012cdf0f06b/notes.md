# Differential case 7012cdf0f06b

- `yaml`: both_error (message match: same)
- `json`: both_error (message match: same)
- `jsonl`: both_error (message match: same)
- `tsv`: both_error (message match: same)
- `csv`: both_error (message match: same)

Single-object input: `yaml.safe_load` raises ComposerError on a second document, then `json.loads` raises JSONDecodeError.
