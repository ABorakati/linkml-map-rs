//! Spec-level model of Python's insertion-ordered `dict` and of `list`, shared by
//! the kernels that transcribe upstream code which builds or edits them
//! (`schema_rules.rs`, `merged_row.rs`).
//!
//! A dict is a `Seq<(K, V)>` of its items in iteration order, with no key twice
//! (`keys_unique`). The operations follow CPython:
//!
//! * `d[k] = v` (`dict_set`): an existing key keeps its position and takes the
//!   new value; a new key is appended (`lemma_dict_set_existing`,
//!   `lemma_dict_set_new`).
//! * `del d[k]` (`dict_del`): the item leaves, the others keep their order. The
//!   `KeyError` of an absent key is left to the caller's transcription.
//! * `k in d` (`dict_has`) and `d[k]` (`dict_get`).
//!
//! A list is a `Seq<A>`; `list.remove(x)` drops the first occurrence
//! (`list_remove_first`).
//!
//! Nothing here is executable: the kernels run over vectors and are proved to
//! end where these operations, applied as upstream applies them, end.

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

crate::verus_only! {
    /// `k in d`.
    pub open spec fn dict_has<K, V>(d: Seq<(K, V)>, k: K) -> bool {
        exists|i: int| 0 <= i < d.len() && (#[trigger] d[i]).0 == k
    }

    /// No key appears twice (every Python dict).
    pub open spec fn keys_unique<K, V>(d: Seq<(K, V)>) -> bool {
        forall|i: int, j: int|
            0 <= i < d.len() && 0 <= j < d.len() && i != j ==> (#[trigger] d[i]).0 != (#[trigger] d[j]).0
    }

    /// The items of `s` that pass `p`, in order. (Written here rather than taken
    /// from vstd's `Seq::filter`, whose axioms, once in the crate's context, tip
    /// an unrelated proof in `inheritance.rs` over its resource limit.)
    pub open spec fn seq_filter<A>(s: Seq<A>, p: spec_fn(A) -> bool) -> Seq<A>
        decreases s.len(),
    {
        if s.len() == 0 {
            s
        } else {
            let r = seq_filter(s.drop_last(), p);
            if p(s.last()) { r.push(s.last()) } else { r }
        }
    }

    /// `d[k] = v`: an existing key's item is replaced in place, a new key is appended.
    pub open spec fn dict_set<K, V>(d: Seq<(K, V)>, k: K, v: V) -> Seq<(K, V)> {
        if dict_has(d, k) {
            d.map_values(|e: (K, V)| if e.0 == k { (k, v) } else { e })
        } else {
            d.push((k, v))
        }
    }

    /// `del d[k]` for a present key: the other items keep their order.
    pub open spec fn dict_del<K, V>(d: Seq<(K, V)>, k: K) -> Seq<(K, V)> {
        seq_filter(d, |e: (K, V)| e.0 != k)
    }

    /// `del d[k]` is the filter by any predicate that keeps exactly the other keys.
    pub proof fn lemma_dict_del_filter<K, V>(d: Seq<(K, V)>, k: K, p: spec_fn((K, V)) -> bool)
        requires
            forall|e: (K, V)| #[trigger] p(e) == (e.0 != k),
        ensures
            dict_del(d, k) == seq_filter(d, p),
    {
        assert(p =~= |e: (K, V)| e.0 != k);
    }

    /// `d[k]` for a present key.
    pub open spec fn dict_get<K, V>(d: Seq<(K, V)>, k: K) -> V {
        d[choose|i: int| 0 <= i < d.len() && (#[trigger] d[i]).0 == k].1
    }

    /// The keys of `d` in iteration order (`list(d)`).
    pub open spec fn dict_keys<K, V>(d: Seq<(K, V)>) -> Seq<K> {
        d.map_values(|e: (K, V)| e.0)
    }

    /// `l.remove(x)` when `x in l`: the first occurrence leaves.
    pub open spec fn list_remove_first<A>(l: Seq<A>, x: A) -> Seq<A>
        decreases l.len(),
    {
        if l.len() == 0 {
            l
        } else if l[0] == x {
            l.subrange(1, l.len() as int)
        } else {
            seq![l[0]].add(list_remove_first(l.subrange(1, l.len() as int), x))
        }
    }

    // ---- Lemmas -------------------------------------------------------------

    /// `d[k] = v` on a key at position `p` replaces that item and nothing else.
    pub proof fn lemma_dict_set_existing<K, V>(d: Seq<(K, V)>, k: K, v: V, p: int)
        requires
            keys_unique(d),
            0 <= p < d.len(),
            d[p].0 == k,
        ensures
            dict_set(d, k, v) == d.update(p, (k, v)),
    {
        assert(dict_has(d, k));
        assert(dict_set(d, k, v) =~= d.update(p, (k, v)));
    }

    /// `d[k] = v` on an absent key appends it.
    pub proof fn lemma_dict_set_new<K, V>(d: Seq<(K, V)>, k: K, v: V)
        requires
            !dict_has(d, k),
        ensures
            dict_set(d, k, v) == d.push((k, v)),
    {
    }

    /// `d[k]` is the value of the item with key `k`.
    pub proof fn lemma_dict_get<K, V>(d: Seq<(K, V)>, i: int)
        requires
            keys_unique(d),
            0 <= i < d.len(),
        ensures
            dict_get(d, d[i].0) == d[i].1,
    {
        let k = d[i].0;
        assert(d[i].0 == k);
        let c = choose|c: int| 0 <= c < d.len() && (#[trigger] d[c]).0 == k;
        assert(c == i);
    }

    /// Keys stay unique after `d[k] = v`.
    pub proof fn lemma_dict_set_unique<K, V>(d: Seq<(K, V)>, k: K, v: V)
        requires
            keys_unique(d),
        ensures
            keys_unique(dict_set(d, k, v)),
            dict_has(dict_set(d, k, v), k),
            forall|k2: K| k2 != k ==> #[trigger] dict_has(dict_set(d, k, v), k2) == dict_has(d, k2),
    {
        if dict_has(d, k) {
            let p = choose|p: int| 0 <= p < d.len() && (#[trigger] d[p]).0 == k;
            lemma_dict_set_existing(d, k, v, p);
            let r = d.update(p, (k, v));
            assert(r[p].0 == k);
            assert forall|k2: K| k2 != k implies #[trigger] dict_has(r, k2) == dict_has(d, k2) by {
                if dict_has(d, k2) {
                    let i = choose|i: int| 0 <= i < d.len() && (#[trigger] d[i]).0 == k2;
                    assert(r[i].0 == k2);
                }
                if dict_has(r, k2) {
                    let i = choose|i: int| 0 <= i < r.len() && (#[trigger] r[i]).0 == k2;
                    assert(d[i].0 == k2);
                }
            };
        } else {
            let r = d.push((k, v));
            assert(r[d.len() as int].0 == k);
            assert forall|k2: K| k2 != k implies #[trigger] dict_has(r, k2) == dict_has(d, k2) by {
                if dict_has(d, k2) {
                    let i = choose|i: int| 0 <= i < d.len() && (#[trigger] d[i]).0 == k2;
                    assert(r[i].0 == k2);
                }
                if dict_has(r, k2) {
                    let i = choose|i: int| 0 <= i < r.len() && (#[trigger] r[i]).0 == k2;
                    assert(d[i].0 == k2);
                }
            };
        }
    }

    /// Filtering twice is filtering by both predicates.
    pub proof fn lemma_filter_filter<A>(s: Seq<A>, p: spec_fn(A) -> bool, q: spec_fn(A) -> bool)
        ensures
            seq_filter(seq_filter(s, p), q) == seq_filter(s, |a: A| p(a) && q(a)),
        decreases s.len(),
    {
        if s.len() > 0 {
            lemma_filter_filter(s.drop_last(), p, q);
            if p(s.last()) {
                assert(seq_filter(s, p).drop_last() =~= seq_filter(s.drop_last(), p));
            }
        } else {
            assert(seq_filter(s, p) =~= s);
        }
    }

    /// Filtering keeps exactly the items that pass, so a key is in the result
    /// iff some item with that key passes.
    pub proof fn lemma_filter_has<K, V>(s: Seq<(K, V)>, p: spec_fn((K, V)) -> bool, k: K)
        ensures
            dict_has(seq_filter(s, p), k) <==> exists|i: int| 0 <= i < s.len() && (#[trigger] s[i]).0 == k && p(s[i]),
    {
        let f = seq_filter(s, p);
        if dict_has(f, k) {
            let i = choose|i: int| 0 <= i < f.len() && (#[trigger] f[i]).0 == k;
            lemma_filter_from(s, p, i);
            let j = choose|j: int| 0 <= j < s.len() && s[j] == f[i];
            assert(s[j].0 == k && p(s[j]));
        }
        if exists|i: int| 0 <= i < s.len() && (#[trigger] s[i]).0 == k && p(s[i]) {
            let i = choose|i: int| 0 <= i < s.len() && (#[trigger] s[i]).0 == k && p(s[i]);
            lemma_filter_keeps(s, p, i);
            assert(f.contains(s[i]));
            let j = choose|j: int| 0 <= j < f.len() && f[j] == s[i];
            assert(f[j].0 == k);
        }
    }

    /// Every item of the filtered sequence passes and comes from `s`.
    pub proof fn lemma_filter_from<A>(s: Seq<A>, p: spec_fn(A) -> bool, i: int)
        requires
            0 <= i < seq_filter(s, p).len(),
        ensures
            p(seq_filter(s, p)[i]),
            exists|j: int| 0 <= j < s.len() && s[j] == seq_filter(s, p)[i],
        decreases s.len(),
    {
        let g = seq_filter(s.drop_last(), p);
        if i < g.len() {
            lemma_filter_from(s.drop_last(), p, i);
            let j = choose|j: int| 0 <= j < s.drop_last().len() && s.drop_last()[j] == g[i];
            assert(s[j] == seq_filter(s, p)[i]);
        } else {
            assert(s[s.len() - 1] == seq_filter(s, p)[i]);
        }
    }

    /// Filtering a concatenation filters each part.
    pub proof fn lemma_filter_add<A>(a: Seq<A>, b: Seq<A>, p: spec_fn(A) -> bool)
        ensures
            seq_filter((a + b), p) == seq_filter(a, p) + seq_filter(b, p),
        decreases b.len(),
    {
        if b.len() == 0 {
            assert(a + b =~= a);
            assert(seq_filter(a, p) + seq_filter(b, p) =~= seq_filter(a, p));
        } else {
            lemma_filter_add(a, b.drop_last(), p);
            assert((a + b).drop_last() =~= a + b.drop_last());
            assert((a + b).last() == b.last());
            if p(b.last()) {
                assert(seq_filter(a, p) + seq_filter(b.drop_last(), p).push(b.last())
                    =~= (seq_filter(a, p) + seq_filter(b.drop_last(), p)).push(b.last()));
            }
        }
    }

    /// Two predicates that agree on every item filter alike.
    pub proof fn lemma_filter_congruent<A>(s: Seq<A>, p: spec_fn(A) -> bool, q: spec_fn(A) -> bool)
        requires
            forall|i: int| 0 <= i < s.len() ==> p(#[trigger] s[i]) == q(s[i]),
        ensures
            seq_filter(s, p) == seq_filter(s, q),
        decreases s.len(),
    {
        if s.len() > 0 {
            assert(p(s[s.len() - 1]) == q(s[s.len() - 1]));
            lemma_filter_congruent(s.drop_last(), p, q);
        }
    }

    /// A filter every item passes is the identity.
    pub proof fn lemma_filter_all_pass<A>(s: Seq<A>, p: spec_fn(A) -> bool)
        requires
            forall|i: int| 0 <= i < s.len() ==> p(#[trigger] s[i]),
        ensures
            seq_filter(s, p) == s,
        decreases s.len(),
    {
        if s.len() > 0 {
            assert(p(s[s.len() - 1]));
            lemma_filter_all_pass(s.drop_last(), p);
            assert(s.drop_last().push(s.last()) =~= s);
        }
    }

    /// A filter no item passes is empty.
    pub proof fn lemma_filter_none_pass<A>(s: Seq<A>, p: spec_fn(A) -> bool)
        requires
            forall|i: int| 0 <= i < s.len() ==> !p(#[trigger] s[i]),
        ensures
            seq_filter(s, p) == Seq::<A>::empty(),
    {
        if seq_filter(s, p).len() > 0 {
            lemma_filter_from(s, p, 0);
            let j = choose|j: int| 0 <= j < s.len() && s[j] == seq_filter(s, p)[0];
            assert(!p(s[j]));
        }
        assert(seq_filter(s, p) =~= Seq::<A>::empty());
    }

    /// Mapping then filtering is filtering by the predicate of the mapped item, then mapping.
    pub proof fn lemma_map_filter<A>(s: Seq<A>, f: spec_fn(A) -> A, q: spec_fn(A) -> bool)
        ensures
            seq_filter(s.map_values(f), q) == seq_filter(s, |a: A| q(f(a))).map_values(f),
        decreases s.len(),
    {
        let qf = |a: A| q(f(a));
        if s.len() > 0 {
            lemma_map_filter(s.drop_last(), f, q);
            assert(s.map_values(f).drop_last() =~= s.drop_last().map_values(f));
            assert(s.map_values(f).last() == f(s.last()));
            if qf(s.last()) {
                assert(seq_filter(s.drop_last(), qf).push(s.last()).map_values(f)
                    =~= seq_filter(s.drop_last(), qf).map_values(f).push(f(s.last())));
            }
        } else {
            assert(s.map_values(f) =~= s);
        }
    }

    /// An item that passes is in the filtered sequence.
    pub proof fn lemma_filter_keeps<A>(s: Seq<A>, p: spec_fn(A) -> bool, i: int)
        requires
            0 <= i < s.len(),
            p(s[i]),
        ensures
            seq_filter(s, p).contains(s[i]),
        decreases s.len(),
    {
        let f = seq_filter(s, p);
        if i == s.len() - 1 {
            assert(f[f.len() - 1] == s[i]);
        } else {
            lemma_filter_keeps(s.drop_last(), p, i);
            let g = seq_filter(s.drop_last(), p);
            let j = choose|j: int| 0 <= j < g.len() && g[j] == s[i];
            if p(s.last()) {
                assert(f[j] == g[j]);
            }
        }
    }

    /// Filtering keeps keys unique.
    pub proof fn lemma_filter_unique<K, V>(s: Seq<(K, V)>, p: spec_fn((K, V)) -> bool)
        requires
            keys_unique(s),
        ensures
            keys_unique(seq_filter(s, p)),
        decreases s.len(),
    {
        if s.len() > 0 {
            let d = s.drop_last();
            assert(keys_unique(d));
            lemma_filter_unique(d, p);
            if p(s.last()) {
                let f = seq_filter(d, p);
                let r = f.push(s.last());
                assert forall|i: int, j: int|
                    0 <= i < r.len() && 0 <= j < r.len() && i != j implies (#[trigger] r[i]).0 != (#[trigger] r[j]).0
                by {
                    if i < f.len() && j < f.len() {
                    } else if i < f.len() {
                        lemma_filter_from(d, p, i);
                        let a = choose|a: int| 0 <= a < d.len() && d[a] == f[i];
                        assert(s[a] == d[a]);
                        assert(s[s.len() - 1] == s.last());
                    } else if j < f.len() {
                        lemma_filter_from(d, p, j);
                        let a = choose|a: int| 0 <= a < d.len() && d[a] == f[j];
                        assert(s[a] == d[a]);
                        assert(s[s.len() - 1] == s.last());
                    }
                };
            }
        }
    }

    /// `del d[k]` keeps keys unique, removes `k` and keeps every other key.
    pub proof fn lemma_dict_del<K, V>(d: Seq<(K, V)>, k: K)
        requires
            keys_unique(d),
        ensures
            keys_unique(dict_del(d, k)),
            !dict_has(dict_del(d, k), k),
            forall|k2: K| k2 != k ==> #[trigger] dict_has(dict_del(d, k), k2) == dict_has(d, k2),
    {
        let p = |e: (K, V)| e.0 != k;
        lemma_filter_unique(d, p);
        lemma_filter_has(d, p, k);
        assert forall|k2: K| k2 != k implies #[trigger] dict_has(dict_del(d, k), k2) == dict_has(d, k2) by {
            lemma_filter_has(d, p, k2);
        };
    }

    /// `l.remove(x)` removes the first occurrence: at the first index `p` holding `x`.
    pub proof fn lemma_list_remove_first<A>(l: Seq<A>, x: A, p: int)
        requires
            0 <= p < l.len(),
            l[p] == x,
            forall|q: int| 0 <= q < p ==> l[q] != x,
        ensures
            list_remove_first(l, x) == l.remove(p),
        decreases l.len(),
    {
        if p == 0 {
            assert(l.subrange(1, l.len() as int) =~= l.remove(0));
        } else {
            let t = l.subrange(1, l.len() as int);
            assert(l[0] != x);
            assert forall|q: int| 0 <= q < p - 1 implies t[q] != x by {
                assert(t[q] == l[q + 1]);
            };
            lemma_list_remove_first(t, x, p - 1);
            assert(seq![l[0]].add(t.remove(p - 1)) =~= l.remove(p));
        }
    }
}
