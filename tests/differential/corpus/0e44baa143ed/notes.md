# Differential case 0e44baa143ed

- found by: port/joinalias
- `yaml`: both_error (message match: same)
- `json`: both_error (message match: same)
- `jsonl`: both_error (message match: same)
- `tsv`: both_error (message match: same)
- `csv`: both_error (message match: same)

port/joinalias: which table a join reads (scenario `pf_row_alias_yaml`). Upstream looks the table up under the join name, never `class_named`.
