# Differential case 94bddf405f56

- found by: lazy: derived-spec timing / class-less target slot
- `yaml`: both_error (message match: same)
- `json`: both_error (message match: same)
- `jsonl`: both_error (message match: same)
- `tsv`: both_error (message match: same)
- `csv`: both_error (message match: same)

`-O out.xyz` ("Cannot infer output format") is checked before the writer reads `derived_specification`.
