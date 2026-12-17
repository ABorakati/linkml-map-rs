//! Verified restricted-expression security gate for `linkml-map-core::expr`.
//!
//! Two pieces, both on the production path:
//!
//! - The **private-attribute rule** of the restricted evaluator
//!   (`expr/eval.rs`, `expr/syntax.rs`). Upstream's `_distributed_getattr`
//!   raises `NameError` for any attribute whose name starts with `_`; that
//!   covers dunders (`__class__`) and single-underscore names (`_x`) alike,
//!   and nothing else (`x_`, `func_code`, `format` are allowed). The rule does
//!   not depend on the evaluation mode. A [`PublicAttr`] can only be built by
//!   [`PublicAttr::new`], which refuses exactly those names, and the restricted
//!   evaluator's attribute lookups take a [`PublicAttr`], so the compiler
//!   rejects a lookup that skips the check.
//! - The **restricted / unrestricted dispatch** of `expr/gate.rs`
//!   (`ObjectTransformer._eval_expr`, `transform_enum`): when evaluation may
//!   fall back to the asteval-style interpreter.
//!
//! Not covered: the asteval-style interpreter (`expr/asteval/`), which
//! `unrestricted_eval` runs directly for a statement block and as the fallback.
//! It has upstream asteval's own attribute rule (`astutils.UNSAFE_ATTRS` and
//! names that both start and end with `__`), so `src._x` and `src.__x` are
//! allowed there, as upstream. That rule is not verified.

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;
#[cfg(verus_keep_ghost)]
use vstd::string::*;
#[cfg(verus_keep_ghost)]
use vstd::utf8::*;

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

/// The restricted evaluator refused an attribute name because it starts with
/// `_`. Core turns this into upstream's `NameError` text.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct PrivateAttr;

/// An attribute name the restricted evaluator may look up: one that does not
/// start with `_`.
///
/// The field is private and [`PublicAttr::new`] is the only constructor, so
/// every value satisfies the type invariant [`PublicAttr::inv`]. Code that
/// reads an attribute in the restricted evaluator takes a `PublicAttr`, which
/// makes the private-name check impossible to skip.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct PublicAttr<'a> {
    name: &'a str,
}

crate::verus_only! {
    /// The attribute names upstream refuses: `if attr.startswith("_"): raise
    /// NameError(...)`. Stated on Unicode scalar values, as Python's
    /// `str.startswith` compares code points.
    // UPSTREAM: utils/eval_utils.py::_distributed_getattr
    pub open spec fn spec_is_private_attr(name: Seq<char>) -> bool {
        name.len() > 0 && name[0] == '_'
    }

    impl<'a> PublicAttr<'a> {
        /// The name as code points.
        pub closed spec fn view(self) -> Seq<char> {
            self.name@
        }

        /// Every `PublicAttr` names a non-private attribute.
        #[verifier::type_invariant]
        pub closed spec fn inv(self) -> bool {
            !spec_is_private_attr(self.name@)
        }
    }

    /// The UTF-8 bridge: a non-empty string starts with the character `_` iff
    /// its UTF-8 encoding starts with the byte `0x5F`. A non-ASCII first
    /// character encodes to a leading byte `>= 0xC0`, so it can never be
    /// mistaken for `_`, and `_` is never hidden behind a multi-byte prefix.
    pub proof fn lemma_private_iff_first_byte(chars: Seq<char>)
        ensures
            spec_is_private_attr(chars)
                <==> (encode_utf8(chars).len() > 0 && encode_utf8(chars)[0] == 0x5Fu8),
    {
        if chars.len() > 0 {
            let c = chars[0];
            let s = c as u32;
            let rest = encode_utf8(chars.drop_first());
            char_is_scalar(c);
            assert(encode_utf8(chars) == encode_scalar(s) + rest);
            let b0 = encode_scalar(s)[0];
            assert(encode_utf8(chars)[0] == b0);
            if has_width_1_encoding(s) {
                assert(b0 == leading_byte_width_1(s));
                assert(((s & 0x7F) as u8 == 0x5Fu8) <==> s == 0x5Fu32) by (bit_vector)
                    requires s <= 0x7Fu32;
                char_u32_cast(c, s);
                char_u32_cast('_', 0x5Fu32);
            } else if has_width_2_encoding(s) {
                assert(b0 == leading_byte_width_2(s));
                assert(0xC0u8 | ((s >> 6) & 0x1F) as u8 != 0x5Fu8) by (bit_vector);
                assert(c != '_');
            } else if has_width_3_encoding(s) {
                assert(b0 == leading_byte_width_3(s));
                assert(0xE0u8 | ((s >> 12) & 0x0F) as u8 != 0x5Fu8) by (bit_vector);
                assert(c != '_');
            } else {
                assert(b0 == leading_byte_width_4(s));
                assert(0xF0u8 | ((s >> 18) & 0x7) as u8 != 0x5Fu8) by (bit_vector);
                assert(c != '_');
            }
        }
    }

    /// Examples of the rule, including upstream's `_distributed_getattr`
    /// doctest name `_secret`.
    pub proof fn lemma_private_attr_examples()
        ensures
            spec_is_private_attr(seq!['_', '_', 'c', 'l', 'a', 's', 's', '_', '_']),
            spec_is_private_attr(seq!['_', 'x']),
            spec_is_private_attr(seq!['_', 's', 'e', 'c', 'r', 'e', 't']),
            spec_is_private_attr(seq!['_']),
            spec_is_private_attr(seq!['_', 'é']),
            !spec_is_private_attr(seq!['x', '_']),
            !spec_is_private_attr(seq!['n', 'a', 'm', 'e']),
            !spec_is_private_attr(Seq::<char>::empty()),
            !spec_is_private_attr(seq!['é', '_']),
            // U+FF3F FULLWIDTH LOW LINE: NFKC-normalises to `_`, but Python
            // refuses it as the first character of an identifier, so it never
            // reaches `_distributed_getattr`; the rule itself does not match it.
            !spec_is_private_attr(seq!['\u{FF3F}', 'a']),
    {
    }

    /// The UTF-8 bridge on non-ASCII examples: `é` encodes to `C3 A9` and
    /// `_é` to `5F C3 A9`.
    pub proof fn lemma_private_attr_utf8_examples()
        ensures
            encode_utf8(seq!['é'])[0] == 0xC3u8,
            encode_utf8(seq!['_', 'é'])[0] == 0x5Fu8,
            encode_utf8(seq!['é', '_'])[0] != 0x5Fu8,
    {
        lemma_private_iff_first_byte(seq!['é']);
        lemma_private_iff_first_byte(seq!['_', 'é']);
        lemma_private_iff_first_byte(seq!['é', '_']);
        assert(encode_utf8(seq!['é']) == encode_scalar(0xE9u32) + encode_utf8(seq!['é'].drop_first()));
        assert(encode_scalar(0xE9u32)[0] == 0xC3u8) by (compute_only);
    }
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
impl<'a> PublicAttr<'a> {
    /// Check `name` against the restricted evaluator's attribute rule.
    ///
    /// `Ok` exactly when `name` does not start with `_`; the check reads one
    /// byte, which [`lemma_private_iff_first_byte`] shows is the same as
    /// upstream's code-point `startswith`.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures
            res.is_err() <==> spec_is_private_attr(name@),
            res matches Ok(p) ==> p@ == name@,
    ))]
    // UPSTREAM: utils/eval_utils.py::_distributed_getattr
    pub fn new(name: &'a str) -> Result<Self, PrivateAttr> {
        let bytes = name.as_bytes();
        #[cfg(verus_keep_ghost)]
        proof! {
            lemma_private_iff_first_byte(name@);
        }
        if !bytes.is_empty() && bytes[0] == b'_' {
            Err(PrivateAttr)
        } else {
            Ok(PublicAttr { name })
        }
    }

    /// The checked name: never one that starts with `_`.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures
            res@ == self@,
            !spec_is_private_attr(res@),
    ))]
    pub fn as_str(&self) -> &'a str {
        #[cfg(verus_keep_ghost)]
        proof! {
            use_type_invariant(self);
        }
        self.name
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
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._eval_expr
pub fn slot_pre_dispatch(mode: GateMode, is_program: bool) -> SlotPreDispatch {
    match mode {
        GateMode::Unrestricted if is_program => SlotPreDispatch::RunUnrestrictedProgram,
        _ => SlotPreDispatch::RunRestricted,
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
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._eval_expr
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer.transform_enum
pub fn on_restricted_error(mode: GateMode, is_restricted_rejection: bool) -> ErrorDisposition {
    match mode {
        GateMode::Unrestricted if is_restricted_rejection => {
            ErrorDisposition::FallbackToUnrestricted
        }
        _ => ErrorDisposition::Propagate,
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
    fn public_attr_refuses_exactly_a_leading_underscore() {
        for private in ["__class__", "__", "_x", "_", "_secret", "_é", "__x"] {
            assert_eq!(PublicAttr::new(private), Err(PrivateAttr), "{private}");
        }
        for public in [
            "x_",
            "name",
            "",
            "é",
            "é_",
            "func_code",
            "format",
            "\u{FF3F}a",
        ] {
            assert_eq!(
                PublicAttr::new(public).map(|p| p.as_str()),
                Ok(public),
                "{public}"
            );
        }
    }

    #[test]
    fn dispatch_matches_expr_gate_policy() {
        assert_eq!(gate_mode_from_bool(false), GateMode::Restricted);
        assert_eq!(gate_mode_from_bool(true), GateMode::Unrestricted);

        assert_eq!(
            slot_pre_dispatch(GateMode::Restricted, false),
            SlotPreDispatch::RunRestricted
        );
        assert_eq!(
            slot_pre_dispatch(GateMode::Restricted, true),
            SlotPreDispatch::RunRestricted
        );
        assert_eq!(
            slot_pre_dispatch(GateMode::Unrestricted, false),
            SlotPreDispatch::RunRestricted
        );
        assert_eq!(
            slot_pre_dispatch(GateMode::Unrestricted, true),
            SlotPreDispatch::RunUnrestrictedProgram
        );

        assert_eq!(
            on_restricted_error(GateMode::Restricted, false),
            ErrorDisposition::Propagate
        );
        assert_eq!(
            on_restricted_error(GateMode::Restricted, true),
            ErrorDisposition::Propagate
        );
        assert_eq!(
            on_restricted_error(GateMode::Unrestricted, false),
            ErrorDisposition::Propagate
        );
        assert_eq!(
            on_restricted_error(GateMode::Unrestricted, true),
            ErrorDisposition::FallbackToUnrestricted
        );

        assert_eq!(fallback_action(true), FallbackAction::EvalProgram);
        assert_eq!(fallback_action(false), FallbackAction::YieldNull);
    }
}
