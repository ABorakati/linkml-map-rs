//! Verified hash table of `linkml-map-core::pyset`: CPython 3.12.3's set table
//! (`Objects/setobject.c`) with its bookkeeping.
//!
//! [`SlotTable`] holds the slots, `fill` (active and dummy entries), `used`
//! (active entries) and the `pop` finger. Every operation that reads or
//! changes them is here; `pyset.rs` keeps only Python's key semantics, which
//! it passes in as a comparison closure (`set_eq`). Verus proves:
//! - **The table invariant** ([`SlotTable::wf`]): `fill` counts exactly the
//!   non-empty slots, `used` exactly the active ones, `fill < slots.len()`,
//!   and `slots.len()` is a power of two at least `MIN_SIZE`. Every
//!   constructor establishes it and every operation keeps it, growing first
//!   where CPython does (`fill * 5 >= mask * 3`), so the precondition of the
//!   probe loop ([`probe`], `probe_table_ok`) always holds.
//! - **CPython's layout.** Each operation is specified against
//!   `setobject.c`: `set_add_entry` puts a new key in the last dummy met
//!   before the first unused slot of its probe sequence, or in that unused
//!   slot, and resizes as `set_table_resize` does (to the smallest power of
//!   two above `minused`, reinserting the active entries in slot order, each
//!   at the first empty slot of its probe sequence); `set_discard_entry`
//!   leaves a dummy; `set_pop` takes the first active slot at or after the
//!   finger; `set_merge`'s two copying fast paths. Since a set iterates its
//!   slots in order, this fixes the iteration order.
//! - **No purity assumption.** The probe closure reads the slot vector through
//!   a shared borrow, so whether each slot is unused, a dummy or active is
//!   fixed for the whole probe. Whether an active entry equals the key is the
//!   comparison closure's answer at that visit; the specs say "an answer the
//!   comparison gave", so nothing assumes `set_eq` answers the same twice.

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg(verus_keep_ghost)]
use crate::pyset_probe::_VERUS_VERIFIED_probe;
use crate::pyset_probe::{
    MIN_SIZE, ProbeHit, SlotState, minused_for_add, needs_grow, next_capacity, next_finger, probe,
    probe_index,
};
#[cfg(verus_keep_ghost)]
use crate::pyset_probe::{
    answered, is_pow2, is_valid_mask, last_dummy_before, probe_table_ok, probed_past, reports,
    spec_before, spec_visits,
};

/// One slot of CPython's table.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug)]
pub enum Slot<K> {
    /// `key == NULL`: never used since the last resize.
    Empty,
    /// `key == dummy`: a deleted entry.
    Dummy,
    /// An active entry.
    Full { hash: i64, key: K },
}

/// `PySetObject`'s table: the slots (`table`, `mask + 1` of them), `fill`
/// (active + dummy), `used` (active) and the `pop` finger.
///
/// The fields are private and every operation keeps [`SlotTable::wf`], so
/// every table satisfies it.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug)]
pub struct SlotTable<K> {
    slots: Vec<Slot<K>>,
    fill: usize,
    used: usize,
    finger: usize,
}

/// The table would need more slots than a `usize` can count. A table that
/// large cannot be allocated, so this never happens; the operation changes
/// nothing.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct CapacityOverflow;

// Counting and laying out slots.
crate::verus_only! {
    /// What a probe sees in a slot, before comparing keys.
    pub open spec fn slot_kind<K>(s: Slot<K>) -> SlotState {
        match s {
            Slot::Empty => SlotState::Unused,
            Slot::Dummy => SlotState::Dummy,
            Slot::Full { .. } => SlotState::Other,
        }
    }

    /// The table [`probe`] runs over.
    pub open spec fn kinds<K>(s: Seq<Slot<K>>) -> Seq<SlotState> {
        Seq::new(s.len(), |i: int| slot_kind(s[i]))
    }

    /// The hash of an active entry.
    pub open spec fn slot_hash<K>(s: Slot<K>) -> i64 {
        match s {
            Slot::Full { hash, .. } => hash,
            _ => 0,
        }
    }

    /// The number of non-empty slots (active or dummy).
    pub open spec fn count_nonempty<K>(s: Seq<Slot<K>>) -> nat
        decreases s.len(),
    {
        if s.len() == 0 {
            0
        } else {
            count_nonempty(s.drop_last()) + if s.last() is Empty { 0nat } else { 1nat }
        }
    }

    /// The number of active slots.
    pub open spec fn count_full<K>(s: Seq<Slot<K>>) -> nat
        decreases s.len(),
    {
        if s.len() == 0 {
            0
        } else {
            count_full(s.drop_last()) + if s.last() is Full { 1nat } else { 0nat }
        }
    }

    /// The active entries, in slot order.
    pub open spec fn full_entries<K>(s: Seq<Slot<K>>) -> Seq<Slot<K>>
        decreases s.len(),
    {
        if s.len() == 0 {
            Seq::empty()
        } else {
            full_entries(s.drop_last()) + if s.last() is Full { seq![s.last()] } else { Seq::empty() }
        }
    }

    /// Two tables with the same slots, up to the keys: the same kind and hash
    /// in every slot.
    pub open spec fn same_shape<K, U>(a: Seq<Slot<K>>, b: Seq<Slot<U>>) -> bool {
        &&& a.len() == b.len()
        &&& forall|i: int| 0 <= i < a.len() ==> {
            &&& #[trigger] slot_kind(a[i]) == slot_kind(b[i])
            &&& slot_hash(a[i]) == slot_hash(b[i])
        }
    }

    /// `u` is the first slot of `hash`'s probe sequence that is empty in `s`:
    /// where `set_insert_clean` puts an entry with that hash.
    pub open spec fn is_first_empty<K>(s: Seq<Slot<K>>, hash: i64, u: int) -> bool {
        &&& 0 <= u < s.len()
        &&& s[u] is Empty
        &&& exists|t: nat| #[trigger] spec_visits(hash as u64, s.len() as int, t, u)
            && forall|t2: nat, i2: int|
                #[trigger] spec_visits(hash as u64, s.len() as int, t2, i2) && spec_before(t2, i2, t, u)
                    ==> !(s[i2] is Empty)
    }

    /// The slot `set_insert_clean` picks for `hash` in `s`.
    pub open spec fn first_empty<K>(s: Seq<Slot<K>>, hash: i64) -> int {
        choose|u: int| is_first_empty(s, hash, u)
    }

    /// `set_insert_clean` of `entries`, one after another, into `cap` empty
    /// slots.
    pub open spec fn clean_layout<K>(entries: Seq<Slot<K>>, cap: nat) -> Seq<Slot<K>>
        decreases entries.len(),
    {
        if entries.len() == 0 {
            Seq::new(cap, |i: int| Slot::Empty)
        } else {
            let prev = clean_layout(entries.drop_last(), cap);
            prev.update(first_empty(prev, slot_hash(entries.last())), entries.last())
        }
    }

    /// The growth rule of `set_add_entry` and `set_merge`:
    /// `fill * 5 >= mask * 3`.
    pub open spec fn grows(fill: int, cap: int) -> bool {
        fill * 5 >= (cap - 1) * 3
    }

    /// `minused` of `set_add_entry`'s resize and of
    /// `set_difference_update_internal`'s: `used > 50000 ? used*2 : used*4`.
    pub open spec fn spec_minused(used: int) -> int {
        if used > 50000 { used * 2 } else { used * 4 }
    }

    /// `set_table_resize(so, minused)`'s new size: `newsize = PySet_MINSIZE;
    /// while (newsize <= minused) newsize <<= 1;`, i.e. the smallest power of
    /// two, at least `PySet_MINSIZE`, above `minused`.
    pub open spec fn resize_capacity(minused: int, cap: int) -> bool {
        &&& is_pow2(cap)
        &&& cap >= MIN_SIZE
        &&& cap > minused
        &&& cap > MIN_SIZE ==> cap / 2 <= minused
    }

    /// The slots `set_table_resize` leaves for a table `s` with `fill` and
    /// `used`, resized to `cap`: unchanged when the small table has no
    /// dummies ("no point doing anything"), else the active entries
    /// reinserted in slot order into `cap` empty slots.
    pub open spec fn resized<K>(s: Seq<Slot<K>>, fill: nat, used: nat, cap: nat) -> Seq<Slot<K>> {
        if cap == MIN_SIZE && s.len() == MIN_SIZE && fill == used {
            s
        } else {
            clean_layout(full_entries(s), cap)
        }
    }

    /// Distance from `from` to `to` walking up the slots and wrapping.
    pub open spec fn cyclic_dist(from: int, to: int, cap: int) -> int {
        if to >= from { to - from } else { to + cap - from }
    }

    proof fn lemma_count_bounds<K>(s: Seq<Slot<K>>)
        ensures
            count_full(s) <= count_nonempty(s),
            count_nonempty(s) <= s.len(),
        decreases s.len(),
    {
        if s.len() > 0 {
            lemma_count_bounds(s.drop_last());
        }
    }

    /// Replacing slot `i` by `v` changes each count by the difference.
    proof fn lemma_count_update<K>(s: Seq<Slot<K>>, i: int, v: Slot<K>)
        requires
            0 <= i < s.len(),
        ensures
            count_nonempty(s.update(i, v)) + (if s[i] is Empty { 0int } else { 1int })
                == count_nonempty(s) + (if v is Empty { 0int } else { 1int }),
            count_full(s.update(i, v)) + (if s[i] is Full { 1int } else { 0int })
                == count_full(s) + (if v is Full { 1int } else { 0int }),
        decreases s.len(),
    {
        let s2 = s.update(i, v);
        if i == s.len() - 1 {
            assert(s2.drop_last() =~= s.drop_last());
        } else {
            lemma_count_update(s.drop_last(), i, v);
            assert(s2.drop_last() =~= s.drop_last().update(i, v));
        }
    }

    /// Fewer non-empty slots than slots: some slot is empty.
    proof fn lemma_some_empty<K>(s: Seq<Slot<K>>) -> (e: int)
        requires
            count_nonempty(s) < s.len(),
        ensures
            0 <= e < s.len(),
            s[e] is Empty,
        decreases s.len(),
    {
        if s.last() is Empty {
            s.len() - 1
        } else {
            let e = lemma_some_empty(s.drop_last());
            e
        }
    }

    /// A positive count of active slots: some slot is active.
    proof fn lemma_some_full<K>(s: Seq<Slot<K>>) -> (e: int)
        requires
            count_full(s) > 0,
        ensures
            0 <= e < s.len(),
            s[e] is Full,
        decreases s.len(),
    {
        if s.last() is Full {
            s.len() - 1
        } else {
            let e = lemma_some_full(s.drop_last());
            e
        }
    }

    proof fn lemma_count_all_empty<K>(n: nat)
        ensures
            count_nonempty(Seq::new(n, |i: int| Slot::<K>::Empty)) == 0,
            count_full(Seq::new(n, |i: int| Slot::<K>::Empty)) == 0,
        decreases n,
    {
        if n > 0 {
            let s = Seq::new(n, |i: int| Slot::<K>::Empty);
            assert(s.drop_last() =~= Seq::new((n - 1) as nat, |i: int| Slot::<K>::Empty));
            lemma_count_all_empty::<K>((n - 1) as nat);
        }
    }

    /// No non-empty slot: every slot is empty.
    proof fn lemma_all_empty<K>(s: Seq<Slot<K>>)
        requires
            count_nonempty(s) == 0,
        ensures
            s =~= Seq::new(s.len(), |i: int| Slot::<K>::Empty),
        decreases s.len(),
    {
        if s.len() > 0 {
            lemma_all_empty(s.drop_last());
            assert(s =~= s.drop_last().push(s.last()));
        }
    }

    /// One more slot of `s` taken: the counts and the entries grow by it.
    proof fn lemma_take_step<K>(s: Seq<Slot<K>>, i: int)
        requires
            0 <= i < s.len(),
        ensures
            count_full(s.take(i + 1)) == count_full(s.take(i)) + if s[i] is Full { 1nat } else { 0nat },
            full_entries(s.take(i + 1))
                == full_entries(s.take(i)) + if s[i] is Full { seq![s[i]] } else { Seq::empty() },
    {
        assert(s.take(i + 1).drop_last() =~= s.take(i));
    }

    /// Tables of the same shape have the same counts.
    proof fn lemma_same_shape_counts<K, U>(a: Seq<Slot<K>>, b: Seq<Slot<U>>)
        requires
            same_shape(a, b),
        ensures
            count_nonempty(a) == count_nonempty(b),
            count_full(a) == count_full(b),
        decreases a.len(),
    {
        if a.len() > 0 {
            assert(slot_kind(a[a.len() - 1]) == slot_kind(b[b.len() - 1]));
            lemma_same_shape_counts(a.drop_last(), b.drop_last());
        }
    }

    /// The first empty slot of a probe sequence is unique.
    proof fn lemma_first_empty_unique<K>(s: Seq<Slot<K>>, hash: i64, u: int)
        requires
            is_first_empty(s, hash, u),
        ensures
            first_empty(s, hash) == u,
    {
        let v = first_empty(s, hash);
        assert(is_first_empty(s, hash, v));
        let cap = s.len() as int;
        let tu = choose|t: nat| #[trigger] spec_visits(hash as u64, cap, t, u)
            && forall|t2: nat, i2: int|
                #[trigger] spec_visits(hash as u64, cap, t2, i2) && spec_before(t2, i2, t, u)
                    ==> !(s[i2] is Empty);
        let tv = choose|t: nat| #[trigger] spec_visits(hash as u64, cap, t, v)
            && forall|t2: nat, i2: int|
                #[trigger] spec_visits(hash as u64, cap, t2, i2) && spec_before(t2, i2, t, v)
                    ==> !(s[i2] is Empty);
        if spec_before(tu, u, tv, v) {
            assert(!(s[u] is Empty));
        } else if spec_before(tv, v, tu, u) {
            assert(!(s[v] is Empty));
        }
    }

    /// The first empty slot depends only on which slots are empty.
    proof fn lemma_same_shape_first_empty<K, U>(a: Seq<Slot<K>>, b: Seq<Slot<U>>, hash: i64)
        requires
            same_shape(a, b),
            exists|u: int| is_first_empty(a, hash, u),
        ensures
            is_first_empty(a, hash, first_empty(a, hash)),
            is_first_empty(b, hash, first_empty(a, hash)),
            first_empty(b, hash) == first_empty(a, hash),
    {
        let u = first_empty(a, hash);
        let cap = a.len() as int;
        assert(slot_kind(a[u]) == slot_kind(b[u]));
        let t = choose|t: nat| #[trigger] spec_visits(hash as u64, cap, t, u)
            && forall|t2: nat, i2: int|
                #[trigger] spec_visits(hash as u64, cap, t2, i2) && spec_before(t2, i2, t, u)
                    ==> !(a[i2] is Empty);
        assert forall|t2: nat, i2: int|
            #[trigger] spec_visits(hash as u64, cap, t2, i2) && spec_before(t2, i2, t, u)
                implies !(b[i2] is Empty) by {
            assert(!(a[i2] is Empty));
            assert(0 <= i2 < cap);
            assert(slot_kind(a[i2]) == slot_kind(b[i2]));
        }
        lemma_first_empty_unique(b, hash, u);
    }

    /// Clean insertion of one more entry.
    proof fn lemma_clean_layout_push<K>(entries: Seq<Slot<K>>, x: Slot<K>, cap: nat)
        ensures
            clean_layout(entries.push(x), cap) == clean_layout(entries, cap).update(
                first_empty(clean_layout(entries, cap), slot_hash(x)),
                x,
            ),
    {
        assert(entries.push(x).drop_last() =~= entries);
    }
}

// What a probe through the comparison closure tells about a table.
crate::verus_only! {
    /// `a` is an answer the probe closure may give for slot `s` when looking
    /// for `key` with hash `hash`: what the slot holds, and for an active
    /// entry whether `eq(entry, key)` said so (only asked when the hashes
    /// match, as CPython does).
    #[verifier::prophetic]
    pub open spec fn eq_answer<K, F: Fn(&K, &K) -> bool>(
        s: Slot<K>,
        hash: i64,
        key: K,
        eq: F,
        a: SlotState,
    ) -> bool {
        match s {
            Slot::Empty => a == SlotState::Unused,
            Slot::Dummy => a == SlotState::Dummy,
            Slot::Full { hash: h, key: k } => {
                ||| a == SlotState::Match && h == hash && call_ensures(eq, (&k, &key), true)
                ||| a == SlotState::Other && (h != hash || call_ensures(eq, (&k, &key), false))
            },
        }
    }

    /// Every answer in `ans` is one the comparison may give at that slot.
    #[verifier::prophetic]
    pub open spec fn eq_answers<K, F: Fn(&K, &K) -> bool>(
        s: Seq<Slot<K>>,
        hash: i64,
        key: K,
        eq: F,
        ans: Map<(nat, int), SlotState>,
    ) -> bool {
        forall|p: (nat, int)| #[trigger] ans.contains_key(p) ==> {
            &&& 0 <= p.1 < s.len()
            &&& eq_answer(s[p.1], hash, key, eq, ans[p])
        }
    }

    /// `set_lookkey` finds `key` at slot `idx` of `s`: the probe sequence
    /// reaches `idx` with no unused slot before it, the comparison said
    /// "not the key" at every active slot before it (`probed_past`) and "the
    /// key" at `idx`.
    #[verifier::prophetic]
    pub open spec fn lookup_found<K, F: Fn(&K, &K) -> bool>(
        s: Seq<Slot<K>>,
        hash: i64,
        key: K,
        eq: F,
        idx: int,
    ) -> bool {
        &&& 0 <= idx < s.len()
        &&& eq_answer(s[idx], hash, key, eq, SlotState::Match)
        &&& exists|t: nat, ans: Map<(nat, int), SlotState>|
            spec_visits(hash as u64, s.len() as int, t, idx)
            && eq_answers(s, hash, key, eq, ans)
            && #[trigger] probed_past(kinds(s), ans, hash as u64, s.len() as int, t, idx)
    }

    /// `set_lookkey` misses `key`: the probe sequence reaches the unused slot
    /// `u` with the comparison saying "not the key" at every active slot
    /// before it, and `d` is the last dummy met on the way (`None` if none).
    #[verifier::prophetic]
    pub open spec fn lookup_missed<K, F: Fn(&K, &K) -> bool>(
        s: Seq<Slot<K>>,
        hash: i64,
        key: K,
        eq: F,
        u: int,
        d: Option<usize>,
    ) -> bool {
        &&& 0 <= u < s.len()
        &&& s[u] is Empty
        &&& exists|t: nat, ans: Map<(nat, int), SlotState>|
            spec_visits(hash as u64, s.len() as int, t, u)
            && eq_answers(s, hash, key, eq, ans)
            && #[trigger] probed_past(kinds(s), ans, hash as u64, s.len() as int, t, u)
            && last_dummy_before(kinds(s), hash as u64, s.len() as int, t, u, d)
    }

    /// The comparison closure can be called on any two keys (true of every
    /// Rust closure, which has no precondition).
    #[verifier::prophetic]
    pub open spec fn callable<K, F: Fn(&K, &K) -> bool>(eq: F) -> bool {
        forall|a: &K, b: &K| #[trigger] call_requires(eq, (a, b))
    }
}

crate::verus_only! {
    impl<K> SlotTable<K> {
        /// The slots, in order.
        pub closed spec fn view(&self) -> Seq<Slot<K>> {
            self.slots@
        }

        /// `fill`: active and dummy slots.
        pub closed spec fn spec_fill(&self) -> nat {
            self.fill as nat
        }

        /// `used`: active slots.
        pub closed spec fn spec_used(&self) -> nat {
            self.used as nat
        }

        /// The `pop` finger.
        pub closed spec fn spec_finger(&self) -> nat {
            self.finger as nat
        }

        /// The size is a power of two at least `MIN_SIZE`, `fill` counts
        /// exactly the non-empty slots and `used` exactly the active ones.
        pub open spec fn counted(&self) -> bool {
            &&& is_pow2(self@.len() as int)
            &&& self@.len() >= MIN_SIZE
            &&& self@.len() <= usize::MAX
            &&& self.spec_fill() == count_nonempty(self@)
            &&& self.spec_used() == count_full(self@)
        }

        /// The set table invariant: [`counted`](Self::counted), and at least
        /// one slot is empty (`fill < slots.len()`), so every probe
        /// terminates.
        pub open spec fn wf(&self) -> bool {
            &&& self.counted()
            &&& self.spec_fill() < self@.len()
        }

        /// Nothing changed.
        pub open spec fn same_as(&self, other: &Self) -> bool {
            &&& self@ == other@
            &&& self.spec_fill() == other.spec_fill()
            &&& self.spec_used() == other.spec_used()
            &&& self.spec_finger() == other.spec_finger()
        }

        /// `self` is `old` after `set_table_resize(old, minused)`, for a
        /// `minused` at least `used` whose capacity fits a `usize`.
        pub open spec fn resized_from(&self, old: &Self, minused: int) -> bool {
            &&& resize_capacity(minused, self@.len() as int)
            &&& self@ == resized(old@, old.spec_fill(), old.spec_used(), self@.len())
            &&& self.spec_fill() == old.spec_used()
            &&& self.spec_used() == old.spec_used()
            &&& self.spec_finger() == old.spec_finger()
        }

        /// `self` is `old` after `set_add_entry` inserted `key` (absent: the
        /// probe met the unused slot `u`, and `d` is the last dummy before
        /// it): the key goes to `d`, or to `u` when no dummy was met, and in
        /// the latter case the table resizes to `used*4` (`used*2` above
        /// 50000) once `fill * 5 >= mask * 3`.
        pub open spec fn added_to(&self, old: &Self, hash: i64, key: K, u: int, d: Option<usize>) -> bool {
            let pos = match d {
                Some(x) => x as int,
                None => u,
            };
            let mid = old@.update(pos, Slot::Full { hash, key });
            let fill2 = if d is Some { old.spec_fill() } else { old.spec_fill() + 1 };
            let used2 = old.spec_used() + 1;
            &&& self.spec_used() == used2
            &&& self.spec_finger() == old.spec_finger()
            &&& if d is None && grows(fill2 as int, old@.len() as int) {
                &&& resize_capacity(spec_minused(used2 as int), self@.len() as int)
                &&& self@ == resized(mid, fill2, used2, self@.len())
                &&& self.spec_fill() == used2
            } else {
                &&& self@ == mid
                &&& self.spec_fill() == fill2
            }
        }

        /// `self` is `old` after `set_add_entry` of `key` with hash `hash`
        /// returned `Ok`: found (nothing changed) or added.
        #[verifier::prophetic]
        pub open spec fn add_outcome<F: Fn(&K, &K) -> bool>(&self, old: &Self, hash: i64, key: K, eq: F) -> bool {
            ||| self.same_as(old) && exists|idx: int| #[trigger] lookup_found(old@, hash, key, eq, idx)
            ||| exists|u: int, d: Option<usize>|
                lookup_missed(old@, hash, key, eq, u, d) && #[trigger] self.added_to(old, hash, key, u, d)
        }

        /// `self` is `old` after `set_add_entry` of some key with hash `hash`
        /// (a copy of another set's entry), found or added.
        #[verifier::prophetic]
        pub open spec fn add_step<F: Fn(&K, &K) -> bool>(&self, old: &Self, hash: i64, eq: F) -> bool {
            exists|key: K| #[trigger] self.add_outcome(old, hash, key, eq)
        }

        /// `self` is `old` after `set_merge`'s last loop: `set_add_entry` of
        /// each of `entries` in turn, the states in between being `chain`.
        #[verifier::prophetic]
        pub open spec fn added_each<F: Fn(&K, &K) -> bool>(
            &self,
            old: &Self,
            entries: Seq<Slot<K>>,
            eq: F,
            chain: Seq<SlotTable<K>>,
        ) -> bool {
            &&& chain.len() == entries.len() + 1
            &&& chain[0] == *old
            &&& chain.last() == *self
            &&& forall|j: int| 0 <= j < entries.len()
                ==> #[trigger] chain[j + 1].add_step(&chain[j], slot_hash(entries[j]), eq)
        }

        /// Slot `idx` is the one `set_pop` takes: the first active slot at or
        /// after the finger (`finger & mask`), wrapping round.
        pub open spec fn pops_at(&self, idx: int) -> bool {
            let cap = self@.len() as int;
            let start = self.spec_finger() as int % cap;
            &&& 0 <= idx < cap
            &&& self@[idx] is Full
            &&& forall|j: int| 0 <= j < cap && cyclic_dist(start, j, cap) < cyclic_dist(start, idx, cap)
                ==> !(#[trigger] self@[j] is Full)
        }

        /// `self` is `old` after `set_merge`'s up-front resize for `n`
        /// incoming entries: when `(fill + n) * 5 >= mask * 3`, resized for
        /// `(used + n) * 2`.
        pub open spec fn reserved_from(&self, old: &Self, n: int) -> bool {
            if grows(old.spec_fill() + n, old@.len() as int) {
                self.resized_from(old, (old.spec_used() + n) * 2)
            } else {
                self.same_as(old)
            }
        }
    }

    /// The table invariant gives [`probe`] its precondition.
    proof fn lemma_wf_probe_ok<K>(t: &SlotTable<K>)
        requires
            t.wf(),
        ensures
            probe_table_ok(kinds(t@), (t@.len() - 1) as usize),
            (t@.len() - 1) < usize::MAX,
            is_pow2(t@.len() as int),
    {
        let e = lemma_some_empty(t@);
        assert(kinds(t@)[e] == SlotState::Unused);
    }
}

/// Swap `val` into `v[idx]` and return the previous slot.
#[allow(clippy::ptr_arg)]
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    requires
        idx < old(v).len(),
    ensures
        final(v)@ == old(v)@.update(idx as int, val),
        res == old(v)@[idx as int],
))]
fn swap_slot<K>(v: &mut Vec<Slot<K>>, idx: usize, val: Slot<K>) -> Slot<K> {
    let mut tmp = val;
    core::mem::swap(&mut v[idx], &mut tmp);
    tmp
}

/// `n` empty slots.
#[cfg_attr(verus_keep_ghost, verus_spec(v =>
    ensures
        v@ == Seq::new(n as nat, |i: int| Slot::<K>::Empty),
))]
fn vec_of_empty<K>(n: usize) -> Vec<Slot<K>> {
    let mut v: Vec<Slot<K>> = Vec::with_capacity(n);
    let mut i: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            i <= n,
            v@ == Seq::new(i as nat, |j: int| Slot::<K>::Empty),
        decreases n - i,
    ))]
    while i < n {
        v.push(Slot::Empty);
        i += 1;
        #[cfg(verus_keep_ghost)]
        proof! {
            assert(v@ =~= Seq::new(i as nat, |j: int| Slot::<K>::Empty));
        }
    }
    v
}

/// `set_insert_clean`: put an entry at the first empty slot of its probe
/// sequence (dummies count as taken).
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        is_pow2(old(slots)@.len() as int),
        old(slots)@.len() <= usize::MAX,
        count_nonempty(old(slots)@) < old(slots)@.len(),
    ensures
        is_first_empty(old(slots)@, hash, first_empty(old(slots)@, hash)),
        final(slots)@ == old(slots)@.update(first_empty(old(slots)@, hash), Slot::Full { hash, key }),
))]
fn insert_clean<K>(slots: &mut Vec<Slot<K>>, hash: i64, key: K) {
    let mask = slots.len() - 1;
    let view: &Vec<Slot<K>> = slots;
    #[cfg(verus_keep_ghost)]
    proof_decl! {
        let ghost table: Seq<SlotState> =
            Seq::new(view@.len(), |i: int| if view@[i] is Empty { SlotState::Unused } else { SlotState::Other });
    }
    #[cfg(verus_keep_ghost)]
    proof! {
        let e = lemma_some_empty(view@);
        assert(table[e] == SlotState::Unused);
    }
    let slot = crate::spec_closure!([s =>
        requires
            idx <= mask,
            mask + 1 == view@.len(),
        ensures
            s == if view@[idx as int] is Empty { SlotState::Unused } else { SlotState::Other },
    ] |idx: usize| -> SlotState {
        match view[idx] {
            Slot::Empty => SlotState::Unused,
            Slot::Dummy | Slot::Full { .. } => SlotState::Other,
        }
    });
    #[cfg(verus_keep_ghost)]
    proof_with! { Ghost(table) }
    let hit = probe(hash as u64, mask, slot);
    let unused = match hit {
        ProbeHit::Vacant { unused, .. } => unused,
        ProbeHit::Found(idx) => {
            #[cfg(verus_keep_ghost)]
            proof! {
                assert(false);
            }
            idx
        }
    };
    #[cfg(verus_keep_ghost)]
    proof! {
        let s = view@;
        let cap = s.len() as int;
        let (t, ans) = choose|t: nat, ans: Map<(nat, int), SlotState>|
            spec_visits(hash as u64, cap, t, unused as int)
            && answered(slot, ans, mask)
            && #[trigger] probed_past(table, ans, hash as u64, cap, t, unused as int)
            && last_dummy_before(table, hash as u64, cap, t, unused as int, None::<usize>);
        assert(is_first_empty(s, hash, unused as int));
        lemma_first_empty_unique(s, hash, unused as int);
    }
    let _ = swap_slot(slots, unused, Slot::Full { hash, key });
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
impl<K> SlotTable<K> {
    /// An empty table of `MIN_SIZE` slots (`set()`).
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures
            res.wf(),
            res@ == Seq::new(MIN_SIZE as nat, |i: int| Slot::<K>::Empty),
            res.spec_fill() == 0,
            res.spec_used() == 0,
            res.spec_finger() == 0,
    ))]
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        let slots = vec_of_empty(MIN_SIZE);
        #[cfg(verus_keep_ghost)]
        proof! {
            crate::pyset_probe::lemma_min_size_is_pow2();
            lemma_count_all_empty::<K>(MIN_SIZE as nat);
        }
        SlotTable {
            slots,
            fill: 0,
            used: 0,
            finger: 0,
        }
    }

    /// `len(s)`: the number of active entries.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures
            res as nat == self.spec_used(),
    ))]
    pub fn len(&self) -> usize {
        self.used
    }

    /// No active entry.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures
            res == (self.spec_used() == 0),
    ))]
    pub fn is_empty(&self) -> bool {
        self.used == 0
    }

    /// The slots in table order: iterating a set walks them and yields the
    /// active entries.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures
            res@ == self@,
    ))]
    pub fn slots(&self) -> &Vec<Slot<K>> {
        &self.slots
    }

    /// The probe of `set_lookkey` / `set_add_entry` for `key`, comparing
    /// active entries of equal hash with `eq(entry, key)`.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        requires
            self.wf(),
            callable::<K, F>(*eq),
        ensures
            match res {
                ProbeHit::Found(idx) => lookup_found(self@, hash, *key, *eq, idx as int),
                ProbeHit::Vacant { unused, dummy } => lookup_missed(self@, hash, *key, *eq, unused as int, dummy),
            },
    ))]
    fn find<F: Fn(&K, &K) -> bool>(&self, hash: i64, key: &K, eq: &F) -> ProbeHit {
        let mask = self.slots.len() - 1;
        let view: &Vec<Slot<K>> = &self.slots;
        #[cfg(verus_keep_ghost)]
        proof! {
            lemma_wf_probe_ok(self);
        }
        // The closure borrows the slots, so what each slot holds is fixed for
        // the whole probe; only `eq`'s answers are the caller's.
        let slot = crate::spec_closure!([s =>
            requires
                idx <= mask,
                mask + 1 == view@.len(),
                callable::<K, F>(*eq),
            ensures
                eq_answer(view@[idx as int], hash, *key, *eq, s),
        ] |idx: usize| -> SlotState {
            match &view[idx] {
                Slot::Empty => SlotState::Unused,
                Slot::Dummy => SlotState::Dummy,
                Slot::Full { hash: h, key: k } => {
                    if *h == hash && eq(k, key) {
                        SlotState::Match
                    } else {
                        SlotState::Other
                    }
                }
            }
        });
        #[cfg(verus_keep_ghost)]
        proof! {
            assert forall|idx: usize, s: SlotState|
                idx <= mask && #[trigger] call_ensures(slot, (idx,), s)
                    implies reports(s, kinds(view@)[idx as int]) by {
                assert(eq_answer(view@[idx as int], hash, *key, *eq, s));
            }
        }
        #[cfg(verus_keep_ghost)]
        proof_with! { Ghost(kinds(view@)) }
        let hit = probe(hash as u64, mask, slot);
        #[cfg(verus_keep_ghost)]
        proof! {
            let s = view@;
            let cap = s.len() as int;
            match hit {
                ProbeHit::Found(idx) => {
                    let (t, ans) = choose|t: nat, ans: Map<(nat, int), SlotState>|
                        spec_visits(hash as u64, cap, t, idx as int)
                        && answered(slot, ans, mask)
                        && #[trigger] probed_past(kinds(s), ans, hash as u64, cap, t, idx as int);
                    assert(eq_answers(s, hash, *key, *eq, ans));
                    assert(lookup_found(s, hash, *key, *eq, idx as int));
                },
                ProbeHit::Vacant { unused, dummy } => {
                    let (t, ans) = choose|t: nat, ans: Map<(nat, int), SlotState>|
                        spec_visits(hash as u64, cap, t, unused as int)
                        && answered(slot, ans, mask)
                        && #[trigger] probed_past(kinds(s), ans, hash as u64, cap, t, unused as int)
                        && last_dummy_before(kinds(s), hash as u64, cap, t, unused as int, dummy);
                    assert(eq_answers(s, hash, *key, *eq, ans));
                    assert(lookup_missed(s, hash, *key, *eq, unused as int, dummy));
                },
            }
        }
        hit
    }

    /// `key in s` (`set_contains_entry`).
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        requires
            self.wf(),
            callable::<K, F>(*eq),
        ensures
            res ==> exists|idx: int| lookup_found(self@, hash, *key, *eq, idx),
            !res ==> exists|u: int, d: Option<usize>| lookup_missed(self@, hash, *key, *eq, u, d),
    ))]
    pub fn contains<F: Fn(&K, &K) -> bool>(&self, hash: i64, key: &K, eq: &F) -> bool {
        match self.find(hash, key, eq) {
            ProbeHit::Found(_) => true,
            ProbeHit::Vacant { .. } => false,
        }
    }

    /// `set_table_resize` once the new size is known: rebuild with
    /// `newsize` slots, dropping dummies.
    #[cfg_attr(verus_keep_ghost, verus_spec(
        requires
            old(self).counted(),
            is_pow2(newsize as int),
            newsize >= MIN_SIZE,
            newsize > old(self).spec_used(),
        ensures
            final(self).wf(),
            final(self)@.len() == newsize,
            final(self)@ == resized(old(self)@, old(self).spec_fill(), old(self).spec_used(), newsize as nat),
            final(self).spec_fill() == old(self).spec_used(),
            final(self).spec_used() == old(self).spec_used(),
            final(self).spec_finger() == old(self).spec_finger(),
    ))]
    fn resize_to(&mut self, newsize: usize) {
        // "No dummies, so no point doing anything" for the small table.
        if newsize == MIN_SIZE && self.slots.len() == MIN_SIZE && self.fill == self.used {
            return;
        }
        let mut old_slots = vec_of_empty(newsize);
        core::mem::swap(&mut self.slots, &mut old_slots);
        #[cfg(verus_keep_ghost)]
        proof_decl! {
            let ghost before = old_slots@;
            lemma_count_all_empty::<K>(newsize as nat);
            assert(before.take(0) =~= Seq::<Slot<K>>::empty());
            assert(clean_layout(full_entries(before.take(0)), newsize as nat) =~= self.slots@);
            lemma_count_bounds(before);
        }
        let n = old_slots.len();
        let mut i: usize = 0;
        #[cfg_attr(verus_keep_ghost, verus_spec(
            invariant
                i <= n,
                n == before.len(),
                old_slots@.len() == n,
                forall|j: int| i <= j < n ==> #[trigger] old_slots@[j] == before[j],
                self.slots@ == clean_layout(full_entries(before.take(i as int)), newsize as nat),
                self.slots@.len() == newsize,
                is_pow2(newsize as int),
                count_nonempty(self.slots@) == count_full(before.take(i as int)),
                count_full(self.slots@) == count_full(before.take(i as int)),
                count_full(before) == old(self).spec_used(),
                newsize > old(self).spec_used(),
                self.used == old(self).spec_used(),
                self.finger == old(self).spec_finger(),
            decreases n - i,
        ))]
        while i < n {
            let taken = swap_slot(&mut old_slots, i, Slot::Empty);
            #[cfg(verus_keep_ghost)]
            proof! {
                lemma_take_step(before, i as int);
                assert(before.take(i as int + 1).len() == i + 1);
                lemma_count_bounds(before.take(i as int + 1));
                // `take` of a prefix never counts more than the whole.
                assert(before =~= before.take(i as int + 1) + before.skip(i as int + 1));
                lemma_count_concat(before.take(i as int + 1), before.skip(i as int + 1));
            }
            #[cfg(verus_keep_ghost)]
            proof_decl! {
                let ghost entries = full_entries(before.take(i as int));
            }
            if let Slot::Full { hash, key } = taken {
                #[cfg(verus_keep_ghost)]
                proof_decl! {
                    let ghost prev = self.slots@;
                }
                insert_clean(&mut self.slots, hash, key);
                #[cfg(verus_keep_ghost)]
                proof! {
                    let u = first_empty(prev, hash);
                    lemma_count_update(prev, u, Slot::Full { hash, key });
                    lemma_clean_layout_push(entries, Slot::Full { hash, key }, newsize as nat);
                    assert(slot_hash(Slot::<K>::Full { hash, key }) == hash);
                    assert(entries + seq![before[i as int]] =~= entries.push(Slot::Full { hash, key }));
                }
            } else {
                #[cfg(verus_keep_ghost)]
                proof! {
                    assert(entries + Seq::<Slot<K>>::empty() =~= entries);
                }
            }
            i += 1;
        }
        #[cfg(verus_keep_ghost)]
        proof! {
            assert(before.take(n as int) =~= before);
        }
        self.fill = self.used;
    }

    /// `set_add_entry`: add `key` unless the probe finds an entry `eq` calls
    /// equal; `Ok(true)` when it was added.
    ///
    /// A new key goes to the last dummy met before the first unused slot or,
    /// when the probe met no dummy, to that unused slot; then, once
    /// `fill * 5 >= mask * 3`, the table resizes for `used*4` entries
    /// (`used*2` above 50000). `Err` (nothing changed) only when that
    /// resize would need more than `usize::MAX / 2 + 1` slots.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        requires
            old(self).wf(),
            callable::<K, F>(*eq),
        ensures
            final(self).wf(),
            match res {
                Ok(false) => {
                    &&& final(self).same_as(old(self))
                    &&& exists|idx: int| lookup_found(old(self)@, hash, key, *eq, idx)
                },
                Ok(true) => exists|u: int, d: Option<usize>| {
                    &&& lookup_missed(old(self)@, hash, key, *eq, u, d)
                    &&& #[trigger] final(self).added_to(old(self), hash, key, u, d)
                },
                Err(_) => {
                    &&& final(self).same_as(old(self))
                    &&& exists|u: int| lookup_missed(old(self)@, hash, key, *eq, u, None)
                    &&& grows(old(self).spec_fill() + 1int, old(self)@.len() as int)
                    &&& spec_minused(old(self).spec_used() + 1int) > usize::MAX / 2
                },
            },
    ))]
    pub fn add<F: Fn(&K, &K) -> bool>(
        &mut self,
        hash: i64,
        key: K,
        eq: &F,
    ) -> Result<bool, CapacityOverflow> {
        let hit = self.find(hash, &key, eq);
        let (unused, freeslot) = match hit {
            ProbeHit::Found(_) => return Ok(false),
            ProbeHit::Vacant { unused, dummy } => (unused, dummy),
        };
        #[cfg(verus_keep_ghost)]
        proof! {
            lemma_count_bounds(self.slots@);
        }
        // PARITY: CPython 3.12.3 `setobject.c` `set_add_entry` (L152-155) sets
        // `freeslot = entry` at every dummy it passes, so the *last* dummy met
        // before the unused slot is the one reused.
        if let Some(slot) = freeslot {
            #[cfg(verus_keep_ghost)]
            proof! {
                // `last_dummy_before` puts a dummy at `slot`.
                let s = self.slots@;
                let cap = s.len() as int;
                let (t, ans) = choose|t: nat, ans: Map<(nat, int), SlotState>|
                    spec_visits(hash as u64, cap, t, unused as int)
                    && eq_answers(s, hash, key, *eq, ans)
                    && #[trigger] probed_past(kinds(s), ans, hash as u64, cap, t, unused as int)
                    && last_dummy_before(kinds(s), hash as u64, cap, t, unused as int, freeslot);
                let t1 = choose|t1: nat| #[trigger] crate::pyset_probe::last_dummy_at(
                    kinds(s), hash as u64, cap, t1, slot as int, t, unused as int);
                assert(kinds(s)[slot as int] == SlotState::Dummy);
                lemma_count_update(s, slot as int, Slot::Full { hash, key });
            }
            let _ = swap_slot(&mut self.slots, slot, Slot::Full { hash, key });
            self.used += 1;
            #[cfg(verus_keep_ghost)]
            proof! {
                assert(self.added_to(old(self), hash, key, unused as int, freeslot));
            }
            return Ok(true);
        }
        let fill = self.fill + 1;
        let used = self.used + 1;
        let grow = needs_grow(fill, self.slots.len());
        let minused = minused_for_add(used);
        if grow && minused > usize::MAX / 2 {
            #[cfg(verus_keep_ghost)]
            proof! {
                assert(lookup_missed(old(self)@, hash, key, *eq, unused as int, None));
            }
            return Err(CapacityOverflow);
        }
        #[cfg(verus_keep_ghost)]
        proof! {
            lemma_count_update(self.slots@, unused as int, Slot::Full { hash, key });
        }
        let _ = swap_slot(&mut self.slots, unused, Slot::Full { hash, key });
        self.fill = fill;
        self.used = used;
        #[cfg(verus_keep_ghost)]
        proof_decl! {
            let ghost mid = *self;
        }
        if grow {
            self.resize_to(next_capacity(minused));
        }
        #[cfg(verus_keep_ghost)]
        proof! {
            assert(mid@ == old(self)@.update(unused as int, Slot::Full { hash, key }));
            assert(self.added_to(old(self), hash, key, unused as int, None));
        }
        Ok(true)
    }

    /// `set_discard_entry`: turn the entry `eq` calls equal to `key` into a
    /// dummy; `true` when there was one.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        requires
            old(self).wf(),
            callable::<K, F>(*eq),
        ensures
            final(self).wf(),
            res ==> exists|idx: int| {
                &&& #[trigger] lookup_found(old(self)@, hash, *key, *eq, idx)
                &&& final(self)@ == old(self)@.update(idx, Slot::Dummy)
                &&& final(self).spec_fill() == old(self).spec_fill()
                &&& final(self).spec_used() + 1 == old(self).spec_used()
                &&& final(self).spec_finger() == old(self).spec_finger()
            },
            !res ==> {
                &&& final(self).same_as(old(self))
                &&& exists|u: int, d: Option<usize>| lookup_missed(old(self)@, hash, *key, *eq, u, d)
            },
    ))]
    pub fn discard<F: Fn(&K, &K) -> bool>(&mut self, hash: i64, key: &K, eq: &F) -> bool {
        match self.find(hash, key, eq) {
            ProbeHit::Found(idx) => {
                #[cfg(verus_keep_ghost)]
                proof! {
                    lemma_count_update(self.slots@, idx as int, Slot::Dummy);
                }
                let _ = swap_slot(&mut self.slots, idx, Slot::Dummy);
                self.used -= 1;
                true
            }
            ProbeHit::Vacant { .. } => false,
        }
    }

    /// `set_pop`: remove and return the first active entry at or after the
    /// finger, leaving a dummy, and move the finger past it; `None` when
    /// the set is empty.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        requires
            old(self).wf(),
        ensures
            final(self).wf(),
            res is None <==> old(self).spec_used() == 0,
            res is None ==> final(self).same_as(old(self)),
            res matches Some(k) ==> exists|idx: int| {
                &&& #[trigger] old(self).pops_at(idx)
                &&& old(self)@[idx] == Slot::Full { hash: slot_hash(old(self)@[idx]), key: k }
                &&& final(self)@ == old(self)@.update(idx, Slot::Dummy)
                &&& final(self).spec_fill() == old(self).spec_fill()
                &&& final(self).spec_used() + 1 == old(self).spec_used()
                &&& final(self).spec_finger() == idx + 1
            },
    ))]
    pub fn pop(&mut self) -> Option<K> {
        if self.used == 0 {
            return None;
        }
        let mask = self.slots.len() - 1;
        let mut idx = probe_index(self.finger as u64, mask);
        #[cfg(verus_keep_ghost)]
        proof_decl! {
            let ghost cap = self.slots@.len() as int;
            let ghost start = idx as int;
            assert(is_valid_mask(mask, (mask + 1) as usize));
            // `finger & mask` is `finger mod cap`.
            assert(start == self.finger as int % cap);
            let ghost e = lemma_some_full(self.slots@);
        }
        #[cfg_attr(verus_keep_ghost, verus_spec(
            invariant
                self.wf(),
                cap == self.slots@.len(),
                mask == cap - 1,
                0 <= start < cap,
                0 <= e < cap,
                self.slots@[e] is Full,
                idx <= mask,
                cyclic_dist(start, idx as int, cap) <= cyclic_dist(start, e, cap),
                forall|j: int| 0 <= j < cap && cyclic_dist(start, j, cap) < cyclic_dist(start, idx as int, cap)
                    ==> !(#[trigger] self.slots@[j] is Full),
            decreases cyclic_dist(idx as int, e, cap),
        ))]
        while !matches!(self.slots[idx], Slot::Full { .. }) {
            #[cfg(verus_keep_ghost)]
            proof! {
                assert(idx as int != e);
            }
            idx = next_finger(idx, mask);
        }
        #[cfg(verus_keep_ghost)]
        proof! {
            assert(old(self).pops_at(idx as int));
        }
        let taken = swap_slot(&mut self.slots, idx, Slot::Dummy);
        #[cfg(verus_keep_ghost)]
        proof! {
            lemma_count_update(old(self).slots@, idx as int, Slot::Dummy);
        }
        self.used -= 1;
        self.finger = idx + 1;
        match taken {
            Slot::Full { key, .. } => Some(key),
            Slot::Empty | Slot::Dummy => {
                #[cfg(verus_keep_ghost)]
                proof! {
                    assert(false);
                }
                None
            }
        }
    }

    /// `set_merge`'s up-front resize for `n` incoming entries: when
    /// `(fill + n) * 5 >= mask * 3`, resize for `(used + n) * 2`. Also
    /// `set_update_dict`'s resize for a dict of `n` keys. `Err` (nothing
    /// changed) only when that resize would need more than
    /// `usize::MAX / 2 + 1` slots.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        requires
            old(self).wf(),
        ensures
            final(self).wf(),
            res is Ok ==> final(self).reserved_from(old(self), n as int),
            res is Err ==> {
                &&& final(self).same_as(old(self))
                &&& grows(old(self).spec_fill() + n, old(self)@.len() as int)
                &&& (old(self).spec_used() + n) * 2 > usize::MAX / 2
            },
    ))]
    pub fn reserve_for(&mut self, n: usize) -> Result<(), CapacityOverflow> {
        let mask = self.slots.len() - 1;
        let grow = (self.fill as u128 + n as u128) * 5 >= (mask as u128) * 3;
        if grow {
            let minused = (self.used as u128 + n as u128) * 2;
            if minused > (usize::MAX / 2) as u128 {
                return Err(CapacityOverflow);
            }
            #[cfg(verus_keep_ghost)]
            proof! {
                lemma_count_bounds(self.slots@);
            }
            self.resize_to(next_capacity(minused as usize));
        }
        Ok(())
    }

    /// `set_difference_update_internal`'s cleanup: "If more than 1/4th are
    /// dummies, then resize them away", for `used*4` entries (`used*2`
    /// above 50000). Skipped when that capacity would not fit a `usize`.
    #[cfg_attr(verus_keep_ghost, verus_spec(
        requires
            old(self).wf(),
        ensures
            final(self).wf(),
            if old(self).spec_fill() - old(self).spec_used() > (old(self)@.len() - 1) / 4
                && spec_minused(old(self).spec_used() as int) <= usize::MAX / 2 {
                final(self).resized_from(old(self), spec_minused(old(self).spec_used() as int))
            } else {
                final(self).same_as(old(self))
            },
    ))]
    pub fn drop_dummies(&mut self) {
        #[cfg(verus_keep_ghost)]
        proof! {
            lemma_count_bounds(self.slots@);
        }
        let mask = self.slots.len() - 1;
        if self.fill - self.used > mask / 4 {
            let minused = minused_for_add(self.used);
            if minused <= usize::MAX / 2 {
                self.resize_to(next_capacity(minused));
            }
        }
    }

    /// A table of the same layout with every key converted by `f` (each
    /// entry keeps its slot and hash).
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        requires
            self.wf(),
            forall|k: &K| #[trigger] call_requires(*f, (k,)),
        ensures
            res.wf(),
            same_shape(res@, self@),
            forall|i: int| 0 <= i < self@.len() ==> match (#[trigger] self@[i], res@[i]) {
                (Slot::Full { key: k, .. }, Slot::Full { key: u, .. }) => call_ensures(*f, (&k,), u),
                _ => true,
            },
            res.spec_fill() == self.spec_fill(),
            res.spec_used() == self.spec_used(),
            res.spec_finger() == self.spec_finger(),
    ))]
    pub fn map_keys<U, G: Fn(&K) -> U>(&self, f: &G) -> SlotTable<U> {
        let n = self.slots.len();
        let mut slots: Vec<Slot<U>> = Vec::with_capacity(n);
        let mut i: usize = 0;
        #[cfg_attr(verus_keep_ghost, verus_spec(
            invariant
                i <= n,
                n == self.slots@.len(),
                forall|k: &K| #[trigger] call_requires(*f, (k,)),
                same_shape(slots@, self.slots@.take(i as int)),
                forall|j: int| 0 <= j < i ==> match (#[trigger] self.slots@[j], slots@[j]) {
                    (Slot::Full { key: k, .. }, Slot::Full { key: u, .. }) => call_ensures(*f, (&k,), u),
                    _ => true,
                },
            decreases n - i,
        ))]
        while i < n {
            let mapped = match &self.slots[i] {
                Slot::Empty => Slot::Empty,
                Slot::Dummy => Slot::Dummy,
                Slot::Full { hash, key } => Slot::Full {
                    hash: *hash,
                    key: f(key),
                },
            };
            slots.push(mapped);
            i += 1;
        }
        #[cfg(verus_keep_ghost)]
        proof! {
            assert(self.slots@.take(n as int) =~= self.slots@);
            lemma_same_shape_counts(slots@, self.slots@);
        }
        SlotTable {
            slots,
            fill: self.fill,
            used: self.used,
            finger: self.finger,
        }
    }
}

crate::verus_only! {
    /// Counting over two halves.
    proof fn lemma_count_concat<K>(a: Seq<Slot<K>>, b: Seq<Slot<K>>)
        ensures
            count_full(a + b) == count_full(a) + count_full(b),
            count_nonempty(a + b) == count_nonempty(a) + count_nonempty(b),
        decreases b.len(),
    {
        if b.len() == 0 {
            assert(a + b =~= a);
        } else {
            lemma_count_concat(a, b.drop_last());
            assert((a + b).drop_last() =~= a + b.drop_last());
        }
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(r =>
    ensures
        slot_kind(r) == slot_kind(*s),
        slot_hash(r) == slot_hash(*s),
))]
fn clone_slot<K: Clone>(s: &Slot<K>) -> Slot<K> {
    match s {
        Slot::Empty => Slot::Empty,
        Slot::Dummy => Slot::Dummy,
        Slot::Full { hash, key } => Slot::Full {
            hash: *hash,
            key: key.clone(),
        },
    }
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
impl<K: Clone> SlotTable<K> {
    /// A copy with the same layout, keys cloned.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures
            same_shape(res@, self@),
            res.spec_fill() == self.spec_fill(),
            res.spec_used() == self.spec_used(),
            res.spec_finger() == self.spec_finger(),
            self.wf() ==> res.wf(),
    ))]
    pub fn duplicate(&self) -> Self {
        let n = self.slots.len();
        let mut slots: Vec<Slot<K>> = Vec::with_capacity(n);
        let mut i: usize = 0;
        #[cfg_attr(verus_keep_ghost, verus_spec(
            invariant
                i <= n,
                n == self.slots@.len(),
                same_shape(slots@, self.slots@.take(i as int)),
            decreases n - i,
        ))]
        while i < n {
            slots.push(clone_slot(&self.slots[i]));
            i += 1;
        }
        #[cfg(verus_keep_ghost)]
        proof! {
            assert(self.slots@.take(n as int) =~= self.slots@);
            lemma_same_shape_counts(slots@, self.slots@);
        }
        SlotTable {
            slots,
            fill: self.fill,
            used: self.used,
            finger: self.finger,
        }
    }

    /// `set_merge(self, other)`: add every entry of `other`.
    ///
    /// After the up-front resize for `other.used` entries
    /// ([`reserve_for`](Self::reserve_for)): when this table is empty, has
    /// `other`'s size and `other` has no dummies, `other`'s slots are copied
    /// as they are; when it is only empty, `other`'s entries are inserted
    /// clean, in slot order; otherwise each is added with `set_add_entry`, in
    /// slot order. `Err` when a resize would need more than
    /// `usize::MAX / 2 + 1` slots; the entries added so far stay.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        requires
            old(self).wf(),
            other.wf(),
            callable::<K, F>(*eq),
        ensures
            final(self).wf(),
            other.spec_used() == 0 ==> res is Ok && final(self).same_as(old(self)),
            other.spec_used() > 0 && res is Ok ==> exists|mid: SlotTable<K>| {
                &&& #[trigger] mid.reserved_from(old(self), other.spec_used() as int)
                &&& if mid.spec_fill() == 0 && mid@.len() == other@.len()
                    && other.spec_fill() == other.spec_used() {
                    &&& same_shape(final(self)@, other@)
                    &&& final(self).spec_fill() == other.spec_fill()
                    &&& final(self).spec_used() == other.spec_used()
                    &&& final(self).spec_finger() == mid.spec_finger()
                } else if mid.spec_fill() == 0 {
                    &&& same_shape(final(self)@, clean_layout(full_entries(other@), mid@.len()))
                    &&& final(self).spec_fill() == other.spec_used()
                    &&& final(self).spec_used() == other.spec_used()
                    &&& final(self).spec_finger() == mid.spec_finger()
                } else {
                    exists|chain: Seq<SlotTable<K>>| final(self).added_each(&mid, full_entries(other@), *eq, chain)
                }
            },
    ))]
    pub fn merge<F: Fn(&K, &K) -> bool>(
        &mut self,
        other: &SlotTable<K>,
        eq: &F,
    ) -> Result<(), CapacityOverflow> {
        if other.used == 0 {
            return Ok(());
        }
        // One big resize up front: few overlapping keys are expected.
        self.reserve_for(other.used)?;
        #[cfg(verus_keep_ghost)]
        proof_decl! {
            let ghost mid = *self;
            let ghost theirs = other.slots@;
        }
        let n = other.slots.len();
        // An empty table of the same size and no dummies to drop: copy as is.
        if self.fill == 0 && self.slots.len() == n && other.fill == other.used {
            let mut i: usize = 0;
            #[cfg_attr(verus_keep_ghost, verus_spec(
                invariant
                    i <= n,
                    n == theirs.len(),
                    other.slots@ == theirs,
                    self.slots@.len() == n,
                    same_shape(self.slots@.take(i as int), theirs.take(i as int)),
                    forall|j: int| i <= j < n ==> #[trigger] self.slots@[j] == mid@[j],
                    mid.spec_fill() == 0,
                    mid@.len() == n,
                    self.finger == mid.spec_finger(),
                decreases n - i,
            ))]
            while i < n {
                let copied = clone_slot(&other.slots[i]);
                #[cfg(verus_keep_ghost)]
                proof_decl! {
                    let ghost prev = self.slots@;
                }
                let _ = swap_slot(&mut self.slots, i, copied);
                #[cfg(verus_keep_ghost)]
                proof! {
                    assert(self.slots@.take(i as int + 1) =~= prev.take(i as int).push(copied));
                    assert(theirs.take(i as int + 1) =~= theirs.take(i as int).push(theirs[i as int]));
                    let a = self.slots@.take(i as int + 1);
                    let b = theirs.take(i as int + 1);
                    assert forall|j: int| 0 <= j < a.len() implies {
                        &&& #[trigger] slot_kind(a[j]) == slot_kind(b[j])
                        &&& slot_hash(a[j]) == slot_hash(b[j])
                    } by {
                        if j < i {
                            assert(a[j] == prev.take(i as int)[j]);
                            assert(b[j] == theirs.take(i as int)[j]);
                            assert(slot_kind(prev.take(i as int)[j]) == slot_kind(theirs.take(i as int)[j]));
                        } else {
                            assert(a[j] == copied);
                            assert(b[j] == theirs[i as int]);
                        }
                    }
                }
                i += 1;
            }
            #[cfg(verus_keep_ghost)]
            proof! {
                assert(self.slots@.take(n as int) =~= self.slots@);
                assert(theirs.take(n as int) =~= theirs);
                lemma_same_shape_counts(self.slots@, theirs);
            }
            self.fill = other.fill;
            self.used = other.used;
            return Ok(());
        }
        // An empty table needs no duplicate checks.
        if self.fill == 0 {
            #[cfg(verus_keep_ghost)]
            proof! {
                lemma_count_bounds(self.slots@);
                lemma_count_bounds(theirs);
                // `mid` is empty, so `clean_layout` of nothing is its slots.
                lemma_all_empty(self.slots@);
                assert(theirs.take(0) =~= Seq::<Slot<K>>::empty());
                assert(clean_layout(full_entries(theirs.take(0)), mid@.len()) =~= self.slots@);
                assert(same_shape(self.slots@, clean_layout(full_entries(theirs.take(0)), mid@.len())));
                assert(theirs =~= theirs.take(n as int) + theirs.skip(n as int));
            }
            let mut i: usize = 0;
            #[cfg_attr(verus_keep_ghost, verus_spec(
                invariant
                    i <= n,
                    n == theirs.len(),
                    other.wf(),
                    other.slots@ == theirs,
                    self.slots@.len() == mid@.len(),
                    is_pow2(mid@.len() as int),
                    mid@.len() <= usize::MAX,
                    count_full(theirs) < mid@.len(),
                    same_shape(self.slots@, clean_layout(full_entries(theirs.take(i as int)), mid@.len())),
                    count_nonempty(self.slots@) == count_full(theirs.take(i as int)),
                    count_full(self.slots@) == count_full(theirs.take(i as int)),
                    self.used == mid.spec_used(),
                    self.fill == mid.spec_fill(),
                    self.finger == mid.spec_finger(),
                decreases n - i,
            ))]
            while i < n {
                #[cfg(verus_keep_ghost)]
                proof! {
                    lemma_take_step(theirs, i as int);
                    assert(theirs =~= theirs.take(i as int + 1) + theirs.skip(i as int + 1));
                    lemma_count_concat(theirs.take(i as int + 1), theirs.skip(i as int + 1));
                }
                if let Slot::Full { hash, key } = &other.slots[i] {
                    #[cfg(verus_keep_ghost)]
                    proof_decl! {
                        let ghost prev = self.slots@;
                        let ghost entries = full_entries(theirs.take(i as int));
                        let ghost layout = clean_layout(entries, mid@.len());
                    }
                    let copy = key.clone();
                    insert_clean(&mut self.slots, *hash, copy);
                    #[cfg(verus_keep_ghost)]
                    proof! {
                        let u = first_empty(prev, *hash);
                        lemma_count_update(prev, u, Slot::Full { hash: *hash, key: copy });
                        lemma_same_shape_first_empty(prev, layout, *hash);
                        lemma_clean_layout_push(entries, theirs[i as int], mid@.len());
                        assert(entries + seq![theirs[i as int]] =~= entries.push(theirs[i as int]));
                        let next = clean_layout(full_entries(theirs.take(i as int + 1)), mid@.len());
                        assert(next == layout.update(u, theirs[i as int]));
                        assert forall|j: int| 0 <= j < self.slots@.len() implies {
                            &&& #[trigger] slot_kind(self.slots@[j]) == slot_kind(next[j])
                            &&& slot_hash(self.slots@[j]) == slot_hash(next[j])
                        } by {
                            if j != u {
                                assert(slot_kind(prev[j]) == slot_kind(layout[j]));
                            }
                        }
                    }
                } else {
                    #[cfg(verus_keep_ghost)]
                    proof! {
                        let entries = full_entries(theirs.take(i as int));
                        assert(entries + Seq::<Slot<K>>::empty() =~= entries);
                    }
                }
                i += 1;
            }
            #[cfg(verus_keep_ghost)]
            proof! {
                assert(theirs.take(n as int) =~= theirs);
            }
            self.fill = other.used;
            self.used = other.used;
            return Ok(());
        }
        // We can't assure there are no duplicates, so do normal insertions.
        #[cfg(verus_keep_ghost)]
        proof_decl! {
            let ghost mut chain: Seq<SlotTable<K>> = seq![mid];
            assert(theirs.take(0) =~= Seq::<Slot<K>>::empty());
        }
        let mut i: usize = 0;
        #[cfg_attr(verus_keep_ghost, verus_spec(
            invariant
                i <= n,
                n == theirs.len(),
                other.slots@ == theirs,
                other.spec_used() > 0,
                self.wf(),
                callable::<K, F>(*eq),
                self.added_each(&mid, full_entries(theirs.take(i as int)), *eq, chain),
            decreases n - i,
        ))]
        while i < n {
            #[cfg(verus_keep_ghost)]
            proof! {
                lemma_take_step(theirs, i as int);
            }
            if let Slot::Full { hash, key } = &other.slots[i] {
                #[cfg(verus_keep_ghost)]
                proof_decl! {
                    let ghost prev = *self;
                    let ghost entries = full_entries(theirs.take(i as int));
                }
                let copy = key.clone();
                #[cfg(verus_keep_ghost)]
                proof_decl! {
                    let ghost copied = copy;
                }
                let added = self.add(*hash, copy, eq);
                if added.is_err() {
                    return Err(CapacityOverflow);
                }
                #[cfg(verus_keep_ghost)]
                proof! {
                    assert(self.add_outcome(&prev, *hash, copied, *eq));
                    assert(self.add_step(&prev, *hash, *eq));
                    let chain2 = chain.push(*self);
                    let entries2 = full_entries(theirs.take(i as int + 1));
                    assert(entries2 =~= entries.push(theirs[i as int]));
                    assert forall|j: int| 0 <= j < entries2.len()
                        implies #[trigger] chain2[j + 1].add_step(&chain2[j], slot_hash(entries2[j]), *eq) by {
                        if j < entries.len() {
                            assert(chain2[j + 1] == chain[j + 1]);
                            assert(chain2[j] == chain[j]);
                            assert(entries2[j] == entries[j]);
                        } else {
                            assert(chain2[j] == chain.last());
                        }
                    }
                    chain = chain2;
                }
            } else {
                #[cfg(verus_keep_ghost)]
                proof! {
                    let entries = full_entries(theirs.take(i as int));
                    assert(entries + Seq::<Slot<K>>::empty() =~= entries);
                }
            }
            i += 1;
        }
        #[cfg(verus_keep_ghost)]
        proof! {
            assert(theirs.take(n as int) =~= theirs);
        }
        Ok(())
    }
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
impl<K: Clone> Clone for SlotTable<K> {
    fn clone(&self) -> Self {
        self.duplicate()
    }
}
