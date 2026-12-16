# Differential case 4e8eaa56153c

- found by: fuzz.py --seed 49142833991 profile=refs
- `yaml`: rust_error
- `json`: both_error (message match: differs)
- `jsonl`: both_error (message match: differs)
- `tsv`: rust_error
- `csv`: rust_error

signature: `yaml:rust_error::error:|tsv:rust_error::error:|csv:rust_error::error:`
