#!/usr/bin/env python3
"""Guard the Verus suite against two ways a green proof run can mislead.

1. Trusted escape hatches. `admit()`, `assume(...)`, `external_body`,
   `#[verifier::external]` and `assume_specification` make Verus accept a
   claim without proof. None may appear in the verified sources.

2. Claims about code production never runs. Every verified item that the
   production table in `verification/README.md` (between the
   `production-claims` markers) cites in backticks must be referenced from
   `linkml-map-core` or `linkml-map-pipeline` source, test modules and comments
   excluded, or from the executable code of another verified module that
   production uses (as `ordered_run.rs` uses `reorder_buffer.rs`). A proof
   about an unused kernel says nothing about the engine; list such kernels
   under "Verified but not on the production path" instead.

Run from the repository root: `python3 verification/check_claims.py`.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
VERIFIED_SRC = ROOT / "crates/linkml-map-verified/src"
PROOF_GLOBS = [VERIFIED_SRC.glob("*.rs"), (ROOT / "verification/verus").glob("*.rs")]
PRODUCTION_DIRS = [
    ROOT / "crates/linkml-map-core/src",
    ROOT / "crates/linkml-map-pipeline/src",
]
README = ROOT / "verification/README.md"
REFERENCE = ROOT / "reference/upstream-python"
OFF_PATH = "Verified but not on the production path"
START, END = "<!-- production-claims:start -->", "<!-- production-claims:end -->"

COMMENT_RE = re.compile(r"//[^\n]*|/\*.*?\*/", re.DOTALL)
FORBIDDEN_RE = re.compile(
    r"\badmit\s*\("
    r"|\bassume\s*\("
    r"|\bexternal_body\b"
    r"|verifier\s*::\s*external\b"
    r"|verifier\s*\(\s*external\b"
    r"|\bassume_specification\b"
)
# Executable items only: `pub open spec fn` / `pub proof fn` do not match.
PUB_ITEM_RE = re.compile(r"^\s*pub (?:const )?(?:fn|struct|enum|const) (\w+)", re.MULTILINE)
TEST_ATTR_RE = re.compile(r"^\s*#\[cfg\((?:all\()?test\b")
BACKTICK_RE = re.compile(r"`([A-Za-z_][A-Za-z0-9_]*)`")
# Names shaped like Rust items (CamelCase, or snake_case with an inner
# underscore). Excludes example values such as `x_` and Python-private names
# such as `_copy_dict`, which the README quotes without claiming them.
RUST_NAME_RE = re.compile(r"[A-Z][a-z0-9]+[A-Z][A-Za-z0-9]*|[a-z][a-z0-9]*(?:_[a-z0-9]+)+")


def strip_comments(text: str) -> str:
    return COMMENT_RE.sub("", text)


def without_tests(text: str) -> str:
    """Drop each item gated by `#[cfg(test)]` / `#[cfg(all(test, ...))]`.

    The gated item is either a `mod name;` line or a braced block, removed up to
    its matching close brace (comments are stripped first, so only braces in
    string literals could mislead this).
    """
    lines = text.splitlines()
    kept: list[str] = []
    i = 0
    while i < len(lines):
        if not TEST_ATTR_RE.match(lines[i]):
            kept.append(lines[i])
            i += 1
            continue
        i += 1
        while i < len(lines) and lines[i].lstrip().startswith("#["):
            i += 1  # further attributes on the same item
        depth, opened = 0, False
        while i < len(lines):
            line = lines[i]
            i += 1
            depth += line.count("{") - line.count("}")
            opened = opened or "{" in line
            if (opened and depth <= 0) or (not opened and line.rstrip().endswith(";")):
                break
    return "\n".join(kept)


GHOST_BLOCK_RE = re.compile(
    r"(?:crate::)?(?:verus_only|proof|proof_decl|proof_with)!\s*[{(]"
    r"|#\[cfg_attr\(\s*verus_keep_ghost\b"
)


def exec_only(text: str) -> str:
    """Drop ghost code: `verus_only!` / `proof!` blocks and Verus attributes.

    Expects comments already stripped. What is left is the code Cargo
    compiles, so a name in it is one the module really uses at run time.
    """
    out, i = [], 0
    for match in GHOST_BLOCK_RE.finditer(text):
        if match.start() < i:
            continue  # inside a block already dropped
        out.append(text[i:match.start()])
        open_idx = match.end() - 1
        if text[open_idx] not in "{(":  # `#[cfg_attr(...` ends with `(`
            open_idx = text.index("(", match.start())
        depth, j = 0, open_idx
        while j < len(text):
            depth += {"{": 1, "(": 1, "[": 1, "}": -1, ")": -1, "]": -1}.get(text[j], 0)
            j += 1
            if depth == 0:
                break
        if text.startswith("]", j):
            j += 1  # close the attribute
        i = j
    out.append(text[i:])
    return "".join(out)


def check_forbidden() -> list[str]:
    errors = []
    files = [path for paths in PROOF_GLOBS for path in sorted(paths)]
    if not files:
        return ["no verified sources found"]
    for path in files:
        for match in FORBIDDEN_RE.finditer(strip_comments(path.read_text(encoding="utf-8"))):
            errors.append(f"forbidden `{match.group(0)}` in {path.relative_to(ROOT)}")
    print(f"Checked {len(files)} proof file(s) for trusted escape hatches.")
    return errors


def check_claims() -> list[str]:
    items: dict[str, set[str]] = {}  # item name -> modules defining it
    for path in VERIFIED_SRC.glob("*.rs"):
        for name in PUB_ITEM_RE.findall(without_tests(path.read_text(encoding="utf-8"))):
            items.setdefault(name, set()).add(path.stem)

    production = "\n".join(
        without_tests(strip_comments(path.read_text(encoding="utf-8")))
        for root in PRODUCTION_DIRS
        for path in sorted(root.rglob("*.rs"))
    )

    # Verified modules production reaches, directly or through one another
    # (`module::` in production or in a reached module's executable code),
    # with that executable code.
    exec_code = {
        path.stem: exec_only(without_tests(strip_comments(path.read_text(encoding="utf-8"))))
        for path in sorted(VERIFIED_SRC.glob("*.rs"))
        if path.stem != "lib"
    }
    reached: dict[str, str] = {}
    frontier = production
    while True:
        new = {
            stem: code
            for stem, code in exec_code.items()
            if stem not in reached and re.search(rf"\b{stem}::", frontier)
        }
        if not new:
            break
        reached.update(new)
        frontier = "\n".join(new.values())

    readme = README.read_text(encoding="utf-8")
    if readme.count(START) != 1 or readme.count(END) != 1:
        return [f"{README.relative_to(ROOT)}: expected one {START} ... {END} section"]
    section = readme.split(START, 1)[1].split(END, 1)[0]
    # Claims are the "Proved" column; the last column says what is not proved.
    proved = "\n".join(
        cells[2]
        for row in section.splitlines()
        if len(cells := row.split(" | ")) >= 4 and not set(cells[2]) <= set("- ")
    )

    def mentions(text: str, name: str) -> bool:
        return re.search(rf"\b{re.escape(name)}\b", text) is not None

    def used(name: str) -> bool:
        """Production, or a reached module other than one defining `name`, uses it."""
        return mentions(production, name) or any(
            mentions(code, name)
            for stem, code in reached.items()
            if stem not in items.get(name, set())
        )

    verified = "\n".join(
        without_tests(strip_comments(path.read_text(encoding="utf-8")))
        for path in sorted(VERIFIED_SRC.glob("*.rs"))
    )
    reference = "\n".join(
        path.read_text(encoding="utf-8") for path in sorted(REFERENCE.rglob("*.py"))
    )

    cited = sorted({name for name in BACKTICK_RE.findall(proved) if name in items})
    errors = [
        f"README claims verified `{name}`, but no production code references it"
        for name in cited
        if not used(name)
    ]

    # A stale claim names something that no longer exists anywhere: catch it
    # rather than skip it.
    errors += [
        f"README claims `{name}`, which appears in no verified, production or upstream source"
        for name in sorted(set(BACKTICK_RE.findall(proved)))
        if RUST_NAME_RE.fullmatch(name)
        and not any(mentions(text, name) for text in (verified, production, reference))
    ]

    # The converse: a public verified item that production never uses and no
    # other verified item builds on must be declared as off the production path.
    off_path = readme.split(OFF_PATH, 1)[1].split("\n#", 1)[0] if OFF_PATH in readme else ""
    errors += [
        f"`{name}` is verified but unused by production; list it under {OFF_PATH!r}"
        for name in sorted(items)
        if not used(name)
        and len(re.findall(rf"\b{re.escape(name)}\b", verified)) <= 1
        and not mentions(off_path, name)
    ]
    print(f"Checked {len(cited)} verified item(s) cited as production claims.")
    return errors


def main() -> int:
    errors = check_forbidden() + check_claims()
    for error in errors:
        print(f"ERROR: {error}", file=sys.stderr)
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
