//! `map-data --entity NAME`: only the class derivations whose `name` is `NAME` run.
//!
//! PARITY: cli.py `_filter_spec_to_entity` (L311-330) keeps every class derivation whose
//! `name` equals the entity (its `populated_from` is not looked at), resets
//! `_derived_specification`, and raises `click.ClickException` when none matches. An empty
//! entity is no filter (`if not entity: return`). Both `_map_data_single` (L385) and
//! `_map_data_streaming` (L500) call it after `_pre_flight_validate` and before
//! `_require_identifiers`, so a name that matches nothing fails before the input is opened
//! and before the output format or `-O` paths are checked.
//!
//! Every expectation was produced by upstream `linkml-map` v0.6.0 (`linkml-map map-data`) on
//! the same files.

use std::path::Path;
use std::process::{Command, Output};

use tempfile::{TempDir, tempdir};

const SCHEMA: &str = "\
id: https://example.org/s
name: s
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
  Org:
    attributes:
      id:
        identifier: true
      label: {}
";

/// Two table blocks and a constants-only block.
const SPEC: &str = "\
class_derivations:
  Agent:
    populated_from: Person
    slot_derivations:
      id: {}
      name: {}
  Group:
    populated_from: Org
    slot_derivations:
      id: {}
      label: {}
  Meta:
    slot_derivations:
      version:
        value: \"1\"
";

/// `Bad` fails the derived specification (`induce_missing_values`: no slot `nosuch`).
const BAD_SPEC: &str = "\
class_derivations:
  Agent:
    populated_from: Person
    slot_derivations:
      id: {}
  Bad:
    populated_from: Person
    slot_derivations:
      id: {}
      x:
        populated_from: nosuch
";

/// The list form allows two derivations of one name; both are kept.
const LIST_SPEC: &str = "\
class_derivations:
  - name: Agent
    populated_from: Person
    slot_derivations:
      id: {}
  - name: Agent
    populated_from: Org
    slot_derivations:
      id: {}
      label: {}
";

const AGENTS: &str = "[\n{\n  \"id\": \"P1\",\n  \"name\": \"Ann\"\n}\n]\n";
const NO_MATCH: &str =
    "Error: --entity 'Nope' did not match any class_derivation. Available: Agent, Group, Meta";

struct Case {
    dir: TempDir,
}

impl Case {
    fn new(spec: &str) -> Self {
        let dir = tempdir().unwrap();
        let path = dir.path();
        std::fs::write(path.join("schema.yaml"), SCHEMA).unwrap();
        std::fs::write(path.join("spec.yaml"), spec).unwrap();
        std::fs::create_dir(path.join("data")).unwrap();
        std::fs::write(path.join("data/Person.tsv"), "id\tname\nP1\tAnn\n").unwrap();
        std::fs::write(path.join("data/Org.tsv"), "id\tlabel\nO1\tAcme\n").unwrap();
        std::fs::write(path.join("person.yaml"), "id: P1\nname: Ann\n").unwrap();
        Self { dir }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
            .current_dir(self.path())
            .args(["map-data", "-T", "spec.yaml", "-s", "schema.yaml"])
            .args(args)
            .output()
            .unwrap()
    }

    fn stdout(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert!(out.status.success(), "{}", stderr(&out));
        String::from_utf8(out.stdout).unwrap()
    }

    /// The last line of a failed run's stderr; the run must write nothing.
    fn error(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
        assert!(
            out.stdout.is_empty(),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
        stderr(&out).lines().last().unwrap_or_default().to_owned()
    }
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn only_the_named_derivation_runs() {
    let case = Case::new(SPEC);
    assert_eq!(
        case.stdout(&["-f", "json", "--entity", "Agent", "data"]),
        AGENTS
    );
    assert_eq!(
        case.stdout(&["-f", "tsv", "--entity", "Group", "data"]),
        "id\tlabel\nO1\tAcme\n"
    );
    // A constants-only block is a derivation like any other.
    assert_eq!(
        case.stdout(&["-f", "json", "--entity", "Meta", "data"]),
        "[\n{\n  \"version\": \"1\"\n}\n]\n"
    );
}

#[test]
fn an_empty_entity_is_no_filter() {
    let case = Case::new(SPEC);
    assert_eq!(
        case.stdout(&["-f", "jsonl", "--entity", "", "data"]),
        case.stdout(&["-f", "jsonl", "data"])
    );
}

#[test]
fn the_name_is_matched_not_the_source_class() {
    let case = Case::new(SPEC);
    assert_eq!(
        case.error(&["-f", "json", "--entity", "Person", "data"]),
        "Error: --entity 'Person' did not match any class_derivation. Available: Agent, Group, Meta"
    );
}

/// The entity is quoted with Python's `repr`.
#[test]
fn the_entity_is_quoted_as_python_does() {
    let case = Case::new(SPEC);
    for (entity, quoted) in [("O'Brien", "\"O'Brien\""), ("a\"b'c", "'a\"b\\'c'")] {
        assert_eq!(
            case.error(&["-f", "json", "--entity", entity, "data"]),
            format!(
                "Error: --entity {quoted} did not match any class_derivation. \
                 Available: Agent, Group, Meta"
            )
        );
    }
}

#[test]
fn a_spec_without_class_derivations_lists_none() {
    let case = Case::new("enum_derivations: {}\n");
    assert_eq!(
        case.error(&["-f", "json", "--entity", "X", "data"]),
        "Error: --entity 'X' did not match any class_derivation. Available: (none)"
    );
}

/// The filter runs before the input path, the output format and `-O` are checked.
#[test]
fn no_match_fails_before_the_input_and_output_checks() {
    let case = Case::new(SPEC);
    assert_eq!(
        case.error(&["-f", "json", "--entity", "Nope", "no_such_dir"]),
        NO_MATCH
    );
    assert_eq!(
        case.error(&["-f", "json", "--entity", "Nope", "-O", "out.xyz", "data"]),
        NO_MATCH
    );
    assert_eq!(
        case.error(&["-f", "parquet", "--entity", "Nope", "data"]),
        NO_MATCH
    );
    // Single-object input too, before the file is read.
    assert_eq!(
        case.error(&["-f", "json", "--entity", "Nope", "missing.yaml"]),
        NO_MATCH
    );
}

/// The derived specification is built from the filtered spec only.
#[test]
fn a_filtered_out_derivation_cannot_fail_the_derived_spec() {
    let case = Case::new(BAD_SPEC);
    assert_eq!(
        case.stdout(&["-f", "json", "--entity", "Agent", "data"]),
        "[\n{\n  \"id\": \"P1\"\n}\n]\n"
    );
    assert_eq!(
        case.error(&["-f", "json", "--entity", "Bad", "data"]),
        "Error: ValueError: No such slot nosuch as an attribute of Person ancestors or as a \
         slot definition in the schema"
    );
}

#[test]
fn every_derivation_of_the_name_is_kept() {
    let case = Case::new(LIST_SPEC);
    assert_eq!(
        case.stdout(&["-f", "jsonl", "--entity", "Agent", "data"]),
        "{\"id\": \"P1\"}\n{\"id\": \"O1\", \"label\": \"Acme\"}\n"
    );
}

/// Single-object input maps the object with the filtered spec.
#[test]
fn single_object_input_is_filtered_too() {
    let case = Case::new(SPEC);
    let args = |entity| {
        [
            "-f",
            "json",
            "--source-type",
            "Person",
            "--entity",
            entity,
            "person.yaml",
        ]
    };
    assert_eq!(
        case.stdout(&args("Agent")),
        "{\n  \"id\": \"P1\",\n  \"name\": \"Ann\"\n}\n"
    );
    assert_eq!(
        case.error(&args("Group")),
        "Error: ValueError: Could not find class derivation for Person (results=0)"
    );
}

/// `-O` outputs carry the filtered records too.
#[test]
fn additional_outputs_are_filtered() {
    let case = Case::new(SPEC);
    let out = case.run(&[
        "-f",
        "json",
        "--entity",
        "Group",
        "-o",
        "out.json",
        "-O",
        "out.jsonl",
        "data",
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        std::fs::read_to_string(case.path().join("out.jsonl")).unwrap(),
        "{\"id\": \"O1\", \"label\": \"Acme\"}\n"
    );
    assert_eq!(
        std::fs::read_to_string(case.path().join("out.json")).unwrap(),
        "[\n{\n  \"id\": \"O1\",\n  \"label\": \"Acme\"\n}\n]\n"
    );
}
