# Differential case f20dc39400be

- found by: hand-written (polish)
- `yaml`: both_error (message match: same)
- `json`: both_error (message match: same)
- `jsonl`: both_error (message match: same)
- `tsv`: both_error (message match: same)
- `csv`: both_error (message match: same)

A TSV that cannot be decoded part-way: the rows read before the failing 8192-byte chunk are mapped, then `UnicodeDecodeError` (position within that chunk) ends the run.
