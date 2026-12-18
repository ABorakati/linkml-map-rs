//! A `datetime.date` (or `datetime.datetime`) reaching a JSON writer fails the run, as upstream
//! does.
//!
//! PyYAML builds a `date` / `datetime` from an unquoted timestamp such as `2024-01-01`, and
//! `simplejson` refuses to write one: upstream exits 1 with `TypeError: Object of type date is
//! not JSON serializable`, leaving whatever was written before the failing record. Tabular
//! writers print `str()` and succeed; a `stringification: {syntax: JSON}` raises while the slot
//! is transformed. Every expected value here was recorded from upstream linkml-map v0.6.0
//! (`linkml-map map-data`, CPython 3.12.3), and is matched exactly: exit code, stdout bytes and
//! the `-o` file's bytes (or its absence). Upstream's stderr is a Python traceback, so only the
//! `TypeError` text is checked.
//!
//! Matrix: input (a directory of YAML records, a single YAML object, a multivalued date with a
//! JSON stringification) x output format x `--chunk-size` (default, 1) x destination (stdout,
//! `-o`).

use std::process::{Command, Output};

use tempfile::{TempDir, tempdir};

const SCHEMA: &str = "\
id: https://example.org/date-json
name: date_json
prefixes:
  linkml: https://w3id.org/linkml/
imports:
  - linkml:types
default_range: string
classes:
  Person:
    attributes:
      id:
        identifier: true
      name: {}
      born:
        range: date
      stamp:
        range: datetime
      tags:
        multivalued: true
";

const SPEC: &str = "\
id: https://example.org/date-json-transform
class_derivations:
  Out:
    populated_from: Person
    slot_derivations:
      id: {populated_from: id}
      name: {populated_from: name}
      born: {populated_from: born}
      stamp: {populated_from: stamp}
";

/// As `SPEC`, plus JSON stringifications of a multivalued slot: `simplejson` refuses a date
/// inside it while the slot is transformed.
const SPEC_JSON: &str = "\
id: https://example.org/date-json-transform
class_derivations:
  Out:
    populated_from: Person
    slot_derivations:
      id: {populated_from: id}
      tags: {populated_from: tags}
      tags_json:
        populated_from: tags
        stringification: {syntax: JSON}
";

/// Three records; the second's `name` is an unquoted date.
const PEOPLE: &str = "\
- id: P1
  name: alice
- id: P2
  name: 2024-01-01
- id: P3
  name: bob
";

/// As `PEOPLE`, with a date inside the second record's `tags`.
const PEOPLE_TAGS: &str = "\
- id: P1
  name: alice
  tags: [x, y]
- id: P2
  name: bob
  tags: [2024-01-01, plain]
- id: P3
  name: carol
  tags: [z]
";

const SINGLE: &str = "\
id: r1
name: 2024-01-01
born: 1999-12-31
stamp: 2024-01-01 10:30:00+02:00
";

/// Upstream's text for the first record, which every JSON-family writer writes before the
/// failing second record.
const JSON_PREFIX: &str = "[\n{\n  \"id\": \"P1\",\n  \"name\": \"alice\"\n}";
const JSONL_PREFIX: &str = "{\"id\": \"P1\", \"name\": \"alice\"}\n";

struct Fixture {
    dir: TempDir,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("schema.yaml"), SCHEMA).unwrap();
        std::fs::write(root.join("spec.yaml"), SPEC).unwrap();
        std::fs::write(root.join("spec_json.yaml"), SPEC_JSON).unwrap();
        std::fs::create_dir(root.join("people")).unwrap();
        std::fs::write(root.join("people/Person.yaml"), PEOPLE).unwrap();
        std::fs::create_dir(root.join("tagged")).unwrap();
        std::fs::write(root.join("tagged/Person.yaml"), PEOPLE_TAGS).unwrap();
        std::fs::write(root.join("single.yaml"), SINGLE).unwrap();
        Self { dir }
    }

    /// `map-data` on `input` with `spec`, `format`, optional `--chunk-size 1`, and optionally
    /// `-o out.<format>`; returns the run and the `-o` file's bytes if it was created.
    fn run(
        &self,
        input: &str,
        spec: &str,
        format: &str,
        chunk_one: bool,
        to_file: bool,
    ) -> (Output, Option<Vec<u8>>) {
        let root = self.dir.path();
        let mut args = vec![
            "map-data",
            "-T",
            spec,
            "-s",
            "schema.yaml",
            "--source-type",
            "Person",
            "-f",
            format,
        ];
        if chunk_one {
            args.extend(["--chunk-size", "1"]);
        }
        let out_name = format!("out.{format}");
        if to_file {
            args.extend(["-o", out_name.as_str()]);
        }
        args.push(input);
        let out = Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
            .current_dir(root)
            .args(&args)
            .output()
            .unwrap();
        let file = std::fs::read(root.join(&out_name)).ok();
        (out, file)
    }
}

fn stdout(out: &Output) -> String {
    String::from_utf8(out.stdout.clone()).unwrap()
}

/// Every run that reaches `simplejson` with a date: exit 1, the upstream prefix on stdout and in
/// the `-o` file, and the `TypeError` on stderr.
fn assert_refused(f: &Fixture, input: &str, spec: &str, format: &str, prefix: &str, message: &str) {
    for chunk_one in [false, true] {
        let case = format!("{format} chunk_one={chunk_one}");
        let (out, _) = f.run(input, spec, format, chunk_one, false);
        assert_eq!(out.status.code(), Some(1), "{case}");
        assert_eq!(stdout(&out), prefix, "{case} stdout");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains(message), "{case}: {stderr}");

        let (out, file) = f.run(input, spec, format, chunk_one, true);
        assert_eq!(out.status.code(), Some(1), "{case} -o");
        assert_eq!(file.as_deref(), Some(prefix.as_bytes()), "{case} -o file");
    }
}

const JSON_MESSAGE: &str = "TypeError: Object of type date is not JSON serializable";

#[test]
fn json_and_jsonl_stop_at_the_first_date_record() {
    let f = Fixture::new();
    assert_refused(&f, "people", "spec.yaml", "json", JSON_PREFIX, JSON_MESSAGE);
    assert_refused(
        &f,
        "people",
        "spec.yaml",
        "jsonl",
        JSONL_PREFIX,
        JSON_MESSAGE,
    );
}

#[test]
fn yaml_tsv_and_csv_write_the_date_as_upstream_does() {
    let f = Fixture::new();
    let expected = [
        (
            "yaml",
            "id: P1\nname: alice\n---\nid: P2\nname: 2024-01-01\n---\nid: P3\nname: bob\n",
        ),
        (
            "tsv",
            "id\tname\tborn\tstamp\nP1\talice\t\t\nP2\t2024-01-01\t\t\nP3\tbob\t\t\n",
        ),
        (
            "csv",
            "id,name,born,stamp\nP1,alice,,\nP2,2024-01-01,,\nP3,bob,,\n",
        ),
    ];
    for (format, text) in expected {
        for chunk_one in [false, true] {
            let (out, _) = f.run("people", "spec.yaml", format, chunk_one, false);
            assert_eq!(out.status.code(), Some(0), "{format} {chunk_one}");
            assert_eq!(stdout(&out), text, "{format} {chunk_one}");
            let (out, file) = f.run("people", "spec.yaml", format, chunk_one, true);
            assert_eq!(out.status.code(), Some(0));
            assert_eq!(file.as_deref(), Some(text.as_bytes()), "{format} -o");
        }
    }
}

#[test]
fn a_single_object_with_a_date_is_refused_by_json_but_not_by_the_tables() {
    let f = Fixture::new();
    // Single objects are dumped whole: nothing is written before the failure, and a
    // `-o` file is not created.
    for format in ["json", "jsonl"] {
        for chunk_one in [false, true] {
            let (out, file) = f.run("single.yaml", "spec.yaml", format, chunk_one, true);
            assert_eq!(out.status.code(), Some(1), "{format}");
            assert_eq!(stdout(&out), "", "{format}");
            assert_eq!(file, None, "{format} -o file");
            assert!(
                String::from_utf8_lossy(&out.stderr).contains(JSON_MESSAGE),
                "{format}"
            );
        }
    }
    let tables = [
        (
            "yaml",
            "id: r1\nname: 2024-01-01\nborn: 1999-12-31\nstamp: 2024-01-01 10:30:00+02:00\n",
        ),
        (
            "tsv",
            "id\tname\tborn\tstamp\nr1\t2024-01-01\t1999-12-31\t2024-01-01 10:30:00+02:00\n",
        ),
        (
            "csv",
            "id,name,born,stamp\nr1,2024-01-01,1999-12-31,2024-01-01 10:30:00+02:00\n",
        ),
    ];
    for (format, text) in tables {
        let (out, _) = f.run("single.yaml", "spec.yaml", format, false, false);
        assert_eq!(out.status.code(), Some(0), "{format}");
        assert_eq!(stdout(&out), text, "{format}");
    }
}

#[test]
fn a_date_in_a_multivalued_slot_fails_its_json_stringification_during_the_transform() {
    let f = Fixture::new();
    // `tags_json` raises while P2 is transformed, for every format. With the default chunk
    // nothing is written; with `--chunk-size 1` the first record is.
    for format in ["json", "jsonl", "yaml", "tsv", "csv"] {
        for chunk_one in [false, true] {
            let (out, _) = f.run("tagged", "spec_json.yaml", format, chunk_one, false);
            assert_eq!(out.status.code(), Some(1), "{format} {chunk_one}");
            assert!(
                String::from_utf8_lossy(&out.stderr)
                    .contains("Object of type date is not JSON serializable"),
                "{format} {chunk_one}"
            );
            // Upstream creates the `-o` file before the run fails, empty unless a chunk
            // was written.
            let expected_stdout = match (format, chunk_one) {
                (_, false) => "",
                ("json", true) => {
                    "[\n{\n  \"id\": \"P1\",\n  \"tags\": [\n    \"x\",\n    \"y\"\n  ],\n  \"tags_json\": \"[\\\"x\\\", \\\"y\\\"]\"\n}"
                }
                ("jsonl", true) => {
                    "{\"id\": \"P1\", \"tags\": [\"x\", \"y\"], \"tags_json\": \"[\\\"x\\\", \\\"y\\\"]\"}\n"
                }
                ("yaml", true) => "id: P1\ntags:\n- x\n- y\ntags_json: '[\"x\", \"y\"]'\n",
                ("tsv", true) => {
                    "id\ttags\ttags_json\nP1\t\"[\"\"x\"\", \"\"y\"\"]\"\t\"[\"\"x\"\", \"\"y\"\"]\"\n"
                }
                _ => {
                    "id,tags,tags_json\nP1,\"[\"\"x\"\", \"\"y\"\"]\",\"[\"\"x\"\", \"\"y\"\"]\"\n"
                }
            };
            assert_eq!(stdout(&out), expected_stdout, "{format} {chunk_one}");
            let (out, file) = f.run("tagged", "spec_json.yaml", format, chunk_one, true);
            assert_eq!(out.status.code(), Some(1), "{format} {chunk_one} -o");
            assert_eq!(
                file.as_deref(),
                Some(expected_stdout.as_bytes()),
                "{format} {chunk_one} -o"
            );
        }
    }
}

#[cfg(feature = "columnar")]
#[test]
fn parquet_and_duckdb_refuse_a_date_and_leave_no_artifact() {
    let f = Fixture::new();
    for format in ["parquet", "duckdb"] {
        for chunk_one in [false, true] {
            let (out, file) = f.run("people", "spec.yaml", format, chunk_one, true);
            assert_eq!(out.status.code(), Some(1), "{format} {chunk_one}");
            assert_eq!(stdout(&out), "", "{format} {chunk_one}");
            assert_eq!(file, None, "{format} {chunk_one} -o file");
            assert!(
                String::from_utf8_lossy(&out.stderr).contains(JSON_MESSAGE),
                "{format} {chunk_one}"
            );
        }
    }
}
