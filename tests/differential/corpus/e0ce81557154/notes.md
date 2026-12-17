# Differential case e0ce81557154

- found by: fuzz.py seed=4242 profile=imports
- `yaml`: match
- `json`: match
- `jsonl`: match
- `tsv`: match
- `csv`: match

fuzz divergence (imports profile, seed 4242), fixed: an imported class read as missing
