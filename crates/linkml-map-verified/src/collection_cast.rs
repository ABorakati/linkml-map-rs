//! Verified collection reshape and cardinality-cast decision logic for `linkml-map-core::engine`.
//!
//! Covers the runtime decision tables for:
//! - `reshape_collection` (`dictionary_key` / `cast_collection_as: MultiValuedDict | MultiValuedList`)
//! - `coerce_cardinality` (`is_coerce_to_multivalued`, `is_coerce_to_singlevalued`,
//!   and `multivalued_to_single` without stringification).

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// Runtime structural shape of a `Value` relevant to collection reshape and cardinality casts.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ValueShape {
    /// `Value::Null`.
    Null,
    /// Any non-null, non-list, non-map/dict scalar (`Bool`, `Int`, `Float`, `Str`, etc.).
    Scalar,
    /// `Value::List` with 0 elements.
    ListEmpty,
    /// `Value::List` with exactly 1 element.
    ListSingle,
    /// `Value::List` with 2 or more elements.
    ListMulti,
    /// `Value::Map` or `Value::Dict`.
    Map,
}

/// Target collection cast declared on a `SlotDerivation::cast_collection_as`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CastTarget {
    /// No `cast_collection_as` specified.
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

/// Planned reshape/cast operation for a `(ValueShape, CastTarget, has_dict_key)` triple.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ReshapePlan {
    /// Leave the value unchanged.
    Keep,
    /// Convert a list of records into a keyed dict (`dictionary_key` or identifier slot).
    ListToDict,
    /// Convert a keyed dict/map into a list of records (`cast_collection_as: MultiValuedList`).
    DictToList,
    /// Wrap a non-null, non-list value into a multivalued collection.
    WrapInList,
    /// Unwrap a single-element list to its sole item (`SingleValued`).
    UnwrapSingle,
    /// Coerce an empty list to `Null` (`SingleValued`).
    NullFromEmptyList,
    /// Reject a multi-element list when coercing to `SingleValued`.
    ErrorMultiToSingle,
}

/// Planned action when coercing a value to `SingleValued` without stringification.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SingleCastAction {
    /// Leave non-list values unchanged.
    Keep,
    /// Coerce an empty list to `Null`.
    NullFromEmptyList,
    /// Unwrap a 1-element list to its sole item.
    UnwrapSingle,
    /// Reject a list with 2 or more items (`Error::Cardinality`).
    ErrorMultiToSingle,
}

/// Planned top-level action in `ObjectTransformer::coerce_cardinality`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CardinalityAction {
    /// Leave the value unchanged.
    Keep,
    /// Convert a non-null, non-list value into a multivalued collection.
    SingleToMultivalued,
    /// Convert a list into a single value.
    MultivaluedToSingle,
}

crate::verus_only! {
    pub open spec fn is_list(shape: ValueShape) -> bool {
        match shape {
            ValueShape::ListEmpty | ValueShape::ListSingle | ValueShape::ListMulti => true,
            ValueShape::Null | ValueShape::Scalar | ValueShape::Map => false,
        }
    }

    pub open spec fn is_wrappable_single(shape: ValueShape) -> bool {
        match shape {
            ValueShape::Scalar | ValueShape::Map => true,
            ValueShape::Null | ValueShape::ListEmpty | ValueShape::ListSingle | ValueShape::ListMulti => false,
        }
    }

    pub open spec fn spec_list_shape(len: usize) -> ValueShape {
        if len == 0 {
            ValueShape::ListEmpty
        } else if len == 1 {
            ValueShape::ListSingle
        } else {
            ValueShape::ListMulti
        }
    }

    pub open spec fn spec_needs_identifier_dict_key(
        has_explicit_dict_key: bool,
        cast: CastTarget,
    ) -> bool {
        !has_explicit_dict_key && cast == CastTarget::MultiValuedDict
    }

    pub open spec fn spec_plan_single_valued_cast(shape: ValueShape) -> SingleCastAction {
        match shape {
            ValueShape::ListEmpty => SingleCastAction::NullFromEmptyList,
            ValueShape::ListSingle => SingleCastAction::UnwrapSingle,
            ValueShape::ListMulti => SingleCastAction::ErrorMultiToSingle,
            ValueShape::Null | ValueShape::Scalar | ValueShape::Map => SingleCastAction::Keep,
        }
    }

    pub open spec fn spec_plan_reshape(
        shape: ValueShape,
        cast: CastTarget,
        has_dict_key: bool,
    ) -> ReshapePlan {
        if is_list(shape) && has_dict_key {
            ReshapePlan::ListToDict
        } else if shape == ValueShape::Map && cast == CastTarget::MultiValuedList {
            ReshapePlan::DictToList
        } else if cast == CastTarget::SingleValued {
            match shape {
                ValueShape::ListEmpty => ReshapePlan::NullFromEmptyList,
                ValueShape::ListSingle => ReshapePlan::UnwrapSingle,
                ValueShape::ListMulti => ReshapePlan::ErrorMultiToSingle,
                ValueShape::Null | ValueShape::Scalar | ValueShape::Map => ReshapePlan::Keep,
            }
        } else if (cast == CastTarget::MultiValued || cast == CastTarget::MultiValuedDict)
            && is_wrappable_single(shape)
        {
            ReshapePlan::WrapInList
        } else {
            ReshapePlan::Keep
        }
    }

    pub open spec fn spec_should_coerce_to_multivalued(
        cast: CastTarget,
        reversed_stringification: bool,
        target_multivalued: Option<bool>,
    ) -> bool {
        cast == CastTarget::MultiValued
            || cast == CastTarget::MultiValuedDict
            || reversed_stringification
            || target_multivalued == Some(true)
    }

    pub open spec fn spec_should_coerce_to_singlevalued(
        cast: CastTarget,
        forward_stringification: bool,
        target_multivalued: Option<bool>,
    ) -> bool {
        cast == CastTarget::SingleValued
            || forward_stringification
            || target_multivalued == Some(false)
    }

    pub open spec fn spec_plan_cardinality_coercion(
        shape: ValueShape,
        coerce_to_multi: bool,
        coerce_to_single: bool,
    ) -> CardinalityAction {
        if is_wrappable_single(shape) && coerce_to_multi {
            CardinalityAction::SingleToMultivalued
        } else if is_list(shape) && coerce_to_single {
            CardinalityAction::MultivaluedToSingle
        } else {
            CardinalityAction::Keep
        }
    }

    /// Totality, determinism, and cardinality soundness of `spec_plan_reshape`
    /// across all `(ValueShape, CastTarget, bool)` combinations.
    pub proof fn lemma_plan_reshape_soundness(
        shape: ValueShape,
        cast: CastTarget,
        has_dict_key: bool,
    )
        ensures
            // Determinism: identical inputs always produce the identical plan.
            spec_plan_reshape(shape, cast, has_dict_key) == spec_plan_reshape(shape, cast, has_dict_key),
            // Null is always preserved unchanged.
            shape == ValueShape::Null ==> spec_plan_reshape(shape, cast, has_dict_key) == ReshapePlan::Keep,
            // SingleValued never leaves any list (ListEmpty, ListSingle, ListMulti) unwrapped as a list.
            cast == CastTarget::SingleValued && is_list(shape)
                ==> spec_plan_reshape(shape, cast, has_dict_key) != ReshapePlan::Keep,
            cast == CastTarget::SingleValued && !has_dict_key && shape == ValueShape::ListMulti
                ==> spec_plan_reshape(shape, cast, has_dict_key) == ReshapePlan::ErrorMultiToSingle,
            cast == CastTarget::SingleValued && !has_dict_key && shape == ValueShape::ListSingle
                ==> spec_plan_reshape(shape, cast, has_dict_key) == ReshapePlan::UnwrapSingle,
            cast == CastTarget::SingleValued && !has_dict_key && shape == ValueShape::ListEmpty
                ==> spec_plan_reshape(shape, cast, has_dict_key) == ReshapePlan::NullFromEmptyList,
            // ListToDict fires iff the value is a list and a dictionary key is available.
            spec_plan_reshape(shape, cast, has_dict_key) == ReshapePlan::ListToDict
                <==> (is_list(shape) && has_dict_key),
            // DictToList fires iff the value is a map/dict and cast is MultiValuedList.
            spec_plan_reshape(shape, cast, has_dict_key) == ReshapePlan::DictToList
                <==> (shape == ValueShape::Map && cast == CastTarget::MultiValuedList),
            // WrapInList fires iff value is Scalar/Map and cast is MultiValued or MultiValuedDict.
            spec_plan_reshape(shape, cast, has_dict_key) == ReshapePlan::WrapInList
                <==> (is_wrappable_single(shape)
                    && (cast == CastTarget::MultiValued || cast == CastTarget::MultiValuedDict)),
    {}

    /// Cardinality soundness of `spec_plan_single_valued_cast`: every list shape
    /// is handled (unwrapped, nulled, or rejected) and never left as `Keep`.
    pub proof fn lemma_single_valued_cast_soundness(shape: ValueShape)
        ensures
            is_list(shape) ==> spec_plan_single_valued_cast(shape) != SingleCastAction::Keep,
            !is_list(shape) ==> spec_plan_single_valued_cast(shape) == SingleCastAction::Keep,
            (spec_plan_single_valued_cast(shape) == SingleCastAction::ErrorMultiToSingle)
                <==> (shape == ValueShape::ListMulti),
            (spec_plan_single_valued_cast(shape) == SingleCastAction::UnwrapSingle)
                <==> (shape == ValueShape::ListSingle),
            (spec_plan_single_valued_cast(shape) == SingleCastAction::NullFromEmptyList)
                <==> (shape == ValueShape::ListEmpty),
    {}

    /// Soundness of `spec_plan_cardinality_coercion`: `Null` is never coerced,
    /// `SingleToMultivalued` only fires on non-null non-list values, and
    /// `MultivaluedToSingle` only fires on lists.
    pub proof fn lemma_cardinality_coercion_soundness(
        shape: ValueShape,
        coerce_to_multi: bool,
        coerce_to_single: bool,
    )
        ensures
            shape == ValueShape::Null
                ==> spec_plan_cardinality_coercion(shape, coerce_to_multi, coerce_to_single)
                    == CardinalityAction::Keep,
            spec_plan_cardinality_coercion(shape, coerce_to_multi, coerce_to_single)
                == CardinalityAction::SingleToMultivalued
                <==> (is_wrappable_single(shape) && coerce_to_multi),
            spec_plan_cardinality_coercion(shape, coerce_to_multi, coerce_to_single)
                == CardinalityAction::MultivaluedToSingle
                <==> (is_list(shape) && coerce_to_single),
    {}
}

/// Classify a list's length into `ListEmpty`, `ListSingle`, or `ListMulti`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_list_shape(len),
        is_list(res),
        (res == ValueShape::ListEmpty) <==> (len == 0),
        (res == ValueShape::ListSingle) <==> (len == 1),
        (res == ValueShape::ListMulti) <==> (len >= 2),
))]
pub fn list_shape(len: usize) -> ValueShape {
    match len {
        0 => ValueShape::ListEmpty,
        1 => ValueShape::ListSingle,
        _ => ValueShape::ListMulti,
    }
}

/// Whether `reshape_collection` should fall back to the source range class's
/// identifier slot when `dictionary_key` is absent.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_needs_identifier_dict_key(has_explicit_dict_key, cast),
        res <==> (!has_explicit_dict_key && cast == CastTarget::MultiValuedDict),
))]
pub fn needs_identifier_dict_key(has_explicit_dict_key: bool, cast: CastTarget) -> bool {
    !has_explicit_dict_key && matches!(cast, CastTarget::MultiValuedDict)
}

/// Plan the action for a `SingleValued` cast (without stringification) given a value's shape.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_plan_single_valued_cast(shape),
        is_list(shape) ==> res != SingleCastAction::Keep,
        !is_list(shape) ==> res == SingleCastAction::Keep,
        (res == SingleCastAction::ErrorMultiToSingle) <==> (shape == ValueShape::ListMulti),
        (res == SingleCastAction::UnwrapSingle) <==> (shape == ValueShape::ListSingle),
        (res == SingleCastAction::NullFromEmptyList) <==> (shape == ValueShape::ListEmpty),
))]
pub fn plan_single_valued_cast(shape: ValueShape) -> SingleCastAction {
    match shape {
        ValueShape::ListEmpty => SingleCastAction::NullFromEmptyList,
        ValueShape::ListSingle => SingleCastAction::UnwrapSingle,
        ValueShape::ListMulti => SingleCastAction::ErrorMultiToSingle,
        ValueShape::Null | ValueShape::Scalar | ValueShape::Map => SingleCastAction::Keep,
    }
}

/// Plan the collection reshape / cast operation for `(shape, cast, has_dict_key)`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_plan_reshape(shape, cast, has_dict_key),
        shape == ValueShape::Null ==> res == ReshapePlan::Keep,
        cast == CastTarget::SingleValued && is_list(shape) ==> res != ReshapePlan::Keep,
        (res == ReshapePlan::ListToDict) <==> (is_list(shape) && has_dict_key),
        (res == ReshapePlan::DictToList) <==> (shape == ValueShape::Map && cast == CastTarget::MultiValuedList),
        (res == ReshapePlan::WrapInList) <==> (is_wrappable_single(shape)
            && (cast == CastTarget::MultiValued || cast == CastTarget::MultiValuedDict)),
))]
pub fn plan_reshape(shape: ValueShape, cast: CastTarget, has_dict_key: bool) -> ReshapePlan {
    match shape {
        ValueShape::Null => ReshapePlan::Keep,
        ValueShape::ListEmpty => {
            if has_dict_key {
                ReshapePlan::ListToDict
            } else if matches!(cast, CastTarget::SingleValued) {
                ReshapePlan::NullFromEmptyList
            } else {
                ReshapePlan::Keep
            }
        }
        ValueShape::ListSingle => {
            if has_dict_key {
                ReshapePlan::ListToDict
            } else if matches!(cast, CastTarget::SingleValued) {
                ReshapePlan::UnwrapSingle
            } else {
                ReshapePlan::Keep
            }
        }
        ValueShape::ListMulti => {
            if has_dict_key {
                ReshapePlan::ListToDict
            } else if matches!(cast, CastTarget::SingleValued) {
                ReshapePlan::ErrorMultiToSingle
            } else {
                ReshapePlan::Keep
            }
        }
        ValueShape::Map => match cast {
            CastTarget::MultiValuedList => ReshapePlan::DictToList,
            CastTarget::MultiValued | CastTarget::MultiValuedDict => ReshapePlan::WrapInList,
            CastTarget::None | CastTarget::SingleValued => ReshapePlan::Keep,
        },
        ValueShape::Scalar => match cast {
            CastTarget::MultiValued | CastTarget::MultiValuedDict => ReshapePlan::WrapInList,
            CastTarget::None | CastTarget::SingleValued | CastTarget::MultiValuedList => {
                ReshapePlan::Keep
            }
        },
    }
}

/// Mirror of `Transformer._is_coerce_to_multivalued`:
/// `MultiValued` or `MultiValuedDict` (note upstream parity: `MultiValuedList` does NOT force wrap),
/// reversed stringification, or a multivalued target schema slot.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_should_coerce_to_multivalued(cast, reversed_stringification, target_multivalued),
        (cast == CastTarget::MultiValued || cast == CastTarget::MultiValuedDict) ==> res,
        reversed_stringification ==> res,
        target_multivalued == Some(true) ==> res,
))]
pub fn should_coerce_to_multivalued(
    cast: CastTarget,
    reversed_stringification: bool,
    target_multivalued: Option<bool>,
) -> bool {
    if matches!(cast, CastTarget::MultiValued | CastTarget::MultiValuedDict) {
        return true;
    }
    if reversed_stringification {
        return true;
    }
    matches!(target_multivalued, Some(true))
}

/// Mirror of `Transformer._is_coerce_to_singlevalued`:
/// `SingleValued`, non-reversed stringification, or a single-valued target schema slot.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_should_coerce_to_singlevalued(cast, forward_stringification, target_multivalued),
        cast == CastTarget::SingleValued ==> res,
        forward_stringification ==> res,
        target_multivalued == Some(false) ==> res,
))]
pub fn should_coerce_to_singlevalued(
    cast: CastTarget,
    forward_stringification: bool,
    target_multivalued: Option<bool>,
) -> bool {
    if matches!(cast, CastTarget::SingleValued) {
        return true;
    }
    if forward_stringification {
        return true;
    }
    matches!(target_multivalued, Some(false))
}

/// Plan the top-level action in `ObjectTransformer::coerce_cardinality`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_plan_cardinality_coercion(shape, coerce_to_multi, coerce_to_single),
        shape == ValueShape::Null ==> res == CardinalityAction::Keep,
        (res == CardinalityAction::SingleToMultivalued) <==> (is_wrappable_single(shape) && coerce_to_multi),
        (res == CardinalityAction::MultivaluedToSingle) <==> (is_list(shape) && coerce_to_single),
))]
pub fn plan_cardinality_coercion(
    shape: ValueShape,
    coerce_to_multi: bool,
    coerce_to_single: bool,
) -> CardinalityAction {
    match shape {
        ValueShape::Null => CardinalityAction::Keep,
        ValueShape::Scalar | ValueShape::Map => {
            if coerce_to_multi {
                CardinalityAction::SingleToMultivalued
            } else {
                CardinalityAction::Keep
            }
        }
        ValueShape::ListEmpty | ValueShape::ListSingle | ValueShape::ListMulti => {
            if coerce_to_single {
                CardinalityAction::MultivaluedToSingle
            } else {
                CardinalityAction::Keep
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_SHAPES: [ValueShape; 6] = [
        ValueShape::Null,
        ValueShape::Scalar,
        ValueShape::ListEmpty,
        ValueShape::ListSingle,
        ValueShape::ListMulti,
        ValueShape::Map,
    ];

    const ALL_CASTS: [CastTarget; 5] = [
        CastTarget::None,
        CastTarget::SingleValued,
        CastTarget::MultiValued,
        CastTarget::MultiValuedList,
        CastTarget::MultiValuedDict,
    ];

    #[test]
    fn exhaustive_plan_reshape_invariants() {
        for shape in ALL_SHAPES {
            for cast in ALL_CASTS {
                for has_dict_key in [false, true] {
                    let plan = plan_reshape(shape, cast, has_dict_key);
                    let is_list = matches!(
                        shape,
                        ValueShape::ListEmpty | ValueShape::ListSingle | ValueShape::ListMulti
                    );
                    let is_wrappable = matches!(shape, ValueShape::Scalar | ValueShape::Map);

                    // Determinism
                    assert_eq!(plan, plan_reshape(shape, cast, has_dict_key));

                    // Null is always Keep
                    if shape == ValueShape::Null {
                        assert_eq!(plan, ReshapePlan::Keep);
                    }

                    // ListToDict only fires on lists with a dict key
                    assert_eq!(plan == ReshapePlan::ListToDict, is_list && has_dict_key);

                    // DictToList only fires on Map with MultiValuedList
                    assert_eq!(
                        plan == ReshapePlan::DictToList,
                        shape == ValueShape::Map && cast == CastTarget::MultiValuedList
                    );

                    // SingleValued never leaves a list as Keep
                    if cast == CastTarget::SingleValued && is_list {
                        assert_ne!(plan, ReshapePlan::Keep);
                    }

                    // WrapInList only fires on Scalar/Map with MultiValued/MultiValuedDict
                    assert_eq!(
                        plan == ReshapePlan::WrapInList,
                        is_wrappable
                            && matches!(
                                cast,
                                CastTarget::MultiValued | CastTarget::MultiValuedDict
                            )
                    );
                }
            }
        }
    }

    #[test]
    fn single_valued_cast_cases() {
        assert_eq!(
            plan_single_valued_cast(ValueShape::Null),
            SingleCastAction::Keep
        );
        assert_eq!(
            plan_single_valued_cast(ValueShape::Scalar),
            SingleCastAction::Keep
        );
        assert_eq!(
            plan_single_valued_cast(ValueShape::Map),
            SingleCastAction::Keep
        );
        assert_eq!(
            plan_single_valued_cast(ValueShape::ListEmpty),
            SingleCastAction::NullFromEmptyList
        );
        assert_eq!(
            plan_single_valued_cast(ValueShape::ListSingle),
            SingleCastAction::UnwrapSingle
        );
        assert_eq!(
            plan_single_valued_cast(ValueShape::ListMulti),
            SingleCastAction::ErrorMultiToSingle
        );
    }

    #[test]
    fn list_shape_classification() {
        assert_eq!(list_shape(0), ValueShape::ListEmpty);
        assert_eq!(list_shape(1), ValueShape::ListSingle);
        assert_eq!(list_shape(2), ValueShape::ListMulti);
        assert_eq!(list_shape(100), ValueShape::ListMulti);
    }

    #[test]
    fn coerce_flags_match_upstream_parity() {
        // MultiValuedList intentionally does NOT force wrap (upstream parity).
        assert!(!should_coerce_to_multivalued(
            CastTarget::MultiValuedList,
            false,
            None
        ));
        assert!(should_coerce_to_multivalued(
            CastTarget::MultiValued,
            false,
            None
        ));
        assert!(should_coerce_to_multivalued(
            CastTarget::MultiValuedDict,
            false,
            None
        ));
        assert!(should_coerce_to_multivalued(CastTarget::None, true, None));
        assert!(should_coerce_to_multivalued(
            CastTarget::None,
            false,
            Some(true)
        ));
        assert!(!should_coerce_to_multivalued(
            CastTarget::None,
            false,
            Some(false)
        ));

        assert!(should_coerce_to_singlevalued(
            CastTarget::SingleValued,
            false,
            None
        ));
        assert!(should_coerce_to_singlevalued(CastTarget::None, true, None));
        assert!(should_coerce_to_singlevalued(
            CastTarget::None,
            false,
            Some(false)
        ));
        assert!(!should_coerce_to_singlevalued(
            CastTarget::None,
            false,
            Some(true)
        ));
    }

    #[test]
    fn needs_identifier_dict_key_cases() {
        assert!(!needs_identifier_dict_key(true, CastTarget::MultiValuedDict));
        assert!(needs_identifier_dict_key(false, CastTarget::MultiValuedDict));
        assert!(!needs_identifier_dict_key(false, CastTarget::MultiValuedList));
        assert!(!needs_identifier_dict_key(false, CastTarget::None));
    }
}
