//! Verified enum-literal resolution and type-coercion dispatch for
//! `linkml-map-core::enum_index` and `linkml-map-core::engine::coerce`.
//!
//! Each kernel is proved equal to a transcription of the upstream Python it
//! ports, written in the `verus_only!` block below with the Python function's
//! name and a citation:
//!
//! 1. **Enum-literal resolution**: [`select_tier_resolution`] is
//!    `EnumIndex.match` (the first of the tiers `[key, expanded meaning,
//!    title, alias]` with any match decides) and [`resolve_match_count`] is
//!    `EnumIndex.resolve` (one key, more than one, or none).
//! 2. **Datatype coercion**: [`plan_scalar_coerce`] is the scalar part of
//!    `Transformer._coerce_datatype` with `_to_decimal` and `_to_bool`, and
//!    [`plan_map_object_coerce`] is the type branch of
//!    `ObjectTransformer.map_object`. Their leaves, Python's `int(v)`,
//!    `float(v)` and `str(v)`, name the core routine that implements that call
//!    for the input's kind (`py_int`, `py_float`, `py_str`).

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// Resolution state of an enum literal against a permissible-value tier.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum EnumResolution {
    /// No permissible value matched the spelling.
    Unresolved,
    /// Exactly one permissible value matched (identified by index/id `usize`).
    Unique(usize),
    /// Two or more distinct permissible values matched the spelling.
    Ambiguous,
}

/// Built-in target datatype recognized by `engine::coerce`: the outcome of
/// upstream's string comparisons on the target range name.
///
/// For `_coerce_datatype`, core maps `target_range == "string"`, `"integer"`,
/// `"float"`, `"boolean"`, `"decimal"` to the variant of that name and any
/// other name to `Other` (`cmap.get(target_range)` is `None`). For the type
/// branch of `map_object`, `target_type == "string"`, `"integer"` and
/// `target_type in {"float", "double"}` map to `String`, `Integer`, `Float`,
/// and anything else, a missing `target_type` included, to `Other`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TargetTypeKind {
    /// `"string"`
    String,
    /// `"integer"`
    Integer,
    /// `"float"` (and `"double"` in `map_object_type_value`)
    Float,
    /// `"boolean"`
    Boolean,
    /// `"decimal"`
    Decimal,
    /// Any other range name (class, enum, `"date"`, `"double"` in `coerce_scalar`, etc.).
    Other,
}

/// Runtime value category for type-coercion dispatch: the Python type of the value.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum InputValKind {
    /// `Value::Null`
    Null,
    /// `Value::Bool`: Python `bool`, a subclass of `int`.
    Bool,
    /// `Value::Int`: Python `int`.
    Int,
    /// `Value::BigInt`: Python `int`.
    BigInt,
    /// `Value::Float`
    Float,
    /// `Value::Decimal`: a finite `decimal.Decimal` (core never holds NaN or infinity).
    Decimal,
    /// `Value::Str`
    Str,
    /// `Value::Temporal`
    Temporal,
    /// `Value::List`, `Value::Map`, `Value::Dict`, `Value::Tuple`, or `Value::Set`.
    /// `_coerce_datatype` recurses into a list or dict before the scalar
    /// part, so only a tuple or set reaches [`plan_scalar_coerce`].
    Collection,
    /// `Value::Complex`
    Complex,
}

/// Planned coercion operation returned by the verified dispatch table.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CoerceAction {
    /// Leave the value unchanged (already target type, unknown target, or null passthrough).
    Keep,
    /// Convert via Python `str(v)` (`try_py_str`).
    ToString,
    /// Convert via Python `int(v)` (`py_int`).
    ToInt,
    /// Truncate `Value::Decimal` toward zero to an integer.
    DecimalToInt,
    /// Convert `Value::Float` to integer with explicit NaN / Infinity rejection.
    FloatToInt,
    /// Convert `Value::Bool` to `Value::Int(0 | 1)` (`map_object_type_value` parity).
    BoolToInt,
    /// Convert via Python `float(v)` (`py_float`).
    ToFloat,
    /// Convert `Value::Decimal` to `Value::Float(d.to_f64())`.
    DecimalToFloat,
    /// Parse string boolean literals (`true|false|1|0`, case-insensitive, trimmed).
    ParseBoolStr,
    /// Convert non-string value via Python truthiness (`v.is_truthy()`).
    ToBoolTruthy,
    /// Parse exact finite decimal via `Decimal::parse_python(&py_str(v))`.
    ToDecimal,
}

crate::verus_only! {
    // ── Enum resolution: transcriptions of `utils/enum_index.py` ─────────────

    /// Transcription of `EnumIndex.match` (`utils/enum_index.py` L73-76):
    ///
    /// ```python
    /// for tier, spelling in zip(self.tiers, (value, self.expand(value), value, value), strict=True):
    ///     if spelling in tier:
    ///         return tier[spelling]
    /// return frozenset()
    /// ```
    ///
    /// Each element of `tiers` is what one tier answers for its spelling:
    /// `Unresolved` when `spelling not in tier`, else the keys it maps to
    /// (never empty: `from_enum` adds a key with every spelling).
    pub open spec fn enum_index_match(tiers: Seq<EnumResolution>) -> EnumResolution
        decreases tiers.len(),
    {
        if tiers.len() == 0 {
            EnumResolution::Unresolved
        } else if tiers[0] != EnumResolution::Unresolved {
            tiers[0]
        } else {
            enum_index_match(tiers.drop_first())
        }
    }

    /// Transcription of `EnumIndex.resolve` (`utils/enum_index.py` L94-99),
    /// on `len(keys)`:
    ///
    /// ```python
    /// keys = self.match(value)
    /// if len(keys) == 1:
    ///     return next(iter(keys)), None
    /// if keys:
    ///     return None, f"{value!r} matches more than one permissible value of enum ..."
    /// return None, f"{value!r} is not a permissible value of enum ..."
    /// ```
    ///
    /// The unique key itself is read by core from the set, so the result names
    /// it as `Unique(0)`.
    pub open spec fn enum_index_resolve(len_keys: nat) -> EnumResolution {
        if len_keys == 1 {
            EnumResolution::Unique(0)
        } else if len_keys != 0 {
            EnumResolution::Ambiguous
        } else {
            EnumResolution::Unresolved
        }
    }

    /// Examples: a key match wins over a title match even when the title tier
    /// is ambiguous (upstream's `MALE` doctest), and an ambiguous earlier tier
    /// is not skipped for a unique later one.
    pub proof fn lemma_enum_index_examples()
        ensures
            enum_index_match(seq![
                EnumResolution::Unique(0), EnumResolution::Unresolved,
                EnumResolution::Ambiguous, EnumResolution::Unresolved,
            ]) == EnumResolution::Unique(0),
            enum_index_match(seq![
                EnumResolution::Unresolved, EnumResolution::Unresolved,
                EnumResolution::Ambiguous, EnumResolution::Unique(3),
            ]) == EnumResolution::Ambiguous,
            enum_index_match(seq![
                EnumResolution::Unresolved, EnumResolution::Unresolved,
                EnumResolution::Unresolved, EnumResolution::Unresolved,
            ]) == EnumResolution::Unresolved,
            enum_index_resolve(2) == EnumResolution::Ambiguous,
            enum_index_resolve(0) == EnumResolution::Unresolved,
    {
        reveal_with_fuel(enum_index_match, 5);
    }

    // ── Datatype coercion: Python's builtins, by input kind ──────────────────

    /// A Python class `cmap` in `_coerce_datatype` can name.
    pub enum PyClass {
        /// `int`
        Int,
        /// `float`
        Float,
        /// `str`
        Str,
    }

    /// `isinstance(v, cls)` for a value of kind `input`. `bool` is a subclass
    /// of `int`; no other kind is an instance of a class it is not.
    pub open spec fn py_isinstance(input: InputValKind, cls: PyClass) -> bool {
        match cls {
            PyClass::Int => input == InputValKind::Bool
                || input == InputValKind::Int
                || input == InputValKind::BigInt,
            PyClass::Float => input == InputValKind::Float,
            PyClass::Str => input == InputValKind::Str,
        }
    }

    /// The core routine that computes Python's `int(v)` for a value of kind
    /// `input`. `int(i)` of an `int` is `i` itself and `int(True) == 1`.
    pub open spec fn py_int(input: InputValKind) -> CoerceAction {
        match input {
            InputValKind::Int | InputValKind::BigInt => CoerceAction::Keep,
            InputValKind::Bool => CoerceAction::BoolToInt,
            InputValKind::Decimal => CoerceAction::DecimalToInt,
            InputValKind::Float => CoerceAction::FloatToInt,
            _ => CoerceAction::ToInt,
        }
    }

    /// The core routine that computes Python's `float(v)` for a value of kind
    /// `input`. `float(f)` of a `float` is `f` itself.
    pub open spec fn py_float(input: InputValKind) -> CoerceAction {
        match input {
            InputValKind::Float => CoerceAction::Keep,
            InputValKind::Decimal => CoerceAction::DecimalToFloat,
            _ => CoerceAction::ToFloat,
        }
    }

    /// The core routine that computes Python's `str(v)` for a value of kind
    /// `input`. `str(s)` of a `str` is `s` itself.
    pub open spec fn py_str(input: InputValKind) -> CoerceAction {
        match input {
            InputValKind::Str => CoerceAction::Keep,
            _ => CoerceAction::ToString,
        }
    }

    /// `cls(v)` for a class `cmap` names.
    pub open spec fn py_call(cls: PyClass, input: InputValKind) -> CoerceAction {
        match cls {
            PyClass::Int => py_int(input),
            PyClass::Float => py_float(input),
            PyClass::Str => py_str(input),
        }
    }

    /// `cmap.get(target_range)` for `cmap = {"integer": int, "float": float, "string": str}`.
    pub open spec fn cmap_get(target_range: TargetTypeKind) -> Option<PyClass> {
        match target_range {
            TargetTypeKind::Integer => Some(PyClass::Int),
            TargetTypeKind::Float => Some(PyClass::Float),
            TargetTypeKind::String => Some(PyClass::Str),
            _ => None,
        }
    }

    // ── Datatype coercion: transcriptions of upstream ────────────────────────

    /// Transcription of `_to_decimal`'s dispatch (`transformer/transformer.py`
    /// L59-69):
    ///
    /// ```python
    /// if isinstance(v, Decimal):
    ///     d = v
    /// else:
    ///     d = Decimal(str(v))   # ValueError on InvalidOperation
    /// if not d.is_finite():
    ///     raise ValueError(...)
    /// return d
    /// ```
    ///
    /// A `Value::Decimal` is finite, so `d = v` returns it unchanged.
    pub open spec fn _to_decimal(v: InputValKind) -> CoerceAction {
        if v == InputValKind::Decimal {
            CoerceAction::Keep
        } else {
            CoerceAction::ToDecimal
        }
    }

    /// Transcription of `_to_bool`'s dispatch (`transformer/transformer.py`
    /// L91-97):
    ///
    /// ```python
    /// if not isinstance(v, str):
    ///     return bool(v)
    /// key = v.strip().lower()
    /// ...  # look up _BOOLEAN_STRINGS, else ValueError
    /// ```
    pub open spec fn _to_bool(v: InputValKind) -> CoerceAction {
        if v != InputValKind::Str {
            CoerceAction::ToBoolTruthy
        } else {
            CoerceAction::ParseBoolStr
        }
    }

    /// Transcription of `Transformer._coerce_datatype` for a value that is not
    /// a list or dict (`transformer/transformer.py` L703-722). The `None`
    /// target and the list / dict recursion are handled by core before this
    /// decision.
    ///
    /// ```python
    /// if target_range == "decimal":
    ///     return _to_decimal(v)
    /// if target_range == "boolean":
    ///     return _to_bool(v)
    /// cmap = {"integer": int, "float": float, "string": str}
    /// cls = cmap.get(target_range)
    /// if not cls:
    ///     return v
    /// if isinstance(v, cls):
    ///     return v
    /// return cls(v)
    /// ```
    pub open spec fn _coerce_datatype(target_range: TargetTypeKind, v: InputValKind) -> CoerceAction {
        if target_range == TargetTypeKind::Decimal {
            _to_decimal(v)
        } else if target_range == TargetTypeKind::Boolean {
            _to_bool(v)
        } else if cmap_get(target_range) is None {
            CoerceAction::Keep
        } else if py_isinstance(v, cmap_get(target_range)->0) {
            CoerceAction::Keep
        } else {
            py_call(cmap_get(target_range)->0, v)
        }
    }

    /// Transcription of the type branch of `ObjectTransformer.map_object`
    /// (`transformer/object_transformer.py` L401-413). Unlike
    /// `_coerce_datatype` it has no `isinstance` test, so `int(True)` is `1`.
    /// The `uri` / `curie` branches are applied by core afterwards.
    ///
    /// ```python
    /// if target_type:
    ///     if target_type == "string":
    ///         return str(source_obj)
    ///     if target_type == "integer":
    ///         return int(source_obj)
    ///     if target_type in {"float", "double"}:
    ///         return float(source_obj)
    ///     ...
    /// return source_obj
    /// ```
    pub open spec fn map_object_type_branch(
        target_type: TargetTypeKind,
        source_obj: InputValKind,
    ) -> CoerceAction {
        if target_type == TargetTypeKind::String {
            py_str(source_obj)
        } else if target_type == TargetTypeKind::Integer {
            py_int(source_obj)
        } else if target_type == TargetTypeKind::Float {
            py_float(source_obj)
        } else {
            CoerceAction::Keep
        }
    }

    /// Examples that tell the two transcriptions apart, and upstream's
    /// string parsing for booleans.
    pub proof fn lemma_coerce_examples()
        ensures
            // `isinstance(True, int)`: `_coerce_datatype` keeps a bool for `integer`...
            _coerce_datatype(TargetTypeKind::Integer, InputValKind::Bool) == CoerceAction::Keep,
            // ...but `map_object` calls `int(True)`.
            map_object_type_branch(TargetTypeKind::Integer, InputValKind::Bool)
                == CoerceAction::BoolToInt,
            // `_to_bool` parses a string rather than testing its truthiness.
            _coerce_datatype(TargetTypeKind::Boolean, InputValKind::Str) == CoerceAction::ParseBoolStr,
            _coerce_datatype(TargetTypeKind::Boolean, InputValKind::Int) == CoerceAction::ToBoolTruthy,
            // An unknown range passes the value through.
            _coerce_datatype(TargetTypeKind::Other, InputValKind::Str) == CoerceAction::Keep,
            // `str(None)` is `"None"`.
            _coerce_datatype(TargetTypeKind::String, InputValKind::Null) == CoerceAction::ToString,
            // `map_object` has no `boolean` or `decimal` branch.
            map_object_type_branch(TargetTypeKind::Boolean, InputValKind::Str) == CoerceAction::Keep,
            map_object_type_branch(TargetTypeKind::Decimal, InputValKind::Str) == CoerceAction::Keep,
    {
    }
}

// ── Verified executable functions: Enum resolution ───────────────────────────

/// `EnumIndex.resolve`: classify the number of keys a spelling matched.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == enum_index_resolve(count as nat),
))]
// UPSTREAM: utils/enum_index.py::EnumIndex.resolve
pub fn resolve_match_count(count: usize) -> EnumResolution {
    match count {
        0 => EnumResolution::Unresolved,
        1 => EnumResolution::Unique(0),
        _ => EnumResolution::Ambiguous,
    }
}

/// `EnumIndex.match`: the first tier, in the order `key`, `meaning`,
/// `title`, `alias`, that has the spelling decides, even if it is
/// [`EnumResolution::Ambiguous`] or a later tier has a different match.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == enum_index_match(seq![key_tier, meaning_tier, title_tier, alias_tier]),
))]
// UPSTREAM: utils/enum_index.py::EnumIndex.match
pub fn select_tier_resolution(
    key_tier: EnumResolution,
    meaning_tier: EnumResolution,
    title_tier: EnumResolution,
    alias_tier: EnumResolution,
) -> EnumResolution {
    #[cfg(verus_keep_ghost)]
    proof! {
        let tiers = seq![key_tier, meaning_tier, title_tier, alias_tier];
        reveal_with_fuel(enum_index_match, 5);
        assert(tiers.drop_first() =~= seq![meaning_tier, title_tier, alias_tier]);
        assert(tiers.drop_first().drop_first() =~= seq![title_tier, alias_tier]);
        assert(tiers.drop_first().drop_first().drop_first() =~= seq![alias_tier]);
        assert(tiers.drop_first().drop_first().drop_first().drop_first()
            =~= Seq::<EnumResolution>::empty());
    }
    if !matches!(key_tier, EnumResolution::Unresolved) {
        key_tier
    } else if !matches!(meaning_tier, EnumResolution::Unresolved) {
        meaning_tier
    } else if !matches!(title_tier, EnumResolution::Unresolved) {
        title_tier
    } else {
        alias_tier
    }
}

// ── Verified executable functions: Type-coercion dispatch ────────────────────

/// The scalar decision of `Transformer._coerce_datatype` for `(target, input)`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == _coerce_datatype(target, input),
))]
// UPSTREAM: transformer/transformer.py::Transformer._coerce_datatype
pub fn plan_scalar_coerce(target: TargetTypeKind, input: InputValKind) -> CoerceAction {
    match target {
        TargetTypeKind::Other => CoerceAction::Keep,
        TargetTypeKind::String => match input {
            InputValKind::Str => CoerceAction::Keep,
            InputValKind::Null
            | InputValKind::Bool
            | InputValKind::Int
            | InputValKind::BigInt
            | InputValKind::Float
            | InputValKind::Decimal
            | InputValKind::Temporal
            | InputValKind::Collection
            | InputValKind::Complex => CoerceAction::ToString,
        },
        TargetTypeKind::Integer => match input {
            InputValKind::Int | InputValKind::BigInt | InputValKind::Bool => CoerceAction::Keep,
            InputValKind::Decimal => CoerceAction::DecimalToInt,
            InputValKind::Float => CoerceAction::FloatToInt,
            InputValKind::Null
            | InputValKind::Str
            | InputValKind::Temporal
            | InputValKind::Collection
            | InputValKind::Complex => CoerceAction::ToInt,
        },
        TargetTypeKind::Float => match input {
            InputValKind::Float => CoerceAction::Keep,
            InputValKind::Decimal => CoerceAction::DecimalToFloat,
            InputValKind::Null
            | InputValKind::Bool
            | InputValKind::Int
            | InputValKind::BigInt
            | InputValKind::Str
            | InputValKind::Temporal
            | InputValKind::Collection
            | InputValKind::Complex => CoerceAction::ToFloat,
        },
        TargetTypeKind::Boolean => match input {
            InputValKind::Str => CoerceAction::ParseBoolStr,
            // `bool(v)`, a bool included: `bool(True)` is `True`.
            InputValKind::Null
            | InputValKind::Bool
            | InputValKind::Int
            | InputValKind::BigInt
            | InputValKind::Float
            | InputValKind::Decimal
            | InputValKind::Temporal
            | InputValKind::Collection
            | InputValKind::Complex => CoerceAction::ToBoolTruthy,
        },
        TargetTypeKind::Decimal => match input {
            InputValKind::Decimal => CoerceAction::Keep,
            InputValKind::Null
            | InputValKind::Bool
            | InputValKind::Int
            | InputValKind::BigInt
            | InputValKind::Float
            | InputValKind::Str
            | InputValKind::Temporal
            | InputValKind::Collection
            | InputValKind::Complex => CoerceAction::ToDecimal,
        },
    }
}

/// The type branch of `ObjectTransformer.map_object` for `(target, input)`:
/// `string`, `integer` (with `int(True) == 1` via `BoolToInt`) and `float`
/// (`double` maps to `Float`); all other targets pass through unchanged.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == map_object_type_branch(target, input),
))]
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer.map_object
pub fn plan_map_object_coerce(target: TargetTypeKind, input: InputValKind) -> CoerceAction {
    match target {
        TargetTypeKind::String => plan_scalar_coerce(TargetTypeKind::String, input),
        TargetTypeKind::Integer => match input {
            InputValKind::Bool => CoerceAction::BoolToInt,
            InputValKind::Null
            | InputValKind::Int
            | InputValKind::BigInt
            | InputValKind::Float
            | InputValKind::Decimal
            | InputValKind::Str
            | InputValKind::Temporal
            | InputValKind::Collection
            | InputValKind::Complex => plan_scalar_coerce(TargetTypeKind::Integer, input),
        },
        TargetTypeKind::Float => plan_scalar_coerce(TargetTypeKind::Float, input),
        TargetTypeKind::Boolean | TargetTypeKind::Decimal | TargetTypeKind::Other => {
            CoerceAction::Keep
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_TARGETS: [TargetTypeKind; 6] = [
        TargetTypeKind::String,
        TargetTypeKind::Integer,
        TargetTypeKind::Float,
        TargetTypeKind::Boolean,
        TargetTypeKind::Decimal,
        TargetTypeKind::Other,
    ];

    const ALL_INPUTS: [InputValKind; 10] = [
        InputValKind::Null,
        InputValKind::Bool,
        InputValKind::Int,
        InputValKind::BigInt,
        InputValKind::Float,
        InputValKind::Decimal,
        InputValKind::Str,
        InputValKind::Temporal,
        InputValKind::Collection,
        InputValKind::Complex,
    ];

    #[test]
    fn resolve_match_count_cases() {
        assert_eq!(resolve_match_count(0), EnumResolution::Unresolved);
        assert_eq!(resolve_match_count(1), EnumResolution::Unique(0));
        assert_eq!(resolve_match_count(2), EnumResolution::Ambiguous);
        assert_eq!(resolve_match_count(100), EnumResolution::Ambiguous);
    }

    #[test]
    fn tier_precedence_selects_first_non_unresolved() {
        let u = EnumResolution::Unresolved;
        let a = EnumResolution::Ambiguous;
        assert_eq!(
            select_tier_resolution(EnumResolution::Unique(0), a, EnumResolution::Unique(2), u),
            EnumResolution::Unique(0)
        );
        assert_eq!(
            select_tier_resolution(a, EnumResolution::Unique(1), u, u),
            a
        );
        assert_eq!(
            select_tier_resolution(u, EnumResolution::Unique(1), EnumResolution::Unique(2), u),
            EnumResolution::Unique(1)
        );
        assert_eq!(
            select_tier_resolution(u, u, EnumResolution::Unique(2), EnumResolution::Unique(3)),
            EnumResolution::Unique(2)
        );
        assert_eq!(
            select_tier_resolution(u, u, u, EnumResolution::Unique(3)),
            EnumResolution::Unique(3)
        );
        assert_eq!(select_tier_resolution(u, u, u, u), u);
    }

    #[test]
    fn exhaustive_coerce_dispatch_invariants() {
        for target in ALL_TARGETS {
            for input in ALL_INPUTS {
                let scalar = plan_scalar_coerce(target, input);
                let map_obj = plan_map_object_coerce(target, input);

                // Other target always passes through
                if target == TargetTypeKind::Other {
                    assert_eq!(scalar, CoerceAction::Keep);
                    assert_eq!(map_obj, CoerceAction::Keep);
                }

                // BoolToInt is exclusive to map_object_type_value on (Integer, Bool)
                assert_ne!(scalar, CoerceAction::BoolToInt);
                assert_eq!(
                    map_obj == CoerceAction::BoolToInt,
                    target == TargetTypeKind::Integer && input == InputValKind::Bool
                );
            }
        }
    }

    #[test]
    fn python_parity_integer_keeps_bool_but_map_object_converts_it() {
        assert_eq!(
            plan_scalar_coerce(TargetTypeKind::Integer, InputValKind::Bool),
            CoerceAction::Keep
        );
        assert_eq!(
            plan_map_object_coerce(TargetTypeKind::Integer, InputValKind::Bool),
            CoerceAction::BoolToInt
        );
    }
}
