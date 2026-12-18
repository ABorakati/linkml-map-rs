//! `linkml:` metamodel imports, schemas without `linkml:types`, and `http:` imports, through
//! every command that loads a schema.
//!
//! `expected/meta`, `expected/notypes` and `expected/remote` (under `tests/data/imports/`) hold
//! what upstream `linkml-map` v0.6.0 (with `linkml-runtime` 1.12.1) prints for the same
//! commands, run from the fixture directory; for `remote`, against a local HTTP server serving
//! `remote/`, with its address written as `{base}`.
//!
//! - `linkml:meta` brings the metamodel's 46 classes, 236 slots, enums and types into the
//!   closure (`SchemaView._get_dict`): `schema_definition` is a second `tree_root` class, so
//!   `map-data` without `--source-type` fails in `ObjectTransformer.index`'s
//!   `[target] = [...]` (`object_transformer.py` L336); metamodel classes and slots can be
//!   `populated_from`, copied by `derive-schema` and inverted; a user attribute
//!   `close-mappings` takes `close_mappings` from the metamodel's `close mappings` in
//!   `slot_name_mappings()`.
//! - Without `linkml:types`, `all_types()` is empty: `integer` neither coerces a value
//!   (`coercible_datatype`, `transformer.py` L113) nor marks a CSV column numeric
//!   (`data_loaders.py` L56), and `range: string` is an unknown range (`validator.py` L555).
//! - An `http:` import is fetched by `hbreader.hbopen`; its relative imports resolve against
//!   `response.url`; a 404 raises `urllib.error.HTTPError`.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/imports")
        .canonicalize()
        .unwrap()
}

fn run_in(cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap()
}

fn stdout_in(cwd: &Path, args: &[&str]) -> String {
    let output = run_in(cwd, args);
    assert!(
        output.status.success(),
        "{args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

/// The last stderr line of a run that fails with status 1.
fn error_in(cwd: &Path, args: &[&str]) -> String {
    let output = run_in(cwd, args);
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(1), "{args:?}: {stderr}");
    stderr.lines().last().unwrap_or_default().to_owned()
}

fn expected(name: &str) -> String {
    std::fs::read_to_string(dir().join("expected").join(name)).unwrap()
}

// ── linkml:meta ──────────────────────────────────────────────────────────────

fn meta() -> PathBuf {
    dir().join("meta")
}

#[test]
fn map_data_without_a_source_type_finds_two_tree_roots() {
    let line = error_in(
        &meta(),
        &[
            "map-data",
            "-T",
            "spec.yaml",
            "-s",
            "schema.yaml",
            "person.yaml",
        ],
    );
    assert_eq!(
        line,
        format!("Error: {}", expected("meta/no_source_type.txt").trim_end())
    );
}

#[test]
fn map_data_reads_metamodel_slots() {
    let args = [
        "map-data",
        "-T",
        "spec.yaml",
        "-s",
        "schema.yaml",
        "--source-type",
        "Person",
        "person.yaml",
    ];
    assert_eq!(stdout_in(&meta(), &args), expected("meta/single.yaml"));
    let args = [
        "map-data",
        "-T",
        "spec.yaml",
        "-s",
        "schema.yaml",
        "Person.csv",
    ];
    assert_eq!(stdout_in(&meta(), &args), expected("meta/tabular.yaml"));
}

/// `close_mappings` is not a slot of `Person`; `slot_name_mappings()` maps it to the user's
/// attribute `close-mappings` (of `Other`), not to the metamodel's `close mappings`.
#[test]
fn map_data_slot_name_mapping_prefers_a_clashing_user_attribute() {
    let args = [
        "map-data",
        "-T",
        "spec_clash.yaml",
        "-s",
        "schema.yaml",
        "Person.csv",
    ];
    assert_eq!(
        error_in(&meta(), &args),
        format!("Error: {}", expected("meta/clash.txt").trim_end())
    );
}

#[test]
fn derive_schema_copies_metamodel_classes_and_slots() {
    let args = [
        "derive-schema",
        "-T",
        "spec_derive.yaml",
        "-s",
        "schema.yaml",
    ];
    assert_eq!(stdout_in(&meta(), &args), expected("meta/derive.yaml"));
}

#[test]
fn invert_reads_metamodel_classes_and_slots() {
    let args = ["invert", "-T", "spec_inv.yaml", "schema.yaml"];
    assert_eq!(stdout_in(&meta(), &args), expected("meta/invert.yaml"));
}

#[test]
fn validate_spec_sees_metamodel_classes() {
    let args = [
        "validate-spec",
        "--source-schema",
        "schema.yaml",
        "spec_inv.yaml",
    ];
    assert_validate_output(&meta(), &args, Some(1), "meta/validate");
}

/// `validate-spec`'s stdout and stderr are upstream's, and so is its exit status.
fn assert_validate_output(cwd: &Path, args: &[&str], status: Option<i32>, expected_stem: &str) {
    let output = run_in(cwd, args);
    assert_eq!(output.status.code(), status, "{args:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        expected(&format!("{expected_stem}.stdout"))
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        expected(&format!("{expected_stem}.stderr"))
    );
}

// ── no linkml:types ──────────────────────────────────────────────────────────

fn notypes() -> PathBuf {
    dir().join("notypes")
}

#[test]
fn builtin_types_coerce_only_when_linkml_types_is_imported() {
    for target in ["target", "target_types"] {
        for (input, kind) in [("object.yaml", "object"), ("A.csv", "csv")] {
            let args = [
                "map-data",
                "-T",
                "spec.yaml",
                "-s",
                "source.yaml",
                "--target-schema",
                &format!("{target}.yaml"),
                "--source-type",
                "A",
                input,
            ];
            assert_eq!(
                stdout_in(&notypes(), &args),
                expected(&format!("notypes/{target}_{kind}.yaml")),
                "{target} {input}"
            );
        }
    }
}

#[test]
fn validate_spec_flags_a_builtin_range_without_linkml_types() {
    let args = [
        "validate-spec",
        "--source-schema",
        "source.yaml",
        "--target-schema",
        "target.yaml",
        "spec_range.yaml",
    ];
    assert_validate_output(&notypes(), &args, Some(0), "notypes/validate");
}

// ── http: imports ────────────────────────────────────────────────────────────

/// Serve `tests/data/imports/remote/` on a loopback port, with `/redir/<p>` redirecting to
/// `/sub/<p>`, until the test process ends. Returns `http://127.0.0.1:<port>`.
fn serve_remote() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let root = dir().join("remote");
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let path = line.split(' ').nth(1).unwrap_or_default().to_owned();
            loop {
                let mut header = String::new();
                reader.read_line(&mut header).unwrap();
                if header.trim().is_empty() {
                    break;
                }
            }
            let (status, extra, body) = if let Some(rest) = path.strip_prefix("/redir/") {
                (302, format!("Location: /sub/{rest}\r\n"), String::new())
            } else {
                match std::fs::read_to_string(root.join(path.trim_start_matches('/'))) {
                    Ok(body) => (200, String::new(), body),
                    Err(_) => (404, String::new(), String::new()),
                }
            };
            let response = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).unwrap();
        }
    });
    base
}

/// A scratch directory holding the root schema (importing `import`), the spec and the data.
fn remote_case(base: &str, import: &str) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let template = std::fs::read_to_string(dir().join("remote/root.yaml.in")).unwrap();
    let root = template
        .replace("{base}", base)
        .replace("{import}", &import.replace("{base}", base));
    std::fs::write(tmp.path().join("root.yaml"), root).unwrap();
    std::fs::copy(dir().join("remote/spec.yaml"), tmp.path().join("spec.yaml")).unwrap();
    std::fs::copy(
        dir().join("person_colour.yaml"),
        tmp.path().join("person.yaml"),
    )
    .unwrap();
    tmp
}

#[test]
fn map_data_fetches_http_curie_and_redirected_imports() {
    let base = serve_remote();
    for import in ["{base}/sub/person", "rem:person", "{base}/redir/person"] {
        let case = remote_case(&base, import);
        let args = [
            "map-data",
            "-T",
            "spec.yaml",
            "-s",
            "root.yaml",
            "person.yaml",
        ];
        assert_eq!(
            stdout_in(case.path(), &args),
            expected("remote/map_data.yaml"),
            "{import}"
        );
    }
}

#[test]
fn derive_schema_and_invert_fetch_http_imports() {
    let base = serve_remote();
    let case = remote_case(&base, "{base}/sub/person");
    let args = ["derive-schema", "-T", "spec.yaml", "-s", "root.yaml"];
    assert_eq!(
        stdout_in(case.path(), &args),
        expected("remote/derive.yaml").replace("{base}", &base)
    );
    let args = ["invert", "-T", "spec.yaml", "root.yaml"];
    assert_eq!(
        stdout_in(case.path(), &args),
        expected("remote/invert.yaml")
    );
}

#[test]
fn an_http_import_that_is_not_there_raises_http_error() {
    let base = serve_remote();
    let case = remote_case(&base, "{base}/sub/nothere");
    let line = format!(
        "Error: {}",
        expected("remote/missing.txt")
            .trim_end()
            .replace("{base}", &base)
    );
    for args in [
        &[
            "map-data",
            "-T",
            "spec.yaml",
            "-s",
            "root.yaml",
            "person.yaml",
        ][..],
        &["derive-schema", "-T", "spec.yaml", "-s", "root.yaml"],
        &["validate-spec", "--source-schema", "root.yaml", "spec.yaml"],
    ] {
        assert_eq!(error_in(case.path(), args), line, "{args:?}");
    }
}
