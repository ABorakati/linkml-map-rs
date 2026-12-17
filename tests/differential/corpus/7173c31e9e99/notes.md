# Differential case 7173c31e9e99

- `yaml`: match
- `json`: output_diff
- `jsonl`: match
- `tsv`: match
- `csv`: match

Rust extension: `.jsonl` input goes through the stream writers (YAML key-sorted, JSON wrapped in a list, null cells empty), where upstream reads the one line as a single object and writes it with `dump_output`.
