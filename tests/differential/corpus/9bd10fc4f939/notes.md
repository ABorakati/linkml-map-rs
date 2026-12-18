# Differential case 9bd10fc4f939

- `yaml`: both_error (message match: same)
- `json`: both_error (message match: same)
- `jsonl`: both_error (message match: same)
- `tsv`: both_error (message match: same)
- `csv`: both_error (message match: same)

PyYAML's `scan_plain` ends a plain scalar at a tab, which starts no token (ScannerError), so the file is read as JSON and fails.
