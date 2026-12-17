# Differential case 13ea363b64b0

- found by: --chunk-size <= 0 parity
- `yaml`: match
- `json`: match
- `jsonl`: match
- `tsv`: match
- `csv`: match

`--chunk-size 0` never pulls `transform_spec`, so the failing derived specification is never read: exit 0, empty output.
