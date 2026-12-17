//! Verified reorder buffer for the ordered collector in `linkml-map-pipeline::driver`.
//!
//! Workers finish rows out of order; the collector must write them in input
//! order. [`ReorderBuffer`] holds each finished row under its sequence number
//! until every earlier row has been emitted, then hands out the longest ready
//! run. It is a ring of `capacity` slots: sequence number `s` lives in slot
//! `s % capacity`, and only `next_seq .. next_seq + capacity` can be pending.
//! The driver keeps every row it dispatches inside that window (see
//! `stream_segment`), so the buffer never holds more than `capacity` rows.
//!
//! Verus proves, against the abstract view `spec_pending(s)` (the row pending
//! under sequence number `s`):
//! - [`ReorderBuffer::drain_ready`] emits `next_seq, next_seq + 1, ...` in
//!   order, each with the row that was pending under it, and removes them; it
//!   stops only at a missing row, so a row whose predecessors have all arrived
//!   is emitted by the drain that follows its arrival.
//! - `next_seq` starts at 0 and changes only by draining, one per emitted row,
//!   so across a run the emitted sequence numbers are `0, 1, 2, ...` with no
//!   gap and no repeat.
//! - [`ReorderBuffer::insert`] never overwrites: a stale, duplicate,
//!   out-of-window or overflowing sequence number is refused with its reason
//!   and leaves the buffer unchanged.
//! - [`ReorderBuffer::is_empty`] is exact, so a row stuck behind one that
//!   never arrived is detected at the end of the stream.

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// Why [`ReorderBuffer::insert`] refused a row. The buffer is unchanged.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum InsertRefusal {
    /// `seq < next_seq`: that row has already been emitted.
    Stale,
    /// `seq == usize::MAX`: the sequence number after it does not exist.
    SeqOverflow,
    /// `seq >= next_seq + capacity`: the producer ran ahead of the window.
    BeyondWindow,
    /// A row is already pending under `seq`.
    Duplicate,
}

/// Ordered-emission buffer of at most `capacity` pending rows of type `T`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone)]
pub struct ReorderBuffer<T> {
    slots: Vec<Option<T>>,
    next_seq: usize,
}

crate::verus_only! {
    /// `s % cap` picks a different slot for each `s` in a window of `cap`
    /// consecutive sequence numbers.
    proof fn lemma_window_slots_distinct(base: int, cap: int, s: int, t: int)
        requires
            0 <= base,
            0 < cap,
            base <= s < base + cap,
            base <= t < base + cap,
            s % cap == t % cap,
        ensures
            s == t,
    {
        vstd::arithmetic::div_mod::lemma_fundamental_div_mod(s, cap);
        vstd::arithmetic::div_mod::lemma_fundamental_div_mod(t, cap);
        let (qs, qt) = (s / cap, t / cap);
        assert(cap * (qs - qt) == s - t) by (nonlinear_arith)
            requires s == cap * qs + s % cap, t == cap * qt + t % cap, s % cap == t % cap;
        assert(qs == qt) by (nonlinear_arith)
            requires cap * (qs - qt) == s - t, -cap < s - t < cap, 0 < cap;
    }

    /// Every slot `i` is the slot of some sequence number in the window
    /// `base .. base + cap` (of exactly one, by `lemma_window_slots_distinct`).
    proof fn lemma_window_slot_witness(base: int, cap: int, i: int) -> (s: int)
        requires
            0 <= base,
            0 < cap,
            0 <= i < cap,
        ensures
            base <= s < base + cap,
            s % cap == i,
    {
        vstd::arithmetic::div_mod::lemma_fundamental_div_mod(base, cap);
        vstd::arithmetic::div_mod::lemma_mod_bound(base, cap);
        let q = base / cap;
        let r = base % cap;
        assert(base == cap * q + r);
        assert(0 <= r < cap);
        let s = if i >= r { cap * q + i } else { cap * (q + 1) + i };
        assert(s == cap * (if i >= r { q } else { q + 1 }) + i) by (nonlinear_arith)
            requires s == if i >= r { cap * q + i } else { cap * (q + 1) + i };
        assert(base <= s < base + cap) by (nonlinear_arith)
            requires
                base == cap * q + r,
                0 <= r < cap,
                0 <= i < cap,
                s == if i >= r { cap * q + i } else { cap * (q + 1) + i };
        vstd::arithmetic::div_mod::lemma_fundamental_div_mod_converse(
            s, cap, if i >= r { q } else { q + 1 }, i);
        s
    }

    /// Sliding the window by one: sequence number `base + cap` enters in the
    /// slot that `base` leaves.
    proof fn lemma_window_slot_reused(base: int, cap: int)
        requires
            0 <= base,
            0 < cap,
        ensures
            (base + cap) % cap == base % cap,
    {
        vstd::arithmetic::div_mod::lemma_mod_add_multiples_vanish(base, cap);
    }

    /// The row held for sequence number `s` by a ring `slots` whose window
    /// starts at `next`.
    pub closed spec fn pending_in<T>(slots: Seq<Option<T>>, next: usize, s: int) -> Option<T> {
        if next <= s < next + slots.len() {
            slots[s % (slots.len() as int)]
        } else {
            None
        }
    }

    impl<T> ReorderBuffer<T> {
        /// The next sequence number to emit; every lower one has been emitted.
        pub closed spec fn spec_next_seq(&self) -> usize {
            self.next_seq
        }

        /// How many sequence numbers past `next_seq` may be pending.
        pub closed spec fn spec_capacity(&self) -> nat {
            self.slots@.len()
        }

        /// The raw ring; only the loop invariant of `drain_ready` reads it.
        pub closed spec fn spec_slots(&self) -> Seq<Option<T>> {
            self.slots@
        }

        /// The row pending under sequence number `s`, if any.
        pub closed spec fn spec_pending(&self, s: int) -> Option<T> {
            pending_in(self.slots@, self.next_seq, s)
        }

        /// Every sequence number from `next_seq` up to and including `s` has a
        /// pending row.
        pub open spec fn ready_through(&self, s: int) -> bool {
            self.spec_next_seq() <= s
                && forall|t: int| self.spec_next_seq() <= t <= s ==> (#[trigger] self.spec_pending(t)).is_some()
        }

        /// Invariant: at least one slot; nothing pending below `next_seq` (those
        /// rows were emitted and cannot be emitted again); nothing pending at
        /// `usize::MAX`, so emitting a pending row can always advance `next_seq`.
        pub open spec fn inv(&self) -> bool {
            self.spec_capacity() > 0
                && forall|s: int| #[trigger] self.spec_pending(s).is_some()
                    ==> self.spec_next_seq() <= s < usize::MAX
        }
    }
}

crate::verus_only! {
    pub open spec fn new_inv<T>(slots: Seq<Option<T>>, capacity: usize, i: usize) -> bool {
        i <= capacity
            && slots.len() == i as int
            && forall|k: int| 0 <= k < i as int ==> (#[trigger] slots[k]).is_none()
    }

    /// `cur` and `out` after moving `drained` rows out of the buffer whose ring
    /// was `start_slots` at `start_next`.
    pub open spec fn drain_inv<T>(
        start_slots: Seq<Option<T>>,
        start_next: usize,
        out_start: Seq<(usize, T)>,
        cur: &ReorderBuffer<T>,
        out: Seq<(usize, T)>,
        drained: usize,
    ) -> bool {
        cur.inv()
            && cur.spec_capacity() == start_slots.len()
            && cur.spec_next_seq() == start_next + drained
            && out.len() == out_start.len() + drained
            && (forall|i: int| 0 <= i < out_start.len() ==> out[i] == out_start[i])
            && (forall|k: int| 0 <= k < drained ==> {
                let (seq, item) = #[trigger] out[out_start.len() + k];
                seq == start_next + k && pending_in(start_slots, start_next, seq as int) == Some(item)
            })
            && (forall|s: int| s >= cur.spec_next_seq() ==>
                #[trigger] cur.spec_pending(s) == pending_in(start_slots, start_next, s))
    }

    pub closed spec fn scan_empty_inv<T>(buf: &ReorderBuffer<T>, cap: usize, i: usize) -> bool {
        buf.inv()
            && cap == buf.spec_capacity()
            && i <= cap
            && forall|k: int| 0 <= k < i as int ==> (#[trigger] buf.slots@[k]).is_none()
    }
}

/// Swap `val` into `v[idx]` and return the previous element.
#[allow(clippy::ptr_arg)]
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    requires
        idx < old(v).len(),
    ensures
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

#[cfg_attr(verus_keep_ghost, verus_verify)]
impl<T> ReorderBuffer<T> {
    /// An empty buffer expecting sequence number 0, with room for `capacity`
    /// pending rows (at least one).
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures
            res.inv(),
            res.spec_next_seq() == 0,
            res.spec_capacity() == if capacity == 0 { 1 } else { capacity as nat },
            forall|s: int| (#[trigger] res.spec_pending(s)).is_none(),
    ))]
    pub fn new(capacity: usize) -> Self {
        let capacity = if capacity == 0 { 1 } else { capacity };
        let mut slots: Vec<Option<T>> = Vec::with_capacity(capacity);
        let mut i: usize = 0;
        while i < capacity {
            #[cfg(verus_keep_ghost)]
            invariant([new_inv(slots.view(), capacity, i)]);
            #[cfg(verus_keep_ghost)]
            decreases(capacity - i);

            slots.push(None);
            i += 1;
        }
        Self { slots, next_seq: 0 }
    }

    /// The next sequence number to emit.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures res == self.spec_next_seq(),
    ))]
    pub fn next_seq(&self) -> usize {
        self.next_seq
    }

    /// The window size: rows `next_seq .. next_seq + capacity` may be pending.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures res as nat == self.spec_capacity(),
    ))]
    pub fn capacity(&self) -> usize {
        self.slots.len()
    }

    /// Store `item` under sequence number `seq`, or refuse without changing
    /// anything. A row is never overwritten.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).spec_next_seq() == old(self).spec_next_seq(),
            final(self).spec_capacity() == old(self).spec_capacity(),
            (res == Err::<(), InsertRefusal>(InsertRefusal::Stale))
                <==> seq < old(self).spec_next_seq(),
            (res == Err::<(), InsertRefusal>(InsertRefusal::SeqOverflow))
                <==> seq == usize::MAX,
            (res == Err::<(), InsertRefusal>(InsertRefusal::BeyondWindow))
                <==> (old(self).spec_next_seq() <= seq < usize::MAX
                    && seq - old(self).spec_next_seq() >= old(self).spec_capacity()),
            (res == Err::<(), InsertRefusal>(InsertRefusal::Duplicate))
                <==> (seq < usize::MAX && old(self).spec_pending(seq as int).is_some()),
            res.is_ok() <==> (old(self).spec_next_seq() <= seq < usize::MAX
                && seq - old(self).spec_next_seq() < old(self).spec_capacity()
                && old(self).spec_pending(seq as int).is_none()),
            res.is_ok() ==> forall|s: int| #[trigger] final(self).spec_pending(s)
                == if s == seq as int { Some(item) } else { old(self).spec_pending(s) },
            res.is_err() ==> forall|s: int| #[trigger] final(self).spec_pending(s)
                == old(self).spec_pending(s),
    ))]
    pub fn insert(&mut self, seq: usize, item: T) -> Result<(), InsertRefusal> {
        if seq < self.next_seq {
            return Err(InsertRefusal::Stale);
        }
        if seq == usize::MAX {
            return Err(InsertRefusal::SeqOverflow);
        }
        let cap = self.slots.len();
        if seq - self.next_seq >= cap {
            return Err(InsertRefusal::BeyondWindow);
        }
        let idx = seq % cap;
        if self.slots[idx].is_some() {
            return Err(InsertRefusal::Duplicate);
        }
        let _ = swap_slot(&mut self.slots, idx, Some(item));
        #[cfg(verus_keep_ghost)]
        proof! {
            assert forall|s: int| #[trigger] self.spec_pending(s)
                == if s == seq as int { Some(item) } else { old(self).spec_pending(s) } by {
                if self.next_seq <= s < self.next_seq + cap && s != seq as int {
                    if s % (cap as int) == seq as int % (cap as int) {
                        lemma_window_slots_distinct(self.next_seq as int, cap as int, s, seq as int);
                    }
                }
            };
        }
        Ok(())
    }

    /// True when a row is pending under `next_seq`.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        requires
            self.inv(),
        ensures
            res == self.spec_pending(self.spec_next_seq() as int).is_some(),
    ))]
    fn head_ready(&self) -> bool {
        self.slots[self.next_seq % self.slots.len()].is_some()
    }

    /// Remove and return the row pending under `next_seq`, advancing
    /// `next_seq` by one; `None` (and no change) when that row has not arrived.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).spec_capacity() == old(self).spec_capacity(),
            match res {
                Some((seq, item)) => {
                    seq == old(self).spec_next_seq()
                        && old(self).spec_pending(seq as int) == Some(item)
                        && final(self).spec_next_seq() == seq + 1
                        && forall|s: int| #[trigger] final(self).spec_pending(s)
                            == if s == seq as int { None } else { old(self).spec_pending(s) }
                }
                None => {
                    old(self).spec_pending(old(self).spec_next_seq() as int).is_none()
                        && final(self).spec_next_seq() == old(self).spec_next_seq()
                        && forall|s: int| #[trigger] final(self).spec_pending(s)
                            == old(self).spec_pending(s)
                }
            },
    ))]
    fn pop_ready(&mut self) -> Option<(usize, T)> {
        let cap = self.slots.len();
        let seq = self.next_seq;
        let idx = seq % cap;
        // Leaves an empty slot as it is.
        let taken = swap_slot(&mut self.slots, idx, None);
        #[cfg(verus_keep_ghost)]
        proof! {
            if taken.is_none() {
                assert(self.slots@ =~= old(self).slots@);
                assert forall|s: int| #[trigger] self.spec_pending(s) == old(self).spec_pending(s) by {};
            }
        }
        let item = taken?;
        self.next_seq = seq + 1;
        #[cfg(verus_keep_ghost)]
        proof! {
            lemma_window_slot_reused(seq as int, cap as int);
            assert forall|s: int| #[trigger] self.spec_pending(s)
                == if s == seq as int { None } else { old(self).spec_pending(s) } by {
                if seq < s < seq + cap {
                    if s % (cap as int) == seq as int % (cap as int) {
                        lemma_window_slots_distinct(seq as int, cap as int, s, seq as int);
                    }
                }
            };
        }
        Some((seq, item))
    }

    /// Move every row that is now in order to the end of `out`, as
    /// `(seq, row)` pairs, and return how many were moved.
    ///
    /// The moved rows are `next_seq, next_seq + 1, ...` in that order, each the
    /// row that was pending under its sequence number; the drain stops only at
    /// a sequence number with no row, so any row whose predecessors are all
    /// present is moved.
    #[cfg_attr(verus_keep_ghost, verus_spec(drained =>
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).spec_capacity() == old(self).spec_capacity(),
            final(self).spec_next_seq() == old(self).spec_next_seq() + drained,
            final(out)@.len() == old(out)@.len() + drained,
            forall|i: int| 0 <= i < old(out)@.len() ==> final(out)@[i] == old(out)@[i],
            forall|k: int| 0 <= k < drained ==> {
                let (seq, item) = #[trigger] final(out)@[old(out)@.len() + k];
                seq == old(self).spec_next_seq() + k
                    && old(self).spec_pending(seq as int) == Some(item)
            },
            forall|s: int| s >= final(self).spec_next_seq() ==>
                #[trigger] final(self).spec_pending(s) == old(self).spec_pending(s),
            final(self).spec_pending(final(self).spec_next_seq() as int).is_none(),
            forall|s: int| #[trigger] old(self).ready_through(s) ==> s < final(self).spec_next_seq(),
    ))]
    pub fn drain_ready(&mut self, out: &mut Vec<(usize, T)>) -> usize {
        let mut drained: usize = 0;
        while self.head_ready() {
            #[cfg(verus_keep_ghost)]
            invariant([drain_inv(
                old(self).spec_slots(),
                old(self).spec_next_seq(),
                old(out).view(),
                self,
                out.view(),
                drained,
            )]);
            #[cfg(verus_keep_ghost)]
            decreases(usize::MAX - self.next_seq);

            if let Some(pair) = self.pop_ready() {
                out.push(pair);
                drained += 1;
            }
        }
        #[cfg(verus_keep_ghost)]
        proof! {
            let next = self.spec_next_seq() as int;
            assert forall|s: int| #[trigger] old(self).ready_through(s) implies s < next by {
                if s >= next {
                    assert(old(self).spec_pending(next).is_some());
                    assert(self.spec_pending(next) == old(self).spec_pending(next));
                }
            };
        }
        drained
    }

    /// True when no row is pending.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        requires
            self.inv(),
        ensures
            res == forall|s: int| (#[trigger] self.spec_pending(s)).is_none(),
    ))]
    pub fn is_empty(&self) -> bool {
        let cap = self.slots.len();
        let mut i: usize = 0;
        while i < cap {
            #[cfg(verus_keep_ghost)]
            invariant([scan_empty_inv(self, cap, i)]);
            #[cfg(verus_keep_ghost)]
            decreases(cap - i);

            if self.slots[i].is_some() {
                #[cfg(verus_keep_ghost)]
                proof! {
                    let s = lemma_window_slot_witness(self.next_seq as int, cap as int, i as int);
                    assert(self.spec_pending(s).is_some());
                }
                return false;
            }
            i += 1;
        }
        #[cfg(verus_keep_ghost)]
        proof! {
            assert forall|s: int| (#[trigger] self.spec_pending(s)).is_none() by {
                if self.next_seq <= s < self.next_seq + cap {
                    vstd::arithmetic::div_mod::lemma_mod_bound(s, cap as int);
                }
            };
        }
        true
    }
}

crate::verus_only! {
    /// Rows 2, 0, 1 arrive in that order into a three-slot window. The specs
    /// alone fix what each call returns: nothing is emitted until row 0
    /// arrives, a resent or out-of-window row is refused, and the run ends
    /// with rows 0, 1, 2 in order and nothing pending.
    fn example_out_of_order_arrivals() {
        let mut buf: ReorderBuffer<u8> = ReorderBuffer::new(3);
        let mut out: Vec<(usize, u8)> = Vec::new();

        // Row 2 arrives first: it is held, and nothing can be emitted.
        let r = buf.insert(2, 20);
        assert(r is Ok);
        let ghost before = buf;
        assert(before.spec_pending(0) is None);
        let n = buf.drain_ready(&mut out);
        assert(n == 0) by {
            if n > 0 {
                assert(out@[0 + 0int].0 == 0);
            }
        };

        // Row 0 arrives: it alone is emitted, because row 1 is still missing.
        let r = buf.insert(0, 0);
        assert(r is Ok);
        let ghost before = buf;
        assert(before.spec_pending(0) == Some(0u8));
        assert(before.spec_pending(1) is None);
        let n = buf.drain_ready(&mut out);
        assert(n == 1) by {
            assert(before.ready_through(0));
            if n > 1 {
                assert(out@[0 + 1int].0 == 1);
            }
        };
        assert(out@[0] == (0usize, 0u8));

        // A resent row, a second copy of a held row and a row too far ahead
        // are all refused.
        let r = buf.insert(0, 99);
        assert(r == Err::<(), InsertRefusal>(InsertRefusal::Stale));
        let r = buf.insert(2, 21);
        assert(r == Err::<(), InsertRefusal>(InsertRefusal::Duplicate));
        let r = buf.insert(4, 40);
        assert(r == Err::<(), InsertRefusal>(InsertRefusal::BeyondWindow));

        // Row 1 arrives: rows 1 and 2 follow row 0, and nothing is left.
        let r = buf.insert(1, 10);
        assert(r is Ok);
        let ghost before = buf;
        assert(before.spec_pending(1) == Some(10u8));
        assert(before.spec_pending(2) == Some(20u8));
        assert(before.spec_pending(3) is None);
        let n = buf.drain_ready(&mut out);
        assert(n == 2) by {
            assert(before.ready_through(2));
            if n > 2 {
                assert(out@[1 + 2int].0 == 3);
            }
        };
        assert(out@[1 + 0int] == (1usize, 10u8));
        assert(out@[1 + 1int] == (2usize, 20u8));
        let empty = buf.is_empty();
        assert(empty);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emits_in_order_after_out_of_order_arrivals() {
        let mut buf = ReorderBuffer::new(3);
        let mut out = Vec::new();
        assert_eq!(buf.insert(2, "c"), Ok(()));
        assert_eq!(buf.drain_ready(&mut out), 0);
        assert_eq!(buf.insert(0, "a"), Ok(()));
        assert_eq!(buf.drain_ready(&mut out), 1);
        assert_eq!(buf.insert(0, "a again"), Err(InsertRefusal::Stale));
        assert_eq!(buf.insert(2, "c again"), Err(InsertRefusal::Duplicate));
        assert_eq!(buf.insert(4, "e"), Err(InsertRefusal::BeyondWindow));
        assert!(!buf.is_empty());
        assert_eq!(buf.insert(1, "b"), Ok(()));
        assert_eq!(buf.drain_ready(&mut out), 2);
        assert_eq!(out, vec![(0, "a"), (1, "b"), (2, "c")]);
        assert!(buf.is_empty());
        assert_eq!(buf.next_seq(), 3);
    }

    #[test]
    fn ring_reuses_slots_across_many_windows() {
        let cap = 4;
        let mut buf = ReorderBuffer::new(cap);
        let mut out = Vec::new();
        // Each window of four arrives reversed.
        for base in (0..40).step_by(cap) {
            for seq in (base..base + cap).rev() {
                assert_eq!(buf.insert(seq, seq * 10), Ok(()));
                buf.drain_ready(&mut out);
            }
        }
        let expected: Vec<_> = (0..40).map(|s| (s, s * 10)).collect();
        assert_eq!(out, expected);
        assert!(buf.is_empty());
    }

    #[test]
    fn refuses_the_last_sequence_number_and_clamps_zero_capacity() {
        let mut buf = ReorderBuffer::new(0);
        assert_eq!(buf.capacity(), 1);
        assert_eq!(buf.insert(usize::MAX, ()), Err(InsertRefusal::SeqOverflow));
        assert_eq!(buf.insert(1, ()), Err(InsertRefusal::BeyondWindow));
        assert!(buf.is_empty());
    }
}
