//! The parser's state machine: `CSVStateMachineCache::Insert` (`state_machine/csv_state_machine_cache.cpp`)
//! for the options `read_csv_auto` runs with here: strict mode, a one-byte delimiter, no unquoted escapes.

/// `CSVState` (`csv_state.hpp`), in DuckDB's order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum State {
    Standard,
    Delimiter,
    DelimiterFirstByte,
    DelimiterSecondByte,
    DelimiterThirdByte,
    RecordSeparator,
    CarriageReturn,
    Quoted,
    Unquoted,
    Escape,
    Invalid,
    NotSet,
    QuotedNewLine,
    EmptySpace,
    Comment,
    StandardNewline,
    UnquotedEscape,
    EscapedReturn,
    MaybeQuoted,
}

const STATES: usize = 19;

const ALL: [State; STATES] = [
    State::Standard,
    State::Delimiter,
    State::DelimiterFirstByte,
    State::DelimiterSecondByte,
    State::DelimiterThirdByte,
    State::RecordSeparator,
    State::CarriageReturn,
    State::Quoted,
    State::Unquoted,
    State::Escape,
    State::Invalid,
    State::NotSet,
    State::QuotedNewLine,
    State::EmptySpace,
    State::Comment,
    State::StandardNewline,
    State::UnquotedEscape,
    State::EscapedReturn,
    State::MaybeQuoted,
];

/// `NewLineIdentifier`, as `CSVSniffer::DetectNewLineDelimiter` finds it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum NewLine {
    /// `\n`
    SingleN,
    /// `\r`
    SingleR,
    /// `\r\n`
    CarryOn,
}

impl NewLine {
    /// `CSVOption::FormatValueInternal`.
    pub(crate) fn text(self) -> &'static str {
        match self {
            Self::SingleN => "\\n",
            Self::SingleR => "\\r",
            Self::CarryOn => "\\r\\n",
        }
    }
}

/// `CSVStateMachineOptions` without `strict_mode` (always on): a NUL quote, escape or comment means none.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Dialect {
    pub(crate) delimiter: u8,
    pub(crate) quote: u8,
    pub(crate) escape: u8,
    pub(crate) comment: u8,
    pub(crate) new_line: NewLine,
}

/// `StateMachine`: the transition table and the bytes each skipping loop of `BaseScanner::Process` may pass.
pub(super) struct Machine {
    pub(super) dialect: Dialect,
    table: Box<[[State; STATES]; 256]>,
    pub(super) skip_standard: [bool; 256],
    pub(super) skip_quoted: [bool; 256],
    pub(super) skip_comment: [bool; 256],
}

impl Machine {
    /// `CSVStateMachineCache::Insert` with `strict_mode = true`; the sections keep upstream's numbering.
    #[allow(clippy::too_many_lines)] // one block per state, as upstream
    pub(super) fn new(dialect: Dialect) -> Self {
        use State as S;
        let Dialect {
            delimiter: delim,
            quote,
            escape,
            comment,
            new_line,
        } = dialect;
        let carry_on = new_line == NewLine::CarryOn;
        let mut t = Box::new([[S::Standard; STATES]; 256]);
        let mut set = |byte: u8, from: S, to: S| t[usize::from(byte)][from as usize] = to;
        for (i, &state) in ALL.iter().enumerate() {
            let default = match state {
                S::MaybeQuoted | S::Quoted | S::QuotedNewLine | S::Escape => S::Quoted,
                S::Unquoted | S::CarriageReturn => S::Invalid,
                S::Comment => S::Comment,
                _ => S::Standard,
            };
            for byte in 0..=255u8 {
                set(byte, ALL[i], default);
            }
        }
        // the state after a record separator's `\r`: `\r\n` ends the line, a bare `\r` does not
        let after_cr = if carry_on {
            S::CarriageReturn
        } else {
            S::RecordSeparator
        };
        // 1) Standard/Invalid
        for state in [S::Standard, S::Invalid, S::StandardNewline] {
            set(delim, state, S::Delimiter);
            match new_line {
                NewLine::CarryOn => {
                    set(b'\r', state, S::CarriageReturn);
                    let lf = if state == S::StandardNewline {
                        S::Standard
                    } else {
                        S::Invalid
                    };
                    set(b'\n', state, lf);
                }
                NewLine::SingleN => {
                    set(b'\n', state, S::RecordSeparator);
                    set(b'\r', state, S::Invalid);
                }
                NewLine::SingleR => {
                    set(b'\r', state, S::RecordSeparator);
                    set(b'\n', state, S::Invalid);
                }
            }
            if comment != 0 {
                set(comment, state, S::Comment);
            }
        }
        // 2) Field separator
        if quote != 0 {
            set(quote, S::Delimiter, S::Quoted);
        }
        if delim != b' ' {
            set(b' ', S::Delimiter, S::EmptySpace);
        }
        for state in [
            S::Delimiter,
            S::DelimiterFirstByte,
            S::DelimiterSecondByte,
            S::DelimiterThirdByte,
        ] {
            set(delim, state, S::Delimiter);
            set(b'\n', state, S::RecordSeparator);
            set(b'\r', state, after_cr);
            if comment != 0 {
                set(comment, S::Delimiter, S::Comment);
            }
        }
        // 3) Record separator
        set(delim, S::RecordSeparator, S::Delimiter);
        set(b'\n', S::RecordSeparator, S::RecordSeparator);
        set(b'\r', S::RecordSeparator, after_cr);
        if quote != 0 {
            set(quote, S::RecordSeparator, S::Quoted);
        }
        if delim != b' ' {
            set(b' ', S::RecordSeparator, S::EmptySpace);
        }
        if comment != 0 {
            set(comment, S::RecordSeparator, S::Comment);
        }
        match new_line {
            NewLine::CarryOn | NewLine::SingleR => set(b'\n', S::RecordSeparator, S::Invalid),
            NewLine::SingleN => set(b'\r', S::RecordSeparator, S::Invalid),
        }
        // 4) Carriage return
        set(b'\n', S::CarriageReturn, S::RecordSeparator);
        set(b'\r', S::CarriageReturn, S::Invalid);
        if quote != 0 {
            set(quote, S::CarriageReturn, S::Quoted);
        }
        if delim != b' ' {
            set(b' ', S::CarriageReturn, S::EmptySpace);
        }
        if comment != 0 {
            set(comment, S::CarriageReturn, S::Comment);
        }
        // 5) Quoted (a NUL quote sets byte 0, as upstream; no state reaches it)
        set(quote, S::Quoted, S::Unquoted);
        set(b'\n', S::Quoted, S::QuotedNewLine);
        set(b'\r', S::Quoted, S::QuotedNewLine);
        if quote != escape && escape != 0 {
            set(escape, S::Quoted, S::Escape);
        }
        // 6) Unquoted
        set(b'\n', S::Unquoted, S::RecordSeparator);
        set(b'\r', S::Unquoted, after_cr);
        set(delim, S::Unquoted, S::Delimiter);
        if quote == escape {
            set(quote, S::Unquoted, S::Quoted);
        }
        match new_line {
            NewLine::CarryOn | NewLine::SingleR => set(b'\n', S::Unquoted, S::Invalid),
            NewLine::SingleN => set(b'\r', S::Unquoted, S::Invalid),
        }
        if comment != 0 {
            set(comment, S::Unquoted, S::Comment);
        }
        if delim != b' ' && quote != b' ' && escape != b' ' && comment != b' ' {
            set(b' ', S::Unquoted, S::Unquoted);
        }
        // 8) Not set
        set(delim, S::NotSet, S::Delimiter);
        set(b'\n', S::NotSet, S::RecordSeparator);
        set(b'\r', S::NotSet, after_cr);
        if quote != 0 {
            set(quote, S::NotSet, S::Quoted);
        }
        if delim != b' ' {
            set(b' ', S::NotSet, S::EmptySpace);
        }
        if comment != 0 {
            set(comment, S::NotSet, S::Comment);
        }
        // 9) Quoted new line
        set(quote, S::QuotedNewLine, S::Unquoted);
        if quote != escape && escape != 0 {
            set(escape, S::QuotedNewLine, S::Escape);
        }
        // 10) Empty space
        set(delim, S::EmptySpace, S::Delimiter);
        set(b'\n', S::EmptySpace, S::RecordSeparator);
        set(b'\r', S::EmptySpace, after_cr);
        if quote != 0 {
            set(quote, S::EmptySpace, S::Quoted);
        }
        if comment != 0 {
            set(comment, S::EmptySpace, S::Comment);
        }
        // 11) Comment
        set(b'\n', S::Comment, S::RecordSeparator);
        set(b'\r', S::Comment, after_cr);
        // 12, 13) unquoted escapes are off in strict mode
        // 14) Maybe quoted
        set(quote, S::MaybeQuoted, S::MaybeQuoted);
        set(b'\n', S::MaybeQuoted, S::RecordSeparator);
        set(b'\r', S::MaybeQuoted, after_cr);
        set(delim, S::MaybeQuoted, S::Delimiter);

        let mut skip_standard = [true; 256];
        let mut skip_quoted = [true; 256];
        let mut skip_comment = [true; 256];
        for b in [delim, b'\n', b'\r', comment] {
            skip_standard[usize::from(b)] = false;
        }
        for b in [quote, escape, b'\n', b'\r'] {
            skip_quoted[usize::from(b)] = false;
        }
        skip_comment[usize::from(b'\r')] = false;
        skip_comment[usize::from(b'\n')] = false;
        Self {
            dialect,
            table: t,
            skip_standard,
            skip_quoted,
            skip_comment,
        }
    }

    /// `CSVStateMachine::Transition`.
    pub(super) fn next(&self, from: State, byte: u8) -> State {
        self.table[usize::from(byte)][from as usize]
    }
}

/// Whether the eight-byte word at `block` stops a skipping loop of `BaseScanner::Process`: its
/// `ContainsZeroByte` over the AND of `word ^ special` for each special byte, which is true when some byte
/// equals a special one but also for some bytes that equal none (the AND of the differences can clear a byte
/// without any one difference being zero). A word that does not stop the loop is passed unread.
pub(super) fn word_stops(block: &[u8], specials: &[u8]) -> bool {
    block
        .iter()
        .any(|&b| specials.iter().fold(0xff, |acc, &s| acc & (b ^ s)) == 0)
}
