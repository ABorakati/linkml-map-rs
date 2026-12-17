//! Verus specification and machine-checked proof of LinkML-Map:
//!   1. Slot-derivation precedence: the branch order of upstream
//!      `ObjectTransformer._derive_slot`,
//!   2. Join / multi-table ambiguity: merging cells, the `_AMBIGUOUS` sentinel,
//!      and `populated_from` / `sources` resolution,
//!   3. Deterministic, injective ID minting (`mint_id`).
//!
//! Sections 1 and 2 are stated over the shared semantic model in
//! `crates/linkml-map-verified/src/model.rs`, included below as `model`. It is
//! the same file the Tier 1 kernels (`slot_precedence.rs` in that crate) state
//! their specs over, so these theorems and the kernel specs cannot disagree.
//! The model cites upstream (`reference/upstream-python/...`) for every rule.
//!
//! Upstream parity vs. the engine: in upstream `linkml-map` (case
//! `tests/differential/corpus/fa1c0134ade9`), `_resolve_sources` treats a merged
//! row's `_AMBIGUOUS` sentinel as an ordinary value, so a lone ambiguous source
//! leaks as the slot's value. `linkml-map-rs` raises the ambiguous-column error
//! instead. The model makes this a parameter, `model::AmbiguousSourcePolicy`;
//! the theorems below say which results hold under both policies and which
//! under the engine's only. With two or more candidates holding something, the
//! sentinel counts as one of them under both (`Multiple sources`, case
//! `5ff6e29dfc7e`).
//!
//! Run with:
//!     verus verification/verus/slot_precedence.rs

use vstd::prelude::*;

/// `model.rs` wraps its ghost items in `crate::verus_only!`; in this standalone
/// file that is always Verus.
#[macro_export]
macro_rules! verus_only {
    ($($tt:tt)*) => {
        ::vstd::prelude::verus! { $($tt)* }
    };
}

#[path = "../../crates/linkml-map-verified/src/model.rs"]
pub mod model;

use model::{
    AmbiguousSourcePolicy, Branch, BranchFlags, Cell, Context, DeriveError, Derived, SlotDerivation,
    derive_slot, dedup, engine_ambiguous_source_policy, flags_of, source_cells, spec_branch_order,
    spec_select_branch,
};

verus! {

// ============================================================================
// 1. Slot-Derivation Precedence
// ============================================================================

/// Theorem 1a (Exact Precedence Order): the branch taken is the first field set
/// in the order `value > unit_conversion > pivot_operation > expr >
/// populated_from > sources > class_derivations`, and the implicit same-name copy
/// when none is. Each line below is one rung of that ladder.
pub proof fn theorem_precedence_order(f: BranchFlags)
    ensures
        f.value ==> spec_select_branch(f) == Branch::Value,
        !f.value && f.unit_conversion ==> spec_select_branch(f) == Branch::UnitConversion,
        !f.value && !f.unit_conversion && f.pivot_operation ==> spec_select_branch(f) == Branch::PivotMelt,
        !f.value && !f.unit_conversion && !f.pivot_operation && f.expr ==> spec_select_branch(f)
            == Branch::Expr,
        !f.value && !f.unit_conversion && !f.pivot_operation && !f.expr && f.populated_from
            ==> spec_select_branch(f) == Branch::PopulatedFrom,
        !f.value && !f.unit_conversion && !f.pivot_operation && !f.expr && !f.populated_from
            && f.sources ==> spec_select_branch(f) == Branch::Sources,
        !f.value && !f.unit_conversion && !f.pivot_operation && !f.expr && !f.populated_from
            && !f.sources && f.class_derivations ==> spec_select_branch(f)
            == Branch::NestedClassDerivations,
        !f.value && !f.unit_conversion && !f.pivot_operation && !f.expr && !f.populated_from
            && !f.sources && !f.class_derivations ==> spec_select_branch(f) == Branch::ImplicitCopy,
{
    model::theorem_branch_is_first_set_field(f);
    model::lemma_branch_order_distinct();
    let o = spec_branch_order();
    assert(o[0] == Branch::Value && o[1] == Branch::UnitConversion && o[2] == Branch::PivotMelt);
    assert(o[3] == Branch::Expr && o[4] == Branch::PopulatedFrom && o[5] == Branch::Sources);
    assert(o[6] == Branch::NestedClassDerivations);
    assert(model::fires(f, o[0]) == f.value);
    assert(model::fires(f, o[1]) == f.unit_conversion);
    assert(model::fires(f, o[2]) == f.pivot_operation);
    assert(model::fires(f, o[3]) == f.expr);
    assert(model::fires(f, o[4]) == f.populated_from);
    assert(model::fires(f, o[5]) == f.sources);
    assert(model::fires(f, o[6]) == f.class_derivations);
}

/// Theorem 1b (Truthiness): an empty `expr`, `populated_from` or `sources` is
/// unset, as upstream's `elif slot_derivation.<field>:` tests make it. So
/// `expr: ""` never shadows `populated_from`.
pub proof fn theorem_empty_fields_are_unset<V>(sd: SlotDerivation<V>)
    ensures
        sd.expr == Some(Seq::<char>::empty()) ==> !flags_of(sd).expr,
        sd.populated_from == Some(Seq::<char>::empty()) ==> !flags_of(sd).populated_from,
        sd.sources.len() == 0 ==> !flags_of(sd).sources,
{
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

/// Theorem 2a (`populated_from` refuses the sentinel, under both policies):
/// a plain `populated_from` naming an `_AMBIGUOUS` column fails with the
/// ambiguous-column error.
pub proof fn theorem_populated_from_refuses_ambiguous<V>(
    sd: SlotDerivation<V>,
    ctx: Context<V>,
    policy: AmbiguousSourcePolicy,
)
    requires
        spec_select_branch(flags_of(sd)) == Branch::PopulatedFrom,
        !model::is_dotted(sd.populated_from->Some_0),
        (ctx.row)(sd.populated_from->Some_0) is Ambiguous,
    ensures
        derive_slot(sd, ctx, policy) == Derived::<V>::Error(
            DeriveError::AmbiguousColumn(sd.populated_from->Some_0),
        ),
{
}

/// Theorem 2b (No sentinel leakage in the engine): under the engine's policy no
/// branch ever yields the sentinel as a slot's value.
pub proof fn theorem_no_sentinel_leakage<V>(sd: SlotDerivation<V>, ctx: Context<V>)
    ensures
        derive_slot(sd, ctx, engine_ambiguous_source_policy()) != Derived::<V>::AmbiguousSentinel,
{
    model::theorem_engine_never_yields_the_sentinel(sd, ctx);
}

/// Theorem 2c (Multi-source conflict, under both policies): two distinct
/// candidate names holding something, the sentinel included, fail with
/// `Multiple sources` rather than picking one.
pub proof fn theorem_multi_source_conflict<V>(
    sd: SlotDerivation<V>,
    ctx: Context<V>,
    policy: AmbiguousSourcePolicy,
    i: int,
    j: int,
)
    requires
        spec_select_branch(flags_of(sd)) == Branch::Sources,
        i != j,
        model::present_at(source_cells(dedup(sd.sources), ctx), i),
        model::present_at(source_cells(dedup(sd.sources), ctx), j),
    ensures
        derive_slot(sd, ctx, policy) == Derived::<V>::Error(DeriveError::MultipleSources),
{
    model::lemma_pick_two_present(source_cells(dedup(sd.sources), ctx), i, j);
}

/// Theorem 2d (Single-source success): when exactly one candidate holds a
/// value and the source class has that slot, the slot is that value.
pub proof fn theorem_single_source_success<V>(
    sd: SlotDerivation<V>,
    ctx: Context<V>,
    policy: AmbiguousSourcePolicy,
    i: int,
    v: V,
)
    requires
        spec_select_branch(flags_of(sd)) == Branch::Sources,
        model::only_present_at(source_cells(dedup(sd.sources), ctx), i),
        source_cells(dedup(sd.sources), ctx)[i] == Cell::Value(v),
        (ctx.declares)(dedup(sd.sources)[i]),
    ensures
        derive_slot(sd, ctx, policy) == Derived::Value(v),
{
    model::lemma_pick_one(source_cells(dedup(sd.sources), ctx), i);
}

/// Theorem 2e (All missing gives null): with no candidate holding anything the
/// slot is null; `sources` never falls back to the slot's own name.
pub proof fn theorem_all_missing_is_null<V>(sd: SlotDerivation<V>, ctx: Context<V>, policy: AmbiguousSourcePolicy)
    requires
        spec_select_branch(flags_of(sd)) == Branch::Sources,
        forall|k: int|
            0 <= k < dedup(sd.sources).len() ==> (ctx.row)(#[trigger] dedup(sd.sources)[k]) is Missing,
    ensures
        derive_slot(sd, ctx, policy) == Derived::<V>::Null,
{
}

/// Theorem 2f (The divergence, exactly): upstream's and the engine's results
/// differ only on a lone ambiguous source of a slot the source class has.
pub proof fn theorem_divergence_is_exactly_the_lone_ambiguous_source<V>(sd: SlotDerivation<V>, ctx: Context<V>)
    ensures
        derive_slot(sd, ctx, model::upstream_ambiguous_source_policy()) != derive_slot(
            sd,
            ctx,
            engine_ambiguous_source_policy(),
        ) <==> model::lone_ambiguous_source(sd, ctx),
{
    model::theorem_policies_differ_only_on_a_lone_ambiguous_source(sd, ctx);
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
