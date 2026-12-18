//! `!!binary` (`bytes`) values in a transformation spec, and the `bytes`, `bytearray` and
//! `frozenset` values an expression leaves in a target. Every expected output is what upstream
//! linkml-map v0.6.0 printed (stdout, the exit code, and the exception line of stderr). This
//! port prints an uncaught exception's line with an `Error: ` prefix, as its other errors.
//!
//! The Python `bytes` of a spec is `Value::Opaque`; the spec's JSON form carries it as a marker
//! (`datamodel::bytes_json`), so the validator, the derivation and the YAML emitter see it as
//! upstream does.

use std::path::Path;
use std::process::{Command, Output};

use tempfile::{TempDir, tempdir};

const SOURCE: &str = r#"id: https://example.org/source
name: source
prefixes:
  linkml: https://w3id.org/linkml/
imports: [linkml:types]
default_range: string
enums:
  Color:
    permissible_values:
      red:
      green:
classes:
  Thing:
    attributes:
      id:
        identifier: true
      color:
        range: Color
"#;

const TARGET: &str = r#"id: https://example.org/target
name: target
prefixes:
  linkml: https://w3id.org/linkml/
imports: [linkml:types]
default_range: string
enums:
  Colour:
    permissible_values:
      red:
      green:
classes:
  Thing:
    attributes:
      id:
        identifier: true
      colour:
        range: Colour
"#;

const DATA: &str = r#"- id: t1
  color: red
- id: t2
  color: green
"#;

const SCHEMA: &str = r#"id: https://example.org/s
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
"#;

const PV_SPEC: &str = r#"class_derivations:
  Thing:
    populated_from: Thing

    slot_derivations:
      id:
      colour:
        populated_from: color

enum_derivations:
  Colour:
    populated_from: Color

    permissible_value_derivations:
      red:
        populated_from: red
        overrides: !!binary aGVsbG8=
      green:
        populated_from: green
"#;

const CLASS_OVERRIDES_SPEC: &str = r#"class_derivations:
  Thing:
    populated_from: Thing
    overrides: !!binary aGVsbG8=
    slot_derivations:
      id:
      colour:
        populated_from: color

enum_derivations:
  Colour:
    populated_from: Color

    permissible_value_derivations:
      red:
        populated_from: red

      green:
        populated_from: green
"#;

const SLOT_OVERRIDES_SPEC: &str = r#"class_derivations:
  Thing:
    populated_from: Thing

    slot_derivations:
      id:
      colour:
        populated_from: color
        overrides: !!binary aGVsbG8=
enum_derivations:
  Colour:
    populated_from: Color

    permissible_value_derivations:
      red:
        populated_from: red

      green:
        populated_from: green
"#;

const CLASS_TARGET_DEF_SPEC: &str = r#"class_derivations:
  Thing:
    populated_from: Thing
    target_definition: !!binary aGVsbG8=
    slot_derivations:
      id:
      colour:
        populated_from: color

enum_derivations:
  Colour:
    populated_from: Color

    permissible_value_derivations:
      red:
        populated_from: red

      green:
        populated_from: green
"#;

const SLOT_TARGET_DEF_SPEC: &str = r#"class_derivations:
  Thing:
    populated_from: Thing

    slot_derivations:
      id:
      colour:
        populated_from: color
        target_definition: !!binary aGVsbG8=
enum_derivations:
  Colour:
    populated_from: Color

    permissible_value_derivations:
      red:
        populated_from: red

      green:
        populated_from: green
"#;

const EXCLUDE_SPEC: &str = r#"class_derivations:
  Thing:
    populated_from: Thing
    copy_directives:
      slots:
        exclude: !!binary aGVsbG8=
    slot_derivations:
      id:
      colour:
        populated_from: color

enum_derivations:
  Colour:
    populated_from: Color

    permissible_value_derivations:
      red:
        populated_from: red

      green:
        populated_from: green
"#;

const SOURCE_PATCHES_SPEC: &str = r#"source_schema_patches: !!binary aGVsbG8=
class_derivations:
  Thing:
    populated_from: Thing

    slot_derivations:
      id:
      colour:
        populated_from: color

enum_derivations:
  Colour:
    populated_from: Color

    permissible_value_derivations:
      red:
        populated_from: red

      green:
        populated_from: green
"#;

const EMPTY_BINARY_OVERRIDES_SPEC: &str = r#"class_derivations:
  Thing:
    populated_from: Thing
    overrides: !!binary ''
    slot_derivations:
      id:
      colour:
        populated_from: color

enum_derivations:
  Colour:
    populated_from: Color

    permissible_value_derivations:
      red:
        populated_from: red

      green:
        populated_from: green
"#;

const BAD_PADDING_SPEC: &str = r#"class_derivations:
  Thing:
    populated_from: Thing

    slot_derivations:
      id:
      colour:
        populated_from: color
        value: !!binary aGVsbG8
enum_derivations:
  Colour:
    populated_from: Color

    permissible_value_derivations:
      red:
        populated_from: red

      green:
        populated_from: green
"#;

const VM_SPEC: &str = r#"class_derivations:
  Person:
    populated_from: Person
    slot_derivations:
      id: {}
      name:
        populated_from: name
        value_mappings:
          A:
            value: !!binary aGVsbG8=
          B:
            value: plain
"#;

const VALUE_SPEC: &str = r#"class_derivations:
  Person:
    populated_from: Person
    slot_derivations:
      id: {}
      name:
        value: !!binary aGVsbG8=
"#;

/// `derive-schema` of a spec whose `overrides` is `!!binary`, and of the same spec without it:
/// upstream derives the same schema (the permissible value's overrides are not read).
const DERIVE_WITHOUT_BINARY: &str = include_str!("bytes_values/derive_without_binary.yaml");

/// `validate-spec` of the permissible value derivation with `overrides: !!binary`.
const VALIDATE_PERMISSIBLE_VALUE_BINARY: &str =
    include_str!("bytes_values/validate_permissible_value_binary.stderr");

/// `validate-spec --merge --emit-spec -` of a `value_mappings` entry with `!!binary` values.
const EMIT_VALUE_MAPPINGS: &str = include_str!("bytes_values/emit_value_mappings.yaml");

/// `map-data` of `data.yaml` through the spec, as upstream prints it.
const MAP_ROWS: &str = "- id: t1\n  color: red\n- id: t2\n  color: green\n";

fn write_schema_fixture(dir: &Path, spec: &str) {
    for (name, text) in [
        ("source.yaml", SOURCE),
        ("target.yaml", TARGET),
        ("spec.yaml", spec),
        ("data.yaml", DATA),
    ] {
        std::fs::write(dir.join(name), text).unwrap();
    }
}

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("runs")
}

/// The last line of stderr, or `""` when there is none.
fn last_stderr_line(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr)
        .lines()
        .last()
        .unwrap_or_default()
        .to_owned()
}

fn fixture(spec: &str) -> TempDir {
    let dir = tempdir().expect("tempdir");
    write_schema_fixture(dir.path(), spec);
    dir
}

// ── `!!binary` in a spec ────────────────────────────────────────────────────

#[test]
fn permissible_value_binary_overrides_derive_and_map_as_without_them() {
    let dir = fixture(PV_SPEC);
    let derive = run(
        dir.path(),
        &["derive-schema", "-T", "spec.yaml", "source.yaml"],
    );
    assert_eq!(derive.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&derive.stdout),
        DERIVE_WITHOUT_BINARY
    );

    let map = run(
        dir.path(),
        &[
            "map-data",
            "-T",
            "spec.yaml",
            "-s",
            "source.yaml",
            "data.yaml",
        ],
    );
    assert_eq!(map.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&map.stdout), MAP_ROWS);
}

#[test]
fn permissible_value_binary_overrides_fail_validation_with_upstream_message() {
    let dir = fixture(PV_SPEC);
    let out = run(dir.path(), &["validate-spec", "spec.yaml"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        VALIDATE_PERMISSIBLE_VALUE_BINARY
    );
}

#[test]
fn class_and_slot_overrides_binary_fail_derive_with_attribute_error() {
    for (spec, want) in [
        (
            CLASS_OVERRIDES_SPEC,
            "AttributeError: 'bytes' object has no attribute 'items'",
        ),
        (
            SLOT_OVERRIDES_SPEC,
            "AttributeError: 'bytes' object has no attribute 'items'",
        ),
    ] {
        let dir = fixture(spec);
        let out = run(
            dir.path(),
            &["derive-schema", "-T", "spec.yaml", "source.yaml"],
        );
        assert_eq!(out.status.code(), Some(1), "{spec}");
        assert_eq!(last_stderr_line(&out), format!("Error: {want}"), "{spec}");
    }
}

#[test]
fn target_definition_binary_fails_derive_as_keyword_unpacking_does() {
    for (spec, class) in [
        (CLASS_TARGET_DEF_SPEC, "ClassDefinition"),
        (SLOT_TARGET_DEF_SPEC, "SlotDefinition"),
    ] {
        let dir = fixture(spec);
        let out = run(
            dir.path(),
            &["derive-schema", "-T", "spec.yaml", "source.yaml"],
        );
        assert_eq!(out.status.code(), Some(1), "{class}");
        assert_eq!(
            last_stderr_line(&out),
            format!(
                "Error: TypeError: linkml_runtime.linkml_model.meta.{class}() argument after ** must be a mapping, not bytes"
            ),
            "{class}"
        );
    }
}

#[test]
fn copy_directive_exclude_binary_fails_derive_with_type_error() {
    let dir = fixture(EXCLUDE_SPEC);
    let out = run(
        dir.path(),
        &["derive-schema", "-T", "spec.yaml", "source.yaml"],
    );
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        last_stderr_line(&out),
        "Error: TypeError: a bytes-like object is required, not 'str'"
    );
}

#[test]
fn source_schema_patches_binary_fails_map_data_but_not_derive() {
    let dir = fixture(SOURCE_PATCHES_SPEC);
    let derive = run(
        dir.path(),
        &["derive-schema", "-T", "spec.yaml", "source.yaml"],
    );
    assert_eq!(derive.status.code(), Some(0));

    let map = run(
        dir.path(),
        &[
            "map-data",
            "-T",
            "spec.yaml",
            "-s",
            "source.yaml",
            "data.yaml",
        ],
    );
    assert_eq!(map.status.code(), Some(1));
    assert_eq!(
        last_stderr_line(&map),
        "Error: TypeError: a bytes-like object is required, not 'str'"
    );
}

#[test]
fn empty_binary_overrides_is_falsy_and_ignored() {
    let dir = fixture(EMPTY_BINARY_OVERRIDES_SPEC);
    let out = run(
        dir.path(),
        &["derive-schema", "-T", "spec.yaml", "source.yaml"],
    );
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&out.stdout), DERIVE_WITHOUT_BINARY);
}

#[test]
fn value_mappings_binary_is_emitted_as_binary() {
    let dir = fixture(VM_SPEC);
    let out = run(
        dir.path(),
        &["validate-spec", "--merge", "--emit-spec", "-", "spec.yaml"],
    );
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&out.stdout), EMIT_VALUE_MAPPINGS);
}

#[test]
fn value_binary_is_written_as_binary_in_yaml_and_as_text_in_json() {
    let dir = tempdir().expect("tempdir");
    std::fs::write(dir.path().join("schema.yaml"), SCHEMA).unwrap();
    std::fs::write(dir.path().join("spec.yaml"), VALUE_SPEC).unwrap();
    std::fs::write(dir.path().join("Person.tsv"), "id\tname\np1\tA\np2\tB\n").unwrap();

    let yaml = run(
        dir.path(),
        &[
            "map-data",
            "-T",
            "spec.yaml",
            "-s",
            "schema.yaml",
            "-f",
            "yaml",
            "Person.tsv",
        ],
    );
    assert_eq!(yaml.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&yaml.stdout),
        r#"id: p1
name: !!binary |
  aGVsbG8=
---
id: p2
name: !!binary |
  aGVsbG8=
"#
    );

    let json = run(
        dir.path(),
        &[
            "map-data",
            "-T",
            "spec.yaml",
            "-s",
            "schema.yaml",
            "-f",
            "json",
            "Person.tsv",
        ],
    );
    assert_eq!(json.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&json.stdout),
        r#"[
{
  "id": "p1",
  "name": "hello"
},
{
  "id": "p2",
  "name": "hello"
}
]
"#
    );
}

#[test]
fn malformed_binary_is_a_constructor_error_at_its_value() {
    let dir = fixture(BAD_PADDING_SPEC);
    let out = run(dir.path(), &["validate-spec", "spec.yaml"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "Error: yaml.constructor.ConstructorError: failed to decode base64 data: Incorrect padding\n  in \"spec.yaml\", line 9, column 16\n"
    );
}

// ── expressions that leave `bytes`, `bytearray` or `frozenset` as the target ──

/// `map-data --unrestricted-eval` of `Person.tsv` through a spec whose `name` is `expr`.
fn map_expr(expr: &str, format: &str) -> Output {
    let dir = tempdir().expect("tempdir");
    std::fs::write(dir.path().join("schema.yaml"), SCHEMA).unwrap();
    let spec = format!(
        "class_derivations:\n  Person:\n    populated_from: Person\n    slot_derivations:\n      \
         id: {{}}\n      name:\n        expr: {}\n",
        serde_json::to_string(expr).unwrap()
    );
    std::fs::write(dir.path().join("spec.yaml"), spec).unwrap();
    std::fs::write(dir.path().join("Person.tsv"), "id\tname\np1\tA\n").unwrap();
    run(
        dir.path(),
        &[
            "map-data",
            "--unrestricted-eval",
            "-T",
            "spec.yaml",
            "-s",
            "schema.yaml",
            "-f",
            format,
            "Person.tsv",
        ],
    )
}

#[test]
fn bytes_top_yaml() {
    let out = map_expr("target = b'ab'", "yaml");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        r#"id: p1
name: !!binary |
  YWI=
"#
    );
}

#[test]
fn bytes_top_json() {
    let out = map_expr("target = b'ab'", "json");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        r#"[
{
  "id": "p1",
  "name": "ab"
}
]
"#
    );
}

#[test]
fn bytes_top_jsonl() {
    let out = map_expr("target = b'ab'", "jsonl");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        r#"{"id": "p1", "name": "ab"}
"#
    );
}

#[test]
fn bytes_top_csv() {
    let out = map_expr("target = b'ab'", "csv");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        r#"id,name
p1,b'ab'
"#
    );
}

#[test]
fn bytes_top_tsv() {
    let out = map_expr("target = b'ab'", "tsv");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        r#"id	name
p1	b'ab'
"#
    );
}

#[test]
fn bytes_quote_json() {
    let out = map_expr("target = b\"a'b\"", "json");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        r#"[
{
  "id": "p1",
  "name": "a'b"
}
]
"#
    );
}

#[test]
fn bytes_nonutf8_yaml() {
    let out = map_expr("target = b'\\xff\\x00a'", "yaml");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        r#"id: p1
name: !!binary |
  /wBh
"#
    );
}

#[test]
fn bytes_in_dict_value_json() {
    let out = map_expr("target = {'k': b'ab'}", "json");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        r#"[
{
  "id": "p1",
  "name": {
    "k": "ab"
  }
}
]
"#
    );
}

#[test]
fn bytes_key_dict_json() {
    let out = map_expr("target = {b'k': 1}", "json");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        r#"[
{
  "id": "p1",
  "name": {
    "k": 1
  }
}
]
"#
    );
}

#[test]
fn bytearray_top_yaml() {
    let out = map_expr("target = bytearray(b'ab')", "yaml");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        r#"id: p1
name: !!python/object/apply:builtins.bytearray
- ab
- latin-1
"#
    );
}

#[test]
fn bytearray_empty_yaml() {
    let out = map_expr("target = bytearray(b'')", "yaml");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        r#"id: p1
name: !!python/object/apply:builtins.bytearray []
"#
    );
}

#[test]
fn bytearray_high_yaml() {
    let out = map_expr("target = bytearray(b'\\xff\\x00a')", "yaml");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        r#"id: p1
name: !!python/object/apply:builtins.bytearray
- "ÿ\0a"
- latin-1
"#
    );
}

#[test]
fn frozenset_top_yaml() {
    let out = map_expr("target = frozenset({1})", "yaml");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        r#"id: p1
name: !!python/object/apply:builtins.frozenset
- - 1
"#
    );
}

#[test]
fn frozenset_empty_yaml() {
    let out = map_expr("target = frozenset()", "yaml");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        r#"id: p1
name: !!python/object/apply:builtins.frozenset
- []
"#
    );
}

#[test]
fn dict_frozenset_yaml() {
    let out = map_expr("target = {'k': frozenset({1})}", "yaml");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        r#"id: p1
name:
  k: !!python/object/apply:builtins.frozenset
  - - 1
"#
    );
}

#[test]
fn list_bytearray_yaml() {
    let out = map_expr("target = [bytearray(b'ab')]", "yaml");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        r#"id: p1
name:
- !!python/object/apply:builtins.bytearray
  - ab
  - latin-1
"#
    );
}

#[test]
fn list_frozenset_yaml() {
    let out = map_expr("target = [frozenset({1})]", "yaml");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        r#"id: p1
name:
- !!python/object/apply:builtins.frozenset
  - - 1
"#
    );
}

#[test]
fn nested_frozen_list_yaml() {
    let out = map_expr(
        "target = [[frozenset({2})], {'a': bytearray(b'z')}]",
        "yaml",
    );
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        r#"id: p1
name:
- - !!python/object/apply:builtins.frozenset
    - - 2
- a: !!python/object/apply:builtins.bytearray
  - z
  - latin-1
"#
    );
}

#[test]
fn bytearray_top_json() {
    let out = map_expr("target = bytearray(b'ab')", "json");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        r#"[
"#
    );
    assert_eq!(
        last_stderr_line(&out),
        "Error: TypeError: Object of type bytearray is not JSON serializable"
    );
}

#[test]
fn bytearray_top_jsonl() {
    let out = map_expr("target = bytearray(b'ab')", "jsonl");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&out.stdout), r#""#);
    assert_eq!(
        last_stderr_line(&out),
        "Error: TypeError: Object of type bytearray is not JSON serializable"
    );
}

#[test]
fn frozenset_top_json() {
    let out = map_expr("target = frozenset({1})", "json");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        r#"[
"#
    );
    assert_eq!(
        last_stderr_line(&out),
        "Error: TypeError: Object of type frozenset is not JSON serializable"
    );
}

#[test]
fn list_frozenset_csv() {
    let out = map_expr("target = [frozenset({1})]", "csv");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        r#"id,name
"#
    );
    assert_eq!(
        last_stderr_line(&out),
        "Error: TypeError: Object of type frozenset is not JSON serializable"
    );
}

#[test]
fn list_bytearray_tsv() {
    let out = map_expr("target = [bytearray(b'ab')]", "tsv");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        r#"id	name
"#
    );
    assert_eq!(
        last_stderr_line(&out),
        "Error: TypeError: Object of type bytearray is not JSON serializable"
    );
}

#[test]
fn bytes_nonutf8_json() {
    let out = map_expr("target = b'\\xff\\x00a'", "json");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        r#"[
"#
    );
    assert_eq!(
        last_stderr_line(&out),
        "Error: UnicodeDecodeError: 'utf-8' codec can't decode byte 0xff in position 0: invalid start byte"
    );
}

#[test]
fn bytes_in_set_json() {
    let out = map_expr("target = {b'ab'}", "json");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        r#"[
"#
    );
    assert_eq!(
        last_stderr_line(&out),
        "Error: TypeError: Object of type set is not JSON serializable"
    );
}
