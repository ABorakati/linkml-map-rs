//! Error type for the restricted expression evaluator.

use linkml_map_verified::expr_gate::ExprErrorKind;
use thiserror::Error;

/// Errors raised while lexing, parsing, or evaluating an expression.
///
/// Note: an *unbound variable* is NOT an error — it resolves to
/// [`crate::value::Value::Null`] (SQL-style). These errors correspond to the
/// Python paths that raise `ValueError`/`TypeError`/`NameError`/
/// `InvalidExpression`.
#[derive(Debug, Clone, Error, PartialEq)]
pub enum ExprError {
    /// Lexing failed (unexpected character, unterminated string, ...).
    #[error("lex error: {0}")]
    Lex(String),

    /// Parsing failed (unexpected token, bad `{}` contents, ...).
    #[error("parse error: {0}")]
    Parse(String),

    /// Evaluation failed (unknown function, bad arity, bad operand, ...).
    ///
    /// These are the failures upstream raises as `InvalidExpression`,
    /// `TypeError` or `ValueError`, the three classes
    /// `ObjectTransformer._eval_expr` catches: re-raised in restricted mode,
    /// swallowed into the unrestricted (asteval) fallback otherwise. See
    /// [`ExprError::is_restricted_rejection`].
    #[error("eval error: {0}")]
    Eval(String),

    /// Evaluation failed with an exception upstream does **not** catch:
    /// `IndexError`, `KeyError`, `AttributeError` or a private-attribute
    /// `NameError`. Displays exactly like [`ExprError::Eval`] but propagates in
    /// both evaluation modes, past the unrestricted fallback.
    #[error("eval error: {0}")]
    Uncaught(String),

    /// A name that has no binding was read. Displays exactly like
    /// [`ExprError::Eval`]; it is a separate variant so the statement
    /// interpreter can tell an undefined name (Python `NameError`, which
    /// upstream re-raises) from every other evaluation error (which asteval
    /// swallows). See [`crate::expr::stmt::Program::eval`].
    #[error("eval error: {message}")]
    Undefined {
        /// The unbound identifier.
        name: String,
        /// The message shown when the error is surfaced as-is.
        message: String,
    },
}

impl ExprError {
    /// `RecursionError: maximum recursion depth exceeded`. Upstream does not
    /// catch it, so it propagates in both evaluation modes.
    pub(crate) fn recursion() -> Self {
        Self::Uncaught("maximum recursion depth exceeded".into())
    }

    /// `ZeroDivisionError` from `/`, `//` or `%`. `_null_propagating_arithmetic`
    /// only catches `TypeError` and `ValueError`, and neither does `_eval_expr`,
    /// so it aborts the row in both evaluation modes.
    pub(crate) fn zero_division(message: &str) -> Self {
        Self::Uncaught(message.into())
    }

    /// A result Python produces that [`crate::value::Value`] cannot hold: a
    /// bound method (`s.upper`), `bytes`, a complex number, `Ellipsis`, a
    /// function. Upstream succeeds there, so this is not a rejection: it
    /// propagates in both evaluation modes. The expression differential fuzzer
    /// recognises it by [`UNREPRESENTABLE_PREFIX`] and does not count it as a
    /// divergence.
    pub(crate) fn unrepresentable(what: &str) -> Self {
        Self::Uncaught(format!("{UNREPRESENTABLE_PREFIX}{what}"))
    }

    /// The message of an ambiguous merged-row column read
    /// ([`crate::expr::eval::ambiguous_column_message`]), which upstream raises as a
    /// `TransformationError` rather than an evaluation error.
    pub fn ambiguous_column_message(&self) -> Option<&str> {
        match self {
            Self::Uncaught(m)
                if m.starts_with("Column ")
                    && m.contains(crate::expr::eval::AMBIGUOUS_COLUMN_TAIL) =>
            {
                Some(m)
            }
            _ => None,
        }
    }

    /// Whether this is the error [`ExprError::unrepresentable`] builds.
    pub fn is_unrepresentable(&self) -> bool {
        matches!(self, Self::Uncaught(m) | Self::Lex(m) if m.starts_with(UNREPRESENTABLE_PREFIX))
    }

    /// The kind of this error, for the verified classification in
    /// [`linkml_map_verified::expr_gate`]: one kind per variant.
    pub fn kind(&self) -> ExprErrorKind {
        match self {
            Self::Lex(_) => ExprErrorKind::Lex,
            Self::Parse(_) => ExprErrorKind::Parse,
            Self::Eval(_) => ExprErrorKind::Eval,
            Self::Uncaught(_) => ExprErrorKind::Uncaught,
            Self::Undefined { .. } => ExprErrorKind::Undefined,
        }
    }

    /// The error of `kind` with `message`, so that `with_kind(k, m).kind() == k`.
    /// An [`ExprError::Undefined`] built this way names no binding.
    pub(crate) fn with_kind(kind: ExprErrorKind, message: String) -> Self {
        match kind {
            ExprErrorKind::Lex => Self::Lex(message),
            ExprErrorKind::Parse => Self::Parse(message),
            ExprErrorKind::Eval => Self::Eval(message),
            ExprErrorKind::Uncaught => Self::Uncaught(message),
            ExprErrorKind::Undefined => Self::Undefined {
                name: String::new(),
                message,
            },
        }
    }

    /// True for the failures upstream's `ObjectTransformer._eval_expr` and
    /// `transform_enum` catch: `except (InvalidExpression, TypeError,
    /// ValueError)`. In restricted mode they are re-raised; with
    /// `unrestricted_eval` they hand the expression to the asteval fallback.
    /// Decided by the verified
    /// [`is_restricted_rejection`](linkml_map_verified::expr_gate::is_restricted_rejection)
    /// on [`ExprError::kind`].
    pub fn is_restricted_rejection(&self) -> bool {
        linkml_map_verified::expr_gate::is_restricted_rejection(self.kind())
    }
}

/// The start of the message of an [`ExprError::unrepresentable`] error.
pub const UNREPRESENTABLE_PREFIX: &str = "unrepresentable value: a Python ";

/// Convenience alias.
pub type ExprResult<T> = std::result::Result<T, ExprError>;

#[cfg(test)]
mod tests {
    use super::*;

    const KINDS: [ExprErrorKind; 5] = [
        ExprErrorKind::Lex,
        ExprErrorKind::Parse,
        ExprErrorKind::Eval,
        ExprErrorKind::Uncaught,
        ExprErrorKind::Undefined,
    ];

    /// `kind` and `with_kind` are inverse, the link between core's variants and
    /// the verified classification; the text is unchanged by the kind.
    #[test]
    fn kind_round_trips_and_keeps_the_text() {
        for kind in KINDS {
            let e = ExprError::with_kind(kind, "boom".into());
            assert_eq!(e.kind(), kind);
            let prefix = match kind {
                ExprErrorKind::Lex => "lex error",
                ExprErrorKind::Parse => "parse error",
                _ => "eval error",
            };
            assert_eq!(e.to_string(), format!("{prefix}: boom"));
            assert_eq!(
                e.is_restricted_rejection(),
                kind == ExprErrorKind::Eval,
                "{kind:?}"
            );
        }
    }
}
