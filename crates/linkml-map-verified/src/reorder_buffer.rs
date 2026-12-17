//! Verified ordered-output sequence reorder tracker and buffer for `linkml-map-pipeline::driver`.
//!
//! Provides:
//! - [`ReorderTracker`]: verified sequence cursor and pending-entry counter used
//!   directly by the ordered collector in `linkml-map-pipeline::driver`. Proves
//!   monotonic `next_seq`, checked arithmetic with zero overflow/underflow, and
//!   returns the exact `emitted_seq` before advancing so callers never compute
//!   `next_seq - 1`.
//! - [`drain_ready_seqs`]: pure verified model of draining a strictly sorted
//!   sequence-key set (such as `BTreeMap` keys), proving contiguous emission
//!   `next_seq, next_seq + 1, ..., next_seq + k - 1` with zero gaps, zero
//!   duplicates, and maximal draining.
//! - [`ReorderVecBuffer`]: generic verified slot-indexed reorder buffer proving
//!   contiguity, maximality, and no-drop/no-duplicate preservation.
//! - [`reorder_permutation`]: streaming insert-and-drain proof that **any**
//!   permutation of `0..n` inserted in any order emits `0, 1, ..., n - 1` in
//!   exact ascending order with zero drops and zero duplicates.

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// Sequence cursor and pending-item counter for an ordered stream collector.
///
/// Paired with a `BTreeMap<usize, T>` (or any key-indexed buffer) in
/// `linkml-map-pipeline::driver`: every accepted arrival increments
/// `pending_count`, and every drained head item atomically returns the emitted
/// sequence index (`old(self).next_seq`) while advancing `next_seq` by 1 and
/// decrementing `pending_count` by 1.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ReorderTracker {
    next_seq: usize,
    pending_count: usize,
}

crate::verus_only! {
    impl ReorderTracker {
        pub closed spec fn spec_next_seq(&self) -> usize {
            self.next_seq
        }

        pub closed spec fn spec_pending_count(&self) -> usize {
            self.pending_count
        }
    }
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
impl Default for ReorderTracker {
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures
            res.spec_next_seq() == 0,
            res.spec_pending_count() == 0,
    ))]
    fn default() -> Self {
        Self::new()
    }
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
impl ReorderTracker {
    /// Create a fresh tracker starting at sequence index `0` with no pending items.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures
            res.spec_next_seq() == 0,
            res.spec_pending_count() == 0,
    ))]
    pub fn new() -> Self {
        Self {
            next_seq: 0,
            pending_count: 0,
        }
    }

    /// The next sequence index expected to be emitted.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures res == self.spec_next_seq(),
    ))]
    pub fn next_seq(&self) -> usize {
        self.next_seq
    }

    /// Number of buffered out-of-order entries currently tracked.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures res == self.spec_pending_count(),
    ))]
    pub fn pending_count(&self) -> usize {
        self.pending_count
    }

    /// True when no out-of-order entries are buffered.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures res == (self.spec_pending_count() == 0),
    ))]
    pub fn is_empty(&self) -> bool {
        self.pending_count == 0
    }

    /// True when `seq` is at or ahead of the emission cursor (`seq >= next_seq`).
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures res == (seq >= self.spec_next_seq()),
    ))]
    pub fn accepts(&self, seq: usize) -> bool {
        seq >= self.next_seq
    }

    /// Record an incoming item with sequence index `seq`.
    ///
    /// Returns `true` and increments `pending_count` when `seq >= next_seq` and
    /// `pending_count < usize::MAX`. Rejects stale sequence numbers (`seq < next_seq`)
    /// or counter overflow without mutating state.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures
            final(self).spec_next_seq() == old(self).spec_next_seq(),
            res == (seq >= old(self).spec_next_seq() && old(self).spec_pending_count() < usize::MAX),
            res ==> final(self).spec_pending_count() == old(self).spec_pending_count() + 1,
            !res ==> final(self).spec_pending_count() == old(self).spec_pending_count(),
    ))]
    pub fn on_insert(&mut self, seq: usize) -> bool {
        if seq >= self.next_seq && self.pending_count < usize::MAX {
            self.pending_count += 1;
            true
        } else {
            false
        }
    }

    /// Advance the emission cursor by one item when the backing buffer holds
    /// `self.next_seq()` (`has_next == true`).
    ///
    /// Returns `Some(emitted_seq)` where `emitted_seq == old(self).next_seq` and
    /// `final(self).next_seq == old(self).next_seq + 1`, eliminating any need for
    /// callers to subtract `1` from `next_seq` (zero underflow risk).
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures
            match res {
                Some(emitted) => {
                    has_next
                        && old(self).spec_pending_count() > 0
                        && old(self).spec_next_seq() < usize::MAX
                        && emitted == old(self).spec_next_seq()
                        && final(self).spec_next_seq() == old(self).spec_next_seq() + 1
                        && final(self).spec_pending_count() == old(self).spec_pending_count() - 1
                        && final(self).spec_next_seq() > old(self).spec_next_seq()
                }
                None => {
                    (!has_next || old(self).spec_pending_count() == 0 || old(self).spec_next_seq() == usize::MAX)
                        && final(self).spec_next_seq() == old(self).spec_next_seq()
                        && final(self).spec_pending_count() == old(self).spec_pending_count()
                }
            },
    ))]
    pub fn try_pop_next(&mut self, has_next: bool) -> Option<usize> {
        if has_next && self.pending_count > 0 && self.next_seq < usize::MAX {
            let emitted = self.next_seq;
            self.next_seq = emitted + 1;
            self.pending_count -= 1;
            Some(emitted)
        } else {
            None
        }
    }
}

crate::verus_only! {
    /// True when `s` is strictly increasing (no duplicates, sorted ascending).
    pub open spec fn is_strictly_sorted(s: Seq<usize>) -> bool {
        forall|i: int, j: int| 0 <= i < j < s.len() ==> s[i] < s[j]
    }

    pub open spec fn drain_seqs_inv(next_seq: usize, sorted_pending: Seq<usize>, cur: usize, idx: usize) -> bool {
        idx <= sorted_pending.len()
            && cur == next_seq + idx
            && next_seq as int + sorted_pending.len() <= usize::MAX as int
            && is_strictly_sorted(sorted_pending)
            && (forall|i: int| 0 <= i < sorted_pending.len() ==> sorted_pending[i] >= next_seq)
            && (forall|i: int| 0 <= i < idx as int ==> sorted_pending[i] == next_seq + i)
    }
}

/// Given the current cursor `next_seq` and a strictly sorted slice of pending
/// sequence numbers (all `>= next_seq`), compute `(new_next_seq, drained_count)`
/// for the longest contiguous prefix `next_seq, next_seq + 1, ..., next_seq + k - 1`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    requires
        is_strictly_sorted(sorted_pending@),
        forall|i: int| 0 <= i < sorted_pending@.len() ==> sorted_pending@[i] >= next_seq,
        next_seq as int + sorted_pending@.len() <= usize::MAX as int,
    ensures
        res.1 <= sorted_pending@.len(),
        res.0 == next_seq + res.1,
        forall|i: int| 0 <= i < res.1 as int ==> sorted_pending@[i] == next_seq + i,
        res.1 == sorted_pending@.len() || sorted_pending@[res.1 as int] > res.0,
))]
pub fn drain_ready_seqs(next_seq: usize, sorted_pending: &[usize]) -> (usize, usize) {
    let mut cur = next_seq;
    let mut idx: usize = 0;

    while idx < sorted_pending.len() && sorted_pending[idx] == cur {
        #[cfg(verus_keep_ghost)]
        invariant([drain_seqs_inv(next_seq, sorted_pending.view(), cur, idx)]);
        #[cfg(verus_keep_ghost)]
        decreases(sorted_pending.len() - idx);

        cur += 1;
        idx += 1;
    }

    #[cfg(verus_keep_ghost)]
    proof! {
        if idx < sorted_pending@.len() {
            if idx == 0 {
                assert(sorted_pending@[0] >= next_seq);
                assert(sorted_pending@[0] != cur);
                assert(sorted_pending@[0] > cur);
            } else {
                assert(sorted_pending@[(idx - 1) as int] == next_seq + (idx - 1));
                assert(sorted_pending@[(idx - 1) as int] < sorted_pending@[idx as int]);
                assert(sorted_pending@[idx as int] != cur);
                assert(sorted_pending@[idx as int] > cur);
            }
        }
    }

    (cur, idx)
}

/// Dual-compilation helper: swap `val` into `v[idx]`, returning the previous element.
#[allow(clippy::ptr_arg)]
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    requires
        idx < old(v).len(),
    ensures
        final(v)@.len() == old(v)@.len(),
        final(v)@ == old(v)@.update(idx as int, val),
        res == old(v)@[idx as int],
))]
fn swap_slot<T>(v: &mut Vec<Option<T>>, idx: usize, val: Option<T>) -> Option<T> {
    #[cfg(verus_keep_ghost)]
    {
        let mut tmp = val;
        v.set_and_swap(idx, &mut tmp);
        tmp
    }
    #[cfg(not(verus_keep_ghost))]
    {
        std::mem::replace(&mut v[idx], val)
    }
}

/// Verified slot-indexed reorder buffer for a bounded sequence window `0..capacity`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone)]
pub struct ReorderVecBuffer<T> {
    slots: Vec<Option<T>>,
    next_seq: usize,
}

crate::verus_only! {
    impl<T> ReorderVecBuffer<T> {
        pub closed spec fn spec_slots(&self) -> Seq<Option<T>> {
            self.slots@
        }

        pub closed spec fn spec_capacity(&self) -> int {
            self.slots@.len() as int
        }

        pub closed spec fn spec_next_seq(&self) -> usize {
            self.next_seq
        }

        /// Buffer invariant:
        /// - `next_seq <= slots.len()`
        /// - every already-emitted slot `i < next_seq` is empty (`None`).
        pub open spec fn inv(&self) -> bool {
            self.spec_next_seq() as int <= self.spec_capacity()
                && forall|i: int| 0 <= i < self.spec_next_seq() as int ==>
                    self.spec_slots()[i].is_none()
        }
    }

    pub open spec fn vec_new_inv<T>(slots: Seq<Option<T>>, capacity: usize, i: usize) -> bool {
        i <= capacity
            && slots.len() == i as int
            && forall|k: int| 0 <= k < i as int ==> slots[k].is_none()
    }

    pub open spec fn drain_ready_inv<T>(
        orig_slots: Seq<Option<T>>,
        orig_next: usize,
        orig_out: Seq<(usize, T)>,
        buf: &ReorderVecBuffer<T>,
        out: Seq<(usize, T)>,
        drained: usize,
    ) -> bool {
        buf.inv()
            && buf.spec_capacity() == orig_slots.len()
            && buf.spec_next_seq() == orig_next + drained
            && out.len() == orig_out.len() + drained
            && (forall|i: int| 0 <= i < orig_out.len() ==> out[i] == orig_out[i])
            && (forall|k: int| 0 <= k < drained as int ==>
                (#[trigger] out[orig_out.len() + k]).0 == orig_next + k
                    && Some(out[orig_out.len() + k].1) == orig_slots[orig_next + k])
            && (forall|s: int| buf.spec_next_seq() as int <= s < buf.spec_capacity() ==>
                (#[trigger] buf.spec_slots()[s]) == orig_slots[s])
    }
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
impl<T> ReorderVecBuffer<T> {
    /// Allocate a reorder buffer for sequence indices `0..capacity`.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures
            res.inv(),
            res.spec_capacity() == capacity as int,
            res.spec_next_seq() == 0,
            forall|i: int| 0 <= i < capacity as int ==> res.spec_slots()[i].is_none(),
    ))]
    pub fn new(capacity: usize) -> Self {
        let mut slots: Vec<Option<T>> = Vec::with_capacity(capacity);
        let mut i: usize = 0;

        while i < capacity {
            #[cfg(verus_keep_ghost)]
            invariant([vec_new_inv(slots.view(), capacity, i)]);
            #[cfg(verus_keep_ghost)]
            decreases(capacity - i);

            slots.push(None);
            i += 1;
        }

        Self { slots, next_seq: 0 }
    }

    /// Total slot capacity of the buffer.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures res as int == self.spec_capacity(),
    ))]
    pub fn capacity(&self) -> usize {
        self.slots.len()
    }

    /// Next sequence index expected to be emitted.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures res == self.spec_next_seq(),
    ))]
    pub fn next_seq(&self) -> usize {
        self.next_seq
    }

    /// Insert `item` at sequence index `seq`.
    ///
    /// Succeeds (returns `true`) iff `next_seq <= seq < capacity` and slot `seq`
    /// is currently empty. Out-of-range, stale, or duplicate inserts return
    /// `false` without mutating the buffer.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).spec_capacity() == old(self).spec_capacity(),
            final(self).spec_next_seq() == old(self).spec_next_seq(),
            res == (old(self).spec_next_seq() <= seq
                && (seq as int) < old(self).spec_capacity()
                && old(self).spec_slots()[seq as int].is_none()),
            res ==> final(self).spec_slots() == old(self).spec_slots().update(seq as int, Some(item)),
            !res ==> final(self).spec_slots() == old(self).spec_slots(),
    ))]
    pub fn insert(&mut self, seq: usize, item: T) -> bool {
        if seq >= self.next_seq && seq < self.slots.len() && self.slots[seq].is_none() {
            let _ = swap_slot(&mut self.slots, seq, Some(item));
            true
        } else {
            false
        }
    }

    /// Pop the next in-order item if present at `self.next_seq()`.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).spec_capacity() == old(self).spec_capacity(),
            match res {
                Some((emitted_seq, item)) => {
                    (old(self).spec_next_seq() as int) < old(self).spec_capacity()
                        && old(self).spec_slots()[old(self).spec_next_seq() as int] == Some(item)
                        && emitted_seq == old(self).spec_next_seq()
                        && final(self).spec_next_seq() == old(self).spec_next_seq() + 1
                        && final(self).spec_slots() == old(self).spec_slots().update(emitted_seq as int, None)
                }
                None => {
                    (old(self).spec_next_seq() as int == old(self).spec_capacity()
                        || old(self).spec_slots()[old(self).spec_next_seq() as int].is_none())
                        && final(self).spec_next_seq() == old(self).spec_next_seq()
                        && final(self).spec_slots() == old(self).spec_slots()
                }
            },
    ))]
    pub fn pop_next(&mut self) -> Option<(usize, T)> {
        if self.next_seq < self.slots.len() && self.slots[self.next_seq].is_some() {
            let emitted = self.next_seq;
            let taken = swap_slot(&mut self.slots, emitted, None);
            self.next_seq = emitted + 1;
            #[allow(clippy::manual_map)]
            match taken {
                Some(item) => Some((emitted, item)),
                None => None,
            }
        } else {
            None
        }
    }

    /// Drain all contiguous ready items starting from `self.next_seq()` into `out`,
    /// returning the number of items drained.
    #[cfg_attr(verus_keep_ghost, verus_spec(drained =>
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).spec_capacity() == old(self).spec_capacity(),
            final(self).spec_next_seq() == old(self).spec_next_seq() + drained,
            final(out)@.len() == old(out)@.len() + drained,
            forall|i: int| 0 <= i < old(out)@.len() ==> final(out)@[i] == old(out)@[i],
            forall|k: int| 0 <= k < drained as int ==>
                (#[trigger] final(out)@[old(out)@.len() + k]).0 == old(self).spec_next_seq() + k
                    && Some(final(out)@[old(out)@.len() + k].1) == old(self).spec_slots()[old(self).spec_next_seq() + k],
            forall|s: int| final(self).spec_next_seq() as int <= s < final(self).spec_capacity() ==>
                (#[trigger] final(self).spec_slots()[s]) == old(self).spec_slots()[s],
            final(self).spec_next_seq() as int == final(self).spec_capacity()
                || final(self).spec_slots()[final(self).spec_next_seq() as int].is_none(),
    ))]
    pub fn drain_ready(&mut self, out: &mut Vec<(usize, T)>) -> usize {
        let mut drained: usize = 0;

        while self.next_seq < self.slots.len() && self.slots[self.next_seq].is_some() {
            #[cfg(verus_keep_ghost)]
            invariant([drain_ready_inv(
                old(self).spec_slots(),
                old(self).spec_next_seq(),
                old(out).view(),
                self,
                out.view(),
                drained,
            )]);
            #[cfg(verus_keep_ghost)]
            decreases(self.slots.len() - self.next_seq);

            if let Some(pair) = self.pop_next() {
                out.push(pair);
                drained += 1;
            }
        }

        drained
    }
}

crate::verus_only! {
    /// True when `seqs` is a permutation of `0..n`: length `n`, every element in
    /// `0..n`, and all elements pairwise distinct.
    pub open spec fn is_permutation_of_range(seqs: Seq<usize>, n: int) -> bool {
        seqs.len() == n
            && (forall|i: int| 0 <= i < n ==> (seqs[i] as int) < n)
            && (forall|i: int, j: int| 0 <= i < j < n ==> seqs[i] != seqs[j])
    }

    /// True when `val` appears in `seqs[0..len]`.
    pub open spec fn appears_in_prefix(seqs: Seq<usize>, len: int, val: int) -> bool {
        exists|j: int| 0 <= j < len && seqs[j] as int == val
    }

    pub open spec fn perm_loop_inv(
        seqs: Seq<usize>,
        n: usize,
        i: usize,
        buf: &ReorderVecBuffer<usize>,
        emitted: Seq<(usize, usize)>,
    ) -> bool {
        i <= n
            && n == seqs.len()
            && is_permutation_of_range(seqs, n as int)
            && buf.inv()
            && buf.spec_capacity() == n as int
            && emitted.len() == buf.spec_next_seq() as int
            && (forall|k: int| 0 <= k < emitted.len() ==>
                (#[trigger] emitted[k]).0 == k as usize && emitted[k].1 == k as usize)
            && (forall|s: int| 0 <= s < buf.spec_next_seq() as int ==>
                #[trigger] appears_in_prefix(seqs, i as int, s))
            && (forall|s: int| buf.spec_next_seq() as int <= s < n as int ==>
                ((#[trigger] buf.spec_slots()[s]).is_some() <==> appears_in_prefix(seqs, i as int, s)))
            && (forall|s: int| buf.spec_next_seq() as int <= s < n as int && (#[trigger] buf.spec_slots()[s]).is_some() ==>
                buf.spec_slots()[s] == Some(s as usize))
            && (buf.spec_next_seq() as int == n as int
                || buf.spec_slots()[buf.spec_next_seq() as int].is_none())
    }

    pub open spec fn extract_loop_inv(
        n: usize,
        emitted: Seq<(usize, usize)>,
        out: Seq<usize>,
        k: usize,
    ) -> bool {
        k <= emitted.len()
            && emitted.len() == n as int
            && out.len() == k as int
            && (forall|j: int| 0 <= j < emitted.len() ==> (#[trigger] emitted[j]).0 == j as usize)
            && (forall|j: int| 0 <= j < k as int ==> out[j] == j as usize)
    }

    /// Pigeonhole lemma: any injective sequence of `n` elements in `0..n` is
    /// surjective onto `0..n` (every `target` in `0..n` appears in `seqs`).
    pub proof fn lemma_permutation_surjective(seqs: Seq<usize>, n: int, target: int)
        requires
            is_permutation_of_range(seqs, n),
            0 <= target < n,
        ensures
            appears_in_prefix(seqs, n, target),
        decreases n,
    {
        if n == 1 {
            assert(seqs[0] as int == 0);
            assert(target == 0);
            assert(0 <= 0 < n && seqs[0] as int == target);
        } else {
            let last = seqs[n - 1] as int;
            if last == target {
                assert(0 <= n - 1 < n && seqs[n - 1] as int == target);
            } else {
                // Build a permutation of `0..(n - 1)` by remapping any occurrence
                // of `n - 1` to `last`, then apply induction.
                let prefix = seqs.subrange(0, n - 1);
                let remapped = Seq::new((n - 1) as nat, |i: int|
                    if prefix[i] as int == n - 1 {
                        seqs[n - 1]
                    } else {
                        prefix[i]
                    }
                );

                assert(is_permutation_of_range(remapped, n - 1)) by {
                    assert(remapped.len() == n - 1);
                    assert forall|i: int| 0 <= i < n - 1 implies (remapped[i] as int) < n - 1 by {
                        assert(prefix[i] == seqs[i]);
                        assert(seqs[i] != seqs[n - 1]);
                        if prefix[i] as int == n - 1 {
                            assert(last < n);
                            assert(last != n - 1);
                        }
                    };
                    assert forall|i: int, j: int| 0 <= i < j < n - 1 implies remapped[i] != remapped[j] by {
                        assert(prefix[i] == seqs[i]);
                        assert(prefix[j] == seqs[j]);
                        assert(seqs[i] != seqs[j]);
                        assert(seqs[i] != seqs[n - 1]);
                        assert(seqs[j] != seqs[n - 1]);
                    };
                };

                let mapped_target = if target == n - 1 { last } else { target };
                assert(0 <= mapped_target < n - 1) by {
                    if target == n - 1 {
                        assert(last != n - 1);
                    }
                };

                lemma_permutation_surjective(remapped, n - 1, mapped_target);
                let j = choose|j: int| 0 <= j < n - 1 && remapped[j] as int == mapped_target;
                assert(prefix[j] == seqs[j]);
                if target == n - 1 {
                    // `remapped[j] == last`, and since `seqs[j] != last`, we must have `prefix[j] == n - 1`.
                    assert(seqs[j] != seqs[n - 1]);
                    assert(seqs[j] as int == n - 1);
                    assert(0 <= j < n && seqs[j] as int == target);
                } else {
                    // `mapped_target == target != last`, so `remapped[j] != last`, hence `prefix[j] != n - 1`.
                    assert(remapped[j] as int != last);
                    assert(prefix[j] as int != n - 1);
                    assert(seqs[j] as int == target);
                    assert(0 <= j < n && seqs[j] as int == target);
                }
            }
        }
    }
}

/// Stream any permutation of `0..n` through [`ReorderVecBuffer`] (inserting each
/// element and draining ready contiguous items immediately) and return the
/// emitted sequence.
///
/// Formally proven to emit `[0, 1, ..., n - 1]` in exact ascending order with
/// zero drops and zero duplicates.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    requires
        is_permutation_of_range(seqs@, seqs@.len() as int),
    ensures
        res@.len() == seqs@.len(),
        forall|k: int| 0 <= k < res@.len() ==> res@[k] == k as usize,
))]
pub fn reorder_permutation(seqs: &[usize]) -> Vec<usize> {
    let n = seqs.len();
    let mut buf: ReorderVecBuffer<usize> = ReorderVecBuffer::new(n);
    let mut emitted: Vec<(usize, usize)> = Vec::with_capacity(n);
    let mut i: usize = 0;

    while i < n {
        #[cfg(verus_keep_ghost)]
        invariant([perm_loop_inv(seqs.view(), n, i, &buf, emitted.view())]);
        #[cfg(verus_keep_ghost)]
        decreases(n - i);

        let s = seqs[i];
        let pre_next = buf.next_seq();

        #[cfg(verus_keep_ghost)]
        proof! {
            // Because `seqs` has distinct elements, `s` has not appeared in `seqs[0..i]`.
            assert(!appears_in_prefix(seqs@, i as int, s as int)) by {
                if appears_in_prefix(seqs@, i as int, s as int) {
                    let j = choose|j: int| 0 <= j < i as int && seqs@[j] as int == s as int;
                    assert(seqs@[j] != seqs@[i as int]);
                }
            };
            // Therefore `s >= buf.spec_next_seq()` and `buf.spec_slots()[s]` is `None`.
            assert(s >= buf.spec_next_seq());
            assert(buf.spec_slots()[s as int].is_none());
        }

        let _inserted = buf.insert(s, s);

        #[cfg(verus_keep_ghost)]
        proof! {
            assert(_inserted);
            assert forall|x: int| pre_next as int <= x < n as int implies
                (buf.spec_slots()[x].is_some() <==> appears_in_prefix(seqs@, (i + 1) as int, x)) by {
                if x == s as int {
                    assert(buf.spec_slots()[x].is_some());
                    assert(0 <= (i as int) < ((i + 1) as int) && seqs@[i as int] as int == x);
                } else {
                    assert(buf.spec_slots()[x].is_some() <==> appears_in_prefix(seqs@, i as int, x));
                    if appears_in_prefix(seqs@, i as int, x) {
                        let j = choose|j: int| 0 <= j < i as int && seqs@[j] as int == x;
                        assert(0 <= j < ((i + 1) as int) && seqs@[j] as int == x);
                    }
                    if appears_in_prefix(seqs@, (i + 1) as int, x) {
                        let j = choose|j: int| 0 <= j < (i + 1) as int && seqs@[j] as int == x;
                        assert(j != i as int);
                        assert(0 <= j < (i as int) && seqs@[j] as int == x);
                    }
                }
            };
        }

        let _drained = buf.drain_ready(&mut emitted);

        #[cfg(verus_keep_ghost)]
        proof! {
            assert forall|k: int| 0 <= k < emitted@.len() implies
                (#[trigger] emitted@[k]).0 == k as usize && emitted@[k].1 == k as usize by {
                if k >= pre_next as int {
                    let off = k - pre_next as int;
                    assert(0 <= off < _drained as int);
                    assert(emitted@[pre_next as int + off].0 == pre_next + off);
                    assert(emitted@[k].0 == k as usize);
                }
            };
            assert forall|x: int| 0 <= x < buf.spec_next_seq() as int implies
                #[trigger] appears_in_prefix(seqs@, (i + 1) as int, x) by {
                if x < pre_next as int {
                    assert(appears_in_prefix(seqs@, i as int, x));
                    let j = choose|j: int| 0 <= j < i as int && seqs@[j] as int == x;
                    assert(0 <= j < ((i + 1) as int) && seqs@[j] as int == x);
                } else {
                    let off = x - pre_next as int;
                    assert(0 <= off < _drained as int);
                    assert(emitted@[pre_next as int + off].0 == pre_next + off);
                }
            };
        }

        let _ = pre_next;
        i += 1;
    }

    #[cfg(verus_keep_ghost)]
    proof! {
        if buf.spec_next_seq() < n {
            lemma_permutation_surjective(seqs@, n as int, buf.spec_next_seq() as int);
            assert(appears_in_prefix(seqs@, n as int, buf.spec_next_seq() as int));
            assert(buf.spec_slots()[buf.spec_next_seq() as int].is_some());
        }
    }

    let mut out: Vec<usize> = Vec::with_capacity(emitted.len());
    let mut k: usize = 0;

    while k < emitted.len() {
        #[cfg(verus_keep_ghost)]
        invariant([extract_loop_inv(n, emitted.view(), out.view(), k)]);
        #[cfg(verus_keep_ghost)]
        decreases(emitted.len() - k);

        out.push(emitted[k].0);
        k += 1;
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracker_in_order_and_out_of_order() {
        let mut t = ReorderTracker::new();
        assert_eq!(t.next_seq(), 0);
        assert_eq!(t.pending_count(), 0);
        assert!(t.is_empty());

        // Arrive 2, then 0, then 1.
        assert!(t.on_insert(2));
        assert_eq!(t.pending_count(), 1);
        assert_eq!(t.try_pop_next(false), None);

        assert!(t.on_insert(0));
        assert_eq!(t.pending_count(), 2);
        assert_eq!(t.try_pop_next(true), Some(0));
        assert_eq!(t.next_seq(), 1);
        assert_eq!(t.pending_count(), 1);

        // Stale sequence 0 is rejected.
        assert!(!t.accepts(0));
        assert!(!t.on_insert(0));
        assert_eq!(t.pending_count(), 1);

        assert!(t.on_insert(1));
        assert_eq!(t.try_pop_next(true), Some(1));
        assert_eq!(t.try_pop_next(true), Some(2));
        assert_eq!(t.try_pop_next(false), None);
        assert_eq!(t.next_seq(), 3);
        assert!(t.is_empty());
    }

    #[test]
    fn tracker_overflow_and_underflow_guards() {
        let mut t = ReorderTracker::new();
        // Popping when pending_count == 0 never underflows.
        assert_eq!(t.try_pop_next(true), None);
        assert_eq!(t.next_seq(), 0);
        assert_eq!(t.pending_count(), 0);
    }

    #[test]
    fn drain_ready_seqs_contiguous_and_gaps() {
        assert_eq!(drain_ready_seqs(0, &[]), (0, 0));
        assert_eq!(drain_ready_seqs(0, &[1, 2, 3]), (0, 0));
        assert_eq!(drain_ready_seqs(0, &[0, 1, 2, 5, 6]), (3, 3));
        assert_eq!(drain_ready_seqs(5, &[5, 6, 7]), (8, 3));
    }

    #[test]
    fn reorder_vec_buffer_and_permutations() {
        let mut buf = ReorderVecBuffer::new(4);
        assert!(buf.insert(3, "d"));
        assert!(buf.insert(1, "b"));
        let mut out = Vec::new();
        assert_eq!(buf.drain_ready(&mut out), 0);
        assert!(buf.insert(0, "a"));
        assert_eq!(buf.drain_ready(&mut out), 2);
        assert_eq!(out, vec![(0, "a"), (1, "b")]);
        // Duplicate/stale insert rejected.
        assert!(!buf.insert(0, "dup"));
        assert!(!buf.insert(3, "dup"));
        assert!(buf.insert(2, "c"));
        assert_eq!(buf.drain_ready(&mut out), 2);
        assert_eq!(out, vec![(0, "a"), (1, "b"), (2, "c"), (3, "d")]);
    }

    #[test]
    fn reorder_permutation_exhaustive_small() {
        assert_eq!(reorder_permutation(&[]), Vec::<usize>::new());
        assert_eq!(reorder_permutation(&[0]), vec![0]);
        assert_eq!(reorder_permutation(&[2, 0, 1]), vec![0, 1, 2]);
        assert_eq!(reorder_permutation(&[4, 2, 0, 3, 1]), vec![0, 1, 2, 3, 4]);
    }
}
