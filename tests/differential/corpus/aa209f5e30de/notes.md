# Differential case aa209f5e30de

- found by: port/joinalias
- `yaml`: both_error (message match: same)
- `json`: both_error (message match: same)
- `jsonl`: both_error (message match: same)
- `tsv`: both_error (message match: same)
- `csv`: both_error (message match: same)

port/joinalias: which table a join reads (scenario `self_single_perrow_valueerror`). Upstream looks the table up under the join name, never `class_named`.
