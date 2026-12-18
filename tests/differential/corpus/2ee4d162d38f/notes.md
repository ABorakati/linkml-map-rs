# Differential case 2ee4d162d38f

- `yaml`: both_error (message match: same)
- `json`: both_error (message match: same)
- `jsonl`: both_error (message match: same)
- `tsv`: both_error (message match: same)
- `csv`: both_error (message match: same)

A TSV of a class the source schema lacks: `_numeric_slots_for` raises `ValueError: No such class` when the file is opened, before any derivation runs.
