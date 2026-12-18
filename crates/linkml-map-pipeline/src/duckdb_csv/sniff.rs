//! `CSVSniffer::SniffCSV` for `read_csv_auto(?, all_varchar=true, delim=<d>, null_padding=true)`: dialect
//! detection (`sniffer/dialect_detection.cpp`), type detection on the first chunk
//! (`sniffer/type_detection.cpp`, which decides the header) and header detection
//! (`sniffer/header_detection.cpp`). Type refinement is skipped (`all_varchar`).

use std::collections::HashMap;

use super::{
    CsvError,
    casts::{AUTO_TYPE_CANDIDATES, DateFormats, SqlType, can_you_cast_it},
    machine::{Dialect, Machine, NewLine},
    scan::{Cell, ColumnCountResult, ColumnCountScanner, ErrorReport, sniff_chunk},
};
use crate::join_rows::duckdb_text::{StrpTimeFormat, is_digit, is_space};

/// `CSVReaderOptions::sniff_size`: rows per chunk.
pub(super) const SNIFF_SIZE: usize = 2048;
/// `CSVReaderOptions::sample_size_chunks` (`sample_size = 20480`).
const SAMPLE_SIZE_CHUNKS: usize = 10;

/// `DialectCandidates::GetDefaultQuoteEscapeCombination`, in order.
pub(super) const QUOTE_ESCAPE: [(u8, u8); 9] = [
    (0, 0),
    (b'"', 0),
    (b'"', b'"'),
    (b'"', b'\''),
    (b'"', b'\\'),
    (b'\'', 0),
    (b'\'', b'\''),
    (b'\'', b'"'),
    (b'\'', b'\\'),
];
/// `DialectCandidates::GetDefaultComment`, in order.
pub(super) const COMMENTS: [u8; 2] = [0, b'#'];

/// What the sniffer decided.
pub(crate) struct Sniffed {
    pub(crate) dialect: Dialect,
    pub(crate) header: bool,
    pub(crate) names: Vec<String>,
}

/// Why sniffing found nothing: `CSVError::SniffingError` for the dialect or for the types.
pub(super) enum SniffFailure {
    Dialect,
    Types,
}

/// `CSVSniffer::DetectNewLineDelimiter`: the first new line decides, `\r\n` only when the `\r` is followed by
/// `\n` straight away (a run of `\r` before `\n` counts too).
pub(super) fn detect_new_line(buf: &[u8]) -> NewLine {
    let mut carriage_return = false;
    let mut n = false;
    for &c in buf {
        if c == b'\r' {
            carriage_return = true;
        } else if c == b'\n' {
            n = true;
            break;
        } else if carriage_return {
            break;
        }
    }
    match (carriage_return, n) {
        (true, true) => NewLine::CarryOn,
        (true, false) => NewLine::SingleR,
        _ => NewLine::SingleN,
    }
}

/// `CandidateStats`.
#[derive(Default)]
struct CandidateStats {
    best_consistent_rows: usize,
    prev_padding_count: usize,
}

/// The dialect detection's state across candidates.
struct DialectSearch<'a> {
    stats: CandidateStats,
    max_columns_found: usize,
    candidates: Vec<ColumnCountScanner<'a>>,
}

/// `AreCommentsAcceptable` (the comment is not set by the user, `null_padding` is on).
fn comments_are_acceptable(result: &ColumnCountResult, num_cols: usize, comment: u8) -> bool {
    let mut detected = 0usize;
    let mut valid = 0usize;
    let mut has_full_line_comment = false;
    for count in &result.counts[..result.result_position] {
        if count.is_comment || count.is_mid_comment {
            detected += 1;
            if count.number_of_columns != num_cols && count.is_comment {
                has_full_line_comment = true;
                valid += 1;
            }
            if count.number_of_columns <= num_cols && count.is_mid_comment {
                valid += 1;
            }
        }
    }
    if valid == 0 || !has_full_line_comment {
        return comment == 0;
    }
    // `valid_comments / detected_comments >= 0.6` in doubles
    #[allow(clippy::cast_precision_loss)]
    let ratio = valid as f64 / detected as f64;
    ratio >= 0.6
}

impl<'a> DialectSearch<'a> {
    /// `CSVSniffer::AnalyzeDialectCandidate` with `null_padding`, no `ignore_errors`, no `skip`, no
    /// `columns`.
    #[allow(clippy::too_many_lines)]
    fn analyze(&mut self, mut scanner: ColumnCountScanner<'a>) {
        scanner.parse_chunk();
        let counts = &scanner.result;
        if counts.error {
            return;
        }
        let rows = counts.result_position;
        let mut num_cols = if rows == 0 {
            1
        } else {
            counts.counts[0].number_of_columns
        };
        let mut dirty_notes = 0usize;
        let mut dirty_notes_minus_comments = 0usize;
        let mut empty_lines = 0usize;
        let mut consistent_rows = 0usize;
        let mut padding_count = 0usize;
        let mut comment_rows = 0usize;
        let mut first_valid = false;
        let mut header_idx = 0;
        for row in 0..rows {
            let count = &counts.counts[row];
            if count.is_comment {
                comment_rows += 1;
            } else if count.last_value_always_empty
                && count.number_of_columns == counts.counts[header_idx].number_of_columns + 1
            {
                consistent_rows += 1;
            } else if num_cols < count.number_of_columns {
                first_valid = true;
                padding_count = 0;
                num_cols = count.number_of_columns;
                dirty_notes = row + count.empty_lines;
                empty_lines = count.empty_lines;
                dirty_notes_minus_comments = dirty_notes.wrapping_sub(comment_rows);
                header_idx = row;
                consistent_rows = 1;
            } else if count.number_of_columns == num_cols {
                if !first_valid {
                    first_valid = true;
                    dirty_notes = row + count.empty_lines;
                    empty_lines = count.empty_lines;
                    dirty_notes_minus_comments = dirty_notes.wrapping_sub(comment_rows);
                }
                consistent_rows += 1;
            } else {
                padding_count += 1;
            }
        }
        consistent_rows += padding_count;
        let max = self.max_columns_found;
        let best = self.stats.best_consistent_rows;
        let more_values = consistent_rows > best && num_cols >= max;
        let more_columns = consistent_rows == best && num_cols > max;
        let require_more_padding = padding_count > self.stats.prev_padding_count;
        let require_less_padding = padding_count < self.stats.prev_padding_count;
        let single_column_before = max < 2 && num_cols > max.wrapping_mul(self.candidates.len());
        // unsigned arithmetic, as in DuckDB
        let rows_consistent = consistent_rows
            .wrapping_add(dirty_notes_minus_comments)
            .wrapping_add(comment_rows)
            .wrapping_sub(empty_lines)
            == rows;
        let more_than_one_row = consistent_rows > 1;
        let more_than_one_column = num_cols > 1;
        // every candidate's `skip_rows` stays 0 with `null_padding`
        let start_good = !self.candidates.is_empty() && dirty_notes == 0;
        let dialect = scanner.base.machine.dialect;
        let comments_ok = comments_are_acceptable(counts, num_cols, dialect.comment);
        let quoted = scanner.ever_quoted() && dialect.quote != 0;

        if rows_consistent
            && (single_column_before
                || ((more_values || more_columns) && !require_more_padding)
                || (more_than_one_column && require_less_padding)
                || (quoted && comment_rows == 0))
            && comments_ok
        {
            if let Some(front) = self.candidates.first()
                && front.ever_quoted()
            {
                if !scanner.ever_quoted() {
                    return;
                }
                if !scanner.ever_escaped() && front.ever_escaped() {
                    return;
                }
                if best == consistent_rows && num_cols >= max {
                    scanner.num_cols = num_cols;
                    self.candidates.push(scanner);
                    self.max_columns_found = num_cols;
                    return;
                }
            }
            if max > 1 && num_cols > max && consistent_rows < best / 2 {
                return;
            }
            if quoted && num_cols < max {
                if scanner.ever_escaped() {
                    if self
                        .candidates
                        .iter()
                        .any(|c| c.ever_quoted() && c.ever_escaped())
                    {
                        return;
                    }
                } else if self.candidates.iter().any(ColumnCountScanner::ever_quoted) {
                    return;
                }
            }
            self.stats.best_consistent_rows = consistent_rows;
            self.max_columns_found = num_cols;
            self.stats.prev_padding_count = padding_count;
            self.candidates.clear();
            scanner.num_cols = num_cols;
            self.candidates.push(scanner);
            return;
        }
        if more_than_one_row
            && more_than_one_column
            && start_good
            && rows_consistent
            && !require_more_padding
            && num_cols == max
            && comments_ok
        {
            scanner.num_cols = num_cols;
            self.candidates.push(scanner);
        }
    }

    /// `CSVSniffer::RefineCandidates`: the candidates must parse up to ten chunks without an error; then one
    /// that saw quotes and escapes wins, else those that saw quotes, else all, and of several the first whose
    /// quote is its escape, else the first.
    fn refine(&mut self) {
        if self.candidates.len() <= 1 || self.candidates[0].finished_file() {
            return;
        }
        for i in 1..=SAMPLE_SIZE_CHUNKS {
            let mut kept = Vec::new();
            let mut done = self.candidates.is_empty();
            for mut candidate in self.candidates.drain(..) {
                if candidate.finished_file() || i == SAMPLE_SIZE_CHUNKS {
                    if !candidate.result.error {
                        kept.push(candidate);
                    }
                    done = true;
                    continue;
                }
                candidate.parse_chunk();
                if !candidate.result.error {
                    kept.push(candidate);
                }
            }
            self.candidates = kept;
            if done {
                break;
            }
        }
        let successful = std::mem::take(&mut self.candidates);
        let mut ever_quoted = false;
        for candidate in successful {
            if candidate.ever_quoted() {
                if candidate.ever_escaped() {
                    self.candidates = vec![candidate];
                    return;
                }
                if !ever_quoted {
                    ever_quoted = true;
                    self.candidates.clear();
                }
                self.candidates.push(candidate);
            } else if !ever_quoted {
                self.candidates.push(candidate);
            }
        }
        if self.candidates.len() > 1 {
            let successful = std::mem::take(&mut self.candidates);
            let pick = successful
                .iter()
                .position(|c| {
                    let d = c.base.machine.dialect;
                    d.quote == d.escape
                })
                .unwrap_or(0);
            self.candidates = successful.into_iter().nth(pick).into_iter().collect();
        }
    }
}

// ─── type detection ──────────────────────────────────────────────────────────

/// `DateTimestampSniffing`.
#[derive(Clone, Default)]
struct FormatCandidates {
    initialized: bool,
    had_match: bool,
    formats: Vec<String>,
}

/// `CSVSniffer::format_candidates` and `original_format_candidates`, shared by every candidate.
#[derive(Default)]
struct FormatSearch {
    current: HashMap<SqlType, FormatCandidates>,
    original: HashMap<SqlType, FormatCandidates>,
}

/// `format_template_candidates`.
fn templates(ty: SqlType) -> &'static [&'static str] {
    match ty {
        SqlType::Date => &[
            "%m-%d-%Y", "%m-%d-%y", "%d-%m-%Y", "%d-%m-%y", "%Y-%m-%d", "%y-%m-%d",
        ],
        _ => &[
            "%Y-%m-%d %H:%M:%S.%f",
            "%m-%d-%Y %I:%M:%S %p",
            "%m-%d-%y %I:%M:%S %p",
            "%d-%m-%Y %H:%M:%S",
            "%d-%m-%y %H:%M:%S",
            "%Y-%m-%d %H:%M:%S",
            "%y-%m-%d %H:%M:%S",
        ],
    }
}

/// `StartsWithNumericDate`: digits, a separator, digits, the same separator, a digit; the separator.
fn starts_with_numeric_date(value: &[u8]) -> Option<Vec<u8>> {
    let field1 = value.iter().position(|c| !is_space(*c))?;
    if !is_digit(value[field1]) {
        return None;
    }
    let literal1 = field1 + value[field1..].iter().position(|c| !is_digit(*c))?;
    let field2 = literal1 + value[literal1..].iter().position(|c| is_digit(*c))?;
    let literal2 = field2 + value[field2..].iter().position(|c| !is_digit(*c))?;
    let field3 = literal2 + value[literal2..].iter().position(|c| is_digit(*c))?;
    let separator = &value[literal1..field2];
    if field3 - literal2 != field2 - literal1 || &value[literal2..field3] != separator {
        return None;
    }
    let mut out = Vec::new();
    for &c in separator {
        if c == b'%' {
            out.push(c);
        }
        out.push(c);
    }
    Some(out)
}

fn set_format(formats: &mut DateFormats, ty: SqlType, format: Option<&str>) {
    let format = format.filter(|f| !f.is_empty()).map(StrpTimeFormat::new);
    match ty {
        SqlType::Date => formats.date = format,
        _ => formats.timestamp = format,
    }
}

fn format_of(formats: &DateFormats, ty: SqlType) -> Option<&StrpTimeFormat> {
    match ty {
        SqlType::Date => formats.date.as_ref(),
        _ => formats.timestamp.as_ref(),
    }
}

impl FormatSearch {
    /// `CSVSniffer::InitializeDateAndTimeStampDetection`.
    fn initialize(&mut self, formats: &mut DateFormats, separator: &[u8], ty: SqlType) {
        let entry = self.current.entry(ty).or_default();
        if !entry.initialized {
            entry.initialized = true;
            let separator = String::from_utf8_lossy(separator);
            for template in templates(ty) {
                let format = template.replace('-', &separator);
                if !format.contains("%Y-%m-%d") {
                    entry.formats.push(format);
                }
            }
            self.original = self.current.clone();
        }
        let back = self.current[&ty].formats.last().cloned();
        set_format(formats, ty, back.as_deref());
    }

    /// `CSVSniffer::DetectDateAndTimeStampFormats`.
    fn detect(&mut self, formats: &mut DateFormats, ty: SqlType, separator: &[u8], value: &[u8]) {
        if !matches!(separator, b"-" | b"." | b"/" | b" ") {
            return;
        }
        self.initialize(formats, separator, ty);
        let original_len = self.original.get(&ty).map_or(0, |c| c.formats.len());
        let entry = self.current.get_mut(&ty).expect("initialised");
        let saved = entry.formats.clone();
        let had_format_candidates = !saved.is_empty();
        let initial_format_candidates = saved.len() == original_len;
        while !entry.formats.is_empty() {
            if format_of(formats, ty).is_some_and(|f| f.parses_strictly(value)) {
                entry.had_match = true;
                break;
            }
            entry.formats.pop();
            if let Some(back) = entry.formats.last() {
                set_format(formats, ty, Some(back));
            }
        }
        if entry.formats.is_empty() && had_format_candidates {
            if initial_format_candidates && !entry.had_match {
                entry.initialized = false;
                entry.formats.clear();
                set_format(formats, ty, None);
                return;
            }
            entry.formats = saved;
            set_format(formats, ty, entry.formats.last().map(String::as_str));
        }
    }
}

/// `CSVSniffer::SniffTypes` over the values of one chunk; `types[col]` is the column's candidate stack.
fn sniff_types(
    rows: &[Vec<Cell>],
    columns: usize,
    types: &mut [Vec<SqlType>],
    formats: &mut DateFormats,
    search: &mut FormatSearch,
    start: usize,
) {
    let (mut has_date, mut has_timestamp) = (false, false);
    for col in 0..columns {
        let stack = &mut types[col];
        for (row_idx, row) in rows.iter().enumerate().skip(start) {
            let value = row[col].as_deref();
            let cur_top = *stack.last().expect("VARCHAR stays");
            while stack.len() > 1 {
                let ty = *stack.last().expect("not empty");
                if let Some(v) = value
                    && let Some(separator) = starts_with_numeric_date(v)
                    && ((ty == SqlType::Timestamp && !has_timestamp)
                        || (ty == SqlType::Date && !has_date))
                {
                    search.detect(formats, ty, &separator, v);
                }
                if can_you_cast_it(value, ty, formats) {
                    break;
                }
                let jump = row_idx != start
                    && (matches!(
                        cur_top,
                        SqlType::Boolean | SqlType::Date | SqlType::Time | SqlType::TimestampTz
                    ) || (cur_top == SqlType::Timestamp
                        && stack[stack.len() - 2] != SqlType::TimestampTz));
                if jump {
                    stack.truncate(1);
                    break;
                }
                stack.pop();
            }
        }
        match stack.last() {
            Some(SqlType::Date) => has_date = true,
            Some(SqlType::Timestamp) => has_timestamp = true,
            _ => {}
        }
    }
}

/// The best candidate of `CSVSniffer::DetectTypes`.
struct TypedCandidate {
    dialect: Dialect,
    types: Vec<Vec<SqlType>>,
    formats: DateFormats,
    /// `best_header_row`: the first row's values (empty when the chunk had no rows)
    header_row: Vec<Cell>,
}

/// `CSVSniffer::DetectTypes`: each candidate's first chunk of values; the one with the fewest `VARCHAR`
/// columns wins (the first on a tie). Errors stored while sniffing a candidate disqualify it and every later
/// one (the error handler is shared); invalid UTF-8 and an invalid state outside quotes are raised.
fn detect_types(
    buf: &[u8],
    candidates: &[ColumnCountScanner<'_>],
    max_columns_found: usize,
    report: &dyn ErrorReport,
) -> Result<Option<TypedCandidate>, CsvError> {
    let mut search = FormatSearch::default();
    let mut stored_errors = 0;
    let mut min_varchar_cols = max_columns_found + 1;
    let mut best: Option<TypedCandidate> = None;
    for candidate in candidates {
        let machine = candidate.base.machine;
        let mut types = vec![AUTO_TYPE_CANDIDATES.to_vec(); max_columns_found];
        let mut formats = DateFormats::default();
        let (rows, errors) = sniff_chunk(buf, machine, candidate.num_cols, SNIFF_SIZE, report)?;
        stored_errors += errors;
        if stored_errors > 0 {
            continue;
        }
        let start = usize::from(rows.len() > 1);
        let columns = candidate.num_cols.min(max_columns_found);
        sniff_types(&rows, columns, &mut types, &mut formats, &mut search, start);
        let varchar_cols = types
            .iter()
            .filter(|stack| stack.last() == Some(&SqlType::Varchar))
            .count();
        if best.is_none() || varchar_cols < min_varchar_cols {
            min_varchar_cols = varchar_cols;
            best = Some(TypedCandidate {
                dialect: machine.dialect,
                types,
                formats,
                header_row: rows.into_iter().next().unwrap_or_default(),
            });
        }
    }
    Ok(best)
}

// ─── header detection ────────────────────────────────────────────────────────

/// `GenerateColumnName`: `column` and the number, zero-padded to the width of the last.
pub(super) fn generate_column_name(total: usize, col: usize) -> String {
    let width = (total.saturating_sub(1)).to_string().len();
    format!("column{col:0width$}")
}

/// Unicode's `Zs` (space separator) category.
fn is_space_separator(c: char) -> bool {
    matches!(
        c,
        ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}'
    )
}

/// `TrimWhitespace`: the `Zs` characters at either end removed.
fn trim_whitespace(name: &str) -> &str {
    name.trim_matches(is_space_separator)
}

/// `EmptyHeader` (names are not normalised): empty, `NULL`, or only ASCII white space.
fn empty_header(value: Option<&[u8]>) -> bool {
    value.is_none_or(|v| v.iter().all(|c| is_space(*c)))
}

/// `CSVSniffer::DetectHeaderInternal` without user-set names: whether the first row is a header, and the
/// column names.
fn detect_header(best: &TypedCandidate) -> (bool, Vec<String>) {
    let num_cols = best.types.len();
    let generated = || {
        (0..num_cols)
            .map(|c| generate_column_name(num_cols, c))
            .collect()
    };
    if best.header_row.is_empty() {
        return (false, generated());
    }
    let mut first_row_consistent = true;
    let mut all_varchar = true;
    let mut first_row_nulls = true;
    for (col, value) in best.header_row.iter().enumerate() {
        if value.is_some() {
            first_row_nulls = false;
        }
        let ty = *best.types[col].last().expect("VARCHAR stays");
        if ty != SqlType::Varchar {
            all_varchar = false;
            if !can_you_cast_it(value.as_deref(), ty, &best.formats) {
                first_row_consistent = false;
            }
        }
    }
    let has_header = all_varchar || first_row_nulls || !first_row_consistent;
    if !has_header {
        return (false, generated());
    }
    let mut names: Vec<String> = Vec::with_capacity(num_cols);
    // `case_insensitive_map_t`: ASCII case folded
    let mut collisions: HashMap<String, usize> = HashMap::new();
    for (col, value) in best.header_row.iter().enumerate() {
        let mut name = if empty_header(value.as_deref()) {
            generate_column_name(num_cols, col)
        } else {
            let text = String::from_utf8_lossy(value.as_deref().unwrap_or_default());
            trim_whitespace(&text).to_owned()
        };
        while let Some(count) = collisions.get_mut(&name.to_ascii_lowercase()) {
            *count += 1;
            name = format!("{name}_{count}");
        }
        collisions.insert(name.to_ascii_lowercase(), 0);
        names.push(name);
    }
    for col in names.len()..num_cols {
        names.push(generate_column_name(num_cols, col));
    }
    (true, names)
}

/// `CSVSniffer::SniffCSV` for `buf` with the delimiter set: the dialect, the header and the names.
pub(super) fn sniff(
    buf: &[u8],
    delimiter: u8,
    report: &dyn ErrorReport,
) -> Result<Result<Sniffed, SniffFailure>, CsvError> {
    let new_line = detect_new_line(buf);
    let machines: Vec<Machine> = COMMENTS
        .iter()
        .flat_map(|&comment| {
            QUOTE_ESCAPE.iter().map(move |&(quote, escape)| {
                Machine::new(Dialect {
                    delimiter,
                    quote,
                    escape,
                    comment,
                    new_line,
                })
            })
        })
        .collect();
    let mut search = DialectSearch {
        stats: CandidateStats::default(),
        max_columns_found: 0,
        candidates: Vec::new(),
    };
    for machine in &machines {
        search.analyze(ColumnCountScanner::new(buf, machine, SNIFF_SIZE));
    }
    search.refine();
    if search.candidates.is_empty() {
        return Ok(Err(SniffFailure::Dialect));
    }
    let Some(best) = detect_types(buf, &search.candidates, search.max_columns_found, report)?
    else {
        return Ok(Err(SniffFailure::Types));
    };
    let (header, names) = detect_header(&best);
    Ok(Ok(Sniffed {
        dialect: best.dialect,
        header,
        names,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn column_names_are_padded_to_the_widest() {
        assert_eq!(generate_column_name(1, 0), "column0");
        assert_eq!(generate_column_name(11, 0), "column00");
        assert_eq!(generate_column_name(11, 10), "column10");
        assert_eq!(generate_column_name(0, 0), "column0");
    }

    #[test]
    fn numeric_dates_need_one_separator_twice() {
        assert_eq!(starts_with_numeric_date(b"01/02/2020"), Some(b"/".to_vec()));
        assert_eq!(starts_with_numeric_date(b" 1.2.3"), Some(b".".to_vec()));
        assert_eq!(starts_with_numeric_date(b"1-2/3"), None);
        assert_eq!(starts_with_numeric_date(b"12"), None);
    }

    #[test]
    fn new_lines() {
        assert_eq!(detect_new_line(b"a\r\nb"), NewLine::CarryOn);
        assert_eq!(detect_new_line(b"a\rb\n"), NewLine::SingleR);
        assert_eq!(detect_new_line(b"a\nb\r\n"), NewLine::SingleN);
        assert_eq!(detect_new_line(b"ab"), NewLine::SingleN);
    }
}
