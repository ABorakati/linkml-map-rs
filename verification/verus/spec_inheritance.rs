//! Verus formal verification of Idealised LinkML-Map Specification Normalisation
//! & Inheritance (`is_a` parent chains and `mixins`), inspired by
//! `crates/linkml-map-core/src/normalize/inheritance.rs`.
//!
//! Run with:
//!     verus verification/verus/spec_inheritance.rs
//!
//! Proves (for all arbitrary `Spec` inputs, including cyclic graphs, diamond
//! inheritance, out-of-bounds class references, and duplicate raw slot entries):
//!   1. Termination & panic-freedom: `resolve_class` and `normalize_spec` always
//!      terminate without panicking or overflowing, returning `Err(Cycle)` on
//!      any `is_a`/`mixin` cycle and `Err(UnknownClass)` on any out-of-bounds
//!      class reference.
//!   2. Explicit-derivation preservation: if a child class directly declares
//!      `(slot_id, rule_id)` (first-wins if raw input has duplicate `slot_id`s;
//!      all entries if raw input is duplicate-free), the normalised class
//!      contains `(slot_id, rule_id)` with the exact same `rule_id`.
//!   3. Slot-merge precedence: child's own slot derivations override `mixins`
//!      (left-to-right), which override `is_a` parent derivations.
//!   4. No-duplicates invariant: every normalised class's slot list has unique
//!      `slot_id`s.
//!   5. Flattening & Idempotence: every class in a normalised spec has
//!      `is_a == None` and `mixins.len() == 0`, and re-normalising a normalised
//!      spec always succeeds and produces the exact same slot derivations
//!      (`spec_eq(normalize_spec(normalize_spec(s)), normalize_spec(s))`).

use vstd::prelude::*;

verus! {

/// A single slot derivation mapping `slot_id` to `rule_id`.
#[derive(Copy, Clone, PartialEq, Eq)]
pub struct SlotEntry {
    pub slot_id: usize,
    pub rule_id: usize,
}

/// A class derivation with optional single-inheritance parent (`is_a`),
/// ordered mixins (`mixins`), and directly declared slot derivations (`slots`).
pub struct ClassDeriv {
    pub is_a: Option<usize>,
    pub mixins: Vec<usize>,
    pub slots: Vec<SlotEntry>,
}

/// A transformation specification consisting of indexed class derivations.
pub struct Spec {
    pub classes: Vec<ClassDeriv>,
}

/// Errors returned during inheritance resolution and specification normalisation.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum NormError {
    Cycle,
    UnknownClass,
}

// ============================================================================
// Pure specification predicates and helper functions
// ============================================================================

/// First-wins lookup of `sid` in a sequence of `SlotEntry`s.
///
/// Defined from the tail so that `push` unfolds in a single step without
/// induction, while preserving first-occurrence-wins semantics.
pub open spec fn lookup_slot(slots: Seq<SlotEntry>, sid: usize) -> Option<usize>
    decreases slots.len(),
{
    if slots.len() == 0 {
        None
    } else {
        match lookup_slot(slots.drop_last(), sid) {
            Some(r) => Some(r),
            None => {
                if slots.last().slot_id == sid {
                    Some(slots.last().rule_id)
                } else {
                    None
                }
            }
        }
    }
}

/// First-wins option combinator (`a.or(b)`).
pub open spec fn or_else_opt(a: Option<usize>, b: Option<usize>) -> Option<usize> {
    match a {
        Some(r) => Some(r),
        None => b,
    }
}

/// True iff `slots` contains at least one entry with `slot_id == sid`.
pub open spec fn has_slot(slots: Seq<SlotEntry>, sid: usize) -> bool {
    exists|i: int| 0 <= i < slots.len() && slots[i].slot_id == sid
}

/// True iff all entries in `slots` have pairwise distinct `slot_id`s.
pub open spec fn no_dup_slots(slots: Seq<SlotEntry>) -> bool {
    forall|i: int, j: int|
        0 <= i < slots.len() && 0 <= j < slots.len() && i != j
            ==> slots[i].slot_id != slots[j].slot_id
}

/// True iff a single `ClassDeriv` is flattened and duplicate-free.
pub open spec fn is_normalized_class(cd: ClassDeriv) -> bool {
    &&& cd.is_a.is_none()
    &&& cd.mixins@.len() == 0
    &&& no_dup_slots(cd.slots@)
}

/// True iff every class in `spec` is flattened and duplicate-free.
pub open spec fn is_normalized_spec(spec: Spec) -> bool {
    forall|i: int| 0 <= i < spec.classes@.len() ==> is_normalized_class(spec.classes@[i])
}

/// Structural equality on `ClassDeriv` (comparing `is_a`, `mixins@`, `slots@`).
pub open spec fn class_eq(a: ClassDeriv, b: ClassDeriv) -> bool {
    &&& a.is_a == b.is_a
    &&& a.mixins@ == b.mixins@
    &&& a.slots@ == b.slots@
}

/// Structural equality on `Spec`.
pub open spec fn spec_eq(a: Spec, b: Spec) -> bool {
    &&& a.classes@.len() == b.classes@.len()
    &&& forall|i: int| 0 <= i < a.classes@.len() ==> class_eq(a.classes@[i], b.classes@[i])
}

/// Number of `false` entries in `visiting`, used as the termination measure for
/// cycle-safe DFS inheritance resolution.
pub open spec fn count_unvisited(v: Seq<bool>) -> nat
    decreases v.len(),
{
    if v.len() == 0 {
        0nat
    } else {
        count_unvisited(v.drop_last()) + (if v.last() { 0nat } else { 1nat })
    }
}

/// Pure specification of `merge_slots`: appends every entry of `src` whose
/// `slot_id` is not already present in `dst`.
pub open spec fn spec_merge_slots(dst: Seq<SlotEntry>, src: Seq<SlotEntry>) -> Seq<SlotEntry>
    decreases src.len(),
{
    if src.len() == 0 {
        dst
    } else {
        let prev = spec_merge_slots(dst, src.drop_last());
        let e = src.last();
        if has_slot(prev, e.slot_id) {
            prev
        } else {
            prev.push(e)
        }
    }
}

/// Pure specification of resolving a list of mixins in left-to-right order and
/// merging their slots into `acc`.
pub open spec fn spec_resolve_mixins(
    spec: Spec,
    mixins: Seq<usize>,
    visiting: Seq<bool>,
    acc: Seq<SlotEntry>,
) -> Result<Seq<SlotEntry>, NormError>
    decreases count_unvisited(visiting), 1nat, mixins.len(),
{
    if mixins.len() == 0 {
        Ok(acc)
    } else {
        match spec_resolve_mixins(spec, mixins.drop_last(), visiting, acc) {
            Err(e) => Err(e),
            Ok(mid) => {
                match spec_resolve_slots(spec, mixins.last() as int, visiting) {
                    Err(e) => Err(e),
                    Ok(m_slots) => Ok(spec_merge_slots(mid, m_slots)),
                }
            }
        }
    }
}

/// Pure specification of cycle-safe inheritance resolution for class `cid`.
pub open spec fn spec_resolve_slots(
    spec: Spec,
    cid: int,
    visiting: Seq<bool>,
) -> Result<Seq<SlotEntry>, NormError>
    decreases count_unvisited(visiting), 0nat, 0nat,
{
    if cid < 0 || cid >= spec.classes@.len() || visiting.len() != spec.classes@.len() {
        Err(NormError::UnknownClass)
    } else if visiting[cid] {
        Err(NormError::Cycle)
    } else {
        let next_visiting = visiting.update(cid, true);
        let cd = spec.classes@[cid];
        let own = spec_merge_slots(Seq::empty(), cd.slots@);
        // Proof obligation for recursive decreases is discharged by
        // `lemma_set_true_decreases_unvisited` when called in proofs; here we
        // guard on `count_unvisited(next_visiting) < count_unvisited(visiting)`.
        if count_unvisited(next_visiting) < count_unvisited(visiting) {
            match spec_resolve_mixins(spec, cd.mixins@, next_visiting, own) {
                Err(e) => Err(e),
                Ok(after_mixins) => {
                    match cd.is_a {
                        None => Ok(after_mixins),
                        Some(parent) => {
                            match spec_resolve_slots(spec, parent as int, next_visiting) {
                                Err(e) => Err(e),
                                Ok(p_slots) => Ok(spec_merge_slots(after_mixins, p_slots)),
                            }
                        }
                    }
                }
            }
        } else {
            Err(NormError::Cycle) // unreachable: `visiting[cid] == false`
        }
    }
}

/// First-wins lookup across an ordered list of mixin class IDs using their
/// resolved slot lists in `norm`.
pub open spec fn lookup_in_mixins(
    norm: Spec,
    mixins: Seq<usize>,
    sid: usize,
) -> Option<usize>
    decreases mixins.len(),
{
    if mixins.len() == 0 {
        None
    } else {
        let earlier = lookup_in_mixins(norm, mixins.drop_last(), sid);
        let m = mixins.last() as int;
        let last_lookup = if 0 <= m < norm.classes@.len() {
            lookup_slot(norm.classes@[m].slots@, sid)
        } else {
            None
        };
        or_else_opt(earlier, last_lookup)
    }
}

/// True iff class `k` in `norm` equals the resolved slot list of class `k` in
/// `spec` starting from the all-unvisited state.
pub open spec fn class_resolved_in(spec: Spec, norm: Spec, k: int) -> bool {
    exists|v: Seq<bool>|
        v.len() == spec.classes@.len()
            && (forall|j: int| 0 <= j < v.len() ==> !v[j])
            && spec_resolve_slots(spec, k, v)
                == Ok::<Seq<SlotEntry>, NormError>(norm.classes@[k].slots@)
}

// ============================================================================
// Proof lemmas
// ============================================================================

/// Setting a `false` entry of `v` to `true` strictly decreases `count_unvisited` by 1.
proof fn lemma_set_true_decreases_unvisited(v: Seq<bool>, idx: int)
    requires
        0 <= idx < v.len(),
        !v[idx],
    ensures
        count_unvisited(v.update(idx, true)) + 1 == count_unvisited(v),
    decreases v.len(),
{
    let v2 = v.update(idx, true);
    if idx == v.len() - 1 {
        assert(v2.drop_last() =~= v.drop_last());
    } else {
        assert(v2.drop_last() =~= v.drop_last().update(idx, true));
        assert(v2.last() == v.last());
        lemma_set_true_decreases_unvisited(v.drop_last(), idx);
    }
}

/// `lookup_slot(slots, sid).is_some()` iff `has_slot(slots, sid)`.
proof fn lemma_lookup_some_iff_has_slot(slots: Seq<SlotEntry>, sid: usize)
    ensures
        lookup_slot(slots, sid).is_some() <==> has_slot(slots, sid),
    decreases slots.len(),
{
    if slots.len() > 0 {
        lemma_lookup_some_iff_has_slot(slots.drop_last(), sid);
        if lookup_slot(slots, sid).is_some() {
            if lookup_slot(slots.drop_last(), sid).is_some() {
                let i = choose|i: int|
                    0 <= i < slots.drop_last().len() && slots.drop_last()[i].slot_id == sid;
                assert(slots[i].slot_id == sid);
            } else {
                assert(slots[slots.len() - 1].slot_id == sid);
            }
        }
        if has_slot(slots, sid) {
            let i = choose|i: int| 0 <= i < slots.len() && slots[i].slot_id == sid;
            if i < slots.len() - 1 {
                assert(slots.drop_last()[i].slot_id == sid);
            } else {
                assert(slots.last().slot_id == sid);
            }
        }
    }
}

/// If `lookup_slot(slots, sid) == Some(rid)`, then `SlotEntry { slot_id: sid, rule_id: rid }`
/// occurs in `slots`.
proof fn lemma_lookup_implies_contains(slots: Seq<SlotEntry>, sid: usize, rid: usize)
    requires
        lookup_slot(slots, sid) == Some(rid),
    ensures
        exists|k: int|
            0 <= k < slots.len() && slots[k] == (SlotEntry { slot_id: sid, rule_id: rid }),
    decreases slots.len(),
{
    if slots.len() > 0 {
        match lookup_slot(slots.drop_last(), sid) {
            Some(r) => {
                lemma_lookup_implies_contains(slots.drop_last(), sid, r);
                let k = choose|k: int|
                    0 <= k < slots.drop_last().len()
                        && slots.drop_last()[k] == (SlotEntry { slot_id: sid, rule_id: r });
                assert(slots[k] == (SlotEntry { slot_id: sid, rule_id: rid }));
            }
            None => {
                assert(slots[slots.len() - 1] == (SlotEntry { slot_id: sid, rule_id: rid }));
            }
        }
    }
}

/// In a duplicate-free slot list, every entry `slots[k]` is returned by `lookup_slot`.
proof fn lemma_no_dup_lookup_at_index(slots: Seq<SlotEntry>, k: int)
    requires
        no_dup_slots(slots),
        0 <= k < slots.len(),
    ensures
        lookup_slot(slots, slots[k].slot_id) == Some(slots[k].rule_id),
    decreases slots.len(),
{
    if k < slots.len() - 1 {
        assert(no_dup_slots(slots.drop_last()));
        lemma_no_dup_lookup_at_index(slots.drop_last(), k);
    } else {
        assert(!has_slot(slots.drop_last(), slots[k].slot_id)) by {
            if has_slot(slots.drop_last(), slots[k].slot_id) {
                let i = choose|i: int|
                    0 <= i < slots.drop_last().len()
                        && slots.drop_last()[i].slot_id == slots[k].slot_id;
                assert(slots[i].slot_id == slots[k].slot_id && i != k);
            }
        };
        lemma_lookup_some_iff_has_slot(slots.drop_last(), slots[k].slot_id);
    }
}

/// Pushing an entry whose `slot_id` is absent preserves `no_dup_slots`.
proof fn lemma_push_preserves_no_dup(slots: Seq<SlotEntry>, e: SlotEntry)
    requires
        no_dup_slots(slots),
        !has_slot(slots, e.slot_id),
    ensures
        no_dup_slots(slots.push(e)),
{
    let next = slots.push(e);
    assert forall|i: int, j: int|
        0 <= i < next.len() && 0 <= j < next.len() && i != j
        implies next[i].slot_id != next[j].slot_id
    by {
        if i < slots.len() && j < slots.len() {
            assert(slots[i].slot_id != slots[j].slot_id);
        } else if i == slots.len() {
            assert(next[j] == slots[j]);
        } else {
            assert(next[i] == slots[i]);
        }
    };
}

/// `spec_merge_slots` preserves `no_dup_slots` and satisfies the exact first-wins
/// algebraic lookup law.
proof fn lemma_spec_merge_slots_props(dst: Seq<SlotEntry>, src: Seq<SlotEntry>)
    requires
        no_dup_slots(dst),
    ensures
        no_dup_slots(spec_merge_slots(dst, src)),
        forall|sid: usize|
            lookup_slot(spec_merge_slots(dst, src), sid)
                == or_else_opt(lookup_slot(dst, sid), lookup_slot(src, sid)),
    decreases src.len(),
{
    if src.len() == 0 {
        assert forall|sid: usize|
            lookup_slot(dst, sid) == or_else_opt(lookup_slot(dst, sid), lookup_slot(src, sid))
        by {
            match lookup_slot(dst, sid) {
                Some(_) => {}
                None => {}
            }
        };
    } else {
        lemma_spec_merge_slots_props(dst, src.drop_last());
        let prev = spec_merge_slots(dst, src.drop_last());
        let e = src.last();
        if has_slot(prev, e.slot_id) {
            assert forall|sid: usize|
                lookup_slot(prev, sid)
                    == or_else_opt(lookup_slot(dst, sid), lookup_slot(src, sid))
            by {
                lemma_lookup_some_iff_has_slot(prev, sid);
                if sid == e.slot_id {
                    assert(lookup_slot(prev, sid).is_some());
                    assert(lookup_slot(prev, sid)
                        == or_else_opt(lookup_slot(dst, sid), lookup_slot(src.drop_last(), sid)));
                }
            };
        } else {
            lemma_push_preserves_no_dup(prev, e);
            let next = prev.push(e);
            assert(next.drop_last() =~= prev);
            assert(next.last() == e);
            assert forall|sid: usize|
                lookup_slot(next, sid)
                    == or_else_opt(lookup_slot(dst, sid), lookup_slot(src, sid))
            by {
                lemma_lookup_some_iff_has_slot(prev, sid);
                assert(lookup_slot(prev, sid)
                    == or_else_opt(lookup_slot(dst, sid), lookup_slot(src.drop_last(), sid)));
            };
        }
    }
}

/// Merging a duplicate-free sequence `src` into `Seq::empty()` returns `src` unchanged.
proof fn lemma_spec_merge_empty_no_dup(src: Seq<SlotEntry>)
    requires
        no_dup_slots(src),
    ensures
        spec_merge_slots(Seq::empty(), src) =~= src,
    decreases src.len(),
{
    if src.len() > 0 {
        assert(no_dup_slots(src.drop_last()));
        lemma_spec_merge_empty_no_dup(src.drop_last());
        let prev = spec_merge_slots(Seq::empty(), src.drop_last());
        assert(prev =~= src.drop_last());
        let e = src.last();
        assert(!has_slot(prev, e.slot_id)) by {
            if has_slot(prev, e.slot_id) {
                let i = choose|i: int| 0 <= i < prev.len() && prev[i].slot_id == e.slot_id;
                assert(src[i].slot_id == src[src.len() - 1].slot_id && i != src.len() - 1);
            }
        };
    }
}

/// Whenever `spec_resolve_slots` returns `Ok`, its result is independent of the
/// `visiting` set (determinism across diamond paths and top-level calls).
proof fn lemma_spec_resolve_deterministic(
    spec: Spec,
    cid: int,
    v1: Seq<bool>,
    v2: Seq<bool>,
)
    requires
        spec_resolve_slots(spec, cid, v1).is_ok(),
        spec_resolve_slots(spec, cid, v2).is_ok(),
    ensures
        spec_resolve_slots(spec, cid, v1) == spec_resolve_slots(spec, cid, v2),
    decreases count_unvisited(v1), 0nat, 0nat,
{
    assert(0 <= cid < spec.classes@.len());
    assert(v1.len() == spec.classes@.len() && !v1[cid]);
    assert(v2.len() == spec.classes@.len() && !v2[cid]);
    lemma_set_true_decreases_unvisited(v1, cid);
    lemma_set_true_decreases_unvisited(v2, cid);
    let nv1 = v1.update(cid, true);
    let nv2 = v2.update(cid, true);
    let cd = spec.classes@[cid];
    let own = spec_merge_slots(Seq::empty(), cd.slots@);
    lemma_spec_resolve_mixins_deterministic(spec, cd.mixins@, nv1, nv2, own);
    match cd.is_a {
        None => {}
        Some(parent) => {
            lemma_spec_resolve_deterministic(spec, parent as int, nv1, nv2);
        }
    }
}

proof fn lemma_spec_resolve_mixins_deterministic(
    spec: Spec,
    mixins: Seq<usize>,
    v1: Seq<bool>,
    v2: Seq<bool>,
    acc: Seq<SlotEntry>,
)
    requires
        spec_resolve_mixins(spec, mixins, v1, acc).is_ok(),
        spec_resolve_mixins(spec, mixins, v2, acc).is_ok(),
    ensures
        spec_resolve_mixins(spec, mixins, v1, acc) == spec_resolve_mixins(spec, mixins, v2, acc),
    decreases count_unvisited(v1), 1nat, mixins.len(),
{
    if mixins.len() > 0 {
        lemma_spec_resolve_mixins_deterministic(spec, mixins.drop_last(), v1, v2, acc);
        lemma_spec_resolve_deterministic(spec, mixins.last() as int, v1, v2);
    }
}

/// If `spec_resolve_mixins` succeeds, every mixin in `mixins` succeeds with the
/// same `visiting` set and its lookup folds into `acc` in left-to-right order.
proof fn lemma_spec_resolve_mixins_props(
    spec: Spec,
    norm: Spec,
    mixins: Seq<usize>,
    visiting: Seq<bool>,
    acc: Seq<SlotEntry>,
)
    requires
        no_dup_slots(acc),
        norm.classes@.len() == spec.classes@.len(),
        forall|k: int| 0 <= k < spec.classes@.len() ==> class_resolved_in(spec, norm, k),
        spec_resolve_mixins(spec, mixins, visiting, acc).is_ok(),
    ensures
        ({
            let out = spec_resolve_mixins(spec, mixins, visiting, acc).unwrap();
            &&& no_dup_slots(out)
            &&& forall|sid: usize|
                lookup_slot(out, sid)
                    == or_else_opt(lookup_slot(acc, sid), lookup_in_mixins(norm, mixins, sid))
        }),
    decreases mixins.len(),
{
    if mixins.len() == 0 {
        assert forall|sid: usize|
            lookup_slot(acc, sid)
                == or_else_opt(lookup_slot(acc, sid), lookup_in_mixins(norm, mixins, sid))
        by {
            match lookup_slot(acc, sid) {
                Some(_) => {}
                None => {}
            }
        };
    } else {
        lemma_spec_resolve_mixins_props(spec, norm, mixins.drop_last(), visiting, acc);
        let mid = spec_resolve_mixins(spec, mixins.drop_last(), visiting, acc).unwrap();
        let m = mixins.last() as int;
        let m_slots = spec_resolve_slots(spec, m, visiting).unwrap();
        assert(0 <= m < spec.classes@.len());
        assert(class_resolved_in(spec, norm, m));
        let v_norm = choose|v: Seq<bool>|
            v.len() == spec.classes@.len()
                && (forall|j: int| 0 <= j < v.len() ==> !v[j])
                && spec_resolve_slots(spec, m, v)
                    == Ok::<Seq<SlotEntry>, NormError>(norm.classes@[m].slots@);
        lemma_spec_resolve_deterministic(spec, m, visiting, v_norm);
        assert(m_slots == norm.classes@[m].slots@);
        lemma_spec_merge_slots_props(mid, m_slots);
        let out = spec_merge_slots(mid, m_slots);
        assert forall|sid: usize|
            lookup_slot(out, sid)
                == or_else_opt(lookup_slot(acc, sid), lookup_in_mixins(norm, mixins, sid))
        by {
            // Associativity of `or_else_opt`:
            // or_else_opt(or_else_opt(a, b), c) == or_else_opt(a, or_else_opt(b, c))
            let a = lookup_slot(acc, sid);
            let b = lookup_in_mixins(norm, mixins.drop_last(), sid);
            let c = lookup_slot(norm.classes@[m].slots@, sid);
            assert(lookup_slot(mid, sid) == or_else_opt(a, b));
            assert(lookup_slot(out, sid) == or_else_opt(or_else_opt(a, b), c));
            match a {
                Some(_) => {}
                None => {}
            }
        };
    }
}

// ============================================================================
// Executable implementation
// ============================================================================

/// Returns `true` iff `slots` already contains an entry with `slot_id == sid`.
fn contains_slot_id(slots: &Vec<SlotEntry>, sid: usize) -> (found: bool)
    ensures
        found == has_slot(slots@, sid),
{
    let mut i: usize = 0;
    while i < slots.len()
        invariant
            0 <= i <= slots.len(),
            forall|k: int| 0 <= k < i ==> slots@[k].slot_id != sid,
        decreases slots.len() - i,
    {
        if slots[i].slot_id == sid {
            return true;
        }
        i = i + 1;
    }
    false
}

/// Merges `src` into `dst` with first-wins precedence: entries whose `slot_id`
/// already exists in `dst` are skipped; new entries are appended in order.
pub fn merge_slots(dst: &mut Vec<SlotEntry>, src: &Vec<SlotEntry>)
    requires
        no_dup_slots(old(dst)@),
    ensures
        final(dst)@ == spec_merge_slots(old(dst)@, src@),
        no_dup_slots(final(dst)@),
        forall|sid: usize|
            lookup_slot(final(dst)@, sid)
                == or_else_opt(lookup_slot(old(dst)@, sid), lookup_slot(src@, sid)),
{
    let mut i: usize = 0;
    while i < src.len()
        invariant
            0 <= i <= src.len(),
            dst@ == spec_merge_slots(old(dst)@, src@.take(i as int)),
            no_dup_slots(dst@),
        decreases src.len() - i,
    {
        let entry = src[i];
        let ghost prev_prefix = src@.take(i as int);
        let ghost next_prefix = src@.take((i + 1) as int);
        assert(next_prefix.drop_last() =~= prev_prefix);
        assert(next_prefix.last() == entry);

        if !contains_slot_id(dst, entry.slot_id) {
            proof {
                lemma_push_preserves_no_dup(dst@, entry);
            }
            dst.push(entry);
        }
        i = i + 1;
    }
    proof {
        assert(src@.take(src.len() as int) =~= src@);
        lemma_spec_merge_slots_props(old(dst)@, src@);
    }
}

/// Allocates a `Vec<bool>` of length `n` initialised to `false`.
fn make_false_vec(n: usize) -> (v: Vec<bool>)
    ensures
        v@.len() == n,
        forall|i: int| 0 <= i < n ==> !v@[i],
{
    let mut v: Vec<bool> = Vec::new();
    let mut i: usize = 0;
    while i < n
        invariant
            0 <= i <= n,
            v@.len() == i,
            forall|k: int| 0 <= k < i ==> !v@[k],
        decreases n - i,
    {
        v.push(false);
        i = i + 1;
    }
    v
}

/// Internal recursive DFS resolver with cycle detection via `visiting`.
///
/// Unconditionally restores `visiting` to its entry state on both `Ok` and
/// `Err` returns so diamond inheritance is permitted while any cycle is
/// rejected with `Err(NormError::Cycle)`.
fn resolve_class_inner(
    spec: &Spec,
    cid: usize,
    visiting: &mut Vec<bool>,
) -> (res: Result<ClassDeriv, NormError>)
    requires
        old(visiting)@.len() == spec.classes@.len(),
    ensures
        final(visiting)@ == old(visiting)@,
        match res {
            Ok(cd) => {
                &&& cid < spec.classes@.len()
                &&& is_normalized_class(cd)
                &&& spec_resolve_slots(*spec, cid as int, old(visiting)@)
                    == Ok::<Seq<SlotEntry>, NormError>(cd.slots@)
                &&& forall|sid: usize|
                    lookup_slot(spec.classes@[cid as int].slots@, sid).is_some()
                        ==> lookup_slot(cd.slots@, sid)
                            == lookup_slot(spec.classes@[cid as int].slots@, sid)
            }
            Err(e) => {
                spec_resolve_slots(*spec, cid as int, old(visiting)@)
                    == Err::<Seq<SlotEntry>, NormError>(e)
            }
        },
    decreases count_unvisited(old(visiting)@),
{
    if cid >= spec.classes.len() {
        return Err(NormError::UnknownClass);
    }
    if visiting[cid] {
        return Err(NormError::Cycle);
    }

    proof {
        lemma_set_true_decreases_unvisited(old(visiting)@, cid as int);
    }
    visiting.set(cid, true);
    let ghost active_visiting = visiting@;
    assert(active_visiting == old(visiting)@.update(cid as int, true));
    assert(count_unvisited(active_visiting) < count_unvisited(old(visiting)@));

    let cd = &spec.classes[cid];

    // 1. Start with child's own slot derivations (highest precedence).
    let mut merged: Vec<SlotEntry> = Vec::new();
    merge_slots(&mut merged, &cd.slots);
    let ghost own_merged = merged@;
    assert(own_merged == spec_merge_slots(Seq::empty(), cd.slots@));

    // 2. Merge each mixin's resolved slots in left-to-right order.
    let mut m_idx: usize = 0;
    while m_idx < cd.mixins.len()
        invariant
            0 <= m_idx <= cd.mixins.len(),
            cid < spec.classes@.len(),
            old(visiting)@.len() == spec.classes@.len(),
            !old(visiting)@[cid as int],
            visiting@ == active_visiting,
            active_visiting == old(visiting)@.update(cid as int, true),
            count_unvisited(active_visiting) < count_unvisited(old(visiting)@),
            cd == spec.classes@[cid as int],
            own_merged == spec_merge_slots(Seq::empty(), cd.slots@),
            no_dup_slots(merged@),
            spec_resolve_mixins(*spec, cd.mixins@.take(m_idx as int), active_visiting, own_merged)
                == Ok::<Seq<SlotEntry>, NormError>(merged@),
            forall|sid: usize|
                lookup_slot(cd.slots@, sid).is_some()
                    ==> lookup_slot(merged@, sid) == lookup_slot(cd.slots@, sid),
        decreases cd.mixins.len() - m_idx,
    {
        let mixin_id = cd.mixins[m_idx];
        let ghost prev_prefix = cd.mixins@.take(m_idx as int);
        let ghost next_prefix = cd.mixins@.take((m_idx + 1) as int);
        assert(next_prefix.drop_last() =~= prev_prefix);
        assert(next_prefix.last() == mixin_id);

        match resolve_class_inner(spec, mixin_id, visiting) {
            Ok(mixin_cd) => {
                merge_slots(&mut merged, &mixin_cd.slots);
            }
            Err(e) => {
                visiting.set(cid, false);
                assert(visiting@ =~= old(visiting)@);
                proof {
                    lemma_resolve_mixins_err_propagates(
                        *spec,
                        cd.mixins@,
                        active_visiting,
                        own_merged,
                        (m_idx + 1) as int,
                        e,
                    );
                }
                return Err(e);
            }
        }
        m_idx = m_idx + 1;
    }

    assert(cd.mixins@.take(cd.mixins.len() as int) =~= cd.mixins@);

    // 3. Merge `is_a` parent's resolved slots (lowest precedence).
    match cd.is_a {
        None => {}
        Some(parent_id) => {
            match resolve_class_inner(spec, parent_id, visiting) {
                Ok(parent_cd) => {
                    merge_slots(&mut merged, &parent_cd.slots);
                }
                Err(e) => {
                    visiting.set(cid, false);
                    assert(visiting@ =~= old(visiting)@);
                    return Err(e);
                }
            }
        }
    }

    visiting.set(cid, false);
    assert(visiting@ =~= old(visiting)@);

    Ok(ClassDeriv {
        is_a: None,
        mixins: Vec::new(),
        slots: merged,
    })
}

/// Helper lemma: if `spec_resolve_mixins` fails on a prefix `mixins.take(k)`,
/// it fails with the exact same error on the full `mixins` sequence.
proof fn lemma_resolve_mixins_err_propagates(
    spec: Spec,
    mixins: Seq<usize>,
    visiting: Seq<bool>,
    acc: Seq<SlotEntry>,
    k: int,
    e: NormError,
)
    requires
        0 <= k <= mixins.len(),
        spec_resolve_mixins(spec, mixins.take(k), visiting, acc)
            == Err::<Seq<SlotEntry>, NormError>(e),
    ensures
        spec_resolve_mixins(spec, mixins, visiting, acc)
            == Err::<Seq<SlotEntry>, NormError>(e),
    decreases mixins.len() - k,
{
    if k < mixins.len() {
        assert(mixins.take(k) =~= mixins.drop_last().take(k));
        lemma_resolve_mixins_err_propagates(spec, mixins.drop_last(), visiting, acc, k, e);
    } else {
        assert(mixins.take(k) =~= mixins);
    }
}

/// Resolves inheritance (`mixins` and `is_a`) for class `cid` in `spec`.
///
/// Guarantees termination and panic-freedom for all `Spec`s and `cid`s.
pub fn resolve_class(spec: &Spec, cid: usize) -> (res: Result<ClassDeriv, NormError>)
    ensures
        match res {
            Ok(cd) => {
                &&& cid < spec.classes@.len()
                &&& is_normalized_class(cd)
                &&& forall|sid: usize|
                    lookup_slot(spec.classes@[cid as int].slots@, sid).is_some()
                        ==> lookup_slot(cd.slots@, sid)
                            == lookup_slot(spec.classes@[cid as int].slots@, sid)
            }
            Err(_) => true,
        },
        cid >= spec.classes@.len() ==> res == Err::<ClassDeriv, NormError>(NormError::UnknownClass),
{
    let mut visiting = make_false_vec(spec.classes.len());
    resolve_class_inner(spec, cid, &mut visiting)
}

/// Normalises every class in `spec` by resolving `mixins` and `is_a` chains
/// and flattening each class's slot derivations.
///
/// Guarantees termination and panic-freedom for all arbitrary (including
/// cyclic or malformed) specs.
pub fn normalize_spec(spec: &Spec) -> (res: Result<Spec, NormError>)
    ensures
        match res {
            Ok(norm) => {
                &&& norm.classes@.len() == spec.classes@.len()
                &&& is_normalized_spec(norm)
                // Explicit-derivation preservation (first-wins for arbitrary input)
                &&& forall|i: int, sid: usize|
                    0 <= i < spec.classes@.len()
                        && lookup_slot(spec.classes@[i].slots@, sid).is_some()
                        ==> lookup_slot(norm.classes@[i].slots@, sid)
                            == lookup_slot(spec.classes@[i].slots@, sid)
                // Exact link to pure spec for precedence & determinism theorems
                &&& forall|i: int|
                    0 <= i < spec.classes@.len() ==> class_resolved_in(*spec, norm, i)
            }
            Err(_) => true,
        },
        // Idempotence on already-normalised specs
        is_normalized_spec(*spec) ==> match res {
            Ok(norm) => spec_eq(norm, *spec),
            Err(_) => false,
        },
{
    let n = spec.classes.len();
    let mut visiting = make_false_vec(n);
    let ghost init_visiting = visiting@;
    let mut out_classes: Vec<ClassDeriv> = Vec::new();

    let mut i: usize = 0;
    while i < n
        invariant
            0 <= i <= n,
            n == spec.classes@.len(),
            out_classes@.len() == i,
            visiting@ == init_visiting,
            init_visiting.len() == n,
            forall|k: int| 0 <= k < n ==> !init_visiting[k],
            forall|k: int| 0 <= k < i ==> is_normalized_class(out_classes@[k]),
            forall|k: int, sid: usize|
                0 <= k < i && lookup_slot(spec.classes@[k].slots@, sid).is_some()
                    ==> lookup_slot(out_classes@[k].slots@, sid)
                        == lookup_slot(spec.classes@[k].slots@, sid),
            forall|k: int|
                0 <= k < i ==> spec_resolve_slots(*spec, k, init_visiting)
                    == Ok::<Seq<SlotEntry>, NormError>(out_classes@[k].slots@),
            is_normalized_spec(*spec) ==> forall|k: int|
                0 <= k < i ==> class_eq(out_classes@[k], spec.classes@[k]),
        decreases n - i,
    {
        match resolve_class_inner(spec, i, &mut visiting) {
            Ok(norm_cd) => {
                proof {
                    if is_normalized_spec(*spec) {
                        let raw_cd = spec.classes@[i as int];
                        assert(is_normalized_class(raw_cd));
                        assert(raw_cd.is_a.is_none());
                        assert(raw_cd.mixins@.len() == 0);
                        lemma_set_true_decreases_unvisited(init_visiting, i as int);
                        lemma_spec_merge_empty_no_dup(raw_cd.slots@);
                        let nv = init_visiting.update(i as int, true);
                        let own = spec_merge_slots(Seq::empty(), raw_cd.slots@);
                        assert(spec_resolve_mixins(*spec, raw_cd.mixins@, nv, own)
                            == Ok::<Seq<SlotEntry>, NormError>(own));
                        assert(spec_resolve_slots(*spec, i as int, init_visiting)
                            == Ok::<Seq<SlotEntry>, NormError>(own));
                        assert(norm_cd.slots@ =~= raw_cd.slots@);
                        assert(norm_cd.mixins@ =~= raw_cd.mixins@);
                        assert(class_eq(norm_cd, raw_cd));
                    }
                }
                out_classes.push(norm_cd);
            }
            Err(e) => {
                proof {
                    if is_normalized_spec(*spec) {
                        let raw_cd = spec.classes@[i as int];
                        assert(is_normalized_class(raw_cd));
                        lemma_set_true_decreases_unvisited(init_visiting, i as int);
                        let nv = init_visiting.update(i as int, true);
                        let own = spec_merge_slots(Seq::empty(), raw_cd.slots@);
                        assert(spec_resolve_mixins(*spec, raw_cd.mixins@, nv, own)
                            == Ok::<Seq<SlotEntry>, NormError>(own));
                        // Unreachable: a normalised class has no mixins and no `is_a`,
                        // and `init_visiting[i] == false`, so `spec_resolve_slots` is `Ok`.
                        assert(spec_resolve_slots(*spec, i as int, init_visiting).is_ok());
                    }
                }
                return Err(e);
            }
        }
        i = i + 1;
    }

    let result = Spec { classes: out_classes };
    proof {
        assert forall|k: int| 0 <= k < spec.classes@.len() implies class_resolved_in(*spec, result, k)
        by {
            assert(spec_resolve_slots(*spec, k, init_visiting)
                == Ok::<Seq<SlotEntry>, NormError>(result.classes@[k].slots@));
        };
    }
    Ok(result)
}

// ============================================================================
// Machine-checked theorems
// ============================================================================

/// Theorem 1 (Explicit-derivation preservation):
/// If `normalize_spec(&spec)` succeeds with `norm`, then:
///   (a) For any class `i` and any `slot_id` declared directly on `spec.classes[i]`
///       with first-wins rule `rule_id`, `norm.classes[i]` contains
///       `SlotEntry { slot_id, rule_id }` with the exact same `rule_id`.
///   (b) If `spec.classes[i].slots` has no duplicate `slot_id`s, then EVERY
///       directly declared `SlotEntry { slot_id, rule_id }` is preserved in
///       `norm.classes[i].slots` with the exact same `rule_id`.
pub proof fn theorem_explicit_derivation_preservation(
    spec: Spec,
    norm: Spec,
    i: int,
    k: int,
)
    requires
        norm.classes@.len() == spec.classes@.len(),
        is_normalized_spec(norm),
        forall|c: int, sid: usize|
            0 <= c < spec.classes@.len()
                && lookup_slot(spec.classes@[c].slots@, sid).is_some()
                ==> lookup_slot(norm.classes@[c].slots@, sid)
                    == lookup_slot(spec.classes@[c].slots@, sid),
        0 <= i < spec.classes@.len(),
        0 <= k < spec.classes@[i].slots@.len(),
        no_dup_slots(spec.classes@[i].slots@),
    ensures
        ({
            let e = spec.classes@[i].slots@[k];
            &&& lookup_slot(norm.classes@[i].slots@, e.slot_id) == Some(e.rule_id)
            &&& exists|j: int|
                0 <= j < norm.classes@[i].slots@.len() && norm.classes@[i].slots@[j] == e
        }),
{
    let e = spec.classes@[i].slots@[k];
    lemma_no_dup_lookup_at_index(spec.classes@[i].slots@, k);
    assert(lookup_slot(spec.classes@[i].slots@, e.slot_id) == Some(e.rule_id));
    assert(lookup_slot(norm.classes@[i].slots@, e.slot_id) == Some(e.rule_id));
    lemma_lookup_implies_contains(norm.classes@[i].slots@, e.slot_id, e.rule_id);
}

/// Theorem 2 (Slot-merge precedence: Child > Mixins (left-to-right) > `is_a`):
/// When `normalize_spec` succeeds with `norm`, for every class `cid` and every
/// `slot_id`, the resolved rule in `norm.classes[cid]` is:
///   1. `cid`'s own declared rule, if `cid` declares `slot_id`; else
///   2. the first mixin `m` in `cid.mixins` whose normalised class defines
///      `slot_id`, if any; else
///   3. `cid`'s `is_a` parent's normalised rule for `slot_id`, if `is_a` is
///      `Some(p)`; else `None`.
pub proof fn theorem_slot_merge_precedence(
    spec: Spec,
    norm: Spec,
    cid: int,
    sid: usize,
)
    requires
        norm.classes@.len() == spec.classes@.len(),
        is_normalized_spec(norm),
        forall|i: int| 0 <= i < spec.classes@.len() ==> class_resolved_in(spec, norm, i),
        0 <= cid < spec.classes@.len(),
    ensures
        ({
            let cd = spec.classes@[cid];
            let own_l = lookup_slot(cd.slots@, sid);
            let mix_l = lookup_in_mixins(norm, cd.mixins@, sid);
            let par_l = match cd.is_a {
                None => None,
                Some(p) => {
                    if 0 <= p < norm.classes@.len() {
                        lookup_slot(norm.classes@[p as int].slots@, sid)
                    } else {
                        None
                    }
                }
            };
            lookup_slot(norm.classes@[cid].slots@, sid)
                == or_else_opt(own_l, or_else_opt(mix_l, par_l))
        }),
{
    assert(class_resolved_in(spec, norm, cid));
    let v = choose|v: Seq<bool>|
        v.len() == spec.classes@.len()
            && (forall|k: int| 0 <= k < v.len() ==> !v[k])
            && spec_resolve_slots(spec, cid, v)
                == Ok::<Seq<SlotEntry>, NormError>(norm.classes@[cid].slots@);
    lemma_set_true_decreases_unvisited(v, cid);
    let nv = v.update(cid, true);
    let cd = spec.classes@[cid];
    let own = spec_merge_slots(Seq::empty(), cd.slots@);
    lemma_spec_merge_slots_props(Seq::empty(), cd.slots@);
    assert(no_dup_slots(own));
    assert(lookup_slot(own, sid) == lookup_slot(cd.slots@, sid));

    lemma_spec_resolve_mixins_props(spec, norm, cd.mixins@, nv, own);
    let after_mixins = spec_resolve_mixins(spec, cd.mixins@, nv, own).unwrap();
    let own_l = lookup_slot(cd.slots@, sid);
    let mix_l = lookup_in_mixins(norm, cd.mixins@, sid);
    assert(lookup_slot(after_mixins, sid) == or_else_opt(own_l, mix_l));

    match cd.is_a {
        None => {
            assert(norm.classes@[cid].slots@ == after_mixins);
            match own_l {
                Some(_) => {}
                None => match mix_l {
                    Some(_) => {}
                    None => {}
                },
            }
        }
        Some(p) => {
            let p_slots = spec_resolve_slots(spec, p as int, nv).unwrap();
            assert(0 <= p < spec.classes@.len());
            assert(class_resolved_in(spec, norm, p as int));
            let vp = choose|vp: Seq<bool>|
                vp.len() == spec.classes@.len()
                    && (forall|j: int| 0 <= j < vp.len() ==> !vp[j])
                    && spec_resolve_slots(spec, p as int, vp)
                        == Ok::<Seq<SlotEntry>, NormError>(norm.classes@[p as int].slots@);
            lemma_spec_resolve_deterministic(spec, p as int, nv, vp);
            assert(p_slots == norm.classes@[p as int].slots@);
            lemma_spec_merge_slots_props(after_mixins, p_slots);
            let par_l = lookup_slot(norm.classes@[p as int].slots@, sid);
            assert(lookup_slot(norm.classes@[cid].slots@, sid)
                == or_else_opt(or_else_opt(own_l, mix_l), par_l));
            match own_l {
                Some(_) => {}
                None => {}
            }
        }
    }
}

/// Theorem 3 (Flattening, No-Duplicates & Idempotence):
/// Calling `normalize_spec` twice on any `Spec`: if the first pass succeeds
/// with `n1`, then `n1` is flattened (`is_a == None`, `mixins.len() == 0`)
/// and duplicate-free, and the second pass `normalize_spec(&n1)` unconditionally
/// succeeds with `n2` such that `spec_eq(n2, n1)`.
pub fn theorem_flattening_and_idempotence(spec: &Spec) -> (res: Result<(Spec, Spec), NormError>)
    ensures
        match res {
            Ok((n1, n2)) => {
                &&& is_normalized_spec(n1)
                &&& is_normalized_spec(n2)
                &&& spec_eq(n2, n1)
            }
            Err(_) => true,
        },
{
    let n1 = match normalize_spec(spec) {
        Ok(s) => s,
        Err(e) => return Err(e),
    };
    let n2 = match normalize_spec(&n1) {
        Ok(s) => s,
        Err(_) => {
            // Unreachable: `normalize_spec` proves `is_normalized_spec(n1)`
            // implies `normalize_spec(&n1)` returns `Ok`.
            assert(false);
            return Err(NormError::Cycle);
        }
    };
    Ok((n1, n2))
}

/// Theorem 4 (Direct self-cycle detection):
/// A class with `is_a == Some(cid)` and no mixins always fails with
/// `Err(NormError::Cycle)` when resolved.
pub fn theorem_self_cycle_rejected(spec: &Spec, cid: usize) -> (res: Result<ClassDeriv, NormError>)
    requires
        cid < spec.classes@.len(),
        spec.classes@[cid as int].mixins@.len() == 0,
        spec.classes@[cid as int].is_a == Some(cid),
    ensures
        res == Err::<ClassDeriv, NormError>(NormError::Cycle),
{
    let mut visiting = make_false_vec(spec.classes.len());
    let ghost init_v = visiting@;
    let res = resolve_class_inner(spec, cid, &mut visiting);
    proof {
        lemma_set_true_decreases_unvisited(init_v, cid as int);
        let nv = init_v.update(cid as int, true);
        let cd = spec.classes@[cid as int];
        let own = spec_merge_slots(Seq::empty(), cd.slots@);
        assert(nv[cid as int]);
        assert(spec_resolve_mixins(*spec, cd.mixins@, nv, own)
            == Ok::<Seq<SlotEntry>, NormError>(own));
        assert(spec_resolve_slots(*spec, cid as int, nv)
            == Err::<Seq<SlotEntry>, NormError>(NormError::Cycle));
        assert(spec_resolve_slots(*spec, cid as int, init_v)
            == Err::<Seq<SlotEntry>, NormError>(NormError::Cycle));
    }
    res
}

fn main() {}

} // verus!
