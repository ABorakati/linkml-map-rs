//! Verified specification-inversion rules for `linkml-map-core::inference::inverter`.
//!
//! Each kernel is proved equal to a transcription of the part of
//! `inference/inverter.py` (`TransformationSpecificationInverter`) it ports,
//! written in the `verus_only!` block below with a citation:
//!
//! - [`decide_expr_inversion`] ports the `if sd.expr:` block of `invert_slot_derivation`.
//! - [`derive_inverted_cast`] ports the `cast_collection_as` block of `invert_slot_derivation`.
//! - [`invert_stringification_reversed`] ports `reversed = not reversed`.
//! - [`is_pv_source_count_invertible`] ports the `len(sources) > 1` check of
//!   `invert_enum_derivation`.
//! - [`swap_slot_pair`] and [`invert_mapping_pairs`] port the `name` / `populated_from`
//!   swap of every inverted derivation, and of each permissible value
//!   derivation in order.
//!
//! The Python values these rules read (truthiness of strings and lists,
//! `re.match`, schema lookups) are reduced to booleans and counts by core.

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// Collection cast kind for specification inversion: the
/// `cast_collection_as` the inverted slot derivation gets (`None` when
/// `invert_slot_derivation` leaves it unset).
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
    /// Non-word `expr` in non-strict mode: drop the slot derivation (`return None`).
    DropNonStrict,
    /// Non-word `expr` in strict mode: `raise NonInvertibleSpecificationError`.
    ErrorNonInvertible,
}

crate::verus_only! {
    // ── Transcriptions of `inference/inverter.py` ────────────────────────────

    /// Transcription of the `expr` block of `invert_slot_derivation`
    /// (`inference/inverter.py` L123-132):
    ///
    /// ```python
    /// populated_from = sd.populated_from
    /// if sd.expr:
    ///     if re.match(r"^\w+$", sd.expr):
    ///         populated_from = sd.expr
    ///     else:
    ///         if not self.strict:
    ///             return None
    ///         raise NonInvertibleSpecificationError(...)
    /// ```
    ///
    /// `expr_truthy` is `bool(sd.expr)`, `expr_is_word` whether
    /// `re.match(r"^\w+$", sd.expr)` matches, `strict` is `self.strict`.
    pub open spec fn invert_slot_derivation_expr(
        expr_truthy: bool,
        expr_is_word: bool,
        strict: bool,
    ) -> ExprInvertAction {
        if expr_truthy {
            if expr_is_word {
                ExprInvertAction::UseExprAsPopulatedFrom
            } else {
                if !strict {
                    ExprInvertAction::DropNonStrict
                } else {
                    ExprInvertAction::ErrorNonInvertible
                }
            }
        } else {
            ExprInvertAction::NoExpr
        }
    }

    /// Transcription of the collection block of `invert_slot_derivation`
    /// (`inference/inverter.py` L149-156), given that `source_slot` is set:
    ///
    /// ```python
    /// if source_slot and source_slot.multivalued:
    ///     if source_slot.inlined_as_list:
    ///         inverted_sd.cast_collection_as = CollectionType.MultiValuedList
    ///     elif source_slot.inlined and source_slot.range in self.source_schemaview.all_classes():
    ///         id_slot = self.source_schemaview.get_identifier_slot(source_slot.range, use_key=True)
    ///         if id_slot:
    ///             inverted_sd.cast_collection_as = CollectionType.MultiValuedDict
    ///             inverted_sd.dictionary_key = id_slot.name
    /// ```
    ///
    /// The flags are the truthiness of `multivalued`, `inlined_as_list` and
    /// `inlined`, whether the range names a class, and whether that class has
    /// an identifier (or key) slot. `None` means `cast_collection_as` stays
    /// unset.
    pub open spec fn invert_slot_derivation_cast(
        multivalued: bool,
        inlined_as_list: bool,
        inlined: bool,
        range_is_class: bool,
        has_id_slot: bool,
    ) -> InvertCastKind {
        if multivalued {
            if inlined_as_list {
                InvertCastKind::MultiValuedList
            } else if inlined && range_is_class {
                if has_id_slot {
                    InvertCastKind::MultiValuedDict
                } else {
                    InvertCastKind::None
                }
            } else {
                InvertCastKind::None
            }
        } else {
            InvertCastKind::None
        }
    }

    /// Python truthiness of an `Optional[bool]`.
    pub open spec fn py_truthy_opt_bool(b: Option<bool>) -> bool {
        b == Some(true)
    }

    /// Transcription of `invert_slot_derivation` L176-177 (`inference/inverter.py`):
    /// `inverted_sd.stringification.reversed = not inverted_sd.stringification.reversed`,
    /// on a copy whose `reversed` may be `None`.
    pub open spec fn invert_slot_derivation_reversed(reversed: Option<bool>) -> bool {
        !py_truthy_opt_bool(reversed)
    }

    /// Transcription of the check in `invert_enum_derivation`
    /// (`inference/inverter.py` L96-97), true when it does not raise:
    ///
    /// ```python
    /// sources = pv_deriv.populated_from or [pv_deriv.name]
    /// if len(sources) > 1:
    ///     raise NonInvertibleSpecificationError(...)
    /// ```
    ///
    /// `populated_from_len` is `len(pv_deriv.populated_from)`, 0 for `None`.
    pub open spec fn invert_enum_derivation_pv_ok(populated_from_len: nat) -> bool {
        let sources_len: nat = if populated_from_len != 0 { populated_from_len } else { 1 };
        !(sources_len > 1)
    }

    /// The `(name, populated_from)` of an inverted derivation, given the
    /// forward derivation's name and its source: upstream builds every
    /// inverse as `name=<source>, populated_from=<name>`:
    ///
    /// - `ClassDerivation(name=cd.populated_from if cd.populated_from else cd.name, populated_from=cd.name)` (L69)
    /// - `EnumDerivation(name=ed.populated_from if ed.populated_from else ed.name, populated_from=ed.name)` (L91)
    /// - `PermissibleValueDerivation(name=sources[0], populated_from=[pv_deriv.name])` (L104-108)
    /// - `SlotDerivation(name=populated_from, populated_from=sd.name)` (L137)
    pub open spec fn inverted_derivation(name: usize, source: usize) -> (usize, usize) {
        (source, name)
    }

    /// The permissible value derivations of `invert_enum_derivation`
    /// (`inference/inverter.py` L95-109), one per forward `(name, source)`
    /// pair, in order; core inserts them into the inverse's dict, a later
    /// one replacing an earlier one of the same name as upstream's dict does.
    pub open spec fn invert_enum_derivation_pvs(pairs: Seq<(usize, usize)>) -> Seq<(usize, usize)> {
        Seq::new(pairs.len(), |i: int| inverted_derivation(pairs[i].0, pairs[i].1))
    }

    /// Inverting twice gives back the forward pairs.
    pub proof fn lemma_invert_pvs_involution(pairs: Seq<(usize, usize)>)
        ensures
            invert_enum_derivation_pvs(invert_enum_derivation_pvs(pairs)) == pairs,
    {
        assert(invert_enum_derivation_pvs(invert_enum_derivation_pvs(pairs)) =~= pairs);
    }

    /// Loop invariant for `invert_mapping_pairs`.
    pub open spec fn flip_loop_inv(
        pairs: Seq<(usize, usize)>,
        out: Seq<(usize, usize)>,
        i: usize,
    ) -> bool {
        i <= pairs.len()
            && out.len() == i
            && forall|k: int| 0 <= k < i ==> (#[trigger] out[k]) == inverted_derivation(pairs[k].0, pairs[k].1)
    }

    // ── Distinguishing examples ──────────────────────────────────────────────

    /// Examples: non-strict mode drops a non-word expression rather than
    /// raising; an empty expression is not an expression; `reversed: None`
    /// inverts to `True`; an empty `populated_from` falls back to the name.
    pub proof fn lemma_inverter_examples()
        ensures
            invert_slot_derivation_expr(true, false, false) == ExprInvertAction::DropNonStrict,
            invert_slot_derivation_expr(true, false, true) == ExprInvertAction::ErrorNonInvertible,
            invert_slot_derivation_expr(false, false, true) == ExprInvertAction::NoExpr,
            invert_slot_derivation_reversed(None),
            !invert_slot_derivation_reversed(Some(true)),
            invert_enum_derivation_pv_ok(0),
            invert_enum_derivation_pv_ok(1),
            !invert_enum_derivation_pv_ok(2),
            // `inlined_as_list` wins over `inlined`; an inlined dict needs a
            // class range with an identifier.
            invert_slot_derivation_cast(true, true, true, true, true) == InvertCastKind::MultiValuedList,
            invert_slot_derivation_cast(true, false, true, false, true) == InvertCastKind::None,
            invert_slot_derivation_cast(true, false, true, true, false) == InvertCastKind::None,
            invert_slot_derivation_cast(false, true, true, true, true) == InvertCastKind::None,
    {
    }
}

/// The `cast_collection_as` of an inverted slot derivation, from the forward
/// source slot's `multivalued`, `inlined_as_list` and `inlined`, whether its
/// range names a class, and whether that class has an identifier slot.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == invert_slot_derivation_cast(
            multivalued, inlined_as_list, inlined, range_is_class, has_id_slot,
        ),
))]
// UPSTREAM: inference/inverter.py::TransformationSpecificationInverter.invert_slot_derivation
pub fn derive_inverted_cast(
    multivalued: bool,
    inlined_as_list: bool,
    inlined: bool,
    range_is_class: bool,
    has_id_slot: bool,
) -> InvertCastKind {
    if !multivalued {
        InvertCastKind::None
    } else if inlined_as_list {
        InvertCastKind::MultiValuedList
    } else if inlined && range_is_class && has_id_slot {
        InvertCastKind::MultiValuedDict
    } else {
        InvertCastKind::None
    }
}

/// The `(name, populated_from)` indices of an inverted derivation, from the
/// forward derivation's `(name, source)` indices.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == inverted_derivation(src, tgt),
))]
// UPSTREAM: inference/inverter.py::TransformationSpecificationInverter.invert_class_derivation
pub fn swap_slot_pair(src: usize, tgt: usize) -> (usize, usize) {
    (tgt, src)
}

/// Invert every forward `(name, source)` permissible value pair, in order,
/// without rejecting duplicates.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res@ == invert_enum_derivation_pvs(pairs@),
))]
// UPSTREAM: inference/inverter.py::TransformationSpecificationInverter.invert_enum_derivation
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
        assert(out@ =~= invert_enum_derivation_pvs(pairs@));
    }

    out
}

/// `not stringification.reversed`, with `None` counting as false.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == invert_slot_derivation_reversed(reversed),
))]
// UPSTREAM: inference/inverter.py::TransformationSpecificationInverter.invert_slot_derivation
pub fn invert_stringification_reversed(reversed: Option<bool>) -> bool {
    !reversed.unwrap_or(false)
}

/// How `invert_slot_derivation` treats `sd.expr`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == invert_slot_derivation_expr(has_expr, is_word, strict),
))]
// UPSTREAM: inference/inverter.py::TransformationSpecificationInverter.invert_slot_derivation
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

/// Whether a `PermissibleValueDerivation` whose `populated_from` has
/// `source_count` entries (0 when unset) is invertible.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == invert_enum_derivation_pv_ok(source_count as nat),
))]
// UPSTREAM: inference/inverter.py::TransformationSpecificationInverter.invert_enum_derivation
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
                        let got = derive_inverted_cast(
                            multivalued,
                            inlined_as_list,
                            inlined,
                            has_id,
                            has_id,
                        );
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
