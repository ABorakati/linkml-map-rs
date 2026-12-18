"""Compare linkml-runtime's schema YAML errors with `cyaml_check` (see README.md).

    python cyaml_diff.py CORPUS_DIR path/to/cyaml_check
"""

import io
import json
import os
import subprocess
import sys

import yaml
from linkml_runtime.utils.yamlutils import DupCheckYamlLoader


def py(path):
    with open(path) as f:
        data = io.StringIO(f.read())
    data.name = os.path.basename(path)
    try:
        yaml.load(data, DupCheckYamlLoader)
    except Exception as e:  # noqa: BLE001 - every exception is compared
        return f"{type(e).__name__}: {e}"
    return None


def main(corpus_dir, binary):
    paths = [os.path.join(corpus_dir, f) for f in sorted(os.listdir(corpus_dir))]
    rs = []
    for i in range(0, len(paths), 500):
        out = subprocess.run([binary, *paths[i:i + 500]], capture_output=True, text=True, check=True).stdout
        rs += [json.loads(line) for line in out.splitlines()]
    bad = errors = 0
    for p, r in zip(paths, rs):
        e = py(p)
        errors += e is not None
        if e != r:
            bad += 1
            print("MISMATCH", p)
            print("  py:", json.dumps(e)[:300])
            print("  rs:", json.dumps(r)[:300])
    print(len(paths), "cases;", errors, "errors;", bad, "mismatches")


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
