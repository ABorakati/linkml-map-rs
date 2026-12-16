//! Verified `copy_directive` and `cast_collection_as` schema-derivation rules for
//! `linkml-map-core::inference::schema_mapper`.

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// Boolean flags of a `CopyDirective` (`copy_all` and `exclude_all`).
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct CopyDirectiveFlags {
    pub copy_all: bool,
    pub exclude_all: bool,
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
    /// Whether `idx` appears in `s[0..limit]`.
    pub open spec fn slice_contains_prefix(s: Seq<usize>, limit: int, idx: int) -> bool {
        exists|j: int| 0 <= j < limit && j < s.len() && (#[trigger] s[j]) as int == idx
    }

    /// Whether `idx` appears anywhere in `s`.
    pub open spec fn slice_contains(s: Seq<usize>, idx: int) -> bool {
        slice_contains_prefix(s, s.len() as int, idx)
    }

    /// Element state after phase 1 (`copy_all`).
    pub open spec fn after_copy_elem(initial: bool, copy_all: bool) -> bool {
        if copy_all { true } else { initial }
    }

    /// Element state after phase 2 (`exclude`).
    pub open spec fn after_exclude_elem(
        initial: bool,
        idx: int,
        copy_all: bool,
        exclude: Seq<usize>,
    ) -> bool {
        if slice_contains(exclude, idx) { false } else { after_copy_elem(initial, copy_all) }
    }

    /// Element state after phase 3 (`exclude_all`).
    pub open spec fn after_exclude_all_elem(
        initial: bool,
        idx: int,
        copy_all: bool,
        exclude: Seq<usize>,
        exclude_all: bool,
    ) -> bool {
        if exclude_all { false } else { after_exclude_elem(initial, idx, copy_all, exclude) }
    }

    /// Closed-form specification of the 4-phase `copy_directive` membership rule:
    /// `copy_all` -> `exclude` -> `exclude_all` -> `include`.
    pub open spec fn expected_present_elem(
        initial: bool,
        idx: int,
        copy_all: bool,
        exclude: Seq<usize>,
        exclude_all: bool,
        include: Seq<usize>,
    ) -> bool {
        if slice_contains(include, idx) {
            true
        } else {
            after_exclude_all_elem(initial, idx, copy_all, exclude, exclude_all)
        }
    }

    pub open spec fn phase1_inv(init: Seq<bool>, cur: Seq<bool>, n: usize, i: usize) -> bool {
        n == init.len()
            && cur.len() == n
            && i <= n
            && forall|k: int| 0 <= k < i ==> cur[k] == true
    }

    pub open spec fn phase2_inv(
        init: Seq<bool>,
        cur: Seq<bool>,
        copy_all: bool,
        exclude: Seq<usize>,
        n: usize,
        j: usize,
    ) -> bool {
        n == init.len()
            && cur.len() == n
            && j <= exclude.len()
            && forall|k: int| 0 <= k < n ==>
                (#[trigger] cur[k]) == (if slice_contains_prefix(exclude, j as int, k) {
                    false
                } else {
                    after_copy_elem(init[k], copy_all)
                })
    }

    pub open spec fn phase3_inv(init: Seq<bool>, cur: Seq<bool>, n: usize, i: usize) -> bool {
        n == init.len()
            && cur.len() == n
            && i <= n
            && forall|k: int| 0 <= k < i ==> cur[k] == false
    }

    pub open spec fn phase4_inv(
        init: Seq<bool>,
        cur: Seq<bool>,
        copy_all: bool,
        exclude: Seq<usize>,
        exclude_all: bool,
        include: Seq<usize>,
        n: usize,
        m: usize,
    ) -> bool {
        n == init.len()
            && cur.len() == n
            && m <= include.len()
            && forall|k: int| 0 <= k < n ==>
                (#[trigger] cur[k]) == (if slice_contains_prefix(include, m as int, k) {
                    true
                } else {
                    after_exclude_all_elem(init[k], k, copy_all, exclude, exclude_all)
                })
    }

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

    /// Totality, determinism, and cardinality soundness of `expected_slot_cardinality`.
    pub proof fn lemma_slot_cardinality_soundness(cast: Option<CollectionCastKind>)
        ensures
            expected_slot_cardinality(cast) == expected_slot_cardinality(cast),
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
}

/// Dual-compilation in-place vector element update (uses `vstd`'s `Vec::set` under Verus
/// and standard indexing under `cargo`).
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires idx < old(v).len(),
    ensures
        final(v).len() == old(v).len(),
        final(v)@ == old(v)@.update(idx as int, val),
))]
fn set_bool(v: &mut Vec<bool>, idx: usize, val: bool) {
    #[cfg(verus_keep_ghost)]
    v.set(idx, val);
    #[cfg(not(verus_keep_ghost))]
    {
        v[idx] = val;
    }
}

/// Apply a `CopyDirective`'s 4-phase membership rule in-place:
/// `copy_all` -> `exclude` -> `exclude_all` -> `include`.
///
/// Out-of-bounds indices in `exclude` or `include` are ignored without panicking.
#[cfg_attr(verus_keep_ghost, verus_spec(
    ensures
        // 1. Length preservation
        final(present)@.len() == old(present)@.len(),
        // 2. Exact element-wise characterization
        forall|k: int| 0 <= k < final(present)@.len() ==>
            (#[trigger] final(present)@[k]) == expected_present_elem(
                old(present)@[k], k, copy_all, exclude@, exclude_all, include@,
            ),
        // 3. `exclude_all` with empty `include` clears every element to `false`
        (exclude_all && include@.len() == 0) ==>
            forall|k: int| 0 <= k < final(present)@.len() ==> !final(present)@[k],
        // 4. Every valid index in `include` ends up `true`
        forall|j: int| 0 <= j < include@.len() && ((#[trigger] include@[j]) as int) < final(present)@.len() ==>
            final(present)@[include@[j] as int] == true,
        // 5. Every valid index in `exclude` not re-included by `include` ends up `false`
        forall|j: int|
            0 <= j < exclude@.len()
                && ((#[trigger] exclude@[j]) as int) < final(present)@.len()
                && !slice_contains(include@, exclude@[j] as int)
            ==> final(present)@[exclude@[j] as int] == false,
))]
pub fn apply_copy_directive(
    present: &mut Vec<bool>,
    copy_all: bool,
    exclude: &[usize],
    exclude_all: bool,
    include: &[usize],
) {
    let n = present.len();

    // Phase 1: copy_all
    if copy_all {
        let mut i: usize = 0;
        while i < n {
            #[cfg(verus_keep_ghost)]
            invariant([phase1_inv(old(present).view(), present.view(), n, i)]);
            #[cfg(verus_keep_ghost)]
            decreases(n - i);

            set_bool(present, i, true);
            i += 1;
        }
    }

    // Phase 2: exclude
    let mut j: usize = 0;
    while j < exclude.len() {
        #[cfg(verus_keep_ghost)]
        invariant([phase2_inv(
            old(present).view(),
            present.view(),
            copy_all,
            exclude.view(),
            n,
            j,
        )]);
        #[cfg(verus_keep_ghost)]
        decreases(exclude.len() - j);

        let idx = exclude[j];
        if idx < n {
            set_bool(present, idx, false);
        }
        j += 1;
    }

    // Phase 3: exclude_all
    if exclude_all {
        let mut i: usize = 0;
        while i < n {
            #[cfg(verus_keep_ghost)]
            invariant([phase3_inv(old(present).view(), present.view(), n, i)]);
            #[cfg(verus_keep_ghost)]
            decreases(n - i);

            set_bool(present, i, false);
            i += 1;
        }
    }

    // Phase 4: include
    let mut m: usize = 0;
    while m < include.len() {
        #[cfg(verus_keep_ghost)]
        invariant([phase4_inv(
            old(present).view(),
            present.view(),
            copy_all,
            exclude.view(),
            exclude_all,
            include.view(),
            n,
            m,
        )]);
        #[cfg(verus_keep_ghost)]
        decreases(include.len() - m);

        let idx = include[m];
        if idx < n {
            set_bool(present, idx, true);
        }
        m += 1;
    }

    #[cfg(verus_keep_ghost)]
    proof! {
        assert forall|j: int|
            0 <= j < include@.len() && ((#[trigger] include@[j]) as int) < present@.len()
            implies present@[include@[j] as int] == true
        by {
            let k = include@[j] as int;
            assert(slice_contains_prefix(include@, include@.len() as int, k));
        };
        assert forall|j: int|
            0 <= j < exclude@.len()
                && ((#[trigger] exclude@[j]) as int) < present@.len()
                && !slice_contains(include@, exclude@[j] as int)
            implies present@[exclude@[j] as int] == false
        by {
            let k = exclude@[j] as int;
            assert(slice_contains_prefix(exclude@, exclude@.len() as int, k));
        };
    }
}

/// Strict variant of [`apply_copy_directive`] matching upstream `SchemaMapper._copy_dict`:
/// excluding a valid index that is not currently present returns `Err(idx)` (mirroring
/// Python's `del tgt_elements[element]` raising `KeyError`).
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        final(present)@.len() == old(present)@.len(),
        match res {
            Ok(()) =>
                (forall|k: int| 0 <= k < final(present)@.len() ==>
                    (#[trigger] final(present)@[k]) == expected_present_elem(
                        old(present)@[k], k, flags.copy_all, exclude@, flags.exclude_all, include@,
                    ))
                && ((flags.exclude_all && include@.len() == 0) ==>
                    forall|k: int| 0 <= k < final(present)@.len() ==> !final(present)@[k])
                && (forall|j: int|
                    0 <= j < include@.len() && ((#[trigger] include@[j]) as int) < final(present)@.len()
                    ==> final(present)@[include@[j] as int] == true)
                && (forall|j: int|
                    0 <= j < exclude@.len()
                        && ((#[trigger] exclude@[j]) as int) < final(present)@.len()
                        && !slice_contains(include@, exclude@[j] as int)
                    ==> final(present)@[exclude@[j] as int] == false),
            Err(idx) =>
                (idx as int) < final(present)@.len()
                && slice_contains(exclude@, idx as int)
                && !final(present)@[idx as int],
        },
))]
pub fn apply_copy_directive_strict(
    present: &mut Vec<bool>,
    flags: CopyDirectiveFlags,
    exclude: &[usize],
    include: &[usize],
) -> Result<(), usize> {
    let n = present.len();

    // Phase 1: copy_all
    if flags.copy_all {
        let mut i: usize = 0;
        while i < n {
            #[cfg(verus_keep_ghost)]
            invariant([phase1_inv(old(present).view(), present.view(), n, i)]);
            #[cfg(verus_keep_ghost)]
            decreases(n - i);

            set_bool(present, i, true);
            i += 1;
        }
    }

    // Phase 2: strict exclude (returns Err(idx) if not present)
    let mut j: usize = 0;
    while j < exclude.len() {
        #[cfg(verus_keep_ghost)]
        invariant([phase2_inv(
            old(present).view(),
            present.view(),
            flags.copy_all,
            exclude.view(),
            n,
            j,
        )]);
        #[cfg(verus_keep_ghost)]
        decreases(exclude.len() - j);

        let idx = exclude[j];
        if idx < n {
            if !present[idx] {
                #[cfg(verus_keep_ghost)]
                proof! {
                    assert(exclude@[j as int] == idx);
                    assert(slice_contains(exclude@, idx as int));
                }
                return Err(idx);
            }
            set_bool(present, idx, false);
        }
        j += 1;
    }

    // Phase 3: exclude_all
    if flags.exclude_all {
        let mut i: usize = 0;
        while i < n {
            #[cfg(verus_keep_ghost)]
            invariant([phase3_inv(old(present).view(), present.view(), n, i)]);
            #[cfg(verus_keep_ghost)]
            decreases(n - i);

            set_bool(present, i, false);
            i += 1;
        }
    }

    // Phase 4: include
    let mut m: usize = 0;
    while m < include.len() {
        #[cfg(verus_keep_ghost)]
        invariant([phase4_inv(
            old(present).view(),
            present.view(),
            flags.copy_all,
            exclude.view(),
            flags.exclude_all,
            include.view(),
            n,
            m,
        )]);
        #[cfg(verus_keep_ghost)]
        decreases(include.len() - m);

        let idx = include[m];
        if idx < n {
            set_bool(present, idx, true);
        }
        m += 1;
    }

    #[cfg(verus_keep_ghost)]
    proof! {
        assert forall|j: int|
            0 <= j < include@.len() && ((#[trigger] include@[j]) as int) < present@.len()
            implies present@[include@[j] as int] == true
        by {
            let k = include@[j] as int;
            assert(slice_contains_prefix(include@, include@.len() as int, k));
        };
        assert forall|j: int|
            0 <= j < exclude@.len()
                && ((#[trigger] exclude@[j]) as int) < present@.len()
                && !slice_contains(include@, exclude@[j] as int)
            implies present@[exclude@[j] as int] == false
        by {
            let k = exclude@[j] as int;
            assert(slice_contains_prefix(exclude@, exclude@.len() as int, k));
        };
    }

    Ok(())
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

    #[test]
    fn copy_directive_copy_all_then_exclude_then_include() {
        let mut present = vec![false, false, false, false];
        apply_copy_directive(&mut present, true, &[1, 2], false, &[2]);
        assert_eq!(present, vec![true, false, true, true]);
    }

    #[test]
    fn copy_directive_exclude_all_with_empty_include_clears() {
        let mut present = vec![true, true, false, true];
        apply_copy_directive(&mut present, true, &[], true, &[]);
        assert_eq!(present, vec![false, false, false, false]);
    }

    #[test]
    fn copy_directive_exclude_all_then_include_re_enables() {
        let mut present = vec![true, true, true];
        apply_copy_directive(&mut present, false, &[], true, &[0, 2, 99]);
        assert_eq!(present, vec![true, false, true]);
    }

    #[test]
    fn copy_directive_strict_errors_on_absent_exclude() {
        let mut present = vec![false, true, false];
        let flags = CopyDirectiveFlags {
            copy_all: false,
            exclude_all: false,
        };
        assert_eq!(
            apply_copy_directive_strict(&mut present, flags, &[1, 0], &[]),
            Err(0)
        );
    }

    #[test]
    fn copy_directive_strict_succeeds_after_copy_all() {
        let mut present = vec![false, false, false];
        let flags = CopyDirectiveFlags {
            copy_all: true,
            exclude_all: false,
        };
        assert_eq!(
            apply_copy_directive_strict(&mut present, flags, &[1], &[1]),
            Ok(())
        );
        assert_eq!(present, vec![true, true, true]);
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
