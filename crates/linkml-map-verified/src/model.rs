//! Shared LinkML-Map semantic model, first slice: how upstream
//! `ObjectTransformer._derive_slot` chooses a branch for one slot derivation of
//! one class derivation, and which value that branch gives.
//!
//! This module is the one place these rules are written down. The Tier 1
//! kernel specs ([`crate::slot_precedence`]) state their `ensures` in terms of
//! it, and the Tier 2 file `verification/verus/slot_precedence.rs` includes this
//! file and states its precedence and `sources` theorems over it, so a kernel
//! spec and a spec theorem cannot silently disagree.
//!
//! Every rule cites the upstream line it comes from (`UPSTREAM:`), at the pinned
//! `v0.6.0` reference copy in `reference/upstream-python/`.
//!
//! # What is modelled
//!
//! * Branch selection: the `if / elif` chain of `_derive_slot`, written as "the
//!   first branch in upstream's order whose field is truthy" ([`spec_select_branch`]),
//!   with an executable twin ([`select_branch`]) that `linkml-map-core`'s tests run
//!   against the engine.
//! * Values of the `value`, `expr` (evaluation is an uninterpreted function),
//!   `populated_from` (plain names, with `missing_values` and `value_mappings`),
//!   `sources` and implicit same-name copy branches, before post-processing.
//! * The one deliberate divergence of `linkml-map-rs` from upstream in this
//!   slice, as a named parameter ([`AmbiguousSourcePolicy`]): upstream lets a lone
//!   `_AMBIGUOUS` source leak as the slot's value; the engine raises the
//!   ambiguous-column error (`tests/differential/corpus/fa1c0134ade9`).
//!
//! # What is not modelled yet
//!
//! Each of these gives [`Derived::NotModelled`] rather than a made-up value:
//! the `unit_conversion`, slot-level `pivot_operation` (melt) and nested
//! `class_derivations` branches (their place in the branch order *is*
//! modelled); dotted `populated_from` paths (joins, foreign keys, inline paths);
//! `expression_mappings`; `offset`. Also out of scope: the post-processing that
//! follows every branch (range mapping, cardinality and datatype coercion, enum
//! resolution, reshaping), `hide`, class-level `pivot_operation`, and the
//! dependence of `slot('name')` on the order of slot derivations beyond passing
//! the earlier results to the expression evaluator.
//!
//! The engine also has an `aggregation_operation` branch (between
//! `pivot_operation` and `expr`) that upstream `v0.6.0` `_derive_slot` does not
//! have; it is outside this model.

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// A branch of upstream `ObjectTransformer._derive_slot`. The order in which
/// upstream tries them is [`spec_branch_order`], not the declaration order here.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Branch {
    /// `if slot_derivation.value is not None:`, the constant.
    Value,
    /// `elif slot_derivation.unit_conversion:` (value not modelled).
    UnitConversion,
    /// `elif slot_derivation.pivot_operation:`, a melt (value not modelled).
    PivotMelt,
    /// `elif slot_derivation.expr:`.
    Expr,
    /// `elif slot_derivation.populated_from:`.
    PopulatedFrom,
    /// `elif slot_derivation.sources:`.
    Sources,
    /// `elif slot_derivation.class_derivations:` (value not modelled).
    NestedClassDerivations,
    /// The final `else:`, a copy of the source slot with the target slot's name.
    ImplicitCopy,
}

/// Which fields of a slot derivation upstream treats as set, by its own tests:
/// `value is not None`, and Python truthiness for the rest (an empty string or
/// list is unset).
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct BranchFlags {
    pub value: bool,
    pub unit_conversion: bool,
    pub pivot_operation: bool,
    pub expr: bool,
    pub populated_from: bool,
    pub sources: bool,
    pub class_derivations: bool,
}

crate::verus_only! {

// ============================================================================
// Branch selection
// ============================================================================

/// The order in which `_derive_slot` tests the fields of a slot derivation.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._derive_slot
// (reference/upstream-python/transformer/object_transformer.py, the `if` / `elif`
// chain from `if slot_derivation.value is not None:` to the final `else:`).
pub open spec fn spec_branch_order() -> Seq<Branch> {
    seq![
        Branch::Value,
        Branch::UnitConversion,
        Branch::PivotMelt,
        Branch::Expr,
        Branch::PopulatedFrom,
        Branch::Sources,
        Branch::NestedClassDerivations,
    ]
}

/// Whether branch `b`'s test succeeds. The final `else:` always does.
pub open spec fn fires(flags: BranchFlags, b: Branch) -> bool {
    match b {
        Branch::Value => flags.value,
        Branch::UnitConversion => flags.unit_conversion,
        Branch::PivotMelt => flags.pivot_operation,
        Branch::Expr => flags.expr,
        Branch::PopulatedFrom => flags.populated_from,
        Branch::Sources => flags.sources,
        Branch::NestedClassDerivations => flags.class_derivations,
        Branch::ImplicitCopy => true,
    }
}

/// The first branch of `order[i..]` that fires, else the `else:` arm.
pub open spec fn first_firing(flags: BranchFlags, order: Seq<Branch>, i: int) -> Branch
    decreases order.len() - i,
{
    if i < 0 || i >= order.len() {
        Branch::ImplicitCopy
    } else if fires(flags, order[i]) {
        order[i]
    } else {
        first_firing(flags, order, i + 1)
    }
}

/// The branch `_derive_slot` takes: the first in upstream's order whose field is
/// set. The choice depends only on the slot derivation, never on the row.
pub open spec fn spec_select_branch(flags: BranchFlags) -> Branch {
    first_firing(flags, spec_branch_order(), 0)
}

/// `first_firing` from `i` returns `order[k]` when `k` is the first index at or
/// after `i` whose branch fires.
pub proof fn lemma_first_firing_is_least(flags: BranchFlags, order: Seq<Branch>, i: int, k: int)
    requires
        0 <= i <= k < order.len(),
        fires(flags, order[k]),
        forall|j: int| i <= j < k ==> !fires(flags, #[trigger] order[j]),
    ensures
        first_firing(flags, order, i) == order[k],
    decreases k - i,
{
    if i < k {
        lemma_first_firing_is_least(flags, order, i + 1, k);
    }
}

/// `first_firing` from `i` is the `else:` arm when nothing at or after `i` fires.
pub proof fn lemma_first_firing_none(flags: BranchFlags, order: Seq<Branch>, i: int)
    requires
        0 <= i <= order.len(),
        forall|j: int| i <= j < order.len() ==> !fires(flags, #[trigger] order[j]),
    ensures
        first_firing(flags, order, i) == Branch::ImplicitCopy,
    decreases order.len() - i,
{
    if i < order.len() {
        lemma_first_firing_none(flags, order, i + 1);
    }
}

/// Theorem (first match): the branch taken is the earliest one in upstream's
/// order whose field is set; the `else:` arm exactly when none is.
pub proof fn theorem_branch_is_first_set_field(flags: BranchFlags)
    ensures
        forall|k: int|
            0 <= k < spec_branch_order().len() ==> (spec_select_branch(flags)
                == #[trigger] spec_branch_order()[k] <==> fires(flags, spec_branch_order()[k])
                && forall|j: int| 0 <= j < k ==> !fires(flags, #[trigger] spec_branch_order()[j])),
        spec_select_branch(flags) == Branch::ImplicitCopy <==> forall|j: int|
            0 <= j < spec_branch_order().len() ==> !fires(flags, #[trigger] spec_branch_order()[j]),
{
    let order = spec_branch_order();
    lemma_branch_order_distinct();
    let picked = spec_select_branch(flags);
    if exists|k: int| 0 <= k < order.len() && fires(flags, #[trigger] order[k]) {
        let k0 = choose|k: int| 0 <= k < order.len() && fires(flags, #[trigger] order[k]);
        lemma_least_firing_exists(flags, order, k0);
        let m = choose|m: int|
            0 <= m <= k0 && fires(flags, #[trigger] order[m]) && forall|j: int|
                0 <= j < m ==> !fires(flags, #[trigger] order[j]);
        lemma_first_firing_is_least(flags, order, 0, m);
        assert(picked == order[m]);
        assert forall|k: int| 0 <= k < order.len() implies (picked == #[trigger] order[k] <==> fires(
            flags,
            order[k],
        ) && forall|j: int| 0 <= j < k ==> !fires(flags, #[trigger] order[j])) by {
            if picked == order[k] {
                assert(k == m);
            }
            if fires(flags, order[k]) && forall|j: int| 0 <= j < k ==> !fires(flags, #[trigger] order[j]) {
                assert(!(m < k));
                assert(!(k < m));
            }
        }
    } else {
        lemma_first_firing_none(flags, order, 0);
    }
}

proof fn lemma_least_firing_exists(flags: BranchFlags, order: Seq<Branch>, k: int)
    requires
        0 <= k < order.len(),
        fires(flags, order[k]),
    ensures
        exists|m: int|
            0 <= m <= k && fires(flags, #[trigger] order[m]) && forall|j: int|
                0 <= j < m ==> !fires(flags, #[trigger] order[j]),
    decreases k,
{
    if exists|j: int| 0 <= j < k && fires(flags, #[trigger] order[j]) {
        let j = choose|j: int| 0 <= j < k && fires(flags, #[trigger] order[j]);
        lemma_least_firing_exists(flags, order, j);
    } else {
        assert(forall|j: int| 0 <= j < k ==> !fires(flags, #[trigger] order[j]));
    }
}

/// Each branch appears once in upstream's order, and the `else:` arm not at all.
pub proof fn lemma_branch_order_distinct()
    ensures
        forall|i: int, j: int|
            0 <= i < spec_branch_order().len() && 0 <= j < spec_branch_order().len() && i != j
                ==> #[trigger] spec_branch_order()[i] != #[trigger] spec_branch_order()[j],
        forall|i: int|
            0 <= i < spec_branch_order().len() ==> #[trigger] spec_branch_order()[i]
                != Branch::ImplicitCopy,
        spec_branch_order().len() == 7,
{
    let o = spec_branch_order();
    assert(o[0] == Branch::Value);
    assert(o[1] == Branch::UnitConversion);
    assert(o[2] == Branch::PivotMelt);
    assert(o[3] == Branch::Expr);
    assert(o[4] == Branch::PopulatedFrom);
    assert(o[5] == Branch::Sources);
    assert(o[6] == Branch::NestedClassDerivations);
}

// ============================================================================
// Values
// ============================================================================

/// A slot or column name.
pub type Name = Seq<char>;

/// What `source_obj.get(name)` gives for a row.
pub enum Cell<V> {
    /// The key is absent or holds `None`.
    Missing,
    /// A value other than `None`.
    Value(V),
    /// The merged-row sentinel `_AMBIGUOUS`: a column both a parent and a joined
    /// table have.
    // UPSTREAM: transformer/object_transformer.py::_AmbiguousType and
    // ObjectTransformer._merge_rows (reference/upstream-python/transformer/object_transformer.py)
    Ambiguous,
}

/// Everything a slot's derivation may read besides the slot derivation itself.
#[verifier::reject_recursive_types(V)]
pub struct Context<V> {
    /// `context.source_obj.get(name)`.
    pub row: spec_fn(Name) -> Cell<V>,
    /// Whether `context.sv.induced_slot(name, context.source_type)` succeeds, that
    /// is, the source class has the slot (otherwise upstream raises `ValueError`).
    pub declares: spec_fn(Name) -> bool,
    /// Python's `str(v)`, the key of `missing_values` and `value_mappings`.
    pub py_str: spec_fn(V) -> Seq<char>,
    /// The target slots derived so far (`tgt_attrs`), read by `slot('name')`.
    pub derived_so_far: spec_fn(Name) -> Option<V>,
}

/// The parts of upstream `SlotDerivation` this slice reads.
// UPSTREAM: datamodel/transformer_model.py::SlotDerivation
// (reference/upstream-python/datamodel/transformer_model.py)
pub struct SlotDerivation<V> {
    pub name: Name,
    pub value: Option<V>,
    pub unit_conversion: bool,
    pub pivot_operation: bool,
    pub expr: Option<Seq<char>>,
    pub populated_from: Option<Name>,
    pub sources: Seq<Name>,
    pub class_derivations: bool,
    /// `{str(mv) for mv in slot_derivation.missing_values}`.
    pub missing_values: Set<Seq<char>>,
    /// `value_mappings`: key to `KeyVal.value` (which may be `None`).
    pub value_mappings: Map<Seq<char>, Option<V>>,
    /// Whether `expression_mappings` is non-empty (its contents are not modelled).
    pub expression_mappings: bool,
    /// Whether `offset` is set (its arithmetic is not modelled).
    pub offset: bool,
}

/// A slot derivation with only its name, as `SlotDerivation(name=...)`.
pub open spec fn bare<V>(name: Name) -> SlotDerivation<V> {
    SlotDerivation {
        name,
        value: None,
        unit_conversion: false,
        pivot_operation: false,
        expr: None,
        populated_from: None,
        sources: Seq::empty(),
        class_derivations: false,
        missing_values: Set::empty(),
        value_mappings: Map::empty(),
        expression_mappings: false,
        offset: false,
    }
}

/// Python truthiness of an optional string: set and non-empty.
pub open spec fn truthy_str(s: Option<Seq<char>>) -> bool {
    s is Some && s->Some_0.len() > 0
}

/// The fields `_derive_slot` tests, as it tests them.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._derive_slot
// (`value is not None`, then `elif slot_derivation.<field>:` truthiness)
pub open spec fn flags_of<V>(sd: SlotDerivation<V>) -> BranchFlags {
    BranchFlags {
        value: sd.value is Some,
        unit_conversion: sd.unit_conversion,
        pivot_operation: sd.pivot_operation,
        expr: truthy_str(sd.expr),
        populated_from: truthy_str(sd.populated_from),
        sources: sd.sources.len() > 0,
        class_derivations: sd.class_derivations,
    }
}

/// The deliberate divergence of `linkml-map-rs` in this slice, as a parameter.
///
/// When exactly one name in `sources` has a non-`None` cell and that cell is
/// `_AMBIGUOUS`, upstream `_resolve_sources` returns the sentinel as the slot's
/// value (YAML writes `!!python/object/apply:..._AmbiguousType []`, JSON raises
/// `TypeError`, CSV / TSV write `<AMBIGUOUS>`). The engine raises the
/// ambiguous-column error that `populated_from` and the implicit copy raise.
/// See `tests/differential/corpus/fa1c0134ade9/expected_divergence.md`.
pub enum AmbiguousSourcePolicy {
    /// Upstream `v0.6.0`: the sentinel becomes the value.
    LeakSentinel,
    /// `linkml-map-rs`: `Column '<name>' is ambiguous ...`.
    RaiseAmbiguousColumn,
}

/// The policy of upstream `linkml-map` at the pinned tag.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._resolve_sources
// (no `_AMBIGUOUS` check; `vmap` keeps the sentinel because it `is not None`)
pub open spec fn upstream_ambiguous_source_policy() -> AmbiguousSourcePolicy {
    AmbiguousSourcePolicy::LeakSentinel
}

/// The policy of `linkml-map-core` (`engine/sources.rs`, PARITY note).
pub open spec fn engine_ambiguous_source_policy() -> AmbiguousSourcePolicy {
    AmbiguousSourcePolicy::RaiseAmbiguousColumn
}

/// Why a derivation fails.
pub enum DeriveError {
    /// `Column '<name>' is ambiguous ...` (`_raise_ambiguous_column`).
    AmbiguousColumn(Name),
    /// `No such slot <name> ...` from `induced_slot`.
    NoSuchSlot(Name),
    /// `Multiple sources for <slot>: {...}`.
    MultipleSources,
    /// The expression evaluator raised.
    Expr,
}

/// The value `_derive_slot` computes before post-processing.
pub enum Derived<V> {
    Value(V),
    /// `None`: the slot is null.
    Null,
    /// Upstream's `_AMBIGUOUS` sentinel as the slot's value.
    AmbiguousSentinel,
    Error(DeriveError),
    /// A branch or field this slice does not model.
    NotModelled,
}

/// What evaluating an expression gives. It has no sentinel: the evaluator's
/// bindings raise for an ambiguous column rather than return it.
// UPSTREAM: transformer/object_transformer.py::Bindings (the `_AMBIGUOUS` check on
// a name lookup) and ObjectTransformer._eval_expr
pub enum ExprOutcome<V> {
    Value(V),
    Null,
    Error,
}

/// Expression evaluation (`simpleeval`, with the `asteval` fallback), left
/// uninterpreted: the model says when an expression is evaluated and what
/// becomes of its result, not what it computes.
pub uninterp spec fn eval_expr<V>(expr: Seq<char>, ctx: Context<V>) -> ExprOutcome<V>;

pub open spec fn from_expr<V>(o: ExprOutcome<V>) -> Derived<V> {
    match o {
        ExprOutcome::Value(v) => Derived::Value(v),
        ExprOutcome::Null => Derived::Null,
        ExprOutcome::Error => Derived::Error(DeriveError::Expr),
    }
}

/// A declared missing-value code reads as `None`.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._nullify_missing_values
// (`str(value) in {str(mv) for mv in slot_derivation.missing_values}`)
pub open spec fn nullify_missing<V>(sd: SlotDerivation<V>, ctx: Context<V>, v: V) -> Option<V> {
    if sd.missing_values.contains((ctx.py_str)(v)) {
        None
    } else {
        Some(v)
    }
}

pub open spec fn has_value_mappings<V>(sd: SlotDerivation<V>) -> bool {
    exists|k: Seq<char>| sd.value_mappings.contains_key(k)
}

/// `_apply_mappings` on a non-`None` value: a `value_mappings` hit on `str(v)`
/// gives the mapped value; a miss falls to `expression_mappings` (not
/// modelled) and, failing that, gives `None`. An unmapped value is dropped, not
/// passed through.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._apply_mappings
pub open spec fn apply_mappings<V>(sd: SlotDerivation<V>, ctx: Context<V>, v: V) -> Derived<V> {
    let key = (ctx.py_str)(v);
    if sd.value_mappings.contains_key(key) {
        match sd.value_mappings[key] {
            Some(w) => Derived::Value(w),
            None => Derived::Null,
        }
    } else if sd.expression_mappings {
        Derived::NotModelled
    } else {
        Derived::Null
    }
}

/// What the `populated_from` branch does with the value it read: nullify
/// missing-value codes, then map when a mapping table is set, then offset.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._derive_slot
// (the lines after `_resolve_fk_or_literal` in the `populated_from` arm)
pub open spec fn after_populated_from_read<V>(sd: SlotDerivation<V>, ctx: Context<V>, v: V) -> Derived<V> {
    match nullify_missing(sd, ctx, v) {
        None => Derived::Null,
        Some(v) => {
            let mapped = if has_value_mappings(sd) || sd.expression_mappings {
                apply_mappings(sd, ctx, v)
            } else {
                Derived::Value(v)
            };
            if sd.offset && mapped is Value {
                Derived::NotModelled
            } else {
                mapped
            }
        },
    }
}

/// Whether a name contains `.`, which sends `populated_from` to the join /
/// foreign-key / inline-path resolution this slice does not model.
pub open spec fn is_dotted(n: Name) -> bool {
    n.contains('.')
}

/// The `populated_from` branch for a plain name: read the column, refuse the
/// sentinel, then require the source class to have the slot.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._resolve_fk_or_literal
// (`v = context.source_obj.get(populated_from, None)`, `if v is _AMBIGUOUS: _raise_ambiguous_column`,
// then `context.sv.induced_slot(populated_from, context.source_type)`)
pub open spec fn derive_populated_from<V>(sd: SlotDerivation<V>, ctx: Context<V>) -> Derived<V> {
    let pf = sd.populated_from->Some_0;
    if is_dotted(pf) {
        Derived::NotModelled
    } else {
        match (ctx.row)(pf) {
            Cell::Ambiguous => Derived::Error(DeriveError::AmbiguousColumn(pf)),
            Cell::Missing => if (ctx.declares)(pf) {
                Derived::Null
            } else {
                Derived::Error(DeriveError::NoSuchSlot(pf))
            },
            Cell::Value(v) => if (ctx.declares)(pf) {
                after_populated_from_read(sd, ctx, v)
            } else {
                Derived::Error(DeriveError::NoSuchSlot(pf))
            },
        }
    }
}

/// The implicit same-name copy: require the slot, read it, refuse the
/// sentinel, nullify missing-value codes. No mapping, no offset. When the row
/// has no value under the name the slot is null: upstream has no "omit" branch.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._derive_slot (final `else:`:
// `induced_slot(slot_derivation.name, ...)` first, then `source_obj.get(...)`,
// `if v is _AMBIGUOUS`, `_nullify_missing_values`)
pub open spec fn derive_implicit_copy<V>(sd: SlotDerivation<V>, ctx: Context<V>) -> Derived<V> {
    if !(ctx.declares)(sd.name) {
        Derived::Error(DeriveError::NoSuchSlot(sd.name))
    } else {
        match (ctx.row)(sd.name) {
            Cell::Ambiguous => Derived::Error(DeriveError::AmbiguousColumn(sd.name)),
            Cell::Missing => Derived::Null,
            Cell::Value(v) => match nullify_missing(sd, ctx, v) {
                Some(v) => Derived::Value(v),
                None => Derived::Null,
            },
        }
    }
}

// ---------------------------------------------------------------------------
// `sources`
// ---------------------------------------------------------------------------

/// `sources` with repeats removed, keeping first occurrences: the key order of
/// the dict `{s: ... for s in slot_derivation.sources}`.
pub open spec fn dedup(s: Seq<Name>) -> Seq<Name>
    decreases s.len(),
{
    if s.len() == 0 {
        s
    } else {
        let d = dedup(s.drop_last());
        if d.contains(s.last()) {
            d
        } else {
            d.push(s.last())
        }
    }
}

pub open spec fn present_at<V>(cells: Seq<Cell<V>>, i: int) -> bool {
    0 <= i < cells.len() && !(cells[i] is Missing)
}

/// Cell `i` is the only one that is not `Missing`.
pub open spec fn only_present_at<V>(cells: Seq<Cell<V>>, i: int) -> bool {
    present_at(cells, i) && forall|j: int| 0 <= j < cells.len() && j != i ==> cells[j] is Missing
}

/// How many of the candidate cells hold something: none, exactly one, or more.
pub enum Pick {
    NoneFound,
    One(int),
    Multiple,
}

/// `len(vmap)` after `vmap = {k: v for k, v in vmap.items() if v is not None}`:
/// the sentinel is not `None`, so it counts.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._resolve_sources
pub open spec fn pick<V>(cells: Seq<Cell<V>>) -> Pick {
    if forall|i: int| 0 <= i < cells.len() ==> cells[i] is Missing {
        Pick::NoneFound
    } else if exists|i: int| only_present_at(cells, i) {
        Pick::One(choose|i: int| only_present_at(cells, i))
    } else {
        Pick::Multiple
    }
}

/// The outcome of `_resolve_sources` over the (deduplicated) candidate cells,
/// by index.
pub enum SourcesResolution {
    /// No candidate holds a value: the slot is null.
    Absent,
    /// The one candidate holding a value.
    Selected(int),
    /// The one candidate is `_AMBIGUOUS` and the policy raises.
    AmbiguousError(int),
    /// The one candidate is `_AMBIGUOUS` and the policy lets it through.
    SentinelLeak(int),
    /// Two or more candidates hold something (the sentinel included).
    Multiple,
}

pub open spec fn resolve_source_cells<V>(cells: Seq<Cell<V>>, policy: AmbiguousSourcePolicy) -> SourcesResolution {
    match pick(cells) {
        Pick::NoneFound => SourcesResolution::Absent,
        Pick::Multiple => SourcesResolution::Multiple,
        Pick::One(i) => if cells[i] is Ambiguous {
            match policy {
                AmbiguousSourcePolicy::LeakSentinel => SourcesResolution::SentinelLeak(i),
                AmbiguousSourcePolicy::RaiseAmbiguousColumn => SourcesResolution::AmbiguousError(i),
            }
        } else {
            SourcesResolution::Selected(i)
        },
    }
}

pub open spec fn source_cells<V>(names: Seq<Name>, ctx: Context<V>) -> Seq<Cell<V>> {
    names.map_values(|n: Name| (ctx.row)(n))
}

/// The `sources` branch: no `missing_values`, mapping or offset (only the
/// post-processing, not modelled, follows). With exactly one candidate,
/// upstream calls `induced_slot` on it before returning, whatever the policy.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._resolve_sources
pub open spec fn derive_sources<V>(sd: SlotDerivation<V>, ctx: Context<V>, policy: AmbiguousSourcePolicy) -> Derived<V> {
    let names = dedup(sd.sources);
    let cells = source_cells(names, ctx);
    match resolve_source_cells(cells, policy) {
        SourcesResolution::Absent => Derived::Null,
        SourcesResolution::Multiple => Derived::Error(DeriveError::MultipleSources),
        SourcesResolution::Selected(i) => if !(ctx.declares)(names[i]) {
            Derived::Error(DeriveError::NoSuchSlot(names[i]))
        } else {
            match cells[i] {
                Cell::Value(v) => Derived::Value(v),
                _ => Derived::Null,
            }
        },
        SourcesResolution::AmbiguousError(i) => if !(ctx.declares)(names[i]) {
            Derived::Error(DeriveError::NoSuchSlot(names[i]))
        } else {
            Derived::Error(DeriveError::AmbiguousColumn(names[i]))
        },
        SourcesResolution::SentinelLeak(i) => if !(ctx.declares)(names[i]) {
            Derived::Error(DeriveError::NoSuchSlot(names[i]))
        } else {
            Derived::AmbiguousSentinel
        },
    }
}

// ---------------------------------------------------------------------------
// `_derive_slot`
// ---------------------------------------------------------------------------

/// The value upstream `_derive_slot` (or, with
/// [`engine_ambiguous_source_policy`], the engine) computes for one slot
/// derivation, before post-processing.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._derive_slot
pub open spec fn derive_slot<V>(sd: SlotDerivation<V>, ctx: Context<V>, policy: AmbiguousSourcePolicy) -> Derived<V> {
    match spec_select_branch(flags_of(sd)) {
        Branch::Value => Derived::Value(sd.value->Some_0),
        Branch::Expr => from_expr(eval_expr(sd.expr->Some_0, ctx)),
        Branch::PopulatedFrom => derive_populated_from(sd, ctx),
        Branch::Sources => derive_sources(sd, ctx, policy),
        Branch::ImplicitCopy => derive_implicit_copy(sd, ctx),
        Branch::UnitConversion | Branch::PivotMelt | Branch::NestedClassDerivations => Derived::NotModelled,
    }
}

// ============================================================================
// Lemmas about `pick` (used by the kernel proof in `slot_precedence.rs`)
// ============================================================================

/// The one candidate is the one `pick` names.
pub proof fn lemma_pick_one<V>(cells: Seq<Cell<V>>, i: int)
    requires
        only_present_at(cells, i),
    ensures
        pick(cells) == Pick::One(i),
{
    assert(!(cells[i] is Missing));
    let c = choose|c: int| only_present_at(cells, c);
    if c != i {
        assert(cells[i] is Missing);
    }
}

/// Two candidates holding something make `Multiple`, sentinel or not.
pub proof fn lemma_pick_two_present<V>(cells: Seq<Cell<V>>, i: int, j: int)
    requires
        present_at(cells, i),
        present_at(cells, j),
        i != j,
    ensures
        pick(cells) == Pick::Multiple,
{
    assert(!(cells[i] is Missing));
    assert forall|k: int| !only_present_at(cells, k) by {
        if only_present_at(cells, k) {
            if k == i {
                assert(cells[j] is Missing);
            } else {
                assert(cells[i] is Missing);
            }
        }
    }
}

/// `Multiple` exactly when two distinct candidates hold something.
pub proof fn theorem_pick_multiple_iff_two_present<V>(cells: Seq<Cell<V>>)
    ensures
        pick(cells) == Pick::Multiple <==> exists|i: int, j: int|
            i != j && present_at(cells, i) && present_at(cells, j),
{
    if exists|i: int, j: int| i != j && present_at(cells, i) && present_at(cells, j) {
        let (i, j) = choose|i: int, j: int| i != j && present_at(cells, i) && present_at(cells, j);
        lemma_pick_two_present(cells, i, j);
    } else if pick(cells) == Pick::Multiple {
        let i = choose|i: int| 0 <= i < cells.len() && !(cells[i] is Missing);
        assert(present_at(cells, i));
        assert forall|j: int| 0 <= j < cells.len() && j != i implies cells[j] is Missing by {
            if !(cells[j] is Missing) {
                assert(present_at(cells, j));
            }
        }
        assert(only_present_at(cells, i));
    }
}

// ============================================================================
// Theorems about the model
// ============================================================================

/// A constant wins: whatever else the slot derivation sets and whatever the
/// row holds, a `value` is the slot's value.
pub proof fn theorem_value_wins<V>(sd: SlotDerivation<V>, ctx: Context<V>, policy: AmbiguousSourcePolicy)
    requires
        sd.value is Some,
    ensures
        derive_slot(sd, ctx, policy) == Derived::Value(sd.value->Some_0),
{
    lemma_branch_order_distinct();
    lemma_first_firing_is_least(flags_of(sd), spec_branch_order(), 0, 0);
}

/// The branch depends on the slot derivation alone: once `populated_from`
/// is chosen, the slot reads only that column. In particular an absent
/// `populated_from` column gives null; it does not fall through to `sources`
/// or to the same-name column.
pub proof fn theorem_populated_from_reads_only_its_column<V>(
    sd: SlotDerivation<V>,
    ctx1: Context<V>,
    ctx2: Context<V>,
    p1: AmbiguousSourcePolicy,
    p2: AmbiguousSourcePolicy,
)
    requires
        spec_select_branch(flags_of(sd)) == Branch::PopulatedFrom,
        (ctx1.row)(sd.populated_from->Some_0) == (ctx2.row)(sd.populated_from->Some_0),
        (ctx1.declares)(sd.populated_from->Some_0) == (ctx2.declares)(sd.populated_from->Some_0),
        ctx1.py_str == ctx2.py_str,
    ensures
        derive_slot(sd, ctx1, p1) == derive_slot(sd, ctx2, p2),
{
}

/// The `sources` branch is taken, exactly one candidate holds something, it is
/// the sentinel, and the source class has that slot.
pub open spec fn lone_ambiguous_source<V>(sd: SlotDerivation<V>, ctx: Context<V>) -> bool {
    let names = dedup(sd.sources);
    let cells = source_cells(names, ctx);
    &&& spec_select_branch(flags_of(sd)) == Branch::Sources
    &&& pick(cells) is One
    &&& cells[pick(cells)->One_0] is Ambiguous
    &&& (ctx.declares)(names[pick(cells)->One_0])
}

/// The ambiguity policy matters only on a [`lone_ambiguous_source`]: everywhere
/// else upstream and the engine agree; there upstream leaks the sentinel and the
/// engine raises the ambiguous-column error.
pub proof fn theorem_policies_differ_only_on_a_lone_ambiguous_source<V>(sd: SlotDerivation<V>, ctx: Context<V>)
    ensures
        derive_slot(sd, ctx, upstream_ambiguous_source_policy()) != derive_slot(
            sd,
            ctx,
            engine_ambiguous_source_policy(),
        ) <==> lone_ambiguous_source(sd, ctx),
        lone_ambiguous_source(sd, ctx) ==> derive_slot(sd, ctx, upstream_ambiguous_source_policy())
            == Derived::<V>::AmbiguousSentinel,
        lone_ambiguous_source(sd, ctx) ==> derive_slot(sd, ctx, engine_ambiguous_source_policy())
            == Derived::<V>::Error(
            DeriveError::AmbiguousColumn(dedup(sd.sources)[pick(source_cells(dedup(sd.sources), ctx))->One_0]),
        ),
{
}

/// Under the engine's policy the sentinel is never a slot's value, for any
/// slot derivation and any row.
pub proof fn theorem_engine_never_yields_the_sentinel<V>(sd: SlotDerivation<V>, ctx: Context<V>)
    ensures
        derive_slot(sd, ctx, engine_ambiguous_source_policy()) != Derived::<V>::AmbiguousSentinel,
{
}

/// The implicit copy of a column the row lacks is null (what the kernel's
/// `classify_slot_strategy` calls `Omit`).
pub proof fn theorem_implicit_copy_of_an_absent_column_is_null<V>(
    sd: SlotDerivation<V>,
    ctx: Context<V>,
    policy: AmbiguousSourcePolicy,
)
    requires
        spec_select_branch(flags_of(sd)) == Branch::ImplicitCopy,
        (ctx.declares)(sd.name),
        (ctx.row)(sd.name) is Missing,
    ensures
        derive_slot(sd, ctx, policy) == Derived::<V>::Null,
{
}

/// `dedup` keeps exactly the names of its input.
pub proof fn lemma_dedup_contains(s: Seq<Name>, x: Name)
    ensures
        dedup(s).contains(x) <==> s.contains(x),
    decreases s.len(),
{
    if s.len() > 0 {
        let d = dedup(s.drop_last());
        lemma_dedup_contains(s.drop_last(), x);
        lemma_dedup_contains(s.drop_last(), s.last());
        if s.contains(x) {
            let k = choose|k: int| 0 <= k < s.len() && s[k] == x;
            if k < s.len() - 1 {
                assert(s.drop_last()[k] == x);
            }
        }
        if s.drop_last().contains(x) {
            let k = choose|k: int| 0 <= k < s.drop_last().len() && s.drop_last()[k] == x;
            assert(s[k] == x);
        }
        if !d.contains(s.last()) {
            assert(d.push(s.last())[d.len() as int] == s.last());
            if d.contains(x) {
                let k = choose|k: int| 0 <= k < d.len() && d[k] == x;
                assert(d.push(s.last())[k] == x);
            }
            if d.push(s.last()).contains(x) && x != s.last() {
                let k = choose|k: int| 0 <= k < d.len() + 1 && d.push(s.last())[k] == x;
                assert(d[k] == x);
            }
        }
    }
}

/// Naming a source twice changes nothing: `sources` behaves as a set of
/// names, as upstream's dict comprehension does.
pub proof fn theorem_repeated_source_is_ignored<V>(
    sd: SlotDerivation<V>,
    ctx: Context<V>,
    policy: AmbiguousSourcePolicy,
    k: int,
)
    requires
        0 <= k < sd.sources.len(),
    ensures
        derive_slot(SlotDerivation { sources: sd.sources.push(sd.sources[k]), ..sd }, ctx, policy)
            == derive_slot(sd, ctx, policy),
{
    let s = sd.sources;
    let s2 = s.push(s[k]);
    assert(s2.drop_last() =~= s);
    assert(s.contains(s[k]));
    lemma_dedup_contains(s, s[k]);
    assert(dedup(s2) == dedup(s));
    let sd2 = SlotDerivation { sources: s2, ..sd };
    assert(flags_of(sd2) == flags_of(sd));
}

// ============================================================================
// Examples from upstream behaviour (concrete inputs)
// ============================================================================

pub open spec fn n_name() -> Name {
    seq!['n', 'a', 'm', 'e']
}

pub open spec fn n_onick() -> Name {
    seq!['o', 'n', 'i', 'c', 'k']
}

pub open spec fn n_label() -> Name {
    seq!['l', 'a', 'b', 'e', 'l']
}

pub open spec fn n_alias() -> Name {
    seq!['a', 'l', 'i', 'a', 's']
}

pub open spec fn s(c: char) -> Seq<char> {
    seq![c]
}

/// A context over string values (`str(v)` is `v`) whose source class declares
/// every name and which has derived nothing yet.
pub open spec fn string_ctx(row: spec_fn(Name) -> Cell<Seq<char>>) -> Context<Seq<char>> {
    Context {
        row,
        declares: |n: Name| true,
        py_str: |v: Seq<char>| v,
        derived_so_far: |n: Name| None,
    }
}

proof fn lemma_example_names_distinct()
    ensures
        n_name() != n_onick(),
        n_name() != n_label(),
        n_name() != n_alias(),
        n_onick() != n_label(),
        n_alias() != n_label(),
{
    assert(n_name()[0] != n_onick()[0]);
    assert(n_name()[0] != n_label()[0]);
    assert(n_name()[0] != n_alias()[0]);
    assert(n_onick()[0] != n_label()[0]);
    assert(n_alias()[0] != n_label()[0]);
}

proof fn lemma_dedup_one(a: Name)
    ensures
        dedup(seq![a]) == seq![a],
{
    assert(seq![a].drop_last() =~= Seq::<Name>::empty());
    assert(dedup(Seq::<Name>::empty()) == Seq::<Name>::empty());
    assert(!Seq::<Name>::empty().contains(a));
    assert(Seq::<Name>::empty().push(a) =~= seq![a]);
}

proof fn lemma_dedup_two(a: Name, b: Name)
    requires
        a != b,
    ensures
        dedup(seq![a, b]) == seq![a, b],
{
    lemma_dedup_one(a);
    assert(seq![a, b].drop_last() =~= seq![a]);
    assert(!seq![a].contains(b)) by {
        if seq![a].contains(b) {
            let k = choose|k: int| 0 <= k < 1 && seq![a][k] == b;
        }
    }
    assert(seq![a].push(b) =~= seq![a, b]);
}

/// Corpus case `fa1c0134ade9`: `label: {sources: [name]}` in a nested class
/// derivation joined to a table that also has `name`, so `name` is `_AMBIGUOUS`.
/// Upstream writes the sentinel; the engine raises `Column 'name' is ambiguous`.
pub proof fn example_lone_ambiguous_source_fa1c0134ade9() {
    let sd = SlotDerivation { sources: seq![n_name()], ..bare::<Seq<char>>(n_label()) };
    let ctx = string_ctx(|n: Name| if n == n_name() { Cell::Ambiguous } else { Cell::Missing });
    lemma_branch_order_distinct();
    lemma_first_firing_is_least(flags_of(sd), spec_branch_order(), 0, 5);
    lemma_dedup_one(n_name());
    let cells = source_cells(dedup(sd.sources), ctx);
    lemma_pick_one(cells, 0);
    assert(derive_slot(sd, ctx, upstream_ambiguous_source_policy()) == Derived::<Seq<char>>::AmbiguousSentinel);
    assert(derive_slot(sd, ctx, engine_ambiguous_source_policy()) == Derived::<Seq<char>>::Error(
        DeriveError::AmbiguousColumn(n_name()),
    ));
}

/// Corpus case `5ff6e29dfc7e`: `label: {sources: [name, onick]}` with `name`
/// ambiguous and `onick` set. The sentinel counts as a value, so both upstream
/// and the engine raise `Multiple sources for label`.
pub proof fn example_ambiguous_and_present_sources_5ff6e29dfc7e() {
    let sd = SlotDerivation { sources: seq![n_name(), n_onick()], ..bare::<Seq<char>>(n_label()) };
    let ctx = string_ctx(
        |n: Name|
            if n == n_name() {
                Cell::Ambiguous
            } else if n == n_onick() {
                Cell::Value(s('o'))
            } else {
                Cell::Missing
            },
    );
    lemma_example_names_distinct();
    lemma_branch_order_distinct();
    lemma_first_firing_is_least(flags_of(sd), spec_branch_order(), 0, 5);
    lemma_dedup_two(n_name(), n_onick());
    let cells = source_cells(dedup(sd.sources), ctx);
    lemma_pick_two_present(cells, 0, 1);
    assert(derive_slot(sd, ctx, upstream_ambiguous_source_policy()) == Derived::<Seq<char>>::Error(
        DeriveError::MultipleSources,
    ));
    assert(derive_slot(sd, ctx, engine_ambiguous_source_policy()) == Derived::<Seq<char>>::Error(
        DeriveError::MultipleSources,
    ));
}

/// `{populated_from: name, sources: [alias]}` on a row with `alias` but no
/// `name`: the slot is null. `populated_from` is chosen from the specification,
/// so the absent column does not fall through to `sources`.
pub proof fn example_populated_from_does_not_fall_through() {
    let sd = SlotDerivation {
        populated_from: Some(n_name()),
        sources: seq![n_alias()],
        ..bare::<Seq<char>>(n_label())
    };
    let ctx = string_ctx(|n: Name| if n == n_alias() { Cell::Value(s('a')) } else { Cell::Missing });
    lemma_example_names_distinct();
    lemma_branch_order_distinct();
    lemma_first_firing_is_least(flags_of(sd), spec_branch_order(), 0, 4);
    assert(!is_dotted(n_name()));
    assert(derive_slot(sd, ctx, engine_ambiguous_source_policy()) == Derived::<Seq<char>>::Null);
}

/// `{expr: "", populated_from: name}`: `elif slot_derivation.expr:` treats the
/// empty string as unset, so the slot reads `name` (engine PARITY note in
/// `engine/mod.rs::derive_slot`).
pub proof fn example_empty_expr_is_unset() {
    let sd = SlotDerivation {
        expr: Some(Seq::empty()),
        populated_from: Some(n_name()),
        ..bare::<Seq<char>>(n_label())
    };
    let ctx = string_ctx(|n: Name| if n == n_name() { Cell::Value(s('n')) } else { Cell::Missing });
    lemma_branch_order_distinct();
    lemma_first_firing_is_least(flags_of(sd), spec_branch_order(), 0, 4);
    assert(!is_dotted(n_name()));
    assert(!has_value_mappings(sd));
    assert(derive_slot(sd, ctx, engine_ambiguous_source_policy()) == Derived::Value(s('n')));
}

/// `value_mappings: {M: {value: male}}` on `populated_from: name`: `M` maps to
/// `male`, and an unmapped `X` becomes null rather than passing through.
pub proof fn example_value_mappings_hit_and_miss() {
    let male = seq!['m', 'a', 'l', 'e'];
    let sd = SlotDerivation {
        populated_from: Some(n_name()),
        value_mappings: Map::empty().insert(s('M'), Some(male)),
        ..bare::<Seq<char>>(n_label())
    };
    let hit = string_ctx(|n: Name| if n == n_name() { Cell::Value(s('M')) } else { Cell::Missing });
    let miss = string_ctx(|n: Name| if n == n_name() { Cell::Value(s('X')) } else { Cell::Missing });
    lemma_branch_order_distinct();
    lemma_first_firing_is_least(flags_of(sd), spec_branch_order(), 0, 4);
    assert(!is_dotted(n_name()));
    assert(sd.value_mappings.contains_key(s('M')));
    assert(has_value_mappings(sd));
    assert(s('X') != s('M')) by {
        assert(s('X')[0] != s('M')[0]);
    }
    assert(derive_slot(sd, hit, engine_ambiguous_source_policy()) == Derived::Value(male));
    assert(derive_slot(sd, miss, engine_ambiguous_source_policy()) == Derived::<Seq<char>>::Null);
}

/// `missing_values: [-9]` nulls a `-9` read through `populated_from`.
pub proof fn example_missing_value_code_is_null() {
    let code = seq!['-', '9'];
    let sd = SlotDerivation {
        populated_from: Some(n_name()),
        missing_values: Set::empty().insert(code),
        ..bare::<Seq<char>>(n_label())
    };
    let ctx = string_ctx(|n: Name| if n == n_name() { Cell::Value(code) } else { Cell::Missing });
    lemma_branch_order_distinct();
    lemma_first_firing_is_least(flags_of(sd), spec_branch_order(), 0, 4);
    assert(!is_dotted(n_name()));
    assert(derive_slot(sd, ctx, engine_ambiguous_source_policy()) == Derived::<Seq<char>>::Null);
}

/// `sources: [alias, alias]` with `alias` set: one dict key, so one value,
/// not "Multiple sources".
pub proof fn example_repeated_source_is_one_candidate() {
    let sd = SlotDerivation { sources: seq![n_alias(), n_alias()], ..bare::<Seq<char>>(n_label()) };
    let ctx = string_ctx(|n: Name| if n == n_alias() { Cell::Value(s('a')) } else { Cell::Missing });
    let one = SlotDerivation { sources: seq![n_alias()], ..sd };
    assert(seq![n_alias()].push(seq![n_alias()][0]) =~= seq![n_alias(), n_alias()]);
    theorem_repeated_source_is_ignored(one, ctx, engine_ambiguous_source_policy(), 0);
    assert(SlotDerivation { sources: one.sources.push(one.sources[0]), ..one } == sd);
    lemma_branch_order_distinct();
    lemma_first_firing_is_least(flags_of(one), spec_branch_order(), 0, 5);
    lemma_dedup_one(n_alias());
    lemma_pick_one(source_cells(dedup(one.sources), ctx), 0);
    assert(derive_slot(sd, ctx, engine_ambiguous_source_policy()) == Derived::Value(s('a')));
}

/// A slot derivation with nothing set copies the same-name column; on a row
/// without it, the slot is null.
pub proof fn example_implicit_copy() {
    let sd = bare::<Seq<char>>(n_label());
    let with = string_ctx(|n: Name| if n == n_label() { Cell::Value(s('l')) } else { Cell::Missing });
    let without = string_ctx(|n: Name| Cell::<Seq<char>>::Missing);
    lemma_branch_order_distinct();
    lemma_first_firing_none(flags_of(sd), spec_branch_order(), 0);
    assert(derive_slot(sd, with, engine_ambiguous_source_policy()) == Derived::Value(s('l')));
    assert(derive_slot(sd, without, engine_ambiguous_source_policy()) == Derived::<Seq<char>>::Null);
}

} // verus_only!

/// Executable twin of [`spec_select_branch`], proved equal to it. The tests of
/// `linkml-map-core` run the engine on every combination of set fields and
/// compare the branch it takes with this function.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_select_branch(flags),
))]
pub fn select_branch(flags: BranchFlags) -> Branch {
    #[cfg(verus_keep_ghost)]
    proof! {
        lemma_branch_order_distinct();
        let order = spec_branch_order();
        if flags.value {
            lemma_first_firing_is_least(flags, order, 0, 0);
        } else if flags.unit_conversion {
            lemma_first_firing_is_least(flags, order, 0, 1);
        } else if flags.pivot_operation {
            lemma_first_firing_is_least(flags, order, 0, 2);
        } else if flags.expr {
            lemma_first_firing_is_least(flags, order, 0, 3);
        } else if flags.populated_from {
            lemma_first_firing_is_least(flags, order, 0, 4);
        } else if flags.sources {
            lemma_first_firing_is_least(flags, order, 0, 5);
        } else if flags.class_derivations {
            lemma_first_firing_is_least(flags, order, 0, 6);
        } else {
            lemma_first_firing_none(flags, order, 0);
        }
    }
    if flags.value {
        Branch::Value
    } else if flags.unit_conversion {
        Branch::UnitConversion
    } else if flags.pivot_operation {
        Branch::PivotMelt
    } else if flags.expr {
        Branch::Expr
    } else if flags.populated_from {
        Branch::PopulatedFrom
    } else if flags.sources {
        Branch::Sources
    } else if flags.class_derivations {
        Branch::NestedClassDerivations
    } else {
        Branch::ImplicitCopy
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: BranchFlags = BranchFlags {
        value: false,
        unit_conversion: false,
        pivot_operation: false,
        expr: false,
        populated_from: false,
        sources: false,
        class_derivations: false,
    };

    #[test]
    fn nothing_set_is_the_implicit_copy() {
        assert_eq!(select_branch(NONE), Branch::ImplicitCopy);
    }

    #[test]
    fn each_field_alone_selects_its_branch() {
        let cases = [
            (
                BranchFlags {
                    value: true,
                    ..NONE
                },
                Branch::Value,
            ),
            (
                BranchFlags {
                    unit_conversion: true,
                    ..NONE
                },
                Branch::UnitConversion,
            ),
            (
                BranchFlags {
                    pivot_operation: true,
                    ..NONE
                },
                Branch::PivotMelt,
            ),
            (BranchFlags { expr: true, ..NONE }, Branch::Expr),
            (
                BranchFlags {
                    populated_from: true,
                    ..NONE
                },
                Branch::PopulatedFrom,
            ),
            (
                BranchFlags {
                    sources: true,
                    ..NONE
                },
                Branch::Sources,
            ),
            (
                BranchFlags {
                    class_derivations: true,
                    ..NONE
                },
                Branch::NestedClassDerivations,
            ),
        ];
        for (flags, branch) in cases {
            assert_eq!(select_branch(flags), branch, "{flags:?}");
        }
    }
}
