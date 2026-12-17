category: rust-extension: `.jsonl` input is streamed line by line through the stream writers (deliberate; see README "Input"); upstream reads it as one YAML/JSON document

Status: deliberate divergence, kept. Upstream's `map-data` sends every input that is not `.tsv`/`.csv` or a
directory to `_map_data_single` (`yaml.safe_load`, then `json.loads`), so it rejects a `.jsonl` file of two or
more lines and writes a one-line file with `dump_output`. Rust streams `.jsonl`/`.ndjson` input one record per
line (the JSONL fast paths and the benchmark rely on it); see `notes.md` and `observed_rust/`.
