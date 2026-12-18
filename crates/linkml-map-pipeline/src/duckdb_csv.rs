//! DuckDB 1.5's `read_csv_auto(?, all_varchar=true, delim=',' | '\t', null_padding=true)`, the reader
//! upstream's join engine and `LookupIndex` use for a CSV or TSV table (`lookup_index._duckdb_read_expr`).
//! Upstream's own CSV loader (Python's `csv` module, see `linkml_map_io::delimited`) reads the same file
//! differently: DuckDB guesses the quote, escape and comment characters and whether the first row is a
//! header, an empty cell is `NULL`, and a short row is padded with `NULL`s.
//!
//! This is a port of the parts of DuckDB's CSV scanner those calls reach (DuckDB is MIT-licensed,
//! © Stichting DuckDB Foundation; the names in the comments are its own), checked against DuckDB 1.5.6 on
//! 47,000 generated files (`tests/differential/csv_sniff.py`): the dialect, header and column names, every
//! value and `NULL`, and the class and text of every error agree. `duckdb_csv/oracle.jsonl` keeps a
//! sample of those records for `cargo test`.
//!
//! # The sniffer (`CSVSniffer::SniffCSV`)
//!
//! 1. **New line**: the first `\n`, `\r` or `\r\n` in the file (`\r` then anything but `\n` is `\r`); `\n`
//!    when there is none.
//! 2. **Dialect candidates**, in this order: comment `none`, `#`; then quote/escape `(none, none)`,
//!    `(", none)`, `(", ")`, `(", ')`, `(", \)`, `(', none)`, `(', ')`, `(', ")`, `(', \)`; the delimiter is
//!    the one given. The state machine is strict: a quote inside an unquoted value, or anything but a
//!    delimiter, a new line or spaces after a closing quote, is an error for the candidate.
//! 3. **Column counts**: each candidate counts the columns of the first 2048 rows (a comment line counts
//!    as a row; an empty line does not, but is remembered). A candidate whose scan errs is dropped. Of the
//!    rest, `num_cols` starts at the first row's count and grows to any later row's larger count, which
//!    restarts the consistent rows there; rows with as many columns count as consistent, shorter rows as
//!    padding (counted as consistent too), a row one column longer that ends on an empty value as
//!    consistent. The rows are consistent when consistent + rows before the widest row - comment rows +
//!    comment rows - empty lines equals the rows read. A candidate is kept, replacing those before it, when
//!    its rows are consistent, its comments are plausible (at least 60% of lines with a comment are whole
//!    comment lines or comments after a full row, and there is a whole comment line, else only the
//!    candidate without a comment character passes) and it reads more consistent rows with at least as
//!    many columns, or the same rows with more columns, or less padding with more than one column, or it
//!    saw a quote and no comment line, or the best so far had one column. A candidate that saw no quote
//!    never replaces one that did; one with as many consistent rows and columns as a quoted best joins it
//!    instead. A candidate with as many columns as the best, more than one row and column and data from the
//!    first row joins the best without replacing it.
//! 4. **Refinement**: with several candidates and a file longer than one chunk, each must read up to nine
//!    more chunks of 2048 rows without an error. Then a candidate that saw quotes and escapes wins outright;
//!    else those that saw quotes beat those that did not; of several, the first whose escape is its quote,
//!    else the first.
//! 5. **Types**: each candidate reads its first chunk of values (2048 rows). A row with too many columns or
//!    an unterminated quote is set aside as an error, and then this candidate and every later one are passed
//!    over; invalid UTF-8 and an invalid state outside quotes raise at once. Each column starts with the
//!    candidates `VARCHAR, DOUBLE, BIGINT, TIMESTAMPTZ, TIMESTAMP, DATE, TIME, BOOLEAN, NULL` and drops
//!    from the end until the value casts (strictly), starting at the second row when there are two or more;
//!    after the first row a column that was `BOOLEAN`, `DATE`, `TIME` or `TIMESTAMPTZ` (or `TIMESTAMP` not
//!    over `TIMESTAMPTZ`) falls straight to `VARCHAR`. A value like `1/2/2020` tries day-first and
//!    month-first formats for `DATE` and `TIMESTAMP` with its separator (`-`, `.`, `/` or space), shared by
//!    all candidates. The candidate with the fewest `VARCHAR` columns wins, the first on a tie.
//! 6. **Header**: the first row of the winner is a header when every column is `VARCHAR`, the row is all
//!    `NULL`, or one of its values does not cast to its column's type. Header names are trimmed of Unicode
//!    space separators; an empty one is `columnN` (zero-padded to the widest number); a repeated name
//!    (ignoring ASCII case) gets `_1`, `_2`, ... Without a header every column is `columnN`.
//!
//! # The scan
//!
//! The file is read with the chosen dialect after the header (if any), each row padded with `NULL`s to the
//! number of columns. An empty value is `NULL`, quoted or not; spaces after a closing quote are dropped, and
//! so are the escape characters of an escaped value. An empty line is a `NULL` row only in a one-column
//! table. A comment ends the row it is in (the values before it are kept). The first error is raised: too
//! many columns, an unterminated quote, invalid UTF-8, an invalid state, or a quoted new line (which
//! `null_padding` forbids in the parallel reader). A line of spaces before a comment is dropped, but the
//! `NULL`s DuckDB wrote for it stay in the row it would have filled and blank the same columns of the next
//! row (`stale_nulls` in `scan.rs`, a DuckDB bug kept for parity). An error found while sniffing is raised
//! while binding the query, so DuckDB appends the query text with a caret under `read_csv_auto`
//! ([`CsvError::into_anyhow`]).
//!
//! # Not modelled
//!
//! * Files of 8,000,000 bytes or more, which DuckDB splits between threads and buffers.
//! * The maximum line size (2,097,152 bytes) and its errors.
//! * ICU's custom time zones (`UTC+3`) when deciding whether a value is a `TIMESTAMPTZ`: only the names of
//!   `pg_timezone_names()` are known (`casts.rs`).
//! * A `NUL` byte in a value compared with the null string (undefined behaviour upstream).
//! * Streaming. Upstream's join query (`join_engine.py` L266) is fetched 10,000 rows at a time while
//!   DuckDB is still scanning the primary table, so an error found late in a long primary table (past
//!   about 20,000 rows here, but the point depends on DuckDB's threads and timing) is raised with
//!   `Attempting to execute an unsuccessful or closed pending query result\nError: ` before the message,
//!   possibly after some rows have been written. This reader raises the plain message before any row.
//!   `LookupIndex`'s `CREATE TABLE ... AS` and `DESCRIBE` run to the end and never see the wrapper.

mod casts;
mod machine;
mod scan;
mod sniff;

use std::path::{Path, PathBuf};

use anyhow::Context as _;
use linkml_map_core::value::Value;
use linkml_map_io::Format;
use machine::{Dialect, Machine, NewLine};

use crate::DataLoader;
use scan::{ErrorReport, LineErrorKind};
pub(crate) use sniff::Sniffed;

/// A DuckDB error as upstream's Python sees it: the class (`_duckdb.<class>`) and `str(exc)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CsvError {
    pub(crate) class: &'static str,
    pub(crate) message: String,
    /// Raised while binding the query (sniffing): DuckDB adds the query context.
    pub(crate) at_bind: bool,
}

impl CsvError {
    /// `InvalidInputException`: `Invalid Input Error: ` and the message.
    fn invalid_input(message: String, at_bind: bool) -> Self {
        Self {
            class: "InvalidInputException",
            message: format!("Invalid Input Error: {message}"),
            at_bind,
        }
    }

    /// The error raised by the statement `sql` (whose `read_csv_auto` call read the file): an error found
    /// while binding points at `read_csv_auto`, as `QueryErrorContext::Format` renders it.
    pub(crate) fn into_anyhow(self, sql: &str) -> anyhow::Error {
        let mut message = self.message;
        if self.at_bind
            && let Some(location) = sql.find("read_csv_auto")
        {
            message = query_context(sql, &message, location);
        }
        anyhow::anyhow!("_duckdb.{}: {message}", self.class)
    }
}

impl std::fmt::Display for CsvError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.class, self.message)
    }
}

/// `StringUtil::CharacterIsOperator`.
fn is_operator(c: u8) -> bool {
    c != b'_' && matches!(c, b'!'..=b'/' | b':'..=b'@' | b'['..=b'`' | b'{'..=b'~')
}

/// `QueryErrorContext::Format` for an ASCII query: the line of `sql` holding `location`, cut to about 60
/// columns either side (at a space or operator near the cut), and a caret under `location`.
fn query_context(sql: &str, message: &str, location: usize) -> String {
    const HALF_WIDTH: usize = 60;
    let query = sql.as_bytes();
    let mut start = 0;
    let mut line_number = 1;
    for i in 0..location {
        let new_line = match query[i] {
            b'\r' => i + 1 >= location || query[i + 1] != b'\n',
            b'\n' => true,
            _ => false,
        };
        if new_line {
            line_number += 1;
            start = i + 1;
        }
    }
    let mut end = query[location..]
        .iter()
        .position(|c| matches!(c, b'\n' | b'\r'))
        .map_or(query.len(), |p| location + p);
    let line = &query[start..end];
    // `Utf8Proc::RenderWidth`: control characters take no room
    let width = |c: u8| usize::from(!c.is_ascii_control());
    let natural_break = |c: u8| is_operator(c) || is_space_byte(c);
    let epos = location - start;
    let line_start = start;
    let (mut truncate_beginning, mut truncate_end) = (false, false);
    let mut spos = 0;
    let mut rendered = 0;
    let mut i = epos;
    while i > 0 {
        rendered += width(line[i]);
        if rendered >= HALF_WIDTH {
            let scan_start = i.saturating_sub(4);
            let scan_end = (i + 4).min(epos);
            if let Some(k) = (scan_start..scan_end).find(|&k| natural_break(line[k])) {
                i = k;
            }
            truncate_beginning = true;
            start += i;
            spos = i;
            break;
        }
        i -= 1;
    }
    rendered = 0;
    for mut i in epos..line.len() {
        rendered += width(line[i]);
        if rendered >= HALF_WIDTH {
            let scan_start = if i > epos + 4 { i - 4 } else { epos };
            let scan_end = (i + 4).min(line.len());
            if let Some(k) = (scan_start..scan_end).find(|&k| natural_break(line[k])) {
                i = k;
            }
            truncate_end = true;
            end = line_start + i;
            break;
        }
    }
    let indicator = format!("LINE {line_number}: ");
    let begin = if truncate_beginning { "..." } else { "" };
    let tail = if truncate_end { "..." } else { "" };
    let caret =
        line[spos..epos].iter().map(|&c| width(c)).sum::<usize>() + indicator.len() + begin.len();
    format!(
        "{message}\n\n{indicator}{begin}{}{tail}\n{}^",
        &sql[start..end],
        " ".repeat(caret)
    )
}

/// `StringUtil::CharacterIsSpace`.
fn is_space_byte(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// `CSVOption<char>::FormatValueInternal`.
fn char_text(c: u8) -> String {
    if c == 0 {
        "(empty)".to_owned()
    } else {
        char::from(c).to_string()
    }
}

/// `CSVReaderOptions::ToString`: the options as an error prints them.
fn options_text(path: &str, dialect: &Dialect, new_line: Option<NewLine>, header: bool) -> String {
    let new_line = new_line.map_or("Single-Line File", NewLine::text);
    format!(
        "  file = {path}\n  delimiter = {} (Set By User)\n  quote = {} (Auto-Detected)\n  escape = {} \
         (Auto-Detected)\n  new_line = {new_line} (Auto-Detected)\n  header = {header} (Auto-Detected)\n  \
         skip_rows = 0 (Auto-Detected)\n  comment = {} (Auto-Detected)\n  strict_mode = true (Auto-Detected)\n  \
         date_format =  (Auto-Detected)\n  timestamp_format =  (Auto-Detected)\n  null_padding = 1\n  \
         sample_size = 20480\n  ignore_errors = false\n  all_varchar = 1\n",
        char_text(dialect.delimiter),
        char_text(dialect.quote),
        char_text(dialect.escape),
        char_text(dialect.comment),
    )
}

/// `Utf8Proc::MakeValid`: each byte that does not start a valid UTF-8 sequence becomes `?`.
fn make_valid(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    let mut rest = bytes;
    loop {
        match std::str::from_utf8(rest) {
            Ok(valid) => {
                out.push_str(valid);
                return out;
            }
            Err(e) => {
                let (valid, after) = rest.split_at(e.valid_up_to());
                out.push_str(std::str::from_utf8(valid).unwrap_or_default());
                let bad = e.error_len().unwrap_or(after.len());
                out.extend(std::iter::repeat_n('?', bad));
                rest = &after[bad..];
            }
        }
    }
}

/// The options an error prints and whether it is raised while binding.
struct Report<'a> {
    path: &'a str,
    dialect: Dialect,
    new_line: Option<NewLine>,
    header: bool,
    num_cols: usize,
    at_bind: bool,
}

impl Report<'_> {
    /// `CSVError(...)` for a line: the message, the fixes, the options; with the line number and the line
    /// when the error kind prints them (`CSVErrorHandler::ThrowError`).
    fn line_message(&self, message: &str, fixes: &str, line: Option<(usize, &[u8])>) -> CsvError {
        let mut text = String::new();
        if let Some((line, csv_row)) = line {
            text.push_str(&format!("CSV Error on Line: {line}\n"));
            let csv_row = &csv_row[..csv_row.len().min(10_000)];
            if !csv_row.is_empty() {
                text.push_str(&format!("Original Line: {}\n", make_valid(csv_row)));
            }
        }
        text.push_str(&format!(
            "{message}\n{fixes}\n{}\n",
            options_text(self.path, &self.dialect, self.new_line, self.header)
        ));
        CsvError::invalid_input(text, self.at_bind)
    }
}

const STRICT_FIX: &str = "* Disable the parser's strict mode (strict_mode=false) to allow reading rows that do not \
                          comply with the CSV standard.\n";

impl ErrorReport for Report<'_> {
    fn line_error(
        &self,
        kind: LineErrorKind,
        line: usize,
        csv_row: &[u8],
        column: usize,
    ) -> CsvError {
        match kind {
            LineErrorKind::TooManyColumns => self.line_message(
                &format!(
                    "Expected Number of Columns: {} Found: {}",
                    self.num_cols,
                    column + 1
                ),
                &format!(
                    "Possible fixes:\n{STRICT_FIX}* Enable ignore errors (ignore_errors=true) to skip this row\n"
                ),
                Some((line, csv_row)),
            ),
            LineErrorKind::UnterminatedQuotes => self.line_message(
                "Value with unterminated quote found.\n",
                &format!(
                    "Possible fixes:\n{STRICT_FIX}* Enable ignore errors (ignore_errors=true) to skip this \
                     row\n* Set quote to empty or to a different value (e.g., quote='')\n"
                ),
                Some((line, csv_row)),
            ),
            LineErrorKind::InvalidEncoding => self.line_message(
                "Invalid unicode (byte sequence mismatch) detected. This file is not utf-8 encoded.\n",
                "Possible Solution: Set the correct encoding, if available, to read this CSV File (e.g., \
                 encoding='UTF-16')\nPossible Solution: Enable ignore errors (ignore_errors=true) to skip \
                 this row\n",
                Some((line, csv_row)),
            ),
        }
    }

    fn invalid_state(&self, _line: usize, _csv_row: &[u8], _column: usize) -> CsvError {
        self.line_message(
            "The CSV Parser state machine reached an invalid state.\nThis can happen when is not possible to \
             parse your CSV File with the given options, or the CSV File is not RFC 4180 compliant ",
            &format!("Possible fixes:\n{STRICT_FIX}"),
            None,
        )
    }

    fn null_padding_fail(&self, line: usize) -> CsvError {
        CsvError {
            class: "Error",
            message: format!(
                "CSV Error on Line: {line}\n The parallel scanner does not support null_padding in \
                 conjunction with quoted new lines. Please disable the parallel csv reader with \
                 parallel=false\n{}",
                options_text(self.path, &self.dialect, self.new_line, self.header)
            ),
            at_bind: self.at_bind,
        }
    }
}

/// `CSVError::SniffingError`.
fn sniffing_error(path: &str, delimiter: u8, types: bool) -> CsvError {
    let candidates = sniff::QUOTE_ESCAPE
        .iter()
        .map(|&(q, e)| {
            let q = if q == 0 {
                "(no quote)".to_owned()
            } else {
                char::from(q).to_string()
            };
            let e = if e == 0 {
                "(no escape)".to_owned()
            } else {
                char::from(e).to_string()
            };
            format!("['{q}','{e}']")
        })
        .collect::<Vec<_>>()
        .join(",");
    let delimiter = char::from(delimiter);
    CsvError::invalid_input(
        format!(
            "Error when sniffing file \"{path}\".\nIt was not possible to automatically detect the CSV parsing \
             {}\nThe search space used was:\nDelimiter Candidates: '{delimiter}'\nQuote/Escape Candidates: \
             {candidates}\nComment Candidates: '\\0', '#'\nEncoding: utf-8\nPossible fixes:\n{STRICT_FIX}* \
             Make sure you are using the correct file encoding. If not, set it (e.g., encoding = 'utf-16').\n* \
             Delimiter is set to '{delimiter}'. Consider unsetting it.\n* Set quote (e.g., quote='\"')\n* Set \
             escape (e.g., escape='\"')\n* Set comment (e.g., comment='#')\n* Set skip (skip=${{n}}) to skip \
             ${{n}} lines at the top of the file\n* Enable ignore errors (ignore_errors=true) to ignore \
             potential errors\n* Check you are using the correct file compression, otherwise set it (e.g., \
             compression = 'zstd')\n* Be sure that the maximum line size is set to an appropriate value, \
             otherwise set it (e.g., max_line_size=10000000)\n",
            if types { "types" } else { "dialect" }
        ),
        true,
    )
}

/// The sniffer's options before it decides anything, as an error raised while sniffing prints them.
fn sniffing_report(path: &str, delimiter: u8) -> Report<'_> {
    Report {
        path,
        dialect: Dialect {
            delimiter,
            quote: b'"',
            escape: b'"',
            comment: 0,
            new_line: NewLine::SingleN,
        },
        new_line: None,
        header: false,
        num_cols: 0,
        at_bind: true,
    }
}

/// `read_csv_auto`'s binding: the sniffer's result for `buf` (the file at `path`) with `delimiter`.
///
/// # Errors
/// The `InvalidInputException` DuckDB raises when no dialect or types fit, or the first chunk of a
/// candidate holds invalid UTF-8 or a stray quote.
pub(crate) fn sniff(buf: &[u8], delimiter: u8, path: &str) -> Result<Sniffed, CsvError> {
    match sniff::sniff(buf, delimiter, &sniffing_report(path, delimiter))? {
        Ok(sniffed) => Ok(sniffed),
        Err(sniff::SniffFailure::Dialect) => Err(sniffing_error(path, delimiter, false)),
        Err(sniff::SniffFailure::Types) => Err(sniffing_error(path, delimiter, true)),
    }
}

/// A table as `read_csv_auto` returns it: the column names, and per row a value (`None` is `NULL`) for each.
pub(crate) struct CsvTable {
    pub(crate) names: Vec<String>,
    pub(crate) rows: Vec<Vec<Option<String>>>,
}

/// `SELECT * FROM read_csv_auto(?, all_varchar=true, delim=<delimiter>, null_padding=true)` over `buf`, the
/// file at `path`.
///
/// # Errors
/// What [`sniff`] raises, and the first error of the scan (raised when the query runs).
pub(crate) fn read_csv_auto(buf: &[u8], delimiter: u8, path: &str) -> Result<CsvTable, CsvError> {
    let sniffed = sniff(buf, delimiter, path)?;
    let rows = read_sniffed(buf, &sniffed, path)?;
    Ok(CsvTable {
        names: sniffed.names,
        rows,
    })
}

/// The scan of a file `sniff` has read: every row after the header.
///
/// # Errors
/// The first error of the scan.
pub(crate) fn read_sniffed(
    buf: &[u8],
    sniffed: &Sniffed,
    path: &str,
) -> Result<Vec<Vec<Option<String>>>, CsvError> {
    let machine = Machine::new(sniffed.dialect);
    let report = Report {
        path,
        dialect: sniffed.dialect,
        new_line: Some(sniffed.dialect.new_line),
        header: sniffed.header,
        num_cols: sniffed.names.len(),
        at_bind: false,
    };
    let (start, header_lines) = if sniffed.header {
        scan::skip_rows(buf, &machine, 1)
    } else {
        (0, 0)
    };
    let rows = scan::read_rows(
        buf,
        &machine,
        sniffed.names.len(),
        start,
        header_lines,
        &report,
    )?;
    Ok(rows
        .into_iter()
        .map(|row| {
            row.into_iter()
                .map(|cell| cell.map(|v| String::from_utf8(v).unwrap_or_default()))
                .collect()
        })
        .collect())
}

// ─── the join path ───────────────────────────────────────────────────────────

/// `lookup_index._duckdb_read_expr` for a CSV or TSV table (L141-145): the delimiter is a literal tab
/// in the TSV query.
fn read_expr(format: Format) -> &'static str {
    if format == Format::Tsv {
        "SELECT * FROM read_csv_auto(?, all_varchar=true, delim='\t', null_padding=true)"
    } else {
        "SELECT * FROM read_csv_auto(?, all_varchar=true, delim=',', null_padding=true)"
    }
}

/// `lookup_index._duckdb_read_expr` for a CSV, TSV or JSON table (L134-149).
fn lookup_read_expr(format: Format) -> &'static str {
    if format == Format::Json {
        "SELECT CAST(columns(*) AS VARCHAR) FROM read_json_auto(?)"
    } else {
        read_expr(format)
    }
}

/// The words DuckDB's parser (1.5) refuses as a bare table or column name, in any case: the
/// `reserved` and `type_function` keywords of `duckdb_keywords()` but for `columns`, `generated`,
/// `map`, `struct` and `try_cast`.
const UNUSABLE_NAMES: [&str; 105] = [
    "all",
    "analyse",
    "analyze",
    "and",
    "anti",
    "any",
    "array",
    "as",
    "asc",
    "asof",
    "asymmetric",
    "at",
    "authorization",
    "binary",
    "both",
    "by",
    "case",
    "cast",
    "check",
    "collate",
    "collation",
    "column",
    "concurrently",
    "constraint",
    "create",
    "cross",
    "default",
    "deferrable",
    "desc",
    "describe",
    "distinct",
    "do",
    "else",
    "end",
    "except",
    "false",
    "fetch",
    "for",
    "foreign",
    "freeze",
    "from",
    "full",
    "glob",
    "group",
    "having",
    "ilike",
    "in",
    "initially",
    "inner",
    "intersect",
    "into",
    "is",
    "isnull",
    "join",
    "lambda",
    "lateral",
    "leading",
    "left",
    "like",
    "limit",
    "natural",
    "not",
    "notnull",
    "null",
    "offset",
    "on",
    "only",
    "or",
    "order",
    "outer",
    "overlaps",
    "pivot",
    "pivot_longer",
    "pivot_wider",
    "placing",
    "positional",
    "primary",
    "qualify",
    "references",
    "returning",
    "right",
    "select",
    "semi",
    "show",
    "similar",
    "some",
    "summarize",
    "symmetric",
    "table",
    "tablesample",
    "then",
    "to",
    "trailing",
    "true",
    "union",
    "unique",
    "unpack",
    "unpivot",
    "using",
    "variadic",
    "verbose",
    "when",
    "where",
    "window",
    "with",
];

/// Of [`UNUSABLE_NAMES`], those the parser accepts as the start of an expression, so that as the
/// column of `CREATE INDEX ... ({key})` it reports the `)` after it instead.
const REPORTED_AT_THE_PAREN: [&str; 27] = [
    "asof",
    "at",
    "authorization",
    "binary",
    "cast",
    "collation",
    "concurrently",
    "cross",
    "freeze",
    "full",
    "glob",
    "ilike",
    "inner",
    "is",
    "isnull",
    "join",
    "left",
    "like",
    "natural",
    "notnull",
    "outer",
    "overlaps",
    "positional",
    "right",
    "similar",
    "tablesample",
    "verbose",
];

fn is_one_of(name: &str, words: &[&str]) -> bool {
    words.iter().any(|word| word.eq_ignore_ascii_case(name))
}

/// DuckDB's `ParserException` for `sql`, which it cannot parse at byte `location` (`token`).
fn parser_error(sql: &str, token: &str, location: usize) -> anyhow::Error {
    let message = format!("Parser Error: syntax error at or near \"{token}\"");
    anyhow::anyhow!(
        "_duckdb.ParserException: {}",
        query_context(sql, &message, location)
    )
}

/// `lookup_index._validate_identifier` (L128-132): a join's table and keys must match
/// `^[a-zA-Z_][a-zA-Z0-9_]*$`, checked by `LookupIndex.register_table` and by the join engine's
/// `_build_join_sql` before either reads the table.
pub(crate) fn validate_identifier(name: &str) -> anyhow::Result<()> {
    let mut chars = name.chars();
    let valid = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    anyhow::ensure!(
        valid,
        "ValueError: Invalid identifier: {}",
        linkml_map_core::pyfmt::py_repr_str(name)
    );
    Ok(())
}

/// PARITY: `LookupIndex.register_table` (L206-209) runs `CREATE OR REPLACE TABLE {name} AS ...`
/// with the name unquoted, so DuckDB's parser refuses a name that is a keyword before the file is
/// read. Suggested upstream issue: quote the identifiers, as the join engine does.
pub(crate) fn check_create_table(name: &str, format: Format) -> anyhow::Result<()> {
    if !is_one_of(name, &UNUSABLE_NAMES) {
        return Ok(());
    }
    let prefix = "CREATE OR REPLACE TABLE ";
    let sql = format!("{prefix}{name} AS {}", lookup_read_expr(format));
    Err(parser_error(&sql, name, prefix.len()))
}

/// PARITY: `LookupIndex.register_table` (L210-212) then runs
/// `CREATE INDEX IF NOT EXISTS idx_{name}_{key} ON {name} ({key})`, the key unquoted.
pub(crate) fn check_create_index(name: &str, key: &str) -> anyhow::Result<()> {
    if !is_one_of(key, &UNUSABLE_NAMES) {
        return Ok(());
    }
    let prefix = format!("CREATE INDEX IF NOT EXISTS idx_{name}_{key} ON {name} (");
    let sql = format!("{prefix}{key})");
    Err(if is_one_of(key, &REPORTED_AT_THE_PAREN) {
        parser_error(&sql, ")", prefix.len() + key.len())
    } else {
        parser_error(&sql, key, prefix.len())
    })
}

/// The statement in which upstream's DuckDB first reads a table, whose text a binding error quotes.
pub(crate) enum Statement<'a> {
    /// `join_engine._readable_columns`: `DESCRIBE SELECT ...` (the join engine's tables).
    Describe,
    /// `LookupIndex.register_table`: `CREATE OR REPLACE TABLE <name> AS SELECT ...`.
    CreateTable(&'a str),
}

impl Statement<'_> {
    fn sql(&self, format: Format) -> String {
        match self {
            Self::Describe => format!("DESCRIBE {}", read_expr(format)),
            Self::CreateTable(name) => {
                format!("CREATE OR REPLACE TABLE {name} AS {}", read_expr(format))
            }
        }
    }
}

/// The path upstream hands DuckDB for `file`: `DataLoader.get_path` resolves it; in single-file mode the
/// join engine passes `str(base_path)` (`join_engine._table_path`).
pub(crate) fn upstream_path(loader: &DataLoader, file: &Path) -> String {
    if loader.is_single_file() {
        // `str(Path(...))`: no `.` components, no repeated or trailing separators
        let normal: PathBuf = file
            .components()
            .filter(|c| !matches!(c, std::path::Component::CurDir))
            .collect();
        if normal.as_os_str().is_empty() {
            return ".".to_owned();
        }
        return normal.display().to_string();
    }
    std::fs::canonicalize(file)
        .unwrap_or_else(|_| file.to_owned())
        .display()
        .to_string()
}

fn delimiter(format: Format) -> u8 {
    if format == Format::Tsv { b'\t' } else { b',' }
}

async fn read_file(file: &Path) -> anyhow::Result<Vec<u8>> {
    tokio::fs::read(file)
        .await
        .with_context(|| format!("failed to open {}", file.display()))
}

/// Binds `statement` over the CSV/TSV `file` (DuckDB sniffs it), as `_readable_columns` does: the column
/// names.
///
/// # Errors
/// DuckDB's error when the file cannot be sniffed.
pub(crate) async fn describe(
    file: &Path,
    format: Format,
    path: &str,
    statement: &Statement<'_>,
) -> anyhow::Result<Vec<String>> {
    let buf = read_file(file).await?;
    sniff(&buf, delimiter(format), path)
        .map(|sniffed| sniffed.names)
        .map_err(|e| e.into_anyhow(&statement.sql(format)))
}

/// The rows of the CSV/TSV `file` as `statement` reads them: maps from every column name to its text or
/// `NULL`, in file order.
///
/// # Errors
/// DuckDB's error: binding (sniffing) or reading the file.
pub(crate) async fn load_table(
    file: &Path,
    format: Format,
    path: &str,
    statement: &Statement<'_>,
) -> anyhow::Result<Vec<Value>> {
    let buf = read_file(file).await?;
    let table = read_csv_auto(&buf, delimiter(format), path)
        .map_err(|e| e.into_anyhow(&statement.sql(format)))?;
    Ok(table
        .rows
        .into_iter()
        .map(|row| {
            Value::Map(
                table
                    .names
                    .iter()
                    .zip(row)
                    .map(|(name, cell)| (name.clone(), cell.map_or(Value::Null, Value::Str)))
                    .collect(),
            )
        })
        .collect())
}

#[cfg(test)]
mod tests;
