//! Schemas with local `imports`, through every command that loads one.
//!
//! The fixtures in `tests/data/imports/` spread the source schema over three files
//! (`src/main.yaml` imports `parts/person`, which imports `../common/vocab`) and the target
//! schema over two. `expected/` holds what upstream `linkml-map` (v0.6.0) prints for the
//! same commands, run from that directory.
//!
//! Upstream's `SchemaView` loads the imports closure the first time anything reads it
//! (`utils/schemaview.py` L480-589): `Person` and its `tree_root`, the `Colour` enum and the
//! attributes of the imported classes resolve as if declared in the root schema, while
//! `default_range` stays the root's (`induced_slot`, L1949), so the imported file's
//! `default_range: integer` leaves `code: '007'` a string. A missing import raises
//! `FileNotFoundError` there, which ends every command with exit status 1.

use std::path::PathBuf;
use std::process::{Command, Output};

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/imports")
        .canonicalize()
        .unwrap()
}

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
        .args(args)
        .current_dir(dir())
        .output()
        .unwrap()
}

fn stdout_of(args: &[&str]) -> String {
    let output = run(args);
    assert!(
        output.status.success(),
        "{args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn expected(name: &str) -> String {
    std::fs::read_to_string(dir().join("expected").join(name)).unwrap()
}

/// Upstream's `FileNotFoundError` for `missing_import.yaml`'s `parts/not_there`: the path is
/// `os.path.abspath` of the import joined to the importer's directory.
fn missing_import_error() -> String {
    format!(
        "[Errno 2] No such file or directory: '{}'",
        dir().join("parts/not_there.yaml").display()
    )
}

fn assert_missing_import(args: &[&str]) {
    let output = run(args);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{args:?}: {stderr}");
    assert!(
        stderr.contains(&missing_import_error()),
        "{args:?}: {stderr}"
    );
}

#[test]
fn map_data_single_object_resolves_imported_classes() {
    let args = [
        "map-data",
        "-T",
        "spec.yaml",
        "-s",
        "src/main.yaml",
        "person.yaml",
    ];
    assert_eq!(stdout_of(&args), expected("single.yaml"));
}

#[test]
fn map_data_single_object_with_imported_target_schema() {
    let args = [
        "map-data",
        "-T",
        "spec.yaml",
        "-s",
        "src/main.yaml",
        "--target-schema",
        "tgt/agent.yaml",
        "-f",
        "json",
        "person.yaml",
    ];
    assert_eq!(stdout_of(&args), expected("single_tgt.json"));
}

#[test]
fn map_data_tabular_coerces_with_imported_ranges_and_root_default_range() {
    let args = [
        "map-data",
        "-T",
        "spec.yaml",
        "-s",
        "src/main.yaml",
        "Person.csv",
    ];
    assert_eq!(stdout_of(&args), expected("tabular.yaml"));
    let args = [
        "map-data",
        "-T",
        "spec.yaml",
        "-s",
        "src/main.yaml",
        "--target-schema",
        "tgt/agent.yaml",
        "-f",
        "jsonl",
        "Person.csv",
    ];
    assert_eq!(stdout_of(&args), expected("tabular_tgt.jsonl"));
}

#[test]
fn map_data_curie_import() {
    let args = [
        "map-data",
        "-T",
        "spec_curie.yaml",
        "-s",
        "curie.yaml",
        "person_colour.yaml",
    ];
    assert_eq!(stdout_of(&args), expected("single_curie.yaml"));
}

#[test]
fn map_data_fails_on_a_missing_import() {
    let spec = ["-T", "spec_id.yaml", "-s", "missing_import.yaml"];
    assert_missing_import(&[&["map-data"][..], &spec, &["person_id.yaml"]].concat());
    assert_missing_import(&[&["map-data"][..], &spec, &["Person.csv"]].concat());
    // The run ends with the last line of upstream's traceback.
    for input in ["person_id.yaml", "Person.csv"] {
        let stderr =
            String::from_utf8(run(&[&["map-data"][..], &spec, &[input]].concat()).stderr).unwrap();
        assert_eq!(
            stderr.lines().last(),
            Some(format!("Error: FileNotFoundError: {}", missing_import_error()).as_str()),
            "{stderr}"
        );
    }
}

#[test]
fn derive_schema_follows_relative_and_curie_imports() {
    let args = ["derive-schema", "-T", "spec.yaml", "-s", "src/main.yaml"];
    assert_eq!(stdout_of(&args), expected("derive.yaml"));
    let args = ["derive-schema", "-T", "spec_curie.yaml", "-s", "curie.yaml"];
    assert_eq!(stdout_of(&args), expected("derive_curie.yaml"));
}

#[test]
fn derive_schema_fails_on_a_missing_import() {
    assert_missing_import(&[
        "derive-schema",
        "-T",
        "spec_id.yaml",
        "-s",
        "missing_import.yaml",
    ]);
}

#[test]
fn invert_reads_imported_classes() {
    let args = ["invert", "-T", "spec_inv.yaml", "src/main.yaml"];
    assert_eq!(stdout_of(&args), expected("invert.yaml"));
}

#[test]
fn invert_fails_on_a_missing_import_with_file_not_found() {
    let args = ["invert", "-T", "spec_id.yaml", "missing_import.yaml"];
    assert_missing_import(&args);
    let stderr = String::from_utf8(run(&args).stderr).unwrap();
    assert!(
        stderr.contains(&format!("FileNotFoundError: {}", missing_import_error())),
        "{stderr}"
    );
}

#[test]
fn validate_spec_resolves_imported_classes_and_slots() {
    let output = run(&[
        "validate-spec",
        "--source-schema",
        "src/main.yaml",
        "--target-schema",
        "tgt/agent.yaml",
        "spec_id.yaml",
    ]);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "spec_id.yaml: ok\n",
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.status.success());
}

// PARITY: upstream `validate-spec` checks the spec against the source schema as written:
// `validator.py` never applies `source_schema_patches`.
#[test]
fn validate_spec_does_not_apply_source_schema_patches() {
    let output = run(&[
        "validate-spec",
        "--source-schema",
        "src/main.yaml",
        "spec_patch.yaml",
    ]);
    assert_eq!(output.status.code(), Some(1));
    let all = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    for line in expected("validate_patch.txt").lines() {
        assert!(all.contains(line), "missing {line:?} in {all}");
    }
}

#[test]
fn validate_spec_fails_on_a_missing_import() {
    assert_missing_import(&[
        "validate-spec",
        "--source-schema",
        "missing_import.yaml",
        "spec_id.yaml",
    ]);
}
