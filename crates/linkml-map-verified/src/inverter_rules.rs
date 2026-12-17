//! Verified specification-inversion rules for `linkml-map-core::inference::inverter`.
//!
//! Covers the pure inversion kernels used by `TransformationSpecificationInverter`:
//! - Collection cast derivation (`InvertCastKind`, `derive_inverted_cast`).
//! - Pair reversal (`invert_mapping_pairs`) with an involution proof.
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

    /// Pointwise pair flipping is an involution on every sequence.
    pub proof fn lemma_flip_pairs_involution(pairs: Seq<(usize, usize)>)
        ensures
            spec_flip_pairs(spec_flip_pairs(pairs)) == pairs,
    {
        assert(spec_flip_pairs(spec_flip_pairs(pairs)) =~= pairs);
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
