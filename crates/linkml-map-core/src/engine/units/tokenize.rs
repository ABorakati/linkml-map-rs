//! CPython 3.12's `tokenize.tokenize` (the frozen upstream's interpreter, 3.12.3),
//! as pint's `pint_eval.plain_tokenizer` calls it on a unit expression.
//!
//! `tokenize` runs CPython's C tokenizer (`Parser/tokenizer.c` in CPython
//! 3.12.3, upstream's interpreter) in its "extra tokens" mode, so this
//! follows that file: the indentation stack, the
//! bracket level, names (every byte from 128 up is a name character, unchecked
//! in this mode), numbers with their underscores and prefixes, strings and
//! their prefixes, comments, line continuations, operators (an unknown ASCII
//! character is an `OP` of its own), and each error with the message and
//! `(line, offset)` that `tokenize` puts in its `TokenError` (or the
//! `IndentationError` / `TabError` it lets through). The source is the
//! expression's UTF-8, read line by line, with the newline the tokenizer adds
//! after a last line that has none.
//!
//! pint only looks at `OP`, `NUMBER` and `NAME` tokens (pint 0.25.3 skips an
//! `OP` it does not know), so the other token kinds are kept only as far as
//! they decide where those start and end.
//!
//! An f-string's replacement field is tokenized by a sub-mode of the lexer
//! this module does not follow in full: [`tokenize`] reports
//! [`TokError::Unsupported`] for an f-string with a replacement field or a
//! format specification, and for a coding cookie (which would make `tokenize`
//! decode the bytes with another codec).

use crate::pyfmt::py_repr_str;

/// The token kinds pint distinguishes (`tokenize`'s type numbers, for the
/// `TokenInfo` repr in pint's "unopened parentheses" error).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    EndMarker,
    Name,
    Number,
    String,
    Newline,
    Indent,
    Dedent,
    Op,
    FStringEnd,
    Comment,
    Nl,
}

impl Kind {
    fn number(self) -> u32 {
        match self {
            Kind::EndMarker => 0,
            Kind::Name => 1,
            Kind::Number => 2,
            Kind::String => 3,
            Kind::Newline => 4,
            Kind::Indent => 5,
            Kind::Dedent => 6,
            Kind::Op => 55,
            // Python 3.12's numbers (3.13 renumbered these three to 61-63).
            Kind::FStringEnd => 63,
            Kind::Comment => 64,
            Kind::Nl => 65,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Kind::EndMarker => "ENDMARKER",
            Kind::Name => "NAME",
            Kind::Number => "NUMBER",
            Kind::String => "STRING",
            Kind::Newline => "NEWLINE",
            Kind::Indent => "INDENT",
            Kind::Dedent => "DEDENT",
            Kind::Op => "OP",
            Kind::FStringEnd => "FSTRING_END",
            Kind::Comment => "COMMENT",
            Kind::Nl => "NL",
        }
    }
}

/// One `TokenInfo`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Token {
    pub kind: Kind,
    pub text: String,
    pub start: (usize, usize),
    pub end: (usize, usize),
    pub line: String,
}

impl Token {
    /// `repr(TokenInfo)`.
    pub fn repr(&self) -> String {
        format!(
            "TokenInfo(type={} ({}), string={}, start=({}, {}), end=({}, {}), line={})",
            self.kind.number(),
            self.kind.name(),
            py_repr_str(&self.text),
            self.start.0,
            self.start.1,
            self.end.0,
            self.end.1,
            py_repr_str(&self.line)
        )
    }
}

/// Why `tokenize` stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TokError {
    /// A raised exception: its class and `str()`.
    Raised(&'static str, String),
    /// Input this module does not follow (see the module documentation).
    Unsupported,
}

fn token_error(msg: &str, line: usize, offset: usize) -> TokError {
    TokError::Raised(
        "TokenError",
        format!("({}, ({line}, {offset}))", py_repr_str(msg)),
    )
}

const EOF: i32 = -1;

/// What ends a token: a token, or an error to raise.
enum Step {
    Token(Kind, usize, usize),
    /// `tok->done = E_EOF`: "unexpected EOF in multi-line statement".
    Eof,
    /// `tok->done = E_LINECONT`.
    LineCont,
    /// `tok->done = E_DEDENT` (`IndentationError`).
    Dedent,
    /// `tok->done = E_TABSPACE` (`TabError`).
    TabSpace,
    /// `_PyTokenizer_syntaxerror`: the message, reported at the current
    /// position.
    Syntax(String),
    /// `_PyTokenizer_syntaxerror` at a given (line, character offset).
    SyntaxAt(String, usize, usize),
    /// A token ending in the first byte of a UTF-8 sequence: the byte and its
    /// position in the token.
    Decode(u8, usize),
    Unsupported,
}

struct Lexer<'a> {
    src: &'a [u8],
    /// Start of each line in `src` (the source with the implicit newline).
    line_starts: Vec<usize>,
    implicit_newline: bool,
    /// Bytes the tokenizer has read so far (`tok->inp`).
    inp: usize,
    /// Start of the buffer (`tok->buf`): reset when a line is read while no
    /// token is in progress.
    buf: usize,
    cur: usize,
    /// Start of the current line (`tok->line_start`).
    line_start: usize,
    /// `tok->lineno`.
    lineno: usize,
    start: Option<usize>,
    atbol: bool,
    level: usize,
    indstack: Vec<usize>,
    altindstack: Vec<usize>,
    pendin: i32,
    blankline: bool,
    comment_newline: bool,
    /// Set once the end of input has been read.
    eof: bool,
    /// A null byte was read on this line.
    null_line: Option<usize>,
    /// `first_lineno` / `multi_line_start` of the string being read.
    first_lineno: usize,
    multi_line_start: usize,
}

impl<'a> Lexer<'a> {
    fn new(src: &'a [u8], implicit_newline: bool) -> Self {
        let mut line_starts = vec![0];
        for (i, &b) in src.iter().enumerate() {
            if b == b'\n' && i + 1 < src.len() {
                line_starts.push(i + 1);
            }
        }
        Self {
            src,
            line_starts,
            implicit_newline,
            inp: 0,
            buf: 0,
            cur: 0,
            line_start: 0,
            lineno: 0,
            start: None,
            atbol: true,
            level: 0,
            indstack: vec![0],
            altindstack: vec![0],
            pendin: 0,
            blankline: false,
            comment_newline: false,
            eof: false,
            null_line: None,
            first_lineno: 0,
            multi_line_start: 0,
        }
    }

    /// `tok_nextc`: the next byte, reading the next line when the buffer is
    /// used up.
    fn nextc(&mut self) -> i32 {
        loop {
            if self.cur < self.inp {
                let c = self.src[self.cur];
                self.cur += 1;
                return i32::from(c);
            }
            // `tok_underflow`: with no token in progress the buffer starts
            // afresh.
            if self.start.is_none() {
                self.buf = self.inp;
            }
            if self.eof || self.inp >= self.src.len() {
                self.eof = true;
                return EOF;
            }
            // Read the next line.
            let end = self.src[self.inp..]
                .iter()
                .position(|&b| b == b'\n')
                .map_or(self.src.len(), |p| self.inp + p + 1);
            self.line_start = self.inp;
            self.lineno += 1;
            if self.src[self.inp..end].contains(&0) {
                self.null_line = Some(self.lineno);
                self.eof = true;
                return EOF;
            }
            self.inp = end;
        }
    }

    fn backup(&mut self, c: i32) {
        if c != EOF {
            self.cur -= 1;
        }
    }

    /// Characters from `from` to `to` (byte offsets).
    fn chars(&self, from: usize, to: usize) -> usize {
        String::from_utf8_lossy(&self.src[from..to]).chars().count()
    }

    fn col_of(&self, pos: usize) -> (usize, usize) {
        let line = match self.line_starts.binary_search(&pos) {
            Ok(i) => i,
            Err(i) => i - 1,
        };
        (line + 1, self.chars(self.line_starts[line], pos))
    }

    fn line_text(&self, lineno: usize) -> String {
        let start = self.line_starts[lineno - 1];
        let mut end = self
            .line_starts
            .get(lineno)
            .copied()
            .unwrap_or(self.src.len());
        if self.implicit_newline && end == self.src.len() {
            end -= 1;
        }
        String::from_utf8_lossy(&self.src[start..end]).into_owned()
    }

    fn syntax(&self, msg: impl Into<String>) -> Step {
        Step::Syntax(msg.into())
    }

    fn continuation_line(&mut self) -> Result<i32, Step> {
        let mut c = self.nextc();
        if c == i32::from(b'\r') {
            c = self.nextc();
        }
        if c != i32::from(b'\n') {
            return Err(Step::LineCont);
        }
        c = self.nextc();
        if c == EOF {
            self.cur = self.inp;
            return Err(Step::Eof);
        }
        self.backup(c);
        Ok(c)
    }

    fn decimal_tail(&mut self) -> Result<i32, Step> {
        loop {
            let mut c;
            loop {
                c = self.nextc();
                if !is_digit(c) {
                    break;
                }
            }
            if c != i32::from(b'_') {
                return Ok(c);
            }
            c = self.nextc();
            if !is_digit(c) {
                self.backup(c);
                return Err(self.syntax("invalid decimal literal"));
            }
        }
    }

    fn next_token(&mut self) -> Step {
        {
            self.start = None;
            self.blankline = false;
            if self.atbol {
                self.atbol = false;
                let (mut col, mut altcol, mut cont_line_col) = (0usize, 0usize, 0usize);
                let mut c;
                loop {
                    c = self.nextc();
                    match c {
                        0x20 => {
                            col += 1;
                            altcol += 1;
                        }
                        0x09 => {
                            col = (col / 8 + 1) * 8;
                            altcol += 1;
                        }
                        0x0c => {
                            col = 0;
                            altcol = 0;
                        }
                        0x5c => {
                            if cont_line_col == 0 {
                                cont_line_col = col;
                            }
                            if let Err(step) = self.continuation_line() {
                                return step;
                            }
                        }
                        _ => break,
                    }
                }
                self.backup(c);
                if c == i32::from(b'#') || c == i32::from(b'\n') || c == i32::from(b'\r') {
                    self.blankline = true;
                }
                if !self.blankline && self.level == 0 {
                    if cont_line_col != 0 {
                        col = cont_line_col;
                        altcol = cont_line_col;
                    }
                    let top = *self.indstack.last().unwrap_or(&0);
                    let alt_top = *self.altindstack.last().unwrap_or(&0);
                    if col == top {
                        if altcol != alt_top {
                            return Step::TabSpace;
                        }
                    } else if col > top {
                        if self.indstack.len() >= 100 {
                            return Step::Syntax("too many levels of indentation".into());
                        }
                        if altcol <= alt_top {
                            return Step::TabSpace;
                        }
                        self.pendin += 1;
                        self.indstack.push(col);
                        self.altindstack.push(altcol);
                    } else {
                        while self.indstack.len() > 1 && col < *self.indstack.last().unwrap_or(&0) {
                            self.pendin -= 1;
                            self.indstack.pop();
                            self.altindstack.pop();
                        }
                        if col != *self.indstack.last().unwrap_or(&0) {
                            return Step::Dedent;
                        }
                        if altcol != *self.altindstack.last().unwrap_or(&0) {
                            return Step::TabSpace;
                        }
                    }
                }
            }

            self.start = Some(self.cur);
            if self.pendin != 0 {
                if self.pendin < 0 {
                    self.pendin += 1;
                    return Step::Token(Kind::Dedent, self.cur, self.cur);
                }
                self.pendin -= 1;
                return Step::Token(Kind::Indent, self.line_start, self.cur);
            }

            let c = self.nextc();
            self.backup(c);

            'again: loop {
                self.start = None;
                let mut c;
                loop {
                    c = self.nextc();
                    if !(c == 0x20 || c == 0x09 || c == 0x0c) {
                        break;
                    }
                }
                let start = if c == EOF { self.cur } else { self.cur - 1 };
                self.start = Some(start);

                if c == i32::from(b'#') {
                    while c != EOF && c != i32::from(b'\n') && c != i32::from(b'\r') {
                        c = self.nextc();
                    }
                    self.backup(c);
                    self.comment_newline = self.blankline;
                    return Step::Token(Kind::Comment, start, self.cur);
                }

                if c == EOF {
                    if self.level > 0 || self.null_line.is_some() {
                        return Step::Eof;
                    }
                    return Step::Token(Kind::EndMarker, self.cur, self.cur);
                }

                if is_potential_identifier_start(c) {
                    let (mut saw_b, mut saw_r, mut saw_u, mut saw_f) = (false, false, false, false);
                    loop {
                        let ch = c as u8;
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
                                return self.fstring(start, c);
                            }
                            return self.string(start, c);
                        }
                    }
                    while is_potential_identifier_char(c) {
                        c = self.nextc();
                    }
                    self.backup(c);
                    return Step::Token(Kind::Name, start, self.cur);
                }

                if c == i32::from(b'\r') {
                    c = self.nextc();
                }

                if c == i32::from(b'\n') {
                    self.atbol = true;
                    if self.blankline || self.level > 0 {
                        self.comment_newline = false;
                        return Step::Token(Kind::Nl, start, self.cur);
                    }
                    if self.comment_newline {
                        self.comment_newline = false;
                        return Step::Token(Kind::Nl, start, self.cur);
                    }
                    return Step::Token(Kind::Newline, start, self.cur);
                }

                if c == i32::from(b'.') {
                    c = self.nextc();
                    if is_digit(c) {
                        return self.fraction(start, c);
                    } else if c == i32::from(b'.') {
                        c = self.nextc();
                        if c == i32::from(b'.') {
                            return Step::Token(Kind::Op, start, self.cur);
                        }
                        self.backup(c);
                        self.backup(i32::from(b'.'));
                    } else {
                        self.backup(c);
                    }
                    return Step::Token(Kind::Op, start, self.cur);
                }

                if is_digit(c) {
                    return self.number(start, c);
                }

                if c == i32::from(b'"') || c == i32::from(b'\'') {
                    return self.string(start, c);
                }

                if c == i32::from(b'\\') {
                    if let Err(step) = self.continuation_line() {
                        return step;
                    }
                    continue 'again;
                }

                // Two- and three-character operators.
                {
                    let c2 = self.nextc();
                    if two_chars(c, c2) {
                        let c3 = self.nextc();
                        if !three_chars(c, c2, c3) {
                            self.backup(c3);
                        }
                        return Step::Token(Kind::Op, start, self.cur);
                    }
                    self.backup(c2);
                }

                match c as u8 {
                    b'(' | b'[' | b'{' => {
                        if self.level >= 200 {
                            return self.syntax("too many nested parentheses");
                        }
                        self.level += 1;
                    }
                    b')' | b']' | b'}' => {
                        self.level = self.level.saturating_sub(1);
                    }
                    _ => {}
                }

                // `Py_UNICODE_ISPRINTABLE` of the byte.
                if !((0x20..0x7f).contains(&c) || ((0xa1..=0xff).contains(&c) && c != 0xad)) {
                    return self.syntax(format!("invalid non-printable character U+{c:04X}"));
                }
                if c >= 0x80 {
                    // Only after a `\r`: the token holds the first byte of a
                    // character, which `tokenize` cannot decode.
                    return Step::Decode(c as u8, self.cur - start - 1);
                }
                return Step::Token(Kind::Op, start, self.cur);
            }
        }
    }

    fn number(&mut self, start: usize, first: i32) -> Step {
        let mut c = first;
        if c == i32::from(b'0') {
            c = self.nextc();
            if c == i32::from(b'x') || c == i32::from(b'X') {
                c = self.nextc();
                loop {
                    if c == i32::from(b'_') {
                        c = self.nextc();
                    }
                    if !is_xdigit(c) {
                        self.backup(c);
                        return self.syntax("invalid hexadecimal literal");
                    }
                    loop {
                        c = self.nextc();
                        if !is_xdigit(c) {
                            break;
                        }
                    }
                    if c != i32::from(b'_') {
                        break;
                    }
                }
            } else if c == i32::from(b'o') || c == i32::from(b'O') {
                c = self.nextc();
                loop {
                    if c == i32::from(b'_') {
                        c = self.nextc();
                    }
                    if !(i32::from(b'0')..i32::from(b'8')).contains(&c) {
                        if is_digit(c) {
                            return self.syntax(format!(
                                "invalid digit '{}' in octal literal",
                                c as u8 as char
                            ));
                        }
                        self.backup(c);
                        return self.syntax("invalid octal literal");
                    }
                    loop {
                        c = self.nextc();
                        if !(i32::from(b'0')..i32::from(b'8')).contains(&c) {
                            break;
                        }
                    }
                    if c != i32::from(b'_') {
                        break;
                    }
                }
                if is_digit(c) {
                    return self.syntax(format!(
                        "invalid digit '{}' in octal literal",
                        c as u8 as char
                    ));
                }
            } else if c == i32::from(b'b') || c == i32::from(b'B') {
                c = self.nextc();
                loop {
                    if c == i32::from(b'_') {
                        c = self.nextc();
                    }
                    if c != i32::from(b'0') && c != i32::from(b'1') {
                        if is_digit(c) {
                            return self.syntax(format!(
                                "invalid digit '{}' in binary literal",
                                c as u8 as char
                            ));
                        }
                        self.backup(c);
                        return self.syntax("invalid binary literal");
                    }
                    loop {
                        c = self.nextc();
                        if c != i32::from(b'0') && c != i32::from(b'1') {
                            break;
                        }
                    }
                    if c != i32::from(b'_') {
                        break;
                    }
                }
                if is_digit(c) {
                    return self.syntax(format!(
                        "invalid digit '{}' in binary literal",
                        c as u8 as char
                    ));
                }
            } else {
                loop {
                    if c == i32::from(b'_') {
                        c = self.nextc();
                        if !is_digit(c) {
                            self.backup(c);
                            return self.syntax("invalid decimal literal");
                        }
                    }
                    if c != i32::from(b'0') {
                        break;
                    }
                    c = self.nextc();
                }
                if is_digit(c) {
                    c = match self.decimal_tail() {
                        Ok(c) => c,
                        Err(step) => return step,
                    };
                }
                if c == i32::from(b'.') {
                    c = self.nextc();
                    return self.fraction(start, c);
                } else if c == i32::from(b'e') || c == i32::from(b'E') {
                    return self.exponent(start, c);
                } else if c == i32::from(b'j') || c == i32::from(b'J') {
                    self.nextc();
                    let c = self.nextc();
                    self.backup(c);
                    return Step::Token(Kind::Number, start, self.cur);
                }
            }
            self.backup(c);
            return Step::Token(Kind::Number, start, self.cur);
        }
        c = match self.decimal_tail() {
            Ok(c) => c,
            Err(step) => return step,
        };
        if c == i32::from(b'.') {
            c = self.nextc();
            return self.fraction(start, c);
        }
        self.after_fraction(start, c)
    }

    /// After the `.` of a number, `c` the next character.
    fn fraction(&mut self, start: usize, mut c: i32) -> Step {
        if is_digit(c) {
            c = match self.decimal_tail() {
                Ok(c) => c,
                Err(step) => return step,
            };
        }
        self.after_fraction(start, c)
    }

    fn after_fraction(&mut self, start: usize, c: i32) -> Step {
        if c == i32::from(b'e') || c == i32::from(b'E') {
            return self.exponent(start, c);
        }
        self.imaginary_or_end(start, c)
    }

    fn exponent(&mut self, start: usize, e: i32) -> Step {
        let mut c = self.nextc();
        if c == i32::from(b'+') || c == i32::from(b'-') {
            c = self.nextc();
            if !is_digit(c) {
                self.backup(c);
                return self.syntax("invalid decimal literal");
            }
        } else if !is_digit(c) {
            self.backup(c);
            self.backup(e);
            return Step::Token(Kind::Number, start, self.cur);
        }
        c = match self.decimal_tail() {
            Ok(c) => c,
            Err(step) => return step,
        };
        self.imaginary_or_end(start, c)
    }

    fn imaginary_or_end(&mut self, start: usize, c: i32) -> Step {
        if c == i32::from(b'j') || c == i32::from(b'J') {
            let c = self.nextc();
            self.backup(c);
            return Step::Token(Kind::Number, start, self.cur);
        }
        self.backup(c);
        Step::Token(Kind::Number, start, self.cur)
    }

    fn string(&mut self, start: usize, quote: i32) -> Step {
        self.first_lineno = self.lineno;
        self.multi_line_start = self.line_start;
        let mut quote_size = 1;
        let mut end_quote_size = 0;
        let mut c = self.nextc();
        if c == quote {
            c = self.nextc();
            if c == quote {
                quote_size = 3;
            } else {
                end_quote_size = 1;
            }
        }
        if c != quote {
            self.backup(c);
        }
        while end_quote_size != quote_size {
            c = self.nextc();
            if c == EOF || (quote_size == 1 && c == i32::from(b'\n')) {
                if self.null_line.is_some() {
                    return Step::Eof;
                }
                let detected = self.lineno;
                self.cur = start + 1;
                let line = self.first_lineno;
                let offset = self.chars(self.multi_line_start, self.cur);
                // PARITY: Python 3.12 has no "; perhaps you escaped the end
                // quote?" hint (3.13 added it).
                let msg = if quote_size == 3 {
                    "EOF in multi-line string".to_string()
                } else {
                    format!("unterminated string literal (detected at line {detected})")
                };
                return Step::SyntaxAt(msg, line, offset);
            }
            if c == quote {
                end_quote_size += 1;
            } else {
                end_quote_size = 0;
                if c == i32::from(b'\\') {
                    c = self.nextc();
                    if c == i32::from(b'\r') {
                        self.nextc();
                    }
                }
            }
        }
        Step::Token(Kind::String, start, self.cur)
    }

    /// An f-string without replacement fields: `FSTRING_START`, then its text
    /// and `FSTRING_END`, which pint skips. A replacement field (or `{{` / `}}`
    /// handling beyond literal text) is [`Step::Unsupported`].
    fn fstring(&mut self, start: usize, quote: i32) -> Step {
        let mut quote_size = 1;
        let mut c = self.nextc();
        if c == quote {
            let c2 = self.nextc();
            if c2 == quote {
                quote_size = 3;
            } else {
                self.backup(c2);
                self.backup(c);
            }
        } else {
            self.backup(c);
        }
        self.first_lineno = self.lineno;
        self.multi_line_start = self.line_start;
        let raw = self.src[start..self.cur]
            .iter()
            .any(|&b| b == b'r' || b == b'R');
        let mut end_quote_size = 0;
        while end_quote_size != quote_size {
            c = self.nextc();
            if c == EOF || (quote_size == 1 && c == i32::from(b'\n')) {
                let detected = self.lineno;
                let offset = self.chars(self.multi_line_start, start + 1);
                let msg = if quote_size == 3 {
                    format!(
                        "unterminated triple-quoted f-string literal (detected at line {detected})"
                    )
                } else {
                    format!("unterminated f-string literal (detected at line {detected})")
                };
                return Step::SyntaxAt(msg, self.first_lineno, offset);
            }
            if c == quote {
                end_quote_size += 1;
                continue;
            }
            end_quote_size = 0;
            if c == i32::from(b'{') || c == i32::from(b'}') {
                let n = self.nextc();
                if n == c {
                    // `{{` and `}}` are literal braces.
                    continue;
                }
                self.backup(n);
                if c == i32::from(b'{') {
                    // A replacement field.
                    return Step::Unsupported;
                }
                return self.syntax("f-string: single '}' is not allowed");
            }
            if c == i32::from(b'\\') {
                let n = self.nextc();
                if n == i32::from(b'{') || n == i32::from(b'}') {
                    // The brace is read again, as a brace.
                    self.backup(n);
                } else if n == i32::from(b'N') && !raw {
                    // `\N{name}` is literal text.
                    let open = self.nextc();
                    if open != i32::from(b'{') {
                        self.backup(open);
                        continue;
                    }
                    loop {
                        let k = self.nextc();
                        if k == i32::from(b'}') {
                            break;
                        }
                        if k == EOF || k == i32::from(b'\n') || k == quote {
                            return Step::Unsupported;
                        }
                    }
                }
            }
        }
        // FSTRING_START, FSTRING_MIDDLE and FSTRING_END are all skipped by
        // pint: one opaque token stands for them.
        Step::Token(Kind::FStringEnd, start, self.cur)
    }
}

fn is_digit(c: i32) -> bool {
    (i32::from(b'0')..=i32::from(b'9')).contains(&c)
}

fn is_xdigit(c: i32) -> bool {
    is_digit(c)
        || (i32::from(b'a')..=i32::from(b'f')).contains(&c)
        || (i32::from(b'A')..=i32::from(b'F')).contains(&c)
}

fn is_potential_identifier_start(c: i32) -> bool {
    (i32::from(b'a')..=i32::from(b'z')).contains(&c)
        || (i32::from(b'A')..=i32::from(b'Z')).contains(&c)
        || c == i32::from(b'_')
        || c >= 128
}

fn is_potential_identifier_char(c: i32) -> bool {
    is_potential_identifier_start(c) || is_digit(c)
}

/// `_PyToken_TwoChars` names a token for the pair. `<>` is one (`NOTEQUAL`,
/// as CPython 3.12 tokenizes it; 3.13 dropped it and yields `<` and `>`), so
/// `m<>g` is three tokens for pint, and pint ignores the operator.
fn two_chars(c1: i32, c2: i32) -> bool {
    if c1 < 0 || c2 < 0 {
        return false;
    }
    matches!(
        (c1 as u8, c2 as u8),
        (b'!', b'=')
            | (b'%', b'=')
            | (b'&', b'=')
            | (b'*', b'*')
            | (b'*', b'=')
            | (b'+', b'=')
            | (b'-', b'=')
            | (b'-', b'>')
            | (b'/', b'/')
            | (b'/', b'=')
            | (b':', b'=')
            | (b'<', b'<')
            | (b'<', b'=')
            | (b'<', b'>')
            | (b'=', b'=')
            | (b'>', b'=')
            | (b'>', b'>')
            | (b'@', b'=')
            | (b'^', b'=')
            | (b'|', b'=')
    )
}

/// `_PyToken_ThreeChars` names a token for the triple.
fn three_chars(c1: i32, c2: i32, c3: i32) -> bool {
    if c3 < 0 {
        return false;
    }
    matches!(
        (c1 as u8, c2 as u8, c3 as u8),
        (b'*', b'*', b'=')
            | (b'.', b'.', b'.')
            | (b'/', b'/', b'=')
            | (b'<', b'<', b'=')
            | (b'>', b'>', b'=')
    )
}

/// Whether `line` holds a coding cookie (`tokenize.cookie_re`).
fn has_cookie(line: &str) -> bool {
    let trimmed = line.trim_start_matches([' ', '\t', '\x0c']);
    let Some(comment) = trimmed.strip_prefix('#') else {
        return false;
    };
    let mut rest = comment;
    while let Some(i) = rest.find("coding") {
        let after = &rest[i + 6..];
        if let Some(tail) = after.strip_prefix([':', '=']) {
            let tail = tail.trim_start_matches([' ', '\t']);
            if tail
                .chars()
                .next()
                .is_some_and(|c| c == '-' || c == '.' || c.is_alphanumeric() || c == '_')
            {
                return true;
            }
        }
        rest = &rest[i + 6..];
    }
    false
}

/// `list(tokenize.tokenize(BytesIO(text.encode("utf-8")).readline))` without
/// the `ENCODING` token.
///
/// # Errors
/// The exception `tokenize` raises, or [`TokError::Unsupported`].
pub(super) fn tokenize(text: &str) -> Result<Vec<Token>, TokError> {
    // `detect_encoding`: a UTF-8 BOM is dropped; a coding cookie on one of the
    // first two lines changes the codec.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.split_inclusive('\n');
    if let Some(first) = lines.next() {
        if has_cookie(first) {
            return Err(TokError::Unsupported);
        }
        let blank = first
            .trim_start_matches([' ', '\t', '\x0c'])
            .chars()
            .next()
            .is_none_or(|c| matches!(c, '#' | '\r' | '\n'));
        if blank && lines.next().is_some_and(has_cookie) {
            return Err(TokError::Unsupported);
        }
    }
    let mut src = text.as_bytes().to_vec();
    let implicit_newline = !src.is_empty() && !src.ends_with(b"\n");
    if implicit_newline {
        src.push(b'\n');
    }
    let mut lx = Lexer::new(&src, implicit_newline);
    let mut out: Vec<Token> = Vec::new();
    loop {
        let step = lx.next_token();
        match step {
            Step::Token(kind, from, to) => {
                if kind == Kind::EndMarker {
                    let line = lx.lineno + 1;
                    out.push(Token {
                        kind,
                        text: String::new(),
                        start: (line, 0),
                        end: (line, 0),
                        line: String::new(),
                    });
                    return Ok(out);
                }
                let (start, end) = (lx.col_of(from), lx.col_of(to));
                let mut tok_text = String::from_utf8_lossy(&src[from..to]).into_owned();
                let lineno = lx.lineno.max(1);
                let mut end = end;
                let line_no = if kind == Kind::String {
                    lx.first_lineno
                } else {
                    lineno
                };
                let line = if kind == Kind::Dedent && lx.eof {
                    String::new()
                } else {
                    lx.line_text(line_no.max(1))
                };
                let mut start = start;
                match kind {
                    Kind::Newline => {
                        if implicit_newline && to == src.len() {
                            tok_text = String::new();
                        } else if src.get(from) == Some(&b'\r') {
                            tok_text = "\r\n".into();
                        } else {
                            tok_text = "\n".into();
                        }
                        end = (start.0, start.1 + 1);
                        if src.get(from) == Some(&b'\r') {
                            end = (start.0, lx.chars(lx.line_starts[start.0 - 1], to));
                        }
                    }
                    Kind::Nl => {
                        if implicit_newline && to == src.len() {
                            tok_text = String::new();
                        }
                    }
                    Kind::Dedent if lx.eof => {
                        start = (lx.lineno + 1, 0);
                        end = start;
                    }
                    _ => {}
                }
                out.push(Token {
                    kind,
                    text: tok_text,
                    start,
                    end,
                    line,
                });
            }
            Step::Eof => {
                if let Some(line) = lx.null_line {
                    return Err(token_error(
                        "source code cannot contain null bytes",
                        line,
                        0,
                    ));
                }
                let offset = lx.inp - lx.buf;
                return Err(token_error(
                    "unexpected EOF in multi-line statement",
                    lx.lineno.max(1),
                    offset,
                ));
            }
            Step::LineCont => {
                let offset = lx.chars(lx.buf, lx.inp);
                return Err(token_error(
                    "unexpected character after line continuation character",
                    lx.lineno,
                    offset,
                ));
            }
            Step::Dedent => {
                return Err(TokError::Raised(
                    "IndentationError",
                    format!(
                        "unindent does not match any outer indentation level (<string>, line {})",
                        lx.lineno
                    ),
                ));
            }
            Step::TabSpace => {
                return Err(TokError::Raised(
                    "TabError",
                    format!(
                        "inconsistent use of tabs and spaces in indentation (<string>, line {})",
                        lx.lineno
                    ),
                ));
            }
            Step::Syntax(msg) => {
                let offset = lx.chars(lx.line_start, lx.cur);
                return Err(token_error(&msg, lx.lineno, offset));
            }
            Step::SyntaxAt(msg, line, offset) => return Err(token_error(&msg, line, offset)),
            Step::Decode(byte, position) => {
                return Err(TokError::Raised(
                    "UnicodeDecodeError",
                    format!(
                        "'utf-8' codec can't decode byte 0x{byte:02x} in position {position}: \
                         unexpected end of data"
                    ),
                ));
            }
            Step::Unsupported => return Err(TokError::Unsupported),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// CPython 3.12 tokenizes `<>` as one operator (`NOTEQUAL`), where 3.13
    /// yields `<` and `>`: pint then skips it, so `m<>g` reads as `m g`
    /// (`pint_0_25_3_expressions_fail_as_upstream`).
    #[test]
    fn angle_brackets_are_one_operator_as_in_3_12() {
        let ops = |text: &str| -> Vec<String> {
            tokenize(text)
                .unwrap()
                .into_iter()
                .filter(|t| t.kind == Kind::Op)
                .map(|t| t.text)
                .collect()
        };
        assert_eq!(ops("m<>g"), ["<>"]);
        assert_eq!(ops("m <> g"), ["<>"]);
        assert_eq!(ops("m<>=g"), ["<>", "="]);
        assert_eq!(ops("a<>>b"), ["<>", ">"]);
        assert_eq!(ops("a< >b"), ["<", ">"]);
    }
}
