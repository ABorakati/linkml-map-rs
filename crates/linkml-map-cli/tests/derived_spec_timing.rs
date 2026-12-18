//! When upstream's `Transformer.derived_specification` fails (`induce_missing_values`, or the
//! synthesis of implicit joins), and which other error wins when there are two.
//!
//! `derived_specification` (transformer.py L316-338) is lazy and is not cached when it fails;
//! `_pre_flight_validate` only reports its error. Table and directory input read it when the
//! writer pulls the first chunk of `transform_spec` (engine.py L138): after `_require_identifiers`,
//! `DataLoader(...)`, the output-format and columnar checks and `-O` validation, and before
//! "No input data", constants-only blocks and any row. Single-object input reads it only when
//! `map_object` looks a derivation up (a mapping of a class, or any value of an enum), after the
//! input is parsed and indexed; the columnar check follows the mapping. Its `ValueError` is not a
//! `TransformationError`, so `--continue-on-error` does not catch it (cli.py L401-407).
//!
//! Every expectation was produced by upstream `linkml-map` v0.6.0 (`linkml-map map-data`) on the
//! same files.

use std::path::Path;
use std::process::{Command, Output};

use tempfile::tempdir;

const SCHEMA: &str = "\
id: https://example.org/s
name: s
prefixes: {linkml: https://w3id.org/linkml/}
default_prefix: s
default_range: string
imports: [linkml:types]
enums:
  Kind:
    permissible_values: {a: {}, b: {}}
classes:
  Person:
    attributes:
      id: {identifier: true}
      name: {}
  Reading:
    attributes:
      id: {identifier: true}
      score: {}
";

const TARGET: &str = "\
id: https://example.org/t
name: t
prefixes: {linkml: https://w3id.org/linkml/}
default_prefix: t
default_range: string
imports: [linkml:types]
classes:
  Agent:
    attributes:
      id: {identifier: true}
      x: {}
";

/// `induce_missing_values` fails: `nosuch` is no slot of `Person`.
const INDUCE: &str = "\
class_derivations:
  Agent:
    populated_from: Person
    slot_derivations:
      id: {}
      x: {populated_from: nosuch}
";

/// Join synthesis fails: a top-level slot derivation cannot host a join.
const UNHOSTABLE: &str = "\
slot_derivations:
  bad:
    expr: '{Reading.score}'
class_derivations:
  Agent:
    populated_from: Person
    slot_derivations:
      id: {}
";

const INDUCE_MESSAGE: &str = "ValueError: No such slot nosuch as an attribute of Person \
                              ancestors or as a slot definition in the schema";
const UNHOSTABLE_MESSAGE: &str = "Cross-table reference(s) ['Reading'] in top-level \
                                  slot_derivation 'bad' cannot be joined: only class_derivations \
                                  can host joins";
const MISSING_ID: &str = "Class derivation 'Agent' does not derive identifier slot 'id' and \
                          mint_ids is not true; derive it explicitly or set mint_ids: true";

/// Remove the line `remove` from `spec` (to drop the `id` derivation) and append `extra`.
fn edit(spec: &str, remove: &str, extra: &str) -> String {
    let kept: String = spec
        .lines()
        .filter(|line| line.trim() != remove)
        .map(|line| format!("{line}\n"))
        .collect();
    format!("{kept}{extra}")
}

/// Run `map-data` in `dir` on `input` with the schemas above, `spec` and `extra` arguments.
fn map_data(dir: &Path, spec: &str, input: &str, extra: &[&str]) -> Output {
    std::fs::write(dir.join("schema.yaml"), SCHEMA).unwrap();
    std::fs::write(dir.join("target.yaml"), TARGET).unwrap();
    std::fs::write(dir.join("spec.yaml"), spec).unwrap();
    std::fs::create_dir_all(dir.join("data")).unwrap();
    std::fs::write(
        dir.join("data/Person.json"),
        r#"[{"id": "p1", "name": "n"}]"#,
    )
    .unwrap();
    std::fs::create_dir_all(dir.join("other")).unwrap();
    std::fs::write(dir.join("other/Other.json"), r#"[{"id": "o1"}]"#).unwrap();
    for (name, text) in [
        ("empty.json", "[]"),
        ("one.json", r#"{"id": "p1", "name": "n"}"#),
        ("scalar.json", r#""s""#),
        ("badkey.json", r#"{"id": "p1", "zzz": "n"}"#),
        ("broken.yaml", "a: [\n"),
    ] {
        std::fs::write(dir.join(name), text).unwrap();
    }
    Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
        .arg("map-data")
        .args(["-T", "spec.yaml", "-s", "schema.yaml"])
        .args(["--target-schema", "target.yaml"])
        .args(extra)
        .arg(input)
        .current_dir(dir)
        .output()
        .unwrap()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// The run fails with exit status 1, and its error names `message`.
#[track_caller]
fn fails_with(out: &Output, message: &str) {
    assert_eq!(out.status.code(), Some(1), "{}", stderr(out));
    let err = stderr(out);
    let error = err
        .split_once("Error: ")
        .map(|(_, e)| e)
        .unwrap_or_default();
    assert!(error.contains(message), "expected {message:?} in:\n{err}");
}

/// The run succeeds and writes `stdout`.
#[track_caller]
fn succeeds_with(out: &Output, stdout: &str) {
    assert!(out.status.success(), "{}", stderr(out));
    assert_eq!(String::from_utf8_lossy(&out.stdout), stdout);
}

// ── Table and directory input ────────────────────────────────────────────────

#[test]
fn a_table_directory_reads_the_derived_spec() {
    let tmp = tempdir().unwrap();
    fails_with(&map_data(tmp.path(), INDUCE, "data", &[]), INDUCE_MESSAGE);
    fails_with(
        &map_data(tmp.path(), UNHOSTABLE, "data", &[]),
        UNHOSTABLE_MESSAGE,
    );
}

#[test]
fn identifier_problems_come_before_the_derived_spec() {
    let tmp = tempdir().unwrap();
    for spec in [INDUCE, UNHOSTABLE] {
        let spec = edit(spec, "id: {}", "");
        fails_with(&map_data(tmp.path(), &spec, "data", &[]), MISSING_ID);
        std::fs::write(tmp.path().join("Person.tsv"), "id\tname\np1\tn\n").unwrap();
        fails_with(&map_data(tmp.path(), &spec, "Person.tsv", &[]), MISSING_ID);
    }
}

#[test]
fn output_checks_come_before_the_derived_spec() {
    let tmp = tempdir().unwrap();
    for spec in [INDUCE, UNHOSTABLE] {
        fails_with(
            &map_data(tmp.path(), spec, "data", &["-O", "out.xyz"]),
            "Cannot infer output format from extension: .xyz",
        );
        fails_with(
            &map_data(tmp.path(), spec, "data", &["-f", "parquet"]),
            "parquet output requires an output file; pass -o/--output FILE",
        );
        fails_with(
            &map_data(tmp.path(), spec, "data", &["-o", "o.json", "-O", "o.json"]),
            "Primary output path duplicated in -O: o.json",
        );
    }
}

#[test]
fn a_missing_input_comes_before_the_derived_spec() {
    let tmp = tempdir().unwrap();
    fails_with(
        &map_data(tmp.path(), INDUCE, "missing.tsv", &["-O", "out.xyz"]),
        "Path not found: missing.tsv",
    );
    // A spec of constants only reads no table, but `DataLoader` still wants the path.
    let constants = "class_derivations:\n  Const:\n    slot_derivations:\n      c: {value: 1}\n";
    fails_with(
        &map_data(tmp.path(), constants, "missing.tsv", &[]),
        "Path not found: missing.tsv",
    );
}

#[test]
fn the_derived_spec_comes_before_input_constants_and_expressions() {
    let tmp = tempdir().unwrap();
    // No table for any block: "No input data" is raised after the derived spec is read.
    fails_with(
        &map_data(tmp.path(), UNHOSTABLE, "other", &[]),
        UNHOSTABLE_MESSAGE,
    );
    fails_with(&map_data(tmp.path(), INDUCE, "other", &[]), INDUCE_MESSAGE);
    // A constants-only block that fails.
    let constant = "  Const:\n    slot_derivations:\n      c: {value: abc, range: integer}\n";
    let spec = edit(UNHOSTABLE, "", constant);
    fails_with(
        &map_data(tmp.path(), &spec, "data", &[]),
        UNHOSTABLE_MESSAGE,
    );
    // An expression that does not parse.
    let spec = edit(INDUCE, "", "      y: {expr: '1 +* (('}\n");
    fails_with(&map_data(tmp.path(), &spec, "data", &[]), INDUCE_MESSAGE);
}

#[test]
fn a_failed_derived_spec_is_fatal_when_continuing_on_error() {
    let tmp = tempdir().unwrap();
    let out = map_data(tmp.path(), UNHOSTABLE, "data", &["--continue-on-error"]);
    fails_with(&out, UNHOSTABLE_MESSAGE);
    assert!(out.stdout.is_empty());
    let out = map_data(
        tmp.path(),
        UNHOSTABLE,
        "one.json",
        &["--source-type", "Person", "--continue-on-error"],
    );
    fails_with(&out, UNHOSTABLE_MESSAGE);
    assert!(out.stdout.is_empty());
}

#[test]
fn without_a_derived_spec_failure_output_checks_and_no_input_come_before_constants() {
    let tmp = tempdir().unwrap();
    let spec = "class_derivations:\n  Const:\n    slot_derivations:\n      \
                c: {value: abc, range: integer}\n  Agent:\n    populated_from: Person\n    \
                slot_derivations:\n      id: {}\n";
    fails_with(
        &map_data(tmp.path(), spec, "data", &["-O", "out.xyz"]),
        "Cannot infer output format from extension: .xyz",
    );
    fails_with(
        &map_data(tmp.path(), spec, "other", &[]),
        "No input data for any class derivation: expected one of ['Person'], found ['Other']",
    );
}

// ── Single-object input ──────────────────────────────────────────────────────

#[test]
fn single_object_input_reads_the_derived_spec_only_to_map_an_object() {
    let tmp = tempdir().unwrap();
    let person = ["--source-type", "Person", "-f", "json"];
    for spec in [INDUCE, UNHOSTABLE] {
        succeeds_with(&map_data(tmp.path(), spec, "empty.json", &person), "[]\n");
        succeeds_with(
            &map_data(tmp.path(), spec, "scalar.json", &person),
            "\"s\"\n",
        );
        // A source type that is a type returns the object as it is.
        succeeds_with(
            &map_data(
                tmp.path(),
                spec,
                "one.json",
                &["--source-type", "string", "-f", "json"],
            ),
            "{\n  \"id\": \"p1\",\n  \"name\": \"n\"\n}\n",
        );
    }
    fails_with(
        &map_data(tmp.path(), UNHOSTABLE, "one.json", &person),
        UNHOSTABLE_MESSAGE,
    );
    // Any value of an enum source type looks its enum derivations up.
    fails_with(
        &map_data(
            tmp.path(),
            UNHOSTABLE,
            "empty.json",
            &["--source-type", "Kind"],
        ),
        UNHOSTABLE_MESSAGE,
    );
    // An expression that does not parse is never compiled for an empty list.
    let spec = edit(INDUCE, "", "      y: {expr: '1 +* (('}\n");
    succeeds_with(&map_data(tmp.path(), &spec, "empty.json", &person), "[]\n");
    fails_with(
        &map_data(tmp.path(), &spec, "one.json", &person),
        INDUCE_MESSAGE,
    );
}

#[test]
fn single_object_input_is_parsed_and_indexed_before_the_derived_spec() {
    let tmp = tempdir().unwrap();
    let person = ["--source-type", "Person"];
    // Pre-flight reports the derived-spec failure as a finding, but the parse error ends the run.
    let out = map_data(tmp.path(), UNHOSTABLE, "broken.yaml", &person);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    let err = stderr(&out);
    assert!(
        err.contains(&format!(": [error] {UNHOSTABLE_MESSAGE}")),
        "{err}"
    );
    assert!(
        err.trim_end()
            .lines()
            .last()
            .is_some_and(|line| line.starts_with("Error: json.decoder.JSONDecodeError: ")),
        "{err}"
    );
    fails_with(
        &map_data(tmp.path(), UNHOSTABLE, "badkey.json", &person),
        "No such slot zzz as an attribute of Person ancestors or as a slot definition in the \
         schema",
    );
    let spec = edit(UNHOSTABLE, "id: {}", "");
    fails_with(
        &map_data(tmp.path(), &spec, "one.json", &person),
        MISSING_ID,
    );
}

#[test]
fn single_object_columnar_output_is_checked_after_mapping() {
    let tmp = tempdir().unwrap();
    let parquet = ["--source-type", "Person", "-f", "parquet"];
    fails_with(
        &map_data(tmp.path(), UNHOSTABLE, "one.json", &parquet),
        UNHOSTABLE_MESSAGE,
    );
    fails_with(
        &map_data(tmp.path(), UNHOSTABLE, "empty.json", &parquet),
        "parquet output requires an output file; pass -o/--output FILE",
    );
    fails_with(
        &map_data(tmp.path(), INDUCE, "badkey.json", &parquet),
        "No such slot zzz as an attribute of Person ancestors",
    );
}
