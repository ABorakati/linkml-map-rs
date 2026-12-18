//! The `SyntaxWarning`s upstream prints while it parses expressions.
//!
//! PARITY: CPython 3.12's `ast.parse` issues a `SyntaxWarning` for an invalid
//! escape sequence in a literal (`'\d'`, `'\777'`, an f-string's `\{`) and for
//! a number literal run into a keyword (`1if x else 2`), through
//! `PyErr_WarnExplicitObject(SyntaxWarning, msg, "<unknown>", lineno, NULL,
//! NULL)`. With no registry the default filter prints every one, on every
//! parse, to stderr as `warnings.showwarning` formats it:
//! `<unknown>:LINE: SyntaxWarning: MESSAGE` (`linecache` has no source line
//! for `<unknown>`). Upstream parses an expression text at several places, and
//! each prints its warnings again:
//!
//! - join synthesis (`Transformer._synthesize_joins_for_expressions`,
//!   `_reject_unhostable_cross_table_refs`): `ast.parse(text, mode="exec")`
//!   ([`ast_parse`]);
//! - the pre-flight validator (`validator._scan_expr`): `mode="eval"`, and
//!   `mode="exec"` when that fails ([`scan_expr`]);
//! - evaluation: `eval_utils._parse_cached` (simpleeval's
//!   `ast.parse(expr.strip())`, cached by `functools.lru_cache` only when it
//!   parses), `object_transformer._is_statement_block` (`ast.parse(expr.strip(),
//!   mode="eval")`, `functools.cache`d) and asteval's `ast.parse(text)` on every
//!   `_unrestricted_eval` ([`ExprWarnings`]).
//!
//! The compiler's own warnings (`"is" with a literal`, `'tuple' object is not
//! callable`) come from `compile()` to bytecode, which upstream never runs on
//! an expression, so they are never printed.
//!
//! Not reproduced: simpleeval's own `MultipleExpressions` (`name; 2`) and
//! `AssignmentAttempted` (`x = 1`) warnings. `warnings.warn` attributes them to
//! the line in simpleeval's source that issues them, so upstream prints the
//! path of its installed `simpleeval.py` and that source line
//! (`.../site-packages/simpleeval.py:650: MultipleExpressions: ...` then
//! `  warnings.warn(`), which depends on where upstream is installed.
//!
//! The text goes through [`crate::log_capture::stderr`], so rows mapped in
//! parallel print it in input order, and `-q` does not hide it (it is not a
//! log record).

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use super::pegen::{self, Mode};
use crate::log_capture::{self, OnceSet};

/// `asteval.Interpreter.max_statement_length`: a longer text is refused before
/// it is parsed.
const ASTEVAL_MAX_STATEMENT_LENGTH: usize = 50_000;

/// What one `ast.parse(text, mode=...)` prints, and whether it parsed.
#[derive(Debug, Default, PartialEq, Eq)]
struct Parsed {
    /// The lines `warnings.showwarning` writes, each ending in a newline.
    text: String,
    ok: bool,
    /// Whether the exception is a `SyntaxError` (or a subclass).
    syntax_error: bool,
}

/// Whether `ast.parse` can warn about `text` at all: an escape sequence needs a
/// backslash, an invalid number literal a digit followed by a letter (or a
/// `.` or `_` within the number). Most expressions have neither, and need no
/// parse here.
fn may_warn(text: &str) -> bool {
    text.contains('\\')
        || text.as_bytes().windows(2).any(|w| {
            w[0].is_ascii_digit() && (w[1].is_ascii_alphabetic() || matches!(w[1], b'.' | b'_'))
        })
}

/// `ast.parse(text, mode=...)`'s warnings, formatted (cached by text and mode).
fn parsed(text: &str, mode: Mode) -> Arc<Parsed> {
    type Cache = Mutex<HashMap<(String, Mode), Arc<Parsed>>>;
    static CACHE: LazyLock<Cache> = LazyLock::new(Mutex::default);
    if !may_warn(text) {
        static NONE: LazyLock<Arc<Parsed>> = LazyLock::new(|| {
            Arc::new(Parsed {
                text: String::new(),
                ok: true,
                syntax_error: false,
            })
        });
        return Arc::clone(&NONE);
    }
    let key = (text.to_owned(), mode);
    if let Some(hit) = CACHE.lock().ok().and_then(|c| c.get(&key).cloned()) {
        return hit;
    }
    let outcome = pegen::parse(text, mode);
    let text = outcome
        .warnings
        .iter()
        .map(|(lineno, msg)| format!("<unknown>:{lineno}: SyntaxWarning: {msg}\n"))
        .collect();
    let parsed = Arc::new(Parsed {
        text,
        ok: outcome.error.is_none(),
        syntax_error: outcome.error.is_some_and(|e| e.kind.is_syntax_error()),
    });
    if let Ok(mut cache) = CACHE.lock() {
        cache.insert(key, Arc::clone(&parsed));
    }
    parsed
}

thread_local! {
    /// Set while Rust repeats a parse upstream does not make again.
    static MUTED: Cell<bool> = const { Cell::new(false) };
}

/// Run `f` printing none of these warnings: for work that repeats a parse
/// upstream made once (a derived specification upstream caches, for one).
pub fn muted<R>(f: impl FnOnce() -> R) -> R {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            MUTED.with(|m| m.set(self.0));
        }
    }
    let _restore = Restore(MUTED.with(|m| m.replace(true)));
    f()
}

fn print(text: &str) {
    if !text.is_empty() && !MUTED.with(Cell::get) {
        log_capture::stderr(text.to_owned());
    }
}

/// The warnings `ast.parse(text, mode="exec")` prints, as text (empty when
/// there are none). For a caller that has to print them later.
pub fn exec_warnings(text: &str) -> String {
    parsed(text, Mode::Exec).text.clone()
}

/// Print `text` (from [`exec_warnings`]).
pub fn print_warnings(text: &str) {
    print(text);
}

/// `ast.parse(text, mode="exec")`: print its warnings.
pub fn ast_parse(text: &str) {
    print(&parsed(text, Mode::Exec).text);
}

/// `validator._scan_expr(expr)`: `ast.parse(expr, mode="eval")`, then on a
/// `SyntaxError` `ast.parse(expr, mode="exec")`; print the warnings of both.
pub fn scan_expr(expr: &str) {
    let eval = parsed(expr, Mode::Eval);
    print(&eval.text);
    // `except SyntaxError`: only a `SyntaxError` (or a subclass) is retried.
    if eval.syntax_error {
        print(&parsed(expr, Mode::Exec).text);
    }
}

/// The warnings evaluating one `expr:` text prints, precomputed when it is
/// parsed (see [`super::ParsedExpr`]).
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ExprWarnings {
    /// The expression text (the key of upstream's caches).
    text: String,
    /// `_parse_cached(text)`: `ast.parse(text.strip())`.
    simpleeval: Arc<Parsed>,
    /// `_is_statement_block(text)`: `ast.parse(text.strip(), mode="eval")`.
    statement_block: Arc<Parsed>,
    /// asteval's `ast.parse(text)`; empty for a text asteval refuses unparsed.
    asteval: Arc<Parsed>,
}

/// The texts `_parse_cached` has parsed (its `lru_cache`).
static PARSE_CACHED: LazyLock<Arc<OnceSet>> = LazyLock::new(Arc::default);
/// The texts `_is_statement_block` has seen (its `functools.cache`).
static STATEMENT_BLOCK: LazyLock<Arc<OnceSet>> = LazyLock::new(Arc::default);

impl ExprWarnings {
    /// The warnings of `text`, or `None` when it has none to print.
    pub(crate) fn of(text: &str) -> Option<Arc<Self>> {
        if !may_warn(text) {
            return None;
        }
        let stripped = text.trim_matches(super::pystr::is_py_space);
        let asteval = if text.chars().count() > ASTEVAL_MAX_STATEMENT_LENGTH {
            Arc::new(Parsed::default())
        } else {
            parsed(text, Mode::Exec)
        };
        let warnings = ExprWarnings {
            text: text.to_owned(),
            simpleeval: parsed(stripped, Mode::Exec),
            statement_block: parsed(stripped, Mode::Eval),
            asteval,
        };
        let none = warnings.simpleeval.text.is_empty()
            && warnings.statement_block.text.is_empty()
            && warnings.asteval.text.is_empty();
        (!none).then(|| Arc::new(warnings))
    }

    /// `eval_utils._parse_cached(text)`: the first parse prints; a text that
    /// does not parse is not cached, so it prints again every time.
    ///
    /// PARITY: the cache is an `lru_cache(maxsize=512)`; a text evicted by 512
    /// others is parsed (and prints) again there, which this does not follow.
    pub(crate) fn parse_cached(&self) {
        let text = &self.simpleeval.text;
        if text.is_empty() || MUTED.with(Cell::get) {
            return;
        }
        if self.simpleeval.ok {
            log_capture::stderr_once(&PARSE_CACHED, &self.text, text.clone());
        } else {
            log_capture::stderr(text.clone());
        }
    }

    /// `object_transformer._is_statement_block(text)`, cached for good.
    pub(crate) fn is_statement_block(&self) {
        let text = &self.statement_block.text;
        if !text.is_empty() && !MUTED.with(Cell::get) {
            log_capture::stderr_once(&STATEMENT_BLOCK, &self.text, text.clone());
        }
    }

    /// asteval's `Interpreter.parse(text)`, on every `_unrestricted_eval`.
    pub(crate) fn asteval_parse(&self) {
        print(&self.asteval.text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn warnings(text: &str, mode: Mode) -> String {
        pegen::parse(text, mode)
            .warnings
            .iter()
            .map(|(l, m)| format!("{l}: {m}\n"))
            .collect()
    }

    // Recorded with CPython 3.12 (`ast.parse` under the default filters).
    #[test]
    fn invalid_escapes_warn_once_per_literal() {
        assert_eq!(
            warnings(r#""\d" + "\d""#, Mode::Exec),
            "1: invalid escape sequence '\\d'\n1: invalid escape sequence '\\d'\n"
        );
        assert_eq!(
            warnings(r#""\d\q""#, Mode::Exec),
            "1: invalid escape sequence '\\d'\n"
        );
        assert_eq!(
            warnings("\"\\d\" +\\\n \"\\q\"", Mode::Exec),
            "1: invalid escape sequence '\\d'\n2: invalid escape sequence '\\q'\n"
        );
        assert_eq!(
            warnings(r#""\777""#, Mode::Exec),
            "1: invalid octal escape sequence '\\777'\n"
        );
        assert_eq!(warnings(r#"r"\d""#, Mode::Exec), "");
        assert_eq!(warnings(r#""\x4""#, Mode::Exec), "");
        // Checked against CPython 3.12's `ast.parse`.
        let d = "1: invalid escape sequence '\\d'\n";
        assert_eq!(warnings(r#"b"\d""#, Mode::Exec), d);
        assert_eq!(warnings(r#"f"\d{1}""#, Mode::Exec), d);
        assert_eq!(warnings("\"\"\"a\n\\d\"\"\"", Mode::Exec), d);
        assert_eq!(
            warnings(r#"b"\777""#, Mode::Exec),
            "1: invalid octal escape sequence '\\777'\n"
        );
        assert_eq!(
            warnings(r#""\8""#, Mode::Exec),
            "1: invalid escape sequence '\\8'\n"
        );
        assert_eq!(
            warnings(r#"f"{1}\{""#, Mode::Exec),
            "1: invalid escape sequence '\\{'\n"
        );
        assert_eq!(warnings(r#"f"\N{x}""#, Mode::Exec), "");
    }

    #[test]
    fn number_literals_run_into_keywords_warn() {
        assert_eq!(
            warnings("1if x else 2", Mode::Eval),
            "1: invalid decimal literal\n"
        );
        // A parse that fails keeps the tokenizer's warning (CPython 3.12).
        assert_eq!(
            warnings("0x1for", Mode::Exec),
            "1: invalid hexadecimal literal\n"
        );
        assert_eq!(
            warnings("0b1and 1", Mode::Eval),
            "1: invalid binary literal\n"
        );
        assert_eq!(
            warnings("0o7or 1", Mode::Eval),
            "1: invalid octal literal\n"
        );
        assert_eq!(
            warnings("1jif 1 else 2", Mode::Eval),
            "1: invalid imaginary literal\n"
        );
        assert_eq!(
            warnings("1.5if 1 else 2", Mode::Eval),
            "1: invalid decimal literal\n"
        );
        assert_eq!(
            warnings("1not in x", Mode::Eval),
            "1: invalid decimal literal\n"
        );
        // `0x1fand`: `0x1fa` then `nd` is an error, not a warning.
        assert_eq!(warnings("0x1fand 1", Mode::Eval), "");
    }

    #[test]
    fn may_warn_needs_a_backslash_or_a_digit_before_a_letter() {
        assert!(!may_warn("{age} * 12 + x"));
        assert!(may_warn("1if x else 2"));
        assert!(may_warn("'\\d'"));
    }
}
