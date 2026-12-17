//! Verified copy-directive and `cast_collection_as` schema-derivation rules for
//! `linkml-map-core::inference::schema_mapper`.
//!
//! `copy_dict` and `copy_list` are upstream `SchemaMapper._copy_dict` and
//! `_copy_list` over interned keys, each verified against a transcription of the
//! upstream loops over the `pydict` model of Python's `dict` and `list`.

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg(verus_keep_ghost)]
use crate::pydict::*;

/// A key of the `_copy_dict` model. The caller names keys by where they sit: a
/// key the source dict has is `Source(j)` (its position in the source), a key
/// only the target dict has is `TargetOnly(i)` (its position in the target),
/// and an `include` name the source lacks is `NotInSource` (upstream never
/// copies it, so which such name it is does not matter: `lemma_include_absent_names`).
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CopyKey {
    Source(usize),
    TargetOnly(usize),
    NotInSource,
}

/// A value of the `_copy_dict` model: the source's value at position `j`, or
/// the target's original value at position `i`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CopyValue {
    Source(usize),
    Target(usize),
}

/// Collection-type cast target mirroring `linkml_map_core::datamodel::CollectionType`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CollectionCastKind {
    SingleValued,
    MultiValued,
    MultiValuedList,
    MultiValuedDict,
}

/// Schema-level cardinality / inlining attributes derived from `cast_collection_as`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct DerivedCardinality {
    pub multivalued: Option<bool>,
    pub inlined: Option<bool>,
    pub inlined_as_list: Option<bool>,
}

crate::verus_only! {
    /// Closed-form specification of `derive_slot_cardinality`.
    pub open spec fn expected_slot_cardinality(cast: Option<CollectionCastKind>) -> DerivedCardinality {
        match cast {
            None => DerivedCardinality {
                multivalued: None,
                inlined: None,
                inlined_as_list: None,
            },
            Some(CollectionCastKind::SingleValued) => DerivedCardinality {
                multivalued: Some(false),
                inlined: None,
                inlined_as_list: None,
            },
            Some(CollectionCastKind::MultiValued) => DerivedCardinality {
                multivalued: Some(true),
                inlined: Some(true),
                inlined_as_list: None,
            },
            Some(CollectionCastKind::MultiValuedList) => DerivedCardinality {
                multivalued: Some(true),
                inlined: None,
                inlined_as_list: Some(true),
            },
            Some(CollectionCastKind::MultiValuedDict) => DerivedCardinality {
                multivalued: Some(true),
                inlined: Some(true),
                inlined_as_list: Some(false),
            },
        }
    }

    /// Cardinality soundness of `expected_slot_cardinality`.
    pub proof fn lemma_slot_cardinality_soundness(cast: Option<CollectionCastKind>)
        ensures
            cast == Some(CollectionCastKind::SingleValued)
                ==> expected_slot_cardinality(cast).multivalued == Some(false),
            (cast == Some(CollectionCastKind::MultiValued)
                || cast == Some(CollectionCastKind::MultiValuedList)
                || cast == Some(CollectionCastKind::MultiValuedDict))
                ==> expected_slot_cardinality(cast).multivalued == Some(true),
            cast == Some(CollectionCastKind::MultiValuedList)
                ==> expected_slot_cardinality(cast).inlined_as_list == Some(true),
            cast == Some(CollectionCastKind::MultiValuedDict)
                ==> (expected_slot_cardinality(cast).inlined == Some(true)
                    && expected_slot_cardinality(cast).inlined_as_list == Some(false)),
    {}

    // ---- Upstream `SchemaMapper._copy_dict`, transcribed ---------------------
    //
    //     def _copy_dict(self, copy_directive, src_elements, tgt_elements) -> None:
    //         if copy_directive.copy_all:
    //             for element in src_elements:
    //                 tgt_elements[element] = src_elements[element]
    //         if copy_directive.exclude:
    //             for element in src_elements:
    //                 if element in copy_directive.exclude:
    //                     del tgt_elements[element]
    //         if copy_directive.exclude_all:
    //             elements_to_delete = list(tgt_elements)
    //             for element in elements_to_delete:
    //                 del tgt_elements[element]
    //         if copy_directive.include:
    //             for element in copy_directive.include:
    //                 if element in src_elements:
    //                     tgt_elements[element] = src_elements[element]
    //
    // (`linkml_map/inference/schema_mapper.py` at v0.6.0.) Each loop is a left
    // fold over its first `n` elements. `in_exclude(k)` is `copy_directive.exclude
    // and k in copy_directive.exclude`, and `include` is what `for element in
    // copy_directive.include` yields (nothing when `include` is falsy): Python's
    // `in` and iteration over a `str` / `list` / `dict` stay in the caller.

    /// `for element in src_elements[:n]: tgt_elements[element] = src_elements[element]`.
    pub open spec fn py_copy_all<K, V>(tgt: Seq<(K, V)>, src: Seq<(K, V)>, n: nat) -> Seq<(K, V)>
        decreases n,
    {
        if n == 0 {
            tgt
        } else {
            let element = src[n - 1].0;
            dict_set(py_copy_all(tgt, src, (n - 1) as nat), element, dict_get(src, element))
        }
    }

    /// `for element in src_elements[:n]: if element in exclude: del tgt_elements[element]`,
    /// `Err(element)` being the `KeyError` of a `del` on an absent key.
    pub open spec fn py_exclude<K, V>(
        tgt: Seq<(K, V)>,
        src: Seq<(K, V)>,
        in_exclude: spec_fn(K) -> bool,
        n: nat,
    ) -> Result<Seq<(K, V)>, K>
        decreases n,
    {
        if n == 0 {
            Ok(tgt)
        } else {
            match py_exclude(tgt, src, in_exclude, (n - 1) as nat) {
                Err(e) => Err(e),
                Ok(t) => {
                    let element = src[n - 1].0;
                    if in_exclude(element) {
                        if dict_has(t, element) {
                            Ok(dict_del(t, element))
                        } else {
                            Err(element)
                        }
                    } else {
                        Ok(t)
                    }
                },
            }
        }
    }

    /// `for element in elements_to_delete[:n]: del tgt_elements[element]`. Every
    /// element is a distinct key of the snapshot, so none is absent when deleted.
    pub open spec fn py_exclude_all<K, V>(tgt: Seq<(K, V)>, elements_to_delete: Seq<K>, n: nat) -> Seq<(K, V)>
        decreases n,
    {
        if n == 0 {
            tgt
        } else {
            dict_del(py_exclude_all(tgt, elements_to_delete, (n - 1) as nat), elements_to_delete[n - 1])
        }
    }

    /// `for element in include[:n]: if element in src_elements: tgt_elements[element] = src_elements[element]`.
    pub open spec fn py_include<K, V>(tgt: Seq<(K, V)>, src: Seq<(K, V)>, include: Seq<K>, n: nat) -> Seq<(K, V)>
        decreases n,
    {
        if n == 0 {
            tgt
        } else {
            let t = py_include(tgt, src, include, (n - 1) as nat);
            let element = include[n - 1];
            if dict_has(src, element) {
                dict_set(t, element, dict_get(src, element))
            } else {
                t
            }
        }
    }

    /// `_copy_dict`: the target dict upstream leaves, or the key of its `KeyError`.
    pub open spec fn py_copy_dict<K, V>(
        copy_all: bool,
        in_exclude: spec_fn(K) -> bool,
        exclude_all: bool,
        include: Seq<K>,
        src: Seq<(K, V)>,
        tgt: Seq<(K, V)>,
    ) -> Result<Seq<(K, V)>, K> {
        let t1 = if copy_all { py_copy_all(tgt, src, src.len()) } else { tgt };
        match py_exclude(t1, src, in_exclude, src.len()) {
            Err(e) => Err(e),
            Ok(t2) => {
                let t3 = if exclude_all { py_exclude_all(t2, dict_keys(t2), t2.len()) } else { t2 };
                Ok(py_include(t3, src, include, include.len()))
            },
        }
    }

    // ---- Upstream `SchemaMapper._copy_list`, transcribed ---------------------
    //
    //     def _copy_list(self, copy_directive, src_elements, tgt_elements) -> None:
    //         if copy_directive.copy_all:
    //             for element in src_elements:
    //                 if element not in tgt_elements:
    //                     tgt_elements.append(element)
    //         if copy_directive.exclude:
    //             for element in copy_directive.exclude:
    //                 if element in tgt_elements:
    //                     tgt_elements.remove(element)
    //         if copy_directive.exclude_all:
    //             tgt_elements.clear()
    //         if copy_directive.include:
    //             for element in copy_directive.include:
    //                 if element in src_elements and element not in tgt_elements:
    //                     tgt_elements.append(element)
    //
    // `exclude` and `include` are what iterating `copy_directive.exclude` and
    // `.include` yields (nothing when falsy).

    /// `for element in src_elements[:n]: if element not in tgt_elements: tgt_elements.append(element)`.
    pub open spec fn py_list_copy_all<A>(tgt: Seq<A>, src: Seq<A>, n: nat) -> Seq<A>
        decreases n,
    {
        if n == 0 {
            tgt
        } else {
            let t = py_list_copy_all(tgt, src, (n - 1) as nat);
            let element = src[n - 1];
            if !t.contains(element) { t.push(element) } else { t }
        }
    }

    /// `for element in exclude[:n]: if element in tgt_elements: tgt_elements.remove(element)`.
    pub open spec fn py_list_exclude<A>(tgt: Seq<A>, exclude: Seq<A>, n: nat) -> Seq<A>
        decreases n,
    {
        if n == 0 {
            tgt
        } else {
            let t = py_list_exclude(tgt, exclude, (n - 1) as nat);
            let element = exclude[n - 1];
            if t.contains(element) { list_remove_first(t, element) } else { t }
        }
    }

    /// `for element in include[:n]: if element in src_elements and element not in
    /// tgt_elements: tgt_elements.append(element)`.
    pub open spec fn py_list_include<A>(tgt: Seq<A>, src: Seq<A>, include: Seq<A>, n: nat) -> Seq<A>
        decreases n,
    {
        if n == 0 {
            tgt
        } else {
            let t = py_list_include(tgt, src, include, (n - 1) as nat);
            let element = include[n - 1];
            if src.contains(element) && !t.contains(element) { t.push(element) } else { t }
        }
    }

    /// `_copy_list`: the target list upstream leaves (it never raises).
    pub open spec fn py_copy_list<A>(
        copy_all: bool,
        exclude: Seq<A>,
        exclude_all: bool,
        include: Seq<A>,
        src: Seq<A>,
        tgt: Seq<A>,
    ) -> Seq<A> {
        let t1 = if copy_all { py_list_copy_all(tgt, src, src.len()) } else { tgt };
        let t2 = py_list_exclude(t1, exclude, exclude.len());
        let t3 = if exclude_all { Seq::<A>::empty() } else { t2 };
        py_list_include(t3, src, include, include.len())
    }

    // ---- The kernel's view of the two dicts ---------------------------------

    /// The source dict: key `Source(j)` with value `Source(j)` at each position `j`.
    pub open spec fn src_model(n: usize) -> Seq<(CopyKey, CopyValue)> {
        Seq::new(n as nat, |j: int| (CopyKey::Source(j as usize), CopyValue::Source(j as usize)))
    }

    /// The key of the target's item `i`: `Source(j)` when the source has it at `j`.
    pub open spec fn tgt_key(tgt_src: Seq<Option<usize>>, i: int) -> CopyKey {
        match tgt_src[i] {
            Some(j) => CopyKey::Source(j),
            None => CopyKey::TargetOnly(i as usize),
        }
    }

    /// The target dict: item `i` has key `tgt_key(i)` and its own value `Target(i)`.
    pub open spec fn tgt_model(tgt_src: Seq<Option<usize>>) -> Seq<(CopyKey, CopyValue)> {
        Seq::new(tgt_src.len(), |i: int| (tgt_key(tgt_src, i), CopyValue::Target(i as usize)))
    }

    /// What `for element in copy_directive.include` yields, as keys.
    pub open spec fn include_model(include: Seq<Option<usize>>) -> Seq<CopyKey> {
        include.map_values(|o: Option<usize>| match o {
            Some(j) => CopyKey::Source(j),
            None => CopyKey::NotInSource,
        })
    }

    /// `element in copy_directive.exclude` for a source key (`excluded[j]`).
    pub open spec fn in_exclude_model(excluded: Seq<bool>) -> spec_fn(CopyKey) -> bool {
        |k: CopyKey| match k {
            CopyKey::Source(j) => (j as int) < excluded.len() && excluded[j as int],
            _ => false,
        }
    }

    /// The target's keys are a dict's: distinct, and every source position in range.
    /// (The caller gets `tgt_src[i]` from the source's `get_index_of` on the target's
    /// `i`-th key, so distinct target keys give distinct positions.)
    pub open spec fn tgt_src_ok(tgt_src: Seq<Option<usize>>, n: nat) -> bool {
        &&& forall|i: int| 0 <= i < tgt_src.len() && (#[trigger] tgt_src[i]).is_some() ==> (tgt_src[i].unwrap() as int) < n
        &&& forall|i: int, k: int|
            0 <= i < tgt_src.len() && 0 <= k < tgt_src.len() && i != k && (#[trigger] tgt_src[i]).is_some()
            ==> tgt_src[i] != #[trigger] tgt_src[k]
    }

    /// The working dict is a dict over the source's positions `0..n` and the
    /// target's own keys (never `NotInSource`).
    pub open spec fn out_wf(out: Seq<(CopyKey, CopyValue)>, n: nat) -> bool {
        &&& keys_unique(out)
        &&& forall|i: int| 0 <= i < out.len() ==> key_ok((#[trigger] out[i]).0, n)
    }

    pub open spec fn key_ok(k: CopyKey, n: nat) -> bool {
        match k {
            CopyKey::Source(j) => (j as int) < n,
            CopyKey::TargetOnly(_) => true,
            CopyKey::NotInSource => false,
        }
    }

    /// `has[j]` says whether `Source(j)` is a key, and `pos[j]` where it is.
    pub open spec fn index_ok(out: Seq<(CopyKey, CopyValue)>, has: Seq<bool>, pos: Seq<usize>, n: nat) -> bool {
        &&& has.len() == n
        &&& pos.len() == n
        &&& forall|j: int| 0 <= j < n ==> (#[trigger] has[j]) == dict_has(out, CopyKey::Source(j as usize))
        &&& forall|j: int| 0 <= j < n && #[trigger] has[j] ==>
            (pos[j] as int) < out.len() && out[pos[j] as int].0 == CopyKey::Source(j as usize)
    }

    /// The items an `exclude` over the first `j` source keys keeps.
    pub open spec fn kept_after(excluded: Seq<bool>, j: nat) -> spec_fn((CopyKey, CopyValue)) -> bool {
        |e: (CopyKey, CopyValue)| match e.0 {
            CopyKey::Source(s) => !((s as int) < j && (s as int) < excluded.len() && excluded[s as int]),
            _ => true,
        }
    }

    pub proof fn lemma_src_model(n: usize)
        ensures
            src_model(n).len() == n,
            forall|j: int| 0 <= j < n ==> (#[trigger] src_model(n)[j]).0 == CopyKey::Source(j as usize),
            keys_unique(src_model(n)),
            forall|j: int| 0 <= j < n ==> #[trigger] dict_get(src_model(n), CopyKey::Source(j as usize)) == CopyValue::Source(j as usize),
            forall|k: CopyKey| #[trigger] dict_has(src_model(n), k) <==> match k {
                CopyKey::Source(j) => (j as int) < n,
                _ => false,
            },
    {
        let s = src_model(n);
        assert forall|a: int, b: int| 0 <= a < s.len() && 0 <= b < s.len() && a != b
            implies (#[trigger] s[a]).0 != (#[trigger] s[b]).0
        by {
            assert(s[a].0 == CopyKey::Source(a as usize));
            assert(s[b].0 == CopyKey::Source(b as usize));
        };
        assert forall|j: int| 0 <= j < n implies #[trigger] dict_get(s, CopyKey::Source(j as usize)) == CopyValue::Source(j as usize) by {
            lemma_dict_get(s, j);
        };
        assert forall|k: CopyKey| #[trigger] dict_has(s, k) <==> match k {
            CopyKey::Source(j) => (j as int) < n,
            _ => false,
        } by {
            if let CopyKey::Source(j) = k {
                if (j as int) < n {
                    assert(s[j as int].0 == k);
                }
            }
        };
    }

    /// Deleting every key of a snapshot of the dict's keys empties it.
    pub proof fn lemma_exclude_all_empties<K, V>(t: Seq<(K, V)>, ks: Seq<K>, m: nat)
        requires
            m <= ks.len(),
        ensures
            py_exclude_all(t, ks, m) == seq_filter(t, |e: (K, V)| !ks.take(m as int).contains(e.0)),
        decreases m,
    {
        let p = |e: (K, V)| !ks.take(m as int).contains(e.0);
        if m == 0 {
                assert(seq_filter(t, |e: (K, V)| true) =~= t) by {
                lemma_filter_all(t);
            };
            assert(p =~= |e: (K, V)| true);
        } else {
            lemma_exclude_all_empties(t, ks, (m - 1) as nat);
            let q = |e: (K, V)| !ks.take(m - 1).contains(e.0);
            let ne = |e: (K, V)| e.0 != ks[m - 1];
            lemma_filter_filter(t, q, ne);
            assert forall|e: (K, V)| #[trigger] p(e) == (q(e) && ne(e)) by {
                lemma_take_contains(ks, m as int, e.0);
            };
            assert(p =~= |e: (K, V)| q(e) && ne(e));
        }
    }

    /// `x in ks[:m]` iff `x in ks[:m - 1]` or `ks[m - 1] == x`.
    pub proof fn lemma_take_contains<A>(ks: Seq<A>, m: int, x: A)
        requires
            0 < m <= ks.len(),
        ensures
            ks.take(m).contains(x) == (ks.take(m - 1).contains(x) || ks[m - 1] == x),
    {
        let a = ks.take(m - 1);
        let b = ks.take(m);
        if a.contains(x) {
            let i = choose|i: int| 0 <= i < a.len() && #[trigger] a[i] == x;
            assert(b[i] == x);
        }
        if ks[m - 1] == x {
            assert(b[m - 1] == x);
        }
        if b.contains(x) {
            let i = choose|i: int| 0 <= i < b.len() && #[trigger] b[i] == x;
            if i < m - 1 {
                assert(a[i] == x);
            }
        }
    }

    /// Once `exclude` raises, it stays raised.
    pub proof fn lemma_exclude_err_sticks<K, V>(
        tgt: Seq<(K, V)>,
        src: Seq<(K, V)>,
        in_exclude: spec_fn(K) -> bool,
        m: nat,
        n: nat,
        e: K,
    )
        requires
            m <= n,
            py_exclude(tgt, src, in_exclude, m) == Err::<Seq<(K, V)>, K>(e),
        ensures
            py_exclude(tgt, src, in_exclude, n) == Err::<Seq<(K, V)>, K>(e),
        decreases n - m,
    {
        if m < n {
            lemma_exclude_err_sticks(tgt, src, in_exclude, m, (n - 1) as nat, e);
        }
    }

    /// One step of the `exclude` loop over the source key at position `j`.
    pub proof fn lemma_exclude_step(t1: Seq<(CopyKey, CopyValue)>, excluded: Seq<bool>, n: usize, j: usize)
        requires
            j < n,
            py_exclude(t1, src_model(n), in_exclude_model(excluded), j as nat)
                == Ok::<Seq<(CopyKey, CopyValue)>, CopyKey>(seq_filter(t1, kept_after(excluded, j as nat))),
        ensures
            dict_has(seq_filter(t1, kept_after(excluded, j as nat)), CopyKey::Source(j)) == dict_has(t1, CopyKey::Source(j)),
            (in_exclude_model(excluded)(CopyKey::Source(j)) && !dict_has(t1, CopyKey::Source(j)))
                ==> py_exclude(t1, src_model(n), in_exclude_model(excluded), (j + 1) as nat)
                    == Err::<Seq<(CopyKey, CopyValue)>, CopyKey>(CopyKey::Source(j)),
            !(in_exclude_model(excluded)(CopyKey::Source(j)) && !dict_has(t1, CopyKey::Source(j)))
                ==> py_exclude(t1, src_model(n), in_exclude_model(excluded), (j + 1) as nat)
                    == Ok::<Seq<(CopyKey, CopyValue)>, CopyKey>(seq_filter(t1, kept_after(excluded, (j + 1) as nat))),
    {
        let k = CopyKey::Source(j);
        lemma_src_model(n);
        assert(src_model(n)[j as int].0 == k);
        let pj = kept_after(excluded, j as nat);
        let pj1 = kept_after(excluded, (j + 1) as nat);
        lemma_filter_has(t1, pj, k);
        if dict_has(t1, k) {
            let a = choose|a: int| 0 <= a < t1.len() && (#[trigger] t1[a]).0 == k;
            assert(pj(t1[a]));
        }
        if in_exclude_model(excluded)(k) {
            let ne = |e: (CopyKey, CopyValue)| e.0 != k;
            lemma_filter_filter(t1, pj, ne);
            assert(pj1 =~= |e: (CopyKey, CopyValue)| pj(e) && ne(e));
            lemma_dict_del_filter(seq_filter(t1, pj), k, ne);
        } else {
            assert(pj1 =~= pj);
        }
    }

    /// A filter that passes everything is the identity.
    pub proof fn lemma_filter_all<A>(s: Seq<A>)
        ensures
            seq_filter(s, |a: A| true) == s,
        decreases s.len(),
    {
        if s.len() > 0 {
            lemma_filter_all(s.drop_last());
            assert(s.drop_last().push(s.last()) =~= s);
        }
    }

    /// `exclude_all` leaves the target empty.
    pub proof fn lemma_exclude_all_is_clear<K, V>(t: Seq<(K, V)>)
        ensures
            py_exclude_all(t, dict_keys(t), t.len()) == Seq::<(K, V)>::empty(),
    {
        let ks = dict_keys(t);
        lemma_exclude_all_empties(t, ks, t.len());
        let p = |e: (K, V)| !ks.take(t.len() as int).contains(e.0);
        let f = seq_filter(t, p);
        assert(ks.take(t.len() as int) =~= ks);
        if f.len() > 0 {
            lemma_filter_from(t, p, 0);
            let j = choose|j: int| 0 <= j < t.len() && t[j] == f[0];
            assert(ks[j] == f[0].0);
        }
        assert(f =~= Seq::<(K, V)>::empty());
    }

    /// The `include` loop skips a name the source lacks, so replacing such names by
    /// other names the source lacks (here: all by `NotInSource`) changes nothing.
    pub proof fn lemma_include_absent_names<K, V>(t: Seq<(K, V)>, src: Seq<(K, V)>, a: Seq<K>, b: Seq<K>, n: nat)
        requires
            a.len() == b.len(),
            n <= a.len(),
            forall|i: int| 0 <= i < a.len() ==> (#[trigger] a[i]) == b[i]
                || (!dict_has(src, a[i]) && !dict_has(src, b[i])),
        ensures
            py_include(t, src, a, n) == py_include(t, src, b, n),
        decreases n,
    {
        if n > 0 {
            lemma_include_absent_names(t, src, a, b, (n - 1) as nat);
            assert(a[n - 1] == b[n - 1] || (!dict_has(src, a[n - 1]) && !dict_has(src, b[n - 1])));
        }
    }
}

/// `has[j]` / `pos[j]` for every source position `j < n`: whether `Source(j)` is a
/// key of `out`, and where.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    requires
        out_wf(out@, n as nat),
    ensures
        index_ok(out@, res.0@, res.1@, n as nat),
))]
fn index_entries(out: &[(CopyKey, CopyValue)], n: usize) -> (Vec<bool>, Vec<usize>) {
    let mut has: Vec<bool> = Vec::with_capacity(n);
    let mut pos: Vec<usize> = Vec::with_capacity(n);
    let mut j: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            j <= n,
            has@.len() == j,
            pos@.len() == j,
            forall|k: int| 0 <= k < j ==> !(#[trigger] has@[k]),
        decreases n - j,
    ))]
    while j < n {
        has.push(false);
        pos.push(0);
        j += 1;
    }
    let mut i: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            i <= out@.len(),
            out_wf(out@, n as nat),
            has@.len() == n,
            pos@.len() == n,
            forall|k: int| 0 <= k < n ==> (#[trigger] has@[k]) == exists|a: int|
            0 <= a < i && (#[trigger] out@[a]).0 == CopyKey::Source(k as usize),
            forall|k: int| 0 <= k < n && #[trigger] has@[k] ==>
            (pos@[k] as int) < i && out@[pos@[k] as int].0 == CopyKey::Source(k as usize),
        decreases out.len() - i,
    ))]
    while i < out.len() {
        if let CopyKey::Source(j) = out[i].0 {
            #[cfg(verus_keep_ghost)]
            proof! {
                assert(out@[i as int].0 == CopyKey::Source(j));
            }
            has[j] = true;
            pos[j] = i;
            #[cfg(verus_keep_ghost)]
            proof! {
                assert forall|k: int| 0 <= k < n && k != j implies (#[trigger] has@[k]) == exists|a: int|
                    0 <= a < i + 1 && (#[trigger] out@[a]).0 == CopyKey::Source(k as usize)
                by {
                    if exists|a: int| 0 <= a < i + 1 && (#[trigger] out@[a]).0 == CopyKey::Source(k as usize) {
                        let a = choose|a: int| 0 <= a < i + 1 && (#[trigger] out@[a]).0 == CopyKey::Source(k as usize);
                        assert(a != i);
                    }
                };
                assert(out@[i as int].0 == CopyKey::Source(j));
            }
        }
        i += 1;
    }
    #[cfg(verus_keep_ghost)]
    proof! {
        assert forall|k: int| 0 <= k < n implies (#[trigger] has@[k]) == dict_has(out@, CopyKey::Source(k as usize)) by {
            if dict_has(out@, CopyKey::Source(k as usize)) {
                let a = choose|a: int| 0 <= a < out@.len() && (#[trigger] out@[a]).0 == CopyKey::Source(k as usize);
                assert(out@[a].0 == CopyKey::Source(k as usize));
            }
        };
    }
    (has, pos)
}

/// `tgt_elements[element] = src_elements[element]` for the source key at position `j`.
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        j < old(has)@.len() <= usize::MAX,
        out_wf(old(out)@, old(has)@.len()),
        index_ok(old(out)@, old(has)@, old(pos)@, old(has)@.len()),
    ensures
        final(out)@ == dict_set(old(out)@, CopyKey::Source(j), CopyValue::Source(j)),
        final(has)@.len() == old(has)@.len(),
        out_wf(final(out)@, final(has)@.len()),
        index_ok(final(out)@, final(has)@, final(pos)@, final(has)@.len()),
))]
#[allow(clippy::ptr_arg)]
fn set_source(
    out: &mut Vec<(CopyKey, CopyValue)>,
    has: &mut Vec<bool>,
    pos: &mut Vec<usize>,
    j: usize,
) {
    #[cfg(verus_keep_ghost)]
    proof_decl! {
        let ghost old_out = out@;
        let ghost n = has@.len();
    }
    let entry = (CopyKey::Source(j), CopyValue::Source(j));
    if has[j] {
        let p = pos[j];
        #[cfg(verus_keep_ghost)]
        proof! {
            lemma_dict_set_existing(old_out, CopyKey::Source(j), CopyValue::Source(j), p as int);
        }
        out[p] = entry;
    } else {
        pos[j] = out.len();
        has[j] = true;
        out.push(entry);
    }
    #[cfg(verus_keep_ghost)]
    proof! {
        let k = CopyKey::Source(j);
        lemma_dict_set_unique(old_out, k, CopyValue::Source(j));
        assert(out@ == dict_set(old_out, k, CopyValue::Source(j)));
        assert forall|i: int| 0 <= i < out@.len() implies key_ok((#[trigger] out@[i]).0, n) by {
            if i < old_out.len() && out@[i] != entry {
                assert(out@[i] == old_out[i]);
            }
        };
        assert forall|s: int| 0 <= s < n && #[trigger] has@[s] implies
            (pos@[s] as int) < out@.len() && out@[pos@[s] as int].0 == CopyKey::Source(s as usize)
        by {
            if s != j as int {
                assert(old_out[pos@[s] as int].0 == CopyKey::Source(s as usize));
                assert(out@[pos@[s] as int] == old_out[pos@[s] as int]);
            }
        };
        assert forall|s: int| 0 <= s < n implies (#[trigger] has@[s]) == dict_has(out@, CopyKey::Source(s as usize)) by {
            if s != j as int {
                assert(CopyKey::Source(s as usize) != k);
            }
        };
    }
}

/// Upstream `SchemaMapper._copy_dict` on an interned view of the two dicts.
///
/// The source dict has `n` keys, named `Source(0)`, `Source(1)`, ... in
/// order. `tgt_src[i]` names the target's `i`-th key: `Some(j)` when the source
/// has it at position `j`, else `None`. `excluded[j]` is `element in
/// copy_directive.exclude` for the source's `j`-th key (all `false` when
/// `exclude` is falsy), and `include` is what `for element in
/// copy_directive.include` yields, each name looked up in the source the same way.
///
/// Verified against `py_copy_dict`, the transcription of upstream's loops over
/// the `pydict` model: `Ok(items)` exactly when upstream returns normally,
/// leaving the target dict's items (keys, their order and which dict each value
/// comes from) exactly `items`; `Err(j)` exactly when upstream raises
/// `KeyError` on the source's `j`-th key.
///
/// Linear in the sizes of the two dicts and of `include`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    requires
        tgt_src_ok(tgt_src@, n as nat),
    ensures
        match res {
            Ok(items) => py_copy_dict(copy_all, in_exclude_model(excluded@), exclude_all,
                include_model(include@), src_model(n), tgt_model(tgt_src@))
                == Ok::<Seq<(CopyKey, CopyValue)>, CopyKey>(items@)
                && forall|i: int| 0 <= i < items@.len() ==> key_ok((#[trigger] items@[i]).0, n as nat),
            Err(j) => py_copy_dict(copy_all, in_exclude_model(excluded@), exclude_all,
                include_model(include@), src_model(n), tgt_model(tgt_src@))
                == Err::<Seq<(CopyKey, CopyValue)>, CopyKey>(CopyKey::Source(j)),
        },
))]
pub fn copy_dict(
    n: usize,
    tgt_src: &[Option<usize>],
    copy_all: bool,
    excluded: &[bool],
    exclude_all: bool,
    include: &[Option<usize>],
) -> Result<Vec<(CopyKey, CopyValue)>, usize> {
    #[cfg(verus_keep_ghost)]
    proof_decl! {
        let ghost src = src_model(n);
    }
    #[cfg(verus_keep_ghost)]
    proof_decl! {
        let ghost in_ex = in_exclude_model(excluded@);
    }
    #[cfg(verus_keep_ghost)]
    proof! {
        lemma_src_model(n);
    }

    // The target dict, as it is.
    let mut out: Vec<(CopyKey, CopyValue)> = Vec::with_capacity(tgt_src.len());
    let mut i: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            i <= tgt_src@.len(),
            out@ == tgt_model(tgt_src@).take(i as int),
        decreases tgt_src.len() - i,
    ))]
    while i < tgt_src.len() {
        let key = match tgt_src[i] {
            Some(j) => CopyKey::Source(j),
            None => CopyKey::TargetOnly(i),
        };
        out.push((key, CopyValue::Target(i)));
        #[cfg(verus_keep_ghost)]
        proof! {
            assert(out@ =~= tgt_model(tgt_src@).take(i + 1));
        }
        i += 1;
    }
    #[cfg(verus_keep_ghost)]
    proof! {
        let t = tgt_model(tgt_src@);
        assert(out@ =~= t);
        assert forall|a: int, b: int| 0 <= a < t.len() && 0 <= b < t.len() && a != b
            implies (#[trigger] t[a]).0 != (#[trigger] t[b]).0
        by {
            if tgt_src@[a].is_some() {
                assert(tgt_src@[a] != tgt_src@[b]);
            }
        };
        assert forall|a: int| 0 <= a < t.len() implies key_ok((#[trigger] t[a]).0, n as nat) by {
            if tgt_src@[a].is_some() {
                assert((tgt_src@[a].unwrap() as int) < n);
            }
        };
    }
    let (mut has, mut pos) = index_entries(&out, n);

    // `if copy_directive.copy_all: for element in src_elements: ...`
    #[cfg(verus_keep_ghost)]
    proof_decl! {
        let ghost t0 = out@;
    }
    if copy_all {
        let mut j: usize = 0;
        #[cfg_attr(verus_keep_ghost, verus_spec(
            invariant
                j <= n,
                out@ == py_copy_all(t0, src, j as nat),
                t0 == tgt_model(tgt_src@),
                out_wf(out@, n as nat),
                index_ok(out@, has@, pos@, n as nat),
                src == src_model(n),
                keys_unique(src),
                forall|s: int| 0 <= s < n ==> #[trigger] dict_get(src, CopyKey::Source(s as usize)) == CopyValue::Source(s as usize),
            decreases n - j,
        ))]
        while j < n {
            #[cfg(verus_keep_ghost)]
            proof! {
                assert(src[j as int].0 == CopyKey::Source(j));
            }
            set_source(&mut out, &mut has, &mut pos, j);
            j += 1;
        }
    }

    // `if copy_directive.exclude: for element in src_elements: if element in exclude:
    // del tgt_elements[element]`: the first excluded key the target lacks raises.
    #[cfg(verus_keep_ghost)]
    proof_decl! {
        let ghost t1 = out@;
    }
    #[cfg(verus_keep_ghost)]
    proof! {
        assert(kept_after(excluded@, 0) =~= |e: (CopyKey, CopyValue)| true);
        lemma_filter_all(t1);
    }
    let mut j: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            j <= n,
            out@ == t1,
            t1 == (if copy_all { py_copy_all(tgt_model(tgt_src@), src, n as nat) } else { tgt_model(tgt_src@) }),
            src.len() == n,
            out_wf(t1, n as nat),
            index_ok(t1, has@, pos@, n as nat),
            src == src_model(n),
            in_ex == in_exclude_model(excluded@),
            py_exclude(t1, src, in_ex, j as nat) == Ok::<Seq<(CopyKey, CopyValue)>, CopyKey>(
            seq_filter(t1, kept_after(excluded@, j as nat))),
        decreases n - j,
    ))]
    while j < n {
        #[cfg(verus_keep_ghost)]
        proof! {
            lemma_exclude_step(t1, excluded@, n, j);
        }
        if j < excluded.len() && excluded[j] && !has[j] {
            #[cfg(verus_keep_ghost)]
            proof! {
                lemma_exclude_err_sticks(t1, src, in_ex, (j + 1) as nat, n as nat, CopyKey::Source(j));
            }
            return Err(j);
        }
        j += 1;
    }

    // The deletions themselves, in one pass over the target.
    let mut kept: Vec<(CopyKey, CopyValue)> = Vec::with_capacity(out.len());
    let mut i: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            i <= out@.len(),
            out@ == t1,
            kept@ == seq_filter(t1.take(i as int), kept_after(excluded@, n as nat)),
        decreases out.len() - i,
    ))]
    while i < out.len() {
        let keep = match out[i].0 {
            CopyKey::Source(s) => !(s < n && s < excluded.len() && excluded[s]),
            _ => true,
        };
        #[cfg(verus_keep_ghost)]
        proof! {
                assert(t1.take(i + 1).drop_last() =~= t1.take(i as int));
            assert(keep == kept_after(excluded@, n as nat)(t1[i as int]));
        }
        if keep {
            kept.push(out[i]);
        }
        i += 1;
    }
    #[cfg(verus_keep_ghost)]
    proof! {
        let p = kept_after(excluded@, n as nat);
        assert(t1.take(t1.len() as int) =~= t1);
        lemma_filter_unique(t1, p);
        assert forall|a: int| 0 <= a < kept@.len() implies key_ok((#[trigger] kept@[a]).0, n as nat) by {
            lemma_filter_from(t1, p, a);
            let b = choose|b: int| 0 <= b < t1.len() && t1[b] == kept@[a];
            assert(key_ok(t1[b].0, n as nat));
        };
    }
    let mut out = kept;
    let (mut has, mut pos) = index_entries(&out, n);

    // `if copy_directive.exclude_all: ...`
    #[cfg(verus_keep_ghost)]
    proof_decl! {
        let ghost t2 = out@;
    }
    if exclude_all {
        #[cfg(verus_keep_ghost)]
        proof! {
            lemma_exclude_all_is_clear(t2);
        }
        out.clear();
        let (h, p) = index_entries(&out, n);
        has = h;
        pos = p;
    }

    // `if copy_directive.include: for element in copy_directive.include:
    // if element in src_elements: tgt_elements[element] = src_elements[element]`.
    #[cfg(verus_keep_ghost)]
    proof_decl! {
        let ghost t3 = out@;
    }
    #[cfg(verus_keep_ghost)]
    proof_decl! {
        let ghost inc = include_model(include@);
    }
    let mut m: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            m <= include@.len(),
            out@ == py_include(t3, src, inc, m as nat),
            out_wf(out@, n as nat),
            index_ok(out@, has@, pos@, n as nat),
            src == src_model(n),
            inc == include_model(include@),
            forall|s: int| 0 <= s < n ==> #[trigger] dict_get(src, CopyKey::Source(s as usize)) == CopyValue::Source(s as usize),
            forall|k: CopyKey| #[trigger] dict_has(src, k) <==> match k {
            CopyKey::Source(s) => (s as int) < n,
            _ => false,
            },
        decreases include.len() - m,
    ))]
    while m < include.len() {
        let entry = include[m];
        match entry {
            Some(j) if j < n => {
                set_source(&mut out, &mut has, &mut pos, j);
            }
            _ => {}
        }
        m += 1;
    }
    #[cfg(verus_keep_ghost)]
    proof! {
        assert(include_model(include@).len() == include@.len());
    }
    Ok(out)
}

/// `x in l`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == l@.contains(x),
))]
fn list_contains(l: &[usize], x: usize) -> bool {
    let mut i: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            i <= l@.len(),
            forall|k: int| 0 <= k < i ==> l@[k] != x,
        decreases l.len() - i,
    ))]
    while i < l.len() {
        if l[i] == x {
            return true;
        }
        i += 1;
    }
    false
}

/// The first index of `x` in `l`, if any.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        match res {
            Some(p) => (p as int) < l@.len() && l@[p as int] == x
                && forall|k: int| 0 <= k < p ==> l@[k] != x,
            None => !l@.contains(x),
        },
))]
fn list_position(l: &[usize], x: usize) -> Option<usize> {
    let mut i: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            i <= l@.len(),
            forall|k: int| 0 <= k < i ==> l@[k] != x,
        decreases l.len() - i,
    ))]
    while i < l.len() {
        if l[i] == x {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Upstream `SchemaMapper._copy_list` on interned elements: the caller gives
/// equal elements equal ids. `src` and `tgt` are the two lists, `exclude` and
/// `include` what iterating the directive's `exclude` and `include` yields.
///
/// Verified against `py_copy_list`, the transcription of upstream's loops: the
/// result is the target list upstream leaves, element for element.
///
/// Quadratic in the list sizes, as upstream's `in` and `list.remove` are; the
/// lists are a class's `slots`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res@ == py_copy_list(copy_all, exclude@, exclude_all, include@, src@, tgt@),
))]
pub fn copy_list(
    src: &[usize],
    tgt: Vec<usize>,
    copy_all: bool,
    exclude: &[usize],
    exclude_all: bool,
    include: &[usize],
) -> Vec<usize> {
    let mut out = tgt;
    #[cfg(verus_keep_ghost)]
    proof_decl! {
        let ghost t0 = out@;
    }
    if copy_all {
        let mut j: usize = 0;
        #[cfg_attr(verus_keep_ghost, verus_spec(
            invariant
                j <= src@.len(),
                out@ == py_list_copy_all(t0, src@, j as nat),
            decreases src.len() - j,
        ))]
        while j < src.len() {
            if !list_contains(out.as_slice(), src[j]) {
                out.push(src[j]);
            }
            j += 1;
        }
    }
    #[cfg(verus_keep_ghost)]
    proof_decl! {
        let ghost t1 = out@;
    }
    let mut j: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            j <= exclude@.len(),
            out@ == py_list_exclude(t1, exclude@, j as nat),
        decreases exclude.len() - j,
    ))]
    while j < exclude.len() {
        if let Some(p) = list_position(out.as_slice(), exclude[j]) {
            #[cfg(verus_keep_ghost)]
            proof! {
                assert(out@.contains(exclude@[j as int]));
                lemma_list_remove_first(out@, exclude@[j as int], p as int);
            }
            out.remove(p);
        }
        j += 1;
    }
    if exclude_all {
        out.clear();
    }
    #[cfg(verus_keep_ghost)]
    proof_decl! {
        let ghost t3 = out@;
    }
    let mut j: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            j <= include@.len(),
            out@ == py_list_include(t3, src@, include@, j as nat),
        decreases include.len() - j,
    ))]
    while j < include.len() {
        if list_contains(src, include[j]) && !list_contains(out.as_slice(), include[j]) {
            out.push(include[j]);
        }
        j += 1;
    }
    #[cfg(verus_keep_ghost)]
    proof! {
        if exclude_all {
            assert(t3 =~= Seq::<usize>::empty());
        }
    }
    out
}

/// Derive target slot cardinality and inlining attributes from `cast_collection_as`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == expected_slot_cardinality(cast),
        cast == None ==> (res.multivalued == None && res.inlined == None && res.inlined_as_list == None),
        cast == Some(CollectionCastKind::SingleValued) ==> (res.multivalued == Some(false) && res.inlined == None && res.inlined_as_list == None),
        cast == Some(CollectionCastKind::MultiValued) ==> (res.multivalued == Some(true) && res.inlined == Some(true) && res.inlined_as_list == None),
        cast == Some(CollectionCastKind::MultiValuedList) ==> (res.multivalued == Some(true) && res.inlined == None && res.inlined_as_list == Some(true)),
        cast == Some(CollectionCastKind::MultiValuedDict) ==> (res.multivalued == Some(true) && res.inlined == Some(true) && res.inlined_as_list == Some(false)),
))]
pub fn derive_slot_cardinality(cast: Option<CollectionCastKind>) -> DerivedCardinality {
    match cast {
        None => DerivedCardinality {
            multivalued: None,
            inlined: None,
            inlined_as_list: None,
        },
        Some(CollectionCastKind::SingleValued) => DerivedCardinality {
            multivalued: Some(false),
            inlined: None,
            inlined_as_list: None,
        },
        Some(CollectionCastKind::MultiValued) => DerivedCardinality {
            multivalued: Some(true),
            inlined: Some(true),
            inlined_as_list: None,
        },
        Some(CollectionCastKind::MultiValuedList) => DerivedCardinality {
            multivalued: Some(true),
            inlined: None,
            inlined_as_list: Some(true),
        },
        Some(CollectionCastKind::MultiValuedDict) => DerivedCardinality {
            multivalued: Some(true),
            inlined: Some(true),
            inlined_as_list: Some(false),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use CopyKey::{NotInSource, Source, TargetOnly};

    #[test]
    fn copy_all_keeps_target_positions_and_appends_new_keys() {
        // src = {a, b, c}; tgt = {x, b}: `tgt[k] = src[k]` keeps `b` in place with
        // the source's value and appends `a`, `c`.
        let out = copy_dict(3, &[None, Some(1)], true, &[false; 3], false, &[]).unwrap();
        assert_eq!(
            out,
            vec![
                (TargetOnly(0), CopyValue::Target(0)),
                (Source(1), CopyValue::Source(1)),
                (Source(0), CopyValue::Source(0)),
                (Source(2), CopyValue::Source(2)),
            ]
        );
    }

    #[test]
    fn exclude_of_an_absent_key_raises_on_the_first_in_source_order() {
        // Without `copy_all`, `del tgt[k]` raises for the first excluded source key
        // the target lacks: position 0 here, though position 2 is absent too.
        assert_eq!(
            copy_dict(3, &[Some(1)], false, &[true, true, true], false, &[]),
            Err(0)
        );
        assert_eq!(
            copy_dict(
                3,
                &[Some(0), Some(1)],
                false,
                &[true, true, true],
                false,
                &[]
            ),
            Err(2)
        );
    }

    #[test]
    fn exclude_removes_and_include_reinserts_at_the_end() {
        let out = copy_dict(
            3,
            &[],
            true,
            &[true, false, false],
            false,
            &[Some(0), None, Some(1), Some(0)],
        )
        .unwrap();
        assert_eq!(
            out,
            vec![
                (Source(1), CopyValue::Source(1)),
                (Source(2), CopyValue::Source(2)),
                (Source(0), CopyValue::Source(0)),
            ]
        );
    }

    #[test]
    fn exclude_all_clears_before_include() {
        let out = copy_dict(2, &[None, Some(0)], true, &[false; 2], true, &[Some(1)]).unwrap();
        assert_eq!(out, vec![(Source(1), CopyValue::Source(1))]);
        assert!(!out.iter().any(|(k, _)| *k == NotInSource));
    }

    #[test]
    fn copy_list_appends_removes_first_occurrence_and_includes() {
        // tgt = [5, 1, 5]; copy_all of [1, 2] appends 2; exclude [5] drops the
        // first 5 only; include [3, 2, 1] adds nothing: 3 is not in src.
        let out = copy_list(&[1, 2], vec![5, 1, 5], true, &[5], false, &[3, 2, 1]);
        assert_eq!(out, vec![1, 5, 2]);
        let out = copy_list(&[1, 2], vec![5], false, &[], true, &[2, 4, 2]);
        assert_eq!(out, vec![2]);
    }

    #[test]
    fn derive_slot_cardinality_all_variants() {
        assert_eq!(
            derive_slot_cardinality(None),
            DerivedCardinality {
                multivalued: None,
                inlined: None,
                inlined_as_list: None,
            }
        );
        assert_eq!(
            derive_slot_cardinality(Some(CollectionCastKind::SingleValued)),
            DerivedCardinality {
                multivalued: Some(false),
                inlined: None,
                inlined_as_list: None,
            }
        );
        assert_eq!(
            derive_slot_cardinality(Some(CollectionCastKind::MultiValued)),
            DerivedCardinality {
                multivalued: Some(true),
                inlined: Some(true),
                inlined_as_list: None,
            }
        );
        assert_eq!(
            derive_slot_cardinality(Some(CollectionCastKind::MultiValuedList)),
            DerivedCardinality {
                multivalued: Some(true),
                inlined: None,
                inlined_as_list: Some(true),
            }
        );
        assert_eq!(
            derive_slot_cardinality(Some(CollectionCastKind::MultiValuedDict)),
            DerivedCardinality {
                multivalued: Some(true),
                inlined: Some(true),
                inlined_as_list: Some(false),
            }
        );
    }
}
