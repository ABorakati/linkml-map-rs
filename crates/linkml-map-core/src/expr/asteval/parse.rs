//! A recursive-descent parser for the Python 3.13 grammar, producing the
//! subset of `ast` that `asteval` evaluates (see [`super::ast`]).
//!
//! It accepts and rejects the same texts as `ast.parse` (CPython's PEG
//! parser) for every construct implemented here: the tokenizer's indentation
//! rules, assignment-target validation, argument ordering, parameter ordering,
//! f-string syntax, and so on. Errors carry only a message: `asteval` turns
//! every one into a silent `None`.

use std::cell::Cell;
use std::sync::Arc;

use linkml_map_verified::parser_depth::DepthTracker;

use super::ast::*;
use super::lex::{
    FullTokens, Num, PResult, StrTok, Tok, Token, tokenize, tokenize_full, translate_newlines,
};

const STACK_OVERFLOW: &str = "parser stack overflow";

/// Nesting limit of the recursive-descent parser, standing in for CPython's
/// `MAXSTACK` ("parser stack overflow") and recursion limit.
const MAX_DEPTH: usize = 400;

/// The `ast` class name of a statement.
fn stmt_kind(s: &Stmt) -> &'static str {
    match s {
        Stmt::Expr(_) => "Expr",
        Stmt::Assign(..) => "Assign",
        Stmt::AugAssign(..) => "AugAssign",
        Stmt::Return(_) => "Return",
        Stmt::Delete(_) => "Delete",
        Stmt::Pass => "Pass",
        Stmt::Break => "Break",
        Stmt::Continue => "Continue",
        Stmt::If(..) => "If",
        Stmt::While(..) => "While",
        Stmt::For(..) => "For",
        Stmt::With(..) => "With",
        Stmt::Raise(..) => "Raise",
        Stmt::Try(..) => "Try",
        Stmt::Assert(..) => "Assert",
        Stmt::FunctionDef(_) => "FunctionDef",
        Stmt::Unsupported(k) => k,
    }
}

/// A parsed module and the byte spans of the top-level expressions in it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Parsed {
    pub module: Module,
    /// Source (newline-translated) and spans of statement-level expressions.
    pub source: String,
    pub expr_spans: Vec<(usize, usize)>,
    pub first: Option<(&'static str, Option<(usize, usize)>)>,
}

/// `ast.parse(text)`.
pub(crate) fn parse_module(text: &str) -> PResult<Parsed> {
    let source = translate_newlines(text);
    let toks = tokenize(&source)?;
    let mut p = Parser::new(toks);
    let body = p.statements(false)?;
    if !matches!(p.peek(), Tok::End) {
        return Err("invalid syntax".into());
    }
    let spans = std::mem::take(&mut p.spans);
    let first = p.first;
    Ok(Parsed {
        module: Module { body },
        source: source.clone(),
        expr_spans: spans,
        first,
    })
}

/// The message and line number of the `SyntaxError` (or `IndentationError`)
/// that `ast.parse(text)` raises, `None` when the text parses.
///
/// CPython's parser reads tokens on demand, so a tokenizer error is reported
/// when the parser reaches it, and reaching the end of input inside brackets
/// is `'(' was never closed`. A parser failure short of either makes it
/// re-parse with its error rules (`invalid_*`) for a specific message, else
/// `invalid syntax` (or `unexpected indent` at an indent); except for the
/// latter it then tokenizes the rest of the text, and a tokenizer error found
/// there, or a bracket still open at the end that was opened on an earlier
/// line than the error, is reported instead.
pub(crate) fn syntax_error_message(text: &str) -> Option<(String, u32)> {
    let source = translate_newlines(text);
    let FullTokens {
        toks,
        unclosed,
        error,
    } = match tokenize_full(&source) {
        Ok(t) => t,
        Err(e) => return Some((e, 1)),
    };
    let end = toks.len() - 1;
    let never_closed = |(open, line): (char, u32)| (format!("'{open}' was never closed"), line);
    // What reading the last token (the end of input, or the tokenizer
    // error) raises, if anything.
    let at_end = match (&error, unclosed) {
        (Some((msg, _, _)), Some(u)) if msg == "unexpected EOF while parsing" => {
            Some(never_closed(u))
        }
        (Some((msg, line, _)), _) => Some((msg.clone(), *line)),
        (None, Some(u)) => Some(never_closed(u)),
        (None, None) => None,
    };
    let mut levels = Vec::with_capacity(toks.len());
    let mut level = 0usize;
    for t in &toks {
        match t.tok {
            Tok::Op("(" | "[" | "{") => level += 1,
            Tok::Op(")" | "]" | "}") => level = level.saturating_sub(1),
            _ => {}
        }
        levels.push(level);
    }
    let mut p = Parser::new(toks);
    p.expr_starts = Some(Vec::new());
    let r = p.statements(false);
    let far = p.far.get();
    if far >= end
        && let Some(m) = at_end
    {
        return Some(m);
    }
    let msg = match r {
        Ok(_) => return None,
        Err(e) => e,
    };
    let far_line = p.toks[far].line;
    if matches!(p.toks[far].tok, Tok::Indent) {
        return Some(("unexpected indent".to_owned(), far_line));
    }
    let mut found = (cpython_message(msg), far_line);
    if found.0 == "invalid syntax" {
        let starts = p.expr_starts.take().unwrap_or_default();
        let mut toks = std::mem::take(&mut p.toks);
        let mut seen = std::collections::BTreeSet::new();
        for (i, kind) in starts {
            if !seen.insert((i, kind)) {
                continue;
            }
            let probe = match kind {
                Start::Expr => {
                    probe_invalid_expression(&mut toks, &levels, i, end, at_end.is_some())
                }
                _ => probe_other(&mut toks, i, kind, end, at_end.is_some()),
            };
            match probe {
                Probe::Nothing => {}
                Probe::Message(m) => {
                    found = (m, toks[i].line);
                    break;
                }
                Probe::ReachedEnd => return at_end,
            }
        }
    }
    // The rest of the text, tokenized after the parser gave up.
    match (&error, unclosed) {
        (Some((e, line, true)), _) => Some((e.clone(), *line)),
        (_, Some(u)) if far_line > u.1 => Some(never_closed(u)),
        _ => Some(found),
    }
}

/// What one probe of CPython's error rules at a token found.
enum Probe {
    Nothing,
    Message(String),
    /// The probe read the last token, whose reading raises.
    ReachedEnd,
}

/// Run `f` on a parser over `toks` positioned at `pos`: its result, where it
/// stopped and how far it looked.
fn sub_parse<T>(
    toks: &mut Vec<Token>,
    pos: usize,
    f: impl FnOnce(&mut Parser) -> PResult<T>,
) -> (PResult<T>, usize, usize) {
    let mut p = Parser::new(std::mem::take(toks));
    p.pos = pos;
    p.far.set(pos);
    let r = f(&mut p);
    let out = (r, p.pos, p.far.get());
    *toks = p.toks;
    out
}

/// CPython's `invalid_expression` and `invalid_legacy_expression` rules at a
/// token where the parser tried an `expression`:
///
/// ```text
/// invalid_expression:
///    | !(NAME STRING | SOFT_KEYWORD) a=disjunction b=expression_without_invalid
///        -> "invalid syntax. Perhaps you forgot a comma?" inside brackets
///    | a=disjunction 'if' b=disjunction !('else'|':')
///        -> "expected 'else' after 'if' expression"
/// invalid_legacy_expression: a=NAME !'(' b=star_expressions
///        -> "Missing parentheses in call to 'print'. Did you mean print(...)?"
/// ```
fn probe_invalid_expression(
    toks: &mut Vec<Token>,
    levels: &[usize],
    i: usize,
    end: usize,
    end_raises: bool,
) -> Probe {
    let reached = |far: usize| end_raises && far >= end;
    let name_at = |toks: &[Token], k: usize| -> Option<String> {
        match &toks.get(k)?.tok {
            Tok::Name(n) if !is_keyword(n) => Some(n.clone()),
            Tok::KwName(n) => Some(n.clone()),
            _ => None,
        }
    };
    let legacy = |n: &Option<String>| matches!(n.as_deref(), Some("print" | "exec"));
    let first = name_at(toks, i);
    let excluded = (first.is_some()
        && matches!(toks.get(i + 1).map(|t| &t.tok), Some(Tok::Str(_))))
        || matches!(first.as_deref(), Some("match" | "case" | "_" | "type"));
    let (a, j, far) = sub_parse(toks, i, |p| p.disjunction());
    if reached(far) {
        return Probe::ReachedEnd;
    }
    if let Ok(a) = a {
        if !excluded {
            let (b, k, far) = sub_parse(toks, j, |p| p.expression());
            if reached(far) {
                return Probe::ReachedEnd;
            }
            let a_legacy = matches!(&a, Expr::Name(n, _) if n == "print" || n == "exec");
            if b.is_ok() && !a_legacy && levels[k.saturating_sub(1)] > 0 {
                return Probe::Message("invalid syntax. Perhaps you forgot a comma?".into());
            }
        }
        if matches!(&toks[j].tok, Tok::Name(n) if n == "if") {
            let (c, k, far) = sub_parse(toks, j + 1, |p| p.disjunction());
            if reached(far) {
                return Probe::ReachedEnd;
            }
            let else_or_colon = matches!(&toks[k].tok, Tok::Name(n) if n == "else")
                || matches!(&toks[k].tok, Tok::Op(":"));
            if c.is_ok() && !else_or_colon {
                return Probe::Message("expected 'else' after 'if' expression".into());
            }
        }
    }
    if legacy(&first) && !matches!(toks.get(i + 1).map(|t| &t.tok), Some(Tok::Op("("))) {
        let (b, _, far) = sub_parse(toks, i + 1, |p| p.star_expressions());
        if reached(far) {
            return Probe::ReachedEnd;
        }
        if b.is_ok() {
            let n = first.unwrap_or_default();
            return Probe::Message(format!(
                "Missing parentheses in call to '{n}'. Did you mean {n}(...)?"
            ));
        }
    }
    Probe::Nothing
}

/// CPython's error rules at a [`Start`] other than [`Start::Expr`].
fn probe_other(
    toks: &mut Vec<Token>,
    i: usize,
    kind: Start,
    end: usize,
    end_raises: bool,
) -> Probe {
    let (r, _, far) = sub_parse(toks, i, |p| -> PResult<Option<String>> {
        Ok(match kind {
            Start::Named => p.invalid_named_expression(i),
            Start::Arg => p.invalid_kwarg(i),
            Start::Star => p.invalid_star(i),
            Start::DictKey(later) => p.invalid_kvpair(i, later),
            Start::Expr => None,
        })
    });
    if end_raises && far >= end {
        return Probe::ReachedEnd;
    }
    match r {
        Ok(Some(m)) => Probe::Message(m),
        _ => Probe::Nothing,
    }
}

/// The CPython wording of a parser error: this parser's messages that name
/// the token it wanted are CPython's generic `invalid syntax`.
fn cpython_message(msg: String) -> String {
    if msg.starts_with("invalid syntax:") {
        "invalid syntax".to_owned()
    } else if msg == "unexpected dedent" {
        "unexpected unindent".to_owned()
    } else {
        msg
    }
}

/// `ast.parse(text, mode="eval")` succeeds: `expressions NEWLINE* ENDMARKER`.
pub(crate) fn parses_as_expression(text: &str) -> bool {
    let source = translate_newlines(text);
    let Ok(toks) = tokenize(&source) else {
        return false;
    };
    let mut p = Parser::new(toks);
    let r = (|| -> PResult<()> {
        p.expression()?;
        while p.eat_op(",") {
            if matches!(p.peek(), Tok::Newline | Tok::End) {
                break;
            }
            p.expression()?;
        }
        p.eat_newline_opt();
        if matches!(p.peek(), Tok::End) {
            Ok(())
        } else {
            err("invalid syntax")
        }
    })();
    // Past the nesting limit this parser gives up where CPython still parses:
    // let the caller's own parser decide.
    match r {
        Ok(()) => true,
        Err(e) => e == STACK_OVERFLOW,
    }
}

/// Parse a lone expression list (an f-string replacement field's text).
fn parse_field_expr(text: &str) -> PResult<Expr> {
    let wrapped = format!("({text})");
    let toks = tokenize(&wrapped)?;
    let mut p = Parser::new(toks);
    let e = p.star_expressions_or_yield()?;
    p.eat_newline_opt();
    if !matches!(p.peek(), Tok::End) {
        return Err("f-string: invalid syntax".into());
    }
    Ok(e)
}

struct Parser {
    toks: Vec<Token>,
    pos: usize,
    /// Verified: a refused `enter` leaves the depth unchanged, so a nesting
    /// error inside a backtracking probe (parenthesised `with`, `match`) does
    /// not shorten the limit for the retry.
    depth: DepthTracker,
    spans: Vec<(usize, usize)>,
    /// Source span of the value of the last assignment / expression statement.
    last_value_span: Option<(usize, usize)>,
    /// What the first statement was: its kind and (for `Expr`/`Assign`) the
    /// span of its value.
    first: Option<(&'static str, Option<(usize, usize)>)>,
    /// The furthest token looked at: where CPython's parser, which reads
    /// tokens on demand, reports a generic syntax error.
    far: Cell<usize>,
    /// Where CPython's error rules would be tried, in order, when recording
    /// for [`syntax_error_message`].
    expr_starts: Option<Vec<(usize, Start)>>,
}

/// The kind of place a [`Parser::expr_starts`] entry records, which decides
/// the error rules CPython's second pass tries there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Start {
    /// `named_expression`: `invalid_named_expression`.
    Named,
    /// `expression`: `invalid_expression`, `invalid_legacy_expression`.
    Expr,
    /// A call argument: `invalid_kwarg`, `invalid_starred_expression`.
    Arg,
    /// A `*` in a `star_named_expression`.
    Star,
    /// A dictionary key; `true` after the first pair.
    DictKey(bool),
}

const KEYWORDS: [&str; 35] = [
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue",
    "def", "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import",
    "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while",
    "with", "yield",
];

pub(super) fn is_keyword(s: &str) -> bool {
    KEYWORDS.contains(&s)
}

/// The identifier `tok` spells, if any: a name that is not a hard keyword, or
/// a [`Tok::KwName`] (a non-ASCII spelling of one, which is still a name).
fn ident(tok: &Tok) -> Option<&str> {
    match tok {
        Tok::Name(n) if !is_keyword(n) => Some(n),
        Tok::KwName(n) => Some(n),
        _ => None,
    }
}

fn err<T>(msg: &str) -> PResult<T> {
    Err(msg.to_string())
}

impl Parser {
    fn new(toks: Vec<Token>) -> Self {
        Parser {
            toks,
            pos: 0,
            depth: DepthTracker::new(MAX_DEPTH),
            spans: Vec::new(),
            last_value_span: None,
            first: None,
            far: Cell::new(0),
            expr_starts: None,
        }
    }

    // --- token helpers ----------------------------------------------------

    fn peek(&self) -> &Tok {
        self.far.set(self.far.get().max(self.pos));
        &self.toks[self.pos].tok
    }

    fn peek_at(&self, k: usize) -> &Tok {
        let i = (self.pos + k).min(self.toks.len() - 1);
        self.far.set(self.far.get().max(i));
        &self.toks[i].tok
    }

    fn advance(&mut self) -> &Token {
        let t = &self.toks[self.pos];
        if self.pos + 1 < self.toks.len() {
            self.pos += 1;
        }
        t
    }

    fn is_op(&self, op: &str) -> bool {
        matches!(self.peek(), Tok::Op(o) if *o == op)
    }

    fn is_op_at(&self, k: usize, op: &str) -> bool {
        matches!(self.peek_at(k), Tok::Op(o) if *o == op)
    }

    fn eat_op(&mut self, op: &str) -> bool {
        if self.is_op(op) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect_op(&mut self, op: &str) -> PResult<()> {
        if self.eat_op(op) {
            Ok(())
        } else {
            Err(format!("invalid syntax: expected '{op}'"))
        }
    }

    fn is_kw(&self, kw: &str) -> bool {
        matches!(self.peek(), Tok::Name(n) if n == kw)
    }

    fn is_kw_at(&self, k: usize, kw: &str) -> bool {
        matches!(self.peek_at(k), Tok::Name(n) if n == kw)
    }

    fn eat_kw(&mut self, kw: &str) -> bool {
        if self.is_kw(kw) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect_kw(&mut self, kw: &str) -> PResult<()> {
        if self.eat_kw(kw) {
            Ok(())
        } else {
            Err(format!("invalid syntax: expected '{kw}'"))
        }
    }

    fn eat_newline_opt(&mut self) {
        while matches!(self.peek(), Tok::Newline) {
            self.advance();
        }
    }

    /// An identifier that is not a hard keyword.
    fn name(&mut self) -> PResult<String> {
        match ident(self.peek()) {
            Some(n) => {
                let n = n.to_owned();
                self.advance();
                Ok(n)
            }
            None => err("invalid syntax: expected a name"),
        }
    }

    fn enter(&mut self) -> PResult<()> {
        self.depth.enter().or_else(|()| err(STACK_OVERFLOW))
    }

    fn leave(&mut self) {
        self.depth.exit();
    }

    fn record_span(&mut self, first_tok: usize) {
        let last = self.pos.saturating_sub(1).max(first_tok);
        let (a, b) = (self.toks[first_tok].start, self.toks[last].end);
        if a < b {
            self.spans.push((a, b));
        }
    }

    // --- statements -------------------------------------------------------

    /// `statements` until a dedent (in a block) or the end marker.
    fn statements(&mut self, in_block: bool) -> PResult<Vec<Stmt>> {
        let mut out = Vec::new();
        loop {
            match self.peek() {
                Tok::End => break,
                Tok::Dedent if in_block => break,
                Tok::Newline => {
                    self.advance();
                }
                Tok::Indent => return err("unexpected indent"),
                Tok::Dedent => return err("unexpected dedent"),
                _ => {
                    let before = out.len();
                    let was_first = self.first.is_none() && !in_block;
                    self.last_value_span = None;
                    self.statement(&mut out)?;
                    if was_first && out.len() > before {
                        let kind = stmt_kind(&out[before]);
                        let span = match &out[before] {
                            Stmt::Expr(_) | Stmt::Assign(..) | Stmt::AugAssign(..) => {
                                self.last_value_span
                            }
                            _ => None,
                        };
                        self.first = Some((kind, span));
                    }
                }
            }
        }
        Ok(out)
    }

    fn statement(&mut self, out: &mut Vec<Stmt>) -> PResult<()> {
        self.enter()?;
        let r = self.statement_inner(out);
        self.leave();
        r
    }

    fn statement_inner(&mut self, out: &mut Vec<Stmt>) -> PResult<()> {
        if let Tok::Name(n) = self.peek().clone() {
            match n.as_str() {
                "if" => {
                    out.push(self.if_stmt()?);
                    return Ok(());
                }
                "while" => {
                    out.push(self.while_stmt()?);
                    return Ok(());
                }
                "for" => {
                    out.push(self.for_stmt()?);
                    return Ok(());
                }
                "try" => {
                    out.push(self.try_stmt()?);
                    return Ok(());
                }
                "with" => {
                    out.push(self.with_stmt(false)?);
                    return Ok(());
                }
                "def" => {
                    out.push(self.funcdef(false)?);
                    return Ok(());
                }
                "class" => {
                    out.push(self.classdef()?);
                    return Ok(());
                }
                "async" => {
                    out.push(self.async_stmt()?);
                    return Ok(());
                }
                "match" => {
                    if let Some(s) = self.try_match()? {
                        out.push(s);
                        return Ok(());
                    }
                }
                _ => {}
            }
        }
        if self.is_op("@") {
            out.push(self.decorated()?);
            return Ok(());
        }
        self.simple_stmts(out)
    }

    fn simple_stmts(&mut self, out: &mut Vec<Stmt>) -> PResult<()> {
        loop {
            out.push(self.simple_stmt()?);
            if self.eat_op(";") {
                if matches!(self.peek(), Tok::Newline) {
                    break;
                }
                continue;
            }
            break;
        }
        match self.peek() {
            Tok::Newline => {
                self.advance();
                Ok(())
            }
            Tok::End => Ok(()),
            _ => err("invalid syntax"),
        }
    }

    /// The line of the next token (a compound statement's keyword).
    fn line(&self) -> u32 {
        self.toks[self.pos].line
    }

    /// The `:` and block of a compound statement: `what` names it as
    /// CPython's `expected an indented block after ...` does, `line` is the
    /// line of its keyword, and `forced` marks the headers whose `:` is a
    /// forced token (`&&':'`), missing which is `expected ':'` whatever
    /// follows; for the others that is only so at the end of the line.
    fn block(&mut self, what: &str, line: u32, forced: bool) -> PResult<Vec<Stmt>> {
        if !self.eat_op(":") {
            return if forced || matches!(self.peek(), Tok::Newline) {
                err("expected ':'")
            } else {
                err("invalid syntax")
            };
        }
        if matches!(self.peek(), Tok::Newline) {
            self.advance();
            if !matches!(self.peek(), Tok::Indent) {
                return Err(format!(
                    "expected an indented block after {what} on line {line}"
                ));
            }
            self.advance();
            let body = self.statements(true)?;
            if body.is_empty() {
                return err("expected an indented block");
            }
            if !matches!(self.peek(), Tok::Dedent) {
                return err("invalid syntax");
            }
            self.advance();
            Ok(body)
        } else {
            let mut out = Vec::new();
            self.simple_stmts(&mut out)?;
            Ok(out)
        }
    }

    fn simple_stmt(&mut self) -> PResult<Stmt> {
        let first = self.pos;
        if let Tok::Name(n) = self.peek().clone() {
            match n.as_str() {
                "pass" => {
                    self.advance();
                    return Ok(Stmt::Pass);
                }
                "break" => {
                    self.advance();
                    return Ok(Stmt::Break);
                }
                "continue" => {
                    self.advance();
                    return Ok(Stmt::Continue);
                }
                "return" => {
                    self.advance();
                    let v = if self.at_stmt_end() {
                        None
                    } else {
                        let f = self.pos;
                        let e = self.star_expressions()?;
                        self.record_span(f);
                        Some(e)
                    };
                    return Ok(Stmt::Return(v));
                }
                "raise" => {
                    self.advance();
                    if self.at_stmt_end() {
                        return Ok(Stmt::Raise(None, None));
                    }
                    let f = self.pos;
                    let e = self.expression()?;
                    self.record_span(f);
                    let cause = if self.eat_kw("from") {
                        let f = self.pos;
                        let c = self.expression()?;
                        self.record_span(f);
                        Some(c)
                    } else {
                        None
                    };
                    return Ok(Stmt::Raise(Some(e), cause));
                }
                "global" | "nonlocal" => {
                    let which = if n.as_str() == "global" {
                        "Global"
                    } else {
                        "Nonlocal"
                    };
                    self.advance();
                    self.name()?;
                    while self.eat_op(",") {
                        self.name()?;
                    }
                    return Ok(Stmt::Unsupported(which));
                }
                "del" => {
                    self.advance();
                    return self.del_stmt();
                }
                "assert" => {
                    self.advance();
                    let f = self.pos;
                    let test = self.expression()?;
                    self.record_span(f);
                    let msg = if self.eat_op(",") {
                        let f = self.pos;
                        let m = self.expression()?;
                        self.record_span(f);
                        Some(m)
                    } else {
                        None
                    };
                    return Ok(Stmt::Assert(test, msg));
                }
                "import" => {
                    self.advance();
                    self.import_names()?;
                    return Ok(Stmt::Unsupported("Import"));
                }
                "from" => {
                    self.advance();
                    self.import_from()?;
                    return Ok(Stmt::Unsupported("ImportFrom"));
                }
                "type"
                    // `type X = ...` / `type X[T] = ...` (soft keyword).
                    if ident(self.peek_at(1)).is_some()
                        && (self.is_op_at(2, "=") || self.is_op_at(2, "["))
                    => {
                        self.advance();
                        self.advance();
                        if self.is_op("[") {
                            self.type_params()?;
                        }
                        self.expect_op("=")?;
                        self.expression()?;
                        return Ok(Stmt::Unsupported("TypeAlias"));
                    }
                _ => {}
            }
        }
        // Assignment or expression statement.
        let lhs = self.star_expressions_or_yield()?;
        if self.is_op("=") {
            let mut targets = Vec::new();
            let mut cur = lhs;
            let mut cur_start = first;
            let mut vspan = None;
            while self.is_op("=") {
                if let Err(e) = check_target(&cur, Ctx::Store) {
                    if targets.is_empty()
                        && let Some(m) = self.invalid_named_assignment(first)
                    {
                        return Err(m);
                    }
                    return Err(e);
                }
                if !matches!(cur, Expr::Name(..)) {
                    self.record_span_range(cur_start, self.pos - 1);
                }
                targets.push(cur);
                self.advance();
                let vf = self.pos;
                cur_start = vf;
                cur = self.star_expressions_or_yield()?;
                vspan = self.span_since(vf);
            }
            self.last_value_span = vspan;
            if let Some((a, b)) = vspan {
                self.spans.push((a, b));
            }
            return Ok(Stmt::Assign(targets, cur));
        }
        if let Some(op) = self.aug_op() {
            // single_target: Name / Attribute / Subscript
            match &lhs {
                Expr::Name(..) | Expr::Attribute(..) | Expr::Subscript(..) => {}
                other => {
                    return Err(format!(
                        "'{}' is an illegal expression for augmented assignment",
                        expr_name(other)
                    ));
                }
            }
            self.record_span_range(first, self.pos);
            self.advance();
            let vf = self.pos;
            let rhs = self.star_expressions_or_yield()?;
            self.last_value_span = self.span_since(vf);
            self.record_span(vf);
            return Ok(Stmt::AugAssign(lhs, op, rhs));
        }
        if self.is_op(":") {
            // Annotated assignment.
            let bad = match &lhs {
                Expr::Name(..) | Expr::Attribute(..) | Expr::Subscript(..) => None,
                Expr::Tuple(_) => Some("only single target (not tuple) can be annotated"),
                Expr::List(_) => Some("only single target (not list) can be annotated"),
                _ => Some("illegal target for annotation"),
            };
            self.advance();
            // CPython's rules for these errors need the annotation to parse.
            self.expression()?;
            if let Some(m) = bad {
                return err(m);
            }
            if self.eat_op("=") {
                self.star_expressions_or_yield()?;
            }
            return Ok(Stmt::Unsupported("AnnAssign"));
        }
        self.last_value_span = self.span_since(first);
        self.record_span(first);
        Ok(Stmt::Expr(lhs))
    }

    /// Record the span of tokens `from..to` (exclusive of `to`).
    /// CPython's `invalid_named_expression` alternatives that its second pass
    /// tries on a statement whose first assignment target is invalid, at the
    /// statement start and after each top-level comma before the `=`:
    ///
    /// ```text
    /// | a=NAME '=' b=bitwise_or !('='|':=')
    ///     -> "invalid syntax. Maybe you meant '==' or ':=' instead of '='?"
    /// | !(list|tuple|genexp|'True'|'None'|'False') a=bitwise_or b='=' bitwise_or !('='|':=')
    ///     -> "cannot assign to %s here. Maybe you meant '==' instead of '='?"
    /// ```
    fn invalid_named_assignment(&mut self, first: usize) -> Option<String> {
        let eq = self.pos;
        let mut starts = vec![first];
        let mut depth = 0usize;
        for k in first..eq {
            match self.toks[k].tok {
                Tok::Op("(" | "[" | "{") => depth += 1,
                Tok::Op(")" | "]" | "}") => depth = depth.saturating_sub(1),
                Tok::Op(",") if depth == 0 => starts.push(k + 1),
                _ => {}
            }
        }
        let saved = self.pos;
        let mut found = None;
        for s in starts {
            if let Some(m) = self.named_assignment_at(s) {
                found = Some(m);
                break;
            }
        }
        self.pos = saved;
        found
    }

    /// One [`Self::invalid_named_assignment`] probe at token `s`.
    fn named_assignment_at(&mut self, s: usize) -> Option<String> {
        // `b=bitwise_or !('='|':=')` from token `k`.
        let rhs_ok = |p: &mut Self, k: usize| -> bool {
            p.pos = k;
            p.bitwise_or().is_ok() && !p.is_op("=") && !p.is_op(":=")
        };
        if ident(&self.toks[s].tok).is_some()
            && matches!(self.toks.get(s + 1).map(|t| &t.tok), Some(Tok::Op("=")))
            && rhs_ok(self, s + 2)
        {
            return Some("invalid syntax. Maybe you meant '==' or ':=' instead of '='?".into());
        }
        // The lookahead `!(list|tuple|genexp|'True'|'None'|'False')`.
        self.pos = s;
        let excluded = match &self.toks[s].tok {
            Tok::Name(n) => matches!(n.as_str(), "True" | "None" | "False"),
            Tok::Op("[") => matches!(self.atom(), Ok(Expr::List(_))),
            Tok::Op("(") => matches!(
                self.atom(),
                Ok(Expr::Tuple(_) | Expr::Unsupported("GeneratorExp"))
            ),
            _ => false,
        };
        if excluded {
            return None;
        }
        self.pos = s;
        let a = self.bitwise_or().ok()?;
        if !self.is_op("=") {
            return None;
        }
        let eq = self.pos;
        rhs_ok(self, eq + 1).then(|| {
            format!(
                "cannot assign to {} here. Maybe you meant '==' instead of '='?",
                expr_name(&a)
            )
        })
    }

    /// `invalid_named_expression` at token `s` (all three alternatives).
    fn invalid_named_expression(&mut self, s: usize) -> Option<String> {
        self.pos = s;
        if let Ok(a) = self.expression()
            && self.eat_op(":=")
            && self.expression().is_ok()
        {
            return Some(format!(
                "cannot use assignment expressions with {}",
                expr_name(&a)
            ));
        }
        self.named_assignment_at(s)
    }

    /// `invalid_kwarg` and `invalid_starred_expression` at a call argument.
    fn invalid_kwarg(&mut self, s: usize) -> Option<String> {
        let tok = |p: &Self, k: usize| p.toks.get(k).map(|t| t.tok.clone());
        let is = |t: Option<Tok>, op: &str| matches!(t, Some(Tok::Op(o)) if o == op);
        if let Some(Tok::Name(n)) = tok(self, s)
            && matches!(n.as_str(), "True" | "False" | "None")
            && is(tok(self, s + 1), "=")
        {
            return Some(format!("cannot assign to {n}"));
        }
        let name_eq = ident(&self.toks[s].tok).is_some() && is(tok(self, s + 1), "=");
        if name_eq {
            if is(tok(self, s + 2), ",") || is(tok(self, s + 2), ")") {
                return Some("expected argument value expression".into());
            }
            self.pos = s + 2;
            if self.expression().is_ok()
                && (self.is_kw("for") || (self.is_kw("async") && self.is_kw_at(1, "for")))
                && self.comp_clauses().is_ok()
            {
                return Some("invalid syntax. Maybe you meant '==' or ':=' instead of '='?".into());
            }
        } else {
            self.pos = s;
            if self.expression().is_ok() && self.is_op("=") {
                return Some(
                    "expression cannot contain assignment, perhaps you meant \"==\"?".into(),
                );
            }
        }
        for (star, what) in [("**", "keyword"), ("*", "iterable")] {
            self.pos = s;
            if self.eat_op(star)
                && self.expression().is_ok()
                && self.eat_op("=")
                && self.expression().is_ok()
            {
                return Some(format!("cannot assign to {what} argument unpacking"));
            }
        }
        if is(tok(self, s), "*") {
            return self.invalid_star(s);
        }
        None
    }

    /// A `*` that no expression follows: `Invalid star expression`.
    fn invalid_star(&mut self, s: usize) -> Option<String> {
        self.pos = s + 1;
        if self.expression().is_err() {
            return Some("Invalid star expression".into());
        }
        None
    }

    /// `invalid_kvpair` / `invalid_double_starred_kvpairs` at a dictionary
    /// key (`later`: after the first pair, where a key without `:` is
    /// `':' expected after dictionary key`).
    fn invalid_kvpair(&mut self, s: usize, later: bool) -> Option<String> {
        self.pos = s;
        self.expression().ok()?;
        if !self.eat_op(":") {
            return later.then(|| "':' expected after dictionary key".into());
        }
        if self.is_op("*") {
            self.advance();
            if self.bitwise_or().is_ok() {
                return Some("cannot use a starred expression in a dictionary value".into());
            }
            return None;
        }
        if self.is_op("}") || self.is_op(",") {
            return Some("expression expected after dictionary key and ':'".into());
        }
        None
    }

    fn record_span_range(&mut self, from: usize, to: usize) {
        if to > from {
            let (a, b) = (self.toks[from].start, self.toks[to - 1].end);
            if a < b {
                self.spans.push((a, b));
            }
        }
    }

    fn span_since(&self, first_tok: usize) -> Option<(usize, usize)> {
        let last = self.pos.saturating_sub(1).max(first_tok);
        let (a, b) = (self.toks[first_tok].start, self.toks[last].end);
        (a < b).then_some((a, b))
    }

    fn at_stmt_end(&self) -> bool {
        matches!(self.peek(), Tok::Newline | Tok::End) || self.is_op(";")
    }

    fn aug_op(&self) -> Option<BinOp> {
        let Tok::Op(o) = self.peek() else { return None };
        Some(match *o {
            "+=" => BinOp::Add,
            "-=" => BinOp::Sub,
            "*=" => BinOp::Mult,
            "@=" => BinOp::MatMult,
            "/=" => BinOp::Div,
            "%=" => BinOp::Mod,
            "&=" => BinOp::BitAnd,
            "|=" => BinOp::BitOr,
            "^=" => BinOp::BitXor,
            "<<=" => BinOp::LShift,
            ">>=" => BinOp::RShift,
            "**=" => BinOp::Pow,
            "//=" => BinOp::FloorDiv,
            _ => return None,
        })
    }

    fn del_stmt(&mut self) -> PResult<Stmt> {
        let mut targets = Vec::new();
        loop {
            let e = self.bitwise_or_star()?;
            check_target(&e, Ctx::Del)?;
            targets.push(e);
            if self.eat_op(",") {
                if self.at_stmt_end() {
                    break;
                }
                continue;
            }
            break;
        }
        if !self.at_stmt_end() {
            return err("invalid syntax");
        }
        Ok(Stmt::Delete(targets))
    }

    fn dotted_name(&mut self) -> PResult<()> {
        self.name()?;
        while self.eat_op(".") {
            self.name()?;
        }
        Ok(())
    }

    fn import_names(&mut self) -> PResult<()> {
        loop {
            self.dotted_name()?;
            if self.eat_kw("as") {
                self.name()?;
            }
            if !self.eat_op(",") {
                break;
            }
        }
        Ok(())
    }

    fn import_from(&mut self) -> PResult<()> {
        let mut dots = 0;
        loop {
            if self.eat_op(".") {
                dots += 1;
            } else if self.eat_op("...") {
                dots += 3;
            } else {
                break;
            }
        }
        if !self.is_kw("import") {
            self.dotted_name()?;
        } else if dots == 0 {
            return err("invalid syntax");
        }
        self.expect_kw("import")?;
        if self.eat_op("*") {
            return Ok(());
        }
        let paren = self.eat_op("(");
        loop {
            self.name()?;
            if self.eat_kw("as") {
                self.name()?;
            }
            if !self.eat_op(",") {
                break;
            }
            if paren && self.is_op(")") {
                break;
            }
        }
        if paren {
            self.expect_op(")")?;
        }
        Ok(())
    }

    fn if_stmt(&mut self) -> PResult<Stmt> {
        let what = if self.is_kw("elif") {
            "'elif' statement"
        } else {
            "'if' statement"
        };
        let line = self.line();
        self.advance(); // if / elif
        let f = self.pos;
        let test = self.named_expression()?;
        self.record_span(f);
        let body = self.block(what, line, false)?;
        let orelse = if self.is_kw("elif") {
            vec![self.if_stmt()?]
        } else if self.is_kw("else") {
            self.else_block()?
        } else {
            Vec::new()
        };
        Ok(Stmt::If(test, body, orelse))
    }

    /// `else_block: 'else' &&':' block`.
    fn else_block(&mut self) -> PResult<Vec<Stmt>> {
        let line = self.line();
        self.advance();
        self.block("'else' statement", line, true)
    }

    fn while_stmt(&mut self) -> PResult<Stmt> {
        let line = self.line();
        self.advance();
        let f = self.pos;
        let test = self.named_expression()?;
        self.record_span(f);
        let body = self.block("'while' statement", line, false)?;
        let orelse = if self.is_kw("else") {
            self.else_block()?
        } else {
            Vec::new()
        };
        Ok(Stmt::While(test, body, orelse))
    }

    fn for_stmt(&mut self) -> PResult<Stmt> {
        let line = self.line();
        self.advance();
        let target = self.star_targets()?;
        self.expect_kw("in")?;
        let f = self.pos;
        let iter = self.star_expressions()?;
        self.record_span(f);
        let body = self.block("'for' statement", line, false)?;
        let orelse = if self.is_kw("else") {
            self.else_block()?
        } else {
            Vec::new()
        };
        Ok(Stmt::For(target, iter, body, orelse))
    }

    /// `star_targets` for `for` and comprehensions: bitwise-or level
    /// expressions (so `in` is left for the caller) validated as targets.
    fn star_targets(&mut self) -> PResult<Expr> {
        let first = self.bitwise_or_star()?;
        let e = if self.is_op(",") {
            let mut elts = vec![first];
            while self.eat_op(",") {
                if self.is_kw("in") || self.is_op("=") {
                    break;
                }
                elts.push(self.bitwise_or_star()?);
            }
            Expr::Tuple(elts)
        } else {
            first
        };
        check_target(&e, Ctx::Store)?;
        Ok(e)
    }

    fn try_stmt(&mut self) -> PResult<Stmt> {
        let line = self.line();
        self.advance();
        let body = self.block("'try' statement", line, true)?;
        let mut handlers = Vec::new();
        let mut star = None::<bool>;
        while self.is_kw("except") {
            let line = self.line();
            self.advance();
            let is_star = self.eat_op("*");
            match star {
                None => star = Some(is_star),
                Some(s) if s != is_star => {
                    return err("cannot have both 'except' and 'except*' on the same 'try'");
                }
                _ => {}
            }
            let (type_, name) = if self.is_op(":") {
                if is_star {
                    return err("expected one or more exception types");
                }
                (None, None)
            } else {
                let t = self.expression()?;
                if self.is_op(",") {
                    return err("multiple exception types must be parenthesized");
                }
                let n = if self.eat_kw("as") {
                    Some(self.name()?)
                } else {
                    None
                };
                (Some(t), n)
            };
            let what = if is_star {
                "'except*' statement"
            } else {
                "'except' statement"
            };
            let hbody = self.block(what, line, false)?;
            handlers.push(Handler {
                type_,
                name,
                body: hbody,
            });
        }
        let orelse = if !handlers.is_empty() && self.is_kw("else") {
            self.else_block()?
        } else {
            Vec::new()
        };
        let finalbody = if self.is_kw("finally") {
            let line = self.line();
            self.advance();
            self.block("'finally' statement", line, true)?
        } else {
            Vec::new()
        };
        if handlers.is_empty() && finalbody.is_empty() {
            return err("expected 'except' or 'finally' block");
        }
        if star == Some(true) {
            return Ok(Stmt::Unsupported("TryStar"));
        }
        Ok(Stmt::Try(body, handlers, orelse, finalbody))
    }

    fn with_stmt(&mut self, is_async: bool) -> PResult<Stmt> {
        let line = self.line();
        self.advance();
        let items = self.with_items()?;
        let body = self.block("'with' statement", line, false)?;
        if is_async {
            return Ok(Stmt::Unsupported("AsyncWith"));
        }
        Ok(Stmt::With(items, body))
    }

    fn with_items(&mut self) -> PResult<Vec<WithItem>> {
        // The parenthesised form first: `with (a as b, c):`.
        if self.is_op("(") {
            let save = self.pos;
            let attempt = (|| -> PResult<Vec<WithItem>> {
                self.advance();
                let mut items = Vec::new();
                loop {
                    items.push(self.with_item()?);
                    if !self.eat_op(",") {
                        break;
                    }
                    if self.is_op(")") {
                        break;
                    }
                }
                self.expect_op(")")?;
                if !self.is_op(":") {
                    return err("not a parenthesised with");
                }
                Ok(items)
            })();
            match attempt {
                Ok(items) => return Ok(items),
                Err(_) => self.pos = save,
            }
        }
        let mut items = vec![self.with_item()?];
        while self.eat_op(",") {
            items.push(self.with_item()?);
        }
        Ok(items)
    }

    fn with_item(&mut self) -> PResult<WithItem> {
        let f = self.pos;
        let context_expr = self.expression()?;
        self.record_span(f);
        let optional_vars = if self.eat_kw("as") {
            let t = self.star_target_single()?;
            Some(t)
        } else {
            None
        };
        Ok(WithItem {
            context_expr,
            optional_vars,
        })
    }

    fn star_target_single(&mut self) -> PResult<Expr> {
        let e = self.bitwise_or_star()?;
        check_target(&e, Ctx::Store)?;
        Ok(e)
    }

    fn async_stmt(&mut self) -> PResult<Stmt> {
        self.advance(); // async
        if self.is_kw("def") {
            self.funcdef(false)?;
            return Ok(Stmt::Unsupported("AsyncFunctionDef"));
        }
        if self.is_kw("for") {
            self.for_stmt()?;
            return Ok(Stmt::Unsupported("AsyncFor"));
        }
        if self.is_kw("with") {
            return self.with_stmt(true);
        }
        err("invalid syntax")
    }

    fn decorated(&mut self) -> PResult<Stmt> {
        while self.eat_op("@") {
            self.named_expression()?;
            if !matches!(self.peek(), Tok::Newline) {
                return err("invalid syntax");
            }
            self.advance();
        }
        match self.peek() {
            Tok::Name(n) if n == "def" => self.funcdef(true),
            Tok::Name(n) if n == "class" => self.classdef(),
            Tok::Name(n) if n == "async" => {
                self.advance();
                if !self.is_kw("def") {
                    return err("invalid syntax");
                }
                self.funcdef(true)?;
                Ok(Stmt::Unsupported("AsyncFunctionDef"))
            }
            _ => err("invalid syntax"),
        }
    }

    fn type_params(&mut self) -> PResult<()> {
        self.expect_op("[")?;
        loop {
            if self.eat_op("**") || self.eat_op("*") {
                self.name()?;
                if self.eat_op("=") {
                    self.expression()?;
                }
            } else {
                self.name()?;
                if self.eat_op(":") {
                    self.expression()?;
                }
                if self.eat_op("=") {
                    self.expression()?;
                }
            }
            if !self.eat_op(",") {
                break;
            }
            if self.is_op("]") {
                break;
            }
        }
        self.expect_op("]")
    }

    fn funcdef(&mut self, has_decorators: bool) -> PResult<Stmt> {
        let line = self.line();
        self.advance(); // def
        let name = self.name()?;
        if self.is_op("[") {
            self.type_params()?;
        }
        if !self.eat_op("(") {
            return err("expected '('");
        }
        let params = self.parameters(true, ")")?;
        self.expect_op(")")?;
        if self.eat_op("->") {
            self.expression()?;
        }
        let body = self.block("function definition", line, true)?;
        Ok(Stmt::FunctionDef(Arc::new(FuncDef {
            name,
            params,
            body,
            lambda_body: None,
            has_decorators,
        })))
    }

    fn classdef(&mut self) -> PResult<Stmt> {
        let line = self.line();
        self.advance();
        self.name()?;
        if self.is_op("[") {
            self.type_params()?;
        }
        if self.eat_op("(") {
            self.call_arguments()?;
            self.expect_op(")")?;
        }
        self.block("class definition", line, false)?;
        Ok(Stmt::Unsupported("ClassDef"))
    }

    /// Parameters up to (not including) the closing token. `annotations`
    /// allows `name: expr` (for `def`, not `lambda`).
    fn parameters(&mut self, annotations: bool, close: &str) -> PResult<Params> {
        let mut p = Params::default();
        let mut seen_default = false;
        let mut seen_star = false;
        let mut seen_slash = false;
        let mut seen_kwarg = false;
        loop {
            if self.is_op(close) {
                break;
            }
            if seen_kwarg {
                return err("arguments cannot follow var-keyword argument");
            }
            if self.eat_op("/") {
                if seen_slash || seen_star || p.args.is_empty() {
                    return err("invalid syntax: '/'");
                }
                seen_slash = true;
            } else if self.eat_op("**") {
                let n = self.name()?;
                if annotations && self.eat_op(":") {
                    self.expression()?;
                }
                if self.is_op("=") {
                    return err("var-keyword argument cannot have default value");
                }
                p.kwarg = Some(n);
                seen_kwarg = true;
            } else if self.eat_op("*") {
                if seen_star {
                    return err("* argument may appear only once");
                }
                seen_star = true;
                if self.is_op(",") {
                    // bare `*`: a named parameter must follow.
                    let next_is_name = ident(self.peek_at(1)).is_some();
                    if !next_is_name {
                        return err("named arguments must follow bare *");
                    }
                } else if self.is_op(close) {
                    return err("named arguments must follow bare *");
                } else {
                    let n = self.name()?;
                    if annotations && self.eat_op(":") {
                        // `*args: *Ts` is allowed.
                        if self.eat_op("*") {
                            self.bitwise_or()?;
                        } else {
                            self.expression()?;
                        }
                    }
                    if self.is_op("=") {
                        return err("var-positional argument cannot have default value");
                    }
                    p.vararg = Some(n);
                }
            } else {
                let n = self.name()?;
                if annotations && self.eat_op(":") {
                    self.expression()?;
                }
                let has_default = if self.eat_op("=") {
                    let d = self.expression()?;
                    if seen_star {
                        // keyword-only default: ignored by Procedure.
                    } else {
                        p.defaults.push(d);
                    }
                    true
                } else {
                    false
                };
                if seen_star {
                    p.kwonly += 1;
                } else {
                    if !has_default && seen_default {
                        return err("non-default argument follows default argument");
                    }
                    seen_default |= has_default;
                    p.args.push(n);
                }
            }
            if !self.eat_op(",") {
                break;
            }
        }
        Ok(p)
    }

    // --- match ------------------------------------------------------------

    /// `match` is a soft keyword: try the statement, else give the position
    /// back so it parses as an ordinary expression statement.
    fn try_match(&mut self) -> PResult<Option<Stmt>> {
        let save = self.pos;
        let attempt = (|| -> PResult<()> {
            self.advance(); // match
            let first = self.star_named_expression()?;
            if self.is_op(",") {
                let _ = first;
                while self.eat_op(",") {
                    if self.is_op(":") {
                        break;
                    }
                    self.star_named_expression()?;
                }
            }
            self.expect_op(":")?;
            if !matches!(self.peek(), Tok::Newline) {
                return err("not a match");
            }
            self.advance();
            if !matches!(self.peek(), Tok::Indent) {
                return err("not a match");
            }
            self.advance();
            if !self.is_kw("case") {
                return err("not a match");
            }
            Ok(())
        })();
        if attempt.is_err() {
            self.pos = save;
            return Ok(None);
        }
        // Committed: parse the case blocks.
        while self.is_kw("case") {
            let line = self.line();
            self.advance();
            self.patterns()?;
            if self.eat_kw("if") {
                self.named_expression()?;
            }
            self.block("'case' statement", line, false)?;
            self.eat_newline_opt();
        }
        if !matches!(self.peek(), Tok::Dedent) {
            return err("invalid syntax");
        }
        self.advance();
        Ok(Some(Stmt::Unsupported("Match")))
    }

    fn patterns(&mut self) -> PResult<()> {
        self.maybe_star_pattern()?;
        while self.eat_op(",") {
            if self.is_op(":") || self.is_kw("if") {
                break;
            }
            self.maybe_star_pattern()?;
        }
        Ok(())
    }

    fn maybe_star_pattern(&mut self) -> PResult<()> {
        if self.eat_op("*") {
            self.name()?;
            return Ok(());
        }
        self.as_pattern()
    }

    fn as_pattern(&mut self) -> PResult<()> {
        self.or_pattern()?;
        if self.eat_kw("as") {
            self.name()?;
        }
        Ok(())
    }

    fn or_pattern(&mut self) -> PResult<()> {
        self.closed_pattern()?;
        while self.eat_op("|") {
            self.closed_pattern()?;
        }
        Ok(())
    }

    fn closed_pattern(&mut self) -> PResult<()> {
        self.enter()?;
        let r = self.closed_pattern_inner();
        self.leave();
        r
    }

    fn closed_pattern_inner(&mut self) -> PResult<()> {
        match self.peek().clone() {
            Tok::Number(_) => {
                self.advance();
                if self.is_op("+") || self.is_op("-") {
                    self.advance();
                    if !matches!(self.peek(), Tok::Number(_)) {
                        return err("invalid pattern");
                    }
                    self.advance();
                }
                Ok(())
            }
            Tok::Op("-") => {
                self.advance();
                if !matches!(self.peek(), Tok::Number(_)) {
                    return err("invalid pattern");
                }
                self.advance();
                if self.is_op("+") || self.is_op("-") {
                    self.advance();
                    if !matches!(self.peek(), Tok::Number(_)) {
                        return err("invalid pattern");
                    }
                    self.advance();
                }
                Ok(())
            }
            Tok::Str(_) => {
                self.strings()?;
                Ok(())
            }
            Tok::Name(n) if matches!(n.as_str(), "None" | "True" | "False") => {
                self.advance();
                Ok(())
            }
            Tok::Name(n) if !is_keyword(&n) => {
                self.advance();
                let mut dotted = false;
                while self.eat_op(".") {
                    dotted = true;
                    self.name()?;
                }
                if self.eat_op("(") {
                    // class pattern
                    loop {
                        if self.is_op(")") {
                            break;
                        }
                        if matches!(self.peek(), Tok::Name(_) | Tok::KwName(_))
                            && self.is_op_at(1, "=")
                        {
                            self.advance();
                            self.advance();
                        }
                        self.as_pattern()?;
                        if !self.eat_op(",") {
                            break;
                        }
                    }
                    self.expect_op(")")?;
                } else if dotted {
                    // value pattern
                }
                Ok(())
            }
            Tok::Op("(") | Tok::Op("[") => {
                let close = if self.is_op("(") { ")" } else { "]" };
                self.advance();
                loop {
                    if self.is_op(close) {
                        break;
                    }
                    self.maybe_star_pattern()?;
                    if !self.eat_op(",") {
                        break;
                    }
                }
                self.expect_op(close)
            }
            Tok::Op("{") => {
                self.advance();
                loop {
                    if self.is_op("}") {
                        break;
                    }
                    if self.eat_op("**") {
                        self.name()?;
                    } else {
                        match self.peek().clone() {
                            Tok::Number(_) | Tok::Str(_) | Tok::Op("-") => self.closed_pattern()?,
                            Tok::Name(_) | Tok::KwName(_) => {
                                self.advance();
                                while self.eat_op(".") {
                                    self.name()?;
                                }
                            }
                            _ => return err("invalid pattern"),
                        }
                        self.expect_op(":")?;
                        self.as_pattern()?;
                    }
                    if !self.eat_op(",") {
                        break;
                    }
                }
                self.expect_op("}")
            }
            _ => err("invalid pattern"),
        }
    }

    // --- expressions ------------------------------------------------------

    fn star_expressions_or_yield(&mut self) -> PResult<Expr> {
        if self.is_kw("yield") {
            return self.yield_expr();
        }
        self.star_expressions()
    }

    fn yield_expr(&mut self) -> PResult<Expr> {
        self.advance();
        if self.eat_kw("from") {
            self.expression()?;
            return Ok(Expr::Unsupported("YieldFrom"));
        }
        if !self.at_stmt_end()
            && !self.is_op(")")
            && !self.is_op("=")
            && !self.is_op("]")
            && !self.is_op("}")
        {
            self.star_expressions()?;
        }
        Ok(Expr::Unsupported("Yield"))
    }

    /// `star_expressions`: a comma-separated list becomes a tuple.
    fn star_expressions(&mut self) -> PResult<Expr> {
        let first = self.star_expression()?;
        if !self.is_op(",") {
            return Ok(first);
        }
        let mut elts = vec![first];
        while self.eat_op(",") {
            if !self.starts_expression() {
                break;
            }
            elts.push(self.star_expression()?);
        }
        Ok(Expr::Tuple(elts))
    }

    /// Whether the next token can start an expression (used after a comma).
    fn starts_expression(&self) -> bool {
        match self.peek() {
            Tok::KwName(_) => true,
            Tok::Name(n) => {
                !is_keyword(n)
                    || matches!(
                        n.as_str(),
                        "None" | "True" | "False" | "not" | "lambda" | "await" | "yield"
                    )
            }
            Tok::Number(_) | Tok::Str(_) => true,
            Tok::Op(o) => matches!(*o, "(" | "[" | "{" | "-" | "+" | "~" | "..." | "*"),
            _ => false,
        }
    }

    fn star_expression(&mut self) -> PResult<Expr> {
        if self.eat_op("*") {
            let e = self.bitwise_or()?;
            return Ok(Expr::Starred(Box::new(e)));
        }
        self.expression()
    }

    fn star_named_expression(&mut self) -> PResult<Expr> {
        if self.is_op("*") {
            self.mark(Start::Star);
        }
        if self.eat_op("*") {
            let e = self.bitwise_or()?;
            return Ok(Expr::Starred(Box::new(e)));
        }
        self.named_expression()
    }

    /// `bitwise_or` or a starred one, for targets.
    fn bitwise_or_star(&mut self) -> PResult<Expr> {
        if self.eat_op("*") {
            let inner = self.bitwise_or()?;
            return Ok(Expr::Starred(Box::new(inner)));
        }
        self.bitwise_or()
    }

    fn named_expression(&mut self) -> PResult<Expr> {
        self.mark(Start::Named);
        if ident(self.peek()).is_some() && self.is_op_at(1, ":=") {
            self.advance();
            self.advance();
            self.expression()?;
            return Ok(Expr::Unsupported("NamedExpr"));
        }
        let e = self.expression()?;
        if self.is_op(":=") {
            return Err(format!(
                "cannot use assignment expressions with {}",
                expr_name(&e)
            ));
        }
        Ok(e)
    }

    /// Record that CPython's error rules of `kind` apply at the next token.
    fn mark(&mut self, kind: Start) {
        if let Some(starts) = &mut self.expr_starts {
            starts.push((self.pos, kind));
        }
    }

    fn expression(&mut self) -> PResult<Expr> {
        self.mark(Start::Expr);
        self.enter()?;
        let r = self.expression_inner();
        self.leave();
        r
    }

    fn expression_inner(&mut self) -> PResult<Expr> {
        if self.is_kw("lambda") {
            return self.lambdef();
        }
        let body = self.disjunction()?;
        if self.is_kw("if") {
            self.advance();
            let test = self.disjunction()?;
            if !self.eat_kw("else") {
                // `!('else'|':')` in CPython's rule.
                if self.is_op(":") {
                    return err("invalid syntax");
                }
                return err("expected 'else' after 'if' expression");
            }
            let orelse = self.expression()?;
            return Ok(Expr::IfExp(
                Box::new(test),
                Box::new(body),
                Box::new(orelse),
            ));
        }
        Ok(body)
    }

    fn lambdef(&mut self) -> PResult<Expr> {
        self.advance();
        let params = self.parameters(false, ":")?;
        self.expect_op(":")?;
        let body = self.expression()?;
        Ok(Expr::Lambda(Arc::new(FuncDef {
            name: "lambda".into(),
            params,
            body: Vec::new(),
            lambda_body: Some(body),
            has_decorators: false,
        })))
    }

    fn disjunction(&mut self) -> PResult<Expr> {
        let first = self.conjunction()?;
        if !self.is_kw("or") {
            return Ok(first);
        }
        let mut values = vec![first];
        while self.eat_kw("or") {
            values.push(self.conjunction()?);
        }
        Ok(Expr::BoolOp(BoolOp::Or, values))
    }

    fn conjunction(&mut self) -> PResult<Expr> {
        let first = self.inversion()?;
        if !self.is_kw("and") {
            return Ok(first);
        }
        let mut values = vec![first];
        while self.eat_kw("and") {
            values.push(self.inversion()?);
        }
        Ok(Expr::BoolOp(BoolOp::And, values))
    }

    fn inversion(&mut self) -> PResult<Expr> {
        if self.is_kw("not") {
            self.enter()?;
            self.advance();
            let e = self.inversion();
            self.leave();
            return Ok(Expr::UnaryOp(UnaryOp::Not, Box::new(e?)));
        }
        self.comparison()
    }

    fn cmp_op(&mut self) -> Option<CmpOp> {
        let op = match self.peek() {
            Tok::Op("==") => CmpOp::Eq,
            Tok::Op("!=") => CmpOp::NotEq,
            Tok::Op("<") => CmpOp::Lt,
            Tok::Op("<=") => CmpOp::LtE,
            Tok::Op(">") => CmpOp::Gt,
            Tok::Op(">=") => CmpOp::GtE,
            Tok::Name(n) if n == "in" => CmpOp::In,
            Tok::Name(n) if n == "is" => {
                if self.is_kw_at(1, "not") {
                    self.advance();
                    CmpOp::IsNot
                } else {
                    CmpOp::Is
                }
            }
            Tok::Name(n) if n == "not" && self.is_kw_at(1, "in") => {
                self.advance();
                CmpOp::NotIn
            }
            _ => return None,
        };
        self.advance();
        Some(op)
    }

    fn comparison(&mut self) -> PResult<Expr> {
        let left = self.bitwise_or()?;
        let mut rest = Vec::new();
        while let Some(op) = self.cmp_op() {
            rest.push((op, self.bitwise_or()?));
        }
        if rest.is_empty() {
            Ok(left)
        } else {
            Ok(Expr::Compare(Box::new(left), rest))
        }
    }

    fn bitwise_or(&mut self) -> PResult<Expr> {
        let mut left = self.bitwise_xor()?;
        while self.is_op("|") {
            self.advance();
            let r = self.bitwise_xor()?;
            left = Expr::BinOp(Box::new(left), BinOp::BitOr, Box::new(r));
        }
        Ok(left)
    }

    fn bitwise_xor(&mut self) -> PResult<Expr> {
        let mut left = self.bitwise_and()?;
        while self.is_op("^") {
            self.advance();
            let r = self.bitwise_and()?;
            left = Expr::BinOp(Box::new(left), BinOp::BitXor, Box::new(r));
        }
        Ok(left)
    }

    fn bitwise_and(&mut self) -> PResult<Expr> {
        let mut left = self.shift_expr()?;
        while self.is_op("&") {
            self.advance();
            let r = self.shift_expr()?;
            left = Expr::BinOp(Box::new(left), BinOp::BitAnd, Box::new(r));
        }
        Ok(left)
    }

    fn shift_expr(&mut self) -> PResult<Expr> {
        let mut left = self.sum()?;
        loop {
            let op = if self.is_op("<<") {
                BinOp::LShift
            } else if self.is_op(">>") {
                BinOp::RShift
            } else {
                break;
            };
            self.advance();
            let r = self.sum()?;
            left = Expr::BinOp(Box::new(left), op, Box::new(r));
        }
        Ok(left)
    }

    fn sum(&mut self) -> PResult<Expr> {
        let mut left = self.term()?;
        loop {
            let op = if self.is_op("+") {
                BinOp::Add
            } else if self.is_op("-") {
                BinOp::Sub
            } else {
                break;
            };
            self.advance();
            let r = self.term()?;
            left = Expr::BinOp(Box::new(left), op, Box::new(r));
        }
        Ok(left)
    }

    fn term(&mut self) -> PResult<Expr> {
        let mut left = self.factor()?;
        loop {
            let op = match self.peek() {
                Tok::Op("*") => BinOp::Mult,
                Tok::Op("/") => BinOp::Div,
                Tok::Op("//") => BinOp::FloorDiv,
                Tok::Op("%") => BinOp::Mod,
                Tok::Op("@") => BinOp::MatMult,
                _ => break,
            };
            self.advance();
            let r = self.factor()?;
            left = Expr::BinOp(Box::new(left), op, Box::new(r));
        }
        Ok(left)
    }

    fn factor(&mut self) -> PResult<Expr> {
        let op = match self.peek() {
            Tok::Op("+") => Some(UnaryOp::UAdd),
            Tok::Op("-") => Some(UnaryOp::USub),
            Tok::Op("~") => Some(UnaryOp::Invert),
            _ => None,
        };
        if let Some(op) = op {
            self.enter()?;
            self.advance();
            let e = self.factor();
            self.leave();
            return Ok(Expr::UnaryOp(op, Box::new(e?)));
        }
        self.power()
    }

    fn power(&mut self) -> PResult<Expr> {
        let base = self.await_primary()?;
        if self.is_op("**") {
            self.enter()?;
            self.advance();
            let exp = self.factor();
            self.leave();
            return Ok(Expr::BinOp(Box::new(base), BinOp::Pow, Box::new(exp?)));
        }
        Ok(base)
    }

    fn await_primary(&mut self) -> PResult<Expr> {
        if self.is_kw("await") {
            self.advance();
            self.primary()?;
            return Ok(Expr::Unsupported("Await"));
        }
        self.primary()
    }

    fn primary(&mut self) -> PResult<Expr> {
        let mut e = self.atom()?;
        loop {
            if self.is_op(".") {
                self.advance();
                let attr = self.name()?;
                e = Expr::Attribute(Box::new(e), attr);
            } else if self.is_op("(") {
                self.advance();
                let (args, kws) = self.call_arguments()?;
                self.expect_op(")")?;
                e = Expr::Call(Box::new(e), args, kws);
            } else if self.is_op("[") {
                self.advance();
                let s = self.slices()?;
                self.expect_op("]")?;
                e = Expr::Subscript(Box::new(e), Box::new(s));
            } else {
                break;
            }
        }
        Ok(e)
    }

    fn slices(&mut self) -> PResult<Expr> {
        let first = self.slice_or_star()?;
        if !self.is_op(",") {
            return Ok(first);
        }
        let mut elts = vec![first];
        while self.eat_op(",") {
            if self.is_op("]") {
                break;
            }
            elts.push(self.slice_or_star()?);
        }
        Ok(Expr::Tuple(elts))
    }

    fn slice_or_star(&mut self) -> PResult<Expr> {
        if self.eat_op("*") {
            let e = self.bitwise_or()?;
            return Ok(Expr::Starred(Box::new(e)));
        }
        let lower = if self.is_op(":") {
            None
        } else {
            let e = self.named_expression()?;
            if !self.is_op(":") {
                return Ok(e);
            }
            Some(Box::new(e))
        };
        self.expect_op(":")?;
        let upper = if self.is_op(":") || self.is_op(",") || self.is_op("]") {
            None
        } else {
            Some(Box::new(self.expression()?))
        };
        let step = if self.eat_op(":") {
            if self.is_op(",") || self.is_op("]") {
                None
            } else {
                Some(Box::new(self.expression()?))
            }
        } else {
            None
        };
        Ok(Expr::Slice(lower, upper, step))
    }

    /// Call arguments up to the `)`.
    fn call_arguments(&mut self) -> PResult<(Vec<Expr>, Vec<Keyword>)> {
        let mut args = Vec::new();
        let mut kws: Vec<Keyword> = Vec::new();
        let mut seen_kw = false;
        let mut seen_dstar = false;
        loop {
            if self.is_op(")") {
                break;
            }
            self.mark(Start::Arg);
            if self.eat_op("**") {
                let v = self.expression()?;
                kws.push(Keyword {
                    arg: None,
                    value: v,
                });
                seen_kw = true;
                seen_dstar = true;
            } else if self.eat_op("*") {
                if seen_dstar {
                    return err("iterable argument unpacking follows keyword argument unpacking");
                }
                self.expression()?;
                args.push(Expr::Starred(Box::new(Expr::Constant(Const::None))));
            } else if ident(self.peek()).is_some() && self.is_op_at(1, "=") {
                let Some(n) = ident(self.peek()).map(str::to_owned) else {
                    unreachable!()
                };
                self.advance();
                self.advance();
                let v = self.expression()?;
                kws.push(Keyword {
                    arg: Some(n),
                    value: v,
                });
                seen_kw = true;
            } else {
                let e = self.named_expression()?;
                if self.is_op("=") {
                    return err("expression cannot contain assignment, perhaps you meant \"==\"?");
                }
                // A bare generator expression argument.
                if self.is_kw("for") || (self.is_kw("async") && self.is_kw_at(1, "for")) {
                    let _ = self.comp_clauses()?;
                    if !self.is_op(")") || !args.is_empty() || seen_kw {
                        return err("Generator expression must be parenthesized");
                    }
                    args.push(Expr::Unsupported("GeneratorExp"));
                } else {
                    if seen_kw {
                        return err(if seen_dstar {
                            "positional argument follows keyword argument unpacking"
                        } else {
                            "positional argument follows keyword argument"
                        });
                    }
                    args.push(e);
                }
            }
            if !self.eat_op(",") {
                break;
            }
        }
        Ok((args, kws))
    }

    fn comp_clauses(&mut self) -> PResult<Vec<Comprehension>> {
        let mut gens = Vec::new();
        loop {
            let is_async = self.is_kw("async") && self.is_kw_at(1, "for");
            if is_async {
                self.advance();
            }
            if !self.is_kw("for") {
                break;
            }
            self.advance();
            // `invalid_for_target: 'for' star_expressions`.
            self.mark(Start::Expr);
            let target = self.star_targets()?;
            self.expect_kw("in")?;
            // `iter` is a disjunction (no ternary, no lambda, no walrus).
            let iter = self.disjunction()?;
            let mut ifs = Vec::new();
            while self.is_kw("if") {
                self.advance();
                ifs.push(self.disjunction_or_named()?);
            }
            gens.push(Comprehension { target, iter, ifs });
        }
        if gens.is_empty() {
            return err("invalid syntax");
        }
        Ok(gens)
    }

    fn disjunction_or_named(&mut self) -> PResult<Expr> {
        if ident(self.peek()).is_some() && self.is_op_at(1, ":=") {
            self.advance();
            self.advance();
            self.disjunction()?;
            return Ok(Expr::Unsupported("NamedExpr"));
        }
        self.disjunction()
    }

    fn atom(&mut self) -> PResult<Expr> {
        self.enter()?;
        let r = self.atom_inner();
        self.leave();
        r
    }

    fn atom_inner(&mut self) -> PResult<Expr> {
        let tok = self.toks[self.pos].clone();
        match &tok.tok {
            Tok::Name(n) => match n.as_str() {
                "None" => {
                    self.advance();
                    Ok(Expr::Constant(Const::None))
                }
                "True" => {
                    self.advance();
                    Ok(Expr::Constant(Const::Bool(true)))
                }
                "False" => {
                    self.advance();
                    Ok(Expr::Constant(Const::Bool(false)))
                }
                n if is_keyword(n) => err("invalid syntax"),
                n => {
                    self.advance();
                    Ok(Expr::Name(
                        n.to_string(),
                        Pos {
                            line: tok.line,
                            end_line: tok.end_line,
                            col: tok.col,
                        },
                    ))
                }
            },
            Tok::KwName(n) => {
                self.advance();
                Ok(Expr::Name(
                    n.clone(),
                    Pos {
                        line: tok.line,
                        end_line: tok.end_line,
                        col: tok.col,
                    },
                ))
            }
            Tok::Number(num) => {
                self.advance();
                Ok(Expr::Constant(match num {
                    Num::Int(i) => Const::Int(*i),
                    Num::Big(n) => Const::BigInt(n.clone()),
                    Num::Float(f) => Const::Float(*f),
                    Num::Imag(f) => Const::Complex(*f),
                }))
            }
            Tok::Str(_) => self.strings(),
            Tok::Op("...") => {
                self.advance();
                Ok(Expr::Constant(Const::Ellipsis))
            }
            Tok::Op("(") => self.paren_atom(),
            Tok::Op("[") => self.list_atom(),
            Tok::Op("{") => self.brace_atom(),
            _ => err("invalid syntax"),
        }
    }

    fn paren_atom(&mut self) -> PResult<Expr> {
        self.advance();
        if self.eat_op(")") {
            return Ok(Expr::Tuple(Vec::new()));
        }
        if self.is_kw("yield") {
            let y = self.yield_expr()?;
            self.expect_op(")")?;
            return Ok(y);
        }
        let first = self.star_named_expression()?;
        if self.is_kw("for") || (self.is_kw("async") && self.is_kw_at(1, "for")) {
            if matches!(first, Expr::Starred(_)) {
                return err("iterable unpacking cannot be used in comprehension");
            }
            self.comp_clauses()?;
            self.expect_op(")")?;
            return Ok(Expr::Unsupported("GeneratorExp"));
        }
        if self.is_op(",") {
            let mut elts = vec![first];
            while self.eat_op(",") {
                if self.is_op(")") {
                    break;
                }
                elts.push(self.star_named_expression()?);
            }
            self.expect_op(")")?;
            return Ok(Expr::Tuple(elts));
        }
        self.expect_op(")")?;
        if matches!(first, Expr::Starred(_)) {
            return err("cannot use starred expression here");
        }
        Ok(first)
    }

    fn list_atom(&mut self) -> PResult<Expr> {
        self.advance();
        if self.eat_op("]") {
            return Ok(Expr::List(Vec::new()));
        }
        let first = self.star_named_expression()?;
        if self.is_kw("for") || (self.is_kw("async") && self.is_kw_at(1, "for")) {
            if matches!(first, Expr::Starred(_)) {
                return err("iterable unpacking cannot be used in comprehension");
            }
            let gens = self.comp_clauses()?;
            self.expect_op("]")?;
            return Ok(Expr::ListComp(Box::new(first), gens));
        }
        let mut elts = vec![first];
        while self.eat_op(",") {
            if self.is_op("]") {
                break;
            }
            elts.push(self.star_named_expression()?);
        }
        self.expect_op("]")?;
        Ok(Expr::List(elts))
    }

    fn brace_atom(&mut self) -> PResult<Expr> {
        self.advance();
        if self.eat_op("}") {
            return Ok(Expr::Dict(Vec::new()));
        }
        // `**mapping` first: a dict.
        if self.is_op("**") {
            return self.dict_rest(None);
        }
        self.mark(Start::DictKey(false));
        let first = self.star_named_expression()?;
        if self.is_op(":") && !matches!(first, Expr::Starred(_)) {
            self.advance();
            let value = self.expression()?;
            if self.is_kw("for") || (self.is_kw("async") && self.is_kw_at(1, "for")) {
                let gens = self.comp_clauses()?;
                self.expect_op("}")?;
                return Ok(Expr::DictComp(Box::new(first), Box::new(value), gens));
            }
            return self.dict_rest(Some((first, value)));
        }
        // A set.
        if self.is_kw("for") || (self.is_kw("async") && self.is_kw_at(1, "for")) {
            if matches!(first, Expr::Starred(_)) {
                return err("iterable unpacking cannot be used in comprehension");
            }
            let gens = self.comp_clauses()?;
            self.expect_op("}")?;
            return Ok(Expr::SetComp(Box::new(first), gens));
        }
        let mut elts = vec![first];
        while self.eat_op(",") {
            if self.is_op("}") {
                break;
            }
            elts.push(self.star_named_expression()?);
        }
        self.expect_op("}")?;
        Ok(Expr::Set(elts))
    }

    fn dict_rest(&mut self, first: Option<(Expr, Expr)>) -> PResult<Expr> {
        let mut items: Vec<(Option<Expr>, Expr)> = Vec::new();
        let had_first = first.is_some();
        if let Some((k, v)) = first {
            items.push((Some(k), v));
        }
        let mut need_comma = had_first;
        loop {
            if need_comma {
                if !self.eat_op(",") {
                    break;
                }
                if self.is_op("}") {
                    break;
                }
            }
            need_comma = true;
            if self.eat_op("**") {
                let v = self.bitwise_or()?;
                items.push((None, v));
            } else {
                self.mark(Start::DictKey(had_first || !items.is_empty()));
                let k = self.expression()?;
                self.expect_op(":")?;
                let v = self.expression()?;
                items.push((Some(k), v));
            }
        }
        self.expect_op("}")?;
        Ok(Expr::Dict(items))
    }

    // --- strings ----------------------------------------------------------

    fn strings(&mut self) -> PResult<Expr> {
        let mut toks: Vec<StrTok> = Vec::new();
        while let Tok::Str(s) = self.peek() {
            toks.push(s.clone());
            self.advance();
        }
        let any_bytes = toks.iter().any(|t| t.bytes);
        if any_bytes {
            if !toks.iter().all(|t| t.bytes) {
                return err("cannot mix bytes and nonbytes literals");
            }
            let mut out = Vec::new();
            for t in &toks {
                out.extend(decode_bytes(&t.body, t.raw)?);
            }
            return Ok(Expr::Constant(Const::Bytes(out.into())));
        }
        if toks.iter().any(|t| t.fstring) {
            let mut parts: Vec<FPart> = Vec::new();
            for t in &toks {
                let these = if t.fstring {
                    parse_fstring(&t.body, t.raw)?
                } else {
                    vec![FPart::Lit(decode_str(&t.body, t.raw)?)]
                };
                for p in these {
                    match (parts.last_mut(), p) {
                        (Some(FPart::Lit(a)), FPart::Lit(b)) => a.push_str(&b),
                        (_, p) => parts.push(p),
                    }
                }
            }
            return Ok(Expr::JoinedStr(parts));
        }
        let mut out = String::new();
        for t in &toks {
            out.push_str(&decode_str(&t.body, t.raw)?);
        }
        Ok(Expr::Constant(Const::Str(out.into())))
    }
}

// --- target validation ----------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ctx {
    Store,
    Del,
}

/// The validity rules of `star_targets` / `del_targets`, with CPython's
/// `RAISE_SYNTAX_ERROR_INVALID_TARGET` message for the first invalid one.
fn check_target(e: &Expr, ctx: Ctx) -> PResult<()> {
    match invalid_target(e, ctx) {
        None => Ok(()),
        Some(bad) => Err(match ctx {
            Ctx::Store => format!("cannot assign to {}", expr_name(bad)),
            Ctx::Del => format!("cannot delete {}", expr_name(bad)),
        }),
    }
}

/// CPython's `_PyPegen_get_invalid_target`: the first node of a target that
/// cannot be assigned to (deleted).
fn invalid_target(e: &Expr, ctx: Ctx) -> Option<&Expr> {
    match e {
        Expr::Name(..) | Expr::Attribute(..) | Expr::Subscript(..) => None,
        Expr::Tuple(elts) | Expr::List(elts) => elts.iter().find_map(|el| invalid_target(el, ctx)),
        Expr::Starred(inner) if ctx == Ctx::Store => invalid_target(inner, ctx),
        _ => Some(e),
    }
}

/// CPython's `_PyPegen_get_expr_name`: how error messages name a node.
fn expr_name(e: &Expr) -> &'static str {
    match e {
        Expr::Attribute(..) => "attribute",
        Expr::Subscript(..) => "subscript",
        Expr::Starred(_) => "starred",
        Expr::Name(..) => "name",
        Expr::List(_) => "list",
        Expr::Tuple(_) => "tuple",
        Expr::Lambda(_) => "lambda",
        Expr::Call(..) => "function call",
        Expr::BoolOp(..) | Expr::BinOp(..) | Expr::UnaryOp(..) => "expression",
        Expr::ListComp(..) => "list comprehension",
        Expr::SetComp(..) => "set comprehension",
        Expr::DictComp(..) => "dict comprehension",
        Expr::Dict(_) => "dict literal",
        Expr::Set(_) => "set display",
        Expr::JoinedStr(_) => "f-string expression",
        Expr::Constant(Const::None) => "None",
        Expr::Constant(Const::Bool(true)) => "True",
        Expr::Constant(Const::Bool(false)) => "False",
        Expr::Constant(Const::Ellipsis) => "ellipsis",
        Expr::Constant(_) => "literal",
        Expr::Compare(..) => "comparison",
        Expr::IfExp(..) => "conditional expression",
        Expr::Slice(..) => "slice",
        Expr::Unsupported("GeneratorExp") => "generator expression",
        Expr::Unsupported("Yield" | "YieldFrom") => "yield expression",
        Expr::Unsupported("Await") => "await expression",
        Expr::Unsupported("NamedExpr") => "named expression",
        Expr::Unsupported(_) => "expression",
    }
}

// --- string literals --------------------------------------------------------

fn hex_val(chars: &[char], i: usize, n: usize) -> PResult<u32> {
    if i + n > chars.len() {
        return err("truncated escape");
    }
    let s: String = chars[i..i + n].iter().collect();
    u32::from_str_radix(&s, 16).map_err(|_| "invalid escape".to_string())
}

/// Decode a (non-bytes) string literal body.
pub(super) fn decode_str(body: &str, raw: bool) -> PResult<String> {
    if raw || !body.contains('\\') {
        return Ok(body.to_string());
    }
    let chars: Vec<char> = body.chars().collect();
    let mut out = String::with_capacity(body.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c != '\\' {
            out.push(c);
            i += 1;
            continue;
        }
        i += 1;
        let Some(&e) = chars.get(i) else {
            return err("trailing backslash");
        };
        i += 1;
        match e {
            '\n' => {}
            '\\' => out.push('\\'),
            '\'' => out.push('\''),
            '"' => out.push('"'),
            'a' => out.push('\x07'),
            'b' => out.push('\x08'),
            'f' => out.push('\x0c'),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            'v' => out.push('\x0b'),
            '0'..='7' => {
                let mut v = e.to_digit(8).expect("octal");
                let mut n = 1;
                while n < 3 && chars.get(i).is_some_and(|d| d.is_digit(8)) {
                    v = v * 8 + chars[i].to_digit(8).expect("octal");
                    i += 1;
                    n += 1;
                }
                out.push(char::from_u32(v).ok_or("bad octal escape")?);
            }
            'x' => {
                let v = hex_val(&chars, i, 2)?;
                i += 2;
                out.push(char::from_u32(v).ok_or("bad escape")?);
            }
            'u' => {
                let v = hex_val(&chars, i, 4)?;
                i += 4;
                out.push(char::from_u32(v).ok_or("illegal Unicode character")?);
            }
            'U' => {
                let v = hex_val(&chars, i, 8)?;
                i += 8;
                out.push(char::from_u32(v).ok_or("illegal Unicode character")?);
            }
            'N' => {
                if chars.get(i) != Some(&'{') {
                    return err("malformed \\N character escape");
                }
                let Some(end) = chars[i..].iter().position(|&c| c == '}') else {
                    return err("malformed \\N character escape");
                };
                let name: String = chars[i + 1..i + end].iter().collect();
                let Some(c) = unicode_names2::character(&name) else {
                    return err("unknown Unicode character name");
                };
                out.push(c);
                i += end + 1;
            }
            other => {
                out.push('\\');
                out.push(other);
            }
        }
    }
    Ok(out)
}

fn decode_bytes(body: &str, raw: bool) -> PResult<Vec<u8>> {
    if let Some(c) = body.chars().find(|c| !c.is_ascii()) {
        let _ = c;
        return err("bytes can only contain ASCII literal characters");
    }
    if raw || !body.contains('\\') {
        return Ok(body.as_bytes().to_vec());
    }
    let chars: Vec<char> = body.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c != '\\' {
            out.push(c as u8);
            i += 1;
            continue;
        }
        i += 1;
        let Some(&e) = chars.get(i) else {
            return err("trailing backslash");
        };
        i += 1;
        match e {
            '\n' => {}
            '\\' => out.push(b'\\'),
            '\'' => out.push(b'\''),
            '"' => out.push(b'"'),
            'a' => out.push(7),
            'b' => out.push(8),
            'f' => out.push(12),
            'n' => out.push(b'\n'),
            'r' => out.push(b'\r'),
            't' => out.push(b'\t'),
            'v' => out.push(11),
            '0'..='7' => {
                let mut v = e.to_digit(8).expect("octal");
                let mut n = 1;
                while n < 3 && chars.get(i).is_some_and(|d| d.is_digit(8)) {
                    v = v * 8 + chars[i].to_digit(8).expect("octal");
                    i += 1;
                    n += 1;
                }
                out.push((v & 0xff) as u8);
            }
            'x' => {
                let v = hex_val(&chars, i, 2)?;
                i += 2;
                out.push(v as u8);
            }
            other => {
                out.push(b'\\');
                out.push(other as u8);
            }
        }
    }
    Ok(out)
}

// --- f-strings --------------------------------------------------------------

/// Split an f-string body into literal and replacement-field parts.
pub(super) fn parse_fstring(body: &str, raw: bool) -> PResult<Vec<FPart>> {
    let chars: Vec<char> = body.chars().collect();
    let (parts, end) = parse_fstring_chars(&chars, 0, raw, false)?;
    debug_assert_eq!(end, chars.len());
    Ok(parts)
}

/// Parse literal text and fields from `i`; stops at the end, or at a `}` when
/// `in_spec` (a nested format spec). Returns the parts and the stop index.
fn parse_fstring_chars(
    chars: &[char],
    mut i: usize,
    raw: bool,
    in_spec: bool,
) -> PResult<(Vec<FPart>, usize)> {
    let n = chars.len();
    let mut parts: Vec<FPart> = Vec::new();
    let mut lit = String::new();
    let flush = |lit: &mut String, parts: &mut Vec<FPart>| -> PResult<()> {
        if !lit.is_empty() {
            let text = std::mem::take(lit);
            let decoded = decode_str(&text, raw)?;
            match parts.last_mut() {
                Some(FPart::Lit(a)) => a.push_str(&decoded),
                _ => parts.push(FPart::Lit(decoded)),
            }
        }
        Ok(())
    };
    while i < n {
        let c = chars[i];
        match c {
            '{' => {
                if !in_spec && chars.get(i + 1) == Some(&'{') {
                    lit.push('{');
                    i += 2;
                    continue;
                }
                flush(&mut lit, &mut parts)?;
                let (field, next) = parse_field(chars, i + 1, raw)?;
                parts.extend(field);
                i = next;
            }
            '}' => {
                if in_spec {
                    break;
                }
                if chars.get(i + 1) == Some(&'}') {
                    lit.push('}');
                    i += 2;
                    continue;
                }
                return err("f-string: single '}' is not allowed");
            }
            '\\' if !raw => {
                // Keep the escape for decode_str, but a `\N{...}` consumes its braces.
                lit.push('\\');
                if let Some(&nx) = chars.get(i + 1) {
                    lit.push(nx);
                    i += 2;
                    if nx == 'N' && chars.get(i) == Some(&'{') {
                        // `\N{NAME}`: the braces belong to the escape.
                        while i < n && chars[i] != '}' {
                            lit.push(chars[i]);
                            i += 1;
                        }
                        if i < n {
                            lit.push('}');
                            i += 1;
                        }
                    }
                } else {
                    i += 1;
                }
            }
            _ => {
                lit.push(c);
                i += 1;
            }
        }
    }
    flush(&mut lit, &mut parts)?;
    Ok((parts, i))
}

/// Parse one replacement field starting after its `{`; returns the parts it
/// contributes (one `Field`, preceded by the debug text for `{x=}`) and the
/// index after the closing `}`.
fn parse_field(chars: &[char], start: usize, raw: bool) -> PResult<(Vec<FPart>, usize)> {
    let n = chars.len();
    let mut i = start;
    let mut stack: Vec<char> = Vec::new();
    // Find the end of the expression part.
    while i < n {
        let c = chars[i];
        match c {
            '\'' | '"' => {
                let ntriple = chars.get(i + 1) == Some(&c) && chars.get(i + 2) == Some(&c);
                let mut j = i;
                let mut pfx = String::new();
                while j > start && chars[j - 1].is_ascii_alphabetic() && pfx.len() < 2 {
                    j -= 1;
                    pfx.push(chars[j]);
                }
                let pl = pfx.to_ascii_lowercase();
                let s = i + if ntriple { 3 } else { 1 };
                let e = scan_string_end(chars, s, c, ntriple, pl.contains('f'), pl.contains('r'))?;
                i = e + if ntriple { 3 } else { 1 };
            }
            '(' | '[' | '{' => {
                stack.push(c);
                i += 1;
            }
            ')' | ']' => {
                stack.pop();
                i += 1;
            }
            '}' => {
                if stack.is_empty() {
                    break;
                }
                stack.pop();
                i += 1;
            }
            '#' => {
                while i < n && chars[i] != '\n' {
                    i += 1;
                }
            }
            '!' if stack.is_empty() && chars.get(i + 1) != Some(&'=') => break,
            ':' if stack.is_empty() => break,
            '=' if stack.is_empty() => {
                let prev = if i > start { chars[i - 1] } else { ' ' };
                let next = chars.get(i + 1).copied().unwrap_or(' ');
                if next == '=' {
                    i += 2;
                } else if matches!(prev, '=' | '!' | '<' | '>') {
                    i += 1;
                } else {
                    break;
                }
            }
            _ => i += 1,
        }
    }
    if i >= n {
        return err("f-string: expecting '}'");
    }
    let expr_text: String = chars[start..i].iter().collect();
    if expr_text.trim().is_empty() {
        return err("f-string: valid expression required before '}'");
    }
    let value = parse_field_expr(&expr_text)?;
    let mut out = Vec::new();
    let mut debug = false;
    if chars[i] == '=' {
        debug = true;
        i += 1;
        let ws_start = i;
        while i < n && chars[i].is_whitespace() {
            i += 1;
        }
        let ws: String = chars[ws_start..i].iter().collect();
        out.push(FPart::Lit(format!("{expr_text}={ws}")));
    }
    let mut conversion = None;
    if i < n && chars[i] == '!' {
        i += 1;
        let c = chars.get(i).copied().ok_or("f-string: expecting '}'")?;
        if !matches!(c, 's' | 'r' | 'a') {
            return err("f-string: invalid conversion character");
        }
        conversion = Some(c);
        i += 1;
    }
    let mut spec = None;
    if i < n && chars[i] == ':' {
        let (sp, next) = parse_fstring_chars(chars, i + 1, raw, true)?;
        spec = Some(sp);
        i = next;
    }
    if i >= n || chars[i] != '}' {
        return err("f-string: expecting '}'");
    }
    i += 1;
    if debug && conversion.is_none() && spec.is_none() {
        conversion = Some('r');
    }
    out.push(FPart::Field {
        value: Box::new(value),
        conversion,
        spec,
    });
    Ok((out, i))
}

fn scan_string_end(
    chars: &[char],
    mut i: usize,
    q: char,
    triple: bool,
    fstring: bool,
    raw: bool,
) -> PResult<usize> {
    let n = chars.len();
    while i < n {
        let c = chars[i];
        if c == '\\' {
            i += 2;
            continue;
        }
        if c == q {
            if !triple || (chars.get(i + 1) == Some(&q) && chars.get(i + 2) == Some(&q)) {
                return Ok(i);
            }
            i += 1;
            continue;
        }
        if fstring && c == '{' {
            if chars.get(i + 1) == Some(&'{') {
                i += 2;
                continue;
            }
            // Skip a nested replacement field.
            let (_, next) = parse_field(chars, i + 1, raw)?;
            i = next;
            continue;
        }
        i += 1;
    }
    err("unterminated string literal")
}

#[allow(dead_code)]
fn _unused(_: &str) {}
