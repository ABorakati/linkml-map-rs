//! A `!!set` value in a permissible-value derivation's `overrides` is accepted, and the
//! CLI writes what upstream linkml-map v0.6.0 writes for it.
//!
//! Upstream loads specs with `yaml.safe_load`, which builds a `set` for `!!set`, and neither
//! command reads the `overrides` of a permissible-value derivation. The expected texts are
//! upstream's stdout (`permissible_value_overrides/`).
//! `!!binary` is not covered: the port has no `bytes` value (see `pyyaml/load.rs`).

use std::process::Command;

const SOURCE: &str = "id: https://example.org/source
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
";

const TARGET: &str = "id: https://example.org/target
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
";

const SPEC: &str = "class_derivations:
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
        overrides: !!set {a: null, b: null}
      green:
        populated_from: green
";

const DATA: &str = "- id: t1
  color: red
- id: t2
  color: green
";

const UPSTREAM_DERIVE: &str = include_str!("permissible_value_overrides/derive.yaml");
const UPSTREAM_MAP: &str = include_str!("permissible_value_overrides/map.yaml");

fn write_fixture(dir: &std::path::Path) {
    for (name, text) in [
        ("source.yaml", SOURCE),
        ("target.yaml", TARGET),
        ("spec.yaml", SPEC),
        ("data.yaml", DATA),
    ] {
        std::fs::write(dir.join(name), text).unwrap();
    }
}

fn run(dir: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("runs")
}

#[test]
fn derive_schema_accepts_a_set_in_permissible_value_overrides() {
    let dir = tempfile::tempdir().unwrap();
    write_fixture(dir.path());
    let out = run(
        dir.path(),
        &["derive-schema", "-T", "spec.yaml", "source.yaml"],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8(out.stdout).unwrap(), UPSTREAM_DERIVE);
}

#[test]
fn map_data_accepts_a_set_in_permissible_value_overrides() {
    let dir = tempfile::tempdir().unwrap();
    write_fixture(dir.path());
    let out = run(
        dir.path(),
        &[
            "map-data",
            "-T",
            "spec.yaml",
            "-s",
            "source.yaml",
            "--target-schema",
            "target.yaml",
            "--source-type",
            "Thing",
            "data.yaml",
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8(out.stdout).unwrap(), UPSTREAM_MAP);
}
