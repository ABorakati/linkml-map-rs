# Differential case bcaaacc62057

- `yaml`: upstream_error
- `json`: upstream_error
- `jsonl`: upstream_error
- `tsv`: upstream_error
- `csv`: upstream_error

Rust extension: `.jsonl` input is streamed one record per line. Upstream reads the file as one YAML/JSON document and rejects two lines (JSONDecodeError: Extra data).
