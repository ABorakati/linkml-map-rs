//! `ast.parse(text, mode="exec")`'s exception for a text that is not
//! Python, from a port of CPython 3.12's parser: the tokenizer
//! (`Parser/tokenizer.c`), the PEG parser generated from `Grammar/python.gram`
//! by CPython's own generator retargeted to Rust (`pegen/generate.py`), the
//! action helpers and the error reporting of `Parser/pegen_errors.c`.
//! CPython is PSF-2.0 licensed; see `THIRD_PARTY_NOTICES.md`.
//!
//! It only decides whether a text parses and, when it does not, which
//! exception `ast.parse` raises; evaluation uses its own parser.

mod actions;
mod ast;
#[rustfmt::skip]
// The generated parser has every start rule and token type; only the
// `file` and `eval` start rules are used.
#[allow(dead_code, clippy::all, clippy::pedantic)]
mod parser;
mod runtime;
mod strings;
#[cfg(test)]
mod tests;
mod tokenizer;
#[rustfmt::skip]
mod unicode_names;

pub(crate) use runtime::{ErrKind, PyErr};

/// The stack the parser runs on: its rules recurse up to `MAXSTACK` (6000)
/// levels deep before it gives up with `MemoryError`.
const PARSER_STACK: usize = 512 * 1024 * 1024;

/// `ast.parse(text, mode="exec")`: `None` when the text parses, else the
/// exception (`SyntaxError` or a subclass, `MemoryError` for a text nested
/// too deeply, `ValueError` / `UnicodeDecodeError` for the few texts whose
/// tree CPython cannot build).
pub(crate) fn parse_error(text: &str) -> Option<PyErr> {
    parse_error_in(text, Mode::Exec)
}

/// `ast.parse(text, mode="eval")`'s exception, as [`parse_error`].
pub(crate) fn eval_parse_error(text: &str) -> Option<PyErr> {
    parse_error_in(text, Mode::Eval)
}

#[derive(Clone, Copy)]
enum Mode {
    Exec,
    Eval,
}

fn parse_error_in(text: &str, mode: Mode) -> Option<PyErr> {
    // `_Py_SourceAsString`: the source cannot contain a NUL.
    if text.contains('\0') {
        return Some(PyErr {
            kind: ErrKind::Syntax,
            msg: "source code string cannot contain null bytes".into(),
            lineno: None,
        });
    }
    let text = text.to_owned();
    std::thread::Builder::new()
        .name("pegen".into())
        .stack_size(PARSER_STACK)
        .spawn(move || run(&text, mode))
        .expect("spawn the parser thread")
        .join()
        .expect("the parser thread panicked")
}

/// `_PyParser_ASTFromString`: exec input gets a final newline.
fn run(text: &str, mode: Mode) -> Option<PyErr> {
    let tok = tokenizer::TokState::from_utf8(text, matches!(mode, Mode::Exec));
    let mut p = runtime::Parser::new(tok);
    let start = match mode {
        Mode::Exec => parser::file_rule,
        Mode::Eval => parser::eval_rule,
    };
    p.run(start).err()
}
