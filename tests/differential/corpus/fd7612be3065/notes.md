# Differential case fd7612be3065

- `yaml`: both_error (message match: overlap)
- `json`: both_error (message match: overlap)
- `jsonl`: both_error (message match: overlap)
- `tsv`: both_error (message match: overlap)
- `csv`: both_error (message match: overlap)

Single-object input: a trailing `---` starts a second (empty) document, so upstream fails.
