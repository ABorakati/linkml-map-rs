//! Verified enum-literal resolution and type-coercion dispatch for
//! `linkml-map-core::enum_index` and `linkml-map-core::engine::coerce`.
//!
//! Covers two pure decision kernels:
//! 1. **Enum-literal resolution** (`EnumResolution`, `resolve_match_count`,
//!    `select_tier_resolution`): tracks whether a spelling matches zero
//!    (`Unresolved`), one (`Unique(id)`), or multiple distinct (`Ambiguous`)
//!    permissible values, and resolves the four-tier precedence
//!    `[key, expanded meaning, title, alias]`.
//! 2. **Target-range type-coercion dispatch table** (`TargetTypeKind` ×
//!    `InputValKind` -> `CoerceAction`): models `coerce_scalar` and
//!    `map_object_type_value` (`plan_map_object_coerce`).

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

/// Built-in target datatype recognized by `engine::coerce`.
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

/// Runtime value category for type-coercion dispatch.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum InputValKind {
    /// `Value::Null`
    Null,
    /// `Value::Bool`
    Bool,
    /// `Value::Int`
    Int,
    /// `Value::BigInt`
    BigInt,
    /// `Value::Float`
    Float,
    /// `Value::Decimal`
    Decimal,
    /// `Value::Str`
    Str,
    /// `Value::Temporal`
    Temporal,
    /// `Value::List`, `Value::Map`, `Value::Dict`, `Value::Tuple`, or `Value::Set`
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
    // ── Enum resolution specifications & lemmas ──────────────────────────────

    /// Pure specification of mapping a count of distinct matched keys to an [`EnumResolution`].
    pub open spec fn resolve_match_count_spec(count: usize) -> EnumResolution {
        if count == 0 {
            EnumResolution::Unresolved
        } else if count == 1 {
            EnumResolution::Unique(0)
        } else {
            EnumResolution::Ambiguous
        }
    }

    /// Pure specification of four-tier enum lookup precedence:
    /// `key` -> `meaning` -> `title` -> `alias`.
    /// The first non-`Unresolved` tier decides.
    pub open spec fn select_tier_resolution_spec(
        key_tier: EnumResolution,
        meaning_tier: EnumResolution,
        title_tier: EnumResolution,
        alias_tier: EnumResolution,
    ) -> EnumResolution {
        if key_tier != EnumResolution::Unresolved {
            key_tier
        } else if meaning_tier != EnumResolution::Unresolved {
            meaning_tier
        } else if title_tier != EnumResolution::Unresolved {
            title_tier
        } else {
            alias_tier
        }
    }

    /// **Tier precedence soundness:** the highest-precedence non-`Unresolved` tier
    /// always decides, and `Unresolved` is returned iff all four tiers are `Unresolved`.
    pub proof fn lemma_tier_precedence_soundness(
        key_tier: EnumResolution,
        meaning_tier: EnumResolution,
        title_tier: EnumResolution,
        alias_tier: EnumResolution,
    )
        ensures
            key_tier != EnumResolution::Unresolved
                ==> select_tier_resolution_spec(key_tier, meaning_tier, title_tier, alias_tier)
                    == key_tier,
            key_tier == EnumResolution::Unresolved && meaning_tier != EnumResolution::Unresolved
                ==> select_tier_resolution_spec(key_tier, meaning_tier, title_tier, alias_tier)
                    == meaning_tier,
            key_tier == EnumResolution::Unresolved
                && meaning_tier == EnumResolution::Unresolved
                && title_tier != EnumResolution::Unresolved
                ==> select_tier_resolution_spec(key_tier, meaning_tier, title_tier, alias_tier)
                    == title_tier,
            key_tier == EnumResolution::Unresolved
                && meaning_tier == EnumResolution::Unresolved
                && title_tier == EnumResolution::Unresolved
                ==> select_tier_resolution_spec(key_tier, meaning_tier, title_tier, alias_tier)
                    == alias_tier,
            (select_tier_resolution_spec(key_tier, meaning_tier, title_tier, alias_tier)
                == EnumResolution::Unresolved)
                <==> (key_tier == EnumResolution::Unresolved
                    && meaning_tier == EnumResolution::Unresolved
                    && title_tier == EnumResolution::Unresolved
                    && alias_tier == EnumResolution::Unresolved),
    {}

    // ── Type-coercion specifications & lemmas ────────────────────────────────

    /// Pure specification of `coerce_scalar` dispatch (`engine/coerce.rs`).
    ///
    /// Matches Python `Transformer._coerce_datatype` for scalar values, including:
    /// - `isinstance(True, int)` parity (`(Integer, Bool) => Keep`),
    /// - `TargetTypeKind::Other` silent passthrough,
    /// - same-type identity (`Keep`),
    /// - `Null` conversion inside `coerce_scalar` (e.g. `str(None) -> "None"`,
    ///   `bool(None) -> False`; top-level slot coercion guards `Null` separately
    ///   in core).
    pub open spec fn spec_plan_scalar_coerce(
        target: TargetTypeKind,
        input: InputValKind,
    ) -> CoerceAction {
        match target {
            TargetTypeKind::Other => CoerceAction::Keep,
            TargetTypeKind::String => match input {
                InputValKind::Str => CoerceAction::Keep,
                _ => CoerceAction::ToString,
            },
            TargetTypeKind::Integer => match input {
                InputValKind::Int | InputValKind::BigInt | InputValKind::Bool => CoerceAction::Keep,
                InputValKind::Decimal => CoerceAction::DecimalToInt,
                InputValKind::Float => CoerceAction::FloatToInt,
                _ => CoerceAction::ToInt,
            },
            TargetTypeKind::Float => match input {
                InputValKind::Float => CoerceAction::Keep,
                InputValKind::Decimal => CoerceAction::DecimalToFloat,
                _ => CoerceAction::ToFloat,
            },
            TargetTypeKind::Boolean => match input {
                InputValKind::Bool => CoerceAction::Keep,
                InputValKind::Str => CoerceAction::ParseBoolStr,
                _ => CoerceAction::ToBoolTruthy,
            },
            TargetTypeKind::Decimal => match input {
                InputValKind::Decimal => CoerceAction::Keep,
                _ => CoerceAction::ToDecimal,
            },
        }
    }

    /// Pure specification of `map_object_type_value` dispatch (`engine/coerce.rs`).
    ///
    /// Handles `string`, `integer`, and `float` (`double` is mapped to `Float` by
    /// the caller), with `int(True) == 1` (`BoolToInt`) for `(Integer, Bool)` and
    /// `Keep` for `Boolean`, `Decimal`, and `Other`.
    pub open spec fn spec_plan_map_object_coerce(
        target: TargetTypeKind,
        input: InputValKind,
    ) -> CoerceAction {
        match target {
            TargetTypeKind::String => spec_plan_scalar_coerce(TargetTypeKind::String, input),
            TargetTypeKind::Integer => match input {
                InputValKind::Bool => CoerceAction::BoolToInt,
                _ => spec_plan_scalar_coerce(TargetTypeKind::Integer, input),
            },
            TargetTypeKind::Float => spec_plan_scalar_coerce(TargetTypeKind::Float, input),
            TargetTypeKind::Boolean | TargetTypeKind::Decimal | TargetTypeKind::Other => {
                CoerceAction::Keep
            }
        }
    }

    /// Same-type identity, and `Other` passthrough for
    /// [`spec_plan_scalar_coerce`].
    pub proof fn lemma_scalar_coerce_soundness(target: TargetTypeKind, input: InputValKind)
        ensures
            // Unknown target range always passes through
            target == TargetTypeKind::Other ==> spec_plan_scalar_coerce(target, input) == CoerceAction::Keep,
            // Same-type identity
            (target == TargetTypeKind::String && input == InputValKind::Str)
                ==> spec_plan_scalar_coerce(target, input) == CoerceAction::Keep,
            (target == TargetTypeKind::Integer
                && (input == InputValKind::Int
                    || input == InputValKind::BigInt
                    || input == InputValKind::Bool))
                ==> spec_plan_scalar_coerce(target, input) == CoerceAction::Keep,
            (target == TargetTypeKind::Float && input == InputValKind::Float)
                ==> spec_plan_scalar_coerce(target, input) == CoerceAction::Keep,
            (target == TargetTypeKind::Boolean && input == InputValKind::Bool)
                ==> spec_plan_scalar_coerce(target, input) == CoerceAction::Keep,
            (target == TargetTypeKind::Decimal && input == InputValKind::Decimal)
                ==> spec_plan_scalar_coerce(target, input) == CoerceAction::Keep,
            // BoolToInt is exclusive to map_object_type_value
            spec_plan_scalar_coerce(target, input) != CoerceAction::BoolToInt,
    {}

    /// Soundness of [`spec_plan_map_object_coerce`]: `BoolToInt` fires iff
    /// `(Integer, Bool)`, and `Boolean`/`Decimal`/`Other` pass through unchanged.
    pub proof fn lemma_map_object_coerce_soundness(target: TargetTypeKind, input: InputValKind)
        ensures
            (spec_plan_map_object_coerce(target, input) == CoerceAction::BoolToInt)
                <==> (target == TargetTypeKind::Integer && input == InputValKind::Bool),
            (target == TargetTypeKind::Boolean
                || target == TargetTypeKind::Decimal
                || target == TargetTypeKind::Other)
                ==> spec_plan_map_object_coerce(target, input) == CoerceAction::Keep,
    {}
}

// ── Verified executable functions: Enum resolution ───────────────────────────

/// Classify a count of distinct matched permissible-value keys into [`EnumResolution`].
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == resolve_match_count_spec(count),
        (res == EnumResolution::Unresolved) <==> (count == 0),
        (res == EnumResolution::Unique(0)) <==> (count == 1),
        (res == EnumResolution::Ambiguous) <==> (count >= 2),
))]
pub fn resolve_match_count(count: usize) -> EnumResolution {
    match count {
        0 => EnumResolution::Unresolved,
        1 => EnumResolution::Unique(0),
        _ => EnumResolution::Ambiguous,
    }
}

/// Select the winning [`EnumResolution`] across the four lookup tiers:
/// `key` -> `meaning` -> `title` -> `alias`.
///
/// The first tier that is not [`EnumResolution::Unresolved`] decides, even if
/// it is [`EnumResolution::Ambiguous`] or a later tier has a different match.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == select_tier_resolution_spec(key_tier, meaning_tier, title_tier, alias_tier),
        key_tier != EnumResolution::Unresolved ==> res == key_tier,
        (key_tier == EnumResolution::Unresolved && meaning_tier != EnumResolution::Unresolved)
            ==> res == meaning_tier,
        (key_tier == EnumResolution::Unresolved
            && meaning_tier == EnumResolution::Unresolved
            && title_tier != EnumResolution::Unresolved)
            ==> res == title_tier,
        (key_tier == EnumResolution::Unresolved
            && meaning_tier == EnumResolution::Unresolved
            && title_tier == EnumResolution::Unresolved)
            ==> res == alias_tier,
))]
pub fn select_tier_resolution(
    key_tier: EnumResolution,
    meaning_tier: EnumResolution,
    title_tier: EnumResolution,
    alias_tier: EnumResolution,
) -> EnumResolution {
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

/// Plan scalar type coercion for `(target, input)` matching `engine::coerce::coerce_scalar`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_plan_scalar_coerce(target, input),
        target == TargetTypeKind::Other ==> res == CoerceAction::Keep,
        (target == TargetTypeKind::String && input == InputValKind::Str) ==> res == CoerceAction::Keep,
        (target == TargetTypeKind::Integer
            && (input == InputValKind::Int
                || input == InputValKind::BigInt
                || input == InputValKind::Bool))
            ==> res == CoerceAction::Keep,
        (target == TargetTypeKind::Float && input == InputValKind::Float) ==> res == CoerceAction::Keep,
        (target == TargetTypeKind::Boolean && input == InputValKind::Bool) ==> res == CoerceAction::Keep,
        (target == TargetTypeKind::Decimal && input == InputValKind::Decimal) ==> res == CoerceAction::Keep,
        res != CoerceAction::BoolToInt,
))]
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
            InputValKind::Bool => CoerceAction::Keep,
            InputValKind::Str => CoerceAction::ParseBoolStr,
            InputValKind::Null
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

/// Plan `map_object_type_value` coercion for `(target, input)`.
///
/// Mirrors Python `ObjectTransformer.map_object`'s type branch: `string`,
/// `integer` (with `int(True) == 1` via `BoolToInt`), and `float` (`double`
/// maps to `Float`); all other targets pass through unchanged (`Keep`).
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_plan_map_object_coerce(target, input),
        (res == CoerceAction::BoolToInt)
            <==> (target == TargetTypeKind::Integer && input == InputValKind::Bool),
        (target == TargetTypeKind::Boolean
            || target == TargetTypeKind::Decimal
            || target == TargetTypeKind::Other)
            ==> res == CoerceAction::Keep,
))]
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
