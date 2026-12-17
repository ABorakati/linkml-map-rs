//! Verified collection reshape and cardinality-cast decisions for `linkml-map-core::engine`.
//!
//! Each kernel is proved equal to a transcription of the upstream Python it
//! ports, written in the `verus_only!` block below with the Python function's
//! name and a citation:
//!
//! - [`should_coerce_to_multivalued`] and [`should_coerce_to_singlevalued`]
//!   port `Transformer._is_coerce_to_multivalued` and `_is_coerce_to_singlevalued`,
//!   including the duplicated `MultiValuedDict` in the former's list.
//! - [`plan_cardinality_coercion`] ports `ObjectTransformer._coerce_cardinality`.
//! - [`plan_multivalued_to_singlevalued`] ports the tail of
//!   `ObjectTransformer._multivalued_to_singlevalued` (no `stringification`).
//! - [`plan_reshape`] ports `ObjectTransformer._reshape_collection`.
//! - [`list_to_compact_dict_raises_at`] ports the comprehension of its
//!   "List to CompactDict" branch: which item, if any, it raises on.
//!
//! The Python values these decisions read are reduced to small enums by core:
//! `isinstance(v, list)` / `isinstance(v, dict)` / `v is None` to a
//! [`ValueShape`], `slot_derivation.cast_collection_as` to a [`CastTarget`].

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// Runtime structural shape of a `Value` relevant to collection reshape and cardinality casts.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ValueShape {
    /// `Value::Null`: Python `None`.
    Null,
    /// Any other value that is neither a Python `list` nor a `dict`
    /// (`Bool`, `Int`, `Float`, `Str`, `Tuple`, `Set`, ...).
    Scalar,
    /// `Value::List` with 0 elements.
    ListEmpty,
    /// `Value::List` with exactly 1 element.
    ListSingle,
    /// `Value::List` with 2 or more elements.
    ListMulti,
    /// `Value::Map` or `Value::Dict`: a Python `dict`.
    Map,
}

/// `SlotDerivation.cast_collection_as`: Python `None` or a member of the
/// `CollectionType` string enum (`datamodel/transformer_model.py` L119-123).
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CastTarget {
    /// No `cast_collection_as` (`None`).
    None,
    /// `CollectionType.SingleValued`.
    SingleValued,
    /// `CollectionType.MultiValued`.
    MultiValued,
    /// `CollectionType.MultiValuedList`.
    MultiValuedList,
    /// `CollectionType.MultiValuedDict`.
    MultiValuedDict,
}

/// Planned reshape for `_reshape_collection`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ReshapePlan {
    /// `return v`: leave the value unchanged.
    Keep,
    /// "List to CompactDict": key a list of records by `dictionary_key`.
    ListToDict,
    /// "CompactDict to List": unkey a dict of records (`cast_collection_as: MultiValuedList`).
    DictToList,
}

/// What `v1[slot_derivation.dictionary_key]`, and hashing the result as a
/// dict key, do to one item of the list `_reshape_collection` keys.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum KeyProbe {
    /// A dict holding the key under a hashable value: the item is keyed.
    Keyed,
    /// A dict holding the key under an unhashable value (a `list`, `dict` or
    /// `set`): `TypeError: unhashable type`.
    UnhashableKey,
    /// A dict without the key: `KeyError`.
    MissingKey,
    /// Not a dict: `TypeError` from `__getitem__` (`string indices must be
    /// integers`, `'int' object is not subscriptable`, ...).
    NotADict,
}

/// Outcome of `_multivalued_to_singlevalued` for a slot with no `stringification`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SingleCastAction {
    /// `return None` for an empty list.
    NullFromEmptyList,
    /// `return vs[0]` for a 1-element list.
    UnwrapSingle,
    /// `raise ValueError("Cannot coerce multiple values ...")` for 2 or more items.
    ErrorMultiToSingle,
}

/// Outcome of `_coerce_cardinality`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CardinalityAction {
    /// `return v`.
    Keep,
    /// `return self._singlevalued_to_multivalued(v, slot_derivation)`.
    SingleToMultivalued,
    /// `return self._multivalued_to_singlevalued(v, slot_derivation)`.
    MultivaluedToSingle,
}

crate::verus_only! {
    // ── Python predicates over the reduced values ────────────────────────────

    /// `isinstance(v, list)`.
    pub open spec fn py_isinstance_list(v: ValueShape) -> bool {
        v == ValueShape::ListEmpty || v == ValueShape::ListSingle || v == ValueShape::ListMulti
    }

    /// `isinstance(v, dict)`.
    pub open spec fn py_isinstance_dict(v: ValueShape) -> bool {
        v == ValueShape::Map
    }

    /// `v is not None`.
    pub open spec fn py_is_not_none(v: ValueShape) -> bool {
        v != ValueShape::Null
    }

    /// Truthiness of `slot_derivation.cast_collection_as`: `None` is falsy and
    /// every `CollectionType` member is a non-empty string, so truthy.
    pub open spec fn py_truthy_cast(cast_as: CastTarget) -> bool {
        cast_as != CastTarget::None
    }

    /// Truthiness of an `Optional[bool]` field such as `stringification.reversed`.
    pub open spec fn py_truthy_opt_bool(b: Option<bool>) -> bool {
        b == Some(true)
    }

    /// The list literal `_is_coerce_to_multivalued` tests `cast_as in`,
    /// verbatim: `[CollectionType.MultiValued, CollectionType.MultiValuedDict,
    /// CollectionType.MultiValuedDict]`. The second `MultiValuedDict` is
    /// presumably a typo for `MultiValuedList`; it is kept.
    // UPSTREAM: transformer/transformer.py::Transformer._is_coerce_to_multivalued L653-657
    pub open spec fn is_coerce_to_multivalued_members() -> Seq<CastTarget> {
        seq![CastTarget::MultiValued, CastTarget::MultiValuedDict, CastTarget::MultiValuedDict]
    }

    // ── Transcriptions of upstream ───────────────────────────────────────────

    /// Transcription of `Transformer._is_coerce_to_multivalued`
    /// (`transformer/transformer.py` L651-666):
    ///
    /// ```python
    /// cast_as = slot_derivation.cast_collection_as
    /// if cast_as and cast_as in [MultiValued, MultiValuedDict, MultiValuedDict]:
    ///     return True
    /// if slot_derivation.stringification and slot_derivation.stringification.reversed:
    ///     return True
    /// sv = self.target_schemaview
    /// if sv:
    ///     slot = sv.induced_slot(slot_derivation.name, class_derivation.name)
    ///     if slot.multivalued:
    ///         return True
    /// return False
    /// ```
    ///
    /// `stringification` is `None` for no `stringification`, else
    /// `Some(reversed)`; a `StringificationConfiguration` is always truthy.
    /// `target_slot_multivalued` is `None` without a target schema (`if sv:`
    /// fails), else `Some(bool(slot.multivalued))`.
    pub open spec fn _is_coerce_to_multivalued(
        cast_as: CastTarget,
        stringification: Option<Option<bool>>,
        target_slot_multivalued: Option<bool>,
    ) -> bool {
        if py_truthy_cast(cast_as) && is_coerce_to_multivalued_members().contains(cast_as) {
            true
        } else if stringification is Some && py_truthy_opt_bool(stringification->0) {
            true
        } else if target_slot_multivalued is Some {
            if target_slot_multivalued->0 {
                true
            } else {
                false
            }
        } else {
            false
        }
    }

    /// Transcription of `Transformer._is_coerce_to_singlevalued`
    /// (`transformer/transformer.py` L668-679):
    ///
    /// ```python
    /// cast_as = slot_derivation.cast_collection_as
    /// if cast_as and cast_as == CollectionType(CollectionType.SingleValued):
    ///     return True
    /// if slot_derivation.stringification and not slot_derivation.stringification.reversed:
    ///     return True
    /// sv = self.target_schemaview
    /// if sv:
    ///     slot = sv.induced_slot(slot_derivation.name, class_derivation.name)
    ///     if not slot.multivalued:
    ///         return True
    /// return False
    /// ```
    ///
    /// Arguments as for [`_is_coerce_to_multivalued`].
    pub open spec fn _is_coerce_to_singlevalued(
        cast_as: CastTarget,
        stringification: Option<Option<bool>>,
        target_slot_multivalued: Option<bool>,
    ) -> bool {
        if py_truthy_cast(cast_as) && cast_as == CastTarget::SingleValued {
            true
        } else if stringification is Some && !py_truthy_opt_bool(stringification->0) {
            true
        } else if target_slot_multivalued is Some {
            if !target_slot_multivalued->0 {
                true
            } else {
                false
            }
        } else {
            false
        }
    }

    /// Transcription of `ObjectTransformer._coerce_cardinality`
    /// (`transformer/object_transformer.py` L1205-1215), with the two
    /// predicate calls passed in as `is_multi` and `is_single`:
    ///
    /// ```python
    /// if (
    ///     self._is_coerce_to_multivalued(slot_derivation, class_derivation)
    ///     and v is not None
    ///     and not isinstance(v, list)
    /// ):
    ///     return self._singlevalued_to_multivalued(v, slot_derivation)
    /// elif self._is_coerce_to_singlevalued(slot_derivation, class_derivation) and isinstance(v, list):
    ///     return self._multivalued_to_singlevalued(v, slot_derivation)
    /// return v
    /// ```
    pub open spec fn _coerce_cardinality(
        v: ValueShape,
        is_multi: bool,
        is_single: bool,
    ) -> CardinalityAction {
        if is_multi && py_is_not_none(v) && !py_isinstance_list(v) {
            CardinalityAction::SingleToMultivalued
        } else if is_single && py_isinstance_list(v) {
            CardinalityAction::MultivaluedToSingle
        } else {
            CardinalityAction::Keep
        }
    }

    /// Transcription of the tail of `ObjectTransformer._multivalued_to_singlevalued`
    /// (`transformer/object_transformer.py` L1267-1272), reached when the slot
    /// has no `stringification`; `len_vs` is `len(vs)`:
    ///
    /// ```python
    /// if len(vs) > 1:
    ///     raise ValueError(f"Cannot coerce multiple values {vs}")
    /// if len(vs) == 0:
    ///     return None
    /// return vs[0]
    /// ```
    pub open spec fn _multivalued_to_singlevalued(len_vs: nat) -> SingleCastAction {
        if len_vs > 1 {
            SingleCastAction::ErrorMultiToSingle
        } else if len_vs == 0 {
            SingleCastAction::NullFromEmptyList
        } else {
            SingleCastAction::UnwrapSingle
        }
    }

    /// Transcription of the branch structure of `ObjectTransformer._reshape_collection`
    /// (`transformer/object_transformer.py` L1217-1236):
    ///
    /// ```python
    /// if slot_derivation.dictionary_key and isinstance(v, list):
    ///     # List to CompactDict
    ///     ...
    /// elif (
    ///     slot_derivation.cast_collection_as
    ///     and slot_derivation.cast_collection_as == CollectionType.MultiValuedList
    ///     and isinstance(v, dict)
    /// ):
    ///     # CompactDict to List
    ///     ...
    /// return v
    /// ```
    ///
    /// `dictionary_key` is the key's code points, or `None`; Python's
    /// truthiness of a `str` is a non-zero length.
    pub open spec fn _reshape_collection(
        v: ValueShape,
        dictionary_key: Option<Seq<char>>,
        cast_collection_as: CastTarget,
    ) -> ReshapePlan {
        if dictionary_key is Some && dictionary_key->0.len() > 0 && py_isinstance_list(v) {
            ReshapePlan::ListToDict
        } else if py_truthy_cast(cast_collection_as)
            && cast_collection_as == CastTarget::MultiValuedList
            && py_isinstance_dict(v)
        {
            ReshapePlan::DictToList
        } else {
            ReshapePlan::Keep
        }
    }

    /// Transcription of the comprehension in the "List to CompactDict" branch
    /// of `ObjectTransformer._reshape_collection`
    /// (`transformer/object_transformer.py` L1219-1220):
    ///
    /// ```python
    /// v = {v1[slot_derivation.dictionary_key]: v1 for v1 in v}
    /// ```
    ///
    /// Python evaluates the items in order and stops at the first one whose
    /// subscript or key hashing raises: the result is that item's index, or
    /// `None` when the comprehension completes (and the `del` loop that
    /// follows, over items that all hold the key, cannot raise).
    pub open spec fn _list_to_compact_dict_raises_at(items: Seq<KeyProbe>) -> Option<int>
        decreases items.len(),
    {
        if items.len() == 0 {
            None
        } else if items[0] != KeyProbe::Keyed {
            Some(0)
        } else {
            match _list_to_compact_dict_raises_at(items.subrange(1, items.len() as int)) {
                Some(i) => Some(i + 1),
                None => None,
            }
        }
    }

    /// The comprehension raises at the first item that is not
    /// [`KeyProbe::Keyed`], and completes when every item is.
    pub proof fn lemma_first_unkeyed(items: Seq<KeyProbe>, i: int)
        requires
            0 <= i <= items.len(),
            forall|j: int| 0 <= j < i ==> items[j] == KeyProbe::Keyed,
            i == items.len() || items[i] != KeyProbe::Keyed,
        ensures
            _list_to_compact_dict_raises_at(items)
                == (if i == items.len() { None::<int> } else { Some(i) }),
        decreases i,
    {
        if i > 0 {
            let rest = items.subrange(1, items.len() as int);
            assert forall|j: int| 0 <= j < i - 1 implies rest[j] == KeyProbe::Keyed by {
                assert(rest[j] == items[j + 1]);
            }
            if i < items.len() {
                assert(rest[i - 1] == items[i]);
            }
            lemma_first_unkeyed(rest, i - 1);
        }
    }

    /// The `Option<&str>` an exec caller passes, as code points.
    pub open spec fn view_key(k: Option<&str>) -> Option<Seq<char>> {
        match k {
            Some(s) => Some(s@),
            None => None,
        }
    }

    /// The [`ValueShape`] of a list of `len` items.
    pub open spec fn spec_list_shape(len: nat) -> ValueShape {
        if len == 0 {
            ValueShape::ListEmpty
        } else if len == 1 {
            ValueShape::ListSingle
        } else {
            ValueShape::ListMulti
        }
    }

    /// `cast_as in [MultiValued, MultiValuedDict, MultiValuedDict]` holds for
    /// exactly `MultiValued` and `MultiValuedDict`.
    pub proof fn lemma_multivalued_members(cast_as: CastTarget)
        ensures
            is_coerce_to_multivalued_members().contains(cast_as)
                <==> (cast_as == CastTarget::MultiValued || cast_as == CastTarget::MultiValuedDict),
    {
        let s = is_coerce_to_multivalued_members();
        if cast_as == CastTarget::MultiValued {
            assert(s[0] == cast_as);
        } else if cast_as == CastTarget::MultiValuedDict {
            assert(s[1] == cast_as);
        } else {
            assert(forall|i: int| 0 <= i < s.len() ==> s[i] != cast_as);
        }
    }

    // ── Distinguishing examples ──────────────────────────────────────────────

    /// Upstream's typo, as a fact about the transcription: `MultiValuedDict`
    /// forces a single value into a list, `MultiValuedList` does not (with no
    /// stringification and no target schema), and neither does `SingleValued`.
    pub proof fn lemma_multivalued_dict_typo()
        ensures
            _is_coerce_to_multivalued(CastTarget::MultiValuedDict, None, None),
            _is_coerce_to_multivalued(CastTarget::MultiValued, None, None),
            !_is_coerce_to_multivalued(CastTarget::MultiValuedList, None, None),
            !_is_coerce_to_multivalued(CastTarget::SingleValued, None, None),
            !_is_coerce_to_multivalued(CastTarget::None, None, None),
            // A multivalued target slot still wraps under `MultiValuedList`.
            _is_coerce_to_multivalued(CastTarget::MultiValuedList, None, Some(true)),
    {
        lemma_multivalued_members(CastTarget::MultiValuedDict);
        lemma_multivalued_members(CastTarget::MultiValued);
        lemma_multivalued_members(CastTarget::MultiValuedList);
        lemma_multivalued_members(CastTarget::SingleValued);
    }

    /// Stringification examples: a `stringification` whose `reversed` is unset
    /// counts as forward (`not None`), so it joins a list into one value.
    pub proof fn lemma_stringification_examples()
        ensures
            _is_coerce_to_singlevalued(CastTarget::None, Some(None), None),
            _is_coerce_to_singlevalued(CastTarget::None, Some(Some(false)), None),
            !_is_coerce_to_singlevalued(CastTarget::None, Some(Some(true)), None),
            _is_coerce_to_multivalued(CastTarget::None, Some(Some(true)), None),
            !_is_coerce_to_multivalued(CastTarget::None, Some(None), None),
            // A target slot whose `multivalued` is unset or false is single-valued.
            _is_coerce_to_singlevalued(CastTarget::None, None, Some(false)),
            !_is_coerce_to_singlevalued(CastTarget::None, None, None),
    {
        lemma_multivalued_members(CastTarget::None);
    }

    /// Reshape examples: an empty `dictionary_key` is falsy and keeps the
    /// list; `MultiValuedDict` alone never keys a list; `None` is never reshaped.
    pub proof fn lemma_reshape_examples()
        ensures
            _reshape_collection(ValueShape::ListMulti, Some(Seq::<char>::empty()), CastTarget::None)
                == ReshapePlan::Keep,
            _reshape_collection(ValueShape::ListMulti, None, CastTarget::MultiValuedDict)
                == ReshapePlan::Keep,
            _reshape_collection(ValueShape::ListEmpty, Some(seq!['i', 'd']), CastTarget::None)
                == ReshapePlan::ListToDict,
            _reshape_collection(ValueShape::Map, Some(seq!['i', 'd']), CastTarget::MultiValuedList)
                == ReshapePlan::DictToList,
            _reshape_collection(ValueShape::Null, Some(seq!['i', 'd']), CastTarget::MultiValuedList)
                == ReshapePlan::Keep,
    {
    }

    /// Keying examples: the first failing item wins whatever follows it, so an
    /// unhashable key ahead of a missing one raises `TypeError`, not `KeyError`;
    /// an empty list keys to `{}`.
    pub proof fn lemma_list_to_compact_dict_examples()
        ensures
            _list_to_compact_dict_raises_at(Seq::<KeyProbe>::empty()) is None,
            _list_to_compact_dict_raises_at(seq![KeyProbe::Keyed, KeyProbe::Keyed]) is None,
            _list_to_compact_dict_raises_at(seq![KeyProbe::Keyed, KeyProbe::MissingKey])
                == Some(1int),
            _list_to_compact_dict_raises_at(
                seq![KeyProbe::UnhashableKey, KeyProbe::MissingKey],
            ) == Some(0int),
            _list_to_compact_dict_raises_at(
                seq![KeyProbe::Keyed, KeyProbe::NotADict, KeyProbe::MissingKey],
            ) == Some(1int),
    {
        lemma_first_unkeyed(Seq::<KeyProbe>::empty(), 0);
        lemma_first_unkeyed(seq![KeyProbe::Keyed, KeyProbe::Keyed], 2);
        lemma_first_unkeyed(seq![KeyProbe::Keyed, KeyProbe::MissingKey], 1);
        lemma_first_unkeyed(seq![KeyProbe::UnhashableKey, KeyProbe::MissingKey], 0);
        lemma_first_unkeyed(seq![KeyProbe::Keyed, KeyProbe::NotADict, KeyProbe::MissingKey], 1);
    }

    /// Cardinality examples: `None` is never wrapped; a dict is wrapped.
    pub proof fn lemma_coerce_cardinality_examples()
        ensures
            _coerce_cardinality(ValueShape::Null, true, true) == CardinalityAction::Keep,
            _coerce_cardinality(ValueShape::Map, true, true) == CardinalityAction::SingleToMultivalued,
            _coerce_cardinality(ValueShape::ListEmpty, true, true)
                == CardinalityAction::MultivaluedToSingle,
            _multivalued_to_singlevalued(2) == SingleCastAction::ErrorMultiToSingle,
            _multivalued_to_singlevalued(0) == SingleCastAction::NullFromEmptyList,
    {
    }
}

/// Classify a list's length into `ListEmpty`, `ListSingle`, or `ListMulti`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_list_shape(len as nat),
        py_isinstance_list(res),
))]
pub fn list_shape(len: usize) -> ValueShape {
    match len {
        0 => ValueShape::ListEmpty,
        1 => ValueShape::ListSingle,
        _ => ValueShape::ListMulti,
    }
}

/// What `_multivalued_to_singlevalued` does with a list of `len` items when
/// the slot has no `stringification`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == _multivalued_to_singlevalued(len as nat),
))]
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._multivalued_to_singlevalued
pub fn plan_multivalued_to_singlevalued(len: usize) -> SingleCastAction {
    match len {
        0 => SingleCastAction::NullFromEmptyList,
        1 => SingleCastAction::UnwrapSingle,
        _ => SingleCastAction::ErrorMultiToSingle,
    }
}

/// Which branch of `_reshape_collection` a value takes.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == _reshape_collection(shape, view_key(dictionary_key), cast),
))]
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._reshape_collection
pub fn plan_reshape(
    shape: ValueShape,
    cast: CastTarget,
    dictionary_key: Option<&str>,
) -> ReshapePlan {
    let has_key = match dictionary_key {
        Some(k) => !k.is_empty(),
        None => false,
    };
    match shape {
        ValueShape::ListEmpty | ValueShape::ListSingle | ValueShape::ListMulti => {
            if has_key {
                ReshapePlan::ListToDict
            } else {
                ReshapePlan::Keep
            }
        }
        ValueShape::Map => match cast {
            CastTarget::MultiValuedList => ReshapePlan::DictToList,
            CastTarget::None
            | CastTarget::SingleValued
            | CastTarget::MultiValued
            | CastTarget::MultiValuedDict => ReshapePlan::Keep,
        },
        ValueShape::Null | ValueShape::Scalar => ReshapePlan::Keep,
    }
}

/// Where the "List to CompactDict" comprehension of `_reshape_collection`
/// raises over items probed as `items`: the index of the first item that is
/// not [`KeyProbe::Keyed`], or `None` when every item is keyed.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        match res {
            Some(i) => _list_to_compact_dict_raises_at(items@) == Some(i as int),
            None => _list_to_compact_dict_raises_at(items@) is None,
        },
))]
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._reshape_collection
pub fn list_to_compact_dict_raises_at(items: &[KeyProbe]) -> Option<usize> {
    let mut i: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            i <= items@.len(),
            forall|j: int| 0 <= j < i ==> #[trigger] items@[j] == KeyProbe::Keyed,
        decreases items@.len() - i,
    ))]
    while i < items.len() {
        if !matches!(items[i], KeyProbe::Keyed) {
            #[cfg(verus_keep_ghost)]
            proof! {
                lemma_first_unkeyed(items@, i as int);
            }
            return Some(i);
        }
        i += 1;
    }
    #[cfg(verus_keep_ghost)]
    proof! {
        lemma_first_unkeyed(items@, i as int);
    }
    None
}

/// `Transformer._is_coerce_to_multivalued`.
///
/// `stringification` is `sd.stringification.map(|s| s.reversed)`;
/// `target_multivalued` is the target slot's `multivalued`, or `None` without
/// a target schema.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == _is_coerce_to_multivalued(cast, stringification, target_multivalued),
))]
// UPSTREAM: transformer/transformer.py::Transformer._is_coerce_to_multivalued
pub fn should_coerce_to_multivalued(
    cast: CastTarget,
    stringification: Option<Option<bool>>,
    target_multivalued: Option<bool>,
) -> bool {
    #[cfg(verus_keep_ghost)]
    proof! {
        lemma_multivalued_members(cast);
    }
    // PARITY: upstream lists `MultiValuedDict` twice (a typo for
    // `MultiValuedList`), so `MultiValuedList` never forces a wrap.
    if matches!(cast, CastTarget::MultiValued | CastTarget::MultiValuedDict) {
        return true;
    }
    if matches!(stringification, Some(Some(true))) {
        return true;
    }
    matches!(target_multivalued, Some(true))
}

/// `Transformer._is_coerce_to_singlevalued`; arguments as for
/// [`should_coerce_to_multivalued`].
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == _is_coerce_to_singlevalued(cast, stringification, target_multivalued),
))]
// UPSTREAM: transformer/transformer.py::Transformer._is_coerce_to_singlevalued
pub fn should_coerce_to_singlevalued(
    cast: CastTarget,
    stringification: Option<Option<bool>>,
    target_multivalued: Option<bool>,
) -> bool {
    if matches!(cast, CastTarget::SingleValued) {
        return true;
    }
    if matches!(stringification, Some(None | Some(false))) {
        return true;
    }
    matches!(target_multivalued, Some(false))
}

/// The branch `_coerce_cardinality` takes for a value of `shape`, given the
/// results of the two predicates.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == _coerce_cardinality(shape, coerce_to_multi, coerce_to_single),
))]
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._coerce_cardinality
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

    #[test]
    fn coerce_flags_match_upstream_parity() {
        // MultiValuedList does not force a wrap (upstream's duplicated MultiValuedDict).
        assert!(!should_coerce_to_multivalued(
            CastTarget::MultiValuedList,
            None,
            None
        ));
        assert!(should_coerce_to_multivalued(
            CastTarget::MultiValued,
            None,
            None
        ));
        assert!(should_coerce_to_multivalued(
            CastTarget::MultiValuedDict,
            None,
            None
        ));
        assert!(should_coerce_to_multivalued(
            CastTarget::None,
            Some(Some(true)),
            None
        ));
        assert!(!should_coerce_to_multivalued(
            CastTarget::None,
            Some(None),
            None
        ));
        assert!(should_coerce_to_multivalued(
            CastTarget::None,
            None,
            Some(true)
        ));
        assert!(!should_coerce_to_multivalued(
            CastTarget::None,
            None,
            Some(false)
        ));

        assert!(should_coerce_to_singlevalued(
            CastTarget::SingleValued,
            None,
            None
        ));
        assert!(should_coerce_to_singlevalued(
            CastTarget::None,
            Some(None),
            None
        ));
        assert!(should_coerce_to_singlevalued(
            CastTarget::None,
            Some(Some(false)),
            None
        ));
        assert!(!should_coerce_to_singlevalued(
            CastTarget::None,
            Some(Some(true)),
            None
        ));
        assert!(should_coerce_to_singlevalued(
            CastTarget::None,
            None,
            Some(false)
        ));
        assert!(!should_coerce_to_singlevalued(
            CastTarget::None,
            None,
            Some(true)
        ));
    }

    #[test]
    fn reshape_and_single_cast_cases() {
        assert_eq!(
            plan_reshape(ValueShape::ListMulti, CastTarget::None, Some("")),
            ReshapePlan::Keep
        );
        assert_eq!(
            plan_reshape(ValueShape::ListMulti, CastTarget::MultiValuedDict, None),
            ReshapePlan::Keep
        );
        assert_eq!(
            plan_reshape(ValueShape::ListSingle, CastTarget::None, Some("id")),
            ReshapePlan::ListToDict
        );
        assert_eq!(
            plan_reshape(ValueShape::Map, CastTarget::MultiValuedList, None),
            ReshapePlan::DictToList
        );
        assert_eq!(list_to_compact_dict_raises_at(&[]), None);
        assert_eq!(
            list_to_compact_dict_raises_at(&[KeyProbe::Keyed, KeyProbe::Keyed]),
            None
        );
        assert_eq!(
            list_to_compact_dict_raises_at(&[
                KeyProbe::Keyed,
                KeyProbe::NotADict,
                KeyProbe::MissingKey
            ]),
            Some(1)
        );
        assert_eq!(
            list_to_compact_dict_raises_at(&[KeyProbe::UnhashableKey, KeyProbe::MissingKey]),
            Some(0)
        );
        assert_eq!(list_shape(0), ValueShape::ListEmpty);
        assert_eq!(list_shape(1), ValueShape::ListSingle);
        assert_eq!(list_shape(7), ValueShape::ListMulti);
        assert_eq!(
            plan_multivalued_to_singlevalued(0),
            SingleCastAction::NullFromEmptyList
        );
        assert_eq!(
            plan_multivalued_to_singlevalued(1),
            SingleCastAction::UnwrapSingle
        );
        assert_eq!(
            plan_multivalued_to_singlevalued(2),
            SingleCastAction::ErrorMultiToSingle
        );
    }
}
