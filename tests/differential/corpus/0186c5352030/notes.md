# Differential case 0186c5352030

- found by: lazy: derived-spec timing / class-less target slot
- `yaml`: match
- `json`: match
- `jsonl`: match
- `tsv`: match
- `csv`: match

`slot_name_mappings()` clash: `Agent.inner-x` is later in `all_slots()` than `Row.inner x`, so it wins (single).
