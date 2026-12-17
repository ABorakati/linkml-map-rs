//! Verified specification-inversion rules for `linkml-map-core::inference::inverter`.
//!
//! Covers the pure inversion kernels used by `TransformationSpecificationInverter`:
//! - Collection cast classification and inversion (`InvertCastKind`,
//!   `invert_collection_cast`, `derive_inverted_cast`) with involution proofs.
//! - Bijective and general pair reversal (`invert_bijective_pairs`, `invert_mapping_pairs`)
//!   with duplicate-value detection and involution proofs.
//! - Slot/class/enum `(src, tgt)` pair swap (`swap_slot_pair`) with involution proof.
//! - Expression invertibility decision (`decide_expr_inversion`), stringification
//!   reversal toggle (`invert_stringification_reversed`), and permissible-value
//!   source cardinality check (`is_pv_source_count_invertible`).

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// Collection cast kind for specification inversion, mirroring
/// `Option<linkml_map_core::datamodel::CollectionType>`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum InvertCastKind {
    /// No collection cast (`None`).
    None,
    /// `CollectionType::SingleValued`.
    SingleValued,
    /// `CollectionType::MultiValued`.
    MultiValued,
    /// `CollectionType::MultiValuedList`.
    MultiValuedList,
    /// `CollectionType::MultiValuedDict`.
    MultiValuedDict,
}

/// Decision for inverting a `SlotDerivation::expr` field in strict vs non-strict mode.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ExprInvertAction {
    /// No truthy `expr` was present; fall back to `populated_from` / `name`.
    NoExpr,
    /// `expr` is a bare word identifier and becomes the inverted slot's source.
    UseExprAsPopulatedFrom,
    /// Non-word `expr` in non-strict mode: drop the slot derivation (`Ok(None)`).
    DropNonStrict,
    /// Non-word `expr` in strict mode: fail with `Error::NonInvertible`.
    ErrorNonInvertible,
}

crate::verus_only! {
    /// Algebraic inversion of a collection cast kind.
    ///
    /// Pairs dual casts (`SingleValued <-> MultiValued`, `MultiValuedList <-> MultiValuedDict`)
    /// and leaves `None` fixed, forming an involution across all variants.
    pub open spec fn spec_invert_collection_cast(cast: InvertCastKind) -> InvertCastKind {
        match cast {
            InvertCastKind::None => InvertCastKind::None,
            InvertCastKind::SingleValued => InvertCastKind::MultiValued,
            InvertCastKind::MultiValued => InvertCastKind::SingleValued,
            InvertCastKind::MultiValuedList => InvertCastKind::MultiValuedDict,
            InvertCastKind::MultiValuedDict => InvertCastKind::MultiValuedList,
        }
    }

    /// Involution proof: inverting any `InvertCastKind` twice yields the original variant.
    pub proof fn lemma_invert_collection_cast_involution(cast: InvertCastKind)
        ensures
            spec_invert_collection_cast(spec_invert_collection_cast(cast)) == cast,
    {}

    /// Closed-form specification of `derive_inverted_cast` matching upstream
    /// `TransformationSpecificationInverter.invert_slot_derivation`.
    pub open spec fn spec_derive_inverted_cast(
        multivalued: bool,
        inlined_as_list: bool,
        inlined: bool,
        has_range_id_slot: bool,
    ) -> InvertCastKind {
        if !multivalued {
            InvertCastKind::None
        } else if inlined_as_list {
            InvertCastKind::MultiValuedList
        } else if inlined && has_range_id_slot {
            InvertCastKind::MultiValuedDict
        } else {
            InvertCastKind::None
        }
    }

    /// Soundness of `spec_derive_inverted_cast`.
    pub proof fn lemma_derive_inverted_cast_soundness(
        multivalued: bool,
        inlined_as_list: bool,
        inlined: bool,
        has_range_id_slot: bool,
    )
        ensures
            !multivalued
                ==> spec_derive_inverted_cast(
                    multivalued, inlined_as_list, inlined, has_range_id_slot,
                ) == InvertCastKind::None,
            (spec_derive_inverted_cast(
                multivalued, inlined_as_list, inlined, has_range_id_slot,
            ) == InvertCastKind::MultiValuedList)
                <==> (multivalued && inlined_as_list),
            (spec_derive_inverted_cast(
                multivalued, inlined_as_list, inlined, has_range_id_slot,
            ) == InvertCastKind::MultiValuedDict)
                <==> (multivalued && !inlined_as_list && inlined && has_range_id_slot),
            spec_derive_inverted_cast(
                multivalued, inlined_as_list, inlined, has_range_id_slot,
            ) != InvertCastKind::SingleValued,
            spec_derive_inverted_cast(
                multivalued, inlined_as_list, inlined, has_range_id_slot,
            ) != InvertCastKind::MultiValued,
    {}

    /// Swap a `(src, tgt)` index pair to `(tgt, src)`.
    pub open spec fn spec_swap_slot_pair(src: usize, tgt: usize) -> (usize, usize) {
        (tgt, src)
    }

    /// Involution proof for `spec_swap_slot_pair`.
    pub proof fn lemma_swap_slot_pair_involution(src: usize, tgt: usize)
        ensures
            ({
                let swapped = spec_swap_slot_pair(src, tgt);
                spec_swap_slot_pair(swapped.0, swapped.1) == (src, tgt)
            }),
    {}

    /// Pointwise flip of a sequence of `(k, v)` pairs to `(v, k)`.
    pub open spec fn spec_flip_pairs(pairs: Seq<(usize, usize)>) -> Seq<(usize, usize)> {
        Seq::new(pairs.len(), |i: int| (pairs[i].1, pairs[i].0))
    }

    /// All values (second components) in `pairs[0..limit]` are pairwise distinct.
    pub open spec fn spec_prefix_values_distinct(
        pairs: Seq<(usize, usize)>,
        limit: int,
    ) -> bool {
        forall|a: int, b: int|
            0 <= a < b < limit && b < pairs.len()
                ==> (#[trigger] pairs[a]).1 != (#[trigger] pairs[b]).1
    }

    /// Injectivity: all values (second components) in `pairs` are pairwise distinct.
    pub open spec fn spec_values_distinct(pairs: Seq<(usize, usize)>) -> bool {
        spec_prefix_values_distinct(pairs, pairs.len() as int)
    }

    /// Functionality: all keys (first components) in `pairs` are pairwise distinct.
    pub open spec fn spec_keys_distinct(pairs: Seq<(usize, usize)>) -> bool {
        forall|a: int, b: int|
            0 <= a < b < pairs.len()
                ==> (#[trigger] pairs[a]).0 != (#[trigger] pairs[b]).0
    }

    /// Bijectivity: both keys and values are pairwise distinct.
    pub open spec fn spec_is_bijective(pairs: Seq<(usize, usize)>) -> bool {
        spec_keys_distinct(pairs) && spec_values_distinct(pairs)
    }

    /// Pointwise pair flipping is an involution on every sequence.
    pub proof fn lemma_flip_pairs_involution(pairs: Seq<(usize, usize)>)
        ensures
            spec_flip_pairs(spec_flip_pairs(pairs)) == pairs,
    {
        assert(spec_flip_pairs(spec_flip_pairs(pairs)) =~= pairs);
    }

    /// Flipping a bijective pair sequence preserves bijectivity (in particular, the
    /// flipped sequence is injective so a second `invert_bijective_pairs` succeeds).
    pub proof fn lemma_flip_pairs_preserves_bijective(pairs: Seq<(usize, usize)>)
        requires
            spec_is_bijective(pairs),
        ensures
            spec_is_bijective(spec_flip_pairs(pairs)),
            spec_values_distinct(spec_flip_pairs(pairs)),
            spec_flip_pairs(spec_flip_pairs(pairs)) == pairs,
    {
        let flipped = spec_flip_pairs(pairs);
        assert forall|a: int, b: int|
            0 <= a < b < flipped.len()
            implies (#[trigger] flipped[a]).0 != (#[trigger] flipped[b]).0
        by {
            assert(flipped[a].0 == pairs[a].1);
            assert(flipped[b].0 == pairs[b].1);
        };
        assert forall|a: int, b: int|
            0 <= a < b < flipped.len()
            implies (#[trigger] flipped[a]).1 != (#[trigger] flipped[b]).1
        by {
            assert(flipped[a].1 == pairs[a].0);
            assert(flipped[b].1 == pairs[b].0);
        };
        assert(spec_flip_pairs(flipped) =~= pairs);
    }

    /// Loop invariant for `invert_mapping_pairs`.
    pub open spec fn flip_loop_inv(
        pairs: Seq<(usize, usize)>,
        out: Seq<(usize, usize)>,
        i: usize,
    ) -> bool {
        i <= pairs.len()
            && out.len() == i
            && forall|k: int| 0 <= k < i ==> (#[trigger] out[k]) == (pairs[k].1, pairs[k].0)
    }

    /// Loop invariant for `invert_bijective_pairs` outer loop.
    pub open spec fn bijective_outer_inv(
        pairs: Seq<(usize, usize)>,
        out: Seq<(usize, usize)>,
        i: usize,
    ) -> bool {
        i <= pairs.len()
            && out.len() == i
            && spec_prefix_values_distinct(pairs, i as int)
            && forall|k: int| 0 <= k < i ==> (#[trigger] out[k]) == (pairs[k].1, pairs[k].0)
    }

    /// Loop invariant for `invert_bijective_pairs` inner duplicate-check loop.
    pub open spec fn bijective_inner_inv(
        pairs: Seq<(usize, usize)>,
        i: usize,
        k: usize,
    ) -> bool {
        i < pairs.len()
            && k <= i
            && forall|m: int| 0 <= m < k ==> (#[trigger] pairs[m]).1 != pairs[i as int].1
    }

    /// Closed-form specification of `invert_stringification_reversed`.
    pub open spec fn spec_invert_stringification_reversed(reversed: Option<bool>) -> bool {
        match reversed {
            Some(b) => !b,
            None => true,
        }
    }

    /// Involution proof for `spec_invert_stringification_reversed` on explicit booleans.
    pub proof fn lemma_invert_stringification_reversed_involution(b: bool)
        ensures
            spec_invert_stringification_reversed(
                Some(spec_invert_stringification_reversed(Some(b))),
            ) == b,
    {}

    /// Closed-form specification of `decide_expr_inversion`.
    pub open spec fn spec_decide_expr_inversion(
        has_expr: bool,
        is_word: bool,
        strict: bool,
    ) -> ExprInvertAction {
        if !has_expr {
            ExprInvertAction::NoExpr
        } else if is_word {
            ExprInvertAction::UseExprAsPopulatedFrom
        } else if !strict {
            ExprInvertAction::DropNonStrict
        } else {
            ExprInvertAction::ErrorNonInvertible
        }
    }

    /// Soundness of `spec_decide_expr_inversion`.
    pub proof fn lemma_decide_expr_inversion_soundness(
        has_expr: bool,
        is_word: bool,
        strict: bool,
    )
        ensures
            (spec_decide_expr_inversion(has_expr, is_word, strict) == ExprInvertAction::NoExpr)
                <==> !has_expr,
            (spec_decide_expr_inversion(has_expr, is_word, strict)
                == ExprInvertAction::UseExprAsPopulatedFrom)
                <==> (has_expr && is_word),
            (spec_decide_expr_inversion(has_expr, is_word, strict)
                == ExprInvertAction::DropNonStrict)
                <==> (has_expr && !is_word && !strict),
            (spec_decide_expr_inversion(has_expr, is_word, strict)
                == ExprInvertAction::ErrorNonInvertible)
                <==> (has_expr && !is_word && strict),
    {}

    /// A `PermissibleValueDerivation` is invertible iff it has at most one source value
    /// (0 defaults to `name`; 1 is a one-to-one mapping; >= 2 is many-to-one).
    pub open spec fn spec_is_pv_source_count_invertible(source_count: usize) -> bool {
        source_count <= 1
    }
}

/// Invert a collection cast kind (`SingleValued <-> MultiValued`,
/// `MultiValuedList <-> MultiValuedDict`, `None -> None`).
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_invert_collection_cast(cast),
        spec_invert_collection_cast(res) == cast,
))]
pub fn invert_collection_cast(cast: InvertCastKind) -> InvertCastKind {
    match cast {
        InvertCastKind::None => InvertCastKind::None,
        InvertCastKind::SingleValued => InvertCastKind::MultiValued,
        InvertCastKind::MultiValued => InvertCastKind::SingleValued,
        InvertCastKind::MultiValuedList => InvertCastKind::MultiValuedDict,
        InvertCastKind::MultiValuedDict => InvertCastKind::MultiValuedList,
    }
}

/// Derive the `cast_collection_as` setting for an inverted slot derivation from the
/// forward source slot's schema attributes (`multivalued`, `inlined_as_list`, `inlined`,
/// and whether its range class has an identifier slot).
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_derive_inverted_cast(multivalued, inlined_as_list, inlined, has_range_id_slot),
        !multivalued ==> res == InvertCastKind::None,
        (res == InvertCastKind::MultiValuedList) <==> (multivalued && inlined_as_list),
        (res == InvertCastKind::MultiValuedDict)
            <==> (multivalued && !inlined_as_list && inlined && has_range_id_slot),
))]
pub fn derive_inverted_cast(
    multivalued: bool,
    inlined_as_list: bool,
    inlined: bool,
    has_range_id_slot: bool,
) -> InvertCastKind {
    if !multivalued {
        InvertCastKind::None
    } else if inlined_as_list {
        InvertCastKind::MultiValuedList
    } else if inlined && has_range_id_slot {
        InvertCastKind::MultiValuedDict
    } else {
        InvertCastKind::None
    }
}

/// Swap a `(src, tgt)` slot/class/enum identifier index pair into `(tgt, src)`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_swap_slot_pair(src, tgt),
        res.0 == tgt && res.1 == src,
        spec_swap_slot_pair(res.0, res.1) == (src, tgt),
))]
pub fn swap_slot_pair(src: usize, tgt: usize) -> (usize, usize) {
    (tgt, src)
}

/// Flip every `(k, v)` pair in `pairs` into `(v, k)` without rejecting duplicate values.
///
/// Matches upstream `invert_enum_derivation`, where each one-to-one
/// `PermissibleValueDerivation` is flipped in iteration order and inserted into the
/// target `IndexMap`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res@.len() == pairs@.len(),
        res@ == spec_flip_pairs(pairs@),
        forall|i: int| 0 <= i < pairs@.len() ==> (#[trigger] res@[i]) == (pairs@[i].1, pairs@[i].0),
        spec_flip_pairs(res@) == pairs@,
))]
pub fn invert_mapping_pairs(pairs: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    let mut i: usize = 0;
    while i < pairs.len() {
        #[cfg(verus_keep_ghost)]
        invariant([flip_loop_inv(pairs.view(), out.view(), i)]);
        #[cfg(verus_keep_ghost)]
        decreases(pairs.len() - i);

        let pair = pairs[i];
        out.push(swap_slot_pair(pair.0, pair.1));
        i += 1;
    }

    #[cfg(verus_keep_ghost)]
    proof! {
        assert(out@ =~= spec_flip_pairs(pairs@));
        lemma_flip_pairs_involution(pairs@);
    }

    out
}

/// Invert a slice of `(k, v)` pairs into `(v, k)`, rejecting non-injective inputs.
///
/// Returns `Err(dup_idx)` with the first index `dup_idx` whose value `pairs[dup_idx].1`
/// already appeared at some earlier index `prev < dup_idx`. On injective inputs returns
/// `Ok(out)` where every `out[i] == (pairs[i].1, pairs[i].0)`; when `pairs` is also
/// key-distinct (bijective), `out` is guaranteed to be injective and flipping again
/// recovers `pairs` exactly.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        match res {
            Ok(out) =>
                spec_values_distinct(pairs@)
                && out@.len() == pairs@.len()
                && out@ == spec_flip_pairs(pairs@)
                && (forall|i: int| 0 <= i < pairs@.len()
                    ==> (#[trigger] out@[i]) == (pairs@[i].1, pairs@[i].0))
                && (spec_keys_distinct(pairs@)
                    ==> (spec_values_distinct(out@) && spec_flip_pairs(out@) == pairs@)),
            Err(dup_idx) =>
                (dup_idx as int) < pairs@.len()
                && (exists|prev: int|
                    0 <= prev < (dup_idx as int)
                    && (#[trigger] pairs@[prev]).1 == pairs@[dup_idx as int].1)
                && !spec_values_distinct(pairs@),
        },
))]
pub fn invert_bijective_pairs(pairs: &[(usize, usize)]) -> Result<Vec<(usize, usize)>, usize> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    let mut i: usize = 0;
    while i < pairs.len() {
        #[cfg(verus_keep_ghost)]
        invariant([bijective_outer_inv(pairs.view(), out.view(), i)]);
        #[cfg(verus_keep_ghost)]
        decreases(pairs.len() - i);

        let mut k: usize = 0;
        while k < i {
            #[cfg(verus_keep_ghost)]
            invariant([bijective_inner_inv(pairs.view(), i, k)]);
            #[cfg(verus_keep_ghost)]
            decreases(i - k);

            if pairs[k].1 == pairs[i].1 {
                #[cfg(verus_keep_ghost)]
                proof! {
                    assert(0 <= (k as int) < (i as int) < pairs@.len());
                    assert(pairs@[k as int].1 == pairs@[i as int].1);
                }
                return Err(i);
            }
            k += 1;
        }

        let pair = pairs[i];
        out.push(swap_slot_pair(pair.0, pair.1));
        i += 1;
    }

    #[cfg(verus_keep_ghost)]
    proof! {
        assert(out@ =~= spec_flip_pairs(pairs@));
        if spec_keys_distinct(pairs@) {
            lemma_flip_pairs_preserves_bijective(pairs@);
        }
    }

    Ok(out)
}

/// Toggle `StringificationConfiguration::reversed` (`!reversed.unwrap_or(false)`).
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_invert_stringification_reversed(reversed),
        reversed == None ==> res == true,
        forall|b: bool| reversed == Some(b) ==> res == !b,
))]
pub fn invert_stringification_reversed(reversed: Option<bool>) -> bool {
    !reversed.unwrap_or(false)
}

/// Decide how to handle a `SlotDerivation::expr` during inversion.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_decide_expr_inversion(has_expr, is_word, strict),
        (res == ExprInvertAction::NoExpr) <==> !has_expr,
        (res == ExprInvertAction::UseExprAsPopulatedFrom) <==> (has_expr && is_word),
        (res == ExprInvertAction::DropNonStrict) <==> (has_expr && !is_word && !strict),
        (res == ExprInvertAction::ErrorNonInvertible) <==> (has_expr && !is_word && strict),
))]
pub fn decide_expr_inversion(has_expr: bool, is_word: bool, strict: bool) -> ExprInvertAction {
    if !has_expr {
        ExprInvertAction::NoExpr
    } else if is_word {
        ExprInvertAction::UseExprAsPopulatedFrom
    } else if !strict {
        ExprInvertAction::DropNonStrict
    } else {
        ExprInvertAction::ErrorNonInvertible
    }
}

/// Whether a `PermissibleValueDerivation` with `source_count` entries in `populated_from`
/// is invertible (at most one source value).
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_is_pv_source_count_invertible(source_count),
        res <==> source_count <= 1,
))]
pub fn is_pv_source_count_invertible(source_count: usize) -> bool {
    source_count <= 1
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_CASTS: [InvertCastKind; 5] = [
        InvertCastKind::None,
        InvertCastKind::SingleValued,
        InvertCastKind::MultiValued,
        InvertCastKind::MultiValuedList,
        InvertCastKind::MultiValuedDict,
    ];

    #[test]
    fn invert_collection_cast_is_involution() {
        for cast in ALL_CASTS {
            let inv = invert_collection_cast(cast);
            assert_eq!(invert_collection_cast(inv), cast);
        }
        assert_eq!(
            invert_collection_cast(InvertCastKind::None),
            InvertCastKind::None
        );
        assert_eq!(
            invert_collection_cast(InvertCastKind::SingleValued),
            InvertCastKind::MultiValued
        );
        assert_eq!(
            invert_collection_cast(InvertCastKind::MultiValuedList),
            InvertCastKind::MultiValuedDict
        );
    }

    #[test]
    fn derive_inverted_cast_truth_table() {
        for multivalued in [false, true] {
            for inlined_as_list in [false, true] {
                for inlined in [false, true] {
                    for has_id in [false, true] {
                        let got =
                            derive_inverted_cast(multivalued, inlined_as_list, inlined, has_id);
                        let expected = if !multivalued {
                            InvertCastKind::None
                        } else if inlined_as_list {
                            InvertCastKind::MultiValuedList
                        } else if inlined && has_id {
                            InvertCastKind::MultiValuedDict
                        } else {
                            InvertCastKind::None
                        };
                        assert_eq!(got, expected);
                    }
                }
            }
        }
    }

    #[test]
    fn swap_slot_pair_is_involution() {
        for (a, b) in [(0, 1), (1, 0), (42, 42), (7, 99)] {
            let (x, y) = swap_slot_pair(a, b);
            assert_eq!((x, y), (b, a));
            assert_eq!(swap_slot_pair(x, y), (a, b));
        }
    }

    #[test]
    fn invert_bijective_pairs_involution_and_duplicate_detection() {
        let pairs = [(0, 10), (1, 20), (2, 30)];
        let inv = invert_bijective_pairs(&pairs).unwrap();
        assert_eq!(inv, vec![(10, 0), (20, 1), (30, 2)]);
        let roundtrip = invert_bijective_pairs(&inv).unwrap();
        assert_eq!(roundtrip, pairs);

        let non_injective = [(0, 10), (1, 20), (2, 10)];
        assert_eq!(invert_bijective_pairs(&non_injective), Err(2));
    }

    #[test]
    fn invert_mapping_pairs_involution() {
        let pairs = [(0, 10), (1, 10), (2, 30)];
        let inv = invert_mapping_pairs(&pairs);
        assert_eq!(inv, vec![(10, 0), (10, 1), (30, 2)]);
        assert_eq!(invert_mapping_pairs(&inv), pairs);
    }

    #[test]
    fn stringification_reversed_involution() {
        assert!(invert_stringification_reversed(None));
        assert!(invert_stringification_reversed(Some(false)));
        assert!(!invert_stringification_reversed(Some(true)));
        for b in [false, true] {
            let once = invert_stringification_reversed(Some(b));
            assert_eq!(invert_stringification_reversed(Some(once)), b);
        }
    }

    #[test]
    fn expr_inversion_decisions() {
        assert_eq!(
            decide_expr_inversion(false, false, true),
            ExprInvertAction::NoExpr
        );
        assert_eq!(
            decide_expr_inversion(true, true, true),
            ExprInvertAction::UseExprAsPopulatedFrom
        );
        assert_eq!(
            decide_expr_inversion(true, false, false),
            ExprInvertAction::DropNonStrict
        );
        assert_eq!(
            decide_expr_inversion(true, false, true),
            ExprInvertAction::ErrorNonInvertible
        );
    }

    #[test]
    fn pv_source_count_check() {
        assert!(is_pv_source_count_invertible(0));
        assert!(is_pv_source_count_invertible(1));
        assert!(!is_pv_source_count_invertible(2));
        assert!(!is_pv_source_count_invertible(10));
    }
}
