//! Verified restricted-expression security gate for `linkml-map-core::expr::gate`.
//!
//! Mirrors the restricted / unrestricted evaluation split of upstream
//! `linkml_map.transformer.object_transformer.ObjectTransformer._eval_expr`,
//! `transform_enum`, `eval_utils.eval_expr_with_mapping`, and
//! `eval_utils._distributed_getattr`:
//!
//! - [`GateMode::Restricted`] (default) never bypasses the restricted evaluator
//!   for statement blocks, never falls back to `asteval` on a rejection, and
//!   forbids every disallowed syntax/evaluation construct including dunder and
//!   private attribute access.
//! - [`GateMode::Unrestricted`] permits statement blocks and `asteval` fallback
//!   on restricted rejections, while still rejecting dunder/private attribute
//!   access and non-caught errors.

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// Evaluation security mode: mirrors `EvalMode.unrestricted` (`false` = restricted,
/// `true` = unrestricted).
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum GateMode {
    /// Restricted (`simpleeval`-equivalent) mode: upstream default.
    Restricted,
    /// Unrestricted (`asteval`-equivalent) mode: `--unrestricted-eval`.
    Unrestricted,
}

/// Syntax or evaluation construct inspected by the expression security gate.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ConstructKind {
    /// Ordinary single expression allowed in both restricted and unrestricted modes.
    AllowedExpr,
    /// Dunder attribute access (`__...`), rejected in restricted (and unrestricted) mode.
    DunderAttr,
    /// Single-underscore private attribute access (`_...`), rejected in both modes
    /// (upstream `_distributed_getattr` raises `NameError`, which `_eval_expr` never catches).
    PrivateAttr,
    /// Multi-statement program block (shortcut to `asteval` only in unrestricted slot gate).
    StatementBlock,
    /// Attribute access on a comprehension-bound name with no outer binding.
    ComprehensionAttr,
    /// Lambda expression.
    Lambda,
    /// Assignment statement/expression.
    Assignment,
    /// Call to a disallowed / unknown function.
    DisallowedCall,
    /// General restricted-evaluator rejection (`ExprError::Eval`: upstream
    /// `InvalidExpression` / `TypeError` / `ValueError`).
    RestrictedRejection,
}

/// Security policy violation returned when a construct is forbidden in the active [`GateMode`].
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum GateViolation {
    /// Attempted access to a dunder (`__...`) attribute.
    DunderAttr,
    /// Attempted access to a private (`_...`) attribute.
    PrivateAttr,
    /// Multi-statement block rejected in restricted mode.
    StatementBlock,
    /// Attribute access on a comprehension-bound name rejected in restricted mode.
    ComprehensionAttr,
    /// Lambda rejected in restricted mode.
    Lambda,
    /// Assignment rejected in restricted mode.
    Assignment,
    /// Disallowed call rejected in restricted mode.
    DisallowedCall,
    /// General restricted-evaluator rejection.
    RestrictedRejection,
}

/// Pre-evaluation dispatch decision for `eval_parsed_gated` (slot expressions).
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SlotPreDispatch {
    /// Run the restricted evaluator first.
    RunRestricted,
    /// Bypass directly to the unrestricted statement-block interpreter.
    RunUnrestrictedProgram,
}

/// Post-error disposition when the restricted evaluator returns `Err(e)`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ErrorDisposition {
    /// Propagate the error as-is to the caller.
    Propagate,
    /// Retry via the unrestricted fallback (`asteval`).
    FallbackToUnrestricted,
}

/// Action taken inside `unrestricted_fallback` for a parsed expression.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum FallbackAction {
    /// Execute the statement program with undefined names swallowed.
    EvalProgram,
    /// A single expression or `None` literal leaves `target` unset and yields `Value::Null`.
    YieldNull,
}

crate::verus_only! {
    /// Specification of `is_dunder_bytes`: starts with `"__"` (`b'_'`, `b'_'`).
    pub open spec fn spec_is_dunder(name: Seq<u8>) -> bool {
        name.len() >= 2 && name[0] == b'_' && name[1] == b'_'
    }

    /// Specification of `is_private_attr_bytes`: starts with `'_'` (`b'_'`).
    pub open spec fn spec_is_private_attr(name: Seq<u8>) -> bool {
        name.len() >= 1 && name[0] == b'_'
    }

    /// Specification of `classify_attr_bytes`.
    pub open spec fn spec_classify_attr(name: Seq<u8>) -> ConstructKind {
        if spec_is_dunder(name) {
            ConstructKind::DunderAttr
        } else if spec_is_private_attr(name) {
            ConstructKind::PrivateAttr
        } else {
            ConstructKind::AllowedExpr
        }
    }

    /// Whether `kind` is forbidden in `GateMode::Restricted`.
    pub open spec fn is_forbidden_restricted(kind: ConstructKind) -> bool {
        kind != ConstructKind::AllowedExpr
    }

    /// Whether `kind` is forbidden in the given `mode`.
    ///
    /// - In `Restricted`, every non-`AllowedExpr` construct is forbidden.
    /// - In `Unrestricted`, dunder and private attributes remain forbidden
    ///   (matching upstream `_distributed_getattr` and `asteval` safety checks).
    pub open spec fn is_forbidden(mode: GateMode, kind: ConstructKind) -> bool {
        match mode {
            GateMode::Restricted => is_forbidden_restricted(kind),
            GateMode::Unrestricted => match kind {
                ConstructKind::DunderAttr | ConstructKind::PrivateAttr => true,
                _ => false,
            },
        }
    }

    /// Expected `GateViolation` for a forbidden construct (or `None` when allowed).
    pub open spec fn expected_check_construct(
        mode: GateMode,
        kind: ConstructKind,
    ) -> Result<(), GateViolation> {
        if !is_forbidden(mode, kind) {
            Ok(())
        } else {
            match kind {
                ConstructKind::DunderAttr => Err(GateViolation::DunderAttr),
                ConstructKind::PrivateAttr => Err(GateViolation::PrivateAttr),
                ConstructKind::StatementBlock => Err(GateViolation::StatementBlock),
                ConstructKind::ComprehensionAttr => Err(GateViolation::ComprehensionAttr),
                ConstructKind::Lambda => Err(GateViolation::Lambda),
                ConstructKind::Assignment => Err(GateViolation::Assignment),
                ConstructKind::DisallowedCall => Err(GateViolation::DisallowedCall),
                ConstructKind::RestrictedRejection => Err(GateViolation::RestrictedRejection),
                ConstructKind::AllowedExpr => Ok(()),
            }
        }
    }

    /// Every dunder attribute is also a private attribute, and is always forbidden
    /// in `GateMode::Restricted` (and `GateMode::Unrestricted`).
    pub proof fn lemma_dunder_always_rejected(name: Seq<u8>)
        requires
            spec_is_dunder(name),
        ensures
            spec_is_private_attr(name),
            spec_classify_attr(name) == ConstructKind::DunderAttr,
            is_forbidden_restricted(spec_classify_attr(name)),
            is_forbidden(GateMode::Restricted, spec_classify_attr(name)),
            is_forbidden(GateMode::Unrestricted, spec_classify_attr(name)),
            expected_check_construct(GateMode::Restricted, spec_classify_attr(name))
                == Err(GateViolation::DunderAttr),
    {}

    /// Monotonicity: `Restricted` is strictly at least as restrictive as `Unrestricted`.
    pub proof fn lemma_restricted_stricter_than_unrestricted(kind: ConstructKind)
        ensures
            is_forbidden(GateMode::Unrestricted, kind)
                ==> is_forbidden(GateMode::Restricted, kind),
            !is_forbidden(GateMode::Restricted, kind)
                ==> !is_forbidden(GateMode::Unrestricted, kind),
    {}

    /// Loop invariant for `check_constructs`.
    pub open spec fn check_constructs_inv(
        mode: GateMode,
        kinds: Seq<ConstructKind>,
        i: usize,
    ) -> bool {
        0 <= i <= kinds.len()
            && forall|k: int| 0 <= k < i ==> !is_forbidden(mode, #[trigger] kinds[k])
    }
}

/// Convert `EvalMode.unrestricted` boolean to a [`GateMode`].
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        (res == GateMode::Unrestricted) <==> unrestricted,
        (res == GateMode::Restricted) <==> !unrestricted,
))]
pub fn gate_mode_from_bool(unrestricted: bool) -> GateMode {
    if unrestricted {
        GateMode::Unrestricted
    } else {
        GateMode::Restricted
    }
}

/// Returns `true` iff `name` starts with `"__"` (`b'_'`, `b'_'`).
///
/// Total and panic-free for all byte slices, including empty and 1-byte slices.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res <==> spec_is_dunder(name@),
        name.len() < 2 ==> !res,
))]
pub fn is_dunder_bytes(name: &[u8]) -> bool {
    name.len() >= 2 && name[0] == b'_' && name[1] == b'_'
}

/// Returns `true` iff `name` starts with `'_'` (`b'_'`), matching upstream
/// `_distributed_getattr`'s private-attribute rejection.
///
/// Total and panic-free for all byte slices, including empty slices.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res <==> spec_is_private_attr(name@),
        name.len() == 0 ==> !res,
        spec_is_dunder(name@) ==> res,
))]
pub fn is_private_attr_bytes(name: &[u8]) -> bool {
    !name.is_empty() && name[0] == b'_'
}

/// Classify an attribute name (as UTF-8 bytes) into its [`ConstructKind`].
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_classify_attr(name@),
        spec_is_dunder(name@) ==> res == ConstructKind::DunderAttr,
        spec_is_private_attr(name@) ==> is_forbidden_restricted(res),
        !spec_is_private_attr(name@) ==> res == ConstructKind::AllowedExpr,
))]
pub fn classify_attr_bytes(name: &[u8]) -> ConstructKind {
    if is_dunder_bytes(name) {
        ConstructKind::DunderAttr
    } else if is_private_attr_bytes(name) {
        ConstructKind::PrivateAttr
    } else {
        ConstructKind::AllowedExpr
    }
}

/// Check a single [`ConstructKind`] against the active [`GateMode`].
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == expected_check_construct(mode, kind),
        res.is_ok() <==> !is_forbidden(mode, kind),
        res.is_err() <==> is_forbidden(mode, kind),
        mode == GateMode::Restricted ==> (res.is_ok() <==> !is_forbidden_restricted(kind)),
        kind == ConstructKind::DunderAttr ==> res == Err(GateViolation::DunderAttr),
        kind == ConstructKind::PrivateAttr ==> res == Err(GateViolation::PrivateAttr),
))]
pub fn check_construct(mode: GateMode, kind: ConstructKind) -> Result<(), GateViolation> {
    match kind {
        ConstructKind::AllowedExpr => Ok(()),
        ConstructKind::DunderAttr => Err(GateViolation::DunderAttr),
        ConstructKind::PrivateAttr => Err(GateViolation::PrivateAttr),
        ConstructKind::StatementBlock => match mode {
            GateMode::Restricted => Err(GateViolation::StatementBlock),
            GateMode::Unrestricted => Ok(()),
        },
        ConstructKind::ComprehensionAttr => match mode {
            GateMode::Restricted => Err(GateViolation::ComprehensionAttr),
            GateMode::Unrestricted => Ok(()),
        },
        ConstructKind::Lambda => match mode {
            GateMode::Restricted => Err(GateViolation::Lambda),
            GateMode::Unrestricted => Ok(()),
        },
        ConstructKind::Assignment => match mode {
            GateMode::Restricted => Err(GateViolation::Assignment),
            GateMode::Unrestricted => Ok(()),
        },
        ConstructKind::DisallowedCall => match mode {
            GateMode::Restricted => Err(GateViolation::DisallowedCall),
            GateMode::Unrestricted => Ok(()),
        },
        ConstructKind::RestrictedRejection => match mode {
            GateMode::Restricted => Err(GateViolation::RestrictedRejection),
            GateMode::Unrestricted => Ok(()),
        },
    }
}

/// Check an attribute name (as UTF-8 bytes) against the active [`GateMode`].
///
/// Any attribute starting with `"__"` is guaranteed to return `Err(GateViolation::DunderAttr)`
/// in `GateMode::Restricted` (and `GateMode::Unrestricted`).
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == expected_check_construct(mode, spec_classify_attr(name@)),
        spec_is_dunder(name@) ==> res == Err(GateViolation::DunderAttr),
        spec_is_private_attr(name@) ==> res.is_err(),
        !spec_is_private_attr(name@) ==> res.is_ok(),
))]
pub fn check_attr_bytes(mode: GateMode, name: &[u8]) -> Result<(), GateViolation> {
    check_construct(mode, classify_attr_bytes(name))
}

/// Check an entire slice of [`ConstructKind`]s against the active [`GateMode`].
///
/// Proves **non-bypassability**: in `GateMode::Restricted`, `check_constructs(Restricted, kinds).is_ok()`
/// implies that ZERO elements in `kinds` are forbidden (`!is_forbidden_restricted(kinds[i])` for all `i`).
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res.is_ok() <==> (forall|i: int| 0 <= i < kinds.len() ==> !is_forbidden(mode, #[trigger] kinds@[i])),
        mode == GateMode::Restricted && res.is_ok() ==> (
            forall|i: int| 0 <= i < kinds.len() ==> !is_forbidden_restricted(#[trigger] kinds@[i])
        ),
        res.is_err() <==> (exists|i: int| 0 <= i < kinds.len() && is_forbidden(mode, #[trigger] kinds@[i])),
))]
pub fn check_constructs(mode: GateMode, kinds: &[ConstructKind]) -> Result<(), GateViolation> {
    let mut i: usize = 0;
    while i < kinds.len() {
        #[cfg(verus_keep_ghost)]
        invariant([check_constructs_inv(mode, kinds.view(), i)]);
        #[cfg(verus_keep_ghost)]
        decreases(kinds.len() - i);

        let r = check_construct(mode, kinds[i]);
        if let Err(v) = r {
            return Err(v);
        }
        i += 1;
    }
    Ok(())
}

/// Pre-evaluation dispatch for slot expressions (`eval_parsed_gated`).
///
/// Only a `Program` in `GateMode::Unrestricted` bypasses directly to `asteval`;
/// in `GateMode::Restricted`, every parsed expression runs through the restricted evaluator.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        (res == SlotPreDispatch::RunUnrestrictedProgram)
            <==> (mode == GateMode::Unrestricted && is_program),
        (res == SlotPreDispatch::RunRestricted)
            <==> (mode == GateMode::Restricted || !is_program),
        mode == GateMode::Restricted ==> res == SlotPreDispatch::RunRestricted,
))]
pub fn slot_pre_dispatch(mode: GateMode, is_program: bool) -> SlotPreDispatch {
    if is_program && check_construct(mode, ConstructKind::StatementBlock).is_ok() {
        SlotPreDispatch::RunUnrestrictedProgram
    } else {
        SlotPreDispatch::RunRestricted
    }
}

/// Decide whether a restricted-evaluator error triggers the unrestricted fallback.
///
/// Mirrors `ObjectTransformer._eval_expr` and `transform_enum`:
/// - In `GateMode::Restricted`, errors are ALWAYS propagated (non-bypassable).
/// - In `GateMode::Unrestricted`, only `is_restricted_rejection` errors fall back;
///   uncaught errors (including private-attribute `NameError`, `IndexError`, `KeyError`,
///   `AttributeError`, `ZeroDivisionError`, `RecursionError`) always propagate.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        (res == ErrorDisposition::FallbackToUnrestricted)
            <==> (mode == GateMode::Unrestricted && is_restricted_rejection),
        (res == ErrorDisposition::Propagate)
            <==> (mode == GateMode::Restricted || !is_restricted_rejection),
        mode == GateMode::Restricted ==> res == ErrorDisposition::Propagate,
        !is_restricted_rejection ==> res == ErrorDisposition::Propagate,
))]
pub fn on_restricted_error(mode: GateMode, is_restricted_rejection: bool) -> ErrorDisposition {
    if is_restricted_rejection && check_construct(mode, ConstructKind::RestrictedRejection).is_ok()
    {
        ErrorDisposition::FallbackToUnrestricted
    } else {
        ErrorDisposition::Propagate
    }
}

/// Decide what `unrestricted_fallback` does for a parsed expression.
///
/// Statement programs execute with undefined names swallowed; single expressions
/// and `None` literals leave `target` unset and yield `Value::Null`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        (res == FallbackAction::EvalProgram) <==> is_program,
        (res == FallbackAction::YieldNull) <==> !is_program,
))]
pub fn fallback_action(is_program: bool) -> FallbackAction {
    if is_program {
        FallbackAction::EvalProgram
    } else {
        FallbackAction::YieldNull
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dunder_and_private_bytes_total_and_exact() {
        assert!(!is_dunder_bytes(b""));
        assert!(!is_dunder_bytes(b"_"));
        assert!(!is_dunder_bytes(b"a"));
        assert!(!is_dunder_bytes(b"_a"));
        assert!(!is_dunder_bytes(b"a_"));
        assert!(is_dunder_bytes(b"__"));
        assert!(is_dunder_bytes(b"__class__"));
        assert!(is_dunder_bytes(b"__globals__"));
        assert!(is_dunder_bytes(b"__x"));

        assert!(!is_private_attr_bytes(b""));
        assert!(!is_private_attr_bytes(b"foo"));
        assert!(is_private_attr_bytes(b"_"));
        assert!(is_private_attr_bytes(b"_priv"));
        assert!(is_private_attr_bytes(b"__class__"));
    }

    #[test]
    fn attr_check_rejects_dunder_and_private_in_both_modes() {
        for mode in [GateMode::Restricted, GateMode::Unrestricted] {
            assert_eq!(check_attr_bytes(mode, b"__class__"), Err(GateViolation::DunderAttr));
            assert_eq!(check_attr_bytes(mode, b"__"), Err(GateViolation::DunderAttr));
            assert_eq!(check_attr_bytes(mode, b"_secret"), Err(GateViolation::PrivateAttr));
            assert_eq!(check_attr_bytes(mode, b"_"), Err(GateViolation::PrivateAttr));
            assert_eq!(check_attr_bytes(mode, b"normal"), Ok(()));
            assert_eq!(check_attr_bytes(mode, b""), Ok(()));
        }
    }

    #[test]
    fn check_constructs_non_bypassable_in_restricted() {
        let all_allowed = [ConstructKind::AllowedExpr, ConstructKind::AllowedExpr];
        assert_eq!(check_constructs(GateMode::Restricted, &[]), Ok(()));
        assert_eq!(check_constructs(GateMode::Restricted, &all_allowed), Ok(()));

        let forbidden = [
            (ConstructKind::DunderAttr, GateViolation::DunderAttr),
            (ConstructKind::PrivateAttr, GateViolation::PrivateAttr),
            (ConstructKind::StatementBlock, GateViolation::StatementBlock),
            (ConstructKind::ComprehensionAttr, GateViolation::ComprehensionAttr),
            (ConstructKind::Lambda, GateViolation::Lambda),
            (ConstructKind::Assignment, GateViolation::Assignment),
            (ConstructKind::DisallowedCall, GateViolation::DisallowedCall),
            (ConstructKind::RestrictedRejection, GateViolation::RestrictedRejection),
        ];
        for (kind, expected) in forbidden {
            let seq = [ConstructKind::AllowedExpr, kind, ConstructKind::AllowedExpr];
            assert_eq!(check_constructs(GateMode::Restricted, &seq), Err(expected));
        }

        // Unrestricted allows statement/fallback constructs, still rejects dunder/private.
        assert_eq!(
            check_constructs(
                GateMode::Unrestricted,
                &[
                    ConstructKind::AllowedExpr,
                    ConstructKind::StatementBlock,
                    ConstructKind::ComprehensionAttr,
                    ConstructKind::Lambda,
                    ConstructKind::Assignment,
                    ConstructKind::DisallowedCall,
                    ConstructKind::RestrictedRejection,
                ],
            ),
            Ok(())
        );
        assert_eq!(
            check_constructs(
                GateMode::Unrestricted,
                &[ConstructKind::StatementBlock, ConstructKind::DunderAttr],
            ),
            Err(GateViolation::DunderAttr)
        );
    }

    #[test]
    fn dispatch_matches_expr_gate_policy() {
        assert_eq!(gate_mode_from_bool(false), GateMode::Restricted);
        assert_eq!(gate_mode_from_bool(true), GateMode::Unrestricted);

        assert_eq!(slot_pre_dispatch(GateMode::Restricted, false), SlotPreDispatch::RunRestricted);
        assert_eq!(slot_pre_dispatch(GateMode::Restricted, true), SlotPreDispatch::RunRestricted);
        assert_eq!(slot_pre_dispatch(GateMode::Unrestricted, false), SlotPreDispatch::RunRestricted);
        assert_eq!(
            slot_pre_dispatch(GateMode::Unrestricted, true),
            SlotPreDispatch::RunUnrestrictedProgram
        );

        assert_eq!(on_restricted_error(GateMode::Restricted, false), ErrorDisposition::Propagate);
        assert_eq!(on_restricted_error(GateMode::Restricted, true), ErrorDisposition::Propagate);
        assert_eq!(on_restricted_error(GateMode::Unrestricted, false), ErrorDisposition::Propagate);
        assert_eq!(
            on_restricted_error(GateMode::Unrestricted, true),
            ErrorDisposition::FallbackToUnrestricted
        );

        assert_eq!(fallback_action(true), FallbackAction::EvalProgram);
        assert_eq!(fallback_action(false), FallbackAction::YieldNull);
    }
}
