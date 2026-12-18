# Differential case 6cf1533aa3a5

- found by: syntax: CPython 3.12 parser port
- `yaml`: both_error (message match: same)
- `json`: both_error (message match: same)
- `jsonl`: both_error (message match: same)
- `tsv`: both_error (message match: same)
- `csv`: both_error (message match: same)

nested debug field in a format spec: ast.parse raises ValueError (field 'value' is required for Constant)
