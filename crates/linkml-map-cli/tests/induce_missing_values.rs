//! Which `populated_from` names upstream's `SchemaView.induced_slot(name, source class)`
//! resolves, both where `inference.py::induce_missing_values` looks them up (before any row of
//! a table directory) and where `_derive_slot` reads a row: an attribute of the class or its
//! ancestors (`is_a` and mixins), a top-level slot definition, or a name
//! `slot_name_mappings()` leads to one of those. An attribute of another class is none.
//!
//! Every expectation was produced by upstream `linkml-map` v0.6.0 (`linkml-map map-data`)
//! on the same files.

use std::path::Path;
use std::process::{Command, Output};

use tempfile::tempdir;

const SCHEMA: &str = r"
id: https://example.org/src
name: src
prefixes:
  linkml: https://w3id.org/linkml/
  ex: https://example.org/
default_prefix: ex
default_range: string
imports: [linkml:types]
slots:
  top_slot: {}
  lives at: {}
enums:
  Kind:
    permissible_values: {a: {}, b: {}}
classes:
  Base:
    attributes:
      base_attr: {}
  M:
    mixin: true
    attributes:
      mix_attr: {}
  Person:
    is_a: Base
    mixins: [M]
    attributes:
      id: {identifier: true}
      name: {}
  Order:
    attributes:
      id: {identifier: true}
      name2: {}
  Reading:
    attributes:
      id: {identifier: true}
      score: {}
";

/// Differential case c6cd74111a2c: the second `Person` block has no `populated_from`, so
/// `induce_missing_values` gives it `Person`, whose ancestors have no `name2` (an
/// attribute of `Order` only).
const DUPLICATE_PERSON_SPEC: &str = "\
id: https://example.org/spec
class_derivations:
- name: Person
  populated_from: Person
  slot_derivations:
    out_a:
      populated_from: id
- name: Person
  slot_derivations:
    out_a:
      populated_from: name2
";

const NO_SUCH_NAME2: &str = "ValueError: No such slot name2 as an attribute of Person \
                             ancestors or as a slot definition in the schema";

fn spec_reading(populated_from: &str) -> String {
    format!(
        "class_derivations:\n  Agent:\n    populated_from: Person\n    slot_derivations:\n      \
         id: {{}}\n      x: {{populated_from: {populated_from}}}\n"
    )
}

fn map_data(dir: &Path, spec: &str, input: &str, extra: &[&str]) -> Output {
    std::fs::write(dir.join("schema.yaml"), SCHEMA).unwrap();
    std::fs::write(dir.join("spec.yaml"), spec).unwrap();
    Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
        .arg("map-data")
        .args(["-T", "spec.yaml", "-s", "schema.yaml", "-f", "json"])
        .args(extra)
        .arg(input)
        .current_dir(dir)
        .output()
        .unwrap()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// A directory of empty tables: `transform_spec` reads the derived spec before any row.
fn empty_tables(dir: &Path) -> &'static str {
    std::fs::create_dir_all(dir.join("data")).unwrap();
    for table in ["Person", "Order", "Reading"] {
        std::fs::write(dir.join(format!("data/{table}.json")), "[]").unwrap();
    }
    "data"
}

#[test]
fn an_attribute_of_another_class_fails_a_table_directory() {
    let tmp = tempdir().unwrap();
    let input = empty_tables(tmp.path());
    let out = map_data(
        tmp.path(),
        DUPLICATE_PERSON_SPEC,
        input,
        &["--unrestricted-eval"],
    );
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert!(stderr(&out).contains(NO_SUCH_NAME2), "{}", stderr(&out));
    assert!(out.stdout.is_empty());
}

#[test]
fn neighbouring_names_follow_induced_slot() {
    // `induced_slot` resolves top-level slots and attributes of the class's ancestors
    // (`is_a` and mixins); a dotted path and an explicit `range` are never looked up.
    for (populated_from, fails) in [
        ("name2", true),
        ("nosuch", true),
        ("top_slot", false),
        ("base_attr", false),
        ("mix_attr", false),
        ("name2.x", false),
        ("Order.name2", false),
        ("name2, range: string", false),
    ] {
        let tmp = tempdir().unwrap();
        let input = empty_tables(tmp.path());
        let out = map_data(tmp.path(), &spec_reading(populated_from), input, &[]);
        assert_eq!(
            out.status.success(),
            !fails,
            "{populated_from}: {}",
            stderr(&out)
        );
    }
}

/// A table directory whose `Person` table has one row.
fn person_row(dir: &Path, row: &str) -> &'static str {
    let input = empty_tables(dir);
    std::fs::write(dir.join("data/Person.json"), format!("[{row}]")).unwrap();
    input
}

#[test]
fn rows_read_top_level_slots_and_mapped_names() {
    // A top-level slot `Person` does not use resolves, so the row's value is read.
    let tmp = tempdir().unwrap();
    let input = person_row(tmp.path(), r#"{"id": "p1", "top_slot": "5"}"#);
    let out = map_data(tmp.path(), &spec_reading("top_slot"), input, &[]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "[\n{\n  \"id\": \"p1\",\n  \"x\": \"5\"\n}\n]\n"
    );
    // `lives_at` is `slot_name_mappings()`'s name for the slot `lives at`; the row has no
    // `lives_at` key, so the value is null and dropped.
    let tmp = tempdir().unwrap();
    let input = person_row(tmp.path(), r#"{"id": "p1"}"#);
    let out = map_data(tmp.path(), &spec_reading("lives_at"), input, &[]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "[\n{\n  \"id\": \"p1\"\n}\n]\n"
    );
}

#[test]
fn a_row_key_naming_a_top_level_slot_is_known_to_an_expression() {
    // `dynamic_object(row, sv, source_type)` resolves every row key through `induced_slot`:
    // a top-level slot passes, another class's attribute does not.
    let spec = "class_derivations:\n  Agent:\n    populated_from: Person\n    \
                slot_derivations:\n      id: {}\n      x: {expr: '{top_slot}'}\n";
    let tmp = tempdir().unwrap();
    let input = person_row(tmp.path(), r#"{"id": "p1", "top_slot": "t"}"#);
    let out = map_data(tmp.path(), spec, input, &[]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "[\n{\n  \"id\": \"p1\",\n  \"x\": \"t\"\n}\n]\n"
    );
    let spec = spec.replace("top_slot", "name2");
    let input = person_row(tmp.path(), r#"{"id": "p1", "name2": "t"}"#);
    let out = map_data(tmp.path(), &spec, input, &[]);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    // PARITY: `_slot_error_context` wraps the `ValueError` in a `TransformationError`
    // naming the derivations (object_transformer.py L536-547).
    let wrapped = format!(
        "linkml_map.transformer.errors.TransformationError: {}; class_derivation=Agent (from Person); slot_derivation=x",
        NO_SUCH_NAME2.trim_start_matches("ValueError: ")
    );
    assert!(stderr(&out).contains(&wrapped), "{}", stderr(&out));
}
