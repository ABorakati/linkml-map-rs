# Differential case 3904e596e38e

- found by: induce probe
- `yaml`: both_error (message match: differs)
- `json`: both_error (message match: differs)
- `jsonl`: both_error (message match: differs)
- `tsv`: both_error (message match: differs)
- `csv`: both_error (message match: differs)

`slot_name_mappings()` leads `order_note` to `Order`'s attribute `order note`, which `Person` lacks. (neighbour of c6cd74111a2c)
