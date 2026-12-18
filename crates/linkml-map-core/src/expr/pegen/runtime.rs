//! The parser state and the parts of `Parser/pegen.c` and
//! `Parser/pegen_errors.c` the generated rules call: token filling,
//! memoisation, lookahead, the token helpers, and how errors are raised and
//! reported after the second (`invalid_*`) pass.

use std::collections::HashMap;
use std::rc::Rc;

use super::ast::{Const, Loc, V, Val, cnst, mk};
use super::parser::{
    DEDENT, ENDMARKER, ERRORTOKEN, INDENT, KEYWORDS, NAME, NEWLINE, NUMBER, SOFT_KEYWORDS, STRING,
};
use super::tokenizer::{
    E_DEDENT, E_DONE, E_EOF, E_LINECONT, E_OK, E_TABSPACE, E_TOODEEP, RawToken, TokState,
};

/// `MAXSTACK`.
const MAXSTACK: i32 = 6000;

/// The class of a raised exception.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ErrKind {
    Syntax,
    Indentation,
    Tab,
    Memory,
    /// A `ValueError` (an `ast` constructor missing a required field).
    Value,
    /// A `UnicodeDecodeError` from decoding a format spec.
    UnicodeDecode,
}

impl ErrKind {
    /// `PyErr_ExceptionMatches(PyExc_SyntaxError)`.
    pub(crate) fn is_syntax_error(self) -> bool {
        matches!(self, ErrKind::Syntax | ErrKind::Indentation | ErrKind::Tab)
    }

    pub(crate) fn class(self) -> &'static str {
        match self {
            ErrKind::Syntax => "SyntaxError",
            ErrKind::Indentation => "IndentationError",
            ErrKind::Tab => "TabError",
            ErrKind::Memory => "MemoryError",
            ErrKind::Value => "ValueError",
            ErrKind::UnicodeDecode => "UnicodeDecodeError",
        }
    }
}

/// A raised exception (`PyErr_Occurred()`): class, message and `lineno`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PyErr {
    pub kind: ErrKind,
    pub msg: String,
    pub lineno: Option<i32>,
}

impl PyErr {
    pub(crate) fn new(kind: ErrKind, msg: String, lineno: i32) -> PyErr {
        PyErr {
            kind,
            msg,
            lineno: Some(lineno),
        }
    }
}

/// The parser's `Token`.
#[derive(Clone, Debug)]
pub(crate) struct Token {
    pub ty: i32,
    /// The token's text (`bytes`), as a byte range of the tokenizer buffer.
    pub start: usize,
    pub end: usize,
    pub level: i32,
    pub lineno: i32,
    pub col_offset: i32,
    pub end_lineno: i32,
    pub end_col_offset: i32,
    /// The f-string debug text a `!`, `:` or `}` ends.
    pub metadata: Option<Rc<str>>,
}

impl Token {
    pub(crate) fn loc(&self) -> Loc {
        Loc {
            lineno: self.lineno,
            col_offset: self.col_offset,
            end_lineno: self.end_lineno,
            end_col_offset: self.end_col_offset,
        }
    }
}

/// `Parser`.
pub(crate) struct Parser {
    pub tok: TokState,
    pub tokens: Vec<Token>,
    pub mark: usize,
    pub error_indicator: bool,
    pub call_invalid_rules: bool,
    pub level: i32,
    /// The exception raised, if any (`PyErr_Occurred()`).
    pub err: Option<PyErr>,
    pub known_err_token: Option<usize>,
    memo: HashMap<(usize, i32), (V, usize)>,
}

impl Parser {
    pub(crate) fn new(tok: TokState) -> Parser {
        Parser {
            tok,
            tokens: Vec::new(),
            mark: 0,
            error_indicator: false,
            call_invalid_rules: false,
            level: 0,
            err: None,
            known_err_token: None,
            memo: HashMap::new(),
        }
    }

    /// `p->fill`.
    pub(crate) fn fill(&self) -> usize {
        self.tokens.len()
    }

    /// The text of token `i`.
    pub(crate) fn bytes(&self, i: usize) -> &[u8] {
        let t = &self.tokens[i];
        &self.tok.s[t.start..t.end]
    }

    /// `p->level++ == MAXSTACK` and `_Pypegen_stack_overflow`.
    pub(crate) fn level_up(&mut self) {
        if self.level == MAXSTACK {
            self.error_indicator = true;
            self.err = Some(PyErr {
                kind: ErrKind::Memory,
                msg: "Parser stack overflowed - Python source too complex to parse".into(),
                lineno: None,
            });
        }
        self.level += 1;
    }

    /// Takes over an exception the tokenizer raised (it replaces any
    /// current one, as `PyErr_SetObject` does).
    fn take_tokenizer_error(&mut self) {
        if let Some(e) = self.tok.err.take() {
            self.err = Some(e);
        }
    }

    /// `_PyPegen_fill_token`: `false` on an error.
    pub(crate) fn fill_token(&mut self) -> bool {
        let mut raw = RawToken::default();
        let ty = self.tok.get(&mut raw);
        self.take_tokenizer_error();
        // initialize_token
        let (start, end) = match (raw.start, raw.end) {
            (Some(s), Some(e)) => (s, e.max(s)),
            _ => (0, 0),
        };
        let ty = if ty == NAME {
            let text = &self.tok.s[start..end];
            KEYWORDS
                .iter()
                .find(|(k, _)| k.as_bytes() == text)
                .map_or(NAME, |&(_, t)| t)
        } else {
            ty
        };
        self.tokens.push(Token {
            ty,
            start,
            end,
            level: raw.level,
            lineno: raw.lineno,
            col_offset: raw.col_offset,
            end_lineno: raw.end_lineno,
            end_col_offset: raw.end_col_offset,
            metadata: raw.metadata,
        });
        if ty == ERRORTOKEN {
            self.tokenizer_error();
            return false;
        }
        true
    }

    /// `_Pypegen_tokenizer_error`.
    fn tokenizer_error(&mut self) {
        if self.err.is_some() {
            return;
        }
        self.error_indicator = true;
        let (kind, msg) = match self.tok.done {
            E_EOF => {
                if self.tok.level != 0 {
                    self.raise_unclosed_parentheses_error();
                } else {
                    self.raise_error(
                        ErrKind::Syntax,
                        false,
                        "unexpected EOF while parsing".into(),
                    );
                }
                return;
            }
            E_DEDENT => {
                self.raise_error(
                    ErrKind::Indentation,
                    false,
                    "unindent does not match any outer indentation level".into(),
                );
                return;
            }
            E_TABSPACE => (
                ErrKind::Tab,
                "inconsistent use of tabs and spaces in indentation",
            ),
            E_TOODEEP => (ErrKind::Indentation, "too many levels of indentation"),
            E_LINECONT => (
                ErrKind::Syntax,
                "unexpected character after line continuation character",
            ),
            _ => (ErrKind::Syntax, "unknown parsing error"),
        };
        let lineno = self.tok.lineno;
        self.raise_error_known_location(kind, lineno, msg.into());
    }

    /// `raise_unclosed_parentheses_error`.
    fn raise_unclosed_parentheses_error(&mut self) {
        let (paren, lineno) = self.tok.innermost_paren().unwrap_or((b'(', 0));
        self.raise_error_known_location(
            ErrKind::Syntax,
            lineno,
            format!("'{}' was never closed", paren as char),
        );
    }

    /// `_PyPegen_raise_error`.
    pub(crate) fn raise_error(&mut self, kind: ErrKind, use_mark: bool, msg: String) -> V {
        if self.error_indicator && self.err.is_some() {
            return None;
        }
        if self.fill() == 0 {
            self.raise_error_known_location(kind, 0, msg);
            return None;
        }
        if use_mark && self.mark == self.fill() && !self.fill_token() {
            self.error_indicator = true;
            return None;
        }
        let t = self
            .known_err_token
            .unwrap_or(if use_mark { self.mark } else { self.fill() - 1 });
        let lineno = self.tokens[t].lineno;
        self.raise_error_known_location(kind, lineno, msg);
        None
    }

    /// `_PyPegen_raise_error_known_location`.
    pub(crate) fn raise_error_known_location(
        &mut self,
        kind: ErrKind,
        lineno: i32,
        msg: String,
    ) -> V {
        if self.error_indicator && self.err.is_some() {
            return None;
        }
        self.error_indicator = true;
        self.err = Some(PyErr::new(kind, msg, lineno));
        None
    }

    /// `_PyPegen_is_memoized`: `Some(result)` when the rule's result at the
    /// mark is known (or reading the token failed: `Some(None)`).
    pub(crate) fn is_memoized(&mut self, ty: i32) -> Option<V> {
        if self.mark == self.fill() && !self.fill_token() {
            self.error_indicator = true;
            return Some(None);
        }
        let (node, mark) = self.memo.get(&(self.mark, ty))?.clone();
        self.mark = mark;
        Some(node)
    }

    /// `_PyPegen_insert_memo`.
    pub(crate) fn insert_memo(&mut self, mark: usize, ty: i32, node: V) {
        self.memo.insert((mark, ty), (node, self.mark));
    }

    /// `_PyPegen_update_memo`.
    pub(crate) fn update_memo(&mut self, mark: usize, ty: i32, node: V) {
        self.memo.insert((mark, ty), (node, self.mark));
    }

    /// `_PyPegen_lookahead*`.
    pub(crate) fn lookahead(
        &mut self,
        positive: bool,
        f: impl FnOnce(&mut Parser) -> bool,
    ) -> bool {
        let mark = self.mark;
        let res = f(self);
        self.mark = mark;
        res == positive
    }

    /// `_PyPegen_expect_token`.
    pub(crate) fn expect_token(&mut self, ty: i32) -> V {
        if self.mark == self.fill() && !self.fill_token() {
            self.error_indicator = true;
            return None;
        }
        if self.tokens[self.mark].ty != ty {
            return None;
        }
        self.mark += 1;
        Some(Val::Tok(self.mark - 1))
    }

    /// `_PyPegen_expect_forced_token`.
    pub(crate) fn expect_forced_token(&mut self, ty: i32, expected: &str) -> V {
        if self.error_indicator {
            return None;
        }
        if self.mark == self.fill() && !self.fill_token() {
            self.error_indicator = true;
            return None;
        }
        if self.tokens[self.mark].ty != ty {
            let lineno = self.tokens[self.mark].lineno;
            self.raise_error_known_location(
                ErrKind::Syntax,
                lineno,
                format!("expected '{expected}'"),
            );
            return None;
        }
        self.mark += 1;
        Some(Val::Tok(self.mark - 1))
    }

    /// `_PyPegen_expect_soft_keyword`.
    pub(crate) fn expect_soft_keyword(&mut self, keyword: &str) -> V {
        if self.mark == self.fill() && !self.fill_token() {
            self.error_indicator = true;
            return None;
        }
        let t = self.mark;
        if self.tokens[t].ty != NAME || self.bytes(t) != keyword.as_bytes() {
            return None;
        }
        self.name_token()
    }

    /// `_PyPegen_get_last_nonnwhitespace_token`.
    pub(crate) fn last_nonwhitespace_token(&self) -> Option<usize> {
        let mut token = None;
        for m in (0..self.mark).rev() {
            token = Some(m);
            let ty = self.tokens[m].ty;
            if ty != ENDMARKER && !(NEWLINE..=DEDENT).contains(&ty) {
                break;
            }
        }
        token
    }

    /// `_PyPegen_name_from_token`.
    fn name_from_token(&mut self, t: V) -> V {
        let Some(Val::Tok(i)) = t else {
            return None;
        };
        let text = String::from_utf8_lossy(self.bytes(i)).into_owned();
        let id = new_identifier(&text);
        let loc = self.tokens[i].loc();
        mk(
            self,
            "Name",
            vec![Some(Val::Str(Rc::from(id))), Some(Val::Enum("Load"))],
            loc,
        )
    }

    /// `_PyPegen_name_token`.
    pub(crate) fn name_token(&mut self) -> V {
        let t = self.expect_token(NAME);
        self.name_from_token(t)
    }

    /// `_PyPegen_string_token`.
    pub(crate) fn string_token(&mut self) -> V {
        self.expect_token(STRING)
    }

    /// `_PyPegen_soft_keyword_token` (whose `strncmp` accepts a token that
    /// is a prefix of a soft keyword).
    pub(crate) fn soft_keyword_token(&mut self) -> V {
        let t = self.expect_token(NAME);
        let Some(Val::Tok(i)) = t else {
            return None;
        };
        let tok = self.bytes(i);
        let size = tok.len();
        let hit = SOFT_KEYWORDS
            .iter()
            .any(|k| k.len() >= size && &k.as_bytes()[..size] == tok);
        if hit { self.name_from_token(t) } else { None }
    }

    /// `_PyPegen_number_token`.
    pub(crate) fn number_token(&mut self) -> V {
        let t = self.expect_token(NUMBER);
        let Some(Val::Tok(i)) = t else {
            return None;
        };
        let raw: String = String::from_utf8_lossy(self.bytes(i)).replace('_', "");
        let tk = self.tokens[i].clone();
        let c = match parse_number(&raw) {
            Ok(c) => c,
            Err(digits) => {
                self.error_indicator = true;
                // The `ValueError` is fetched before the `SyntaxError` is set.
                self.err = None;
                self.raise_error_known_location(
                    ErrKind::Syntax,
                    tk.lineno,
                    format!(
                        "Exceeds the limit (4300 digits) for integer string conversion: value has \
                         {digits} digits; use sys.set_int_max_str_digits() to increase the limit \
                         - Consider hexadecimal for huge integer literals to avoid decimal \
                         conversion limits."
                    ),
                );
                return None;
            }
        };
        mk(self, "Constant", vec![cnst(c), None], tk.loc())
    }

    /// `_PyPegen_tokenize_full_source_to_check_for_errors`: tokenizes the
    /// rest of the source; a tokenizer error there, or a bracket left open
    /// on a line before the current error, replaces the current error.
    fn tokenize_full_source_to_check_for_errors(&mut self) {
        let saved = self.err.take();
        let current = self.known_err_token.unwrap_or(self.fill() - 1);
        let current_err_line = self.tokens[current].lineno;
        let mut raw = RawToken::default();
        loop {
            let ty = self.tok.get(&mut raw);
            if ty == ERRORTOKEN {
                if self.tok.err.is_some() {
                    self.take_tokenizer_error();
                    break;
                }
                if let Some((_, error_lineno)) = self.tok.innermost_paren()
                    && current_err_line > error_lineno
                {
                    self.raise_unclosed_parentheses_error();
                }
                break;
            }
            if ty == ENDMARKER {
                break;
            }
        }
        // If we're in an f-string, the syntax error in the expression part
        // propagates, so that tokenizer errors (like expecting '}') that
        // happen afterwards do not swallow it.
        if !(self.err.is_some() && self.tok.tok_mode_stack_index == 0) {
            self.err = saved;
        }
    }

    /// `_Pypegen_set_syntax_error`.
    fn set_syntax_error(&mut self, last_token: usize) {
        if let Some(e) = &self.err {
            // Prioritize tokenizer errors to custom syntax errors raised on
            // the second phase only if the errors come from the parser.
            let is_tok_ok = self.tok.done == E_DONE || self.tok.done == E_OK;
            if is_tok_ok && e.kind.is_syntax_error() {
                self.tokenize_full_source_to_check_for_errors();
            }
            return;
        }
        if self.fill() == 0 {
            self.raise_error(
                ErrKind::Syntax,
                false,
                "error at start before reading any input".into(),
            );
        }
        let last = self.tokens[last_token].clone();
        if last.ty == ERRORTOKEN && self.tok.done == E_EOF {
            if self.tok.level != 0 {
                self.raise_unclosed_parentheses_error();
            } else {
                self.raise_error(
                    ErrKind::Syntax,
                    false,
                    "unexpected EOF while parsing".into(),
                );
            }
            return;
        }
        if last.ty == INDENT || last.ty == DEDENT {
            let msg = if last.ty == INDENT {
                "unexpected indent"
            } else {
                "unexpected unindent"
            };
            self.raise_error(ErrKind::Indentation, false, msg.into());
            return;
        }
        self.raise_error_known_location(ErrKind::Syntax, last.lineno, "invalid syntax".into());
        self.tokenize_full_source_to_check_for_errors();
    }

    /// `_PyPegen_run_parser`.
    pub(crate) fn run(&mut self, start: fn(&mut Parser) -> V) -> Result<(), PyErr> {
        let res = start(self);
        if res.is_some() {
            return Ok(());
        }
        if let Some(e) = &self.err
            && !e.kind.is_syntax_error()
        {
            return Err(e.clone());
        }
        // Make a second parser pass, with the `invalid_*` rules.
        let last_token = self.fill() - 1;
        self.memo.clear();
        self.mark = 0;
        self.call_invalid_rules = true;
        start(self);
        self.set_syntax_error(last_token);
        Err(self.err.clone().unwrap_or(PyErr {
            kind: ErrKind::Syntax,
            msg: "invalid syntax".into(),
            lineno: None,
        }))
    }
}

/// `_PyPegen_new_identifier`: identifiers are NFKC-normalised.
pub(crate) fn new_identifier(text: &str) -> String {
    if text.is_ascii() {
        text.to_owned()
    } else {
        use unicode_normalization::UnicodeNormalization;
        text.nfkc().collect()
    }
}

/// `parsenumber`: the kind of a numeric literal (underscores removed), or
/// the digit count of a decimal integer past `sys.get_int_max_str_digits()`.
fn parse_number(s: &str) -> Result<Const, usize> {
    let b = s.as_bytes();
    let last = b.last().copied().unwrap_or(b'0');
    if last == b'j' || last == b'J' {
        return Ok(Const::Complex);
    }
    let prefixed =
        b.len() > 1 && b[0] == b'0' && matches!(b[1], b'x' | b'X' | b'o' | b'O' | b'b' | b'B');
    if prefixed {
        return Ok(Const::Int);
    }
    if b.iter().any(|c| matches!(c, b'.' | b'e' | b'E')) {
        return Ok(Const::Float);
    }
    // A decimal integer: `strtol` overflows to `PyLong_FromString`, which
    // limits decimal conversions to 4300 digits.
    if b[0] != b'0' && b.len() > 4300 {
        return Err(b.len());
    }
    Ok(Const::Int)
}
