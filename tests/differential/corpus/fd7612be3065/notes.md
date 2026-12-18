# Differential case fd7612be3065

- `yaml`: both_error (message match: same)
- `json`: both_error (message match: same)
- `jsonl`: both_error (message match: same)
- `tsv`: both_error (message match: same)
- `csv`: both_error (message match: same)

Single-object input: a trailing `---` starts a second (empty) document, so upstream fails.
