"""Generate mostly *invalid* YAML documents to compare PyYAML's error messages.

    python3 gen_errors.py OUT_DIR [COUNT] [SEED]

Each document is a small valid one (block and flow collections, quoted, block and plain
scalars, anchors, aliases, tags, directives, comments) with one to three random edits
drawn from YAML's indicator characters, so the scanner, parser, composer and
constructor each get to raise. Long lines exercise the `...` cut of `Mark.get_snippet`
(run `yaml_diff.py` with `YAML_CANON_STR=1`), and a few large files put an unprintable
character past the reader's first 8192-character read.
"""

import os
import random
import sys

ATOMS = ["a", "b1", "key", "x y", "'q'", '"d\\n"', "1", "-2", "0x1F", "~", "yes", "2024-01-01",
         "&anc v", "*anc", "!!str s", "!!int 7", "!t x", "!!map {}", "<<", "= ", "long" * 12]
EDITS = list(":-?[]{},#&*!|>'\"%@`\t\n ") + ["---", "...", "\\x", "\\u12", "%YAML 1.1\n", "%TAG ! !e!\n",
                                               "!<x>", "\x01", "\u2028", "\ufeff", "  ", "- ", ": ", "? "]


def scalar(r):
    return r.choice(ATOMS)


def node(r, depth, indent):
    k = r.random()
    if depth > 2 or k < 0.35:
        return scalar(r)
    pad = " " * indent
    if k < 0.5:
        return "[" + ", ".join(node(r, depth + 1, 0) for _ in range(r.randint(0, 3))) + "]"
    if k < 0.6:
        return "{" + ", ".join(f"{scalar(r)}: {node(r, depth + 1, 0)}" for _ in range(r.randint(0, 3))) + "}"
    if k < 0.7:
        return "|\n" + "".join(f"{pad}  {scalar(r)}\n" for _ in range(r.randint(1, 2))).rstrip("\n")
    if k < 0.85:
        return "\n" + "\n".join(f"{pad}  - {node(r, depth + 1, indent + 4)}" for _ in range(r.randint(1, 3)))
    return "\n" + "\n".join(f"{pad}  k{i}: {node(r, depth + 1, indent + 2)}" for i in range(r.randint(1, 3)))


def document(r):
    lines = [f"k{i}: {node(r, 0, 0)}" for i in range(r.randint(1, 4))]
    text = "\n".join(lines) + "\n"
    if r.random() < 0.1:
        text = "- " + text.replace("\n", "\n  ").rstrip() + "\n"
    if r.random() < 0.1:
        text = "---\n" + text + r.choice(["", "...\n", "---\n", "--- x\n"])
    for _ in range(r.randint(1, 3)):
        if not text:
            break
        at = r.randrange(len(text) + 1)
        op = r.random()
        if op < 0.5:
            text = text[:at] + r.choice(EDITS) + text[at:]
        elif op < 0.8:
            text = text[:at] + text[at + r.randint(1, 3):]
        else:
            text = text[:at] + r.choice(EDITS) + text[at + 1:]
    return text


def main(out, count=3000, seed=1):
    r = random.Random(seed)
    os.makedirs(out, exist_ok=True)
    for i in range(count):
        with open(os.path.join(out, f"e{i:05d}.yaml"), "w", newline="") as f:
            f.write(document(r))
    filler = "".join(f"k{i}: {'v' * 40}\n" for i in range(300))
    for i, (bad_at, err) in enumerate([(9000, ""), (9000, "x: [\n"), (100, "x: [\n"), (4100, "")]):
        text = filler[:bad_at] + "\x02" + filler[bad_at:]
        with open(os.path.join(out, f"big{i}.yaml"), "w", newline="") as f:
            f.write((err + text) if bad_at > 4096 and err else text + err)


if __name__ == "__main__":
    main(sys.argv[1], *(int(a) for a in sys.argv[2:]))
