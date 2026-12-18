# YAML loader differential fuzz

Compares `linkml_map_io::yaml_load` with PyYAML's pure-Python `yaml.safe_load_all`:
the values of ~5,300 generated documents (scalar spellings in every context, structure
edge cases, merge keys, anchors, JSON documents), and the text of every error PyYAML
raises (`gen_errors.py`: small documents with random edits, so each of the reader,
scanner, parser, composer and constructor gets to fail).

```bash
python3 gen_corpus.py /tmp/yaml_corpus
python3 gen_errors.py /tmp/yaml_errors 3000 1
cargo build -p linkml-map-io --example yaml_canon
PY=/path/to/upstream/venv/bin/python
$PY yaml_diff.py /tmp/yaml_corpus target/debug/examples/yaml_canon
YAML_CANON_MESSAGES=1 $PY yaml_diff.py /tmp/yaml_errors target/debug/examples/yaml_canon
YAML_CANON_MESSAGES=1 YAML_CANON_STR=1 $PY yaml_diff.py /tmp/yaml_errors target/debug/examples/yaml_canon
```

`YAML_CANON_MESSAGES=1` compares `Type: str(exc)` rather than the error kind; the file is
read as an open file (marks name its path), or with `YAML_CANON_STR=1` as a `str`
(`<unicode string>`, marks with snippets).

Known remaining mismatches (all representational): a recursive alias (`a: &x [*x]`),
which PyYAML builds as a self-referencing list; `!!binary` and `!!set` values, which a
`Value` cannot hold (a `ConstructorError` here); and a surrogate-pair escape
(`"\ud83d\ude00"`), which PyYAML keeps as two lone surrogates.

`cyaml_diff.py` does the same for schema files, which linkml-runtime loads with
`yaml.CSafeLoader` (libyaml) and its `DupCheckYamlLoader` constructors:

```bash
cargo build -p linkml-map-schemaview --example cyaml_check
$PY cyaml_diff.py /tmp/yaml_errors target/debug/examples/cyaml_check
```
