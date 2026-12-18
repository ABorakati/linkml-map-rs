# Differential case 9c5e6b4b4931

- found by: fuzz.py --seed 7312 profile=joins
- `yaml`: match
- `json`: match
- `jsonl`: match
- `tsv`: match
- `csv`: match

fuzz case 9c5e (fuzz.py --seed 7312, profile joins): DuckDB sniffs ' as the quote of the join block's primary table
