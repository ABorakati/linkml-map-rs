# Differential case 32a678dbd98c

- found by: --chunk-size <= 0 parity
- `yaml`: match
- `json`: match
- `jsonl`: match
- `tsv`: match
- `csv`: match

`--chunk-size 0`: `chunked(it, 0)` yields no chunk, so no row is read and each output gets only its empty framing.
