# Differential case 06b14b98a431

- found by: lazy: derived-spec timing / class-less target slot
- `yaml`: match
- `json`: match
- `jsonl`: match
- `tsv`: match
- `csv`: match

`slot_name_mappings()` clash: `Row.inner x` is declared after `Agent.inner-x`, so it wins (list).
