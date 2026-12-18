use thiserror::Error;

/// Core transformation errors.
#[derive(Debug, Error)]
pub enum Error {
    #[error("stub error")]
    Stub,

    // ── Engine errors ─────────────────────────────────────────────────────────
    /// The source type could not be resolved (not provided and not inferable).
    #[error("cannot resolve source type: {0}")]
    SourceTypeUnresolvable(String),

    /// No matching ClassDerivation was found for the given source type.
    #[error("no class derivation for source type '{source_type}' (found {count} candidates)")]
    NoClassDerivation { source_type: String, count: usize },

    /// An `is_a` / `mixins` chain between class derivations loops back on itself
    /// (upstream raises `RecursionError`).
    #[error("class derivation '{0}' inherits from itself via is_a/mixins")]
    CyclicInheritance(String),

    /// No matching EnumDerivation was found.
    #[error("no enum derivation for source enum '{0}'")]
    NoEnumDerivation(String),

    /// Expression evaluation failed on a slot.
    #[error("expr eval failed for slot '{slot}' in class '{class}': {cause}")]
    ExprEval {
        class: String,
        slot: String,
        cause: String,
    },

    /// Schema introspection error during transformation.
    #[error("schema error during transform of '{class}.{slot}': {cause}")]
    SchemaLookup {
        class: String,
        slot: String,
        cause: String,
    },

    /// Type coercion failed.
    #[error("coercion failed for value '{value}' to type '{target}': {cause}")]
    Coercion {
        value: String,
        target: String,
        cause: String,
    },

    /// A value for an enum-ranged target slot matches no permissible value, or
    /// more than one (strict mode only; non-strict warns and passes through).
    /// The text is upstream's `EnumIndex.resolve` problem string.
    #[error("{0}")]
    EnumValue(String),

    /// Cardinality constraint violated (e.g. multiple values when single expected).
    #[error("cardinality error for slot '{slot}': {msg}")]
    Cardinality { slot: String, msg: String },

    /// Unit conversion failed: an unknown unit or dimensionally incompatible
    /// conversion. Mirrors Python `UndefinedUnitError` / `DimensionalityError`.
    #[error("unit conversion error for slot '{slot}': {msg}")]
    UnitConversion { slot: String, msg: String },

    /// A transformation specification could not be inverted (e.g. a non-trivial
    /// expression with no reverse). Mirrors Python `NonInvertibleSpecificationError`.
    #[error("{0}")]
    NonInvertible(String),

    /// Implicit-join synthesis (spec normalisation) failed loud: a cross-table
    /// reference that cannot be keyed, resolved, or hosted. Mirrors the
    /// `ValueError`s raised by Python
    /// `Transformer._synthesize_implicit_joins` and its helpers
    /// (`_synthesize_join`, `_reject_unknown_qualified_roots`,
    /// `_reject_unhostable_cross_table_refs`).
    #[error("{0}")]
    JoinSynthesis(String),

    /// `ast.parse` refused an expression: a `SyntaxError` (or its
    /// `IndentationError` / `TabError` subclass). Its `Display` is `str(exc)`,
    /// `msg (<unknown>, line N)`.
    #[error("{}", .0.str())]
    Syntax(crate::expr::PySyntaxError),

    /// A join spec upstream refuses when `transform_spec` reaches the block: one
    /// join name declared with two different `(source_key, lookup_key)` pairs
    /// (`join_engine._collect_joins`, `engine._collect_all_joins`), or a join
    /// with an unresolved key (`join_utils.join_keys`). All `ValueError`s.
    #[error("{0}")]
    JoinSpec(String),

    /// A bare Python exception (`TypeError`, `ValueError`, ...) upstream's engine
    /// lets escape from the arithmetic or string operation it performs; the text
    /// is `Type: message` as Python would print it.
    #[error("{0}")]
    Python(String),

    /// Wrap any other error with context.
    #[error("transformation error in '{class}.{slot}': {cause}")]
    SlotTransform {
        class: String,
        slot: String,
        cause: String,
    },

    /// A class derivation neither derives nor mints its target class's
    /// identifier slot (`mint_ids` is not true). Mirrors the Python
    /// `TransformationError` raised by `ObjectTransformer._with_synthesized_id`
    /// (upstream #342); `message` is `missing_identifier_message`.
    #[error("{message}")]
    MissingIdentifier {
        message: String,
        class_derivation_name: String,
        class_populated_from: Option<String>,
    },

    /// A `populated_from` dot-path that traverses inlined nested data hit an
    /// unsupported or malformed segment: a list segment (multivalued inline
    /// fan-out, not yet supported — upstream issue #265) or a non-dict value
    /// mid-path. Mirrors Python `TransformationError` raised from
    /// `ObjectTransformer._resolve_inline_path`, carrying the same
    /// `slot_derivation_name` / `slot_populated_from` context.
    #[error("{message}; slot_derivation={slot_derivation_name} (from {slot_populated_from})")]
    InlinePath {
        message: String,
        slot_derivation_name: String,
        slot_populated_from: String,
    },

    /// Upstream's `TransformationError` with its derivation context, as
    /// `ObjectTransformer._slot_error_context` raises it for any other exception a
    /// slot derivation raises (see [`Error::with_slot_context`]).
    #[error("{0}")]
    Transformation(Box<TransformationError>),
}

/// Upstream's `TransformationError` (`transformer/errors.py`): a row-level failure
/// and the derivation it happened in. Its `Display` is upstream's `__str__`:
/// `message; class_derivation=C (from S); slot_derivation=s (from p); row=N`, each
/// part only when its name is set (`(from ...)` only when it is non-empty).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TransformationError {
    /// `str()` of the exception that failed the derivation.
    pub message: String,
    pub class_derivation_name: Option<String>,
    pub class_populated_from: Option<String>,
    pub slot_derivation_name: Option<String>,
    pub slot_populated_from: Option<String>,
    /// Set by `transform_spec` (`_map_rows`) when an `on_error` callback is given.
    pub row_index: Option<usize>,
    /// The class of the exception the derivation raised (upstream keeps the
    /// exception itself as `cause`), when it wraps one. Not part of `__str__`.
    pub cause_class: Option<String>,
}

impl TransformationError {
    /// The wrapped exception as Python prints it: `Type: message` (just the
    /// message when no class is known).
    pub fn cause_line(&self) -> String {
        match &self.cause_class {
            Some(class) => format!("{class}: {}", self.message),
            None => self.message.clone(),
        }
    }
}

impl std::fmt::Display for TransformationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // PARITY: errors.py `TransformationError.__str__` / `_format_derivation`.
        fn derivation(label: &str, name: Option<&str>, from: Option<&str>) -> Option<String> {
            let name = name.filter(|n| !n.is_empty())?;
            Some(match from.filter(|p| !p.is_empty()) {
                Some(from) => format!("{label}={name} (from {from})"),
                None => format!("{label}={name}"),
            })
        }
        f.write_str(&self.message)?;
        let parts = [
            derivation(
                "class_derivation",
                self.class_derivation_name.as_deref(),
                self.class_populated_from.as_deref(),
            ),
            derivation(
                "slot_derivation",
                self.slot_derivation_name.as_deref(),
                self.slot_populated_from.as_deref(),
            ),
            self.row_index.map(|row| format!("row={row}")),
        ];
        for part in parts.into_iter().flatten() {
            write!(f, "; {part}")?;
        }
        Ok(())
    }
}

/// Upstream's `TransformationError` as the last line of a traceback names it: a class outside
/// `builtins` goes by its module (`traceback.TracebackException.format_exception_only`).
pub const TRANSFORMATION_ERROR: &str = "linkml_map.transformer.errors.TransformationError";

/// `str(exc)` of a message that carries Python's `Type: ` prefix (see
/// [`crate::pyfmt::split_py_exception`]).
fn py_str(text: &str) -> &str {
    crate::pyfmt::split_py_exception(text).1
}

impl Error {
    /// Whether upstream raises this as a `TransformationError`, which
    /// `_slot_error_context` re-raises unchanged instead of wrapping.
    pub fn is_transformation_error(&self) -> bool {
        matches!(
            self,
            Self::Transformation(_) | Self::MissingIdentifier { .. } | Self::InlinePath { .. }
        )
    }

    /// `str(exc)` of the Python exception upstream raises for this error: the
    /// message without the exception class or the Rust context prefixes.
    pub fn py_message(&self) -> String {
        match self {
            Self::Transformation(error) => error.to_string(),
            Self::MissingIdentifier {
                message,
                class_derivation_name,
                class_populated_from,
            } => TransformationError {
                message: message.clone(),
                class_derivation_name: Some(class_derivation_name.clone()),
                class_populated_from: class_populated_from.clone(),
                ..TransformationError::default()
            }
            .to_string(),
            Self::InlinePath { .. } | Self::Syntax(_) => self.to_string(),
            // PARITY: transformer.py `_get_class_derivation` (`ValueError`).
            Self::NoClassDerivation { source_type, count } => {
                format!("Could not find class derivation for {source_type} (results={count})")
            }
            Self::ExprEval { cause, .. } => {
                let cause = ["eval error: ", "lex error: ", "parse error: "]
                    .iter()
                    .find_map(|prefix| cause.strip_prefix(prefix))
                    .unwrap_or(cause);
                py_str(cause).to_owned()
            }
            Self::SchemaLookup { cause, .. }
            | Self::Coercion { cause, .. }
            | Self::SlotTransform { cause, .. } => py_str(cause).to_owned(),
            Self::Cardinality { msg, .. } | Self::UnitConversion { msg, .. } => {
                py_str(msg).to_owned()
            }
            other => py_str(&other.to_string()).to_owned(),
        }
    }

    /// The class of the Python exception upstream raises for this error, when it is
    /// known, as its traceback names it: [`TRANSFORMATION_ERROR`], or the `Type` of a
    /// `Type: message` text.
    pub fn py_class(&self) -> Option<String> {
        if self.is_transformation_error() {
            return Some(TRANSFORMATION_ERROR.to_owned());
        }
        let text = match self {
            Self::Syntax(e) => return Some(e.class.to_owned()),
            // PARITY: transformer.py `_get_class_derivation` raises `ValueError`.
            Self::NoClassDerivation { .. } => return Some("ValueError".to_owned()),
            // PARITY: `_synthesize_implicit_joins` and its helpers raise `ValueError`; an
            // expression the scan cannot parse is the port's own message.
            Self::JoinSynthesis(msg) if !msg.starts_with("could not parse expression") => {
                return Some("ValueError".to_owned());
            }
            // PARITY: `join_engine._collect_joins`, `engine._collect_all_joins` and
            // `join_utils.join_keys` raise `ValueError`.
            Self::JoinSpec(_) => return Some("ValueError".to_owned()),
            Self::ExprEval { cause, .. } => ["eval error: ", "lex error: ", "parse error: "]
                .iter()
                .find_map(|prefix| cause.strip_prefix(prefix))
                .unwrap_or(cause)
                .to_owned(),
            Self::SchemaLookup { cause, .. }
            | Self::Coercion { cause, .. }
            | Self::SlotTransform { cause, .. } => cause.clone(),
            Self::Cardinality { msg, .. } | Self::UnitConversion { msg, .. } => msg.clone(),
            other => other.to_string(),
        };
        crate::pyfmt::split_py_exception(&text).0.map(str::to_owned)
    }

    /// The last line of the traceback upstream prints for this error:
    /// `Type: str(exc)` ([`Self::py_class`], [`Self::py_message`]), or the bare
    /// message when the class is not known.
    pub fn py_line(&self) -> String {
        let message = self.py_message();
        match self.py_class() {
            Some(class) => format!("{class}: {message}"),
            None => message,
        }
    }

    /// The exception as Python prints it (`Type: message`), looking through a
    /// [`TransformationError`] to the exception it wraps.
    pub fn cause_line(&self) -> String {
        match self {
            Self::Transformation(error) if error.cause_class.is_some() => error.cause_line(),
            other => other.py_line(),
        }
    }

    /// Upstream's `_slot_error_context`: an error raised while deriving `slot` of
    /// `class` becomes a [`TransformationError`] naming both derivations, unless it
    /// already is one (an inner derivation's, which is kept as it is).
    pub fn with_slot_context(
        self,
        class: &crate::datamodel::ClassDerivation,
        slot: &crate::datamodel::SlotDerivation,
    ) -> Self {
        if self.is_transformation_error() {
            return self;
        }
        Self::Transformation(Box::new(TransformationError {
            message: self.py_message(),
            class_derivation_name: Some(class.name.clone()),
            class_populated_from: class.populated_from.clone(),
            slot_derivation_name: Some(slot.name.clone()),
            slot_populated_from: slot.populated_from.clone(),
            row_index: None,
            cause_class: self.py_class(),
        }))
    }
}

pub type Result<T> = std::result::Result<T, Error>;
