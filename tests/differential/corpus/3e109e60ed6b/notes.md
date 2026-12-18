# Differential case 3e109e60ed6b

- found by: syntax: CPython 3.12 parser port
- `yaml`: both_error (message match: same)
- `json`: both_error (message match: same)
- `jsonl`: both_error (message match: same)
- `tsv`: both_error (message match: same)
- `csv`: both_error (message match: same)

parser stack overflow at CPython's MAXSTACK: MemoryError without a location
