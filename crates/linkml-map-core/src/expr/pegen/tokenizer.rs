//! A port of CPython 3.12's tokenizer (`Parser/tokenizer.c`) for a string
//! source (`_PyTokenizer_FromUTF8`), including PEP 701's f-string modes.
//!
//! Pointers into the C buffer are byte indices into [`TokState::s`], the
//! newline-translated source followed by a NUL byte; `EOF` is `-1`. Type
//! comments, interactive input, async hacks and the extra tokens of the
//! `tokenize` module are not needed by `ast.parse(text)` and are left out.

use super::parser::{
    ASYNC, AWAIT, DEDENT, ENDMARKER, ERRORTOKEN, FSTRING_END, FSTRING_MIDDLE, FSTRING_START,
    INDENT, NAME, NEWLINE, NUMBER, STRING,
};
use super::runtime::{ErrKind, PyErr};
use std::rc::Rc;

pub(crate) const EOF: i32 = -1;

/// `errcode.h`.
pub(crate) const E_OK: i32 = 10;
pub(crate) const E_EOF: i32 = 11;
pub(crate) const E_DONE: i32 = 16;
pub(crate) const E_ERROR: i32 = 17;
pub(crate) const E_TABSPACE: i32 = 18;
pub(crate) const E_TOODEEP: i32 = 20;
pub(crate) const E_DEDENT: i32 = 21;
pub(crate) const E_EOFS: i32 = 23;
pub(crate) const E_EOLS: i32 = 24;
pub(crate) const E_LINECONT: i32 = 25;

const MAXINDENT: usize = 100;
const MAXLEVEL: usize = 200;
const MAXFSTRINGLEVEL: usize = 150;
const MAX_EXPR_NESTING: i32 = 3;
const TABSIZE: i32 = 8;
const ALTTABSIZE: i32 = 1;

fn is_potential_identifier_start(c: i32) -> bool {
    (b'a' as i32..=b'z' as i32).contains(&c)
        || (b'A' as i32..=b'Z' as i32).contains(&c)
        || c == b'_' as i32
        || c >= 128
}

fn is_potential_identifier_char(c: i32) -> bool {
    is_potential_identifier_start(c) || (b'0' as i32..=b'9' as i32).contains(&c)
}

fn isdigit(c: i32) -> bool {
    (b'0' as i32..=b'9' as i32).contains(&c)
}

fn isxdigit(c: i32) -> bool {
    isdigit(c)
        || (b'a' as i32..=b'f' as i32).contains(&c)
        || (b'A' as i32..=b'F' as i32).contains(&c)
}

fn tolower(c: u8) -> u8 {
    c.to_ascii_lowercase()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ModeKind {
    Regular,
    Fstring,
}

/// `tokenizer_mode`.
#[derive(Clone, Debug)]
struct Mode {
    kind: ModeKind,
    curly_bracket_depth: i32,
    curly_bracket_expr_start_depth: i32,
    f_string_quote: u8,
    f_string_quote_size: i32,
    f_string_raw: bool,
    f_string_start: usize,
    f_string_multi_line_start: usize,
    f_string_line_start: i32,
    /// `last_expr_buffer != NULL`.
    has_expr_buffer: bool,
    /// Where `last_expr_buffer` starts in the source (just after the `{`).
    expr_start: usize,
    last_expr_end: i64,
    f_string_debug: bool,
}

impl Mode {
    fn regular() -> Mode {
        Mode {
            kind: ModeKind::Regular,
            curly_bracket_depth: 0,
            curly_bracket_expr_start_depth: -1,
            f_string_quote: 0,
            f_string_quote_size: 0,
            f_string_raw: false,
            f_string_start: 0,
            f_string_multi_line_start: 0,
            f_string_line_start: 0,
            has_expr_buffer: false,
            expr_start: 0,
            last_expr_end: -1,
            f_string_debug: false,
        }
    }
}

/// `struct token`.
#[derive(Clone, Debug, Default)]
pub(crate) struct RawToken {
    pub level: i32,
    pub lineno: i32,
    pub col_offset: i32,
    pub end_lineno: i32,
    pub end_col_offset: i32,
    pub start: Option<usize>,
    pub end: Option<usize>,
    /// The text of an f-string debug expression (`{x=}`) on the token that
    /// ends it (`!`, `:` or `}`).
    pub metadata: Option<Rc<str>>,
}

/// `struct tok_state`.
pub(crate) struct TokState {
    /// The translated source and a terminating NUL.
    pub s: Vec<u8>,
    buf: usize,
    cur: usize,
    inp: usize,
    start: Option<usize>,
    pub done: i32,
    indent: usize,
    indstack: [i32; MAXINDENT],
    altindstack: [i32; MAXINDENT],
    atbol: bool,
    pendin: i32,
    pub lineno: i32,
    first_lineno: i32,
    starting_col_offset: i32,
    col_offset: i32,
    pub level: usize,
    pub parenstack: [u8; MAXLEVEL],
    pub parenlinenostack: [i32; MAXLEVEL],
    parencolstack: [i32; MAXLEVEL],
    cont_line: bool,
    line_start: usize,
    multi_line_start: usize,
    tok_mode_stack: Vec<Mode>,
    pub tok_mode_stack_index: usize,
    /// The exception a tokenizer error raised (`PyErr_Occurred()`), which
    /// the parser takes over.
    pub err: Option<PyErr>,
    /// The `SyntaxWarning`s issued so far, in order: `(lineno, message)`
    /// (`PyErr_WarnExplicitObject(PyExc_SyntaxWarning, msg, filename,
    /// lineno, NULL, NULL)`, by the tokenizer and the string parser).
    pub warnings: Vec<(i32, String)>,
}

/// `translate_newlines(s, exec_input, 0)`: `\r\n` and `\r` become `\n`,
/// and exec input gets a final newline.
fn translate_newlines(s: &str, exec_input: bool) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len() + 2);
    let mut skip_next_lf = false;
    let mut c = 0u8;
    let mut i = 0;
    while i < b.len() {
        c = b[i];
        if skip_next_lf {
            skip_next_lf = false;
            if c == b'\n' {
                i += 1;
                if i >= b.len() {
                    // `c = *++s; if (!c) break;`: the NUL is the last char.
                    c = 0;
                    break;
                }
                c = b[i];
            }
        }
        if c == b'\r' {
            skip_next_lf = true;
            c = b'\n';
        }
        out.push(c);
        i += 1;
    }
    if exec_input && c != b'\n' && c != 0 {
        out.push(b'\n');
    }
    out.push(0);
    out
}

impl TokState {
    /// Issue a `SyntaxWarning` (`tok->report_warnings` is always set for
    /// `ast.parse`).
    pub(crate) fn warn(&mut self, lineno: i32, msg: String) {
        self.warnings.push((lineno, msg));
    }

    /// `_PyTokenizer_FromUTF8(str, exec_input, 0)`.
    pub(crate) fn from_utf8(text: &str, exec_input: bool) -> TokState {
        TokState {
            s: translate_newlines(text, exec_input),
            buf: 0,
            cur: 0,
            inp: 0,
            start: None,
            done: E_OK,
            indent: 0,
            indstack: [0; MAXINDENT],
            altindstack: [0; MAXINDENT],
            atbol: true,
            pendin: 0,
            lineno: 0,
            first_lineno: 0,
            starting_col_offset: -1,
            col_offset: -1,
            level: 0,
            parenstack: [0; MAXLEVEL],
            parenlinenostack: [0; MAXLEVEL],
            parencolstack: [0; MAXLEVEL],
            cont_line: false,
            line_start: 0,
            multi_line_start: 0,
            tok_mode_stack: vec![Mode::regular()],
            tok_mode_stack_index: 0,
            err: None,
            warnings: Vec::new(),
        }
    }

    fn at(&self, i: usize) -> u8 {
        self.s.get(i).copied().unwrap_or(0)
    }

    /// `strchr(from, c)` within the NUL-terminated buffer.
    fn strchr(&self, from: usize, c: u8) -> Option<usize> {
        let mut i = from;
        loop {
            let b = self.at(i);
            if b == c {
                return Some(i);
            }
            if b == 0 {
                return None;
            }
            i += 1;
        }
    }

    /// `tok_underflow_string`.
    fn underflow_string(&mut self) -> bool {
        let end = match self.strchr(self.inp, b'\n') {
            Some(e) => e + 1,
            None => {
                let e = self.strchr(self.inp, 0).unwrap_or(self.inp);
                if e == self.inp {
                    self.done = E_EOF;
                    return false;
                }
                e
            }
        };
        if self.start.is_none() {
            self.buf = self.cur;
        }
        self.line_start = self.cur;
        self.lineno += 1;
        self.col_offset = 0;
        self.inp = end;
        true
    }

    /// `tok_nextc`.
    fn nextc(&mut self) -> i32 {
        loop {
            if self.cur != self.inp {
                self.col_offset += 1;
                let c = self.at(self.cur);
                self.cur += 1;
                return i32::from(c);
            }
            if self.done != E_OK {
                return EOF;
            }
            if !self.underflow_string() {
                self.cur = self.inp;
                return EOF;
            }
            self.line_start = self.cur;
            // The source of `compile()` cannot contain NUL bytes, so the
            // "source code cannot contain null bytes" check never fires.
        }
    }

    /// `tok_backup`.
    fn backup(&mut self, c: i32) {
        if c != EOF {
            debug_assert!(self.cur > self.buf, "tokenizer beginning of buffer");
            self.cur -= 1;
            debug_assert_eq!(
                i32::from(self.at(self.cur)),
                c,
                "tok_backup: wrong character"
            );
            self.col_offset -= 1;
        }
    }

    /// `syntaxerror` / `_syntaxerror_range`: raises a `SyntaxError` at the
    /// current line.
    fn syntaxerror(&mut self, msg: String) -> i32 {
        if self.done == E_ERROR {
            return ERRORTOKEN;
        }
        self.err = Some(PyErr::new(ErrKind::Syntax, msg, self.lineno));
        self.done = E_ERROR;
        ERRORTOKEN
    }

    /// `indenterror`.
    fn indenterror(&mut self) -> i32 {
        self.done = E_TABSPACE;
        self.cur = self.inp;
        ERRORTOKEN
    }

    /// `lookahead`.
    fn lookahead(&mut self, test: &[u8]) -> bool {
        let mut s = 0;
        loop {
            let c = self.nextc();
            let res;
            if s == test.len() {
                res = !is_potential_identifier_char(c);
            } else if c == i32::from(test[s]) {
                s += 1;
                continue;
            } else {
                res = false;
            }
            self.backup(c);
            while s != 0 {
                s -= 1;
                self.backup(i32::from(test[s]));
            }
            return res;
        }
    }

    /// `verify_end_of_number`. The `SyntaxWarning` for a number followed
    /// by a keyword is not an error.
    fn verify_end_of_number(&mut self, c: i32, kind: &str) -> bool {
        let r = match u8::try_from(c).map(char::from) {
            Ok('a') => self.lookahead(b"nd"),
            Ok('e') => self.lookahead(b"lse"),
            Ok('f') => self.lookahead(b"or"),
            Ok('i') => {
                let c2 = self.nextc();
                let r = c2 == i32::from(b'f') || c2 == i32::from(b'n') || c2 == i32::from(b's');
                self.backup(c2);
                r
            }
            Ok('o') => self.lookahead(b"r"),
            Ok('n') => self.lookahead(b"ot"),
            _ => false,
        };
        if r {
            // `parser_warn(tok, PyExc_SyntaxWarning, "invalid %s literal", kind)`.
            let lineno = self.lineno;
            self.warn(lineno, format!("invalid {kind} literal"));
        } else if c < 128 && is_potential_identifier_char(c) {
            self.backup(c);
            self.syntaxerror(format!("invalid {kind} literal"));
            return false;
        }
        true
    }

    /// `verify_identifier` (PEP 3131).
    fn verify_identifier(&mut self) -> bool {
        let start = self.start.unwrap_or(self.cur);
        let Ok(s) = std::str::from_utf8(&self.s[start..self.cur]) else {
            self.done = E_ERROR;
            return false;
        };
        let chars: Vec<char> = s.chars().collect();
        let invalid = scan_identifier(&chars);
        if invalid < chars.len() {
            let ch = chars[invalid];
            if invalid + 1 < chars.len() {
                let bytes: usize = chars[..=invalid].iter().map(|c| c.len_utf8()).sum();
                self.cur = start + bytes;
            }
            let cp = ch as u32;
            if crate::pyfmt::is_printable(ch) {
                self.syntaxerror(format!("invalid character '{ch}' (U+{cp:04X})"));
            } else {
                self.syntaxerror(format!("invalid non-printable character U+{cp:04X}"));
            }
            return false;
        }
        true
    }

    /// `tok_decimal_tail`: the last character read, or 0 on an error.
    fn decimal_tail(&mut self) -> i32 {
        let mut c;
        loop {
            loop {
                c = self.nextc();
                if !isdigit(c) {
                    break;
                }
            }
            if c != i32::from(b'_') {
                break;
            }
            c = self.nextc();
            if !isdigit(c) {
                self.backup(c);
                self.syntaxerror("invalid decimal literal".into());
                return 0;
            }
        }
        c
    }

    /// `tok_continuation_line`.
    fn continuation_line(&mut self) -> i32 {
        let mut c = self.nextc();
        if c == i32::from(b'\r') {
            c = self.nextc();
        }
        if c != i32::from(b'\n') {
            self.done = E_LINECONT;
            return -1;
        }
        c = self.nextc();
        if c == EOF {
            self.done = E_EOF;
            self.cur = self.inp;
            return -1;
        }
        self.backup(c);
        c
    }

    /// `token_setup` (`MAKE_TOKEN`).
    fn make(
        &self,
        token: &mut RawToken,
        ty: i32,
        p_start: Option<usize>,
        p_end: Option<usize>,
    ) -> i32 {
        token.level = self.level as i32;
        token.lineno = if ty == STRING || ty == FSTRING_MIDDLE {
            self.first_lineno
        } else {
            self.lineno
        };
        token.end_lineno = self.lineno;
        token.col_offset = -1;
        token.end_col_offset = -1;
        token.start = p_start;
        token.end = p_end;
        if p_start.is_some() && p_end.is_some() {
            token.col_offset = self.starting_col_offset;
            token.end_col_offset = self.col_offset;
        }
        ty
    }

    fn mode(&mut self, i: usize) -> &mut Mode {
        &mut self.tok_mode_stack[i]
    }

    fn inside_fstring(&self) -> bool {
        self.tok_mode_stack_index > 0
    }

    fn inside_fstring_expr(&self, ci: usize) -> bool {
        self.tok_mode_stack[ci].curly_bracket_expr_start_depth >= 0
    }

    /// `update_fstring_expr` for `{`, `}`, `!` and `:` (only whether the
    /// expression's end has been seen matters here).
    fn update_fstring_expr(&mut self, cur: u8) {
        let top = self.tok_mode_stack_index;
        let start_len = self
            .start
            .map(|s| self.strchr(s, 0).unwrap_or(s) - s)
            .unwrap_or(0);
        let cur_pos = self.cur;
        let m = self.mode(top);
        match cur {
            b'{' => {
                m.has_expr_buffer = true;
                m.expr_start = cur_pos;
                m.last_expr_end = -1;
            }
            _ => {
                if m.last_expr_end == -1 {
                    m.last_expr_end = start_len as i64;
                }
            }
        }
    }

    /// `set_fstring_expr`: the debug text of the expression the current
    /// token ends, with comments removed.
    fn set_fstring_expr(&mut self, token: &mut RawToken) {
        let m = &self.tok_mode_stack[self.tok_mode_stack_index];
        if !m.f_string_debug || token.metadata.is_some() {
            return;
        }
        let nul = self.strchr(m.expr_start, 0).unwrap_or(self.s.len() - 1);
        // `last_expr_size - last_expr_end`: up to the expression's end.
        let len = (nul - m.expr_start).saturating_sub(m.last_expr_end.max(0) as usize);
        let buf = &self.s[m.expr_start..m.expr_start + len];
        let text: Vec<u8> = if buf.contains(&b'#') {
            let mut out = Vec::with_capacity(buf.len());
            let mut i = 0;
            while i < buf.len() {
                if buf[i] == b'#' {
                    // Skip characters until newline or end of string
                    while i < buf.len() {
                        if buf[i] == b'\n' {
                            out.push(b'\n');
                            break;
                        }
                        i += 1;
                    }
                } else {
                    out.push(buf[i]);
                }
                i += 1;
            }
            out
        } else {
            buf.to_vec()
        };
        token.metadata = Some(Rc::from(String::from_utf8_lossy(&text).as_ref()));
    }

    /// `_PyTokenizer_Get`.
    pub(crate) fn get(&mut self, token: &mut RawToken) -> i32 {
        token.metadata = None;
        let ci = self.tok_mode_stack_index;
        if self.tok_mode_stack[ci].kind == ModeKind::Regular {
            self.get_normal_mode(ci, token)
        } else {
            self.get_fstring_mode(ci, token)
        }
    }

    /// `tok_get_normal_mode`.
    #[allow(clippy::too_many_lines)]
    fn get_normal_mode(&mut self, ci: usize, token: &mut RawToken) -> i32 {
        let mut c: i32;
        let mut blankline;
        let mut p_start: Option<usize> = None;
        let mut p_end: Option<usize> = None;
        // nextline:
        'nextline: loop {
            self.start = None;
            self.starting_col_offset = -1;
            blankline = false;

            // Get indentation level
            if self.atbol {
                let mut col = 0i32;
                let mut altcol = 0i32;
                self.atbol = false;
                let mut cont_line_col = 0i32;
                loop {
                    c = self.nextc();
                    if c == i32::from(b' ') {
                        col += 1;
                        altcol += 1;
                    } else if c == i32::from(b'\t') {
                        col = (col / TABSIZE + 1) * TABSIZE;
                        altcol = (altcol / ALTTABSIZE + 1) * ALTTABSIZE;
                    } else if c == 0o14 {
                        col = 0;
                        altcol = 0;
                    } else if c == i32::from(b'\\') {
                        cont_line_col = if cont_line_col != 0 {
                            cont_line_col
                        } else {
                            col
                        };
                        c = self.continuation_line();
                        if c == -1 {
                            return self.make(token, ERRORTOKEN, p_start, p_end);
                        }
                    } else {
                        break;
                    }
                }
                self.backup(c);
                if c == i32::from(b'#') || c == i32::from(b'\n') || c == i32::from(b'\r') {
                    blankline = true;
                }
                if !blankline && self.level == 0 {
                    col = if cont_line_col != 0 {
                        cont_line_col
                    } else {
                        col
                    };
                    altcol = if cont_line_col != 0 {
                        cont_line_col
                    } else {
                        altcol
                    };
                    if col == self.indstack[self.indent] {
                        if altcol != self.altindstack[self.indent] {
                            let t = self.indenterror();
                            return self.make(token, t, p_start, p_end);
                        }
                    } else if col > self.indstack[self.indent] {
                        if self.indent + 1 >= MAXINDENT {
                            self.done = E_TOODEEP;
                            self.cur = self.inp;
                            return self.make(token, ERRORTOKEN, p_start, p_end);
                        }
                        if altcol <= self.altindstack[self.indent] {
                            let t = self.indenterror();
                            return self.make(token, t, p_start, p_end);
                        }
                        self.pendin += 1;
                        self.indent += 1;
                        self.indstack[self.indent] = col;
                        self.altindstack[self.indent] = altcol;
                    } else {
                        while self.indent > 0 && col < self.indstack[self.indent] {
                            self.pendin -= 1;
                            self.indent -= 1;
                        }
                        if col != self.indstack[self.indent] {
                            self.done = E_DEDENT;
                            self.cur = self.inp;
                            return self.make(token, ERRORTOKEN, p_start, p_end);
                        }
                        if altcol != self.altindstack[self.indent] {
                            let t = self.indenterror();
                            return self.make(token, t, p_start, p_end);
                        }
                    }
                }
            }

            self.start = Some(self.cur);
            self.starting_col_offset = self.col_offset;

            // Return pending indents/dedents
            if self.pendin != 0 {
                if self.pendin < 0 {
                    self.pendin += 1;
                    return self.make(token, DEDENT, p_start, p_end);
                } else {
                    self.pendin -= 1;
                    return self.make(token, INDENT, p_start, p_end);
                }
            }

            // Peek ahead at the next character
            c = self.nextc();
            self.backup(c);

            // again:
            'again: loop {
                self.start = None;
                // Skip spaces
                loop {
                    c = self.nextc();
                    if !(c == i32::from(b' ') || c == i32::from(b'\t') || c == 0o14) {
                        break;
                    }
                }

                // Set start of current token
                self.start = Some(self.cur.saturating_sub(1));
                self.starting_col_offset = self.col_offset - 1;

                // Skip comment
                if c == i32::from(b'#') {
                    while c != EOF && c != i32::from(b'\n') && c != i32::from(b'\r') {
                        c = self.nextc();
                    }
                }

                // Check for EOF and errors now
                if c == EOF {
                    if self.level != 0 {
                        return self.make(token, ERRORTOKEN, p_start, p_end);
                    }
                    let t = if self.done == E_EOF {
                        ENDMARKER
                    } else {
                        ERRORTOKEN
                    };
                    return self.make(token, t, p_start, p_end);
                }

                // Identifier (most frequent token!)
                let mut nonascii = false;
                if is_potential_identifier_start(c) {
                    // Process the various legal combinations of b"", r"", u"", and f"".
                    let (mut saw_b, mut saw_r, mut saw_u, mut saw_f) = (false, false, false, false);
                    loop {
                        let ch = u8::try_from(c).unwrap_or(0);
                        if !(saw_b || saw_u || saw_f) && (ch == b'b' || ch == b'B') {
                            saw_b = true;
                        } else if !(saw_b || saw_u || saw_r || saw_f) && (ch == b'u' || ch == b'U')
                        {
                            saw_u = true;
                        } else if !(saw_r || saw_u) && (ch == b'r' || ch == b'R') {
                            saw_r = true;
                        } else if !(saw_f || saw_b || saw_u) && (ch == b'f' || ch == b'F') {
                            saw_f = true;
                        } else {
                            break;
                        }
                        c = self.nextc();
                        if c == i32::from(b'"') || c == i32::from(b'\'') {
                            if saw_f {
                                return self.f_string_quote(ci, c, token);
                            }
                            return self.letter_quote(c, token);
                        }
                    }
                    while is_potential_identifier_char(c) {
                        if c >= 128 {
                            nonascii = true;
                        }
                        c = self.nextc();
                    }
                    self.backup(c);
                    if nonascii && !self.verify_identifier() {
                        return self.make(token, ERRORTOKEN, p_start, p_end);
                    }
                    p_start = self.start;
                    p_end = Some(self.cur);
                    // async/await parsing block: without `async_hacks` (3.7
                    // and later), they are always their own tokens.
                    if let Some(st) = self.start
                        && &self.s[st..self.cur] == b"async"
                    {
                        return self.make(token, ASYNC, p_start, p_end);
                    }
                    if let Some(st) = self.start
                        && &self.s[st..self.cur] == b"await"
                    {
                        return self.make(token, AWAIT, p_start, p_end);
                    }
                    return self.make(token, NAME, p_start, p_end);
                }

                if c == i32::from(b'\r') {
                    c = self.nextc();
                }

                // Newline
                if c == i32::from(b'\n') {
                    self.atbol = true;
                    if blankline || self.level > 0 {
                        continue 'nextline;
                    }
                    p_start = self.start;
                    p_end = Some(self.cur - 1); // Leave '\n' out of the string
                    self.cont_line = false;
                    return self.make(token, NEWLINE, p_start, p_end);
                }

                // Period or number starting with period?
                if c == i32::from(b'.') {
                    c = self.nextc();
                    if isdigit(c) {
                        return self.number_fraction(c, token);
                    } else if c == i32::from(b'.') {
                        c = self.nextc();
                        if c == i32::from(b'.') {
                            p_start = self.start;
                            p_end = Some(self.cur);
                            return self.make(token, super::parser::ELLIPSIS, p_start, p_end);
                        } else {
                            self.backup(c);
                        }
                        self.backup(i32::from(b'.'));
                    } else {
                        self.backup(c);
                    }
                    p_start = self.start;
                    p_end = Some(self.cur);
                    return self.make(token, super::parser::DOT, p_start, p_end);
                }

                // Number
                if isdigit(c) {
                    return self.number(c, token);
                }

                // f_string_quote:
                let start_char = self.at(self.start.unwrap_or(0));
                if (tolower(start_char) == b'f' || tolower(start_char) == b'r')
                    && (c == i32::from(b'\'') || c == i32::from(b'"'))
                {
                    return self.f_string_quote(ci, c, token);
                }

                // letter_quote:
                if c == i32::from(b'\'') || c == i32::from(b'"') {
                    return self.letter_quote(c, token);
                }

                // Line continuation
                if c == i32::from(b'\\') {
                    c = self.continuation_line();
                    if c == -1 {
                        return self.make(token, ERRORTOKEN, p_start, p_end);
                    }
                    self.cont_line = true;
                    continue 'again; // Read next line
                }

                return self.punctuation(ci, c, token);
            }
        }
    }

    /// The `Number` branch of `tok_get_normal_mode`, from its first digit.
    fn number(&mut self, first: i32, token: &mut RawToken) -> i32 {
        let mut c = first;
        if c == i32::from(b'0') {
            // Hex, octal or binary -- maybe.
            c = self.nextc();
            if c == i32::from(b'x') || c == i32::from(b'X') {
                c = self.nextc();
                loop {
                    if c == i32::from(b'_') {
                        c = self.nextc();
                    }
                    if !isxdigit(c) {
                        self.backup(c);
                        let t = self.syntaxerror("invalid hexadecimal literal".into());
                        return self.make(token, t, None, None);
                    }
                    loop {
                        c = self.nextc();
                        if !isxdigit(c) {
                            break;
                        }
                    }
                    if c != i32::from(b'_') {
                        break;
                    }
                }
                if !self.verify_end_of_number(c, "hexadecimal") {
                    return self.make(token, ERRORTOKEN, None, None);
                }
            } else if c == i32::from(b'o') || c == i32::from(b'O') {
                c = self.nextc();
                loop {
                    if c == i32::from(b'_') {
                        c = self.nextc();
                    }
                    if c < i32::from(b'0') || c >= i32::from(b'8') {
                        if isdigit(c) {
                            let t = self.syntaxerror(format!(
                                "invalid digit '{}' in octal literal",
                                c as u8 as char
                            ));
                            return self.make(token, t, None, None);
                        } else {
                            self.backup(c);
                            let t = self.syntaxerror("invalid octal literal".into());
                            return self.make(token, t, None, None);
                        }
                    }
                    loop {
                        c = self.nextc();
                        if !(i32::from(b'0') <= c && c < i32::from(b'8')) {
                            break;
                        }
                    }
                    if c != i32::from(b'_') {
                        break;
                    }
                }
                if isdigit(c) {
                    let t = self.syntaxerror(format!(
                        "invalid digit '{}' in octal literal",
                        c as u8 as char
                    ));
                    return self.make(token, t, None, None);
                }
                if !self.verify_end_of_number(c, "octal") {
                    return self.make(token, ERRORTOKEN, None, None);
                }
            } else if c == i32::from(b'b') || c == i32::from(b'B') {
                c = self.nextc();
                loop {
                    if c == i32::from(b'_') {
                        c = self.nextc();
                    }
                    if c != i32::from(b'0') && c != i32::from(b'1') {
                        if isdigit(c) {
                            let t = self.syntaxerror(format!(
                                "invalid digit '{}' in binary literal",
                                c as u8 as char
                            ));
                            return self.make(token, t, None, None);
                        } else {
                            self.backup(c);
                            let t = self.syntaxerror("invalid binary literal".into());
                            return self.make(token, t, None, None);
                        }
                    }
                    loop {
                        c = self.nextc();
                        if !(c == i32::from(b'0') || c == i32::from(b'1')) {
                            break;
                        }
                    }
                    if c != i32::from(b'_') {
                        break;
                    }
                }
                if isdigit(c) {
                    let t = self.syntaxerror(format!(
                        "invalid digit '{}' in binary literal",
                        c as u8 as char
                    ));
                    return self.make(token, t, None, None);
                }
                if !self.verify_end_of_number(c, "binary") {
                    return self.make(token, ERRORTOKEN, None, None);
                }
            } else {
                let mut nonzero = false;
                // maybe old-style octal; c is first char of it
                // in any case, allow '0' as a literal
                loop {
                    if c == i32::from(b'_') {
                        c = self.nextc();
                        if !isdigit(c) {
                            self.backup(c);
                            let t = self.syntaxerror("invalid decimal literal".into());
                            return self.make(token, t, None, None);
                        }
                    }
                    if c != i32::from(b'0') {
                        break;
                    }
                    c = self.nextc();
                }
                if isdigit(c) {
                    nonzero = true;
                    c = self.decimal_tail();
                    if c == 0 {
                        return self.make(token, ERRORTOKEN, None, None);
                    }
                }
                if c == i32::from(b'.') {
                    c = self.nextc();
                    return self.number_fraction(c, token);
                } else if c == i32::from(b'e') || c == i32::from(b'E') {
                    return self.number_exponent(c, token);
                } else if c == i32::from(b'j') || c == i32::from(b'J') {
                    return self.number_imaginary(token);
                } else if nonzero {
                    // Old-style octal: now disallowed.
                    self.backup(c);
                    let t = self.syntaxerror(
                        "leading zeros in decimal integer literals are not permitted; \
                         use an 0o prefix for octal integers"
                            .into(),
                    );
                    return self.make(token, t, None, None);
                }
                if !self.verify_end_of_number(c, "decimal") {
                    return self.make(token, ERRORTOKEN, None, None);
                }
            }
        } else {
            // Decimal
            c = self.decimal_tail();
            if c == 0 {
                return self.make(token, ERRORTOKEN, None, None);
            }
            // Accept floating point numbers.
            if c == i32::from(b'.') {
                c = self.nextc();
                return self.number_fraction(c, token);
            }
            return self.number_after_fraction(c, token);
        }
        self.backup(c);
        let (s, e) = (self.start, Some(self.cur));
        self.make(token, NUMBER, s, e)
    }

    /// `fraction:` (with the character after the `.`).
    fn number_fraction(&mut self, mut c: i32, token: &mut RawToken) -> i32 {
        if isdigit(c) {
            c = self.decimal_tail();
            if c == 0 {
                return self.make(token, ERRORTOKEN, None, None);
            }
        }
        self.number_after_fraction(c, token)
    }

    /// What follows the fraction: an exponent, `j` or the end.
    fn number_after_fraction(&mut self, c: i32, token: &mut RawToken) -> i32 {
        if c == i32::from(b'e') || c == i32::from(b'E') {
            return self.number_exponent(c, token);
        }
        self.number_after_exponent(c, token)
    }

    /// `exponent:` (`c` is the `e`).
    fn number_exponent(&mut self, e: i32, token: &mut RawToken) -> i32 {
        let mut c = self.nextc();
        if c == i32::from(b'+') || c == i32::from(b'-') {
            c = self.nextc();
            if !isdigit(c) {
                self.backup(c);
                let t = self.syntaxerror("invalid decimal literal".into());
                return self.make(token, t, None, None);
            }
        } else if !isdigit(c) {
            self.backup(c);
            if !self.verify_end_of_number(e, "decimal") {
                return self.make(token, ERRORTOKEN, None, None);
            }
            self.backup(e);
            let (s, en) = (self.start, Some(self.cur));
            return self.make(token, NUMBER, s, en);
        }
        c = self.decimal_tail();
        if c == 0 {
            return self.make(token, ERRORTOKEN, None, None);
        }
        self.number_after_exponent(c, token)
    }

    fn number_after_exponent(&mut self, c: i32, token: &mut RawToken) -> i32 {
        if c == i32::from(b'j') || c == i32::from(b'J') {
            return self.number_imaginary(token);
        } else if !self.verify_end_of_number(c, "decimal") {
            return self.make(token, ERRORTOKEN, None, None);
        }
        self.backup(c);
        let (s, e) = (self.start, Some(self.cur));
        self.make(token, NUMBER, s, e)
    }

    /// `imaginary:`.
    fn number_imaginary(&mut self, token: &mut RawToken) -> i32 {
        let c = self.nextc();
        if !self.verify_end_of_number(c, "imaginary") {
            return self.make(token, ERRORTOKEN, None, None);
        }
        self.backup(c);
        let (s, e) = (self.start, Some(self.cur));
        self.make(token, NUMBER, s, e)
    }

    /// `f_string_quote:` (`quote` was just read).
    fn f_string_quote(&mut self, _ci: usize, quote: i32, token: &mut RawToken) -> i32 {
        let mut quote_size = 1;
        self.first_lineno = self.lineno;
        self.multi_line_start = self.line_start;

        // Find the quote size and start of string
        let after_quote = self.nextc();
        if after_quote == quote {
            let after_after_quote = self.nextc();
            if after_after_quote == quote {
                quote_size = 3;
            } else {
                self.backup(after_after_quote);
                self.backup(after_quote);
            }
        }
        if after_quote != quote {
            self.backup(after_quote);
        }

        let p_start = self.start;
        let p_end = Some(self.cur);
        if self.tok_mode_stack_index + 1 >= MAXFSTRINGLEVEL {
            let t = self.syntaxerror("too many nested f-strings".into());
            return self.make(token, t, p_start, p_end);
        }
        let start = self.start.unwrap_or(0);
        let raw = match self.at(start) {
            b'F' | b'f' => tolower(self.at(start + 1)) == b'r',
            _ => true,
        };
        self.tok_mode_stack_index += 1;
        let m = Mode {
            kind: ModeKind::Fstring,
            curly_bracket_depth: 0,
            curly_bracket_expr_start_depth: -1,
            f_string_quote: quote as u8,
            f_string_quote_size: quote_size,
            f_string_raw: raw,
            f_string_start: start,
            f_string_multi_line_start: self.line_start,
            f_string_line_start: self.lineno,
            has_expr_buffer: false,
            expr_start: 0,
            last_expr_end: -1,
            f_string_debug: false,
        };
        if self.tok_mode_stack.len() <= self.tok_mode_stack_index {
            self.tok_mode_stack.push(m);
        } else {
            self.tok_mode_stack[self.tok_mode_stack_index] = m;
        }
        self.make(token, FSTRING_START, p_start, p_end)
    }

    /// `letter_quote:` (`quote` was just read).
    fn letter_quote(&mut self, quote: i32, token: &mut RawToken) -> i32 {
        let mut quote_size = 1;
        let mut end_quote_size = 0;
        self.first_lineno = self.lineno;
        self.multi_line_start = self.line_start;

        // Find the quote size and start of string
        let mut c = self.nextc();
        if c == quote {
            c = self.nextc();
            if c == quote {
                quote_size = 3;
            } else {
                end_quote_size = 1; // empty string found
            }
        }
        if c != quote {
            self.backup(c);
        }

        // Get rest of string
        while end_quote_size != quote_size {
            c = self.nextc();
            if self.done == E_ERROR {
                return self.make(token, ERRORTOKEN, None, None);
            }
            if c == EOF || (quote_size == 1 && c == i32::from(b'\n')) {
                // shift the tok_state's location into the start of string,
                // and report the error from the initial quote character
                self.cur = self.start.unwrap_or(0) + 1;
                self.line_start = self.multi_line_start;
                let start = self.lineno;
                self.lineno = self.first_lineno;

                if self.inside_fstring() {
                    // An unterminated string inside an f-string whose quote
                    // matches the f-string's is a missing '}'.
                    let top = self.tok_mode_stack_index;
                    let m = &self.tok_mode_stack[top];
                    if i32::from(m.f_string_quote) == quote && m.f_string_quote_size == quote_size {
                        let t = self.syntaxerror("f-string: expecting '}'".into());
                        return self.make(token, t, None, None);
                    }
                }

                if quote_size == 3 {
                    self.syntaxerror(format!(
                        "unterminated triple-quoted string literal (detected at line {start})"
                    ));
                    if c != i32::from(b'\n') {
                        self.done = E_EOFS;
                    }
                } else {
                    self.syntaxerror(format!(
                        "unterminated string literal (detected at line {start})"
                    ));
                    if c != i32::from(b'\n') {
                        self.done = E_EOLS;
                    }
                }
                return self.make(token, ERRORTOKEN, None, None);
            }
            if c == quote {
                end_quote_size += 1;
            } else {
                end_quote_size = 0;
                if c == i32::from(b'\\') {
                    c = self.nextc(); // skip escaped char
                    if c == i32::from(b'\r') {
                        self.nextc();
                    }
                }
            }
        }

        let (s, e) = (self.start, Some(self.cur));
        self.make(token, STRING, s, e)
    }

    /// The punctuation part of `tok_get_normal_mode`.
    fn punctuation(&mut self, ci: usize, c: i32, token: &mut RawToken) -> i32 {
        let ch = c as u8;
        // Punctuation character
        let is_punctuation = matches!(ch, b':' | b'}' | b'!' | b'{');
        if is_punctuation && self.inside_fstring() && self.inside_fstring_expr(ci) {
            // This code block gets executed before the curly_bracket_depth is
            // incremented by the `{` case, so for ensuring that we are on the
            // 0th level, we need to adjust it manually
            let cursor = self.tok_mode_stack[ci].curly_bracket_depth - i32::from(ch != b'{');
            if cursor == 0 {
                self.update_fstring_expr(ch);
            }
            if cursor == 0 && ch != b'{' {
                self.set_fstring_expr(token);
            }
            if ch == b':' && cursor == self.tok_mode_stack[ci].curly_bracket_expr_start_depth {
                self.mode(ci).kind = ModeKind::Fstring;
                let (s, e) = (self.start, Some(self.cur));
                return self.make(token, one_char(ch), s, e);
            }
        }

        // Check for two-character token
        {
            let c2 = self.nextc();
            let mut current_token = two_chars(ch, c2);
            if current_token != super::parser::OP {
                let c3 = self.nextc();
                let current_token3 = three_chars(ch, c2, c3);
                if current_token3 != super::parser::OP {
                    current_token = current_token3;
                } else {
                    self.backup(c3);
                }
                let (s, e) = (self.start, Some(self.cur));
                return self.make(token, current_token, s, e);
            }
            self.backup(c2);
        }

        // Keep track of parentheses nesting level
        match ch {
            b'(' | b'[' | b'{' => {
                if self.level >= MAXLEVEL {
                    let t = self.syntaxerror("too many nested parentheses".into());
                    return self.make(token, t, None, None);
                }
                self.parenstack[self.level] = ch;
                self.parenlinenostack[self.level] = self.lineno;
                self.parencolstack[self.level] =
                    (self.start.unwrap_or(0) as i64 - self.line_start as i64) as i32;
                self.level += 1;
                if self.inside_fstring() {
                    self.mode(ci).curly_bracket_depth += 1;
                }
            }
            b')' | b']' | b'}' => {
                if self.inside_fstring()
                    && self.tok_mode_stack[ci].curly_bracket_depth == 0
                    && ch == b'}'
                {
                    let t = self.syntaxerror("f-string: single '}' is not allowed".into());
                    return self.make(token, t, None, None);
                }
                if self.level == 0 {
                    let t = self.syntaxerror(format!("unmatched '{}'", ch as char));
                    return self.make(token, t, None, None);
                }
                self.level -= 1;
                let opening = self.parenstack[self.level];
                if !((opening == b'(' && ch == b')')
                    || (opening == b'[' && ch == b']')
                    || (opening == b'{' && ch == b'}'))
                {
                    // If the opening bracket belongs to an f-string's
                    // expression part (e.g. f"{)}") and the closing bracket
                    // is an arbitrary nested expression, then instead of
                    // matching a different syntactical construct with it;
                    // we'll throw an unmatched parentheses error.
                    if self.inside_fstring() && opening == b'{' {
                        let m = &self.tok_mode_stack[ci];
                        let previous_bracket = m.curly_bracket_depth - 1;
                        if previous_bracket == m.curly_bracket_expr_start_depth {
                            let t =
                                self.syntaxerror(format!("f-string: unmatched '{}'", ch as char));
                            return self.make(token, t, None, None);
                        }
                    }
                    let t = if self.parenlinenostack[self.level] != self.lineno {
                        self.syntaxerror(format!(
                            "closing parenthesis '{}' does not match opening parenthesis '{}' on line {}",
                            ch as char, opening as char, self.parenlinenostack[self.level]
                        ))
                    } else {
                        self.syntaxerror(format!(
                            "closing parenthesis '{}' does not match opening parenthesis '{}'",
                            ch as char, opening as char
                        ))
                    };
                    return self.make(token, t, None, None);
                }

                if self.inside_fstring() {
                    let m = self.mode(ci);
                    m.curly_bracket_depth -= 1;
                    if ch == b'}' && m.curly_bracket_depth == m.curly_bracket_expr_start_depth {
                        m.curly_bracket_expr_start_depth -= 1;
                        m.kind = ModeKind::Fstring;
                        m.f_string_debug = false;
                    }
                }
            }
            _ => {}
        }

        if !(0x20..0x7f).contains(&c) {
            let t = self.syntaxerror(format!("invalid non-printable character U+{c:04X}"));
            return self.make(token, t, None, None);
        }

        if ch == b'=' && self.inside_fstring_expr(ci) {
            self.mode(ci).f_string_debug = true;
        }

        // Punctuation character
        let (s, e) = (self.start, Some(self.cur));
        self.make(token, one_char(ch), s, e)
    }

    /// `tok_get_fstring_mode`.
    fn get_fstring_mode(&mut self, ci: usize, token: &mut RawToken) -> i32 {
        let mut end_quote_size = 0;
        let mut unicode_escape = false;

        self.start = Some(self.cur);
        self.first_lineno = self.lineno;
        self.starting_col_offset = self.col_offset;

        // If we start with a bracket, we defer to the normal mode as there
        // is nothing for us to tokenize before it.
        let start_char = self.nextc();
        if start_char == i32::from(b'{') {
            let peek1 = self.nextc();
            self.backup(peek1);
            self.backup(start_char);
            if peek1 != i32::from(b'{') {
                self.mode(ci).curly_bracket_expr_start_depth += 1;
                if self.tok_mode_stack[ci].curly_bracket_expr_start_depth >= MAX_EXPR_NESTING {
                    let t = self.syntaxerror("f-string: expressions nested too deeply".into());
                    return self.make(token, t, None, None);
                }
                let top = self.tok_mode_stack_index;
                self.mode(top).kind = ModeKind::Regular;
                return self.get_normal_mode(ci, token);
            }
        } else {
            self.backup(start_char);
        }

        // Check if we are at the end of the string
        let quote = i32::from(self.tok_mode_stack[ci].f_string_quote);
        let quote_size = self.tok_mode_stack[ci].f_string_quote_size;
        let mut at_end = true;
        for _ in 0..quote_size {
            let q = self.nextc();
            if q != quote {
                self.backup(q);
                at_end = false;
                break;
            }
        }
        if at_end {
            let m = self.mode(ci);
            if m.has_expr_buffer {
                m.has_expr_buffer = false;
                m.last_expr_end = -1;
            }
            let (s, e) = (self.start, Some(self.cur));
            self.tok_mode_stack_index -= 1;
            return self.make(token, FSTRING_END, s, e);
        }

        // f_string_middle:
        self.multi_line_start = self.line_start;
        while end_quote_size != quote_size {
            let c = self.nextc();
            if self.done == E_ERROR {
                return self.make(token, ERRORTOKEN, None, None);
            }
            let in_format_spec =
                self.tok_mode_stack[ci].last_expr_end != -1 && self.inside_fstring_expr(ci);

            if c == EOF || (quote_size == 1 && c == i32::from(b'\n')) {
                // If we are in a format spec and we found a newline, it means
                // that the format spec ends here and we should return to the
                // regular mode.
                if in_format_spec && c == i32::from(b'\n') {
                    self.backup(c);
                    let top = self.tok_mode_stack_index;
                    self.mode(top).kind = ModeKind::Regular;
                    let (s, e) = (self.start, Some(self.cur));
                    return self.make(token, FSTRING_MIDDLE, s, e);
                }

                // shift the tok_state's location into the start of string,
                // and report the error from the initial quote character
                self.cur = self.tok_mode_stack[ci].f_string_start + 1;
                self.line_start = self.tok_mode_stack[ci].f_string_multi_line_start;
                let start = self.lineno;
                let top = self.tok_mode_stack_index;
                self.lineno = self.tok_mode_stack[top].f_string_line_start;

                if quote_size == 3 {
                    self.syntaxerror(format!(
                        "unterminated triple-quoted f-string literal (detected at line {start})"
                    ));
                    if c != i32::from(b'\n') {
                        self.done = E_EOFS;
                    }
                    return self.make(token, ERRORTOKEN, None, None);
                } else {
                    let t = self.syntaxerror(format!(
                        "unterminated f-string literal (detected at line {start})"
                    ));
                    return self.make(token, t, None, None);
                }
            }

            if c == quote {
                end_quote_size += 1;
                continue;
            } else {
                end_quote_size = 0;
            }

            if c == i32::from(b'{') {
                let peek = self.nextc();
                let (s, e);
                if peek != i32::from(b'{') || in_format_spec {
                    self.backup(peek);
                    self.backup(c);
                    self.mode(ci).curly_bracket_expr_start_depth += 1;
                    if self.tok_mode_stack[ci].curly_bracket_expr_start_depth >= MAX_EXPR_NESTING {
                        let t = self.syntaxerror("f-string: expressions nested too deeply".into());
                        return self.make(token, t, None, None);
                    }
                    let top = self.tok_mode_stack_index;
                    self.mode(top).kind = ModeKind::Regular;
                    s = self.start;
                    e = Some(self.cur);
                } else {
                    s = self.start;
                    e = Some(self.cur - 1);
                }
                return self.make(token, FSTRING_MIDDLE, s, e);
            } else if c == i32::from(b'}') {
                if unicode_escape {
                    let (s, e) = (self.start, Some(self.cur));
                    return self.make(token, FSTRING_MIDDLE, s, e);
                }
                let peek = self.nextc();
                // The tokenizer can only be in the format spec if we have
                // already completed the expression scanning (indicated by the
                // end of the expression being set) and we are not at the top
                // level of the bracket stack (-1 is the top level). Since
                // format specifiers can't legally use double brackets, we can
                // bypass it here.
                let (s, e);
                if peek == i32::from(b'}') && !in_format_spec {
                    s = self.start;
                    e = Some(self.cur - 1);
                } else {
                    self.backup(peek);
                    self.backup(c);
                    let top = self.tok_mode_stack_index;
                    self.mode(top).kind = ModeKind::Regular;
                    s = self.start;
                    e = Some(self.cur);
                }
                return self.make(token, FSTRING_MIDDLE, s, e);
            } else if c == i32::from(b'\\') {
                let mut peek = self.nextc();
                if peek == i32::from(b'\r') {
                    peek = self.nextc();
                }
                // Special case when the backslash is right before a curly
                // brace. We have to restore and return the control back to the
                // loop for the next iteration.
                if peek == i32::from(b'{') || peek == i32::from(b'}') {
                    if !self.tok_mode_stack[ci].f_string_raw {
                        // `warn_invalid_escape_sequence(tok, peek)`.
                        let lineno = self.lineno;
                        self.warn(
                            lineno,
                            format!("invalid escape sequence '\\{}'", char::from(peek as u8)),
                        );
                    }
                    self.backup(peek);
                    continue;
                }

                if !self.tok_mode_stack[ci].f_string_raw && peek == i32::from(b'N') {
                    // Handle named unicode escapes (\N{BULLET})
                    peek = self.nextc();
                    if peek == i32::from(b'{') {
                        unicode_escape = true;
                    } else {
                        self.backup(peek);
                    }
                }
                // else: skip the escaped character
            }
        }

        // Backup the f-string quotes to emit a final FSTRING_MIDDLE and add
        // the quotes to the FSTRING_END in the next tokenizer iteration.
        for _ in 0..quote_size {
            self.backup(quote);
        }
        let (s, e) = (self.start, Some(self.cur));
        self.make(token, FSTRING_MIDDLE, s, e)
    }

    /// The parenthesis opened last, and the line it is on (for
    /// `'%c' was never closed`).
    pub(crate) fn innermost_paren(&self) -> Option<(u8, i32)> {
        let l = self.level.checked_sub(1)?;
        Some((self.parenstack[l], self.parenlinenostack[l]))
    }
}

/// `_PyUnicode_ScanIdentifier`: the index of the first character that
/// cannot be in an identifier.
fn scan_identifier(chars: &[char]) -> usize {
    use crate::expr::pymethods::{is_identifier_continue, is_identifier_start};
    match chars.first() {
        Some(&c) if is_identifier_start(c) => {}
        _ => return 0,
    }
    chars[1..]
        .iter()
        .position(|&c| !is_identifier_continue(c))
        .map_or(chars.len(), |i| i + 1)
}

/// `_PyToken_OneChar`.
fn one_char(c: u8) -> i32 {
    use super::parser::*;
    match c {
        b'!' => EXCLAMATION,
        b'%' => PERCENT,
        b'&' => AMPER,
        b'(' => LPAR,
        b')' => RPAR,
        b'*' => STAR,
        b'+' => PLUS,
        b',' => COMMA,
        b'-' => MINUS,
        b'.' => DOT,
        b'/' => SLASH,
        b':' => COLON,
        b';' => SEMI,
        b'<' => LESS,
        b'=' => EQUAL,
        b'>' => GREATER,
        b'@' => AT,
        b'[' => LSQB,
        b']' => RSQB,
        b'^' => CIRCUMFLEX,
        b'{' => LBRACE,
        b'|' => VBAR,
        b'}' => RBRACE,
        b'~' => TILDE,
        _ => OP,
    }
}

/// `_PyToken_TwoChars`.
fn two_chars(c1: u8, c2: i32) -> i32 {
    use super::parser::*;
    let Ok(c2) = u8::try_from(c2) else {
        return OP;
    };
    match (c1, c2) {
        (b'!', b'=') => NOTEQUAL,
        (b'%', b'=') => PERCENTEQUAL,
        (b'&', b'=') => AMPEREQUAL,
        (b'*', b'*') => DOUBLESTAR,
        (b'*', b'=') => STAREQUAL,
        (b'+', b'=') => PLUSEQUAL,
        (b'-', b'=') => MINEQUAL,
        (b'-', b'>') => RARROW,
        (b'/', b'/') => DOUBLESLASH,
        (b'/', b'=') => SLASHEQUAL,
        (b':', b'=') => COLONEQUAL,
        (b'<', b'<') => LEFTSHIFT,
        (b'<', b'=') => LESSEQUAL,
        (b'<', b'>') => NOTEQUAL,
        (b'=', b'=') => EQEQUAL,
        (b'>', b'=') => GREATEREQUAL,
        (b'>', b'>') => RIGHTSHIFT,
        (b'@', b'=') => ATEQUAL,
        (b'^', b'=') => CIRCUMFLEXEQUAL,
        (b'|', b'=') => VBAREQUAL,
        _ => OP,
    }
}

/// `_PyToken_ThreeChars`.
fn three_chars(c1: u8, c2: i32, c3: i32) -> i32 {
    use super::parser::*;
    let (Ok(c2), Ok(c3)) = (u8::try_from(c2), u8::try_from(c3)) else {
        return OP;
    };
    match (c1, c2, c3) {
        (b'*', b'*', b'=') => DOUBLESTAREQUAL,
        (b'.', b'.', b'.') => ELLIPSIS,
        (b'/', b'/', b'=') => DOUBLESLASHEQUAL,
        (b'<', b'<', b'=') => LEFTSHIFTEQUAL,
        (b'>', b'>', b'=') => RIGHTSHIFTEQUAL,
        _ => OP,
    }
}
