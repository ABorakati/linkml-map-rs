# Differential case 4e8eaa56153c

- found by: fuzz.py --seed 49142833991 profile=refs
- `yaml`: match
- `json`: both_error (message match: same)
- `jsonl`: both_error (message match: same)
- `tsv`: rust_error (upstream prints a memory address)
- `csv`: rust_error (upstream prints a memory address)

signature: `tsv:rust_error::error:|csv:rust_error::error:`
