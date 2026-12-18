# Differential case 6a69b72ce23c

- found by: syntax: CPython 3.12 parser port
- `yaml`: both_error (message match: same)
- `json`: both_error (message match: same)
- `jsonl`: both_error (message match: same)
- `tsv`: both_error (message match: same)
- `csv`: both_error (message match: same)

bad \N escape in a format spec: ast.parse raises UnicodeDecodeError unconverted
