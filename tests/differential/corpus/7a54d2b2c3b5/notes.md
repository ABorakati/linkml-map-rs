# Differential case 7a54d2b2c3b5

- `yaml`: match
- `json`: match
- `jsonl`: match
- `tsv`: match
- `csv`: match

Single-object input: `induce_missing_values` runs when `derived_specification` is first read, which `map_object` does only for a dict; the bad `populated_from` is only reported by pre-flight and the list is written unchanged.
