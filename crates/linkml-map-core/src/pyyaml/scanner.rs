//! PyYAML's pure-Python reader and scanner (`yaml/reader.py`, `yaml/scanner.py`,
//! `yaml/error.py`, PyYAML 6.0.3), ported line for line.
//!
//! Upstream reads data files and transformation specifications with `yaml.safe_load`,
//! which is the pure-Python `SafeLoader`, so the language it accepts *and* the text of
//! every error it raises come from these modules. Function names follow the Python
//! originals; the only structural change is that tokens are an enum rather than classes.

use std::collections::VecDeque;

use indexmap::IndexMap;

use crate::pyfmt::py_repr_str;

/// Characters that end a line (`'\0\r\n\x85\u2028\u2029'`).
const BREAKZ: &[char] = &['\0', '\r', '\n', '\u{85}', '\u{2028}', '\u{2029}'];
/// `'\0 \t\r\n\x85\u2028\u2029'`.
const BLANKZ: &[char] = &[
    '\0', ' ', '\t', '\r', '\n', '\u{85}', '\u{2028}', '\u{2029}',
];
/// `'\0 \r\n\x85\u2028\u2029'` (no tab).
const SPACEZ: &[char] = &['\0', ' ', '\r', '\n', '\u{85}', '\u{2028}', '\u{2029}'];
/// `'\r\n\x85\u2028\u2029'`.
const BREAKS: &[char] = &['\r', '\n', '\u{85}', '\u{2028}', '\u{2029}'];

/// `yaml.error.Mark`: a position in the input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mark {
    /// Characters read before the mark (a byte-order mark included).
    pub index: usize,
    pub line: usize,
    pub column: usize,
}

/// Where the text being loaded came from, which decides how a [`Mark`] is printed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum YamlSource<'a> {
    /// `yaml.safe_load(text)` of a `str`: the name is `<unicode string>` and every mark
    /// shows the line it points into (`Mark.get_snippet`).
    Str,
    /// `yaml.safe_load(f)` of an open text file: the name is `f.name` (or `<file>` for a
    /// stream without one) and marks have no snippet. The reader also takes the text in
    /// 4096-character reads, so an unprintable character is only reported once the
    /// scanner reaches the read that holds it.
    Stream(&'a str),
}

impl YamlSource<'_> {
    fn name(&self) -> &str {
        match self {
            YamlSource::Str => "<unicode string>",
            YamlSource::Stream(name) => name,
        }
    }
}

/// A `yaml.YAMLError` as raised (before it is rendered with the input's name).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RawYamlError {
    /// `MarkedYAMLError` and its subclasses (`ScannerError`, `ParserError`,
    /// `ComposerError`, `ConstructorError`), boxed to keep results small.
    Marked(Box<MarkedError>),
    /// `ReaderError` for a character outside YAML's printable set.
    Reader { position: usize, character: u32 },
}

/// The fields of a `MarkedYAMLError`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkedError {
    pub class: &'static str,
    pub context: Option<String>,
    pub context_mark: Option<Mark>,
    pub problem: Option<String>,
    pub problem_mark: Option<Mark>,
}

impl RawYamlError {
    pub(crate) fn marked(
        class: &'static str,
        context: Option<&str>,
        context_mark: Option<Mark>,
        problem: impl Into<String>,
        problem_mark: Option<Mark>,
    ) -> Self {
        RawYamlError::Marked(Box::new(MarkedError {
            class,
            context: context.map(str::to_owned),
            context_mark,
            problem: Some(problem.into()),
            problem_mark,
        }))
    }

    /// The exception's class as its traceback names it (`yaml.scanner.ScannerError`, ...).
    pub fn class(&self) -> &'static str {
        match self {
            RawYamlError::Marked(m) => m.class,
            RawYamlError::Reader { .. } => "yaml.reader.ReaderError",
        }
    }

    /// `str(exc)`: `MarkedYAMLError.__str__` (or `ReaderError.__str__`), the marks
    /// printed with the input's name and, for a `str` input, their snippets.
    pub fn render(&self, source: YamlSource<'_>, text: &[char]) -> String {
        let name = source.name();
        match self {
            RawYamlError::Reader {
                position,
                character,
            } => format!(
                "unacceptable character #x{character:04x}: special characters are not allowed\n  \
                 in \"{name}\", position {position}"
            ),
            RawYamlError::Marked(m) => {
                let MarkedError {
                    context,
                    context_mark,
                    problem,
                    problem_mark,
                    ..
                } = &**m;
                let buffer = matches!(source, YamlSource::Str).then_some(text);
                let mark = |m: &Mark| render_mark(name, m, buffer);
                let mut lines = Vec::new();
                if let Some(context) = context {
                    lines.push(context.clone());
                }
                if let Some(cm) = context_mark
                    && (problem.is_none()
                        || problem_mark
                            .is_none_or(|pm| cm.line != pm.line || cm.column != pm.column))
                {
                    lines.push(mark(cm));
                }
                if let Some(problem) = problem {
                    lines.push(problem.clone());
                }
                if let Some(pm) = problem_mark {
                    lines.push(mark(pm));
                }
                lines.join("\n")
            }
        }
    }
}

/// `Mark.__str__`.
fn render_mark(name: &str, mark: &Mark, buffer: Option<&[char]>) -> String {
    let mut where_ = format!(
        "  in \"{name}\", line {}, column {}",
        mark.line + 1,
        mark.column + 1
    );
    if let Some(buffer) = buffer {
        where_.push_str(":\n");
        where_.push_str(&get_snippet(buffer, mark.index));
    }
    where_
}

/// `Mark.get_snippet(indent=4, max_length=75)` over the input text (the reader's
/// buffer is the text plus a trailing `'\0'`, which a character beyond `text` stands for).
fn get_snippet(text: &[char], pointer: usize) -> String {
    const INDENT: usize = 4;
    let at = |i: usize| text.get(i).copied().unwrap_or('\0');
    let len = text.len() + 1;
    let mut head = "";
    let mut start = pointer;
    while start > 0 && !BREAKZ.contains(&at(start - 1)) {
        start -= 1;
        // `self.pointer-start > max_length/2-1` with `max_length/2-1 == 36.5`.
        if pointer - start > 36 {
            head = " ... ";
            start += 5;
            break;
        }
    }
    let mut tail = "";
    let mut end = pointer;
    while end < len && !BREAKZ.contains(&at(end)) {
        end += 1;
        if end - pointer > 36 {
            tail = " ... ";
            end -= 5;
            break;
        }
    }
    let snippet: String = (start..end).map(at).collect();
    format!(
        "{}{head}{snippet}{tail}\n{}^",
        " ".repeat(INDENT),
        " ".repeat(INDENT + pointer - start + head.len())
    )
}

pub(crate) type YResult<T> = Result<T, RawYamlError>;

fn scanner_error(
    context: Option<&str>,
    context_mark: Option<Mark>,
    problem: String,
    mark: Mark,
) -> RawYamlError {
    RawYamlError::marked("yaml.scanner.ScannerError", context, context_mark, problem, Some(mark))
}

/// `Reader.NON_PRINTABLE` does not match `c`.
fn is_printable(c: char) -> bool {
    matches!(c,
        '\t' | '\n' | '\r' | ' '..='~' | '\u{85}' | '\u{a0}'..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..)
}

/// `yaml.reader.Reader` over a whole text.
///
/// For a `str` the whole text is checked up front; for a stream it arrives in reads of
/// 4096 characters (the first `update` takes two, as `determine_encoding` has already
/// read one), each checked when it is loaded.
pub(crate) struct Reader {
    text: Vec<char>,
    stream: bool,
    /// Characters moved into the buffer so far.
    loaded: usize,
    /// The whole text is loaded and the closing `'\0'` appended.
    eof: bool,
    pub(crate) index: usize,
    pub(crate) line: usize,
    pub(crate) column: usize,
}

const READ_SIZE: usize = 4096;

impl Reader {
    pub(crate) fn new(text: Vec<char>, source: YamlSource<'_>) -> YResult<Self> {
        let stream = matches!(source, YamlSource::Stream(_));
        let mut reader = Reader {
            text,
            stream,
            loaded: 0,
            eof: false,
            index: 0,
            line: 0,
            column: 0,
        };
        if stream {
            reader.update(1)?;
        } else {
            reader.check_printable(0, reader.text.len())?;
            reader.loaded = reader.text.len();
            reader.eof = true;
        }
        Ok(reader)
    }

    pub(crate) fn into_text(self) -> Vec<char> {
        self.text
    }

    /// `check_printable` of `text[from..to]`.
    fn check_printable(&self, from: usize, to: usize) -> YResult<()> {
        match self.text[from..to].iter().position(|&c| !is_printable(c)) {
            Some(offset) => Err(RawYamlError::Reader {
                position: from + offset,
                character: self.text[from + offset] as u32,
            }),
            None => Ok(()),
        }
    }

    /// Characters available from the pointer on, the closing `'\0'` included.
    fn remaining(&self) -> usize {
        self.loaded + usize::from(self.eof) - self.index
    }

    /// `Reader.update(length)`: load reads until `length` characters are available.
    fn update(&mut self, length: usize) -> YResult<()> {
        if self.eof {
            return Ok(());
        }
        while self.remaining() < length {
            // The first update converts what `determine_encoding` read plus one more read.
            let reads = if self.loaded == 0 { 2 } else { 1 };
            let from = self.loaded;
            let to = (from + reads * READ_SIZE).min(self.text.len());
            // `update_raw` hit the end of the file when a read came back short (or, for
            // the first update, when the file fits in the first read).
            let at_end = to == self.text.len() && (to - from < reads * READ_SIZE || to == 0);
            self.check_printable(from, to)?;
            self.loaded = to;
            if at_end {
                self.eof = true;
                break;
            }
        }
        Ok(())
    }

    fn ensure(&mut self, length: usize) -> YResult<()> {
        if self.stream && self.remaining() < length {
            self.update(length)?;
        }
        Ok(())
    }

    pub(crate) fn peek(&mut self, index: usize) -> YResult<char> {
        self.ensure(index + 1)?;
        Ok(self.at(self.index + index))
    }

    fn at(&self, i: usize) -> char {
        self.text.get(i).copied().unwrap_or('\0')
    }

    pub(crate) fn prefix(&mut self, length: usize) -> YResult<String> {
        self.ensure(length)?;
        let end = (self.index + length).min(self.text.len());
        Ok(self.text[self.index.min(end)..end].iter().collect())
    }

    pub(crate) fn forward(&mut self, length: usize) -> YResult<()> {
        self.ensure(length + 1)?;
        for _ in 0..length {
            let ch = self.at(self.index);
            self.index += 1;
            if matches!(ch, '\n' | '\u{85}' | '\u{2028}' | '\u{2029}')
                || (ch == '\r' && self.at(self.index) != '\n')
            {
                self.line += 1;
                self.column = 0;
            } else if ch != '\u{feff}' {
                self.column += 1;
            }
        }
        Ok(())
    }

    pub(crate) fn get_mark(&self) -> Mark {
        Mark {
            index: self.index,
            line: self.line,
            column: self.column,
        }
    }
}

/// `tokens.py`: what the scanner produces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TokenKind {
    Directive,
    DocumentStart,
    DocumentEnd,
    StreamStart,
    StreamEnd,
    BlockSequenceStart,
    BlockMappingStart,
    BlockEnd,
    FlowSequenceStart,
    FlowMappingStart,
    FlowSequenceEnd,
    FlowMappingEnd,
    Key,
    Value,
    BlockEntry,
    FlowEntry,
    Alias(String),
    Anchor(String),
    /// `(handle, suffix)`.
    Tag(Option<String>, String),
    Scalar {
        value: String,
        plain: bool,
        style: Option<char>,
    },
}

/// A directive's payload (`DirectiveToken.name` / `.value`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Directive {
    Yaml(u64, u64),
    Tag(String, String),
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Token {
    pub(crate) kind: TokenKind,
    pub(crate) start_mark: Mark,
    pub(crate) end_mark: Mark,
    /// Only for [`TokenKind::Directive`].
    pub(crate) directive: Option<Directive>,
}

impl Token {
    fn new(kind: TokenKind, start_mark: Mark, end_mark: Mark) -> Self {
        Token {
            kind,
            start_mark,
            end_mark,
            directive: None,
        }
    }

    /// The token class's `id`.
    pub(crate) fn id(&self) -> &'static str {
        match self.kind {
            TokenKind::Directive => "<directive>",
            TokenKind::DocumentStart => "<document start>",
            TokenKind::DocumentEnd => "<document end>",
            TokenKind::StreamStart => "<stream start>",
            TokenKind::StreamEnd => "<stream end>",
            TokenKind::BlockSequenceStart => "<block sequence start>",
            TokenKind::BlockMappingStart => "<block mapping start>",
            TokenKind::BlockEnd => "<block end>",
            TokenKind::FlowSequenceStart => "[",
            TokenKind::FlowMappingStart => "{",
            TokenKind::FlowSequenceEnd => "]",
            TokenKind::FlowMappingEnd => "}",
            TokenKind::Key => "?",
            TokenKind::Value => ":",
            TokenKind::BlockEntry => "-",
            TokenKind::FlowEntry => ",",
            TokenKind::Alias(_) => "<alias>",
            TokenKind::Anchor(_) => "<anchor>",
            TokenKind::Tag(..) => "<tag>",
            TokenKind::Scalar { .. } => "<scalar>",
        }
    }
}

/// Which token classes `check_token` asks about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum T {
    Directive,
    DocumentStart,
    DocumentEnd,
    StreamEnd,
    BlockSequenceStart,
    BlockMappingStart,
    BlockEnd,
    FlowSequenceStart,
    FlowMappingStart,
    FlowSequenceEnd,
    FlowMappingEnd,
    Key,
    Value,
    BlockEntry,
    FlowEntry,
    Alias,
    Anchor,
    Tag,
    Scalar,
}

impl TokenKind {
    fn is(&self, t: T) -> bool {
        matches!(
            (self, t),
            (TokenKind::Directive, T::Directive)
                | (TokenKind::DocumentStart, T::DocumentStart)
                | (TokenKind::DocumentEnd, T::DocumentEnd)
                | (TokenKind::StreamEnd, T::StreamEnd)
                | (TokenKind::BlockSequenceStart, T::BlockSequenceStart)
                | (TokenKind::BlockMappingStart, T::BlockMappingStart)
                | (TokenKind::BlockEnd, T::BlockEnd)
                | (TokenKind::FlowSequenceStart, T::FlowSequenceStart)
                | (TokenKind::FlowMappingStart, T::FlowMappingStart)
                | (TokenKind::FlowSequenceEnd, T::FlowSequenceEnd)
                | (TokenKind::FlowMappingEnd, T::FlowMappingEnd)
                | (TokenKind::Key, T::Key)
                | (TokenKind::Value, T::Value)
                | (TokenKind::BlockEntry, T::BlockEntry)
                | (TokenKind::FlowEntry, T::FlowEntry)
                | (TokenKind::Alias(_), T::Alias)
                | (TokenKind::Anchor(_), T::Anchor)
                | (TokenKind::Tag(..), T::Tag)
                | (TokenKind::Scalar { .. }, T::Scalar)
        )
    }
}

struct SimpleKey {
    token_number: usize,
    required: bool,
    index: usize,
    line: usize,
    column: usize,
    mark: Mark,
}

/// `yaml.scanner.Scanner`.
pub(crate) struct Scanner {
    pub(crate) reader: Reader,
    done: bool,
    flow_level: usize,
    tokens: VecDeque<Token>,
    tokens_taken: usize,
    indent: isize,
    indents: Vec<isize>,
    allow_simple_key: bool,
    possible_simple_keys: IndexMap<usize, SimpleKey>,
}

fn in_set(ch: char, set: &[char]) -> bool {
    set.contains(&ch)
}

fn is_word(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '-' || ch == '_'
}

impl Scanner {
    pub(crate) fn new(reader: Reader) -> Self {
        let mut scanner = Scanner {
            reader,
            done: false,
            flow_level: 0,
            tokens: VecDeque::new(),
            tokens_taken: 0,
            indent: -1,
            indents: Vec::new(),
            allow_simple_key: true,
            possible_simple_keys: IndexMap::new(),
        };
        // `fetch_stream_start`.
        let mark = scanner.reader.get_mark();
        scanner
            .tokens
            .push_back(Token::new(TokenKind::StreamStart, mark, mark));
        scanner
    }

    fn peek(&mut self, index: usize) -> YResult<char> {
        self.reader.peek(index)
    }

    fn forward(&mut self, length: usize) -> YResult<()> {
        self.reader.forward(length)
    }

    fn mark(&self) -> Mark {
        self.reader.get_mark()
    }

    fn fill(&mut self) -> YResult<()> {
        while self.need_more_tokens()? {
            self.fetch_more_tokens()?;
        }
        Ok(())
    }

    pub(crate) fn check_token(&mut self, choices: &[T]) -> YResult<bool> {
        self.fill()?;
        Ok(self
            .tokens
            .front()
            .is_some_and(|t| choices.is_empty() || choices.iter().any(|&c| t.kind.is(c))))
    }

    pub(crate) fn peek_token(&mut self) -> YResult<&Token> {
        self.fill()?;
        Ok(self
            .tokens
            .front()
            .expect("the scanner always ends with StreamEnd"))
    }

    pub(crate) fn get_token(&mut self) -> YResult<Token> {
        self.fill()?;
        self.tokens_taken += 1;
        Ok(self
            .tokens
            .pop_front()
            .expect("the scanner always ends with StreamEnd"))
    }

    fn need_more_tokens(&mut self) -> YResult<bool> {
        if self.done {
            return Ok(false);
        }
        if self.tokens.is_empty() {
            return Ok(true);
        }
        self.stale_possible_simple_keys()?;
        Ok(self.next_possible_simple_key() == Some(self.tokens_taken))
    }

    fn fetch_more_tokens(&mut self) -> YResult<()> {
        self.scan_to_next_token()?;
        self.stale_possible_simple_keys()?;
        self.unwind_indent(self.reader.column as isize);
        let ch = self.peek(0)?;
        if ch == '\0' {
            return self.fetch_stream_end();
        }
        if ch == '%' && self.check_directive() {
            return self.fetch_directive();
        }
        if ch == '-' && self.check_document_start()? {
            return self.fetch_document_indicator(TokenKind::DocumentStart);
        }
        if ch == '.' && self.check_document_end()? {
            return self.fetch_document_indicator(TokenKind::DocumentEnd);
        }
        match ch {
            '[' => return self.fetch_flow_collection_start(TokenKind::FlowSequenceStart),
            '{' => return self.fetch_flow_collection_start(TokenKind::FlowMappingStart),
            ']' => return self.fetch_flow_collection_end(TokenKind::FlowSequenceEnd),
            '}' => return self.fetch_flow_collection_end(TokenKind::FlowMappingEnd),
            ',' => return self.fetch_flow_entry(),
            _ => {}
        }
        if ch == '-' && self.check_block_entry()? {
            return self.fetch_block_entry();
        }
        if ch == '?' && self.check_key()? {
            return self.fetch_key();
        }
        if ch == ':' && self.check_value()? {
            return self.fetch_value();
        }
        match ch {
            '*' => return self.fetch_alias(),
            '&' => return self.fetch_anchor(),
            '!' => return self.fetch_tag(),
            '|' if self.flow_level == 0 => return self.fetch_block_scalar('|'),
            '>' if self.flow_level == 0 => return self.fetch_block_scalar('>'),
            '\'' => return self.fetch_flow_scalar('\''),
            '"' => return self.fetch_flow_scalar('"'),
            _ => {}
        }
        if self.check_plain()? {
            return self.fetch_plain();
        }
        Err(scanner_error(
            Some("while scanning for the next token"),
            None,
            format!(
                "found character {} that cannot start any token",
                py_repr_str(&ch.to_string())
            ),
            self.mark(),
        ))
    }

    fn next_possible_simple_key(&self) -> Option<usize> {
        self.possible_simple_keys
            .values()
            .map(|k| k.token_number)
            .min()
    }

    fn stale_possible_simple_keys(&mut self) -> YResult<()> {
        let levels: Vec<usize> = self.possible_simple_keys.keys().copied().collect();
        for level in levels {
            let key = &self.possible_simple_keys[&level];
            if key.line != self.reader.line || self.reader.index - key.index > 1024 {
                if key.required {
                    return Err(scanner_error(
                        Some("while scanning a simple key"),
                        Some(key.mark),
                        "could not find expected ':'".to_owned(),
                        self.mark(),
                    ));
                }
                self.possible_simple_keys.shift_remove(&level);
            }
        }
        Ok(())
    }

    fn save_possible_simple_key(&mut self) -> YResult<()> {
        let required = self.flow_level == 0 && self.indent == self.reader.column as isize;
        if self.allow_simple_key {
            self.remove_possible_simple_key()?;
            let token_number = self.tokens_taken + self.tokens.len();
            let key = SimpleKey {
                token_number,
                required,
                index: self.reader.index,
                line: self.reader.line,
                column: self.reader.column,
                mark: self.mark(),
            };
            // A `dict` assignment keeps an existing key's position; the key was just removed.
            self.possible_simple_keys.insert(self.flow_level, key);
        }
        Ok(())
    }

    fn remove_possible_simple_key(&mut self) -> YResult<()> {
        if let Some(key) = self.possible_simple_keys.get(&self.flow_level) {
            if key.required {
                return Err(scanner_error(
                    Some("while scanning a simple key"),
                    Some(key.mark),
                    "could not find expected ':'".to_owned(),
                    self.mark(),
                ));
            }
            self.possible_simple_keys.shift_remove(&self.flow_level);
        }
        Ok(())
    }

    fn unwind_indent(&mut self, column: isize) {
        if self.flow_level > 0 {
            return;
        }
        while self.indent > column {
            let mark = self.mark();
            self.indent = self.indents.pop().unwrap_or(-1);
            self.tokens
                .push_back(Token::new(TokenKind::BlockEnd, mark, mark));
        }
    }

    fn add_indent(&mut self, column: isize) -> bool {
        if self.indent < column {
            self.indents.push(self.indent);
            self.indent = column;
            return true;
        }
        false
    }

    fn fetch_stream_end(&mut self) -> YResult<()> {
        self.unwind_indent(-1);
        self.remove_possible_simple_key()?;
        self.allow_simple_key = false;
        self.possible_simple_keys.clear();
        let mark = self.mark();
        self.tokens
            .push_back(Token::new(TokenKind::StreamEnd, mark, mark));
        self.done = true;
        Ok(())
    }

    fn fetch_directive(&mut self) -> YResult<()> {
        self.unwind_indent(-1);
        self.remove_possible_simple_key()?;
        self.allow_simple_key = false;
        let token = self.scan_directive()?;
        self.tokens.push_back(token);
        Ok(())
    }

    fn fetch_document_indicator(&mut self, kind: TokenKind) -> YResult<()> {
        self.unwind_indent(-1);
        self.remove_possible_simple_key()?;
        self.allow_simple_key = false;
        let start_mark = self.mark();
        self.forward(3)?;
        let end_mark = self.mark();
        self.tokens
            .push_back(Token::new(kind, start_mark, end_mark));
        Ok(())
    }

    fn fetch_flow_collection_start(&mut self, kind: TokenKind) -> YResult<()> {
        self.save_possible_simple_key()?;
        self.flow_level = self.flow_level.wrapping_add(1);
        self.allow_simple_key = true;
        let start_mark = self.mark();
        self.forward(1)?;
        let end_mark = self.mark();
        self.tokens
            .push_back(Token::new(kind, start_mark, end_mark));
        Ok(())
    }

    fn fetch_flow_collection_end(&mut self, kind: TokenKind) -> YResult<()> {
        self.remove_possible_simple_key()?;
        // PARITY: Python's `self.flow_level -= 1` may go negative on a stray `]`/`}`;
        // a negative level is truthy, as is any non-zero level here.
        self.flow_level = self.flow_level.wrapping_sub(1);
        self.allow_simple_key = false;
        let start_mark = self.mark();
        self.forward(1)?;
        let end_mark = self.mark();
        self.tokens
            .push_back(Token::new(kind, start_mark, end_mark));
        Ok(())
    }

    fn fetch_flow_entry(&mut self) -> YResult<()> {
        self.allow_simple_key = true;
        self.remove_possible_simple_key()?;
        let start_mark = self.mark();
        self.forward(1)?;
        let end_mark = self.mark();
        self.tokens
            .push_back(Token::new(TokenKind::FlowEntry, start_mark, end_mark));
        Ok(())
    }

    fn fetch_block_entry(&mut self) -> YResult<()> {
        if self.flow_level == 0 {
            if !self.allow_simple_key {
                return Err(scanner_error(
                    None,
                    None,
                    "sequence entries are not allowed here".to_owned(),
                    self.mark(),
                ));
            }
            if self.add_indent(self.reader.column as isize) {
                let mark = self.mark();
                self.tokens
                    .push_back(Token::new(TokenKind::BlockSequenceStart, mark, mark));
            }
        }
        self.allow_simple_key = true;
        self.remove_possible_simple_key()?;
        let start_mark = self.mark();
        self.forward(1)?;
        let end_mark = self.mark();
        self.tokens
            .push_back(Token::new(TokenKind::BlockEntry, start_mark, end_mark));
        Ok(())
    }

    fn fetch_key(&mut self) -> YResult<()> {
        if self.flow_level == 0 {
            if !self.allow_simple_key {
                return Err(scanner_error(
                    None,
                    None,
                    "mapping keys are not allowed here".to_owned(),
                    self.mark(),
                ));
            }
            if self.add_indent(self.reader.column as isize) {
                let mark = self.mark();
                self.tokens
                    .push_back(Token::new(TokenKind::BlockMappingStart, mark, mark));
            }
        }
        self.allow_simple_key = self.flow_level == 0;
        self.remove_possible_simple_key()?;
        let start_mark = self.mark();
        self.forward(1)?;
        let end_mark = self.mark();
        self.tokens
            .push_back(Token::new(TokenKind::Key, start_mark, end_mark));
        Ok(())
    }

    fn fetch_value(&mut self) -> YResult<()> {
        if let Some(key) = self.possible_simple_keys.shift_remove(&self.flow_level) {
            let at = key.token_number - self.tokens_taken;
            self.tokens
                .insert(at, Token::new(TokenKind::Key, key.mark, key.mark));
            if self.flow_level == 0 && self.add_indent(key.column as isize) {
                self.tokens.insert(
                    at,
                    Token::new(TokenKind::BlockMappingStart, key.mark, key.mark),
                );
            }
            self.allow_simple_key = false;
        } else {
            if self.flow_level == 0 && !self.allow_simple_key {
                return Err(scanner_error(
                    None,
                    None,
                    "mapping values are not allowed here".to_owned(),
                    self.mark(),
                ));
            }
            if self.flow_level == 0 && self.add_indent(self.reader.column as isize) {
                let mark = self.mark();
                self.tokens
                    .push_back(Token::new(TokenKind::BlockMappingStart, mark, mark));
            }
            self.allow_simple_key = self.flow_level == 0;
            self.remove_possible_simple_key()?;
        }
        let start_mark = self.mark();
        self.forward(1)?;
        let end_mark = self.mark();
        self.tokens
            .push_back(Token::new(TokenKind::Value, start_mark, end_mark));
        Ok(())
    }

    fn fetch_alias(&mut self) -> YResult<()> {
        self.save_possible_simple_key()?;
        self.allow_simple_key = false;
        let token = self.scan_anchor(true)?;
        self.tokens.push_back(token);
        Ok(())
    }

    fn fetch_anchor(&mut self) -> YResult<()> {
        self.save_possible_simple_key()?;
        self.allow_simple_key = false;
        let token = self.scan_anchor(false)?;
        self.tokens.push_back(token);
        Ok(())
    }

    fn fetch_tag(&mut self) -> YResult<()> {
        self.save_possible_simple_key()?;
        self.allow_simple_key = false;
        let token = self.scan_tag()?;
        self.tokens.push_back(token);
        Ok(())
    }

    fn fetch_block_scalar(&mut self, style: char) -> YResult<()> {
        self.allow_simple_key = true;
        self.remove_possible_simple_key()?;
        let token = self.scan_block_scalar(style)?;
        self.tokens.push_back(token);
        Ok(())
    }

    fn fetch_flow_scalar(&mut self, style: char) -> YResult<()> {
        self.save_possible_simple_key()?;
        self.allow_simple_key = false;
        let token = self.scan_flow_scalar(style)?;
        self.tokens.push_back(token);
        Ok(())
    }

    fn fetch_plain(&mut self) -> YResult<()> {
        self.save_possible_simple_key()?;
        self.allow_simple_key = false;
        let token = self.scan_plain()?;
        self.tokens.push_back(token);
        Ok(())
    }

    fn check_directive(&self) -> bool {
        self.reader.column == 0
    }

    fn check_document_start(&mut self) -> YResult<bool> {
        Ok(self.reader.column == 0
            && self.reader.prefix(3)? == "---"
            && in_set(self.peek(3)?, BLANKZ))
    }

    fn check_document_end(&mut self) -> YResult<bool> {
        Ok(self.reader.column == 0
            && self.reader.prefix(3)? == "..."
            && in_set(self.peek(3)?, BLANKZ))
    }

    fn check_block_entry(&mut self) -> YResult<bool> {
        Ok(in_set(self.peek(1)?, BLANKZ))
    }

    fn check_key(&mut self) -> YResult<bool> {
        Ok(self.flow_level > 0 || in_set(self.peek(1)?, BLANKZ))
    }

    fn check_value(&mut self) -> YResult<bool> {
        Ok(self.flow_level > 0 || in_set(self.peek(1)?, BLANKZ))
    }

    fn check_plain(&mut self) -> YResult<bool> {
        let ch = self.peek(0)?;
        const INDICATORS: &str = "\0 \t\r\n\u{85}\u{2028}\u{2029}-?:,[]{}#&*!|>'\"%@`";
        Ok(!INDICATORS.contains(ch)
            || (!in_set(self.peek(1)?, BLANKZ)
                && (ch == '-' || (self.flow_level == 0 && (ch == '?' || ch == ':')))))
    }

    fn scan_to_next_token(&mut self) -> YResult<()> {
        if self.reader.index == 0 && self.peek(0)? == '\u{feff}' {
            self.forward(1)?;
        }
        let mut found = false;
        while !found {
            while self.peek(0)? == ' ' {
                self.forward(1)?;
            }
            if self.peek(0)? == '#' {
                while !in_set(self.peek(0)?, BREAKZ) {
                    self.forward(1)?;
                }
            }
            if !self.scan_line_break()?.is_empty() {
                if self.flow_level == 0 {
                    self.allow_simple_key = true;
                }
            } else {
                found = true;
            }
        }
        Ok(())
    }

    fn directive_error(&self, start_mark: Mark, problem: String) -> RawYamlError {
        scanner_error(
            Some("while scanning a directive"),
            Some(start_mark),
            problem,
            self.mark(),
        )
    }

    fn scan_directive(&mut self) -> YResult<Token> {
        let start_mark = self.mark();
        self.forward(1)?;
        let name = self.scan_directive_name(start_mark)?;
        let end_mark;
        let directive = if name == "YAML" {
            let (major, minor) = self.scan_yaml_directive_value(start_mark)?;
            end_mark = self.mark();
            Directive::Yaml(major, minor)
        } else if name == "TAG" {
            let (handle, prefix) = self.scan_tag_directive_value(start_mark)?;
            end_mark = self.mark();
            Directive::Tag(handle, prefix)
        } else {
            end_mark = self.mark();
            while !in_set(self.peek(0)?, BREAKZ) {
                self.forward(1)?;
            }
            Directive::Other
        };
        self.scan_directive_ignored_line(start_mark)?;
        Ok(Token {
            kind: TokenKind::Directive,
            start_mark,
            end_mark,
            directive: Some(directive),
        })
    }

    fn scan_directive_name(&mut self, start_mark: Mark) -> YResult<String> {
        let mut length = 0;
        let mut ch = self.peek(length)?;
        while is_word(ch) {
            length += 1;
            ch = self.peek(length)?;
        }
        if length == 0 {
            return Err(self.directive_error(
                start_mark,
                format!(
                    "expected alphabetic or numeric character, but found {}",
                    py_repr_str(&ch.to_string())
                ),
            ));
        }
        let value = self.reader.prefix(length)?;
        self.forward(length)?;
        let ch = self.peek(0)?;
        if !in_set(ch, SPACEZ) {
            return Err(self.directive_error(
                start_mark,
                format!(
                    "expected alphabetic or numeric character, but found {}",
                    py_repr_str(&ch.to_string())
                ),
            ));
        }
        Ok(value)
    }

    fn scan_yaml_directive_value(&mut self, start_mark: Mark) -> YResult<(u64, u64)> {
        while self.peek(0)? == ' ' {
            self.forward(1)?;
        }
        let major = self.scan_yaml_directive_number(start_mark)?;
        if self.peek(0)? != '.' {
            let ch = self.peek(0)?;
            return Err(self.directive_error(
                start_mark,
                format!(
                    "expected a digit or '.', but found {}",
                    py_repr_str(&ch.to_string())
                ),
            ));
        }
        self.forward(1)?;
        let minor = self.scan_yaml_directive_number(start_mark)?;
        let ch = self.peek(0)?;
        if !in_set(ch, SPACEZ) {
            return Err(self.directive_error(
                start_mark,
                format!(
                    "expected a digit or ' ', but found {}",
                    py_repr_str(&ch.to_string())
                ),
            ));
        }
        Ok((major, minor))
    }

    fn scan_yaml_directive_number(&mut self, start_mark: Mark) -> YResult<u64> {
        let ch = self.peek(0)?;
        if !ch.is_ascii_digit() {
            return Err(self.directive_error(
                start_mark,
                format!(
                    "expected a digit, but found {}",
                    py_repr_str(&ch.to_string())
                ),
            ));
        }
        let mut length = 0;
        while self.peek(length)?.is_ascii_digit() {
            length += 1;
        }
        let digits = self.reader.prefix(length)?;
        // An absurdly long version number saturates (Python's `int` would not); only
        // `major != 1` is ever looked at.
        let value = digits.parse::<u64>().unwrap_or(u64::MAX);
        self.forward(length)?;
        Ok(value)
    }

    fn scan_tag_directive_value(&mut self, start_mark: Mark) -> YResult<(String, String)> {
        while self.peek(0)? == ' ' {
            self.forward(1)?;
        }
        let handle = self.scan_tag_directive_handle(start_mark)?;
        while self.peek(0)? == ' ' {
            self.forward(1)?;
        }
        let prefix = self.scan_tag_directive_prefix(start_mark)?;
        Ok((handle, prefix))
    }

    fn scan_tag_directive_handle(&mut self, start_mark: Mark) -> YResult<String> {
        let value = self.scan_tag_handle("directive", start_mark)?;
        let ch = self.peek(0)?;
        if ch != ' ' {
            return Err(self.directive_error(
                start_mark,
                format!("expected ' ', but found {}", py_repr_str(&ch.to_string())),
            ));
        }
        Ok(value)
    }

    fn scan_tag_directive_prefix(&mut self, start_mark: Mark) -> YResult<String> {
        let value = self.scan_tag_uri("directive", start_mark)?;
        let ch = self.peek(0)?;
        if !in_set(ch, SPACEZ) {
            return Err(self.directive_error(
                start_mark,
                format!("expected ' ', but found {}", py_repr_str(&ch.to_string())),
            ));
        }
        Ok(value)
    }

    fn scan_directive_ignored_line(&mut self, start_mark: Mark) -> YResult<()> {
        while self.peek(0)? == ' ' {
            self.forward(1)?;
        }
        if self.peek(0)? == '#' {
            while !in_set(self.peek(0)?, BREAKZ) {
                self.forward(1)?;
            }
        }
        let ch = self.peek(0)?;
        if !in_set(ch, BREAKZ) {
            return Err(self.directive_error(
                start_mark,
                format!(
                    "expected a comment or a line break, but found {}",
                    py_repr_str(&ch.to_string())
                ),
            ));
        }
        self.scan_line_break()?;
        Ok(())
    }

    fn scan_anchor(&mut self, alias: bool) -> YResult<Token> {
        let start_mark = self.mark();
        let name = if alias { "alias" } else { "anchor" };
        self.forward(1)?;
        let mut length = 0;
        let mut ch = self.peek(length)?;
        while is_word(ch) {
            length += 1;
            ch = self.peek(length)?;
        }
        let error = |this: &Self, ch: char| {
            scanner_error(
                Some(&format!("while scanning an {name}")),
                Some(start_mark),
                format!(
                    "expected alphabetic or numeric character, but found {}",
                    py_repr_str(&ch.to_string())
                ),
                this.mark(),
            )
        };
        if length == 0 {
            return Err(error(self, ch));
        }
        let value = self.reader.prefix(length)?;
        self.forward(length)?;
        let ch = self.peek(0)?;
        if !"\0 \t\r\n\u{85}\u{2028}\u{2029}?:,]}%@`".contains(ch) {
            return Err(error(self, ch));
        }
        let end_mark = self.mark();
        let kind = if alias {
            TokenKind::Alias(value)
        } else {
            TokenKind::Anchor(value)
        };
        Ok(Token::new(kind, start_mark, end_mark))
    }

    fn scan_tag(&mut self) -> YResult<Token> {
        let start_mark = self.mark();
        let mut ch = self.peek(1)?;
        let handle;
        let suffix;
        if ch == '<' {
            handle = None;
            self.forward(2)?;
            suffix = self.scan_tag_uri("tag", start_mark)?;
            if self.peek(0)? != '>' {
                let ch = self.peek(0)?;
                return Err(scanner_error(
                    Some("while parsing a tag"),
                    Some(start_mark),
                    format!("expected '>', but found {}", py_repr_str(&ch.to_string())),
                    self.mark(),
                ));
            }
            self.forward(1)?;
        } else if in_set(ch, BLANKZ) {
            handle = None;
            suffix = "!".to_owned();
            self.forward(1)?;
        } else {
            let mut length = 1;
            let mut use_handle = false;
            while !in_set(ch, SPACEZ) {
                if ch == '!' {
                    use_handle = true;
                    break;
                }
                length += 1;
                ch = self.peek(length)?;
            }
            if use_handle {
                handle = Some(self.scan_tag_handle("tag", start_mark)?);
            } else {
                handle = Some("!".to_owned());
                self.forward(1)?;
            }
            suffix = self.scan_tag_uri("tag", start_mark)?;
        }
        let ch = self.peek(0)?;
        if !in_set(ch, SPACEZ) {
            return Err(scanner_error(
                Some("while scanning a tag"),
                Some(start_mark),
                format!("expected ' ', but found {}", py_repr_str(&ch.to_string())),
                self.mark(),
            ));
        }
        let end_mark = self.mark();
        Ok(Token::new(
            TokenKind::Tag(handle, suffix),
            start_mark,
            end_mark,
        ))
    }

    fn scan_block_scalar(&mut self, style: char) -> YResult<Token> {
        let folded = style == '>';
        let mut chunks = String::new();
        let start_mark = self.mark();
        self.forward(1)?;
        let (chomping, increment) = self.scan_block_scalar_indicators(start_mark)?;
        self.scan_block_scalar_ignored_line(start_mark)?;
        let min_indent = (self.indent + 1).max(1) as usize;
        let (mut breaks, mut end_mark, indent) = match increment {
            None => {
                let (breaks, max_indent, end_mark) = self.scan_block_scalar_indentation()?;
                (breaks, end_mark, min_indent.max(max_indent))
            }
            Some(increment) => {
                let indent = min_indent + increment - 1;
                let (breaks, end_mark) = self.scan_block_scalar_breaks(indent)?;
                (breaks, end_mark, indent)
            }
        };
        let mut line_break = String::new();
        while self.reader.column == indent && self.peek(0)? != '\0' {
            chunks.extend(breaks.iter().map(String::as_str));
            let leading_non_space = !matches!(self.peek(0)?, ' ' | '\t');
            let mut length = 0;
            while !in_set(self.peek(length)?, BREAKZ) {
                length += 1;
            }
            chunks.push_str(&self.reader.prefix(length)?);
            self.forward(length)?;
            line_break = self.scan_line_break()?;
            (breaks, end_mark) = self.scan_block_scalar_breaks(indent)?;
            if self.reader.column == indent && self.peek(0)? != '\0' {
                if folded
                    && line_break == "\n"
                    && leading_non_space
                    && !matches!(self.peek(0)?, ' ' | '\t')
                {
                    if breaks.is_empty() {
                        chunks.push(' ');
                    }
                } else {
                    chunks.push_str(&line_break);
                }
            } else {
                break;
            }
        }
        if chomping != Some(false) {
            chunks.push_str(&line_break);
        }
        if chomping == Some(true) {
            chunks.extend(breaks.iter().map(String::as_str));
        }
        Ok(Token::new(
            TokenKind::Scalar {
                value: chunks,
                plain: false,
                style: Some(style),
            },
            start_mark,
            end_mark,
        ))
    }

    fn block_scalar_error(&self, start_mark: Mark, problem: String) -> RawYamlError {
        scanner_error(
            Some("while scanning a block scalar"),
            Some(start_mark),
            problem,
            self.mark(),
        )
    }

    fn scan_block_scalar_indicators(
        &mut self,
        start_mark: Mark,
    ) -> YResult<(Option<bool>, Option<usize>)> {
        let mut chomping = None;
        let mut increment = None;
        let mut ch = self.peek(0)?;
        let zero = |this: &Self| {
            this.block_scalar_error(
                start_mark,
                "expected indentation indicator in the range 1-9, but found 0".to_owned(),
            )
        };
        if ch == '+' || ch == '-' {
            chomping = Some(ch == '+');
            self.forward(1)?;
            ch = self.peek(0)?;
            if ch.is_ascii_digit() {
                let n = ch as usize - '0' as usize;
                if n == 0 {
                    return Err(zero(self));
                }
                increment = Some(n);
                self.forward(1)?;
            }
        } else if ch.is_ascii_digit() {
            let n = ch as usize - '0' as usize;
            if n == 0 {
                return Err(zero(self));
            }
            increment = Some(n);
            self.forward(1)?;
            ch = self.peek(0)?;
            if ch == '+' || ch == '-' {
                chomping = Some(ch == '+');
                self.forward(1)?;
            }
        }
        let ch = self.peek(0)?;
        if !in_set(ch, SPACEZ) {
            return Err(self.block_scalar_error(
                start_mark,
                format!(
                    "expected chomping or indentation indicators, but found {}",
                    py_repr_str(&ch.to_string())
                ),
            ));
        }
        Ok((chomping, increment))
    }

    fn scan_block_scalar_ignored_line(&mut self, start_mark: Mark) -> YResult<()> {
        while self.peek(0)? == ' ' {
            self.forward(1)?;
        }
        if self.peek(0)? == '#' {
            while !in_set(self.peek(0)?, BREAKZ) {
                self.forward(1)?;
            }
        }
        let ch = self.peek(0)?;
        if !in_set(ch, BREAKZ) {
            return Err(self.block_scalar_error(
                start_mark,
                format!(
                    "expected a comment or a line break, but found {}",
                    py_repr_str(&ch.to_string())
                ),
            ));
        }
        self.scan_line_break()?;
        Ok(())
    }

    fn scan_block_scalar_indentation(&mut self) -> YResult<(Vec<String>, usize, Mark)> {
        let mut chunks = Vec::new();
        let mut max_indent = 0;
        let mut end_mark = self.mark();
        while matches!(
            self.peek(0)?,
            ' ' | '\r' | '\n' | '\u{85}' | '\u{2028}' | '\u{2029}'
        ) {
            if self.peek(0)? != ' ' {
                chunks.push(self.scan_line_break()?);
                end_mark = self.mark();
            } else {
                self.forward(1)?;
                if self.reader.column > max_indent {
                    max_indent = self.reader.column;
                }
            }
        }
        Ok((chunks, max_indent, end_mark))
    }

    fn scan_block_scalar_breaks(&mut self, indent: usize) -> YResult<(Vec<String>, Mark)> {
        let mut chunks = Vec::new();
        let mut end_mark = self.mark();
        while self.reader.column < indent && self.peek(0)? == ' ' {
            self.forward(1)?;
        }
        while in_set(self.peek(0)?, BREAKS) {
            chunks.push(self.scan_line_break()?);
            end_mark = self.mark();
            while self.reader.column < indent && self.peek(0)? == ' ' {
                self.forward(1)?;
            }
        }
        Ok((chunks, end_mark))
    }

    fn scan_flow_scalar(&mut self, style: char) -> YResult<Token> {
        let double = style == '"';
        let mut chunks = String::new();
        let start_mark = self.mark();
        let quote = self.peek(0)?;
        self.forward(1)?;
        self.scan_flow_scalar_non_spaces(double, start_mark, &mut chunks)?;
        while self.peek(0)? != quote {
            self.scan_flow_scalar_spaces(double, start_mark, &mut chunks)?;
            self.scan_flow_scalar_non_spaces(double, start_mark, &mut chunks)?;
        }
        self.forward(1)?;
        let end_mark = self.mark();
        Ok(Token::new(
            TokenKind::Scalar {
                value: chunks,
                plain: false,
                style: Some(style),
            },
            start_mark,
            end_mark,
        ))
    }

    fn scan_flow_scalar_non_spaces(
        &mut self,
        double: bool,
        start_mark: Mark,
        chunks: &mut String,
    ) -> YResult<()> {
        loop {
            let mut length = 0;
            while !"'\"\\\0 \t\r\n\u{85}\u{2028}\u{2029}".contains(self.peek(length)?) {
                length += 1;
            }
            if length > 0 {
                chunks.push_str(&self.reader.prefix(length)?);
                self.forward(length)?;
            }
            let ch = self.peek(0)?;
            if !double && ch == '\'' && self.peek(1)? == '\'' {
                chunks.push('\'');
                self.forward(2)?;
            } else if (double && ch == '\'') || (!double && (ch == '"' || ch == '\\')) {
                chunks.push(ch);
                self.forward(1)?;
            } else if double && ch == '\\' {
                self.forward(1)?;
                let ch = self.peek(0)?;
                if let Some(replacement) = escape_replacement(ch) {
                    chunks.push(replacement);
                    self.forward(1)?;
                } else if let Some(length) = escape_code_length(ch) {
                    self.forward(1)?;
                    for k in 0..length {
                        let c = self.peek(k)?;
                        if !c.is_ascii_hexdigit() {
                            return Err(scanner_error(
                                Some("while scanning a double-quoted scalar"),
                                Some(start_mark),
                                format!(
                                    "expected escape sequence of {length} hexadecimal numbers, but found {}",
                                    py_repr_str(&c.to_string())
                                ),
                                self.mark(),
                            ));
                        }
                    }
                    let digits = self.reader.prefix(length)?;
                    let code = u32::from_str_radix(&digits, 16).unwrap_or(u32::MAX);
                    // PARITY: Python's `chr(code)` raises `ValueError` beyond U+10FFFF and
                    // makes a lone surrogate below it, which a Rust string cannot hold
                    // (it becomes U+FFFD here).
                    let c = match char::from_u32(code) {
                        Some(c) => c,
                        None if code <= 0x10_ffff => '\u{fffd}',
                        None => {
                            return Err(RawYamlError::Marked(Box::new(MarkedError {
                                class: "ValueError",
                                context: None,
                                context_mark: None,
                                problem: Some("chr() arg not in range(0x110000)".to_owned()),
                                problem_mark: None,
                            })));
                        }
                    };
                    chunks.push(c);
                    self.forward(length)?;
                } else if in_set(ch, BREAKS) {
                    self.scan_line_break()?;
                    for b in self.scan_flow_scalar_breaks(start_mark)? {
                        chunks.push_str(&b);
                    }
                } else {
                    return Err(scanner_error(
                        Some("while scanning a double-quoted scalar"),
                        Some(start_mark),
                        format!(
                            "found unknown escape character {}",
                            py_repr_str(&ch.to_string())
                        ),
                        self.mark(),
                    ));
                }
            } else {
                return Ok(());
            }
        }
    }

    fn scan_flow_scalar_spaces(
        &mut self,
        _double: bool,
        start_mark: Mark,
        chunks: &mut String,
    ) -> YResult<()> {
        let mut length = 0;
        while matches!(self.peek(length)?, ' ' | '\t') {
            length += 1;
        }
        let whitespaces = self.reader.prefix(length)?;
        self.forward(length)?;
        let ch = self.peek(0)?;
        if ch == '\0' {
            return Err(scanner_error(
                Some("while scanning a quoted scalar"),
                Some(start_mark),
                "found unexpected end of stream".to_owned(),
                self.mark(),
            ));
        } else if in_set(ch, BREAKS) {
            let line_break = self.scan_line_break()?;
            let breaks = self.scan_flow_scalar_breaks(start_mark)?;
            if line_break != "\n" {
                chunks.push_str(&line_break);
            } else if breaks.is_empty() {
                chunks.push(' ');
            }
            for b in breaks {
                chunks.push_str(&b);
            }
        } else {
            chunks.push_str(&whitespaces);
        }
        Ok(())
    }

    fn scan_flow_scalar_breaks(&mut self, start_mark: Mark) -> YResult<Vec<String>> {
        let mut chunks = Vec::new();
        loop {
            let prefix = self.reader.prefix(3)?;
            if (prefix == "---" || prefix == "...") && in_set(self.peek(3)?, BLANKZ) {
                return Err(scanner_error(
                    Some("while scanning a quoted scalar"),
                    Some(start_mark),
                    "found unexpected document separator".to_owned(),
                    self.mark(),
                ));
            }
            while matches!(self.peek(0)?, ' ' | '\t') {
                self.forward(1)?;
            }
            if in_set(self.peek(0)?, BREAKS) {
                chunks.push(self.scan_line_break()?);
            } else {
                return Ok(chunks);
            }
        }
    }

    fn scan_plain(&mut self) -> YResult<Token> {
        let mut chunks = String::new();
        let start_mark = self.mark();
        let mut end_mark = start_mark;
        let indent = self.indent + 1;
        let mut spaces: Option<Vec<String>> = Some(Vec::new());
        loop {
            let mut length = 0;
            if self.peek(0)? == '#' {
                break;
            }
            loop {
                let ch = self.peek(length)?;
                if in_set(ch, BLANKZ)
                    || (ch == ':' && {
                        let next = self.peek(length + 1)?;
                        in_set(next, BLANKZ) || (self.flow_level > 0 && ",[]{}".contains(next))
                    })
                    || (self.flow_level > 0 && ",?[]{}".contains(ch))
                {
                    break;
                }
                length += 1;
            }
            if length == 0 {
                break;
            }
            self.allow_simple_key = false;
            for s in spaces.take().unwrap_or_default() {
                chunks.push_str(&s);
            }
            chunks.push_str(&self.reader.prefix(length)?);
            self.forward(length)?;
            end_mark = self.mark();
            spaces = self.scan_plain_spaces()?;
            match &spaces {
                Some(s) if !s.is_empty() => {}
                _ => break,
            }
            if self.peek(0)? == '#'
                || (self.flow_level == 0 && (self.reader.column as isize) < indent)
            {
                break;
            }
        }
        Ok(Token::new(
            TokenKind::Scalar {
                value: chunks,
                plain: true,
                style: None,
            },
            start_mark,
            end_mark,
        ))
    }

    /// `scan_plain_spaces`; `None` is Python's bare `return` (a document separator).
    fn scan_plain_spaces(&mut self) -> YResult<Option<Vec<String>>> {
        let mut chunks = Vec::new();
        let mut length = 0;
        while self.peek(length)? == ' ' {
            length += 1;
        }
        let whitespaces = self.reader.prefix(length)?;
        self.forward(length)?;
        let ch = self.peek(0)?;
        if in_set(ch, BREAKS) {
            let line_break = self.scan_line_break()?;
            self.allow_simple_key = true;
            let prefix = self.reader.prefix(3)?;
            if (prefix == "---" || prefix == "...") && in_set(self.peek(3)?, BLANKZ) {
                return Ok(None);
            }
            let mut breaks = Vec::new();
            while matches!(
                self.peek(0)?,
                ' ' | '\r' | '\n' | '\u{85}' | '\u{2028}' | '\u{2029}'
            ) {
                if self.peek(0)? == ' ' {
                    self.forward(1)?;
                } else {
                    breaks.push(self.scan_line_break()?);
                    let prefix = self.reader.prefix(3)?;
                    if (prefix == "---" || prefix == "...") && in_set(self.peek(3)?, BLANKZ) {
                        return Ok(None);
                    }
                }
            }
            if line_break != "\n" {
                chunks.push(line_break);
            } else if breaks.is_empty() {
                chunks.push(" ".to_owned());
            }
            chunks.extend(breaks);
        } else if !whitespaces.is_empty() {
            chunks.push(whitespaces);
        }
        Ok(Some(chunks))
    }

    fn scan_tag_handle(&mut self, name: &str, start_mark: Mark) -> YResult<String> {
        let ch = self.peek(0)?;
        let error = |this: &Self, ch: char| {
            scanner_error(
                Some(&format!("while scanning a {name}")),
                Some(start_mark),
                format!("expected '!', but found {}", py_repr_str(&ch.to_string())),
                this.mark(),
            )
        };
        if ch != '!' {
            return Err(error(self, ch));
        }
        let mut length = 1;
        let mut ch = self.peek(length)?;
        if ch != ' ' {
            while is_word(ch) {
                length += 1;
                ch = self.peek(length)?;
            }
            if ch != '!' {
                self.forward(length)?;
                return Err(error(self, ch));
            }
            length += 1;
        }
        let value = self.reader.prefix(length)?;
        self.forward(length)?;
        Ok(value)
    }

    fn scan_tag_uri(&mut self, name: &str, start_mark: Mark) -> YResult<String> {
        let mut chunks = String::new();
        let mut any = false;
        let mut length = 0;
        let mut ch = self.peek(length)?;
        while ch.is_ascii_alphanumeric() || "-;/?:@&=+$,_.!~*'()[]%".contains(ch) {
            if ch == '%' {
                chunks.push_str(&self.reader.prefix(length)?);
                self.forward(length)?;
                length = 0;
                chunks.push_str(&self.scan_uri_escapes(name, start_mark)?);
                any = true;
            } else {
                length += 1;
            }
            ch = self.peek(length)?;
        }
        if length > 0 {
            chunks.push_str(&self.reader.prefix(length)?);
            self.forward(length)?;
            any = true;
        }
        if !any {
            return Err(scanner_error(
                Some(&format!("while parsing a {name}")),
                Some(start_mark),
                format!("expected URI, but found {}", py_repr_str(&ch.to_string())),
                self.mark(),
            ));
        }
        Ok(chunks)
    }

    fn scan_uri_escapes(&mut self, name: &str, start_mark: Mark) -> YResult<String> {
        let mut codes = Vec::new();
        let mark = self.mark();
        while self.peek(0)? == '%' {
            self.forward(1)?;
            for k in 0..2 {
                let c = self.peek(k)?;
                if !c.is_ascii_hexdigit() {
                    return Err(scanner_error(
                        Some(&format!("while scanning a {name}")),
                        Some(start_mark),
                        format!(
                            "expected URI escape sequence of 2 hexadecimal numbers, but found {}",
                            py_repr_str(&c.to_string())
                        ),
                        self.mark(),
                    ));
                }
            }
            let digits = self.reader.prefix(2)?;
            codes.push(u8::from_str_radix(&digits, 16).unwrap_or(0));
            self.forward(2)?;
        }
        match std::str::from_utf8(&codes) {
            Ok(s) => Ok(s.to_owned()),
            Err(e) => Err(scanner_error(
                Some(&format!("while scanning a {name}")),
                Some(start_mark),
                utf8_decode_error(&codes, &e),
                mark,
            )),
        }
    }

    fn scan_line_break(&mut self) -> YResult<String> {
        let ch = self.peek(0)?;
        if matches!(ch, '\r' | '\n' | '\u{85}') {
            if self.reader.prefix(2)? == "\r\n" {
                self.forward(2)?;
            } else {
                self.forward(1)?;
            }
            return Ok("\n".to_owned());
        } else if matches!(ch, '\u{2028}' | '\u{2029}') {
            self.forward(1)?;
            return Ok(ch.to_string());
        }
        Ok(String::new())
    }
}

fn escape_replacement(ch: char) -> Option<char> {
    Some(match ch {
        '0' => '\0',
        'a' => '\x07',
        'b' => '\x08',
        't' | '\t' => '\t',
        'n' => '\n',
        'v' => '\x0b',
        'f' => '\x0c',
        'r' => '\r',
        'e' => '\x1b',
        ' ' => ' ',
        '"' => '"',
        '\\' => '\\',
        '/' => '/',
        'N' => '\u{85}',
        '_' => '\u{a0}',
        'L' => '\u{2028}',
        'P' => '\u{2029}',
        _ => return None,
    })
}

fn escape_code_length(ch: char) -> Option<usize> {
    match ch {
        'x' => Some(2),
        'u' => Some(4),
        'U' => Some(8),
        _ => None,
    }
}

/// `str(UnicodeDecodeError)` for `bytes(codes).decode('utf-8')`.
fn utf8_decode_error(bytes: &[u8], e: &std::str::Utf8Error) -> String {
    let start = e.valid_up_to();
    let (end, reason) = match e.error_len() {
        Some(n) => {
            // CPython reports an invalid lead byte as one byte, and a lead byte whose
            // continuation is wrong as the bytes before the bad one.
            let lead = bytes[start];
            if n == 1 && !(0xc2..=0xf4).contains(&lead) {
                (start + 1, "invalid start byte")
            } else {
                (start + n, "invalid continuation byte")
            }
        }
        None => (bytes.len(), "unexpected end of data"),
    };
    if end - start == 1 {
        format!(
            "'utf-8' codec can't decode byte 0x{:02x} in position {start}: {reason}",
            bytes[start]
        )
    } else {
        format!(
            "'utf-8' codec can't decode bytes in position {start}-{}: {reason}",
            end - 1
        )
    }
}
