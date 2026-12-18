//! `--unrestricted-eval` statement blocks that produce `bytearray`, `frozenset`, bytes
//! formatting and identity. Every expected line is what upstream linkml-map v0.6.0 printed
//! for the same spec (`-f jsonl`), with the same stdout.

use std::path::Path;
use std::process::{Command, Output};

use tempfile::{TempDir, tempdir};

const SCHEMA: &str = "\
id: https://example.org/s
name: s
prefixes:
  linkml: https://w3id.org/linkml/
default_prefix: s
imports: [linkml:types]
classes:
  Person:
    tree_root: true
    attributes:
      id: {identifier: true}
      name: {}
";

/// A one-row `Person` whose `name` is computed by the statement block `block`.
fn fixture(block: &str) -> TempDir {
    let dir = tempdir().expect("tempdir");
    let spec = format!(
        "class_derivations:\n  Person:\n    populated_from: Person\n    slot_derivations:\n      \
         id: {{}}\n      name:\n        expr: {}\n",
        serde_json::to_string(block).unwrap()
    );
    std::fs::write(dir.path().join("schema.yaml"), SCHEMA).unwrap();
    std::fs::write(dir.path().join("spec.yaml"), spec).unwrap();
    std::fs::write(dir.path().join("Person.tsv"), "id\tname\np1\tA\n").unwrap();
    dir
}

fn map_data(dir: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
        .current_dir(dir)
        .args([
            "map-data",
            "--unrestricted-eval",
            "-T",
            "spec.yaml",
            "-s",
            "schema.yaml",
            "-f",
            "jsonl",
            "Person.tsv",
        ])
        .output()
        .expect("run linkml-tr-rs")
}

/// The `jsonl` stdout for `block`, with the upstream stdout it must equal.
#[track_caller]
fn assert_maps_to(block: &str, want_name: &str) {
    let dir = fixture(block);
    let out = map_data(dir.path());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let want = format!("{{\"id\": \"p1\", \"name\": {want_name}}}\n");
    assert_eq!(String::from_utf8_lossy(&out.stdout), want, "{block:?}");
}

#[test]
fn bytearray_repr_and_type() {
    assert_maps_to("target = repr(bytearray(b'ab'))", "\"bytearray(b'ab')\"");
    assert_maps_to("target = repr(bytearray(b''))", "\"bytearray(b'')\"");
    assert_maps_to(
        "target = str(bytearray(b'a') + b'b')",
        "\"bytearray(b'ab')\"",
    );
    assert_maps_to("target = str(b'a' + bytearray(b'b'))", "\"b'ab'\"");
}

#[test]
fn frozenset_repr_and_algebra() {
    assert_maps_to("target = repr(frozenset({1}))", "\"frozenset({1})\"");
    assert_maps_to(
        "target = str(frozenset({1}) | {2})",
        "\"frozenset({1, 2})\"",
    );
    assert_maps_to("target = str({2} | frozenset({1}))", "\"{1, 2}\"");
    assert_maps_to("target = str({frozenset({1}): 1}[frozenset({1})])", "\"1\"");
}

#[test]
fn bytes_percent_formatting() {
    assert_maps_to("target = repr(b'%d' % 5)", "\"b'5'\"");
    assert_maps_to("target = repr(b'%s-%d' % (b'a', 5))", "\"b'a-5'\"");
    assert_maps_to("target = repr(b'%r' % 'é')", "\"b\\\"'\\\\\\\\xe9'\\\"\"");
}

#[test]
fn identity_of_containers() {
    assert_maps_to("a = [1]\nb = a\ntarget = str(a is b)", "\"True\"");
    assert_maps_to("target = str([1] is [1])", "\"False\"");
}
