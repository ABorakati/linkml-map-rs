"""Record end-to-end corpus cases for DuckDB's CSV sniffer on the join paths.

Upstream reads every CSV/TSV table of a block with ``joins:`` through DuckDB's ``read_csv_auto`` (the primary and
joined tables in ``transformer/join_engine.py``, a joined table in ``utils/lookup_index.py`` when the block falls
back to per-row lookups), and DuckDB sniffs the quote, escape, comment and header of each file.  Each case here is an
``Order`` primary joined to a ``Person`` table; upstream's output is recorded with ``harness.save_corpus_case`` and
the Rust replay (``cargo test -p linkml-map-cli --test differential_corpus``) then guards
``crates/linkml-map-pipeline/src/duckdb_csv.rs``.  Run with the upstream venv::

    /home/user/upstream/upvenv/bin/python tests/differential/record_join_csv_sniff_cases.py [--corpus DIR]

A recorded error quotes the file's path; the case root in it is rewritten to ``/tmp/dfz-case/``, as the fuzzer does.
"""

from __future__ import annotations

import argparse
import sys
from pathlib import Path

import yaml

sys.path.insert(0, str(Path(__file__).resolve().parent))
import harness as H

TYPES = {"linkml": "https://w3id.org/linkml/", "ex": "https://example.org/"}
SCHEMA = {
    "id": "https://example.org/src", "name": "src", "prefixes": TYPES, "default_prefix": "ex",
    "imports": ["linkml:types"],
    "classes": {
        "Person": {"attributes": {"id": {"range": "string", "identifier": True}, "name": {"range": "string"}}},
        "Order": {"attributes": {
            "id": {"range": "string", "identifier": True}, "person_ref": {"range": "Person"},
            "name": {"range": "string"},
        }},
    },
}
TARGET = {
    "id": "https://example.org/tgt", "name": "tgt", "prefixes": TYPES, "default_prefix": "ex",
    "imports": ["linkml:types"],
    "classes": {"Record": {"attributes": {
        "id": {"range": "string", "identifier": True}, "out_a": {"range": "string"}, "who": {"range": "string"},
    }}},
}
SPEC = {
    "id": "https://example.org/spec", "title": "join csv sniffing",
    "class_derivations": {"Record": {
        "populated_from": "Order",
        "joins": {"Person": {"source_key": "person_ref", "lookup_key": "id"}},
        "slot_derivations": {"id": None, "out_a": {"populated_from": "name"}, "who": {"expr": "{Person.name}"}},
    }},
}

ORDERS = "id,person_ref,name\no1,p1,first\no2,p2,second\no3,p9,third\n"

# (primary file name, primary text, joined file name, joined text); a text given as bytes is written as it is.  A YAML
# primary is not DuckDB-readable, so the block falls back to per-row lookups and the joined table is read by
# ``LookupIndex.register_table`` instead.
CASES = {
    # fuzz case 9c5e: DuckDB sniffs ' as the quote of a primary table and drops it from the cell
    "primary_single_quoted_cell": ("Order.csv", "id,person_ref,name\no1,,'q'\n", "Person.csv", "id,name\n"),
    "joined_single_quoted_cells": ("Order.csv", ORDERS, "Person.csv", "id,name\np1,'Ann, Jr'\np2,'Bob'\n"),
    "joined_comment_line": ("Order.csv", ORDERS, "Person.csv", "id,name\n# people\np1,Ann\np2,Bob # x\n"),
    "primary_comment_lines": ("Order.csv", "id,person_ref,name\n#o0,p1,gone\no1,p1,first\n# a comment\no2,p2,two\n",
                              "Person.csv", "id,name\np1,Ann\np2,Bob\n"),
    # a quoted newline in a joined cell is kept ...
    "joined_quoted_newline": ("Order.csv", ORDERS, "Person.csv", 'id,name\np1,"Ann\nSmith"\np2,Bob\n'),
    # ... but a quoted newline in a row that would otherwise be null-padded fails under null_padding=true
    "joined_quoted_newline_fails": ("Order.csv", ORDERS, "Person.csv", 'id,name\n"p1\nx",Ann\np2,Bob\n'),
    "primary_quoted_newline_fails": ("Order.csv", 'id,person_ref,name\n"o1\nx",p1,a\n', "Person.csv", "id,name\np1,Ann\n"),
    # a trailing delimiter on the first data row: the header no longer has the widest row, so it is read as data
    "joined_trailing_delimiter_hides_header": ("Order.csv", ORDERS, "Person.csv", 'id,name\np1,"Ann\nSmith",\np2,Bob\n'),
    # sniffing fails (one CRLF among LF line ends); the error quotes upstream's query
    "joined_mixed_newlines_fail_sniffing": ("Order.csv", ORDERS, "Person.csv", "id,name\r\np1,Ann\np2,Bob\n"),
    "primary_mixed_newlines_fail_sniffing": ("Order.csv", "id,person_ref,name\r\no1,p1,a\no2,p2,b\n", "Person.csv", "id,name\n"),
    "joined_invalid_utf8": ("Order.csv", ORDERS, "Person.csv", b"id,name\np1,Ann\xff\n"),
    "joined_unterminated_quote_is_text": ("Order.csv", ORDERS, "Person.csv", 'id,name\np1,"Ann\np2,Bob\n'),
    # no header detected: DuckDB names the columns column0, column1 and the join on "id" is skipped
    "joined_without_header": ("Order.csv", ORDERS, "Person.csv", "p1,Ann\np2,Bob\n"),
    "joined_tsv_escaped_quotes": ("Order.csv", ORDERS, "Person.tsv", 'id\tname\np1\t"A ""B"" C"\np2\t"x\\"y"\n'),
    # the per-row lookup path (CREATE TABLE ... AS SELECT * FROM read_csv_auto(...))
    "lookup_single_quotes_and_comment": ("Order.yaml", "- {id: o1, person_ref: p1, name: a}\n- {id: o2, person_ref: p2}\n",
                                         "Person.csv", "id,name\n#c\np1,'Ann, Jr'\np2,Bob\n"),
    "lookup_quoted_newline": ("Order.yaml", "- {id: o1, person_ref: p1, name: a}\n",
                              "Person.csv", 'id,name\np1,"Ann\nSmith"\n'),
    "lookup_mixed_newlines_fail_sniffing": ("Order.yaml", "- {id: o1, person_ref: p1, name: a}\n",
                                            "Person.csv", "id,name\r\np1,Ann\np2,Bob\n"),
    "lookup_quoted_newline_fails": ("Order.yaml", "- {id: o1, person_ref: p1, name: a}\n",
                                    "Person.csv", 'id,name\n"p1\nx",Ann\np2,Bob\n'),
}


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--corpus", default=str(Path(__file__).resolve().parent / "corpus"))
    a = ap.parse_args()
    corpus = Path(a.corpus)
    corpus.mkdir(parents=True, exist_ok=True)
    for name, (primary, primary_text, joined, joined_text) in CASES.items():
        with H.tmp_case_dir() as d:
            for f, doc in (("schema.yaml", SCHEMA), ("target.yaml", TARGET), ("spec.yaml", SPEC)):
                (d / f).write_text(yaml.safe_dump(doc, sort_keys=False))
            data = d / "data"
            data.mkdir()
            for file_name, text in ((primary, primary_text), (joined, joined_text)):
                (data / file_name).write_bytes(text if isinstance(text, bytes) else text.encode())
            case = H.Case(root=str(d), schema="schema.yaml", spec="spec.yaml", input="data", source_type=None,
                          target_schema="target.yaml", flags=["--unrestricted-eval"])
            res = H.compare_case(case, "inproc")
            dest = H.save_corpus_case(case, res, corpus, note=f"recorded by record_join_csv_sniff_cases.py: {name}",
                                      seed="record_join_csv_sniff_cases.py")
            for err in dest.glob("*/*.error"):
                err.write_text(err.read_text().replace(f"{d}/", "/tmp/dfz-case/"))
            kinds = ",".join(sorted({r.kind for r in res}))
            print(f"{name:40} {dest.name} {kinds}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
