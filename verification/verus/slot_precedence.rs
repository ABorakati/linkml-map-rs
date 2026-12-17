//! Verus formal specification and machine-checked proof of Idealised
//! LinkML-Map:
//!   1. Slot-derivation precedence (`Value > Expr > PopulatedFrom > Sources > ImplicitCopy > Omit`, the branch order of upstream `ObjectTransformer._derive_slot`),
//!   2. Join / multi-table ambiguity & `_AMBIGUOUS` sentinel non-leakage,
//!   3. Multi-source conflict detection and single-source resolution,
//!   4. Deterministic, injective ID minting (`mint_id`).
//!
//! Inspired by `crates/linkml-map-core/src/engine/sources.rs` and
//! `crates/linkml-map-core/src/engine/lookup_index.rs`.
//!
//! Note on upstream Python parity vs. idealised specification:
//!   In upstream Python `linkml-map` (bug `fa1c0134ade9`), `_resolve_sources`
//!   treats a merged row's `_AMBIGUOUS` sentinel as an ordinary value, so when
//!   a single ambiguous column is the only matching entry in `sources`, the
//!   sentinel leaks out as the slot's derived value instead of raising an
//!   ambiguous-column error. This file formalises the *idealised* specification
//!   (matched by the deliberate divergence in `engine/sources.rs`): neither
//!   `resolve_populated_from` nor `resolve_sources` may ever return `Ok(_)`
//!   when any referenced source cell is `RowCell::Ambiguous`.
//!
//! Run with:
//!     verus verification/verus/slot_precedence.rs

use vstd::prelude::*;

verus! {

// ============================================================================
// 1. Slot-Derivation Precedence
// ============================================================================

/// Copy-directive fallback when no explicit derivation field is specified.
#[derive(Copy, Clone, PartialEq, Eq)]
pub enum CopyDirective {
    CopyAll,
    ExcludeAll,
}

/// Idealised slot-derivation specification.
///
/// Models the presence of each mutually-prioritised derivation directive on a
/// `SlotDerivation`, together with the enclosing class's `CopyDirective`.
#[derive(Copy, Clone, PartialEq, Eq)]
pub struct SlotSpec {
    pub expr: Option<u64>,
    pub value: Option<u64>,
    pub has_sources: bool,
    pub populated_from: Option<u64>,
    pub copy_directive: CopyDirective,
}

/// The resolved slot-derivation strategy.
#[derive(Copy, Clone, PartialEq, Eq)]
pub enum Strategy {
    Value,
    Expr,
    PopulatedFrom,
    Sources,
    ImplicitCopy,
    Omit,
}

/// Priority rank of each strategy:
/// `Value (5) > Expr (4) > PopulatedFrom (3) > Sources (2) > ImplicitCopy (1) > Omit (0)`.
pub open spec fn strategy_rank(s: Strategy) -> nat {
    match s {
        Strategy::Value => 5,
        Strategy::Expr => 4,
        Strategy::PopulatedFrom => 3,
        Strategy::Sources => 2,
        Strategy::ImplicitCopy => 1,
        Strategy::Omit => 0,
    }
}

/// Predicate stating whether strategy `s` is applicable to `spec`.
pub open spec fn is_applicable(spec: SlotSpec, s: Strategy) -> bool {
    match s {
        Strategy::Expr => spec.expr.is_some(),
        Strategy::Value => spec.value.is_some(),
        Strategy::Sources => spec.has_sources,
        Strategy::PopulatedFrom => spec.populated_from.is_some(),
        Strategy::ImplicitCopy => spec.copy_directive == CopyDirective::CopyAll,
        Strategy::Omit => true,
    }
}

/// Pure specification of slot-derivation strategy classification.
pub open spec fn strategy_spec(spec: SlotSpec) -> Strategy {
    if spec.value.is_some() {
        Strategy::Value
    } else if spec.expr.is_some() {
        Strategy::Expr
    } else if spec.populated_from.is_some() {
        Strategy::PopulatedFrom
    } else if spec.has_sources {
        Strategy::Sources
    } else if spec.copy_directive == CopyDirective::CopyAll {
        Strategy::ImplicitCopy
    } else {
        Strategy::Omit
    }
}

/// Executable classifier matching `strategy_spec`.
pub fn classify_strategy(spec: &SlotSpec) -> (s: Strategy)
    ensures
        s == strategy_spec(*spec),
        is_applicable(*spec, s),
        forall|other: Strategy| #[trigger] is_applicable(*spec, other) ==> strategy_rank(s) >= strategy_rank(other),
{
    if spec.value.is_some() {
        Strategy::Value
    } else if spec.expr.is_some() {
        Strategy::Expr
    } else if spec.populated_from.is_some() {
        Strategy::PopulatedFrom
    } else if spec.has_sources {
        Strategy::Sources
    } else {
        match spec.copy_directive {
            CopyDirective::CopyAll => Strategy::ImplicitCopy,
            CopyDirective::ExcludeAll => Strategy::Omit,
        }
    }
}

/// Theorem 1a (Totality & Exact Precedence Order):
/// `strategy_spec` always selects an applicable strategy whose rank is greater
/// than or equal to every other applicable strategy, and strictly enforces
/// `Value > Expr > PopulatedFrom > Sources > ImplicitCopy > Omit`, the branch order of upstream `ObjectTransformer._derive_slot`.
pub proof fn theorem_precedence_order(spec: SlotSpec)
    ensures
        is_applicable(spec, strategy_spec(spec)),
        forall|other: Strategy|
            #[trigger] is_applicable(spec, other) ==> strategy_rank(strategy_spec(spec)) >= strategy_rank(other),
        strategy_rank(Strategy::Value) > strategy_rank(Strategy::Expr),
        strategy_rank(Strategy::Expr) > strategy_rank(Strategy::PopulatedFrom),
        strategy_rank(Strategy::PopulatedFrom) > strategy_rank(Strategy::Sources),
        strategy_rank(Strategy::Sources) > strategy_rank(Strategy::ImplicitCopy),
        strategy_rank(Strategy::ImplicitCopy) > strategy_rank(Strategy::Omit),
        spec.value.is_some() ==> strategy_spec(spec) == Strategy::Value,
        spec.value.is_none() && spec.expr.is_some() ==> strategy_spec(spec) == Strategy::Expr,
        spec.value.is_none() && spec.expr.is_none() && spec.populated_from.is_some()
            ==> strategy_spec(spec) == Strategy::PopulatedFrom,
        spec.value.is_none() && spec.expr.is_none() && spec.populated_from.is_none()
            && spec.has_sources
            ==> strategy_spec(spec) == Strategy::Sources,
        spec.value.is_none() && spec.expr.is_none() && spec.populated_from.is_none()
            && !spec.has_sources && spec.copy_directive == CopyDirective::CopyAll
            ==> strategy_spec(spec) == Strategy::ImplicitCopy,
        spec.value.is_none() && spec.expr.is_none() && spec.populated_from.is_none()
            && !spec.has_sources && spec.copy_directive == CopyDirective::ExcludeAll
            ==> strategy_spec(spec) == Strategy::Omit,
{
}

/// Theorem 1b (Unambiguity / Uniqueness):
/// `strategy_rank` is injective on `Strategy`, so for any `SlotSpec` there is a
/// *unique* maximum-rank applicable strategy — namely `strategy_spec(spec)`.
pub proof fn theorem_strategy_unambiguous(spec: SlotSpec, s1: Strategy, s2: Strategy)
    requires
        is_applicable(spec, s1),
        is_applicable(spec, s2),
        forall|other: Strategy| #[trigger] is_applicable(spec, other) ==> strategy_rank(s1) >= strategy_rank(other),
        forall|other: Strategy| #[trigger] is_applicable(spec, other) ==> strategy_rank(s2) >= strategy_rank(other),
    ensures
        s1 == s2,
        s1 == strategy_spec(spec),
{
    assert(strategy_rank(s1) >= strategy_rank(s2));
    assert(strategy_rank(s2) >= strategy_rank(s1));
    assert(strategy_rank(s1) == strategy_rank(s2));
    assert(is_applicable(spec, strategy_spec(spec)));
    assert(strategy_rank(strategy_spec(spec)) >= strategy_rank(s1));
    assert(strategy_rank(s1) >= strategy_rank(strategy_spec(spec)));
}

// ============================================================================
// 2. Join / Multi-Table Ambiguity & `_AMBIGUOUS` Sentinel Non-Leakage
// ============================================================================

/// A cell in a merged source row produced by joining a parent table with one
/// or more secondary tables.
#[derive(Copy, Clone, PartialEq, Eq)]
pub enum RowCell {
    /// Column is absent or null.
    Missing,
    /// Column holds a single unambiguous value.
    Present(i64),
    /// Column name collides across parent and joined table(s) (`_AMBIGUOUS`).
    Ambiguous,
}

/// Errors raised during source-cell resolution.
#[derive(Copy, Clone, PartialEq, Eq)]
pub enum ResolveErr {
    /// A referenced column is ambiguous across joined tables.
    AmbiguousColumn,
    /// Two or more candidate source columns hold present values.
    MultipleSources,
}

/// Idealised cell merge when joining two rows on a shared column name:
/// - `Missing` is the identity element.
/// - Two non-missing cells collide and produce `Ambiguous`.
/// - `Ambiguous` is an absorbing element.
pub open spec fn merge_cells_spec(a: RowCell, b: RowCell) -> RowCell {
    match (a, b) {
        (RowCell::Missing, x) => x,
        (x, RowCell::Missing) => x,
        _ => RowCell::Ambiguous,
    }
}

pub fn merge_cells(a: RowCell, b: RowCell) -> (merged: RowCell)
    ensures
        merged == merge_cells_spec(a, b),
{
    match (a, b) {
        (RowCell::Missing, x) => x,
        (x, RowCell::Missing) => x,
        _ => RowCell::Ambiguous,
    }
}

/// Algebraic properties of `merge_cells_spec`: commutativity, associativity,
/// `Missing` as identity, and `Ambiguous` as absorbing element.
pub proof fn lemma_merge_cells_algebra(a: RowCell, b: RowCell, c: RowCell)
    ensures
        merge_cells_spec(a, b) == merge_cells_spec(b, a),
        merge_cells_spec(merge_cells_spec(a, b), c) == merge_cells_spec(a, merge_cells_spec(b, c)),
        merge_cells_spec(RowCell::Missing, a) == a,
        merge_cells_spec(RowCell::Ambiguous, a) == RowCell::Ambiguous,
        merge_cells_spec(a, RowCell::Ambiguous) == RowCell::Ambiguous,
{
}

/// Specification predicates over a slice/sequence of candidate `RowCell`s.
pub open spec fn is_present(c: RowCell) -> bool {
    match c {
        RowCell::Present(_) => true,
        _ => false,
    }
}

pub open spec fn has_ambiguous(cells: Seq<RowCell>) -> bool {
    exists|i: int| 0 <= i < cells.len() && cells[i] == RowCell::Ambiguous
}

pub open spec fn has_multiple_present(cells: Seq<RowCell>) -> bool {
    exists|i: int, j: int|
        0 <= i < j < cells.len() && is_present(#[trigger] cells[i]) && is_present(#[trigger] cells[j])
}

pub open spec fn all_missing(cells: Seq<RowCell>) -> bool {
    forall|i: int| 0 <= i < cells.len() ==> cells[i] == RowCell::Missing
}

pub open spec fn single_present(cells: Seq<RowCell>, idx: int, v: i64) -> bool {
    &&& 0 <= idx < cells.len()
    &&& cells[idx] == RowCell::Present(v)
    &&& forall|j: int| 0 <= j < cells.len() && j != idx ==> cells[j] == RowCell::Missing
}

/// Resolve a single `populated_from` cell.
pub fn resolve_populated_from(cell: RowCell) -> (res: Result<Option<i64>, ResolveErr>)
    ensures
        cell == RowCell::Ambiguous <==> res == Err(ResolveErr::AmbiguousColumn),
        cell == RowCell::Missing <==> res == Ok(None),
        forall|v: i64| #![auto] cell == RowCell::Present(v) <==> res == Ok(Some(v)),
{
    match cell {
        RowCell::Missing => Ok(None),
        RowCell::Present(v) => Ok(Some(v)),
        RowCell::Ambiguous => Err(ResolveErr::AmbiguousColumn),
    }
}

/// Resolve a list of candidate `sources` cells according to the idealised spec:
/// 1. If ANY candidate cell is `RowCell::Ambiguous`, return `Err(ResolveErr::AmbiguousColumn)`.
///    (Never leaks `_AMBIGUOUS`, unlike upstream Python bug `fa1c0134ade9`.)
/// 2. Otherwise, if two or more candidate cells are `RowCell::Present(_)`, return
///    `Err(ResolveErr::MultipleSources)`.
/// 3. Otherwise, if exactly one candidate cell is `RowCell::Present(v)`, return `Ok(Some(v))`.
/// 4. Otherwise (all candidate cells are `RowCell::Missing`), return `Ok(None)`.
pub fn resolve_sources(cells: &[RowCell]) -> (res: Result<Option<i64>, ResolveErr>)
    ensures
        // 1. Idealised No-Sentinel-Leakage: any Ambiguous cell MUST yield Err(AmbiguousColumn).
        has_ambiguous(cells@) <==> res == Err(ResolveErr::AmbiguousColumn),
        // 2. Multi-Source Conflict Detection: 2+ Present cells (with no Ambiguous) MUST yield Err(MultipleSources).
        (!has_ambiguous(cells@) && has_multiple_present(cells@)) <==> res == Err(ResolveErr::MultipleSources),
        // 3. Single-Source Success: exactly one Present(v) and all others Missing yields Ok(Some(v)).
        forall|v: i64| #![auto]
            (exists|idx: int| single_present(cells@, idx, v)) <==> res == Ok(Some(v)),
        // 4. All-Missing Success: all cells Missing yields Ok(None).
        all_missing(cells@) <==> res == Ok(None),
{
    let mut found_val: Option<i64> = None;
    let ghost mut found_idx: int = -1;
    let mut multiple: bool = false;
    let ghost mut second_idx: int = -1;
    let mut i: usize = 0;

    while i < cells.len()
        invariant
            0 <= i <= cells.len(),
            // No Ambiguous cell seen so far.
            forall|k: int| 0 <= k < i ==> cells@[k] != RowCell::Ambiguous,
            // Correspondence between `found_val` / `found_idx` and prefix `cells@[0..i]`.
            match found_val {
                None => {
                    &&& !multiple
                    &&& forall|k: int| 0 <= k < i ==> cells@[k] == RowCell::Missing
                }
                Some(v) => {
                    &&& 0 <= found_idx < i
                    &&& cells@[found_idx] == RowCell::Present(v)
                    &&& if multiple {
                        &&& found_idx < second_idx < i
                        &&& is_present(cells@[second_idx])
                    } else {
                        forall|k: int| 0 <= k < i && k != found_idx ==> cells@[k] == RowCell::Missing
                    }
                }
            },
        decreases cells.len() - i,
    {
        match cells[i] {
            RowCell::Missing => {}
            RowCell::Ambiguous => {
                assert(cells@[i as int] == RowCell::Ambiguous);
                assert(has_ambiguous(cells@));
                return Err(ResolveErr::AmbiguousColumn);
            }
            RowCell::Present(v) => {
                if found_val.is_some() {
                    if !multiple {
                        multiple = true;
                        proof {
                            second_idx = i as int;
                        }
                    }
                } else {
                    found_val = Some(v);
                    proof {
                        found_idx = i as int;
                    }
                }
            }
        }
        i = i + 1;
    }

    assert(!has_ambiguous(cells@));

    if multiple {
        proof {
            assert(0 <= found_idx < second_idx < cells@.len());
            assert(is_present(cells@[found_idx]));
            assert(is_present(cells@[second_idx]));
            assert(has_multiple_present(cells@));
            // Show that neither single_present nor all_missing can hold.
            assert(!all_missing(cells@));
            assert forall|v: i64, idx: int| !single_present(cells@, idx, v) by {
                if single_present(cells@, idx, v) {
                    if idx == found_idx {
                        assert(cells@[second_idx] == RowCell::Missing);
                    } else {
                        assert(cells@[found_idx] == RowCell::Missing);
                    }
                }
            };
        }
        Err(ResolveErr::MultipleSources)
    } else {
        match found_val {
            Some(v) => {
                proof {
                    assert(single_present(cells@, found_idx, v));
                    assert(!has_multiple_present(cells@)) by {
                        if has_multiple_present(cells@) {
                            let (a, b) = choose|a: int, b: int|
                                0 <= a < b < cells@.len()
                                && is_present(#[trigger] cells@[a])
                                && is_present(#[trigger] cells@[b]);
                            if a == found_idx {
                                assert(cells@[b] == RowCell::Missing);
                            } else {
                                assert(cells@[a] == RowCell::Missing);
                            }
                        }
                    };
                    assert(!all_missing(cells@));
                    // Uniqueness of `v` for single_present.
                    assert forall|w: i64, idx: int| #[trigger] single_present(cells@, idx, w) implies w == v by {
                        if idx != found_idx {
                            assert(cells@[found_idx] == RowCell::Missing);
                        }
                    };
                }
                Ok(Some(v))
            }
            None => {
                proof {
                    assert(all_missing(cells@));
                    assert(!has_multiple_present(cells@));
                    assert forall|v: i64, idx: int| !single_present(cells@, idx, v) by {
                        if single_present(cells@, idx, v) {
                            assert(cells@[idx] == RowCell::Missing);
                        }
                    };
                }
                Ok(None)
            }
        }
    }
}

/// Theorem 2a (Idealised No-Sentinel-Leakage for `resolve_populated_from`):
/// If the cell is `RowCell::Ambiguous`, `resolve_populated_from` can NEVER
/// return `Ok(_)` — it MUST return `Err(ResolveErr::AmbiguousColumn)`.
pub fn theorem_no_sentinel_leakage_populated_from(cell: RowCell)
    requires
        cell == RowCell::Ambiguous,
    ensures
        // Checked directly via postcondition of `resolve_populated_from`.
        true,
{
    let res = resolve_populated_from(cell);
    assert(res == Err(ResolveErr::AmbiguousColumn));
    assert(res.is_err());
}

/// Theorem 2b (Idealised No-Sentinel-Leakage for `resolve_sources`):
/// Whenever ANY referenced cell in `cells` is `RowCell::Ambiguous`,
/// `resolve_sources` can NEVER return `Ok(_)` — it MUST return
/// `Err(ResolveErr::AmbiguousColumn)`.
pub fn theorem_no_sentinel_leakage_sources(cells: &[RowCell], amb_idx: usize)
    requires
        amb_idx < cells.len(),
        cells@[amb_idx as int] == RowCell::Ambiguous,
    ensures
        true,
{
    assert(has_ambiguous(cells@));
    let res = resolve_sources(cells);
    assert(res == Err(ResolveErr::AmbiguousColumn));
    assert(res.is_err());
}

/// Theorem 2c (Multi-Source Conflict Detection):
/// If two distinct candidate source cells are `Present(v1)` and `Present(v2)`
/// (whether `v1 != v2` or `v1 == v2`), and no cell is `Ambiguous`,
/// `resolve_sources` MUST return `Err(ResolveErr::MultipleSources)` rather than
/// silently picking one.
pub fn theorem_multi_source_conflict(
    cells: &[RowCell],
    i: usize,
    j: usize,
    v1: i64,
    v2: i64,
)
    requires
        i < j,
        j < cells.len(),
        cells@[i as int] == RowCell::Present(v1),
        cells@[j as int] == RowCell::Present(v2),
        !has_ambiguous(cells@),
    ensures
        true,
{
    assert(is_present(cells@[i as int]));
    assert(is_present(cells@[j as int]));
    assert(has_multiple_present(cells@));
    let res = resolve_sources(cells);
    assert(res == Err(ResolveErr::MultipleSources));
}

/// Theorem 2d (Single-Source Success):
/// If all cells are `Missing` except exactly one `Present(v)`, `resolve_sources`
/// returns `Ok(Some(v))`.
pub fn theorem_single_source_success(cells: &[RowCell], idx: usize, v: i64)
    requires
        idx < cells.len(),
        cells@[idx as int] == RowCell::Present(v),
        forall|k: int| 0 <= k < cells@.len() && k != idx as int ==> cells@[k] == RowCell::Missing,
    ensures
        true,
{
    assert(single_present(cells@, idx as int, v));
    let res = resolve_sources(cells);
    assert(res == Ok(Some(v)));
}

/// Theorem 2e (All-Missing Returns `Ok(None)`):
/// If all candidate cells are `Missing`, `resolve_sources` returns `Ok(None)`.
pub fn theorem_all_missing_returns_none(cells: &[RowCell])
    requires
        all_missing(cells@),
    ensures
        true,
{
    let res = resolve_sources(cells);
    assert(res == Ok(None));
}

// ============================================================================
// 3. Deterministic ID Minting (`mint_id`)
// ============================================================================

/// Pure specification of structured deterministic ID minting.
pub open spec fn mint_id_spec(prefix: u64, key: u64) -> (u64, u64) {
    (prefix, key)
}

/// Executable deterministic ID minter.
pub fn mint_id(prefix: u64, key: u64) -> (id: (u64, u64))
    ensures
        id == mint_id_spec(prefix, key),
        id.0 == prefix,
        id.1 == key,
{
    (prefix, key)
}

/// Theorem 3a (Determinism / Purity):
/// Equal inputs always mint equal IDs.
pub proof fn theorem_mint_id_deterministic(p1: u64, k1: u64, p2: u64, k2: u64)
    requires
        p1 == p2,
        k1 == k2,
    ensures
        mint_id_spec(p1, k1) == mint_id_spec(p2, k2),
{
}

/// Theorem 3b (Key Injectivity & Joint Injectivity):
/// For any fixed prefix `p`, `mint_id(p, k1) == mint_id(p, k2) ==> k1 == k2`.
/// More generally, `mint_id` is jointly injective in `(prefix, key)`, so
/// distinct prefixes never collide either.
pub proof fn theorem_mint_id_injective(p1: u64, k1: u64, p2: u64, k2: u64)
    ensures
        mint_id_spec(p1, k1) == mint_id_spec(p1, k2) ==> k1 == k2,
        mint_id_spec(p1, k1) == mint_id_spec(p2, k2) ==> (p1 == p2 && k1 == k2),
        p1 != p2 ==> mint_id_spec(p1, k1) != mint_id_spec(p2, k2),
{
}

/// Sequence-based unambiguous ID minting: length-tagged concatenation
/// `[prefix.len()] ++ prefix ++ key` over arbitrary byte/symbol sequences.
/// Unlike raw concatenation `prefix + key` (where `("ab", "c")` collides with
/// `("a", "bc")`), length-tagging guarantees full joint injectivity.
pub open spec fn mint_id_seq(prefix: Seq<u64>, key: Seq<u64>) -> Seq<u64> {
    seq![prefix.len() as u64] + prefix + key
}

/// Theorem 3c (Sequence-Based Length-Tagged Injectivity):
/// For any prefixes fitting in `u64`, `mint_id_seq` is jointly injective in
/// `(prefix, key)` and in particular injective in `key` for fixed `prefix`.
pub proof fn theorem_mint_id_seq_injective(
    p1: Seq<u64>,
    k1: Seq<u64>,
    p2: Seq<u64>,
    k2: Seq<u64>,
)
    requires
        p1.len() <= u64::MAX,
        p2.len() <= u64::MAX,
        mint_id_seq(p1, k1) =~= mint_id_seq(p2, k2),
    ensures
        p1 =~= p2,
        k1 =~= k2,
{
    let s1 = mint_id_seq(p1, k1);
    let s2 = mint_id_seq(p2, k2);
    // Element 0 carries the prefix length.
    assert(s1[0] == s2[0]);
    assert(p1.len() == p2.len());
    // Slices [1 .. 1 + p1.len()] recover the prefixes.
    assert forall|i: int| 0 <= i < p1.len() implies p1[i] == p2[i] by {
        assert(s1[1 + i] == s2[1 + i]);
    };
    // Remaining suffixes recover the keys.
    assert(s1.len() == s2.len());
    assert(k1.len() == k2.len());
    assert forall|i: int| 0 <= i < k1.len() implies k1[i] == k2[i] by {
        assert(s1[1 + p1.len() + i] == s2[1 + p2.len() + i]);
    };
}

fn main() {}

} // verus!
