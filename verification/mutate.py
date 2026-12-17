#!/usr/bin/env python3
"""Mutation testing for the Tier 1 Verus proofs (`crates/linkml-map-verified`).

A green Verus run says the code meets its specification, not that the
specification is strong. This script mutates the *body* of each executable
function that carries a `verus_spec` / `verus_verify` annotation, re-runs Verus
on the mutant, and classifies the result:

  KILLED    Verus reports a verification error: the spec noticed the change.
  SURVIVED  The mutant still verifies: the spec is too weak to notice it.
  INVALID   The mutant does not compile (or fails Verus mode checks).

Mutation operators (body only; ghost code is never touched):
  relational swaps (`<` `<=` `>` `>=` `==` `!=`), `&&` / `||`, `+` / `-`
  (including `+=` / `-=`), integer constants (`n` -> `n+1`, `1` -> `0`,
  `0` -> `1`), `true` / `false`, negation removal, swapping the arms of an
  `if` / `else`, replacing an enum variant with a sibling variant, `Ok(())` /
  `Err(())`, and deleting a statement that assigns to `self` or calls a
  mutating method.

Skipped, never mutated: `verus_only!` blocks, `#[cfg(test)]` modules, attributes
(including `verus_spec` loop invariants), `proof! { .. }` and
`proof_decl! { .. }` (ghost variable) blocks and
`assert(..)` / `assume(..)` statements. `#[cfg(not(verus_keep_ghost))]` branches
are code Verus never sees, so they are listed as "unverified cargo-only
branches" instead of being mutated.

Mutants are written to a temporary copy of the crate; the worktree is never
modified. The exit status is 1 if a survivor lies in a function covered by the
production-claims table in `verification/README.md`, 2 on a setup error and 0
otherwise. A survivor reviewed as equivalent (it cannot change behaviour) is
listed with its reason in `verification/mutants-equivalent.txt`, reported
separately, and does not fail the run.

Usage (from the repository root):
    python3 verification/mutate.py [--module M] [--max-per-function N]
                                   [--jobs N] [--verus PATH] [--list]
"""

from __future__ import annotations

import argparse
import concurrent.futures as cf
import os
import random
import re
import shutil
import subprocess
import sys
import tempfile
import time
from dataclasses import dataclass, field
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CRATE = ROOT / "crates/linkml-map-verified"
SRC = CRATE / "src"
README = ROOT / "verification/README.md"
EQUIVALENT = ROOT / "verification/mutants-equivalent.txt"
START, END = "<!-- production-claims:start -->", "<!-- production-claims:end -->"
VERUS_ARGS = ["--crate-type=lib", "--triggers-mode", "silent"]
RESULT_RE = re.compile(r"verification results:: (\d+) verified, (\d+) errors")


# ---------------------------------------------------------------------------
# Lexical helpers
# ---------------------------------------------------------------------------

def mask_text(text: str) -> str:
    """Blank out comments, strings and char literals, keeping length and newlines."""
    out = list(text)
    n, i = len(text), 0

    def blank(a: int, b: int) -> None:
        for k in range(a, b):
            if out[k] != "\n":
                out[k] = " "

    while i < n:
        c = text[i]
        if text.startswith("//", i):
            j = text.find("\n", i)
            j = n if j < 0 else j
            blank(i, j)
            i = j
        elif text.startswith("/*", i):
            depth, j = 1, i + 2
            while j < n and depth:
                if text.startswith("/*", j):
                    depth, j = depth + 1, j + 2
                elif text.startswith("*/", j):
                    depth, j = depth - 1, j + 2
                else:
                    j += 1
            blank(i, j)
            i = j
        elif c == '"':
            j = i + 1
            while j < n and text[j] != '"':
                j += 2 if text[j] == "\\" else 1
            blank(i, j + 1)
            i = j + 1
        elif c == "'":
            m = re.match(r"'(\\.[^']*|[^\\'])'", text[i:i + 12])
            if m:
                blank(i, i + m.end())
                i += m.end()
            else:
                i += 1  # lifetime
        else:
            i += 1
    return "".join(out)


def match_close(masked: str, open_idx: int) -> int:
    """Index just past the bracket matching `masked[open_idx]`; -1 if unbalanced."""
    pairs = {"{": "}", "(": ")", "[": "]"}
    stack = [pairs[masked[open_idx]]]
    i = open_idx + 1
    while i < len(masked) and stack:
        ch = masked[i]
        if ch in pairs:
            stack.append(pairs[ch])
        elif ch == stack[-1]:
            stack.pop()
        i += 1
    return i if not stack else -1


def item_end(masked: str, pos: int) -> int:
    """End of the item starting at `pos`: its braced block or its `;`, whichever is first."""
    i, depth = pos, 0
    while i < len(masked):
        ch = masked[i]
        if ch in "([":
            depth += 1
        elif ch in ")]":
            depth -= 1
        elif ch == "{" and depth == 0:
            e = match_close(masked, i)
            return len(masked) if e < 0 else e
        elif ch == ";" and depth == 0:
            return i + 1
        i += 1
    return len(masked)


def stmt_end(masked: str, pos: int, limit: int) -> int:
    """End (past the `;`) of the statement starting at `pos`; -1 if none before `limit`."""
    i, depth = pos, 0
    while i < limit:
        ch = masked[i]
        if ch in "({[":
            depth += 1
        elif ch in ")}]":
            depth -= 1
            if depth < 0:
                return -1
        elif ch == ";" and depth == 0:
            return i + 1
        i += 1
    return -1


# ---------------------------------------------------------------------------
# Source analysis
# ---------------------------------------------------------------------------

@dataclass
class Func:
    module: str
    name: str
    impl_type: str | None
    line: int
    body: tuple[int, int]  # byte range of the text between the braces
    cargo_only: list[tuple[int, str]] = field(default_factory=list)  # (line, first line)

    @property
    def qual(self) -> str:
        return f"{self.impl_type}::{self.name}" if self.impl_type else self.name


@dataclass
class Mutant:
    func: Func
    kind: str
    start: int
    end: int
    repl: str
    line: int
    desc: str
    result: str = ""
    detail: str = ""


@dataclass
class Module:
    name: str
    text: str
    masked: str
    mutable: list[bool]
    funcs: list[Func]
    cargo_only_items: list[tuple[int, str]]  # (line, header) outside any function
    enums: dict[str, list[str]]
    shapes: dict[tuple[str, str], str]  # (enum, variant) -> payload shape


def line_of(text: str, idx: int) -> int:
    return text.count("\n", 0, idx) + 1


def analyse(path: Path) -> Module:
    text = path.read_text(encoding="utf-8")
    masked = mask_text(text)
    n = len(text)
    mutable = [True] * n

    def exclude(a: int, b: int) -> None:
        for k in range(a, min(b, n)):
            mutable[k] = False

    # Attributes: bracket-matched spans.
    attrs: list[tuple[int, int]] = []
    for m in re.finditer(r"#!?\[", masked):
        e = match_close(masked, m.end() - 1)
        if e > 0:
            attrs.append((m.start(), e))
            exclude(m.start(), e)
    attr_by_end = {e: s for s, e in attrs}

    # Whole-item exclusions.
    excluded_items: list[tuple[int, int]] = []
    for m in re.finditer(r"\bverus_only!\s*\{", masked):
        e = match_close(masked, m.end() - 1)
        excluded_items.append((m.start(), e))
    cargo_only: list[tuple[int, int]] = []
    for s, e in attrs:
        body = masked[s:e]
        compact = re.sub(r"\s+", "", body)
        if re.match(r"#\[cfg\((all\()?test\b", compact):
            excluded_items.append((s, item_end(masked, e)))
        elif compact == "#[cfg(not(verus_keep_ghost))]":
            end = item_end(masked, e)
            cargo_only.append((s, end))
            excluded_items.append((s, end))
    for a, b in excluded_items:
        exclude(a, b)
    # Ghost statements inside bodies.
    for m in re.finditer(r"\bproof(?:_decl)?!\s*\{", masked):
        exclude(m.start(), match_close(masked, m.end() - 1))
    for m in re.finditer(r"\b(?:assert|assume)\s*[!(]", masked):
        e = stmt_end(masked, m.start(), n)
        exclude(m.start(), e if e > 0 else m.end())

    def in_excluded(idx: int) -> bool:
        return any(a <= idx < b for a, b in excluded_items)

    # Enclosing impl blocks.
    impls: list[tuple[int, int, str, bool]] = []
    for m in re.finditer(
        r"\bimpl\b(?:\s*<[^{>]*(?:<[^>]*>[^{>]*)*>)?\s+(?:[\w:]+(?:<[^{]*?>)?\s+for\s+)?(\w+)[^{;]*\{",
        masked,
    ):
        if in_excluded(m.start()):
            continue
        end = match_close(masked, m.end() - 1)
        impls.append((m.end(), end, m.group(1), has_attr(masked, attrs, attr_by_end, m.start(), "verus_verify")))

    funcs: list[Func] = []
    module = path.stem
    for m in re.finditer(r"\bfn\s+(\w+)", masked):
        if in_excluded(m.start()):
            continue
        # Body: first `{` outside parentheses/angle contexts before any `;`.
        i, depth = m.end(), 0
        body_open = -1
        while i < n:
            ch = masked[i]
            if ch in "([":
                depth += 1
            elif ch in ")]":
                depth -= 1
            elif ch == "{" and depth == 0:
                body_open = i
                break
            elif ch == ";" and depth == 0:
                break
            i += 1
        if body_open < 0:
            continue
        body_close = match_close(masked, body_open)
        if body_close < 0:
            continue
        enclosing = next(((a, b, t, v) for a, b, t, v in impls if a <= m.start() < b), None)
        annotated = has_attr(masked, attrs, attr_by_end, m.start(), "verus_spec") or (
            enclosing is not None and enclosing[3]
        )
        if not annotated:
            continue
        f = Func(module, m.group(1), enclosing[2] if enclosing else None,
                 line_of(text, m.start()), (body_open + 1, body_close - 1))
        for a, b in cargo_only:
            if f.body[0] <= a < f.body[1]:
                f.cargo_only.append((line_of(text, a), cargo_snippet(masked, a, b)))
        funcs.append(f)

    # Cargo-only items outside any function body.
    loose = []
    for a, b in cargo_only:
        if not any(f.body[0] <= a < f.body[1] for f in funcs):
            loose.append((line_of(text, a), cargo_snippet(masked, a, b)))

    enums: dict[str, list[str]] = {}
    shapes: dict[tuple[str, str], str] = {}
    for m in re.finditer(r"\benum\s+(\w+)[^{]*\{", masked):
        e = match_close(masked, m.end() - 1)
        inner = masked[m.end():e - 1]
        names, depth, cur = [], 0, ""
        for ch in inner + ",":
            if ch in "({[":
                depth += 1
            elif ch in ")}]":
                depth -= 1
            if ch == "," and depth == 0:
                mm = re.match(r"\s*(?:#\[[^\]]*\]\s*)*(\w+)", cur)
                if mm:
                    names.append(mm.group(1))
                    rest = cur[mm.end():].strip()
                    if rest.startswith("("):
                        shapes[(m.group(1), mm.group(1))] = f"tuple{rest.count(',') + 1}"
                    elif rest.startswith("{"):
                        shapes[(m.group(1), mm.group(1))] = "struct"
                    else:
                        shapes[(m.group(1), mm.group(1))] = "unit"
                cur = ""
            else:
                cur += ch
        enums[m.group(1)] = names
    return Module(module, text, masked, mutable, funcs, loose, enums, shapes)


def cargo_snippet(masked: str, a: int, b: int) -> str:
    snippet = " ".join(masked[a:b].split())
    snippet = re.sub(r"^#\[cfg\(not\(verus_keep_ghost\)\)\]\s*", "", snippet)
    return snippet[:70]


def has_attr(masked: str, attrs: list[tuple[int, int]], by_end: dict[int, str], pos: int, needle: str) -> bool:
    """Whether an attribute containing `needle` is attached to the item at `pos`."""
    head = masked[:pos]
    head = re.sub(r"(?:\bpub(?:\s*\([^)]*\))?\s+|\bconst\s+|\bunsafe\s+|\basync\s+)*$", "", head)
    while True:
        stripped = head.rstrip()
        if stripped and len(stripped) in by_end:
            start = by_end[len(stripped)]
            if needle in masked[start:len(stripped)]:
                return True
            head = masked[:start]
        else:
            return False


# ---------------------------------------------------------------------------
# Mutation generation
# ---------------------------------------------------------------------------

REL = [("<=", "<"), ("<", "<="), (">=", ">"), (">", ">="), ("==", "!="), ("!=", "==")]


def gen_mutants(mod: Module, f: Func) -> list[Mutant]:
    t, mk, (bs, be) = mod.masked, mod.mutable, f.body
    out: list[Mutant] = []

    def ok(a: int, b: int) -> bool:
        return bs <= a and b <= be and all(mk[a:b])

    def add(kind: str, a: int, b: int, repl: str, desc: str) -> None:
        if ok(a, b):
            out.append(Mutant(f, kind, a, b, repl, line_of(mod.text, a), desc))

    body = t[bs:be]
    # Relational operators (spaced, so generics and `->` / `=>` are not hit).
    for m in re.finditer(r"(?<=[\w\)\]]) (<=|>=|==|!=|<|>) (?=[\w\(\*&!\-])", body):
        op = m.group(1)
        new = dict(REL)[op]
        add("relop", bs + m.start(1), bs + m.end(1), new, f"`{op}` -> `{new}`")
    for m in re.finditer(r"(?<=[\w\)\]]) (&&|\|\|) (?=[\w\(\*&!\-])", body):
        op = m.group(1)
        new = "||" if op == "&&" else "&&"
        add("logic", bs + m.start(1), bs + m.end(1), new, f"`{op}` -> `{new}`")
    for m in re.finditer(r"(?<=[\w\)\]]) ([+\-])(=?) (?=[\w\(\*])", body):
        op = m.group(1) + m.group(2)
        new = ("-" if m.group(1) == "+" else "+") + m.group(2)
        add("arith", bs + m.start(1), bs + m.end(2), new, f"`{op}` -> `{new}`")
    for m in re.finditer(r"(?<![\w.])(\d+)(?![\w.])|(?<![\w.])(\d+)(usize|u8|u16|u32|u64|i32|i64)\b", body):
        g = 1 if m.group(1) is not None else 2
        val = int(m.group(g))
        sfx = m.group(3) or ""
        for new in ([1] if val == 0 else [0, val + 1] if val == 1 else [val + 1]):
            add("const", bs + m.start(g), bs + m.end(g), str(new), f"constant `{val}{sfx}` -> `{new}{sfx}`")
    for m in re.finditer(r"\b(true|false)\b", body):
        new = "false" if m.group(1) == "true" else "true"
        add("bool", bs + m.start(), bs + m.end(), new, f"`{m.group(1)}` -> `{new}`")
    for m in re.finditer(r"(?<![\w!=<>])!(?=[\w(])", body):
        add("neg", bs + m.start(), bs + m.end(), "", "remove `!`")
    for m in re.finditer(r"\b(Ok|Err)\(\(\)\)", body):
        new = "Err(())" if m.group(1) == "Ok" else "Ok(())"
        add("variant", bs + m.start(), bs + m.end(), new, f"`{m.group(0)}` -> `{new}`")

    # Sibling enum variants (skip match patterns).
    for ename, variants in mod.enums.items():
        for m in re.finditer(rf"\b{ename}::(\w+)", body):
            cur = m.group(1)
            if cur not in variants:
                continue
            tail_start = bs + m.end()
            tail_end = tail_start
            if t[tail_end:tail_end + 1] in ("(", "{"):
                e = match_close(t, tail_end)
                if e > 0:
                    tail_end = e
            if re.match(r"\s*(=>|\||if\b)", t[tail_end:tail_end + 80]):
                continue  # pattern, not construction
            for sib in variants:
                if sib != cur and mod.shapes.get((ename, sib)) == mod.shapes.get((ename, cur)):
                    add("variant", bs + m.start(1), bs + m.end(1), sib, f"variant `{ename}::{cur}` -> `{ename}::{sib}`")

    # if / else arm swap.
    for m in re.finditer(r"\bif\b", body):
        p = bs + m.start()
        j, depth = bs + m.end(), 0
        while j < be:
            ch = t[j]
            if ch in "([":
                depth += 1
            elif ch in ")]":
                depth -= 1
            elif ch == "{" and depth == 0:
                break
            j += 1
        else:
            continue
        a_end = match_close(t, j)
        if a_end < 0:
            continue
        em = re.match(r"\s*else\s*\{", t[a_end:])
        if not em:
            continue
        b_open = a_end + em.end() - 1
        b_end = match_close(t, b_open)
        if b_end < 0:
            continue
        a_in, a_in_end = j + 1, a_end - 1
        b_in, b_in_end = b_open + 1, b_end - 1
        mid = mod.text[a_in_end:b_in]
        new = mod.text[b_in:b_in_end] + mid + mod.text[a_in:a_in_end]
        add("ifelse", a_in, b_in_end, new, "swap the `if` and `else` arms")

    # Statements that mutate state: delete them.
    stmt_re = re.compile(
        r"^[ \t]*((?:\*self\b|\*\w+\s*[-+*|&^]?=(?!=)|self\.\w+(?:\.\w+)*\s*[-+*|&^]?=(?!=)"
        r"|\w+(?:\.\w+)*\.(?:set|push|insert|set_and_swap|pop|clear|extend|swap|remove|truncate)\())",
        re.MULTILINE,
    )
    for m in stmt_re.finditer(body):
        a = bs + m.start(1)
        e = stmt_end(t, a, be)
        if e > 0:
            first = " ".join(mod.text[a:e].split())
            add("delete", a, e, "", f"delete statement `{first[:60]}`")
    return out


def select(mutants: list[Mutant], cap: int, seed: int) -> list[Mutant]:
    """Deterministic selection of up to `cap`, round-robin across mutation kinds."""
    if cap <= 0 or len(mutants) <= cap:
        return mutants
    rng = random.Random(seed)
    by_kind: dict[str, list[Mutant]] = {}
    for mu in mutants:
        by_kind.setdefault(mu.kind, []).append(mu)
    for v in by_kind.values():
        rng.shuffle(v)
    picked: list[Mutant] = []
    kinds = sorted(by_kind)
    while len(picked) < cap and any(by_kind.values()):
        for k in kinds:
            if by_kind[k] and len(picked) < cap:
                picked.append(by_kind[k].pop())
    return sorted(picked, key=lambda mu: mu.start)


# ---------------------------------------------------------------------------
# Running Verus
# ---------------------------------------------------------------------------

def run_verus(verus: str, workdir: Path, module: str, timeout: int) -> tuple[str, str]:
    cmd = [verus, *VERUS_ARGS, "--verify-module", module, "src/lib.rs"]
    try:
        p = subprocess.run(cmd, cwd=workdir, capture_output=True, text=True, timeout=timeout)
    except subprocess.TimeoutExpired:
        return "KILLED", "timeout"
    out = p.stdout + p.stderr
    m = RESULT_RE.search(out)
    if p.returncode == 0 and m and m.group(2) == "0":
        return "SURVIVED", ""
    if m and int(m.group(2)) > 0:
        err = re.search(r"error: ([^\n]*)", out)
        return "KILLED", err.group(1)[:80] if err else ""
    err = re.search(r"error(?:\[\w+\])?: ([^\n]*)", out)
    return "INVALID", err.group(1)[:80] if err else f"exit {p.returncode}"


def evaluate(verus: str, mod: Module, mu: Mutant, timeout: int) -> Mutant:
    with tempfile.TemporaryDirectory(prefix="mutate-") as tmp:
        work = Path(tmp)
        shutil.copytree(SRC, work / "src")
        shutil.copy(CRATE / "Cargo.toml", work / "Cargo.toml")
        mutated = mod.text[:mu.start] + mu.repl + mod.text[mu.end:]
        (work / "src" / f"{mod.name}.rs").write_text(mutated, encoding="utf-8")
        mu.result, mu.detail = run_verus(verus, work, mod.name, timeout)
    return mu


# ---------------------------------------------------------------------------
# README production claims
# ---------------------------------------------------------------------------

def production_claims() -> dict[str, set[str]]:
    """Module stem -> names cited in backticks in the `Proved` column."""
    readme = README.read_text(encoding="utf-8")
    if readme.count(START) != 1 or readme.count(END) != 1:
        raise SystemExit(f"{README}: expected one {START} ... {END} section")
    section = readme.split(START, 1)[1].split(END, 1)[0]
    claims: dict[str, set[str]] = {}
    for row in section.splitlines():
        cells = row.split(" | ")
        if len(cells) < 4:
            continue
        m = re.search(r"`(\w+)\.rs`", cells[0])
        if m:
            claims.setdefault(m.group(1), set()).update(re.findall(r"`([A-Za-z_]\w*)`", cells[2]))
    return claims


def in_claims(f: Func, claims: dict[str, set[str]]) -> bool:
    names = claims.get(f.module, set())
    return f.name in names or (f.impl_type is not None and f.impl_type in names)


# ---------------------------------------------------------------------------
# Main
# ---------------------------------------------------------------------------

def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--module", action="append", help="module stem to mutate (repeatable); default all")
    ap.add_argument("--max-per-function", type=int, default=0, metavar="N",
                    help="cap mutants per function (0 = no cap; selection is deterministic)")
    ap.add_argument("--jobs", type=int, default=4, help="parallel Verus runs (default 4)")
    ap.add_argument("--verus", default=os.environ.get("VERUS", "verus"), help="Verus binary (default $VERUS or `verus`)")
    ap.add_argument("--timeout", type=int, default=300, help="per-mutant timeout in seconds; a timeout counts as KILLED")
    ap.add_argument("--seed", type=int, default=0)
    ap.add_argument("--list", action="store_true", help="list the mutants and exit without running Verus")
    args = ap.parse_args()

    files = sorted(p for p in SRC.glob("*.rs") if p.stem != "lib")
    if args.module:
        files = [p for p in files if p.stem in set(args.module)]
        if not files:
            print(f"no such module(s): {args.module}", file=sys.stderr)
            return 2
    mods = [analyse(p) for p in files]
    claims = production_claims()

    jobs: list[tuple[Module, Mutant]] = []
    total_candidates = 0
    for mod in mods:
        for f in mod.funcs:
            cands = gen_mutants(mod, f)
            total_candidates += len(cands)
            for mu in select(cands, args.max_per_function, args.seed):
                jobs.append((mod, mu))
    print(f"{len(mods)} module(s), {sum(len(m.funcs) for m in mods)} annotated function(s), "
          f"{total_candidates} candidate mutant(s), {len(jobs)} selected")

    if args.list:
        for mod, mu in jobs:
            print(f"{mod.name}.rs:{mu.line}: {mu.func.qual}: {mu.desc}")
        return 0

    if shutil.which(args.verus) is None and not Path(args.verus).exists():
        print(f"Verus not found: {args.verus} (use --verus or $VERUS)", file=sys.stderr)
        return 2

    # Baseline: every module must verify unmutated, or "survived" is meaningless.
    for mod in mods:
        res, detail = baseline(args.verus, mod.name, args.timeout)
        if res != "SURVIVED":
            print(f"baseline for module {mod.name} does not verify ({res} {detail}); aborting", file=sys.stderr)
            return 2

    t0 = time.time()
    done = 0
    with cf.ThreadPoolExecutor(max_workers=max(1, args.jobs)) as ex:
        futs = [ex.submit(evaluate, args.verus, mod, mu, args.timeout) for mod, mu in jobs]
        for fut in cf.as_completed(futs):
            fut.result()
            done += 1
            if done % 25 == 0 or done == len(futs):
                print(f"  {done}/{len(futs)} mutants run ({time.time() - t0:.0f}s)", file=sys.stderr, flush=True)

    # Report.
    print()
    print(f"{'function':<52} {'mutants':>7} {'killed':>6} {'survived':>8} {'invalid':>7}")
    print("-" * 84)
    survivors: list[Mutant] = []
    totals = [0, 0, 0, 0]
    timeouts = 0
    for mod in mods:
        for f in mod.funcs:
            ms = [mu for _, mu in jobs if mu.func is f]
            k = sum(m.result == "KILLED" for m in ms)
            s = sum(m.result == "SURVIVED" for m in ms)
            i = sum(m.result == "INVALID" for m in ms)
            timeouts += sum(m.detail == "timeout" for m in ms)
            for idx, v in enumerate((len(ms), k, s, i)):
                totals[idx] += v
            flag = " *" if in_claims(f, claims) else ""
            print(f"{f.module + '::' + f.qual:<52} {len(ms):>7} {k:>6} {s:>8} {i:>7}{flag}")
            survivors += [m for m in ms if m.result == "SURVIVED"]
    print("-" * 84)
    print(f"{'TOTAL':<52} {totals[0]:>7} {totals[1]:>6} {totals[2]:>8} {totals[3]:>7}")
    valid = totals[1] + totals[2]
    if valid:
        print(f"mutation score (killed / (killed + survived)): {totals[1] / valid:.1%}"
              + (f"  [{timeouts} timeout(s) counted as killed]" if timeouts else ""))
    print("(* = function covered by the production-claims table in verification/README.md)")

    by_name = {mod.name: mod for mod in mods}
    equivalents = reviewed_equivalents()
    keyed = [(mu, mutant_key(by_name[mu.func.module], mu)) for mu in survivors]
    reviewed = [(mu, key) for mu, key in keyed if key in equivalents]
    survivors = [mu for mu, key in keyed if key not in equivalents]

    print(f"\nSURVIVORS ({len(survivors)}): the spec did not notice these changes")
    for mu in survivors:
        flag = " [PRODUCTION CLAIM]" if in_claims(mu.func, claims) else ""
        print(f"  {mu.func.module}.rs:{mu.line}: {mu.func.qual}: {mu.desc}{flag}")
        print(f"    mutant: {mutant_key(by_name[mu.func.module], mu)}")
    if reviewed:
        print(f"\nREVIEWED EQUIVALENT SURVIVORS ({len(reviewed)}), from {EQUIVALENT.relative_to(ROOT)}")
        for mu, key in reviewed:
            print(f"  {mu.func.module}.rs:{mu.line}: {mu.func.qual}: {mu.desc}: {equivalents[key]}")

    print("\nUNVERIFIED CARGO-ONLY BRANCHES (`#[cfg(not(verus_keep_ghost))]`, never seen by Verus)")
    any_cargo = False
    for mod in mods:
        for f in mod.funcs:
            for ln, snippet in f.cargo_only:
                any_cargo = True
                print(f"  {mod.name}.rs:{ln}: in {f.qual}: {snippet}")
        for ln, snippet in mod.cargo_only_items:
            any_cargo = True
            print(f"  {mod.name}.rs:{ln}: {snippet}")
    if not any_cargo:
        print("  (none)")

    bad = [mu for mu in survivors if in_claims(mu.func, claims)]
    if bad:
        print(f"\nFAIL: {len(bad)} survivor(s) in production-claimed functions", file=sys.stderr)
        return 1
    return 0


def mutant_key(mod: Module, mu: Mutant) -> str:
    """`module::function: <mutated source line>`, whitespace-normalised.

    Stable across edits elsewhere in the file, unlike a line number.
    """
    start = mod.text.rfind("\n", 0, mu.start) + 1
    end = mod.text.find("\n", mu.end)
    line = mod.text[start:mu.start] + mu.repl + mod.text[mu.end:end if end >= 0 else None]
    return f"{mod.name}::{mu.func.qual}: {' '.join(line.split())}"


def reviewed_equivalents() -> dict[str, str]:
    """Key -> reason, from `mutant:` / `reason:` line pairs; `#` lines are comments."""
    if not EQUIVALENT.exists():
        return {}
    entries: dict[str, str] = {}
    key = None
    for n, raw in enumerate(EQUIVALENT.read_text(encoding="utf-8").splitlines(), 1):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        if line.startswith("mutant:") and key is None:
            key = " ".join(line[len("mutant:"):].split())
        elif line.startswith("reason:") and key is not None and line[len("reason:"):].strip():
            entries[key] = line[len("reason:"):].strip()
            key = None
        else:
            raise SystemExit(f"{EQUIVALENT}:{n}: expected a `mutant:` line followed by a non-empty `reason:` line")
    if key is not None:
        raise SystemExit(f"{EQUIVALENT}: `mutant: {key}` has no `reason:` line")
    return entries


def baseline(verus: str, module: str, timeout: int) -> tuple[str, str]:
    with tempfile.TemporaryDirectory(prefix="mutate-base-") as tmp:
        work = Path(tmp)
        shutil.copytree(SRC, work / "src")
        shutil.copy(CRATE / "Cargo.toml", work / "Cargo.toml")
        return run_verus(verus, work, module, timeout)


if __name__ == "__main__":
    sys.exit(main())
