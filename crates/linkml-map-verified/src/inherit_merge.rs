//! Verified merge rules of upstream `Transformer._with_inherited_fields`, for
//! `linkml-map-core::normalize::inheritance`.
//!
//! Upstream folds every field of each `is_a` / `mixins` ancestor (in the order
//! the verified `inheritance::resolve_ancestors_by_name` proves) into a copy of
//! the class derivation:
//!
//! ```python
//! for ancestor in ancmap.values():
//!     for k, v in ancestor.__dict__.items():
//!         if v is not None and v != []:
//!             curr_v = getattr(cd, k, None)
//!             if isinstance(curr_v, list):
//!                 curr_v.extend(v)
//!             elif isinstance(curr_v, dict):
//!                 curr_v.update({**v, **curr_v})
//!             elif curr_v is None:
//!                 setattr(cd, k, v)
//! ```
//!
//! No step reads another field, so each field is its own fold over the
//! ancestors. [`inherit_field`] runs that fold for one field on a view of its
//! values: each value's top-level shape ([`FieldShape`]), with a dict's keys
//! interned by the caller (equal keys, equal ids). It returns where every part
//! of the merged value comes from ([`Merged`]), and the caller clones those
//! parts. It is verified against `py_inherit`, a transcription of the loop
//! above over the `pydict` model of Python's `dict`: the same value, or the
//! same `TypeError` at the same ancestor.

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg(verus_keep_ghost)]
use crate::pydict::*;

/// A field's value as the merge reads it: its top-level shape only.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FieldShape {
    /// `None`.
    Unset,
    /// A `list` of this many items.
    List(usize),
    /// A `dict` with these keys, interned, in iteration order.
    Dict(Vec<usize>),
    /// A `str` of this many characters (code points).
    Str(usize),
    /// Any other value (`int`, `float`, `bool`, a model object): neither
    /// iterable nor a mapping.
    Other,
}

/// Where a part of the merged value comes from: position `pos` of the value of
/// `owner`, which is `0` for the class derivation itself and `i + 1` for its
/// `i`-th ancestor.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    pub owner: usize,
    pub pos: usize,
}

/// An item of a merged list: an item of a list, a key of a dict (by its id) or
/// a character of a string, as `list.extend` iterates each.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Piece {
    Item(Origin),
    Key(usize),
    Char(Origin),
}

/// The merged value of a field.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Merged {
    /// `None`.
    Unset,
    /// The value of this owner, unchanged.
    Whole(usize),
    /// A list of these items.
    List(Vec<Piece>),
    /// A dict of these keys (ids), each with the value at its origin.
    Dict(Vec<(usize, Origin)>),
}

/// The `TypeError` upstream raises, and at which ancestor (its index).
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MergeError {
    /// `curr_v.extend(v)` on a `v` that is not iterable: `'<type>' object is not iterable`.
    NotIterable(usize),
    /// `{**v, **curr_v}` on a `v` that is not a mapping: `'<type>' object is not a mapping`.
    NotAMapping(usize),
}

/// What the merge holds so far, besides the items in the vectors.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Held {
    Unset,
    Whole(usize),
    List,
    Dict,
}

crate::verus_only! {
    // ---- The upstream loop, transcribed for one field -----------------------

    /// A Python value as the merge sees it. Lists and dicts hold their items
    /// (named by origin); a string and any other value are named by owner.
    pub enum PyVal {
        None,
        List(Seq<Piece>),
        Dict(Seq<(usize, Origin)>),
        Str(usize, nat),
        Other(usize),
    }

    /// The `TypeError`s of the loop.
    pub enum PyError {
        NotIterable,
        NotAMapping,
    }

    pub open spec fn origin(owner: usize, pos: int) -> Origin {
        Origin { owner, pos: pos as usize }
    }

    /// The items of the dict value of `owner` with keys `keys`.
    pub open spec fn dict_items(keys: Seq<usize>, owner: usize) -> Seq<(usize, Origin)> {
        Seq::new(keys.len(), |p: int| (keys[p], origin(owner, p)))
    }

    /// The value of `owner` whose shape is `s`.
    pub open spec fn py_value(s: FieldShape, owner: usize) -> PyVal {
        match s {
            FieldShape::Unset => PyVal::None,
            FieldShape::List(n) => PyVal::List(Seq::new(n as nat, |p: int| Piece::Item(origin(owner, p)))),
            FieldShape::Dict(keys) => PyVal::Dict(dict_items(keys@, owner)),
            FieldShape::Str(n) => PyVal::Str(owner, n as nat),
            FieldShape::Other => PyVal::Other(owner),
        }
    }

    /// `v is not None and v != []`.
    pub open spec fn py_is_set(v: PyVal) -> bool {
        match v {
            PyVal::None => false,
            PyVal::List(xs) => xs.len() != 0,
            _ => true,
        }
    }

    /// What `list.extend(v)` appends, or `None` where iterating `v` raises.
    pub open spec fn py_iter(v: PyVal) -> Option<Seq<Piece>> {
        match v {
            PyVal::List(xs) => Some(xs),
            PyVal::Dict(d) => Some(d.map_values(|e: (usize, Origin)| Piece::Key(e.0))),
            PyVal::Str(owner, n) => Some(Seq::new(n, |p: int| Piece::Char(origin(owner, p)))),
            _ => None,
        }
    }

    /// `d.update(items)`: `d[k] = v` for each item in turn.
    pub open spec fn py_update<K, V>(d: Seq<(K, V)>, items: Seq<(K, V)>) -> Seq<(K, V)>
        decreases items.len(),
    {
        if items.len() == 0 {
            d
        } else {
            dict_set(py_update(d, items.drop_last()), items.last().0, items.last().1)
        }
    }

    /// `{**v, **curr}`: a new dict built from `v`'s items, then `curr`'s.
    pub open spec fn py_unpack_both<K, V>(v: Seq<(K, V)>, curr: Seq<(K, V)>) -> Seq<(K, V)> {
        py_update(py_update(Seq::empty(), v), curr)
    }

    /// One field of one ancestor: the body of the loop.
    pub open spec fn py_step(curr: PyVal, v: PyVal) -> Result<PyVal, PyError> {
        if !py_is_set(v) {
            Ok(curr)
        } else {
            match curr {
                PyVal::List(xs) => match py_iter(v) {
                    Some(ys) => Ok(PyVal::List(xs + ys)),
                    None => Err(PyError::NotIterable),
                },
                PyVal::Dict(d) => match v {
                    PyVal::Dict(m) => Ok(PyVal::Dict(py_update(d, py_unpack_both(m, d)))),
                    _ => Err(PyError::NotAMapping),
                },
                PyVal::None => Ok(v),
                _ => Ok(curr),
            }
        }
    }

    /// The field after the loop has run over the ancestors' values `vs`, or the
    /// `TypeError` it raised and at which ancestor.
    pub open spec fn py_inherit(curr: PyVal, vs: Seq<PyVal>) -> Result<PyVal, (int, PyError)>
        decreases vs.len(),
    {
        if vs.len() == 0 {
            Ok(curr)
        } else {
            match py_inherit(curr, vs.drop_last()) {
                Ok(c) => match py_step(c, vs.last()) {
                    Ok(r) => Ok(r),
                    Err(e) => Err(((vs.len() - 1) as int, e)),
                },
                Err(e) => Err(e),
            }
        }
    }

    // ---- The kernel's view ----------------------------------------------------

    /// The ancestors' values: ancestor `i` is owner `i + 1`.
    pub open spec fn ancestors_py(ancs: Seq<FieldShape>) -> Seq<PyVal> {
        Seq::new(ancs.len(), |i: int| py_value(ancs[i], (i + 1) as usize))
    }

    /// The shape of `owner`'s value.
    pub open spec fn owner_shape(curr: FieldShape, ancs: Seq<FieldShape>, owner: usize) -> FieldShape {
        if owner == 0 {
            curr
        } else {
            ancs[owner - 1]
        }
    }

    /// The Python value `m` describes.
    pub open spec fn merged_py(m: Merged, curr: FieldShape, ancs: Seq<FieldShape>) -> PyVal {
        match m {
            Merged::Unset => PyVal::None,
            Merged::Whole(o) => py_value(owner_shape(curr, ancs, o), o),
            Merged::List(ps) => PyVal::List(ps@),
            Merged::Dict(es) => PyVal::Dict(es@),
        }
    }

    /// A dict's keys are distinct ids below `nkeys`.
    pub open spec fn shape_wf(s: FieldShape, nkeys: nat) -> bool {
        match s {
            FieldShape::Dict(keys) => keys_wf(keys@, nkeys),
            _ => true,
        }
    }

    /// Distinct ids below `nkeys`.
    pub open spec fn keys_wf(keys: Seq<usize>, nkeys: nat) -> bool {
        &&& keys.len() <= usize::MAX
        &&& forall|p: int| 0 <= p < keys.len() ==> (#[trigger] keys[p] as int) < nkeys
        &&& forall|p: int, q: int| 0 <= p < keys.len() && 0 <= q < keys.len() && p != q
            ==> #[trigger] keys[p] != #[trigger] keys[q]
    }

    /// `o` names an owner.
    pub open spec fn owner_ok(ancs: Seq<FieldShape>, o: usize) -> bool {
        (o as int) <= ancs.len()
    }

    /// A list item names an item of a list, a key, or a character of a string.
    pub open spec fn piece_ok(pc: Piece, curr: FieldShape, ancs: Seq<FieldShape>) -> bool {
        match pc {
            Piece::Item(o) => owner_ok(ancs, o.owner) && match owner_shape(curr, ancs, o.owner) {
                FieldShape::List(n) => o.pos < n,
                _ => false,
            },
            Piece::Key(_) => true,
            Piece::Char(o) => owner_ok(ancs, o.owner) && match owner_shape(curr, ancs, o.owner) {
                FieldShape::Str(n) => o.pos < n,
                _ => false,
            },
        }
    }

    /// A dict item's origin is that same key in a dict.
    pub open spec fn entry_ok(e: (usize, Origin), curr: FieldShape, ancs: Seq<FieldShape>) -> bool {
        owner_ok(ancs, e.1.owner) && match owner_shape(curr, ancs, e.1.owner) {
            FieldShape::Dict(keys) => (e.1.pos as int) < keys@.len() && keys@[e.1.pos as int] == e.0,
            _ => false,
        }
    }

    /// Every part of `m` can be found where it says it comes from.
    pub open spec fn merged_ok(m: Merged, curr: FieldShape, ancs: Seq<FieldShape>) -> bool {
        match m {
            Merged::Unset => true,
            Merged::Whole(o) => owner_ok(ancs, o),
            Merged::List(ps) => forall|j: int| 0 <= j < ps@.len() ==> piece_ok(#[trigger] ps@[j], curr, ancs),
            Merged::Dict(es) => forall|j: int| 0 <= j < es@.len() ==> entry_ok(#[trigger] es@[j], curr, ancs),
        }
    }

    /// What the loop holds: `held` and the vectors of items.
    spec fn held_py(h: Held, pieces: Seq<Piece>, entries: Seq<(usize, Origin)>, curr: FieldShape, ancs: Seq<FieldShape>) -> PyVal {
        match h {
            Held::Unset => PyVal::None,
            Held::Whole(o) => py_value(owner_shape(curr, ancs, o), o),
            Held::List => PyVal::List(pieces),
            Held::Dict => PyVal::Dict(entries),
        }
    }

    /// `has[k]` is whether `entries` has key `k`, for every id below `nkeys`.
    pub open spec fn index_ok(entries: Seq<(usize, Origin)>, has: Seq<bool>, nkeys: nat) -> bool {
        &&& has.len() == nkeys
        &&& forall|a: int| 0 <= a < entries.len() ==> (#[trigger] entries[a].0 as int) < nkeys
        &&& forall|k: int| 0 <= k < nkeys ==> #[trigger] has[k] == dict_has(entries, k as usize)
    }

    /// The loop's invariant, besides the fold itself.
    spec fn held_ok(
        h: Held,
        pieces: Seq<Piece>,
        entries: Seq<(usize, Origin)>,
        has: Seq<bool>,
        nkeys: nat,
        curr: FieldShape,
        ancs: Seq<FieldShape>,
    ) -> bool {
        &&& index_ok(entries, has, nkeys)
        &&& keys_unique(entries)
        &&& forall|j: int| 0 <= j < pieces.len() ==> piece_ok(#[trigger] pieces[j], curr, ancs)
        &&& forall|j: int| 0 <= j < entries.len() ==> entry_ok(#[trigger] entries[j], curr, ancs)
        &&& match h {
            // Only a string or another scalar is held whole: the loop never changes it.
            Held::Whole(o) => owner_ok(ancs, o) && match owner_shape(curr, ancs, o) {
                FieldShape::Str(_) | FieldShape::Other => true,
                _ => false,
            },
            Held::Dict => true,
            _ => entries.len() == 0,
        }
        &&& (h != Held::List ==> pieces.len() == 0)
    }

    // ---- Lemmas: `curr.update({**v, **curr})` --------------------------------

    /// `a` with each item whose key `b` has taking `b`'s value for it.
    pub open spec fn py_replaced<K, V>(a: Seq<(K, V)>, b: Seq<(K, V)>) -> Seq<(K, V)> {
        a.map_values(|e: (K, V)| if dict_has(b, e.0) { (e.0, dict_get(b, e.0)) } else { e })
    }

    /// The items whose key `a` lacks.
    pub open spec fn new_in<K, V>(a: Seq<(K, V)>) -> spec_fn((K, V)) -> bool {
        |e: (K, V)| !dict_has(a, e.0)
    }

    /// `k in a + b` is `k in a or k in b`.
    proof fn lemma_has_concat<K, V>(a: Seq<(K, V)>, b: Seq<(K, V)>, k: K)
        ensures
            dict_has(a + b, k) == (dict_has(a, k) || dict_has(b, k)),
    {
        let c = a + b;
        if dict_has(c, k) {
            let i = choose|i: int| 0 <= i < c.len() && (#[trigger] c[i]).0 == k;
            if i < a.len() {
                assert(a[i].0 == k);
            } else {
                assert(b[i - a.len()].0 == k);
            }
        }
        if dict_has(a, k) {
            let i = choose|i: int| 0 <= i < a.len() && (#[trigger] a[i]).0 == k;
            assert(c[i].0 == k);
        }
        if dict_has(b, k) {
            let i = choose|i: int| 0 <= i < b.len() && (#[trigger] b[i]).0 == k;
            assert(c[a.len() + i].0 == k);
        }
    }

    /// `d[k]` agrees on a dict and on the dict with one more item of another key.
    proof fn lemma_get_push<K, V>(b: Seq<(K, V)>, x: K)
        requires
            b.len() > 0,
            keys_unique(b),
            dict_has(b.drop_last(), x),
        ensures
            dict_has(b, x),
            dict_get(b, x) == dict_get(b.drop_last(), x),
            x != b.last().0,
    {
        let b1 = b.drop_last();
        let j = choose|j: int| 0 <= j < b1.len() && (#[trigger] b1[j]).0 == x;
        assert(b[j] == b1[j]);
        assert(b[j].0 == x);
        assert(keys_unique(b1));
        lemma_dict_get(b, j);
        lemma_dict_get(b1, j);
        assert(b[b.len() - 1] == b.last());
    }

    /// `a.update(b)` replaces the values of the keys `a` has and appends, in
    /// `b`'s order, the items whose keys it lacks.
    pub proof fn lemma_update_shape<K, V>(a: Seq<(K, V)>, b: Seq<(K, V)>)
        requires
            keys_unique(a),
            keys_unique(b),
        ensures
            py_update(a, b) == py_replaced(a, b) + seq_filter(b, new_in(a)),
            keys_unique(py_update(a, b)),
        decreases b.len(),
    {
        if b.len() == 0 {
            assert(py_replaced(a, b) =~= a);
            assert(a + seq_filter(b, new_in(a)) =~= a);
        } else {
            let b1 = b.drop_last();
            let k = b.last().0;
            let v = b.last().1;
            assert(keys_unique(b1));
            lemma_update_shape(a, b1);
            let u1 = py_update(a, b1);
            let r1 = py_replaced(a, b1);
            let f1 = seq_filter(b1, new_in(a));
            lemma_dict_set_unique(u1, k, v);
            assert(b[b.len() - 1] == b.last());
            // `k` is not a key of `b1`.
            assert(!dict_has(b1, k)) by {
                if dict_has(b1, k) {
                    let j = choose|j: int| 0 <= j < b1.len() && (#[trigger] b1[j]).0 == k;
                    assert(b[j] == b1[j]);
                }
            };
            lemma_dict_get(b, b.len() - 1);
            // Every other key of `a` reads the same in `b` and `b1`.
            assert forall|q: int| 0 <= q < a.len() && a[q].0 != k implies
                #[trigger] py_replaced(a, b)[q] == r1[q]
            by {
                let x = a[q].0;
                if dict_has(b1, x) {
                    lemma_get_push(b, x);
                } else {
                    if dict_has(b, x) {
                        let j = choose|j: int| 0 <= j < b.len() && (#[trigger] b[j]).0 == x;
                        if j < b1.len() {
                            assert(b1[j] == b[j]);
                        }
                    }
                }
            };
            if dict_has(a, k) {
                let p = choose|p: int| 0 <= p < a.len() && (#[trigger] a[p]).0 == k;
                assert(u1[p] == r1[p]);
                assert(r1[p].0 == k);
                lemma_dict_set_existing(u1, k, v, p);
                assert(seq_filter(b, new_in(a)) == f1);
                assert forall|q: int| 0 <= q < a.len() && q != p implies #[trigger] a[q].0 != k by {
                    assert(a[q].0 != a[p].0);
                };
                assert(py_update(a, b) =~= py_replaced(a, b) + f1);
            } else {
                // `k` is in neither part of `u1`.
                assert(!dict_has(u1, k)) by {
                    lemma_has_concat(r1, f1, k);
                    if dict_has(r1, k) {
                        let q = choose|q: int| 0 <= q < r1.len() && (#[trigger] r1[q]).0 == k;
                        assert(a[q].0 == k);
                    }
                    lemma_filter_has(b1, new_in(a), k);
                };
                lemma_dict_set_new(u1, k, v);
                assert(py_replaced(a, b) =~= r1);
                assert(seq_filter(b, new_in(a)) == f1.push(b.last()));
                assert(py_update(a, b) =~= py_replaced(a, b) + seq_filter(b, new_in(a)));
            }
        }
    }

    /// `curr.update({**v, **curr})` keeps `curr` as it is and appends, in
    /// `v`'s order, the items of `v` whose keys `curr` lacks: the descendant
    /// wins, and of the new keys the earlier ancestor wins.
    pub proof fn lemma_merge_update<K, V>(d: Seq<(K, V)>, m: Seq<(K, V)>)
        requires
            keys_unique(d),
            keys_unique(m),
        ensures
            py_update(d, py_unpack_both(m, d)) == d + seq_filter(m, new_in(d)),
    {
        let e = Seq::<(K, V)>::empty();
        // `{**v}` is `v`.
        lemma_update_shape(e, m);
        assert(py_replaced(e, m) =~= e);
        lemma_filter_all_pass(m, new_in(e));
        assert(py_update(e, m) =~= m);
        // `{**v, **curr}`.
        lemma_update_shape(m, d);
        let rm = py_replaced(m, d);
        let fd = seq_filter(d, new_in(m));
        let x = py_update(m, d);
        assert(x == rm + fd);
        // `curr.update(...)`.
        lemma_update_shape(d, x);
        // Every key of `curr` keeps its value.
        assert forall|q: int| 0 <= q < d.len() implies #[trigger] py_replaced(d, x)[q] == d[q] by {
            let k = d[q].0;
            lemma_dict_get(d, q);
            if dict_has(x, k) {
                if dict_has(m, k) {
                    let j = choose|j: int| 0 <= j < m.len() && (#[trigger] m[j]).0 == k;
                    assert(x[j] == rm[j]);
                    lemma_dict_get(x, j);
                } else {
                    lemma_filter_keeps(d, new_in(m), q);
                    let t = choose|t: int| 0 <= t < fd.len() && fd[t] == d[q];
                    assert(x[rm.len() + t] == d[q]);
                    lemma_dict_get(x, rm.len() + t);
                }
            }
        };
        assert(py_replaced(d, x) =~= d);
        // The new items: `curr`'s own are all dropped again.
        let q = new_in(d);
        lemma_filter_add(rm, fd, q);
        assert forall|i: int| 0 <= i < fd.len() implies !q(#[trigger] fd[i]) by {
            lemma_filter_from(d, new_in(m), i);
            let j = choose|j: int| 0 <= j < d.len() && d[j] == fd[i];
            assert(d[j].0 == fd[i].0);
        };
        lemma_filter_none_pass(fd, q);
        // The items of `v` only: the values `curr` replaced are exactly on its keys.
        let f = |a: (K, V)| if dict_has(d, a.0) { (a.0, dict_get(d, a.0)) } else { a };
        assert(rm == m.map_values(f));
        lemma_map_filter(m, f, q);
        let qf = |a: (K, V)| q(f(a));
        assert(qf =~= q);
        let fm = seq_filter(m, q);
        assert forall|i: int| 0 <= i < fm.len() implies f(#[trigger] fm[i]) == fm[i] by {
            lemma_filter_from(m, q, i);
        };
        assert(fm.map_values(f) =~= fm);
        assert(seq_filter(rm, q) == fm);
        assert(seq_filter(x, q) =~= fm);
    }

    /// The items of a dict value, all of them new to an empty dict.
    proof fn lemma_dict_value_unique(keys: Seq<usize>, owner: usize)
        requires
            forall|p: int, q: int| 0 <= p < keys.len() && 0 <= q < keys.len() && p != q
                ==> #[trigger] keys[p] != #[trigger] keys[q],
        ensures
            keys_unique(dict_items(keys, owner)),
    {
        let s = dict_items(keys, owner);
        assert forall|i: int, j: int| 0 <= i < s.len() && 0 <= j < s.len() && i != j
            implies (#[trigger] s[i]).0 != (#[trigger] s[j]).0
        by {
            assert(keys[i] != keys[j]);
        };
    }

    /// The fold over `take(i + 1)` is one more step of the fold over `take(i)`.
    proof fn lemma_inherit_step(curr: PyVal, vs: Seq<PyVal>, i: int)
        requires
            0 <= i < vs.len(),
        ensures
            py_inherit(curr, vs.take(i + 1)) == match py_inherit(curr, vs.take(i)) {
                Ok(c) => match py_step(c, vs[i]) {
                    Ok(r) => Ok(r),
                    Err(e) => Err((i, e)),
                },
                Err(e) => Err(e),
            },
    {
        assert(vs.take(i + 1).drop_last() =~= vs.take(i));
        assert(vs.take(i + 1).last() == vs[i]);
    }
}

crate::verus_only! {
    /// What [`adopt`] leaves: the value of `owner` with shape `s`, held.
    spec fn adopted(s: FieldShape, owner: usize, h: Held, ps: Seq<Piece>, es: Seq<(usize, Origin)>) -> bool {
        match s {
            FieldShape::Unset => h == Held::Unset && ps.len() == 0 && es.len() == 0,
            FieldShape::List(n) => h == Held::List && es.len() == 0
                && ps == Seq::new(n as nat, |p: int| Piece::Item(origin(owner, p))),
            FieldShape::Dict(keys) => h == Held::Dict && ps.len() == 0
                && es == dict_items(keys@, owner),
            _ => h == Held::Whole(owner) && ps.len() == 0 && es.len() == 0,
        }
    }

    /// Whatever `list.extend` takes from the value of an owner is found there.
    proof fn lemma_new_pieces_ok(curr: FieldShape, ancs: Seq<FieldShape>, owner: usize)
        requires
            owner_ok(ancs, owner),
            py_iter(py_value(owner_shape(curr, ancs, owner), owner)) is Some,
        ensures
            forall|j: int| 0 <= j < py_iter(py_value(owner_shape(curr, ancs, owner), owner))->Some_0.len()
                ==> piece_ok(#[trigger] py_iter(py_value(owner_shape(curr, ancs, owner), owner))->Some_0[j], curr, ancs),
    {
    }

    /// The items of the dict value of an owner are found there.
    proof fn lemma_new_entries_ok(curr: FieldShape, ancs: Seq<FieldShape>, owner: usize, keys: Seq<usize>, q: spec_fn((usize, Origin)) -> bool)
        requires
            owner_ok(ancs, owner),
            owner_shape(curr, ancs, owner) matches FieldShape::Dict(ks) && ks@ == keys,
            keys.len() <= usize::MAX,
        ensures
            forall|j: int| 0 <= j < seq_filter(dict_items(keys, owner), q).len()
                ==> entry_ok(#[trigger] seq_filter(dict_items(keys, owner), q)[j], curr, ancs),
    {
        let m = dict_items(keys, owner);
        if let FieldShape::Dict(ks) = owner_shape(curr, ancs, owner) {
            assert forall|j: int| 0 <= j < seq_filter(m, q).len() implies entry_ok(#[trigger] seq_filter(m, q)[j], curr, ancs) by {
                lemma_filter_from(m, q, j);
                let t = choose|t: int| 0 <= t < m.len() && m[t] == seq_filter(m, q)[j];
                assert(m[t] == (keys[t], origin(owner, t)));
                assert(m[t].1.pos as int == t);
                assert(ks@[t] == keys[t]);
            };
        }
    }

    /// Once the loop has raised, it stays raised.
    proof fn lemma_inherit_err_sticks(c: PyVal, vs: Seq<PyVal>, j: int)
        requires
            0 <= j <= vs.len(),
            py_inherit(c, vs.take(j)) is Err,
        ensures
            py_inherit(c, vs) == py_inherit(c, vs.take(j)),
        decreases vs.len() - j,
    {
        if j == vs.len() {
            assert(vs.take(j) =~= vs);
        } else {
            lemma_inherit_step(c, vs, j);
            lemma_inherit_err_sticks(c, vs, j + 1);
        }
    }

    /// What [`adopt`] leaves is the value it took, and keeps the invariant.
    proof fn lemma_adopted(
        curr: FieldShape,
        ancs: Seq<FieldShape>,
        owner: usize,
        h: Held,
        ps: Seq<Piece>,
        es: Seq<(usize, Origin)>,
        has: Seq<bool>,
        nkeys: nat,
    )
        requires
            owner_ok(ancs, owner),
            adopted(owner_shape(curr, ancs, owner), owner, h, ps, es),
            shape_wf(owner_shape(curr, ancs, owner), nkeys),
            index_ok(es, has, nkeys),
            keys_unique(es),
        ensures
            held_ok(h, ps, es, has, nkeys, curr, ancs),
            held_py(h, ps, es, curr, ancs) == py_value(owner_shape(curr, ancs, owner), owner),
    {
        let s = owner_shape(curr, ancs, owner);
        match s {
            FieldShape::Dict(keys) => {
                lemma_new_entries_ok(curr, ancs, owner, keys@, |e: (usize, Origin)| true);
                let m = dict_items(keys@, owner);
                lemma_filter_all_pass(m, |e: (usize, Origin)| true);
            },
            FieldShape::List(n) => {
                assert forall|j: int| 0 <= j < ps.len() implies piece_ok(#[trigger] ps[j], curr, ancs) by {
                    assert(ps[j] == Piece::Item(origin(owner, j)));
                };
            },
            _ => {},
        }
    }
}

/// Appends what `list.extend(v)` appends, for the value `v` of `owner` whose
/// shape is `s`; `false`, changing nothing, where iterating `v` raises.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == py_iter(py_value(*s, owner)) is Some,
        res ==> final(pieces)@ == old(pieces)@ + py_iter(py_value(*s, owner))->Some_0,
        !res ==> final(pieces)@ == old(pieces)@,
))]
fn extend_pieces(pieces: &mut Vec<Piece>, s: &FieldShape, owner: usize) -> bool {
    #[cfg(verus_keep_ghost)]
    proof_decl! {
        let ghost p0 = pieces@;
    }
    match s {
        FieldShape::List(n) => {
            let n = *n;
            let mut p: usize = 0;
            #[cfg_attr(verus_keep_ghost, verus_spec(
                invariant
                    p <= n,
                    *s == FieldShape::List(n),
                    pieces@ == p0 + Seq::new(p as nat, |t: int| Piece::Item(origin(owner, t))),
                decreases n - p,
            ))]
            while p < n {
                pieces.push(Piece::Item(Origin { owner, pos: p }));
                #[cfg(verus_keep_ghost)]
                proof! {
                    assert(pieces@ =~= p0 + Seq::new((p + 1) as nat, |t: int| Piece::Item(origin(owner, t))));
                }
                p += 1;
            }
            true
        }
        FieldShape::Dict(keys) => {
            let n = keys.len();
            let mut p: usize = 0;
            #[cfg_attr(verus_keep_ghost, verus_spec(
                invariant
                    p <= n,
                    n == keys@.len(),
                    pieces@ == p0 + Seq::new(p as nat, |t: int| Piece::Key(keys@[t])),
                decreases n - p,
            ))]
            while p < n {
                pieces.push(Piece::Key(keys[p]));
                #[cfg(verus_keep_ghost)]
                proof! {
                    assert(pieces@ =~= p0 + Seq::new((p + 1) as nat, |t: int| Piece::Key(keys@[t])));
                }
                p += 1;
            }
            #[cfg(verus_keep_ghost)]
            proof! {
                let d = dict_items(keys@, owner);
                assert(d.map_values(|e: (usize, Origin)| Piece::Key(e.0))
                    =~= Seq::new(n as nat, |t: int| Piece::Key(keys@[t])));
            }
            true
        }
        FieldShape::Str(n) => {
            let n = *n;
            let mut p: usize = 0;
            #[cfg_attr(verus_keep_ghost, verus_spec(
                invariant
                    p <= n,
                    *s == FieldShape::Str(n),
                    pieces@ == p0 + Seq::new(p as nat, |t: int| Piece::Char(origin(owner, t))),
                decreases n - p,
            ))]
            while p < n {
                pieces.push(Piece::Char(Origin { owner, pos: p }));
                #[cfg(verus_keep_ghost)]
                proof! {
                    assert(pieces@ =~= p0 + Seq::new((p + 1) as nat, |t: int| Piece::Char(origin(owner, t))));
                }
                p += 1;
            }
            true
        }
        _ => false,
    }
}

/// `curr.update({**v, **curr})` on the held dict `entries`, for the dict value
/// `v` of `owner` with keys `keys`: appends `v`'s items whose keys `entries`
/// lacks, in order.
#[allow(clippy::ptr_arg)]
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        keys_wf(keys@, old(has)@.len()),
        index_ok(old(entries)@, old(has)@, old(has)@.len()),
        keys_unique(old(entries)@),
    ensures
        final(entries)@ == old(entries)@ + seq_filter(
            dict_items(keys@, owner), new_in(old(entries)@)),
        final(has)@.len() == old(has)@.len(),
        index_ok(final(entries)@, final(has)@, final(has)@.len()),
        keys_unique(final(entries)@),
))]
fn update_entries(
    entries: &mut Vec<(usize, Origin)>,
    has: &mut Vec<bool>,
    keys: &Vec<usize>,
    owner: usize,
) {
    #[cfg(verus_keep_ghost)]
    proof_decl! {
        let ghost d = entries@;
        let ghost nk = has@.len();
        let ghost m = dict_items(keys@, owner);
    }
    let n = keys.len();
    let _nk = has.len();
    let mut p: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            p <= n,
            n == keys@.len(),
            m == dict_items(keys@, owner),
            nk == _nk,
            has@.len() == nk,
            keys_wf(keys@, nk),
            keys_unique(d),
            entries@ == d + seq_filter(m.take(p as int), new_in(d)),
            index_ok(entries@, has@, nk),
            keys_unique(entries@),
        decreases n - p,
    ))]
    while p < n {
        let k = keys[p];
        #[cfg(verus_keep_ghost)]
        proof_decl! {
            let ghost e0 = entries@;
            let ghost f0 = seq_filter(m.take(p as int), new_in(d));
        }
        #[cfg(verus_keep_ghost)]
        proof! {
            assert(k == keys@[p as int]);
            assert((keys@[p as int] as int) < nk);
            assert(m[p as int] == (k, origin(owner, p as int)));
            assert(m.take(p + 1).drop_last() =~= m.take(p as int));
            assert(m.take(p + 1).last() == m[p as int]);
            // `k` is not among the keys already taken from `v`.
            lemma_filter_has(m.take(p as int), new_in(d), k);
            if dict_has(f0, k) {
                let i = choose|i: int| 0 <= i < m.take(p as int).len() && (#[trigger] m.take(p as int)[i]).0 == k
                    && new_in(d)(m.take(p as int)[i]);
                assert(keys@[i] == keys@[p as int]);
            }
            lemma_has_concat(d, f0, k);
            assert((k as int) < nk);
            assert(has@[k as int] == dict_has(d, k));
        }
        if !has[k] {
            has[k] = true;
            entries.push((k, Origin { owner, pos: p }));
            #[cfg(verus_keep_ghost)]
            proof! {
                let e = (k, origin(owner, p as int));
                assert(entries@ =~= d + f0.push(e));
                assert forall|a: int, b: int| 0 <= a < entries@.len() && 0 <= b < entries@.len() && a != b
                    implies (#[trigger] entries@[a]).0 != (#[trigger] entries@[b]).0
                by {
                    if a < e0.len() && b < e0.len() {
                    } else if a < e0.len() {
                        assert(e0[a].0 != k);
                    } else if b < e0.len() {
                        assert(e0[b].0 != k);
                    }
                };
                assert forall|kk: int| 0 <= kk < nk implies #[trigger] has@[kk] == dict_has(entries@, kk as usize) by {
                    lemma_has_concat(e0, seq![e], kk as usize);
                    assert(e0 + seq![e] =~= entries@);
                    assert(seq![e][0] == e);
                    if dict_has(seq![e], kk as usize) {
                        let i = choose|i: int| 0 <= i < 1 && (#[trigger] seq![e][i]).0 == kk as usize;
                    }
                };
            }
        }
        p += 1;
    }
    #[cfg(verus_keep_ghost)]
    proof! {
        assert(m.take(n as int) =~= m);
    }
}

/// Take `v`, the value with shape `s` of `owner`, as the held value: upstream's
/// `setattr(cd, k, v)`, and the field's own value before the loop.
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        shape_wf(*s, old(has)@.len()),
        *old(held) == Held::Unset,
        old(pieces)@.len() == 0,
        old(entries)@.len() == 0,
        index_ok(old(entries)@, old(has)@, old(has)@.len()),
    ensures
        final(has)@.len() == old(has)@.len(),
        index_ok(final(entries)@, final(has)@, final(has)@.len()),
        keys_unique(final(entries)@),
        adopted(*s, owner, *final(held), final(pieces)@, final(entries)@),
))]
fn adopt(
    held: &mut Held,
    pieces: &mut Vec<Piece>,
    entries: &mut Vec<(usize, Origin)>,
    has: &mut Vec<bool>,
    s: &FieldShape,
    owner: usize,
) {
    match s {
        FieldShape::Unset => {}
        FieldShape::List(_) => {
            let _ok = extend_pieces(pieces, s, owner);
            #[cfg(verus_keep_ghost)]
            proof! {
                assert(_ok);
                assert(pieces@ =~= py_iter(py_value(*s, owner))->Some_0);
            }
            *held = Held::List;
        }
        FieldShape::Dict(keys) => {
            update_entries(entries, has, keys, owner);
            #[cfg(verus_keep_ghost)]
            proof! {
                let m = dict_items(keys@, owner);
                let e = Seq::<(usize, Origin)>::empty();
                assert(old(entries)@ =~= e);
                lemma_filter_all_pass(m, new_in(e));
                assert(entries@ =~= m);
            }
            *held = Held::Dict;
        }
        _ => {
            *held = Held::Whole(owner);
        }
    }
}

/// One field of upstream `_with_inherited_fields`: the field's own value has
/// shape `curr`, and its `i`-th ancestor's (in the order upstream visits them)
/// `ancestors[i]`; dict keys are interned below `nkeys`, distinct within each dict.
///
/// Verified against `py_inherit`, the transcription of upstream's loop for one
/// field:
/// - `Ok(m)`: upstream ends with the value `m` describes. A list holds the
///   field's own items, then each ancestor's in turn (`list.extend` keeps
///   duplicates); a dict holds the field's own items, unchanged and in place,
///   then the keys it lacks, each with the value of the first ancestor that
///   has it, in the order those ancestors list them; an unset field takes the
///   first set ancestor value (`None` and `[]` are unset, `""`, `0`, `False`
///   and `{}` are not), and an unset list or dict so taken then merges the
///   later ancestors as above; any other value never changes.
/// - `Err(NotIterable(i))` / `Err(NotAMapping(i))`: upstream raises that
///   `TypeError` at ancestor `i`, extending a list by a value that is not
///   iterable, or merging a dict with a value that is not a mapping.
///
/// Every origin in `m` names an owner whose value has that part. Linear in the
/// sizes of the values and `nkeys`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    requires
        ancestors@.len() < usize::MAX,
        shape_wf(*curr, nkeys as nat),
        forall|i: int| 0 <= i < ancestors@.len() ==> shape_wf(#[trigger] ancestors@[i], nkeys as nat),
    ensures
        match res {
            Ok(m) => py_inherit(py_value(*curr, 0), ancestors_py(ancestors@))
                == Ok::<PyVal, (int, PyError)>(merged_py(m, *curr, ancestors@))
                && merged_ok(m, *curr, ancestors@),
            Err(MergeError::NotIterable(i)) => py_inherit(py_value(*curr, 0), ancestors_py(ancestors@))
                == Err::<PyVal, (int, PyError)>((i as int, PyError::NotIterable)),
            Err(MergeError::NotAMapping(i)) => py_inherit(py_value(*curr, 0), ancestors_py(ancestors@))
                == Err::<PyVal, (int, PyError)>((i as int, PyError::NotAMapping)),
        },
))]
pub fn inherit_field(
    curr: &FieldShape,
    ancestors: &[FieldShape],
    nkeys: usize,
) -> Result<Merged, MergeError> {
    #[cfg(verus_keep_ghost)]
    proof_decl! {
        let ghost ancs = ancestors@;
        let ghost c0 = py_value(*curr, 0);
        let ghost vs = ancestors_py(ancestors@);
    }
    let mut has: Vec<bool> = Vec::with_capacity(nkeys);
    let mut k: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            k <= nkeys,
            has@.len() == k,
            forall|j: int| 0 <= j < k ==> !(#[trigger] has@[j]),
        decreases nkeys - k,
    ))]
    while k < nkeys {
        has.push(false);
        k += 1;
    }
    let mut held = Held::Unset;
    let mut pieces: Vec<Piece> = Vec::new();
    let mut entries: Vec<(usize, Origin)> = Vec::new();
    adopt(&mut held, &mut pieces, &mut entries, &mut has, curr, 0);
    #[cfg(verus_keep_ghost)]
    proof! {
        assert(owner_shape(*curr, ancs, 0) == *curr);
        lemma_adopted(*curr, ancs, 0, held, pieces@, entries@, has@, nkeys as nat);
        assert(vs.take(0) =~= Seq::<PyVal>::empty());
    }
    let n = ancestors.len();
    let mut i: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            i <= n,
            n == ancs.len(),
            ancs == ancestors@,
            n < usize::MAX,
            vs == ancestors_py(ancs),
            c0 == py_value(*curr, 0),
            has@.len() == nkeys,
            forall|j: int| 0 <= j < ancs.len() ==> shape_wf(#[trigger] ancs[j], nkeys as nat),
            held_ok(held, pieces@, entries@, has@, nkeys as nat, *curr, ancs),
            py_inherit(c0, vs.take(i as int))
                == Ok::<PyVal, (int, PyError)>(held_py(held, pieces@, entries@, *curr, ancs)),
        decreases n - i,
    ))]
    while i < n {
        let v = &ancestors[i];
        let owner = i + 1;
        #[cfg(verus_keep_ghost)]
        proof_decl! {
            let ghost before = held_py(held, pieces@, entries@, *curr, ancs);
            let ghost pieces0 = pieces@;
            let ghost entries0 = entries@;
        }
        #[cfg(verus_keep_ghost)]
        proof! {
            lemma_inherit_step(c0, vs, i as int);
            assert(vs[i as int] == py_value(*v, owner));
            assert(owner_shape(*curr, ancs, owner) == *v);
            assert(owner_ok(ancs, owner));
            assert(shape_wf(ancs[i as int], nkeys as nat));
        }
        let set = match v {
            FieldShape::Unset => false,
            FieldShape::List(len) => *len > 0,
            _ => true,
        };
        #[cfg(verus_keep_ghost)]
        proof! {
            assert(set == py_is_set(py_value(*v, owner)));
        }
        if set {
            match held {
                Held::List => {
                    let ok = extend_pieces(&mut pieces, v, owner);
                    if !ok {
                        #[cfg(verus_keep_ghost)]
                        proof! {
                            lemma_inherit_err_sticks(c0, vs, i + 1);
                        }
                        return Err(MergeError::NotIterable(i));
                    }
                    #[cfg(verus_keep_ghost)]
                    proof! {
                        lemma_new_pieces_ok(*curr, ancs, owner);
                        let ys = py_iter(py_value(*v, owner))->Some_0;
                        assert forall|j: int| 0 <= j < pieces@.len() implies piece_ok(#[trigger] pieces@[j], *curr, ancs) by {
                            if j >= pieces0.len() {
                                assert(pieces@[j] == ys[j - pieces0.len()]);
                            }
                        };
                    }
                }
                Held::Dict => match v {
                    FieldShape::Dict(keys) => {
                        update_entries(&mut entries, &mut has, keys, owner);
                        #[cfg(verus_keep_ghost)]
                        proof! {
                            let m = dict_items(keys@, owner);
                            lemma_dict_value_unique(keys@, owner);
                            lemma_merge_update(entries0, m);
                            assert(py_value(*v, owner) == PyVal::Dict(m));
                            lemma_new_entries_ok(*curr, ancs, owner, keys@, new_in(entries0));
                            let fm = seq_filter(m, new_in(entries0));
                            assert forall|j: int| 0 <= j < entries@.len() implies entry_ok(#[trigger] entries@[j], *curr, ancs) by {
                                if j >= entries0.len() {
                                    assert(entries@[j] == fm[j - entries0.len()]);
                                }
                            };
                        }
                    }
                    _ => {
                        #[cfg(verus_keep_ghost)]
                        proof! {
                            lemma_inherit_err_sticks(c0, vs, i + 1);
                        }
                        return Err(MergeError::NotAMapping(i));
                    }
                },
                Held::Unset => {
                    adopt(&mut held, &mut pieces, &mut entries, &mut has, v, owner);
                    #[cfg(verus_keep_ghost)]
                    proof! {
                        lemma_adopted(*curr, ancs, owner, held, pieces@, entries@, has@, nkeys as nat);
                    }
                }
                Held::Whole(_) => {}
            }
        }
        i += 1;
    }
    #[cfg(verus_keep_ghost)]
    proof! {
        assert(vs.take(n as int) =~= vs);
    }
    match held {
        Held::Unset => Ok(Merged::Unset),
        Held::Whole(o) => Ok(Merged::Whole(o)),
        Held::List => Ok(Merged::List(pieces)),
        Held::Dict => Ok(Merged::Dict(entries)),
    }
}

#[cfg(all(test, not(verus_keep_ghost)))]
mod tests {
    use super::*;

    fn o(owner: usize, pos: usize) -> Origin {
        Origin { owner, pos }
    }

    #[test]
    fn dict_descendant_wins_then_earlier_ancestor() {
        // cd {a}, A1 {b, a}, A2 {c, b}: a from cd, then b from A1, then c from A2.
        let got = inherit_field(
            &FieldShape::Dict(vec![0]),
            &[FieldShape::Dict(vec![1, 0]), FieldShape::Dict(vec![2, 1])],
            3,
        );
        assert_eq!(
            got,
            Ok(Merged::Dict(vec![(0, o(0, 0)), (1, o(1, 0)), (2, o(2, 0))]))
        );
    }

    #[test]
    fn list_extends_and_unset_takes_first_set_value() {
        let got = inherit_field(
            &FieldShape::List(1),
            &[FieldShape::List(0), FieldShape::Unset, FieldShape::List(2)],
            0,
        );
        assert_eq!(
            got,
            Ok(Merged::List(vec![
                Piece::Item(o(0, 0)),
                Piece::Item(o(3, 0)),
                Piece::Item(o(3, 1))
            ]))
        );
        // `[]` is skipped; `""` is not.
        let got = inherit_field(
            &FieldShape::Unset,
            &[FieldShape::List(0), FieldShape::Str(0), FieldShape::Str(3)],
            0,
        );
        assert_eq!(got, Ok(Merged::Whole(2)));
        // An unset field takes a dict, then merges the next.
        let got = inherit_field(
            &FieldShape::Unset,
            &[FieldShape::Dict(vec![]), FieldShape::Dict(vec![4])],
            5,
        );
        assert_eq!(got, Ok(Merged::Dict(vec![(4, o(2, 0))])));
    }

    #[test]
    fn extend_iterates_keys_and_characters() {
        let got = inherit_field(
            &FieldShape::List(0),
            &[FieldShape::Dict(vec![7]), FieldShape::Str(2)],
            8,
        );
        assert_eq!(
            got,
            Ok(Merged::List(vec![
                Piece::Key(7),
                Piece::Char(o(2, 0)),
                Piece::Char(o(2, 1))
            ]))
        );
    }

    #[test]
    fn type_errors_name_the_ancestor() {
        assert_eq!(
            inherit_field(
                &FieldShape::List(1),
                &[FieldShape::Str(1), FieldShape::Other],
                0
            ),
            Err(MergeError::NotIterable(1))
        );
        assert_eq!(
            inherit_field(&FieldShape::Dict(vec![]), &[FieldShape::List(1)], 0),
            Err(MergeError::NotAMapping(0))
        );
        // `[]` is skipped before the type is looked at; a scalar never changes.
        assert_eq!(
            inherit_field(&FieldShape::Dict(vec![]), &[FieldShape::List(0)], 0),
            Ok(Merged::Dict(vec![]))
        );
        assert_eq!(
            inherit_field(&FieldShape::Other, &[FieldShape::List(3)], 0),
            Ok(Merged::Whole(0))
        );
    }
}
