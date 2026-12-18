//! The three scanners `read_csv_auto` runs over a file, on the one `BaseScanner::Process` loop
//! (`base_scanner.hpp`): `ColumnCountScanner` (dialect detection), `SkipScanner` (the header row) and
//! `StringValueScanner` (the values, while sniffing and when reading).
//!
//! The file is one buffer: DuckDB reads 32 MB buffers and gives each thread 8 MB, so a file under
//! 8,000,000 bytes is scanned as here, by one scanner over one boundary.

use super::{
    CsvError,
    machine::{Machine, NewLine, State, word_stops},
};

/// The scanner half of `BaseScanner`: the iterator position, the last two states and what the `Process`
/// loop records on the way.
pub(super) struct Base<'a> {
    pub(super) buf: &'a [u8],
    pub(super) machine: &'a Machine,
    pub(super) pos: usize,
    pub(super) states: [State; 2],
    pub(super) lines_read: usize,
    pub(super) ever_quoted: bool,
    pub(super) ever_escaped: bool,
    /// `cur_buffer_handle == nullptr`: the scanner has moved past the last buffer.
    pub(super) past_end: bool,
}

impl<'a> Base<'a> {
    pub(super) fn new(buf: &'a [u8], machine: &'a Machine, pos: usize) -> Self {
        Self {
            buf,
            machine,
            pos,
            states: [State::NotSet; 2],
            lines_read: 0,
            ever_quoted: false,
            ever_escaped: false,
            past_end: false,
        }
    }

    fn s0(&self) -> State {
        self.states[0]
    }

    fn s1(&self) -> State {
        self.states[1]
    }

    /// `CSVStates::EmptyLastValue`.
    fn empty_last_value(&self) -> bool {
        use State as S;
        (self.s0() == S::Delimiter
            && matches!(
                self.s1(),
                S::RecordSeparator | S::CarriageReturn | S::Delimiter
            ))
            || (self.s0() == S::Standard && self.s1() == S::Delimiter)
    }

    /// `CSVStates::EmptyLine`.
    fn empty_line(&self) -> bool {
        matches!(self.s1(), State::CarriageReturn | State::RecordSeparator)
            && matches!(self.s0(), State::RecordSeparator | State::NotSet)
    }

    /// `CSVStates::NewRow`.
    fn new_row(&self) -> bool {
        !matches!(self.s0(), State::RecordSeparator | State::CarriageReturn)
            && matches!(self.s1(), State::RecordSeparator | State::CarriageReturn)
    }

    /// `CSVStates::IsCurrentNewRow`.
    fn is_current_new_row(&self) -> bool {
        matches!(self.s1(), State::RecordSeparator | State::CarriageReturn)
    }

    /// `CSVStates::IsQuotedCurrent`.
    fn is_quoted_current(&self) -> bool {
        matches!(self.s1(), State::Quoted | State::QuotedNewLine)
    }
}

/// The `ScannerResult` fields the base scanner sets.
#[derive(Default)]
pub(super) struct Flags {
    quoted: bool,
    unquoted: bool,
    escaped: bool,
    comment: bool,
    quoted_position: usize,
}

/// The static callbacks `BaseScanner::Process` calls on its result type `T`.
pub(super) trait Callbacks {
    fn flags(&mut self) -> &mut Flags;
    fn add_value(&mut self, b: &Base<'_>, pos: usize) -> Result<(), CsvError>;
    fn add_row(&mut self, b: &Base<'_>, pos: usize) -> Result<bool, CsvError>;
    fn invalid_state(&mut self, b: &Base<'_>) -> Result<(), CsvError>;
    fn empty_line(&mut self, b: &Base<'_>, pos: usize) -> Result<bool, CsvError>;
    fn quoted_new_line(&mut self, b: &Base<'_>) -> Result<(), CsvError>;
    fn set_comment(&mut self, b: &Base<'_>, pos: usize);
    fn unset_comment(&mut self, b: &Base<'_>, pos: usize) -> Result<bool, CsvError>;

    /// `ScannerResult::SetQuoted`.
    fn set_quoted(&mut self, pos: usize) {
        let f = self.flags();
        if !f.quoted {
            f.quoted_position = pos;
        }
        f.quoted = true;
        f.unquoted = true;
    }

    /// `ScannerResult::SetUnquoted`: a space after a closing quote marks the value escaped when there is an
    /// escape character.
    fn set_unquoted(&mut self, b: &Base<'_>) {
        let f = self.flags();
        if b.s0() == State::Unquoted && b.s1() == State::Unquoted && b.machine.dialect.escape != 0 {
            f.escaped = true;
        }
        f.quoted = true;
    }
}

/// `BaseScanner::Process`: runs the state machine from the current position to the end of the buffer, or
/// until a callback reports a full chunk or the machine reaches `INVALID`.
///
/// The skipping loops pass eight bytes at a time when the word holds none of the bytes they look for, as
/// upstream's do: the loop in `STANDARD` does not look for the comment character (`transition_array.comment`
/// is never set, so it looks for NUL instead) and the loop in `QUOTED` does not look for new lines, so a `#`
/// in the middle of a value, or a new line inside quotes, is noticed or not depending on where it falls.
pub(super) fn process<C: Callbacks>(b: &mut Base<'_>, r: &mut C) -> Result<(), CsvError> {
    use State as S;
    let buf = b.buf;
    let to = buf.len();
    let d = b.machine.dialect;
    let has_escape = d.escape != 0;
    let standard_specials = [d.delimiter, b'\n', b'\r', d.escape, 0];
    let quoted_specials = [d.quote, d.escape];
    let comment_specials = *b"\n\r";
    while b.pos < to {
        b.states = [b.states[1], b.machine.next(b.states[1], buf[b.pos])];
        match b.s1() {
            S::Invalid => {
                r.invalid_state(b)?;
                b.pos += 1;
                return Ok(());
            }
            S::RecordSeparator => {
                if matches!(b.s0(), S::RecordSeparator | S::NotSet) {
                    if r.empty_line(b, b.pos)? {
                        b.pos += 1;
                        b.lines_read += 1;
                        return Ok(());
                    }
                    b.lines_read += 1;
                } else if b.s0() != S::CarriageReturn {
                    let done = if r.flags().comment {
                        r.unset_comment(b, b.pos)?
                    } else {
                        r.add_row(b, b.pos)?
                    };
                    b.lines_read += 1;
                    if done {
                        b.pos += 1;
                        return Ok(());
                    }
                }
                b.pos += 1;
            }
            S::CarriageReturn => {
                if matches!(b.s0(), S::RecordSeparator | S::NotSet) {
                    if r.empty_line(b, b.pos)? {
                        b.pos += 1;
                        b.lines_read += 1;
                        return Ok(());
                    }
                } else if b.s0() != S::CarriageReturn {
                    let done = if r.flags().comment {
                        r.unset_comment(b, b.pos)?
                    } else {
                        r.add_row(b, b.pos)?
                    };
                    if done {
                        b.pos += 1;
                        b.lines_read += 1;
                        return Ok(());
                    }
                }
                b.pos += 1;
                b.lines_read += 1;
            }
            S::Delimiter => {
                r.add_value(b, b.pos)?;
                b.pos += 1;
            }
            S::Quoted => {
                if matches!(b.s0(), S::Unquoted | S::MaybeQuoted) && has_escape {
                    b.ever_escaped = true;
                    r.flags().escaped = true;
                }
                if matches!(b.s0(), S::Escape | S::EscapedReturn | S::UnquotedEscape)
                    && buf[b.pos] == d.quote
                {
                    b.ever_escaped = true;
                }
                b.ever_quoted = true;
                r.set_quoted(b.pos);
                b.pos += 1;
                while b.pos + 8 < to && !word_stops(&buf[b.pos..b.pos + 8], &quoted_specials) {
                    b.pos += 8;
                }
                while b.pos + 1 < to && b.machine.skip_quoted[usize::from(buf[b.pos])] {
                    b.pos += 1;
                }
            }
            S::Unquoted => {
                if b.s0() == S::MaybeQuoted {
                    b.ever_escaped = true;
                    r.flags().escaped = true;
                }
                r.set_unquoted(b);
                b.pos += 1;
            }
            S::Escape | S::EscapedReturn | S::UnquotedEscape => {
                r.flags().escaped = true;
                b.pos += 1;
            }
            S::Standard => {
                b.pos += 1;
                while b.pos + 8 < to && !word_stops(&buf[b.pos..b.pos + 8], &standard_specials) {
                    b.pos += 8;
                }
                while b.pos + 1 < to && b.machine.skip_standard[usize::from(buf[b.pos])] {
                    b.pos += 1;
                }
            }
            S::QuotedNewLine => {
                r.quoted_new_line(b)?;
                b.pos += 1;
            }
            S::Comment => {
                r.set_comment(b, b.pos);
                b.pos += 1;
                while b.pos + 8 < to && !word_stops(&buf[b.pos..b.pos + 8], &comment_specials) {
                    b.pos += 8;
                }
                while b.pos + 1 < to && b.machine.skip_comment[usize::from(buf[b.pos])] {
                    b.pos += 1;
                }
            }
            _ => b.pos += 1,
        }
    }
    Ok(())
}

// ─── ColumnCountScanner ──────────────────────────────────────────────────────

/// `ColumnCount`: what the dialect detection learns of one row.
#[derive(Clone)]
pub(super) struct ColumnCount {
    pub(super) number_of_columns: usize,
    /// whether this row and every later one in the chunk ended on an empty value
    pub(super) last_value_always_empty: bool,
    pub(super) is_comment: bool,
    pub(super) is_mid_comment: bool,
    /// empty lines before this row, since the scan began
    pub(super) empty_lines: usize,
}

/// `ColumnCountResult`. Its `column_counts` outlive a chunk: only `number_of_columns` and `empty_lines` are
/// written per row, so the flags of a later chunk's rows start from those of the row at the same index
/// before (only the first chunk's flags are read).
pub(super) struct ColumnCountResult {
    flags: Flags,
    pub(super) counts: Vec<ColumnCount>,
    current_column_count: usize,
    pub(super) error: bool,
    pub(super) result_position: usize,
    result_size: usize,
    empty_lines: usize,
    cur_line_starts_as_comment: bool,
}

impl ColumnCountResult {
    fn new(result_size: usize) -> Self {
        Self {
            flags: Flags::default(),
            counts: vec![
                ColumnCount {
                    number_of_columns: 0,
                    last_value_always_empty: true,
                    is_comment: false,
                    is_mid_comment: false,
                    empty_lines: 0,
                };
                result_size
            ],
            current_column_count: 0,
            error: false,
            result_position: 0,
            result_size,
            empty_lines: 0,
            cur_line_starts_as_comment: false,
        }
    }

    /// `ColumnCountResult::AddRow` (the maximum line size is not checked).
    fn add_row_at(&mut self, b: &Base<'_>) -> bool {
        let row = &mut self.counts[self.result_position];
        row.number_of_columns = self.current_column_count + 1;
        row.empty_lines = self.empty_lines;
        self.current_column_count = 0;
        if !b.empty_last_value() {
            for count in self.counts[..=self.result_position].iter_mut().rev() {
                if !count.last_value_always_empty {
                    break;
                }
                count.last_value_always_empty = false;
            }
        }
        self.result_position += 1;
        self.result_position >= self.result_size
    }

    fn unset_comment_at(&mut self, b: &Base<'_>) -> bool {
        let done = self.add_row_at(b);
        let row = &mut self.counts[self.result_position - 1];
        if self.cur_line_starts_as_comment {
            row.is_comment = true;
        } else {
            row.is_mid_comment = true;
        }
        self.flags.comment = false;
        self.cur_line_starts_as_comment = false;
        done
    }
}

impl Callbacks for ColumnCountResult {
    fn flags(&mut self) -> &mut Flags {
        &mut self.flags
    }

    fn add_value(&mut self, _: &Base<'_>, _: usize) -> Result<(), CsvError> {
        self.current_column_count += 1;
        Ok(())
    }

    fn add_row(&mut self, b: &Base<'_>, _: usize) -> Result<bool, CsvError> {
        Ok(self.add_row_at(b))
    }

    fn invalid_state(&mut self, _: &Base<'_>) -> Result<(), CsvError> {
        self.result_position = 0;
        self.error = true;
        Ok(())
    }

    fn empty_line(&mut self, _: &Base<'_>, _: usize) -> Result<bool, CsvError> {
        self.empty_lines += 1;
        Ok(false)
    }

    fn quoted_new_line(&mut self, _: &Base<'_>) -> Result<(), CsvError> {
        Ok(())
    }

    /// `ColumnCountResult::SetComment`: a comment that does not follow a value or a delimiter starts the line.
    fn set_comment(&mut self, b: &Base<'_>, _: usize) {
        if !matches!(b.s0(), State::Standard | State::Delimiter) {
            self.cur_line_starts_as_comment = true;
        }
        self.flags.comment = true;
    }

    fn unset_comment(&mut self, b: &Base<'_>, _: usize) -> Result<bool, CsvError> {
        Ok(self.unset_comment_at(b))
    }
}

/// `ColumnCountScanner`: counts the columns of up to `result_size` rows per chunk.
pub(super) struct ColumnCountScanner<'a> {
    pub(super) base: Base<'a>,
    pub(super) result: ColumnCountResult,
    /// `dialect_options.num_cols`, set when the candidate is accepted
    pub(super) num_cols: usize,
}

impl<'a> ColumnCountScanner<'a> {
    pub(super) fn new(buf: &'a [u8], machine: &'a Machine, result_size: usize) -> Self {
        Self {
            base: Base::new(buf, machine, 0),
            result: ColumnCountResult::new(result_size),
            num_cols: 0,
        }
    }

    /// `ColumnCountScanner::ParseChunk`.
    pub(super) fn parse_chunk(&mut self) {
        self.result.result_position = 0;
        if !self.base.past_end {
            process(&mut self.base, &mut self.result).expect("column counting cannot fail");
        }
        self.finalize();
    }

    /// `ColumnCountScanner::FinalizeChunkProcess`: at the end of the file, a quote never closed is an error
    /// and a last line without a new line is a row.
    fn finalize(&mut self) {
        let (b, r) = (&mut self.base, &mut self.result);
        if r.result_position == r.result_size || r.error {
            return;
        }
        while !b.past_end && r.result_position < r.result_size && !r.error {
            if b.pos == b.buf.len() {
                b.past_end = true;
                if b.is_quoted_current() && b.s0() != State::Unquoted {
                    r.error = true;
                    return;
                }
                if b.empty_line()
                    || b.new_row()
                    || b.is_current_new_row()
                    || b.s1() == State::NotSet
                {
                    return;
                }
                if r.flags.comment {
                    r.unset_comment_at(b);
                } else {
                    r.add_row_at(b);
                }
                return;
            }
            process(b, r).expect("column counting cannot fail");
        }
    }

    /// `BaseScanner::FinishedFile`: with one buffer, whether the scanner has moved past it.
    pub(super) fn finished_file(&self) -> bool {
        self.base.past_end
    }

    pub(super) fn ever_quoted(&self) -> bool {
        self.base.ever_quoted
    }

    pub(super) fn ever_escaped(&self) -> bool {
        self.base.ever_escaped
    }
}

// ─── SkipScanner ─────────────────────────────────────────────────────────────

/// `SkipResult`: counts rows (an empty line is one; a line that starts with a comment is not).
struct SkipResult {
    flags: Flags,
    row_count: usize,
    rows_to_skip: usize,
    cur_line_starts_as_comment: bool,
}

impl SkipResult {
    fn add_row_at(&mut self) -> bool {
        self.row_count += 1;
        self.row_count >= self.rows_to_skip
    }
}

impl Callbacks for SkipResult {
    fn flags(&mut self) -> &mut Flags {
        &mut self.flags
    }

    fn add_value(&mut self, _: &Base<'_>, _: usize) -> Result<(), CsvError> {
        Ok(())
    }

    fn add_row(&mut self, _: &Base<'_>, _: usize) -> Result<bool, CsvError> {
        Ok(self.add_row_at())
    }

    fn invalid_state(&mut self, _: &Base<'_>) -> Result<(), CsvError> {
        Ok(())
    }

    fn empty_line(&mut self, _: &Base<'_>, _: usize) -> Result<bool, CsvError> {
        Ok(self.add_row_at())
    }

    fn quoted_new_line(&mut self, _: &Base<'_>) -> Result<(), CsvError> {
        Ok(())
    }

    fn set_comment(&mut self, b: &Base<'_>, _: usize) {
        if b.s0() != State::Standard {
            self.cur_line_starts_as_comment = true;
        }
        self.flags.comment = true;
    }

    fn unset_comment(&mut self, _: &Base<'_>, _: usize) -> Result<bool, CsvError> {
        let done = !self.cur_line_starts_as_comment && self.add_row_at();
        self.flags.comment = false;
        self.cur_line_starts_as_comment = false;
        Ok(done)
    }
}

/// `SkipScanner` for `rows` rows from the start of the file (`CSVFileScan::SetStart`, which skips the
/// header): the position after them and the lines it read. The scan's line count starts there
/// (`skip_rows + header`, plus `skipped_rows`, the lines read beyond the rows skipped).
pub(super) fn skip_rows(buf: &[u8], machine: &Machine, rows: usize) -> (usize, usize) {
    let mut b = Base::new(buf, machine, 0);
    let mut r = SkipResult {
        flags: Flags::default(),
        row_count: 0,
        rows_to_skip: rows,
        cur_line_starts_as_comment: false,
    };
    process(&mut b, &mut r).expect("skipping cannot fail");
    // `FinalizeChunkProcess`: the next buffer would be scanned, but there is none
    if r.row_count < r.rows_to_skip {
        b.past_end = true;
    }
    if machine.dialect.new_line == NewLine::CarryOn && b.s1() == State::CarriageReturn {
        b.pos += 1;
    }
    (b.pos, b.lines_read)
}

// ─── StringValueScanner ──────────────────────────────────────────────────────

/// `CSVErrorType`, for the errors a line can collect before it is added.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum LineErrorKind {
    TooManyColumns,
    UnterminatedQuotes,
    InvalidEncoding,
}

/// A value: `None` is `NULL`.
pub(super) type Cell = Option<Vec<u8>>;

/// How a `StringValueScanner` runs: sniffing (the first chunk, for the types and the header; an error drops
/// the line and is stored) or reading the table (one boundary; an error is raised).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Sniffing,
    Reading,
}

/// What a raised error needs to say where it happened and with which options.
pub(super) trait ErrorReport {
    /// The error for `kind` at `line` (1-based), with the text of the line DuckDB reconstructs.
    fn line_error(
        &self,
        kind: LineErrorKind,
        line: usize,
        csv_row: &[u8],
        column: usize,
    ) -> CsvError;
    /// `CSVError::InvalidState` for an unquoted value.
    fn invalid_state(&self, line: usize, csv_row: &[u8], column: usize) -> CsvError;
    /// `CSVError::NullPaddingFail`.
    fn null_padding_fail(&self, line: usize) -> CsvError;
}

/// `StringValueResult` with every column `VARCHAR`, the default null string (`""`) and `null_padding`.
pub(super) struct StringValueResult<'r> {
    flags: Flags,
    mode: Mode,
    report: &'r dyn ErrorReport,
    number_of_columns: usize,
    cur_col_id: usize,
    chunk_col_id: usize,
    row: Vec<Cell>,
    pub(super) rows: Vec<Vec<Cell>>,
    result_size: usize,
    last_position: usize,
    quoted_new_line: bool,
    position_before_comment: usize,
    current_errors: Vec<(LineErrorKind, usize)>,
    /// errors stored in the sniffer's shared error handler
    pub(super) stored_errors: usize,
    /// `current_line_position`: begin and end of the last line added (begin == end: none yet)
    line_begin: usize,
    line_end: usize,
    /// The columns whose validity bit for the next row is already cleared: a value is written into the
    /// chunk's vectors as it is read, and a `NULL` clears the bit at the row's index, so the `NULL`s of a
    /// line `UnsetComment` drops (spaces before a comment) stay on the row added next at that index.
    stale_nulls: Vec<bool>,
}

impl<'r> StringValueResult<'r> {
    fn new(
        mode: Mode,
        report: &'r dyn ErrorReport,
        number_of_columns: usize,
        result_size: usize,
        start: usize,
    ) -> Self {
        Self {
            flags: Flags::default(),
            mode,
            report,
            number_of_columns,
            cur_col_id: 0,
            chunk_col_id: 0,
            row: Vec::new(),
            rows: Vec::new(),
            result_size,
            last_position: start,
            quoted_new_line: false,
            position_before_comment: 0,
            current_errors: Vec::new(),
            stored_errors: 0,
            line_begin: start,
            line_end: start,
            stale_nulls: vec![false; number_of_columns],
        }
    }

    /// Adds `row` at the next index, with the `NULL`s a dropped line left there.
    fn push_row(&mut self, mut row: Vec<Cell>) {
        for (cell, stale) in row.iter_mut().zip(&mut self.stale_nulls) {
            if std::mem::take(stale) {
                *cell = None;
            }
        }
        self.rows.push(row);
    }

    /// Drops the line read so far without `RemoveLastLine`: its `NULL`s stay behind.
    fn drop_line_keeping_nulls(&mut self) {
        for (cell, stale) in self.row.iter().zip(&mut self.stale_nulls) {
            *stale |= cell.is_none();
        }
        self.row.clear();
    }

    /// `FullLinePosition::ReconstructCurrentLine`: the last line added, without the new line before it.
    fn current_line<'b>(&self, buf: &'b [u8]) -> &'b [u8] {
        if self.line_begin == self.line_end {
            return &[];
        }
        let start = self.line_begin.min(buf.len());
        let first_nl = buf.get(start).is_some_and(|c| matches!(c, b'\n' | b'\r'));
        &buf[(start + usize::from(first_nl)).min(self.line_end)..self.line_end.min(buf.len())]
    }

    /// `StringValueResult::HandleTooManyColumnsError`: a value past the last column is an error unless it
    /// is the first such value and empty.
    fn too_many_columns(&mut self, value: &[u8]) -> bool {
        if self.cur_col_id < self.number_of_columns {
            return false;
        }
        let error = self.cur_col_id != self.number_of_columns || !value.is_empty();
        if error {
            self.current_errors
                .push((LineErrorKind::TooManyColumns, self.cur_col_id));
            self.cur_col_id += 1;
        }
        true
    }

    /// `StringValueResult::AddValueToVector`.
    fn add_value_to_vector(&mut self, b: &Base<'_>, value: &[u8]) -> Result<(), CsvError> {
        if self.too_many_columns(value) {
            return Ok(());
        }
        if value.is_empty() {
            self.row.push(None);
        } else if std::str::from_utf8(value).is_err() {
            if self.mode == Mode::Sniffing {
                // `HandleUnicodeError`: raised at once, pointing at the line added last
                return Err(self.report.line_error(
                    LineErrorKind::InvalidEncoding,
                    b.lines_read + 1,
                    self.current_line(b.buf),
                    self.cur_col_id,
                ));
            }
            self.current_errors
                .push((LineErrorKind::InvalidEncoding, self.cur_col_id));
            self.row.push(Some(Vec::new()));
        } else {
            self.row.push(Some(value.to_vec()));
        }
        self.cur_col_id += 1;
        self.chunk_col_id += 1;
        Ok(())
    }

    /// `StringValueResult::AddQuotedValue`: the value between the quotes, without the closing quote and the
    /// spaces after it.
    fn add_quoted_value(&mut self, b: &Base<'_>, pos: usize) -> Result<(), CsvError> {
        let qp = self.flags.quoted_position;
        let start = qp + 1;
        if pos <= start {
            let empty = pos < self.last_position + 2;
            self.add_possibly_escaped_value(b, &[], empty)?;
            self.flags.quoted = false;
            return Ok(());
        }
        let mut length = pos - qp - 1;
        while length > 0 && b.buf[start + length - 1] == b' ' {
            length -= 1;
        }
        if length == 0 {
            self.add_possibly_escaped_value(b, &[], true)?;
            self.flags.quoted = false;
            return Ok(());
        }
        length -= 1;
        let empty = pos < self.last_position + 2;
        self.add_possibly_escaped_value(b, &b.buf[start..start + length], empty)?;
        self.flags.quoted = false;
        Ok(())
    }

    /// `StringValueResult::AddPossiblyEscapedValue`.
    fn add_possibly_escaped_value(
        &mut self,
        b: &Base<'_>,
        value: &[u8],
        empty: bool,
    ) -> Result<(), CsvError> {
        if self.flags.escaped {
            if !self.too_many_columns(value) {
                let d = b.machine.dialect;
                let unescaped = remove_escape(value, d.escape, d.quote);
                self.add_value_to_vector(b, &unescaped)?;
            }
        } else if empty {
            self.add_value_to_vector(b, &[])?;
        } else {
            self.add_value_to_vector(b, value)?;
        }
        self.flags.escaped = false;
        Ok(())
    }

    /// `LineError::HandleErrors`: whether the line had errors. Sniffing stores them and drops the line;
    /// reading raises the first.
    fn handle_errors(&mut self, b: &Base<'_>) -> Result<bool, CsvError> {
        let Some(&(kind, column)) = self.current_errors.first() else {
            return Ok(false);
        };
        if self.mode == Mode::Reading {
            return Err(self.report.line_error(
                kind,
                b.lines_read + 1,
                self.current_line(b.buf),
                column,
            ));
        }
        self.stored_errors += self.current_errors.len();
        self.current_errors.clear();
        // `RemoveLastLine`: the bits of the values read are set again
        for stale in self.stale_nulls.iter_mut().take(self.chunk_col_id) {
            *stale = false;
        }
        self.row.clear();
        self.cur_col_id = 0;
        self.chunk_col_id = 0;
        Ok(true)
    }

    /// `StringValueResult::AddRowInternal`: missing columns are `NULL` (`null_padding`).
    fn add_row_internal(&mut self, b: &Base<'_>) -> Result<bool, CsvError> {
        self.line_begin = self.line_end;
        self.line_end = b.pos;
        if self.handle_errors(b)? {
            return Ok(self.rows.len() >= self.result_size);
        }
        if self.mode == Mode::Reading && self.quoted_new_line {
            return Err(self.report.null_padding_fail(b.lines_read + 1));
        }
        self.quoted_new_line = false;
        while self.cur_col_id < self.number_of_columns {
            self.row.push(None);
            self.cur_col_id += 1;
            self.chunk_col_id += 1;
        }
        let row = std::mem::take(&mut self.row);
        self.push_row(row);
        self.cur_col_id = 0;
        self.chunk_col_id = 0;
        Ok(self.rows.len() >= self.result_size)
    }

    /// `StringValueResult::AddRow`.
    fn add_row_at(&mut self, b: &Base<'_>, pos: usize) -> Result<bool, CsvError> {
        if self.last_position <= pos {
            if self.flags.quoted {
                self.add_quoted_value(b, pos)?;
            } else {
                let value = &b.buf[self.last_position..pos];
                if self.flags.escaped {
                    self.add_possibly_escaped_value(b, value, value.is_empty())?;
                } else {
                    self.add_value_to_vector(b, value)?;
                }
            }
            self.last_position = if b.machine.dialect.new_line == NewLine::CarryOn
                && b.s1() != State::RecordSeparator
            {
                pos + 2
            } else {
                pos + 1
            };
        }
        self.add_row_internal(b)
    }

    fn unset_comment_at(&mut self, b: &Base<'_>, pos: usize) -> Result<bool, CsvError> {
        let mut done = false;
        let before = self.position_before_comment;
        if self.last_position < before {
            if b.buf[self.last_position..before].iter().any(|&c| c != b' ') {
                done = self.add_row_at(b, before)?;
            }
        } else if self.cur_col_id != 0 {
            done = self.add_row_at(b, before)?;
        }
        self.flags.comment = false;
        self.last_position = if b.machine.dialect.new_line == NewLine::CarryOn {
            pos + 2
        } else {
            pos + 1
        };
        self.line_begin = self.line_end;
        self.line_end = b.pos;
        self.cur_col_id = 0;
        self.chunk_col_id = 0;
        self.drop_line_keeping_nulls();
        Ok(done)
    }
}

impl Callbacks for StringValueResult<'_> {
    fn flags(&mut self) -> &mut Flags {
        &mut self.flags
    }

    /// `StringValueResult::AddValue`.
    fn add_value(&mut self, b: &Base<'_>, pos: usize) -> Result<(), CsvError> {
        if self.last_position > pos {
            return Ok(());
        }
        if self.flags.quoted {
            self.add_quoted_value(b, pos)?;
        } else if self.flags.escaped {
            let value = &b.buf[self.last_position..pos];
            self.add_possibly_escaped_value(b, value, false)?;
        } else {
            let value = &b.buf[self.last_position..pos];
            self.add_value_to_vector(b, value)?;
        }
        self.last_position = pos + 1;
        Ok(())
    }

    fn add_row(&mut self, b: &Base<'_>, pos: usize) -> Result<bool, CsvError> {
        self.add_row_at(b, pos)
    }

    /// `StringValueResult::InvalidState`: an unclosed quote is a line error; anything else is raised.
    fn invalid_state(&mut self, b: &Base<'_>) -> Result<(), CsvError> {
        if self.flags.quoted {
            self.current_errors
                .push((LineErrorKind::UnterminatedQuotes, self.cur_col_id));
            return Ok(());
        }
        Err(self
            .report
            .invalid_state(b.lines_read + 1, self.current_line(b.buf), self.cur_col_id))
    }

    /// `StringValueResult::EmptyLine`: a `NULL` row when the table has one column.
    fn empty_line(&mut self, b: &Base<'_>, pos: usize) -> Result<bool, CsvError> {
        self.last_position = pos + 1;
        if b.s1() == State::CarriageReturn && b.machine.dialect.new_line == NewLine::CarryOn {
            self.last_position += 1;
        }
        if self.number_of_columns == 1 {
            self.push_row(vec![None]);
            return Ok(self.rows.len() >= self.result_size);
        }
        Ok(false)
    }

    fn quoted_new_line(&mut self, _: &Base<'_>) -> Result<(), CsvError> {
        self.quoted_new_line = true;
        Ok(())
    }

    fn set_comment(&mut self, _: &Base<'_>, pos: usize) {
        if !self.flags.comment {
            self.position_before_comment = pos;
            self.flags.comment = true;
        }
    }

    fn unset_comment(&mut self, b: &Base<'_>, pos: usize) -> Result<bool, CsvError> {
        self.unset_comment_at(b, pos)
    }
}

/// `StringValueScanner::RemoveEscape` in strict mode: an escape character is dropped, and so is a quote
/// that is not escaped.
fn remove_escape(value: &[u8], escape: u8, quote: u8) -> Vec<u8> {
    let mut out = Vec::with_capacity(value.len());
    let mut just_escaped = false;
    for &c in value {
        if c == escape && !just_escaped {
            just_escaped = true;
        } else if c == quote {
            if just_escaped {
                out.push(c);
            }
            just_escaped = false;
        } else {
            just_escaped = false;
            out.push(c);
        }
    }
    out
}

/// `StringUtil::SkipBOM`.
fn skip_bom(buf: &[u8], pos: usize) -> usize {
    if pos == 0 && buf.starts_with(b"\xef\xbb\xbf") {
        3
    } else {
        pos
    }
}

/// `StringValueScanner::MoveToNextBuffer` at the end of the only buffer: the last line, when it does not
/// end with a new line.
fn end_of_file(b: &mut Base<'_>, r: &mut StringValueResult<'_>) -> Result<(), CsvError> {
    b.past_end = true;
    r.quoted_new_line = false;
    let len = b.buf.len();
    if b.empty_line() || b.new_row() || b.is_current_new_row() || b.s1() == State::NotSet {
        r.cur_col_id = 0;
        r.chunk_col_id = 0;
        r.row.clear();
        return Ok(());
    }
    if b.s1() == State::Delimiter {
        r.add_value(b, len)?;
        if r.flags.comment {
            r.unset_comment_at(b, b.pos)?;
        } else {
            r.add_row_at(b, len)?;
        }
        b.lines_read += 1;
    } else if b.is_quoted_current() {
        r.line_begin = r.line_end;
        r.line_end = b.pos;
        r.invalid_state(b)?;
    } else {
        if r.flags.comment {
            r.unset_comment_at(b, b.pos)?;
        } else {
            r.add_row_at(b, len)?;
        }
        b.lines_read += 1;
    }
    Ok(())
}

/// The first chunk of `CSVSniffer::DetectTypes`' `StringValueScanner` (sniffing, no boundary): up to
/// `result_size` rows from the start of the file (after its byte-order mark), and the number of errors it
/// stored in the shared error handler.
pub(super) fn sniff_chunk(
    buf: &[u8],
    machine: &Machine,
    number_of_columns: usize,
    result_size: usize,
    report: &dyn ErrorReport,
) -> Result<(Vec<Vec<Cell>>, usize), CsvError> {
    let start = skip_bom(buf, 0);
    let mut b = Base::new(buf, machine, start);
    let mut r = StringValueResult::new(
        Mode::Sniffing,
        report,
        number_of_columns,
        result_size,
        start,
    );
    process(&mut b, &mut r)?;
    // `FinalizeChunkProcess` without a boundary
    while !b.past_end && r.rows.len() < result_size {
        if b.pos >= buf.len() {
            end_of_file(&mut b, &mut r)?;
            if r.rows.len() >= result_size {
                return Ok((r.rows, r.stored_errors));
            }
        } else {
            process(&mut b, &mut r)?;
        }
    }
    if r.rows.len() < result_size && r.chunk_col_id > 0 {
        let mut row = std::mem::take(&mut r.row);
        row.resize(number_of_columns.max(row.len()), None);
        r.push_row(row);
    }
    Ok((r.rows, r.stored_errors))
}

/// The scan of `read_csv_auto` after sniffing: one `StringValueScanner` over one boundary from `start`
/// (after the header) to the end of the file.
pub(super) fn read_rows(
    buf: &[u8],
    machine: &Machine,
    number_of_columns: usize,
    start: usize,
    header_lines: usize,
    report: &dyn ErrorReport,
) -> Result<Vec<Vec<Cell>>, CsvError> {
    // `StringValueResult`: the lines skipped count, and the byte-order mark is skipped when there are none
    let start = if header_lines == 0 {
        skip_bom(buf, start)
    } else {
        start
    };
    let mut b = Base::new(buf, machine, start);
    b.lines_read = header_lines;
    let mut r = StringValueResult::new(Mode::Reading, report, number_of_columns, usize::MAX, start);
    process(&mut b, &mut r)?;
    // `FinalizeChunkProcess` with a boundary
    let found_error = r
        .current_errors
        .iter()
        .any(|(k, _)| *k == LineErrorKind::UnterminatedQuotes);
    if b.pos >= buf.len() {
        end_of_file(&mut b, &mut r)?;
    } else {
        process_extra_row(&mut b, &mut r)?;
        if b.pos >= buf.len() {
            end_of_file(&mut b, &mut r)?;
        }
    }
    let found_error = found_error
        || r.current_errors
            .iter()
            .any(|(k, _)| *k == LineErrorKind::UnterminatedQuotes);
    r.handle_errors(&b)?;
    if b.is_quoted_current() && !found_error {
        r.current_errors
            .push((LineErrorKind::UnterminatedQuotes, r.cur_col_id));
        r.handle_errors(&b)?;
    }
    Ok(r.rows)
}

/// `StringValueScanner::ProcessExtraRow`: the rest of the line the boundary's scan stopped in.
fn process_extra_row(b: &mut Base<'_>, r: &mut StringValueResult<'_>) -> Result<(), CsvError> {
    use State as S;
    if r.quoted_new_line {
        return Err(r.report.null_padding_fail(b.lines_read + 1));
    }
    let to = b.buf.len();
    while b.pos < to {
        b.states = [b.states[1], b.machine.next(b.states[1], b.buf[b.pos])];
        match b.s1() {
            S::Invalid => {
                r.invalid_state(b)?;
                b.pos += 1;
                return Ok(());
            }
            S::RecordSeparator => {
                if b.s0() == S::RecordSeparator {
                    r.empty_line(b, b.pos)?;
                    b.pos += 1;
                    b.lines_read += 1;
                    return Ok(());
                } else if b.s0() != S::CarriageReturn {
                    if r.flags.comment {
                        r.unset_comment_at(b, b.pos)?;
                    } else {
                        r.add_row_at(b, b.pos)?;
                    }
                    b.pos += 1;
                    b.lines_read += 1;
                    return Ok(());
                }
                b.lines_read += 1;
                b.pos += 1;
            }
            S::CarriageReturn => {
                if b.s0() == S::RecordSeparator {
                    r.empty_line(b, b.pos)?;
                } else if r.flags.comment {
                    r.unset_comment_at(b, b.pos)?;
                } else {
                    r.add_row_at(b, b.pos)?;
                }
                b.pos += 1;
                b.lines_read += 1;
                return Ok(());
            }
            S::Delimiter => {
                r.add_value(b, b.pos)?;
                b.pos += 1;
            }
            S::Quoted => {
                if b.s0() == S::Unquoted {
                    r.flags.escaped = true;
                }
                r.set_quoted(b.pos);
                b.pos += 1;
                while b.pos + 1 < to && b.machine.skip_quoted[usize::from(b.buf[b.pos])] {
                    b.pos += 1;
                }
            }
            S::Escape | S::UnquotedEscape | S::EscapedReturn => {
                r.flags.escaped = true;
                b.pos += 1;
            }
            S::Standard => {
                b.pos += 1;
                while b.pos + 1 < to && b.machine.skip_standard[usize::from(b.buf[b.pos])] {
                    b.pos += 1;
                }
            }
            S::Unquoted => {
                r.set_unquoted(b);
                b.pos += 1;
            }
            S::Comment => {
                r.set_comment(b, b.pos);
                b.pos += 1;
                while b.pos + 1 < to && b.machine.skip_comment[usize::from(b.buf[b.pos])] {
                    b.pos += 1;
                }
            }
            S::QuotedNewLine => {
                return Err(r.report.null_padding_fail(b.lines_read + 1));
            }
            _ => b.pos += 1,
        }
    }
    Ok(())
}
