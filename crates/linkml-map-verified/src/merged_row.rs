//! Verified multi-table merged-row cell state machine for `linkml-map-core::engine::merged_row`.
//!
//! Models unqualified column resolution across merged join tables:
//! - A column starts [`ColumnOrigin::Absent`].
//! - Seeing the column in a single table transitions it to [`ColumnOrigin::Unique`].
//! - Seeing the column again from the same table is idempotent.
//! - Seeing the column from a distinct table when it is not the join key transitions
//!   it to [`ColumnOrigin::Ambiguous`], never silently overwriting with the later table.
//! - Once [`ColumnOrigin::Ambiguous`], further merges stay [`ColumnOrigin::Ambiguous`].

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg(verus_keep_ghost)]
use crate::pydict::*;

/// Table index representing the parent side of a pairwise row merge.
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const PARENT_TABLE: usize = 0;

/// Table index representing the incoming joined side of a pairwise row merge.
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const JOINED_TABLE: usize = 1;

/// Resolution state of an unqualified column across merged join tables.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ColumnOrigin {
    /// The column is not present in any table merged so far.
    Absent,
    /// The column belongs unambiguously to a single table (identified by `usize`).
    Unique(usize),
    /// The column collided across distinct tables (upstream `_AMBIGUOUS` sentinel).
    Ambiguous,
}

/// Outcome of looking up an unqualified column in a merged row.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ColumnLookup {
    /// The column is absent from all merged tables.
    Missing,
    /// The column resolves uniquely to table `usize`.
    Resolved(usize),
    /// The column is ambiguous and must raise an error rather than returning a value.
    Ambiguous,
}

/// A column of a pairwise merge, named by where it sits: the parent map's `i`-th
/// column, the parent's `a`-th inherited ambiguous column, or the joined row's
/// `j`-th column when the parent has no column of that name.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MergeKey {
    Parent(usize),
    Inherited(usize),
    Joined(usize),
}

/// A cell of a merged row: the parent's `i`-th value, the joined row's `j`-th
/// value, or upstream's `_AMBIGUOUS` sentinel.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MergeValue {
    Parent(usize),
    Joined(usize),
    Ambiguous,
}

/// What [`plan_merge`] tells core to build: the merged map's columns in order
/// (none ambiguous), and the ambiguous columns.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergePlan {
    pub map: Vec<(MergeKey, MergeValue)>,
    pub ambiguous: Vec<MergeKey>,
}

crate::verus_only! {
    /// Pure specification of a single column-origin merge transition.
    pub open spec fn merge_origin_spec(
        existing: ColumnOrigin,
        incoming_table: usize,
        is_join_key: bool,
    ) -> ColumnOrigin {
        match existing {
            ColumnOrigin::Absent => ColumnOrigin::Unique(incoming_table),
            ColumnOrigin::Unique(t) => {
                if t == incoming_table || is_join_key {
                    ColumnOrigin::Unique(t)
                } else {
                    ColumnOrigin::Ambiguous
                }
            }
            ColumnOrigin::Ambiguous => ColumnOrigin::Ambiguous,
        }
    }

    /// Pure specification of merging a column that may or may not be present in the incoming table.
    pub open spec fn merge_optional_spec(
        existing: ColumnOrigin,
        incoming_table: usize,
        present_in_incoming: bool,
        is_join_key: bool,
    ) -> ColumnOrigin {
        if present_in_incoming {
            merge_origin_spec(existing, incoming_table, is_join_key)
        } else {
            existing
        }
    }

    /// Pure specification of unqualified column lookup.
    pub open spec fn lookup_spec(origin: ColumnOrigin) -> ColumnLookup {
        match origin {
            ColumnOrigin::Absent => ColumnLookup::Missing,
            ColumnOrigin::Unique(t) => ColumnLookup::Resolved(t),
            ColumnOrigin::Ambiguous => ColumnLookup::Ambiguous,
        }
    }

    // ---- Upstream `ObjectTransformer._merge_rows`, transcribed ---------------
    //
    //     ambiguous = {k for k in parent_row if k in joined_row and k != join_key}
    //     merged = {}
    //     for k, v in parent_row.items():
    //         merged[k] = _AMBIGUOUS if k in ambiguous else v
    //     for k, v in joined_row.items():
    //         if k not in merged:
    //             merged[k] = v
    //
    // (`transformer/object_transformer.py` at v0.6.0; the logging and
    // `rows_by_table` are left out.) `amb` is the `_AMBIGUOUS` sentinel.

    /// `k in ambiguous`.
    pub open spec fn in_ambiguous<K, V>(parent: Seq<(K, V)>, joined: Seq<(K, V)>, join_key: K, k: K) -> bool {
        dict_has(parent, k) && dict_has(joined, k) && k != join_key
    }

    /// `for k, v in parent_row.items()[:n]: merged[k] = _AMBIGUOUS if k in ambiguous else v`.
    pub open spec fn py_merge_parent<K, V>(
        merged: Seq<(K, V)>,
        parent: Seq<(K, V)>,
        joined: Seq<(K, V)>,
        join_key: K,
        amb: V,
        n: nat,
    ) -> Seq<(K, V)>
        decreases n,
    {
        if n == 0 {
            merged
        } else {
            let m = py_merge_parent(merged, parent, joined, join_key, amb, (n - 1) as nat);
            let (k, v) = parent[n - 1];
            dict_set(m, k, if in_ambiguous(parent, joined, join_key, k) { amb } else { v })
        }
    }

    /// `for k, v in joined_row.items()[:n]: if k not in merged: merged[k] = v`.
    pub open spec fn py_merge_joined<K, V>(merged: Seq<(K, V)>, joined: Seq<(K, V)>, n: nat) -> Seq<(K, V)>
        decreases n,
    {
        if n == 0 {
            merged
        } else {
            let m = py_merge_joined(merged, joined, (n - 1) as nat);
            let (k, v) = joined[n - 1];
            if !dict_has(m, k) { dict_set(m, k, v) } else { m }
        }
    }

    /// `_merge_rows(parent_row, joined_row, join_key, ...)`'s merged dict.
    pub open spec fn py_merge_rows<K, V>(parent: Seq<(K, V)>, joined: Seq<(K, V)>, join_key: K, amb: V) -> Seq<(K, V)> {
        let m = py_merge_parent(Seq::empty(), parent, joined, join_key, amb, parent.len());
        py_merge_joined(m, joined, joined.len())
    }

    // ---- The kernel's view --------------------------------------------------

    /// The parent's non-ambiguous columns: `(Parent(i), Parent(i))` for each `i`.
    pub open spec fn parent_model(n: nat) -> Seq<(MergeKey, MergeValue)> {
        Seq::new(n, |i: int| (MergeKey::Parent(i as usize), MergeValue::Parent(i as usize)))
    }

    pub open spec fn not_ambiguous(e: (MergeKey, MergeValue)) -> bool {
        e.1 != MergeValue::Ambiguous
    }

    /// `not_ambiguous` as a filter predicate.
    pub open spec fn keep_unambiguous() -> spec_fn((MergeKey, MergeValue)) -> bool {
        |e: (MergeKey, MergeValue)| not_ambiguous(e)
    }

    /// `parent` is an upstream row (a plain row or an earlier merge) that core holds
    /// as `parent_model(n_parent)` (its columns other than `_AMBIGUOUS`, in order)
    /// plus `n_inherited` ambiguous names: its keys are distinct, its
    /// non-ambiguous items are those columns, in that order, and its ambiguous
    /// items are exactly the inherited names.
    pub open spec fn parent_ok(parent: Seq<(MergeKey, MergeValue)>, n_parent: nat, n_inherited: nat) -> bool {
        &&& keys_unique(parent)
        &&& seq_filter(parent, keep_unambiguous()) == parent_model(n_parent)
        &&& forall|i: int| 0 <= i < parent.len() ==> match (#[trigger] parent[i]).0 {
            MergeKey::Parent(_) => parent[i].1 != MergeValue::Ambiguous,
            MergeKey::Inherited(a) => (a as int) < n_inherited && parent[i].1 == MergeValue::Ambiguous,
            MergeKey::Joined(_) => false,
        }
        &&& forall|a: int| 0 <= a < n_inherited ==> #[trigger] dict_has(parent, MergeKey::Inherited(a as usize))
    }

    /// The key of the joined row's column `j`: the parent's key of the same name
    /// if it has one (`parent_in_joined[i] == Some(j)` or
    /// `inherited_in_joined[a] == Some(j)`), else `Joined(j)`.
    pub open spec fn joined_key(pij: Seq<Option<usize>>, iij: Seq<Option<usize>>, j: int) -> MergeKey {
        if exists|i: int| 0 <= i < pij.len() && pij[i] == Some(j as usize) {
            MergeKey::Parent((choose|i: int| 0 <= i < pij.len() && pij[i] == Some(j as usize)) as usize)
        } else if exists|a: int| 0 <= a < iij.len() && iij[a] == Some(j as usize) {
            MergeKey::Inherited((choose|a: int| 0 <= a < iij.len() && iij[a] == Some(j as usize)) as usize)
        } else {
            MergeKey::Joined(j as usize)
        }
    }

    /// The joined row: column `j` has key `joined_key(j)` and value `Joined(j)`.
    pub open spec fn joined_model(pij: Seq<Option<usize>>, iij: Seq<Option<usize>>, n_joined: nat) -> Seq<(MergeKey, MergeValue)> {
        Seq::new(n_joined, |j: int| (joined_key(pij, iij, j), MergeValue::Joined(j as usize)))
    }

    /// Distinct names look up distinct joined columns, all in range.
    pub open spec fn lookups_ok(pij: Seq<Option<usize>>, iij: Seq<Option<usize>>, n_joined: nat) -> bool {
        &&& pij.len() <= usize::MAX
        &&& iij.len() <= usize::MAX
        &&& n_joined <= usize::MAX
        &&& forall|i: int| 0 <= i < pij.len() && (#[trigger] pij[i]).is_some() ==> (pij[i].unwrap() as int) < n_joined
        &&& forall|a: int| 0 <= a < iij.len() && (#[trigger] iij[a]).is_some() ==> (iij[a].unwrap() as int) < n_joined
        &&& forall|i: int, k: int| 0 <= i < pij.len() && 0 <= k < pij.len() && i != k && (#[trigger] pij[i]).is_some()
            ==> pij[i] != #[trigger] pij[k]
        &&& forall|a: int, b: int| 0 <= a < iij.len() && 0 <= b < iij.len() && a != b && (#[trigger] iij[a]).is_some()
            ==> iij[a] != #[trigger] iij[b]
        &&& forall|i: int, a: int| 0 <= i < pij.len() && 0 <= a < iij.len() && (#[trigger] pij[i]).is_some()
            ==> pij[i] != #[trigger] iij[a]
    }

    /// `join_key` is the parent's column `i` exactly when `is_join_key[i]`.
    pub open spec fn join_key_ok(join_key: MergeKey, is_join_key: Seq<bool>) -> bool {
        forall|i: int| 0 <= i < is_join_key.len() ==> (join_key == MergeKey::Parent(i as usize)) == #[trigger] is_join_key[i]
    }

    /// Core's `(map, ambiguous)` stands for the upstream merged dict `m`: `map` is
    /// `m` without its `_AMBIGUOUS` items, in order, and `ambiguous` lists, once
    /// each, exactly the keys `m` maps to `_AMBIGUOUS`.
    pub open spec fn represents(map: Seq<(MergeKey, MergeValue)>, ambiguous: Seq<MergeKey>, m: Seq<(MergeKey, MergeValue)>) -> bool {
        &&& map == seq_filter(m, keep_unambiguous())
        &&& forall|k: MergeKey| ambiguous.contains(k) <==> #[trigger] m.contains((k, MergeValue::Ambiguous))
        &&& ambiguous.no_duplicates()
    }

    // ---- From the transcription to the kernel's closed form -----------------

    /// `_AMBIGUOUS if k in ambiguous else v` applied to an item.
    pub open spec fn mark<K, V>(parent: Seq<(K, V)>, joined: Seq<(K, V)>, join_key: K, amb: V) -> spec_fn((K, V)) -> (K, V) {
        |e: (K, V)| (e.0, if in_ambiguous(parent, joined, join_key, e.0) { amb } else { e.1 })
    }

    /// The parent loop rewrites each item in place: keys are distinct, so every
    /// `merged[k] = ...` appends.
    pub proof fn lemma_merge_parent<K, V>(parent: Seq<(K, V)>, joined: Seq<(K, V)>, join_key: K, amb: V, n: nat)
        requires
            keys_unique(parent),
            n <= parent.len(),
        ensures
            py_merge_parent(Seq::empty(), parent, joined, join_key, amb, n)
                == parent.take(n as int).map_values(mark(parent, joined, join_key, amb)),
        decreases n,
    {
        let f = mark(parent, joined, join_key, amb);
        if n == 0 {
            assert(parent.take(0).map_values(f) =~= Seq::<(K, V)>::empty());
        } else {
            lemma_merge_parent(parent, joined, join_key, amb, (n - 1) as nat);
            let m = parent.take(n - 1).map_values(f);
            let k = parent[n - 1].0;
            if dict_has(m, k) {
                let i = choose|i: int| 0 <= i < m.len() && (#[trigger] m[i]).0 == k;
                assert(parent[i].0 == k);
            }
            assert(parent.take(n as int).map_values(f) =~= m.push(f(parent[n - 1])));
        }
    }

    /// The joined loop appends, in order, the joined items whose key the parent
    /// part lacks (the joined keys are distinct, so none is added twice).
    pub proof fn lemma_merge_joined<K, V>(m: Seq<(K, V)>, joined: Seq<(K, V)>, n: nat)
        requires
            keys_unique(joined),
            n <= joined.len(),
        ensures
            py_merge_joined(m, joined, n) == m + seq_filter(joined.take(n as int), |e: (K, V)| !dict_has(m, e.0)),
        decreases n,
    {
        let p = |e: (K, V)| !dict_has(m, e.0);
        if n == 0 {
            assert(seq_filter(joined.take(0), p) =~= Seq::<(K, V)>::empty());
            assert(m + Seq::<(K, V)>::empty() =~= m);
        } else {
            lemma_merge_joined(m, joined, (n - 1) as nat);
            let x = seq_filter(joined.take(n - 1), p);
            let cur = m + x;
            let (k, v) = joined[n - 1];
            assert(joined.take(n as int).drop_last() =~= joined.take(n - 1));
            lemma_filter_has(joined.take(n - 1), p, k);
            if dict_has(x, k) {
                let i = choose|i: int| 0 <= i < joined.take(n - 1).len() && (#[trigger] joined.take(n - 1)[i]).0 == k && p(joined.take(n - 1)[i]);
                assert(joined[i].0 == k);
            }
            if dict_has(cur, k) {
                let i = choose|i: int| 0 <= i < cur.len() && (#[trigger] cur[i]).0 == k;
                if i >= m.len() {
                    assert(x[i - m.len()].0 == k);
                }
            }
            if !dict_has(m, k) {
                assert(!dict_has(cur, k));
                lemma_dict_set_new(cur, k, v);
                assert(cur.push((k, v)) =~= m + x.push(joined[n - 1]));
            } else {
                assert(dict_has(cur, k)) by {
                    let i = choose|i: int| 0 <= i < m.len() && (#[trigger] m[i]).0 == k;
                    assert(cur[i].0 == k);
                };
            }
        }
    }

    /// The parent loop keeps the keys.
    pub proof fn lemma_map_has<K, V>(s: Seq<(K, V)>, f: spec_fn((K, V)) -> (K, V), k: K)
        requires
            forall|e: (K, V)| (#[trigger] f(e)).0 == e.0,
        ensures
            dict_has(s.map_values(f), k) == dict_has(s, k),
    {
        if dict_has(s, k) {
            let i = choose|i: int| 0 <= i < s.len() && (#[trigger] s[i]).0 == k;
            assert(s.map_values(f)[i].0 == k);
        }
        if dict_has(s.map_values(f), k) {
            let i = choose|i: int| 0 <= i < s.map_values(f).len() && (#[trigger] s.map_values(f)[i]).0 == k;
            assert(f(s[i]).0 == s[i].0);
        }
    }

    /// Whether the parent's column `i` is a key of the joined row.
    pub proof fn lemma_joined_has_parent(pij: Seq<Option<usize>>, iij: Seq<Option<usize>>, n_joined: nat, i: int)
        requires
            lookups_ok(pij, iij, n_joined),
            0 <= i < pij.len(),
            i <= usize::MAX,
        ensures
            dict_has(joined_model(pij, iij, n_joined), MergeKey::Parent(i as usize)) == pij[i].is_some(),
    {
        let jm = joined_model(pij, iij, n_joined);
        if pij[i].is_some() {
            let j = pij[i].unwrap() as int;
            assert(pij[i] == Some(j as usize));
            let c = choose|c: int| 0 <= c < pij.len() && pij[c] == Some(j as usize);
            if c != i {
                assert(pij[i] != pij[c]);
            }
            assert(jm[j].0 == MergeKey::Parent(i as usize));
        }
        if dict_has(jm, MergeKey::Parent(i as usize)) {
            let j = choose|j: int| 0 <= j < jm.len() && (#[trigger] jm[j]).0 == MergeKey::Parent(i as usize);
            assert(joined_key(pij, iij, j) == MergeKey::Parent(i as usize));
            assert(exists|c: int| 0 <= c < pij.len() && pij[c] == Some(j as usize));
            let c = choose|c: int| 0 <= c < pij.len() && pij[c] == Some(j as usize);
            assert(c as usize == i as usize);
        }
    }

    /// The joined row's keys are distinct.
    pub proof fn lemma_joined_unique(pij: Seq<Option<usize>>, iij: Seq<Option<usize>>, n_joined: nat)
        requires
            lookups_ok(pij, iij, n_joined),
        ensures
            keys_unique(joined_model(pij, iij, n_joined)),
    {
        let jm = joined_model(pij, iij, n_joined);
        assert forall|x: int, y: int| 0 <= x < jm.len() && 0 <= y < jm.len() && x != y
            implies (#[trigger] jm[x]).0 != (#[trigger] jm[y]).0
        by {
            let kx = joined_key(pij, iij, x);
            let ky = joined_key(pij, iij, y);
            if kx == ky {
                match kx {
                    MergeKey::Parent(c) => {
                        assert(exists|i: int| 0 <= i < pij.len() && pij[i] == Some(x as usize));
                        assert(exists|i: int| 0 <= i < pij.len() && pij[i] == Some(y as usize));
                        let cx = choose|i: int| 0 <= i < pij.len() && pij[i] == Some(x as usize);
                        let cy = choose|i: int| 0 <= i < pij.len() && pij[i] == Some(y as usize);
                        assert(cx as usize == cy as usize);
                        assert(cx == cy);
                        assert(x as usize == y as usize);
                    },
                    MergeKey::Inherited(c) => {
                        assert(!exists|i: int| 0 <= i < pij.len() && pij[i] == Some(x as usize));
                        assert(exists|a: int| 0 <= a < iij.len() && iij[a] == Some(x as usize));
                        assert(exists|a: int| 0 <= a < iij.len() && iij[a] == Some(y as usize));
                        let cx = choose|a: int| 0 <= a < iij.len() && iij[a] == Some(x as usize);
                        let cy = choose|a: int| 0 <= a < iij.len() && iij[a] == Some(y as usize);
                        assert(cx as usize == cy as usize);
                        assert(cx == cy);
                        assert(x as usize == y as usize);
                    },
                    MergeKey::Joined(c) => {},
                }
            }
        };
    }

    /// The parent columns core keeps in the map: all but those the joined row
    /// also has, unless they are the join key.
    pub open spec fn parent_kept(pij: Seq<Option<usize>>, pjk: Seq<bool>) -> spec_fn((MergeKey, MergeValue)) -> bool {
        |e: (MergeKey, MergeValue)| match e.0 {
            MergeKey::Parent(i) => !((i as int) < pij.len() && pij[i as int].is_some() && !pjk[i as int]),
            _ => true,
        }
    }

    /// The joined columns the parent has no column of the same name for.
    pub open spec fn joined_new() -> spec_fn((MergeKey, MergeValue)) -> bool {
        |e: (MergeKey, MergeValue)| match e.0 {
            MergeKey::Joined(_) => true,
            _ => false,
        }
    }

    /// The kernel's map, in closed form.
    pub open spec fn plan_map(pij: Seq<Option<usize>>, pjk: Seq<bool>, iij: Seq<Option<usize>>, n_joined: nat) -> Seq<(MergeKey, MergeValue)> {
        seq_filter(parent_model(pij.len()), parent_kept(pij, pjk)) + seq_filter(joined_model(pij, iij, n_joined), joined_new())
    }

    /// The kernel's ambiguous columns, in closed form.
    pub open spec fn plan_ambiguous(pij: Seq<Option<usize>>, pjk: Seq<bool>, n_inherited: nat, k: MergeKey) -> bool {
        match k {
            MergeKey::Parent(i) => (i as int) < pij.len() && pij[i as int].is_some() && !pjk[i as int],
            MergeKey::Inherited(a) => (a as int) < n_inherited,
            MergeKey::Joined(_) => false,
        }
    }

    /// The origin of the joined row's column `j` before it is merged: ambiguous if
    /// it is an inherited ambiguous name, the parent's if the parent map has it.
    pub open spec fn joined_origin(pij: Seq<Option<usize>>, iij: Seq<Option<usize>>, j: int) -> ColumnOrigin {
        if exists|a: int| 0 <= a < iij.len() && iij[a] == Some(j as usize) {
            ColumnOrigin::Ambiguous
        } else if exists|i: int| 0 <= i < pij.len() && pij[i] == Some(j as usize) {
            ColumnOrigin::Unique(PARENT_TABLE)
        } else {
            ColumnOrigin::Absent
        }
    }

    /// `x in s + [y]` iff `x in s` or `x == y`.
    pub proof fn lemma_push_contains<A>(s: Seq<A>, y: A, x: A)
        ensures
            s.push(y).contains(x) == (s.contains(x) || x == y),
    {
        if s.contains(x) {
            let i = choose|i: int| 0 <= i < s.len() && s[i] == x;
            assert(s.push(y)[i] == x);
        }
        if x == y {
            assert(s.push(y)[s.len() as int] == x);
        }
        if s.push(y).contains(x) {
            let i = choose|i: int| 0 <= i < s.push(y).len() && s.push(y)[i] == x;
            if i < s.len() {
                assert(s[i] == x);
            }
        }
    }

    /// The parent's column `i` is a key of the upstream parent row.
    pub proof fn lemma_parent_has(parent: Seq<(MergeKey, MergeValue)>, n_parent: nat, n_inherited: nat, i: int)
        requires
            parent_ok(parent, n_parent, n_inherited),
            0 <= i < n_parent,
        ensures
            exists|x: int| 0 <= x < parent.len() && parent[x] == (MergeKey::Parent(i as usize), MergeValue::Parent(i as usize)),
            dict_has(parent, MergeKey::Parent(i as usize)),
    {
        lemma_filter_from(parent, keep_unambiguous(), i);
        let x = choose|x: int| 0 <= x < parent.len() && parent[x] == seq_filter(parent, keep_unambiguous())[i];
        assert(parent[x].0 == MergeKey::Parent(i as usize));
    }

    /// A parent-column key of the upstream parent row is one of core's columns.
    pub proof fn lemma_parent_key_in_range(parent: Seq<(MergeKey, MergeValue)>, n_parent: nat, n_inherited: nat, x: int, i: usize)
        requires
            parent_ok(parent, n_parent, n_inherited),
            0 <= x < parent.len(),
            parent[x].0 == MergeKey::Parent(i),
        ensures
            (i as int) < n_parent,
            parent[x] == (MergeKey::Parent(i), MergeValue::Parent(i)),
    {
        assert(keep_unambiguous()(parent[x]));
        lemma_filter_keeps(parent, keep_unambiguous(), x);
        let pm = parent_model(n_parent);
        assert(pm.contains(parent[x]));
        let y = choose|y: int| 0 <= y < pm.len() && pm[y] == parent[x];
        assert(pm[y] == (MergeKey::Parent(y as usize), MergeValue::Parent(y as usize)));
    }

    /// The kernel's `(map, ambiguous)` represents upstream's merged dict, for every
    /// upstream parent row core's parent stands for and every join key with the
    /// names core compared.
    pub proof fn lemma_merge_represents(
        pij: Seq<Option<usize>>,
        pjk: Seq<bool>,
        iij: Seq<Option<usize>>,
        n_joined: nat,
        parent: Seq<(MergeKey, MergeValue)>,
        join_key: MergeKey,
        map: Seq<(MergeKey, MergeValue)>,
        ambiguous: Seq<MergeKey>,
    )
        requires
            lookups_ok(pij, iij, n_joined),
            pjk.len() == pij.len(),
            parent_ok(parent, pij.len(), iij.len()),
            join_key_ok(join_key, pjk),
            map == plan_map(pij, pjk, iij, n_joined),
            forall|k: MergeKey| ambiguous.contains(k) <==> #[trigger] plan_ambiguous(pij, pjk, iij.len(), k),
            ambiguous.no_duplicates(),
        ensures
            represents(map, ambiguous, py_merge_rows(parent, joined_model(pij, iij, n_joined), join_key, MergeValue::Ambiguous)),
    {
        let np = pij.len();
        let ni = iij.len();
        let jm = joined_model(pij, iij, n_joined);
        let amb = MergeValue::Ambiguous;
        let f = mark(parent, jm, join_key, amb);
        let keep = keep_unambiguous();
        lemma_joined_unique(pij, iij, n_joined);
        lemma_merge_parent(parent, jm, join_key, amb, parent.len());
        assert(parent.take(parent.len() as int) =~= parent);
        let m1 = parent.map_values(f);
        lemma_merge_joined(m1, jm, jm.len());
        assert(jm.take(jm.len() as int) =~= jm);
        let pm = |e: (MergeKey, MergeValue)| !dict_has(m1, e.0);
        let jnew = seq_filter(jm, pm);
        let m = m1 + jnew;
        assert(py_merge_rows(parent, jm, join_key, amb) == m);

        // The joined part: the joined columns whose key the parent lacks.
        assert forall|j: int| 0 <= j < jm.len() implies pm(#[trigger] jm[j]) == joined_new()(jm[j]) by {
            lemma_map_has(parent, f, jm[j].0);
            match jm[j].0 {
                MergeKey::Parent(c) => {
                    let i = choose|i: int| 0 <= i < pij.len() && pij[i] == Some(j as usize);
                    lemma_parent_has(parent, np, ni, i);
                },
                MergeKey::Inherited(a) => {
                    let b = choose|b: int| 0 <= b < iij.len() && iij[b] == Some(j as usize);
                    assert(dict_has(parent, MergeKey::Inherited(b as usize)));
                },
                MergeKey::Joined(c) => {
                    if dict_has(parent, jm[j].0) {
                        let x = choose|x: int| 0 <= x < parent.len() && (#[trigger] parent[x]).0 == jm[j].0;
                        assert(match parent[x].0 { MergeKey::Joined(_) => false, _ => true });
                    }
                },
            }
        };
        lemma_filter_congruent(jm, pm, joined_new());
        assert forall|j: int| 0 <= j < jnew.len() implies keep(#[trigger] jnew[j]) by {
            lemma_filter_from(jm, pm, j);
        };
        lemma_filter_all_pass(jnew, keep);
        lemma_filter_add(m1, jnew, keep);

        // The parent part: the columns other than `_AMBIGUOUS`, in order.
        let q = |e: (MergeKey, MergeValue)| keep(f(e));
        lemma_map_filter(parent, f, keep);
        assert forall|j: int| 0 <= j < seq_filter(parent, q).len() implies
            #[trigger] f(seq_filter(parent, q)[j]) == seq_filter(parent, q)[j]
        by {
            lemma_filter_from(parent, q, j);
        };
        assert(seq_filter(parent, q).map_values(f) =~= seq_filter(parent, q));
        let r = |e: (MergeKey, MergeValue)| !in_ambiguous(parent, jm, join_key, e.0);
        lemma_filter_filter(parent, keep, r);
        assert(q =~= |e: (MergeKey, MergeValue)| keep(e) && r(e));
        let pmod = parent_model(np);
        assert forall|i: int| 0 <= i < pmod.len() implies r(#[trigger] pmod[i]) == parent_kept(pij, pjk)(pmod[i]) by {
            lemma_parent_has(parent, np, ni, i);
            lemma_joined_has_parent(pij, iij, n_joined, i);
        };
        lemma_filter_congruent(pmod, r, parent_kept(pij, pjk));

        // The ambiguous keys.
        assert forall|k: MergeKey| ambiguous.contains(k) <==> #[trigger] m.contains((k, amb)) by {
            if plan_ambiguous(pij, pjk, ni, k) {
                match k {
                    MergeKey::Parent(i) => {
                        lemma_parent_has(parent, np, ni, i as int);
                        let x = choose|x: int| 0 <= x < parent.len()
                            && parent[x] == (MergeKey::Parent(i), MergeValue::Parent(i));
                        lemma_joined_has_parent(pij, iij, n_joined, i as int);
                        assert(m[x] == (k, amb));
                    },
                    MergeKey::Inherited(a) => {
                        assert(dict_has(parent, MergeKey::Inherited((a as int) as usize)));
                        let x = choose|x: int| 0 <= x < parent.len() && (#[trigger] parent[x]).0 == MergeKey::Inherited(a);
                        assert(m[x] == (k, amb));
                    },
                    MergeKey::Joined(_) => {},
                }
            }
            if m.contains((k, amb)) {
                let x = choose|x: int| 0 <= x < m.len() && m[x] == (k, amb);
                if x >= m1.len() {
                    lemma_filter_from(jm, pm, x - m1.len());
                } else {
                    assert(f(parent[x]) == (k, amb));
                    match parent[x].0 {
                        MergeKey::Parent(i) => {
                            lemma_parent_key_in_range(parent, np, ni, x, i);
                            lemma_joined_has_parent(pij, iij, n_joined, i as int);
                        },
                        _ => {},
                    }
                }
            }
        };
    }

    /// The inherited ambiguous names as upstream items.
    pub open spec fn inherited_model(n: nat) -> Seq<(MergeKey, MergeValue)> {
        Seq::new(n, |a: int| (MergeKey::Inherited(a as usize), MergeValue::Ambiguous))
    }

    /// `plan_merge`'s guarantee is not vacuous: whenever at most one parent column
    /// is the join key (as with distinct column names), some upstream parent row
    /// and join key meet its hypotheses: the parent map's columns followed by the
    /// inherited names, and that column's key (or any key that is no parent
    /// column).
    pub proof fn lemma_merge_hypotheses_hold(pjk: Seq<bool>, n_inherited: nat)
        requires
            pjk.len() <= usize::MAX,
            n_inherited <= usize::MAX,
            forall|i: int, k: int| 0 <= i < pjk.len() && 0 <= k < pjk.len() && #[trigger] pjk[i] && #[trigger] pjk[k] ==> i == k,
        ensures
            parent_ok(parent_model(pjk.len()) + inherited_model(n_inherited), pjk.len(), n_inherited),
            exists|join_key: MergeKey| join_key_ok(join_key, pjk),
    {
        let np = pjk.len();
        let pm = parent_model(np);
        let im = inherited_model(n_inherited);
        let p = pm + im;
        let keep = keep_unambiguous();
        assert forall|x: int, y: int| 0 <= x < p.len() && 0 <= y < p.len() && x != y
            implies (#[trigger] p[x]).0 != (#[trigger] p[y]).0
        by {
            if x < np && y < np {
                assert(p[x].0 == MergeKey::Parent(x as usize) && p[y].0 == MergeKey::Parent(y as usize));
            } else if x >= np && y >= np {
                assert(p[x].0 == MergeKey::Inherited((x - np) as usize));
                assert(p[y].0 == MergeKey::Inherited((y - np) as usize));
            } else if x < np {
                assert(p[x].0 == MergeKey::Parent(x as usize));
                assert(p[y].0 == MergeKey::Inherited((y - np) as usize));
            } else {
                assert(p[x].0 == MergeKey::Inherited((x - np) as usize));
                assert(p[y].0 == MergeKey::Parent(y as usize));
            }
        };
        assert forall|i: int| 0 <= i < pm.len() implies keep(#[trigger] pm[i]) by {};
        lemma_filter_all_pass(pm, keep);
        assert forall|i: int| 0 <= i < im.len() implies !keep(#[trigger] im[i]) by {};
        lemma_filter_none_pass(im, keep);
        lemma_filter_add(pm, im, keep);
        assert(pm + Seq::<(MergeKey, MergeValue)>::empty() =~= pm);
        assert forall|a: int| 0 <= a < n_inherited implies #[trigger] dict_has(p, MergeKey::Inherited(a as usize)) by {
            assert(p[np + a].0 == MergeKey::Inherited(a as usize));
        };
        assert forall|i: int| 0 <= i < p.len() implies match (#[trigger] p[i]).0 {
            MergeKey::Parent(_) => p[i].1 != MergeValue::Ambiguous,
            MergeKey::Inherited(a) => (a as int) < n_inherited && p[i].1 == MergeValue::Ambiguous,
            MergeKey::Joined(_) => false,
        } by {
            if i >= np {
                assert(p[i] == im[i - np]);
            }
        };
        if exists|i: int| 0 <= i < np && pjk[i] {
            let i = choose|i: int| 0 <= i < np && pjk[i];
            assert(join_key_ok(MergeKey::Parent(i as usize), pjk));
        } else {
            assert(join_key_ok(MergeKey::Joined(0), pjk));
        }
    }

    /// **Absorbing ambiguity:** once `Ambiguous`, merging any further table stays `Ambiguous`.
    pub proof fn lemma_ambiguity_is_absorbing(
        incoming_table: usize,
        present_in_incoming: bool,
        is_join_key: bool,
    )
        ensures
            merge_origin_spec(ColumnOrigin::Ambiguous, incoming_table, is_join_key)
                == ColumnOrigin::Ambiguous,
            merge_optional_spec(
                ColumnOrigin::Ambiguous,
                incoming_table,
                present_in_incoming,
                is_join_key,
            ) == ColumnOrigin::Ambiguous,
    {}

    /// **Distinct-table collision detection:** merging a different table into `Unique(existing)`
    /// for a non-join-key column ALWAYS transitions to `Ambiguous` and never silently overwrites.
    pub proof fn lemma_distinct_table_collision_is_ambiguous(
        existing: usize,
        incoming: usize,
    )
        requires
            incoming != existing,
        ensures
            merge_origin_spec(ColumnOrigin::Unique(existing), incoming, false)
                == ColumnOrigin::Ambiguous,
            merge_origin_spec(ColumnOrigin::Unique(existing), incoming, false)
                != ColumnOrigin::Unique(incoming),
    {}

    /// **Idempotence for same table:** merging the same table preserves `Unique(t)`.
    pub proof fn lemma_same_table_is_idempotent(t: usize, is_join_key: bool)
        ensures
            merge_origin_spec(ColumnOrigin::Unique(t), t, is_join_key)
                == ColumnOrigin::Unique(t),
    {}

    /// **Single-table soundness:** inserting a column from a single table yields `Unique(t)`,
    /// never `Ambiguous`.
    pub proof fn lemma_single_table_is_unique(t: usize, is_join_key: bool)
        ensures
            merge_origin_spec(ColumnOrigin::Absent, t, is_join_key) == ColumnOrigin::Unique(t),
            merge_origin_spec(ColumnOrigin::Absent, t, is_join_key) != ColumnOrigin::Ambiguous,
    {}

    /// **No ambiguity leakage:** looking up an `Ambiguous` column never resolves to any table.
    pub proof fn lemma_ambiguous_never_resolves(t: usize)
        ensures
            lookup_spec(ColumnOrigin::Ambiguous) == ColumnLookup::Ambiguous,
            lookup_spec(ColumnOrigin::Ambiguous) != ColumnLookup::Resolved(t),
    {}
}

/// Upstream `ObjectTransformer._merge_rows`'s merged dict, as core holds it: the
/// columns that are not `_AMBIGUOUS`, in order, and the ambiguous names.
///
/// Core names the columns by position: the parent's map (`parent_in_joined[i]` is
/// the joined row's position of the parent's `i`-th column, if it has one, and
/// `parent_is_join_key[i]` whether that column is the join key), the parent's
/// inherited ambiguous names (`inherited_in_joined[a]` likewise) and the joined
/// row's `joined_len` columns. Each column's fate is decided by the
/// [`ColumnOrigin`] state machine above.
///
/// Verified against `py_merge_rows`, the transcription of upstream's loops over
/// the `pydict` model: for every upstream parent row that the parent stands for
/// (`parent_ok`: its non-`_AMBIGUOUS` items are the parent map's columns in
/// order, its `_AMBIGUOUS` items the inherited names) and every join key that is
/// the parent's column `i` exactly when `parent_is_join_key[i]`, `map` is
/// upstream's merged dict without its `_AMBIGUOUS` items, in order, and
/// `ambiguous` lists exactly its `_AMBIGUOUS` keys, each once. The result again
/// stands for upstream's merged row in that sense, so a deeper merge starting
/// from it is covered too.
///
/// Linear in the number of columns.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    requires
        lookups_ok(parent_in_joined@, inherited_in_joined@, joined_len as nat),
        parent_is_join_key@.len() == parent_in_joined@.len(),
    ensures
        forall|parent: Seq<(MergeKey, MergeValue)>, join_key: MergeKey|
            parent_ok(parent, parent_in_joined@.len(), inherited_in_joined@.len())
                && join_key_ok(join_key, parent_is_join_key@)
            ==> represents(res.map@, res.ambiguous@, #[trigger] py_merge_rows(parent,
                joined_model(parent_in_joined@, inherited_in_joined@, joined_len as nat),
                join_key, MergeValue::Ambiguous)),
        forall|x: int| 0 <= x < res.map@.len() ==> match #[trigger] res.map@[x] {
            (MergeKey::Parent(i), MergeValue::Parent(v)) => i == v && i < parent_in_joined@.len(),
            (MergeKey::Joined(j), MergeValue::Joined(v)) => j == v && j < joined_len,
            _ => false,
        },
        forall|x: int| 0 <= x < res.ambiguous@.len() ==> match #[trigger] res.ambiguous@[x] {
            MergeKey::Parent(i) => i < parent_in_joined@.len(),
            MergeKey::Inherited(a) => a < inherited_in_joined@.len(),
            MergeKey::Joined(_) => false,
        },
))]
pub fn plan_merge(
    parent_in_joined: &[Option<usize>],
    parent_is_join_key: &[bool],
    inherited_in_joined: &[Option<usize>],
    joined_len: usize,
) -> MergePlan {
    let n_parent = parent_in_joined.len();
    let mut map: Vec<(MergeKey, MergeValue)> = Vec::with_capacity(n_parent);
    let mut ambiguous: Vec<MergeKey> = Vec::new();

    // `for k, v in parent_row.items(): merged[k] = _AMBIGUOUS if k in ambiguous else v`
    let mut i: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            i <= n_parent,
            n_parent == parent_in_joined@.len(),
            parent_is_join_key@.len() == n_parent,
            map@ == seq_filter(parent_model(n_parent as nat).take(i as int),
                parent_kept(parent_in_joined@, parent_is_join_key@)),
            ambiguous@.no_duplicates(),
            forall|k: MergeKey| #[trigger] ambiguous@.contains(k) <==> match k {
                MergeKey::Parent(c) => (c as int) < i
                    && plan_ambiguous(parent_in_joined@, parent_is_join_key@, 0, k),
                _ => false,
            },
        decreases n_parent - i,
    ))]
    while i < n_parent {
        let origin = merge_optional_column(
            ColumnOrigin::Unique(PARENT_TABLE),
            JOINED_TABLE,
            parent_in_joined[i].is_some(),
            parent_is_join_key[i],
        );
        #[cfg(verus_keep_ghost)]
        proof! {
                let pm = parent_model(n_parent as nat);
            assert(pm.take(i + 1).drop_last() =~= pm.take(i as int));
            assert(pm[i as int] == (MergeKey::Parent(i), MergeValue::Parent(i)));
        }
        #[cfg(verus_keep_ghost)]
        proof_decl! {
            let ghost amb0 = ambiguous@;
        }
        match lookup_unqualified(origin) {
            ColumnLookup::Resolved(t) => {
                if t == PARENT_TABLE {
                    map.push((MergeKey::Parent(i), MergeValue::Parent(i)));
                }
            }
            ColumnLookup::Ambiguous => {
                #[cfg(verus_keep_ghost)]
                proof! {
                    assert(!ambiguous@.contains(MergeKey::Parent(i)));
                }
                ambiguous.push(MergeKey::Parent(i));
            }
            ColumnLookup::Missing => {}
        }
        #[cfg(verus_keep_ghost)]
        proof! {
            let flagged = plan_ambiguous(parent_in_joined@, parent_is_join_key@, 0, MergeKey::Parent(i));
            assert(ambiguous@ == if flagged { amb0.push(MergeKey::Parent(i)) } else { amb0 });
            assert forall|k: MergeKey| #[trigger] ambiguous@.contains(k) <==> match k {
                MergeKey::Parent(c) => (c as int) < i + 1
                    && plan_ambiguous(parent_in_joined@, parent_is_join_key@, 0, k),
                _ => false,
            } by {
                lemma_push_contains(amb0, MergeKey::Parent(i), k);
            };
        }
        i += 1;
    }

    // The origin of each joined column before the second loop (`k not in merged`).
    let mut existing: Vec<ColumnOrigin> = Vec::with_capacity(joined_len);
    let mut j: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            j <= joined_len,
            existing@.len() == j,
            forall|c: int| 0 <= c < j ==> #[trigger] existing@[c] == ColumnOrigin::Absent,
        decreases joined_len - j,
    ))]
    while j < joined_len {
        existing.push(ColumnOrigin::Absent);
        j += 1;
    }
    let mut i: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            i <= n_parent,
            n_parent == parent_in_joined@.len(),
            lookups_ok(parent_in_joined@, inherited_in_joined@, joined_len as nat),
            existing@.len() == joined_len,
            forall|c: int| 0 <= c < joined_len ==> #[trigger] existing@[c]
                == if exists|x: int| 0 <= x < i && parent_in_joined@[x] == Some(c as usize) {
                    ColumnOrigin::Unique(PARENT_TABLE)
                } else {
                    ColumnOrigin::Absent
                },
        decreases n_parent - i,
    ))]
    while i < n_parent {
        if let Some(c) = parent_in_joined[i] {
            existing[c] = ColumnOrigin::Unique(PARENT_TABLE);
        }
        #[cfg(verus_keep_ghost)]
        proof! {
            assert forall|c: int| 0 <= c < joined_len implies #[trigger] existing@[c]
                == if exists|x: int| 0 <= x < i + 1 && parent_in_joined@[x] == Some(c as usize) {
                    ColumnOrigin::Unique(PARENT_TABLE)
                } else {
                    ColumnOrigin::Absent
                }
            by {
                if parent_in_joined@[i as int] == Some(c as usize) {
                    assert(exists|x: int| 0 <= x < i + 1 && parent_in_joined@[x] == Some(c as usize));
                }
                if exists|x: int| 0 <= x < i + 1 && parent_in_joined@[x] == Some(c as usize) {
                    let x = choose|x: int| 0 <= x < i + 1 && parent_in_joined@[x] == Some(c as usize);
                    if x < i {
                        assert(exists|y: int| 0 <= y < i && parent_in_joined@[y] == Some(c as usize));
                    }
                }
            };
        }
        i += 1;
    }
    let n_inherited = inherited_in_joined.len();
    let mut a: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            a <= n_inherited,
            n_inherited == inherited_in_joined@.len(),
            lookups_ok(parent_in_joined@, inherited_in_joined@, joined_len as nat),
            existing@.len() == joined_len,
            forall|c: int| 0 <= c < joined_len ==> #[trigger] existing@[c]
                == if exists|x: int| 0 <= x < a && inherited_in_joined@[x] == Some(c as usize) {
                    ColumnOrigin::Ambiguous
                } else if exists|x: int| 0 <= x < parent_in_joined@.len() && parent_in_joined@[x] == Some(c as usize) {
                    ColumnOrigin::Unique(PARENT_TABLE)
                } else {
                    ColumnOrigin::Absent
                },
        decreases n_inherited - a,
    ))]
    while a < n_inherited {
        if let Some(c) = inherited_in_joined[a] {
            existing[c] = ColumnOrigin::Ambiguous;
        }
        #[cfg(verus_keep_ghost)]
        proof! {
            assert forall|c: int| 0 <= c < joined_len implies #[trigger] existing@[c]
                == if exists|x: int| 0 <= x < a + 1 && inherited_in_joined@[x] == Some(c as usize) {
                    ColumnOrigin::Ambiguous
                } else if exists|x: int| 0 <= x < parent_in_joined@.len() && parent_in_joined@[x] == Some(c as usize) {
                    ColumnOrigin::Unique(PARENT_TABLE)
                } else {
                    ColumnOrigin::Absent
                }
            by {
                if inherited_in_joined@[a as int] == Some(c as usize) {
                    assert(exists|x: int| 0 <= x < a + 1 && inherited_in_joined@[x] == Some(c as usize));
                }
                if exists|x: int| 0 <= x < a + 1 && inherited_in_joined@[x] == Some(c as usize) {
                    let x = choose|x: int| 0 <= x < a + 1 && inherited_in_joined@[x] == Some(c as usize);
                    if x < a {
                        assert(exists|y: int| 0 <= y < a && inherited_in_joined@[y] == Some(c as usize));
                    }
                }
            };
        }
        a += 1;
    }

    // `for k, v in joined_row.items(): if k not in merged: merged[k] = v`
    #[cfg(verus_keep_ghost)]
    proof_decl! {
        let ghost parent_part = map@;
        let ghost jm = joined_model(parent_in_joined@, inherited_in_joined@, joined_len as nat);
    }
    let mut j: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            j <= joined_len,
            existing@.len() == joined_len,
            jm == joined_model(parent_in_joined@, inherited_in_joined@, joined_len as nat),
            forall|c: int| 0 <= c < joined_len ==> #[trigger] existing@[c]
                == joined_origin(parent_in_joined@, inherited_in_joined@, c),
            map@ == parent_part + seq_filter(jm.take(j as int), joined_new()),
        decreases joined_len - j,
    ))]
    while j < joined_len {
        let origin = merge_column_origin(existing[j], JOINED_TABLE, false);
        #[cfg(verus_keep_ghost)]
        proof! {
            assert(jm.take(j + 1).drop_last() =~= jm.take(j as int));
            assert(joined_new()(jm[j as int]) == (existing@[j as int] == ColumnOrigin::Absent));
        }
        match lookup_unqualified(origin) {
            ColumnLookup::Resolved(t) if t == JOINED_TABLE => {
                #[cfg(verus_keep_ghost)]
                proof! {
                    assert(jm[j as int] == (MergeKey::Joined(j), MergeValue::Joined(j)));
                    assert(parent_part + seq_filter(jm.take(j as int), joined_new()).push(jm[j as int])
                        =~= (parent_part + seq_filter(jm.take(j as int), joined_new())).push(jm[j as int]));
                }
                map.push((MergeKey::Joined(j), MergeValue::Joined(j)));
            }
            _ => {}
        }
        j += 1;
    }

    // Upstream's parent row carries the inherited `_AMBIGUOUS` items, and
    // `merged[k] = ... v` keeps them.
    let mut a: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            a <= n_inherited,
            n_inherited == inherited_in_joined@.len(),
            ambiguous@.no_duplicates(),
            forall|k: MergeKey| #[trigger] ambiguous@.contains(k) <==> match k {
                MergeKey::Parent(_) => plan_ambiguous(parent_in_joined@, parent_is_join_key@, 0, k),
                MergeKey::Inherited(x) => (x as int) < a,
                MergeKey::Joined(_) => false,
            },
        decreases n_inherited - a,
    ))]
    while a < n_inherited {
        let origin = merge_optional_column(
            ColumnOrigin::Ambiguous,
            JOINED_TABLE,
            inherited_in_joined[a].is_some(),
            false,
        );
        #[cfg(verus_keep_ghost)]
        proof_decl! {
            let ghost amb0 = ambiguous@;
        }
        if let ColumnLookup::Ambiguous = lookup_unqualified(origin) {
            #[cfg(verus_keep_ghost)]
            proof! {
                assert(!ambiguous@.contains(MergeKey::Inherited(a)));
            }
            ambiguous.push(MergeKey::Inherited(a));
        }
        #[cfg(verus_keep_ghost)]
        proof! {
            assert(ambiguous@ == amb0.push(MergeKey::Inherited(a)));
            assert forall|k: MergeKey| #[trigger] ambiguous@.contains(k) <==> match k {
                MergeKey::Parent(_) => plan_ambiguous(parent_in_joined@, parent_is_join_key@, 0, k),
                MergeKey::Inherited(x) => (x as int) < a + 1,
                MergeKey::Joined(_) => false,
            } by {
                lemma_push_contains(amb0, MergeKey::Inherited(a), k);
            };
        }
        a += 1;
    }

    #[cfg(verus_keep_ghost)]
    proof! {
        let pij = parent_in_joined@;
        let pjk = parent_is_join_key@;
        let iij = inherited_in_joined@;
        assert(parent_model(n_parent as nat).take(n_parent as int) =~= parent_model(n_parent as nat));
        assert(jm.take(joined_len as int) =~= jm);
        assert forall|k: MergeKey| ambiguous@.contains(k) <==> #[trigger] plan_ambiguous(pij, pjk, iij.len(), k) by {};
        let pm = parent_model(n_parent as nat);
        let kept = parent_kept(pij, pjk);
        let pf = seq_filter(pm, kept);
        let jf = seq_filter(jm, joined_new());
        assert forall|x: int| 0 <= x < map@.len() implies match #[trigger] map@[x] {
            (MergeKey::Parent(i), MergeValue::Parent(v)) => i == v && i < n_parent,
            (MergeKey::Joined(j), MergeValue::Joined(v)) => j == v && j < joined_len,
            _ => false,
        } by {
            if x < pf.len() {
                lemma_filter_from(pm, kept, x);
                assert(map@[x] == pf[x]);
            } else {
                lemma_filter_from(jm, joined_new(), x - pf.len());
                assert(map@[x] == jf[x - pf.len()]);
                let j = choose|j: int| 0 <= j < jm.len() && jm[j] == jf[x - pf.len()];
                assert(joined_new()(jm[j]));
            }
        };
        assert forall|x: int| 0 <= x < ambiguous@.len() implies match #[trigger] ambiguous@[x] {
            MergeKey::Parent(i) => i < n_parent,
            MergeKey::Inherited(a) => a < n_inherited,
            MergeKey::Joined(_) => false,
        } by {
            assert(ambiguous@.contains(ambiguous@[x]));
        };
        assert forall|parent: Seq<(MergeKey, MergeValue)>, join_key: MergeKey|
            parent_ok(parent, pij.len(), iij.len()) && join_key_ok(join_key, pjk)
            implies represents(map@, ambiguous@, #[trigger] py_merge_rows(parent, jm, join_key, MergeValue::Ambiguous))
        by {
            lemma_merge_represents(pij, pjk, iij, joined_len as nat, parent, join_key, map@, ambiguous@);
        };
    }
    MergePlan { map, ambiguous }
}

/// Transition an unqualified column's [`ColumnOrigin`] when `incoming_table` also contains it.
///
/// Matches upstream `_merge_rows`:
/// - `Absent` -> `Unique(incoming_table)`
/// - `Unique(t)` -> `Unique(t)` if `t == incoming_table` or `is_join_key`, else `Ambiguous`
/// - `Ambiguous` -> `Ambiguous`
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == merge_origin_spec(existing, incoming_table, is_join_key),
        // Absorbing ambiguity
        existing == ColumnOrigin::Ambiguous ==> res == ColumnOrigin::Ambiguous,
        // Single-table soundness
        existing == ColumnOrigin::Absent ==> res == ColumnOrigin::Unique(incoming_table),
        // Idempotence for same table
        existing == ColumnOrigin::Unique(incoming_table) ==> res == ColumnOrigin::Unique(incoming_table),
        // Distinct-table collision detection
        match existing {
            ColumnOrigin::Unique(t) =>
                (t != incoming_table && !is_join_key) ==> res == ColumnOrigin::Ambiguous,
            _ => true,
        },
))]
fn merge_column_origin(
    existing: ColumnOrigin,
    incoming_table: usize,
    is_join_key: bool,
) -> ColumnOrigin {
    match existing {
        ColumnOrigin::Absent => ColumnOrigin::Unique(incoming_table),
        ColumnOrigin::Unique(t) => {
            if t == incoming_table || is_join_key {
                ColumnOrigin::Unique(t)
            } else {
                ColumnOrigin::Ambiguous
            }
        }
        ColumnOrigin::Ambiguous => ColumnOrigin::Ambiguous,
    }
}

/// Transition an unqualified column's [`ColumnOrigin`] for an incoming table that may or may not
/// contain the column.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == merge_optional_spec(existing, incoming_table, present_in_incoming, is_join_key),
        existing == ColumnOrigin::Ambiguous ==> res == ColumnOrigin::Ambiguous,
        !present_in_incoming ==> res == existing,
))]
fn merge_optional_column(
    existing: ColumnOrigin,
    incoming_table: usize,
    present_in_incoming: bool,
    is_join_key: bool,
) -> ColumnOrigin {
    if present_in_incoming {
        merge_column_origin(existing, incoming_table, is_join_key)
    } else {
        existing
    }
}

/// Resolve an unqualified column origin into a [`ColumnLookup`] outcome.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == lookup_spec(origin),
        origin == ColumnOrigin::Ambiguous ==> res == ColumnLookup::Ambiguous,
        origin == ColumnOrigin::Absent ==> res == ColumnLookup::Missing,
))]
fn lookup_unqualified(origin: ColumnOrigin) -> ColumnLookup {
    match origin {
        ColumnOrigin::Absent => ColumnLookup::Missing,
        ColumnOrigin::Unique(t) => ColumnLookup::Resolved(t),
        ColumnOrigin::Ambiguous => ColumnLookup::Ambiguous,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_merge_keeps_the_join_key_and_marks_shared_columns() {
        // parent {id, k, a}, joined {k, a, b}, join key `k`.
        let plan = plan_merge(&[None, Some(0), Some(1)], &[false, true, false], &[], 3);
        assert_eq!(
            plan.map,
            vec![
                (MergeKey::Parent(0), MergeValue::Parent(0)),
                (MergeKey::Parent(1), MergeValue::Parent(1)),
                (MergeKey::Joined(2), MergeValue::Joined(2)),
            ]
        );
        assert_eq!(plan.ambiguous, vec![MergeKey::Parent(2)]);
    }

    #[test]
    fn plan_merge_keeps_inherited_ambiguity_and_skips_its_joined_column() {
        // parent map {id}, inherited ambiguous {x}; joined {x, y}.
        let plan = plan_merge(&[None], &[false], &[Some(0)], 2);
        assert_eq!(
            plan.map,
            vec![
                (MergeKey::Parent(0), MergeValue::Parent(0)),
                (MergeKey::Joined(1), MergeValue::Joined(1)),
            ]
        );
        assert_eq!(plan.ambiguous, vec![MergeKey::Inherited(0)]);
    }

    #[test]
    fn single_table_is_unique() {
        assert_eq!(
            merge_column_origin(ColumnOrigin::Absent, 0, false),
            ColumnOrigin::Unique(0)
        );
        assert_eq!(
            merge_column_origin(ColumnOrigin::Absent, 3, true),
            ColumnOrigin::Unique(3)
        );
    }

    #[test]
    fn same_table_is_idempotent() {
        assert_eq!(
            merge_column_origin(ColumnOrigin::Unique(2), 2, false),
            ColumnOrigin::Unique(2)
        );
        assert_eq!(
            merge_column_origin(ColumnOrigin::Unique(2), 2, true),
            ColumnOrigin::Unique(2)
        );
    }

    #[test]
    fn distinct_table_collision_is_ambiguous() {
        assert_eq!(
            merge_column_origin(ColumnOrigin::Unique(PARENT_TABLE), JOINED_TABLE, false),
            ColumnOrigin::Ambiguous
        );
    }

    #[test]
    fn join_key_keeps_parent_table() {
        assert_eq!(
            merge_column_origin(ColumnOrigin::Unique(PARENT_TABLE), JOINED_TABLE, true),
            ColumnOrigin::Unique(PARENT_TABLE)
        );
    }

    #[test]
    fn ambiguity_is_absorbing() {
        assert_eq!(
            merge_column_origin(ColumnOrigin::Ambiguous, 0, false),
            ColumnOrigin::Ambiguous
        );
        assert_eq!(
            merge_column_origin(ColumnOrigin::Ambiguous, 1, true),
            ColumnOrigin::Ambiguous
        );
        assert_eq!(
            merge_optional_column(ColumnOrigin::Ambiguous, 1, false, true),
            ColumnOrigin::Ambiguous
        );
    }

    #[test]
    fn lookup_unqualified_outcomes() {
        assert_eq!(
            lookup_unqualified(ColumnOrigin::Absent),
            ColumnLookup::Missing
        );
        assert_eq!(
            lookup_unqualified(ColumnOrigin::Unique(1)),
            ColumnLookup::Resolved(1)
        );
        assert_eq!(
            lookup_unqualified(ColumnOrigin::Ambiguous),
            ColumnLookup::Ambiguous
        );
    }
}
