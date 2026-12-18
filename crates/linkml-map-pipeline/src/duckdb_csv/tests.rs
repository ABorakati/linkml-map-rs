//! Replays files DuckDB 1.5.6 read (`tests/differential/csv_sniff.py`): the names, the rows, the sniffed
//! dialect and the errors must be DuckDB's.

use serde_json::Value;

use super::{CsvError, read_csv_auto, sniff};

/// The query `csv_sniff.py` runs, whose text a binding error quotes.
fn oracle_sql(delimiter: u8) -> String {
    let d = if delimiter == b'\t' {
        "\\t".to_owned()
    } else {
        char::from(delimiter).to_string()
    };
    format!("SELECT * FROM read_csv_auto(?, all_varchar=true, delim=E'{d}', null_padding=true)")
}

fn base64(text: &str) -> Vec<u8> {
    let value = |c: u8| match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        _ => 63,
    };
    let digits: Vec<u8> = text.bytes().filter(|c| *c != b'=').map(value).collect();
    let mut out = Vec::with_capacity(digits.len() * 3 / 4);
    for chunk in digits.chunks(4) {
        let mut n = 0u32;
        for (i, d) in chunk.iter().enumerate() {
            n |= u32::from(*d) << (18 - 6 * i);
        }
        for i in 0..chunk.len().saturating_sub(1) {
            out.push((n >> (16 - 8 * i)) as u8);
        }
    }
    out
}

fn char_text(c: u8) -> String {
    super::char_text(c)
}

/// The differences between DuckDB's record and the port, one line each.
fn check(record: &Value) -> Vec<String> {
    let id = record["id"].as_str().unwrap_or_default();
    let delimiter = record["delim"].as_str().unwrap_or(",").as_bytes()[0];
    let data = base64(record["data"].as_str().unwrap_or_default());
    let mut problems = Vec::new();
    let sniff_want = &record["sniff"];
    if sniff_want.get("error").is_none()
        && let Ok(got) = sniff(&data, delimiter, "<PATH>")
    {
        let d = got.dialect;
        let got_tuple = (
            char_text(d.quote),
            char_text(d.escape),
            d.new_line.text().to_owned(),
            char_text(d.comment),
            got.header,
        );
        let want_tuple = (
            sniff_want["quote"].as_str().unwrap_or_default().to_owned(),
            sniff_want["escape"].as_str().unwrap_or_default().to_owned(),
            sniff_want["newline"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            sniff_want["comment"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            sniff_want["header"].as_bool().unwrap_or_default(),
        );
        // `sniff_csv` prints the new line of a file without one as `\n` too
        if got_tuple != want_tuple {
            problems.push(format!(
                "{id}: dialect {got_tuple:?}, DuckDB {want_tuple:?}"
            ));
        }
    }
    match (
        read_csv_auto(&data, delimiter, "<PATH>"),
        record.get("error"),
    ) {
        (Ok(table), None) => {
            let names: Vec<&str> = record["names"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            if table.names != names {
                problems.push(format!("{id}: names {:?}, DuckDB {names:?}", table.names));
            }
            let rows: Vec<Vec<Option<String>>> = record["rows"]
                .as_array()
                .map(|rows| {
                    rows.iter()
                        .map(|row| {
                            row.as_array()
                                .map(|cells| {
                                    cells
                                        .iter()
                                        .map(|c| c.as_str().map(str::to_owned))
                                        .collect()
                                })
                                .unwrap_or_default()
                        })
                        .collect()
                })
                .unwrap_or_default();
            if table.rows != rows {
                let at = table.rows.iter().zip(&rows).position(|(a, b)| a != b);
                problems.push(format!(
                    "{id}: rows differ ({} vs DuckDB {}) first at {at:?}: {:?} vs {:?}",
                    table.rows.len(),
                    rows.len(),
                    at.and_then(|i| table.rows.get(i)),
                    at.and_then(|i| rows.get(i)),
                ));
            }
        }
        (Err(e), Some(want)) => {
            let CsvError { class, .. } = e.clone();
            let got = e.into_anyhow(&oracle_sql(delimiter)).to_string();
            let want_class = want["class"].as_str().unwrap_or_default();
            // `csv_sniff.py` streams its `SELECT`, so an error DuckDB meets after the first result chunk
            // is ready comes wrapped; upstream's `CREATE TABLE ... AS` runs to completion and never
            // sees the wrapper (see the module docs, "Not modelled").
            let msg = want["msg"].as_str().unwrap_or_default();
            let msg = msg
                .strip_prefix(
                    "Invalid Input Error: Attempting to execute an unsuccessful or closed pending query result\nError: ",
                )
                .unwrap_or(msg);
            let want = format!("_duckdb.{want_class}: {msg}");
            if got != want {
                problems.push(format!(
                    "{id}: error ({class})\n{got}\n--- DuckDB ---\n{want}"
                ));
            }
        }
        (Ok(_), Some(want)) => problems.push(format!("{id}: read, DuckDB raised {want}")),
        (Err(e), None) => problems.push(format!("{id}: raised {e}, DuckDB read it")),
    }
    problems
}

fn replay(jsonl: &str) -> (usize, Vec<String>) {
    let mut count = 0;
    let mut problems = Vec::new();
    for line in jsonl.lines().filter(|l| !l.trim().is_empty()) {
        let record: Value = serde_json::from_str(line).expect("valid JSON");
        count += 1;
        problems.extend(check(&record));
    }
    (count, problems)
}

#[test]
fn replays_duckdbs_reads() {
    let (count, problems) = replay(include_str!("oracle.jsonl"));
    assert!(count > 0);
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// `DUCKDB_CSV_ORACLE=a.jsonl,b.jsonl` replays bigger files written by `tests/differential/csv_sniff.py`.
#[test]
#[ignore = "needs DUCKDB_CSV_ORACLE"]
fn replays_local_oracle_files() {
    let paths = std::env::var("DUCKDB_CSV_ORACLE").expect("DUCKDB_CSV_ORACLE");
    let mut total = 0;
    let mut problems = Vec::new();
    for path in paths.split(',') {
        let (count, mut p) = replay(&std::fs::read_to_string(path).expect("oracle file"));
        total += count;
        problems.append(&mut p);
    }
    let shown: Vec<&String> = problems.iter().take(40).collect();
    let shown: Vec<&str> = shown.iter().map(|s| s.as_str()).collect();
    assert!(
        problems.is_empty(),
        "{} of {total} files differ:\n{}",
        problems.len(),
        shown.join("\n")
    );
    eprintln!("{total} files agree");
}

#[test]
fn single_quotes_are_sniffed() {
    let table = read_csv_auto(b"id,person_ref,name\no1,,'q'\n", b',', "x").unwrap();
    assert_eq!(table.names, ["id", "person_ref", "name"]);
    assert_eq!(
        table.rows,
        [vec![Some("o1".to_owned()), None, Some("q".to_owned())]]
    );
}

#[test]
fn a_bom_is_dropped_and_leading_spaces_are_kept() {
    let table = read_csv_auto(b"\xef\xbb\xbfid,name\na,  b\n", b',', "x").unwrap();
    assert_eq!(table.names, ["id", "name"]);
    assert_eq!(
        table.rows,
        [vec![Some("a".to_owned()), Some("  b".to_owned())]]
    );
}

#[test]
fn query_context_points_at_the_reader() {
    let sql =
        "DESCRIBE SELECT * FROM read_csv_auto(?, all_varchar=true, delim=',', null_padding=true)";
    let text = super::query_context(sql, "m", sql.find("read_csv_auto").unwrap());
    assert_eq!(
        text,
        "m\n\nLINE 1: DESCRIBE SELECT * FROM read_csv_auto(?, all_varchar=true, delim=',', null_padding...\n                               ^"
    );
}
