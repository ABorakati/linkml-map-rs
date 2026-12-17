# LinkML-Map Formal Verification Suite

`linkml-map-rs` uses [Verus](https://github.com/verus-lang/verus) in a **two-tier
formal verification architecture** enforced by CI
([`.github/workflows/verus.yml`](../.github/workflows/verus.yml)). Both tiers
are required to pass with **0 errors** and **zero `admit()`, `assume(false)`,
or `external_body` axioms**.

## Two-Tier Architecture

### Tier 1 — Directly-Verified Production Crate (`crates/linkml-map-verified`)

[`crates/linkml-map-verified`](../crates/linkml-map-verified) is a
**zero-dependency** Rust crate that closes the model-to-code gap: the exact
same `.rs` source files are:

1. **Compiled directly into `linkml-map-core` and `linkml-map-pipeline` by `cargo`** (with zero runtime
   overhead and zero external dependencies), and
2. **Formally verified directly by Verus** via
   `verus --crate-type=lib crates/linkml-map-verified/src/lib.rs`.

Dual compilation is achieved with `#[cfg_attr(verus_keep_ghost, verus_verify)]`
and `#[cfg_attr(verus_keep_ghost, verus_spec(...))]` on production types and
functions, plus the crate's `verus_only!` macro for ghost specifications and
proof lemmas (which expands to nothing under Cargo and to `vstd::prelude::verus!`
under Verus).

| Module (`crates/linkml-map-verified/src/`) | Called From (`linkml-map-core` / `linkml-map-pipeline`) | Proved Properties |
| --- | --- | --- |
| [`lexer_brackets.rs`](../crates/linkml-map-verified/src/lexer_brackets.rs) | [`linkml-map-core/src/expr/lexer.rs`](../crates/linkml-map-core/src/expr/lexer.rs) | F-string & bracket nesting tracker (`BracketTracker`, `BracketSave`): invariant `bracket_floor <= level <= MAX_BRACKET_LEVEL` and `fstring_level <= MAX_FSTRING_LEVEL`, panic-freedom (no overflow/underflow), and exact state restoration across f-string fields. |
| [`parser_depth.rs`](../crates/linkml-map-verified/src/parser_depth.rs) | [`linkml-map-core/src/expr/parser.rs`](../crates/linkml-map-core/src/expr/parser.rs) | Expression parser recursion depth guard (`DepthTracker`): invariant `depth <= max_depth`, overflow-free `enter()`, underflow-free `exit()`, and exact `enter()`/`exit()` depth restoration. |
| [`slot_precedence.rs`](../crates/linkml-map-verified/src/slot_precedence.rs) | [`linkml-map-core/src/engine/sources.rs`](../crates/linkml-map-core/src/engine/sources.rs) | Multi-source resolution (`SourceCell`, `resolve_single_source_index`) and slot strategy classification (`SlotStrategy`, `classify_slot_strategy`): `_AMBIGUOUS` sentinel non-leakage, single-present soundness, multi-source conflict detection, and total unambiguous slot precedence (`Expr > Value > Sources > PopulatedFrom > ImplicitCopy > Omit`). |
| [`decimal_exp.rs`](../crates/linkml-map-verified/src/decimal_exp.rs) | [`linkml-map-core/src/decimal.rs`](../crates/linkml-map-core/src/decimal.rs) | Checked `i64` decimal exponent arithmetic: zero overflow/underflow across all `i64` inputs, bounded exponent range enforcement, and exact equivalence with mathematical `int` arithmetic. |
| [`inheritance.rs`](../crates/linkml-map-verified/src/inheritance.rs) | [`linkml-map-core/src/normalize/inheritance.rs`](../crates/linkml-map-core/src/normalize/inheritance.rs) | Cycle-safe `is_a` + `mixins` inheritance graph resolution: guaranteed termination via unvisited-node decreases measure, panic-freedom (no out-of-bounds indexing), duplicate-free ancestor ordering, and root-node preservation. |
| [`schema_rules.rs`](../crates/linkml-map-verified/src/schema_rules.rs) | [`linkml-map-core/src/inference/schema_mapper.rs`](../crates/linkml-map-core/src/inference/schema_mapper.rs) | `copy_directive` inclusion/exclusion (`copy_all` -> `exclude` -> `exclude_all` -> `include` with panic-freedom, length preservation, and exact include/exclude semantics) and `cast_collection_as` schema-cardinality derivation (totality, determinism, and `SingleValued` / `MultiValued*` cardinality soundness). |
| [`collection_cast.rs`](../crates/linkml-map-verified/src/collection_cast.rs) | [`linkml-map-core/src/engine/mod.rs`](../crates/linkml-map-core/src/engine/mod.rs) | Runtime `cast_collection_as` / `dictionary_key` reshape and single-valued cast decision table: totality and determinism across all value shapes and cast targets, plus cardinality soundness (no unwrapped list on `SingleValued`, `ListToDict` only on lists, `DictToList` only on maps). |
| [`merged_row.rs`](../crates/linkml-map-verified/src/merged_row.rs) | [`linkml-map-core/src/engine/merged_row.rs`](../crates/linkml-map-core/src/engine/merged_row.rs) | Multi-table join `MergedRow` unqualified column-origin state machine: absorbing ambiguity, distinct-table collision detection (never silently overwriting), same-table idempotence, and single-table soundness. |
| [`inverter_rules.rs`](../crates/linkml-map-verified/src/inverter_rules.rs) | [`linkml-map-core/src/inference/inverter.rs`](../crates/linkml-map-core/src/inference/inverter.rs) | Pure specification-inversion rules: collection-cast inversion with involution on invertible variants, bijective mapping-pair reversal (exact pair flip, non-injective duplicate detection, and involution on injective pairs), and slot-pair swapping involution. |
| [`expr_gate.rs`](../crates/linkml-map-verified/src/expr_gate.rs) | [`linkml-map-core/src/expr/gate.rs`](../crates/linkml-map-core/src/expr/gate.rs) | Restricted-vs-unrestricted expression security policy: panic-free dunder-prefix detection on arbitrary byte slices, unconditional dunder and forbidden-construct rejection in restricted mode (non-bypassability), and totality across all syntax constructs. |
| [`reorder_buffer.rs`](../crates/linkml-map-verified/src/reorder_buffer.rs) | [`linkml-map-pipeline/src/driver.rs`](../crates/linkml-map-pipeline/src/driver.rs) | Ordered-output sequence reorder tracker/buffer for concurrent pipeline workers: contiguous gap-free and duplicate-free emission (`0, 1, ..., n-1`), monotonic sequence advancement, and overflow/underflow-free sequence indexing. |
| [`temporal_calendar.rs`](../crates/linkml-map-verified/src/temporal_calendar.rs) | [`linkml-map-core/src/temporal.rs`](../crates/linkml-map-core/src/temporal.rs) | Pure calendar validation and chronological ordering: overflow-free Gregorian leap-year rule (`4/100/400`), exact days-in-month bounds (`28..=31`, with Feb 29 iff leap year), date/time/timezone-offset range validation, and strict total order (reflexive, antisymmetric, transitive) on `(year, month, day)`. |
| [`unit_dimensions.rs`](../crates/linkml-map-verified/src/unit_dimensions.rs) | [`linkml-map-core/src/engine/units.rs`](../crates/linkml-map-core/src/engine/units.rs) | Dimensional-analysis and unit-compatibility algebra: equivalence-relation laws (reflexive, symmetric, transitive) for dimension compatibility, overflow-free compound dimension arithmetic (abelian group laws), and guaranteed rejection of incompatible conversions. |
| [`pyset_probe.rs`](../crates/linkml-map-verified/src/pyset_probe.rs) | [`linkml-map-core/src/pyset.rs`](../crates/linkml-map-core/src/pyset.rs) | Open-addressed hash-table probe and capacity arithmetic: guaranteed in-bounds probe indexing (`idx <= mask < cap`), overflow-free probe stepping, power-of-two capacity growth with guaranteed empty-slot invariant (`used < cap` when not growing) for probe termination, and panic-free bounded probe windows. |
| [`enum_coerce.rs`](../crates/linkml-map-verified/src/enum_coerce.rs) | [`linkml-map-core/src/enum_index.rs`](../crates/linkml-map-core/src/enum_index.rs), [`linkml-map-core/src/engine/coerce.rs`](../crates/linkml-map-core/src/engine/coerce.rs) | Enum-literal ambiguity state machine (absorbing `Ambiguous`, distinct-enum collision detection, same-enum idempotence, unique-match soundness) and target-range type-coercion dispatch table (totality, determinism, and `Null` passthrough preservation). |

### Tier 2 — Standalone Idealised LinkML-Map Spec Proofs (`verification/verus/*.rs`)

Self-contained Verus files formalising the broader **Idealised LinkML-Map**
semantics and end-to-end properties that span schema derivation, inheritance
normalisation, and data transformation:

| File | Scope & Proved Properties |
| --- | --- |
| [`schema_soundness.rs`](verus/schema_soundness.rs) | **Idealised LinkML schema & `derive_schema` ↔ `map_object` type soundness**: well-typed source instances transform into target instances conforming to the derived schema; proves `copy_directive` preservation, cardinality casts (single ↔ multivalued), and enum / `value_mappings` preservation. |
| [`spec_inheritance.rs`](verus/spec_inheritance.rs) | **`is_a` + `mixins` specification normalisation**: cycle-safe termination over arbitrary class-derivation inheritance graphs, preservation of explicit slot derivations over inherited ones, absence of duplicate slot derivations, and idempotence of normalisation. |
| [`slot_precedence.rs`](verus/slot_precedence.rs) | **Slot-derivation precedence, multi-source merging, join ambiguity & ID minting** (inspired by `crates/linkml-map-core/src/engine/sources.rs` and `lookup_index.rs`): totality and exact priority order (`expr > value > sources > populated_from > implicit copy`), `_AMBIGUOUS` sentinel non-leakage on joins/sources, multi-source conflict detection, and deterministic injective ID minting. |
| [`expr_decimal_kernels.rs`](verus/expr_decimal_kernels.rs) | **Core pure kernels** (mirroring `expr/parser.rs`, `decimal.rs`, and `value.rs`): bounded-depth recursive-descent expression parser termination and depth restoration, checked `i64` decimal exponent arithmetic with canonical zero preservation, and Python-compatible `Value::py_eq` algebraic laws (symmetry, non-NaN reflexivity, NaN irreflexivity, `Bool`/`Int`/`Float` coherence). |
| [`lexer_brackets.rs`](verus/lexer_brackets.rs) | **F-string & bracket nesting state machine** (standalone model of `crates/linkml-map-core/src/expr/lexer.rs`): panic-freedom (no integer overflow/underflow), bracket floor invariant (`bracket_floor <= level <= MAX_BRACKET_LEVEL`), exact state restoration on both `Ok` and `Err`, and guaranteed termination. |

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

### Verify Tier 1 (Production Crate)

```bash
# Verify the entire production crate directly with Verus
verus --crate-type=lib crates/linkml-map-verified/src/lib.rs

# Or verify a single module
verus --crate-type=lib --verify-module lexer_brackets crates/linkml-map-verified/src/lib.rs

# Build and run unit tests under Cargo (with warnings denied)
RUSTFLAGS="-D warnings" cargo test -p linkml-map-verified
```

### Verify Tier 2 (Standalone Spec Proofs)

```bash
# Verify a single proof file
verus verification/verus/schema_soundness.rs

# Verify all standalone proof files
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
