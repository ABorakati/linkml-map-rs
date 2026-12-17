# Differential case bd48e7ff1d15

- found by: lazy: derived-spec timing / class-less target slot
- `yaml`: match
- `json`: match
- `jsonl`: match
- `tsv`: match
- `csv`: match

`induced_slot("inner", None)`: two classes declare `inner`, so `get_slot` gives a stub that is not multivalued.
