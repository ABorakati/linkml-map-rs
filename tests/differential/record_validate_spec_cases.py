"""Record ``validate-spec`` cases under ``tests/differential/corpus-validate-spec/`` from upstream.

Usage (under the pinned upstream venv)::

    python tests/differential/record_validate_spec_cases.py SPEC.yaml [SPEC.yaml ...] [--note TEXT]
    python tests/differential/record_validate_spec_cases.py --rerecord

Each spec is copied into a scratch directory as ``spec.yaml`` and checked with upstream's
``validate-spec``; its stdout, stderr, exit code and escaping exception are saved beside it (see
:func:`harness.save_validate_spec_case`).  ``--rerecord`` runs upstream again on every saved case.
``cargo test -p linkml-map-cli --test differential_corpus`` replays them against the Rust CLI.

Record only specs whose schemas, if any, are local to the case: a case runs from its own
directory, so a relative ``source_schema`` does not resolve, and a URL needs the network.
"""

import argparse
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import harness as H


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("specs", nargs="*", type=Path)
    ap.add_argument("--note", default="")
    ap.add_argument("--rerecord", action="store_true", help="run upstream again on every saved case")
    ap.add_argument("--corpus", type=Path, default=H.VALIDATE_SPEC_CORPUS)
    a = ap.parse_args()
    H.require_upvenv()
    if a.rerecord:
        for d in sorted(p for p in a.corpus.iterdir() if (p / "case.json").is_file()):
            H.save_validate_spec_case((d / "spec.yaml").read_bytes(), a.corpus, allow_overwrite=True)
            print(d.name)
    for spec in a.specs:
        print(H.save_validate_spec_case(spec.read_bytes(), a.corpus, note=a.note).name)


if __name__ == "__main__":
    main()
