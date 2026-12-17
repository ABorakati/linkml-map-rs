# Differential case 11dc10c141cf

- found by: lazy: derived-spec timing / class-less target slot
- `yaml`: match
- `json`: match
- `jsonl`: match
- `tsv`: match
- `csv`: match

`all_slots()` puts attributes after top-level slots, so `Row.inner x` wins over the slot `inner-x` (list).
