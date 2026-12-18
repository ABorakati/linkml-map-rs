//! DuckDB 1.5.6's SQL error text, for the messages the engine raises when a join's table is missing.
//!
//! DuckDB prints a failed statement as `<message>` followed by a blank line, `LINE 1: <sql>` (the line of
//! the statement holding the error, cut to about 60 columns either side) and a caret under the error's
//! position (`QueryErrorContext::Format`). The CSV reader and the join lookups both raise such errors, so
//! the helpers live here, with no dependency on the pipeline.
//!
//! PARITY-GAP: DuckDB's `Did you mean "..."?` suggestion for a missing table is not reproduced. It is
//! chosen from DuckDB's catalog (views and table functions) by a similarity measure that probing against
//! DuckDB 1.5.6 did not recover (see `tests/differential/corpus/*/expected_divergence.md`), so a missing
//! table never names a suggestion.

/// `StringUtil::CharacterIsOperator`.
pub fn is_operator(c: u8) -> bool {
    c != b'_' && matches!(c, b'!'..=b'/' | b':'..=b'@' | b'['..=b'`' | b'{'..=b'~')
}

/// `QueryErrorContext::Format` for an ASCII query: the line of `sql` holding `location`, cut to about 60
/// columns either side (at a space or operator near the cut), and a caret under `location`.
pub fn query_context(sql: &str, message: &str, location: usize) -> String {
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
pub fn is_space_byte(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// The words DuckDB's parser (1.5) refuses as a bare table or column name, in any case: the
/// `reserved` and `type_function` keywords of `duckdb_keywords()` but for `columns`, `generated`,
/// `map`, `struct` and `try_cast`.
pub const UNUSABLE_NAMES: [&str; 105] = [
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

pub fn is_one_of(name: &str, words: &[&str]) -> bool {
    words.iter().any(|word| word.eq_ignore_ascii_case(name))
}

/// The DuckDB error for `LookupIndex.lookup_row`'s `SELECT * FROM {table} WHERE {key} = $1 LIMIT 1`
/// when no table `table` is registered, as `(exception class, message)`: the text after
/// `_duckdb.<class>: `.
///
/// A keyword is a syntax error at the table name (`Parser Error`), not a missing catalog entry. Otherwise
/// the catalog error names the table; see the module note for the suggestion DuckDB adds and this does not.
pub fn missing_table_error(table: &str, key: &str) -> (&'static str, String) {
    const PREFIX: &str = "SELECT * FROM ";
    let sql = format!("{PREFIX}{table} WHERE {key} = $1 LIMIT 1");
    if is_one_of(table, &UNUSABLE_NAMES) {
        let message = format!("Parser Error: syntax error at or near \"{table}\"");
        return (
            "ParserException",
            query_context(&sql, &message, PREFIX.len()),
        );
    }
    let message = format!("Catalog Error: Table with name {table} does not exist!");
    (
        "CatalogException",
        query_context(&sql, &message, PREFIX.len()),
    )
}

#[cfg(test)]
mod tests {
    use super::missing_table_error;

    /// DuckDB 1.5.6's text for `SELECT * FROM V WHERE id = $1 LIMIT 1`: no similar name, so no suggestion.
    #[test]
    fn missing_table_without_a_suggestion_matches_duckdb() {
        assert_eq!(
            missing_table_error("V", "id"),
            (
                "CatalogException",
                "Catalog Error: Table with name V does not exist!\n\n\
                 LINE 1: SELECT * FROM V WHERE id = $1 LIMIT 1\n\
                 \x20                     ^"
                    .to_owned()
            )
        );
    }

    /// A keyword as the table name is a syntax error at the name, as DuckDB reports it.
    #[test]
    fn keyword_table_is_a_parser_error_at_the_name() {
        assert_eq!(
            missing_table_error("Order", "id"),
            (
                "ParserException",
                "Parser Error: syntax error at or near \"Order\"\n\n\
                 LINE 1: SELECT * FROM Order WHERE id = $1 LIMIT 1\n\
                 \x20                     ^"
                    .to_owned()
            )
        );
    }
}
