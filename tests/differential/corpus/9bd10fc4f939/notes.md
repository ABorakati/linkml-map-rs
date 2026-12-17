# Differential case 9bd10fc4f939

- `yaml`: both_error (message match: overlap)
- `json`: both_error (message match: overlap)
- `jsonl`: both_error (message match: overlap)
- `tsv`: both_error (message match: overlap)
- `csv`: both_error (message match: overlap)

PyYAML's `scan_plain` ends a plain scalar at a tab, which starts no token (ScannerError), so the file is read as JSON and fails.
