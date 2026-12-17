# Differential case 05f501fa25fe

- found by: lazy: derived-spec timing / class-less target slot
- `yaml`: both_error (message match: same)
- `json`: both_error (message match: same)
- `jsonl`: both_error (message match: same)
- `tsv`: both_error (message match: same)
- `csv`: both_error (message match: same)

The identifier check comes before join synthesis, so it wins over the unhostable-join error.
