# Differential case fe4e392f9c57

- found by: fuzz.py --seed 202 profile=nested
- `yaml`: output_diff
- `json`: output_diff
- `jsonl`: output_diff
- `tsv`: output_diff
- `csv`: output_diff

signature: `yaml:output_diff:::a#~a#|json:output_diff:::lines more|jsonl:output_diff:::"a#", "a": {~"a#", "a": [|tsv:output_diff:::a	a__a_a	a_a~a	a	a_a|csv:output_diff:::a,a__a_a,a_a~a,a,a_a`

Fixed: a top-level block's nested `class_derivations` take their cardinality from the class-less `induced_slot(name, None)` (object_transformer.py L1164).
