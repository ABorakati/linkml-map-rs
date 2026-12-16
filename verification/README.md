# Idealised LinkML-Map Formal Verification Suite

This directory holds machine-checked [Verus](https://github.com/verus-lang/verus)
formal specifications and proofs for the **Idealised LinkML-Map** semantics and
critical pure kernels of `linkml-map-core`.

Every proof file in `verification/verus/` is self-contained, verified by CI
([`.github/workflows/verus.yml`](../.github/workflows/verus.yml)), and required
to pass with **0 errors** and **zero `admit()` or `assume(false)` axioms**.

## Proof Modules (`verification/verus/`)

| File | Scope & Proved Properties |
| --- | --- |
| [`lexer_brackets.rs`](verus/lexer_brackets.rs) | **F-string & bracket nesting state machine** (mirroring `crates/linkml-map-core/src/expr/lexer.rs`): panic-freedom (no integer overflow/underflow), bracket floor invariant (`bracket_floor <= level <= MAX_BRACKET_LEVEL`), exact state restoration on both `Ok` and `Err`, and guaranteed termination. |
| [`schema_soundness.rs`](verus/schema_soundness.rs) | **Idealised LinkML schema & `derive_schema` ↔ `map_object` type soundness**: well-typed source instances transform into target instances conforming to the derived schema; proves `copy_directive` preservation, cardinality casts (single ↔ multivalued), and enum / `value_mappings` preservation. |
| [`spec_inheritance.rs`](verus/spec_inheritance.rs) | **`is_a` + `mixins` specification normalisation**: cycle-safe termination over arbitrary class-derivation inheritance graphs, preservation of explicit slot derivations over inherited ones, absence of duplicate slot derivations, and idempotence of normalisation. |
| [`slot_precedence.rs`](verus/slot_precedence.rs) | **Slot-derivation precedence, multi-source merging, join ambiguity & ID minting** (inspired by `crates/linkml-map-core/src/engine/sources.rs` and `lookup_index.rs`): totality and exact priority order (`expr > value > sources > populated_from > implicit copy`), `_AMBIGUOUS` sentinel non-leakage on joins/sources, multi-source conflict detection, and deterministic injective ID minting. |
| [`expr_decimal_kernels.rs`](verus/expr_decimal_kernels.rs) | **Core pure kernels** (mirroring `expr/parser.rs`, `decimal.rs`, and `value.rs`): bounded-depth recursive-descent expression parser termination and depth restoration, checked `i64` decimal exponent arithmetic with canonical zero preservation, and Python-compatible `Value::py_eq` algebraic laws (symmetry, non-NaN reflexivity, NaN irreflexivity, `Bool`/`Int`/`Float` coherence). |

## Running Verus Locally

### Prerequisites

CI is pinned to Verus release `release/0.2026.12.13.c2ee748` and Rust toolchain
`1.100.1-x86_64-unknown-linux-gnu`:

```bash
# 1. Install the Rust toolchain required by the pinned Verus binary
rustup toolchain install 1.100.1-x86_64-unknown-linux-gnu --profile minimal

# 2. Download and unpack Verus (Linux x86_64)
mkdir -p ~/.verus
curl -fsSL \
  https://github.com/verus-lang/verus/releases/download/release/0.2026.12.13.c2ee748/verus-0.2026.12.13.c2ee748-x86-linux.zip \
  -o /tmp/verus.zip
unzip -q -o /tmp/verus.zip -d ~/.verus
export PATH="$HOME/.verus/verus-x86-linux:$PATH"
```

### Verify a Single Module

```bash
verus verification/verus/<file>.rs
```

For example:

```bash
verus verification/verus/lexer_brackets.rs
```

### Verify the Entire Suite

```bash
for f in verification/verus/*.rs; do
  echo "=== $f ==="
  verus "$f"
done
```

## Idealised Spec (Verus) vs Upstream Python Parity (`tests/differential/`)

`linkml-map-rs` maintains two complementary correctness layers:

1. **Upstream Python Parity (`tests/differential/`)** ensures byte-identical
   output against the pinned upstream Python `linkml-map` implementation,
   including reproducing upstream quirks where safe and documenting deliberate
   divergences in `tests/differential/corpus/<hash>/expected_divergence.md`.
2. **Idealised Spec (`verification/verus/`)** formalises the *clean, sound*
   semantics of LinkML-Map — proving invariants that a sound engine must uphold
   and intentionally rejecting known upstream bugs that violate type safety,
   determinism, or serialization soundness.

| Area | Idealised Spec (Verus) | Upstream Python Parity (`tests/differential/`) |
| --- | --- | --- |
| **Join `_AMBIGUOUS` sentinel leakage** | [`slot_precedence.rs`](verus/slot_precedence.rs) proves neither `populated_from` nor `sources` can ever return `Ok(v)` when any referenced cell is `Ambiguous`; both must fail with `AmbiguousColumn`. | Upstream `_resolve_sources` fails to check `_AMBIGUOUS`, leaking `!!python/object/apply:..._AmbiguousType []` in YAML, `<AMBIGUOUS>` in CSV/TSV, and `TypeError` in JSON. Rust deliberately refuses it; tracked in [`tests/differential/corpus/fa1c0134ade9/`](../tests/differential/corpus/fa1c0134ade9/expected_divergence.md). |
| **Bound Python method leakage** | [`schema_soundness.rs`](verus/schema_soundness.rs) & [`expr_decimal_kernels.rs`](verus/expr_decimal_kernels.rs) restrict values to closed, serializable scalar/collection domains; unrepresentable callables cannot be produced as slot values. | Unrestricted `asteval` can return Python bound methods (e.g. `src.order_ref.count`), emitting non-deterministic pointer addresses in CSV/TSV and `!!python/name:None.count ''` in YAML. Rust fails cleanly; tracked in [`tests/differential/corpus/4e8eaa56153c/`](../tests/differential/corpus/4e8eaa56153c/expected_divergence.md). |
| **PyYAML `\\\n` folding & YAML 1.1 quirks** | The idealised model operates on abstract typed values and schemas, independent of YAML emitter quirks, preserving exact string values across transformations. | PyYAML misreads double-quoted scalars folded across lines with `\` at a line end and cannot round-trip U+0085 (documented in [`docs/suggested-upstream-issues.md`](../docs/suggested-upstream-issues.md)); `linkml-map-rs` tracks emitter parity separately via `tests/differential/`. |
| **Purpose & Gate** | Mathematical proof over *all* inputs (unbounded cases, zero `admit()` / `assume(false)`), enforced by [`.github/workflows/verus.yml`](../.github/workflows/verus.yml). | Concrete regression & Hypothesis differential fuzzing against pinned upstream Python, enforced by `differential` and `upstream-drift` CI jobs. |
