//! The command-line surface of upstream's click CLI (`src/linkml_map/cli/cli.py`, v0.6.0):
//! repeatable `-T` and spec directories, `--emit-spec`, `-F`, click's usage errors, the
//! `--continue-on-error` error lines, and the positional `SCHEMA` of `derive-schema`.
//!
//! Every expectation was produced by upstream `linkml-map` v0.6.0 (the frozen-lock venv) on
//! the same files.

use std::path::Path;
use std::process::{Command, Output};

use tempfile::{TempDir, tempdir};

const SCHEMA: &str = "\
id: https://example.org/src
name: src
prefixes:
  linkml: https://w3id.org/linkml/
default_prefix: src
imports:
- linkml:types
classes:
  Person:
    attributes:
      id:
        identifier: true
      name: {}
      age:
        range: integer
  Org:
    attributes:
      id:
        identifier: true
      label: {}
";

/// `specs/b_person.yaml`, `specs/a_org.yaml` and `specs/sub/c_dup.yml` (a YAML list of
/// partial specs, deriving `Agent` a second time).
const SPECS: [(&str, &str); 3] = [
    (
        "specs/b_person.yaml",
        "\
id: spec-b
title: B title
class_derivations:
  Agent:
    populated_from: Person
    slot_derivations:
      id: {}
      name: {}
      years:
        populated_from: age
",
    ),
    (
        "specs/a_org.yaml",
        "\
id: spec-a
class_derivations:
  Organization:
    populated_from: Org
    slot_derivations:
      id: {}
      label: {}
",
    ),
    (
        "specs/sub/c_dup.yml",
        "\
- class_derivations:
    Agent:
      populated_from: Person
      slot_derivations:
        id: {}
        nick:
          populated_from: name
",
    ),
];

struct Fixture {
    dir: TempDir,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("specs/sub")).unwrap();
        std::fs::create_dir_all(root.join("data")).unwrap();
        std::fs::write(root.join("schema.yaml"), SCHEMA).unwrap();
        for (path, text) in SPECS {
            std::fs::write(root.join(path), text).unwrap();
        }
        std::fs::write(
            root.join("data/Person.tsv"),
            "id\tname\tage\nP1\tAnn\t30\nP2\tBob\tx\n",
        )
        .unwrap();
        std::fs::write(root.join("data/Org.tsv"), "id\tlabel\nO1\tAcme\n").unwrap();
        Self { dir }
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn write(&self, rel: &str, text: &str) {
        std::fs::write(self.root().join(rel), text).unwrap();
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
            .current_dir(self.root())
            .args(args)
            .output()
            .unwrap()
    }
}

fn stdout(out: &Output) -> String {
    String::from_utf8(out.stdout.clone()).unwrap()
}

fn stderr(out: &Output) -> String {
    String::from_utf8(out.stderr.clone()).unwrap()
}

/// The last non-empty line of stderr.
fn last_line(out: &Output) -> String {
    stderr(out)
        .lines()
        .rfind(|l| !l.trim().is_empty())
        .unwrap_or("")
        .to_owned()
}

/// click's usage error: the usage line, the help hint, then `Error: <message>`; status 2.
fn assert_usage_error(out: &Output, command: &str, metavars: &str, message: &str) {
    assert_eq!(out.status.code(), Some(2), "{}", stderr(out));
    assert_eq!(
        stderr(out),
        format!(
            "Usage: linkml-tr-rs {command} [OPTIONS] {metavars}\n\
             Try 'linkml-tr-rs {command} --help' for help.\n\nError: {message}\n"
        )
    );
}

// ── -T: several files, directories, the merge ───────────────────────────────

/// `-T DIR`: the directory's `.yaml` and `.yml` files, sorted part by part
/// (`a_org.yaml`, `b_person.yaml`, `sub/c_dup.yml`), merged; both `Agent` derivations run.
#[test]
fn spec_directory_is_merged_in_path_order() {
    let f = Fixture::new();
    let out = f.run(&[
        "map-data",
        "-T",
        "specs",
        "-s",
        "schema.yaml",
        "-f",
        "yaml",
        "data",
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        stdout(&out),
        "id: O1\nlabel: Acme\n---\nid: P1\nname: Ann\nyears: 30\n---\nid: P2\nname: Bob\n\
         years: x\n---\nid: P1\nnick: Ann\n---\nid: P2\nnick: Bob\n"
    );
}

/// `-T` given twice: the files in the order given.
#[test]
fn repeated_spec_option_merges_in_order() {
    let f = Fixture::new();
    let out = f.run(&[
        "map-data",
        "-T",
        "specs/b_person.yaml",
        "--transformer-specification",
        "specs/a_org.yaml",
        "--schema",
        "schema.yaml",
        "-f",
        "jsonl",
        "data",
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        stdout(&out),
        "{\"id\": \"P1\", \"name\": \"Ann\", \"years\": 30}\n\
         {\"id\": \"P2\", \"name\": \"Bob\", \"years\": \"x\"}\n\
         {\"id\": \"O1\", \"label\": \"Acme\"}\n"
    );
}

/// `--entity` keeps every derivation of that name, from every merged file.
#[test]
fn entity_filters_the_merged_spec() {
    let f = Fixture::new();
    let out = f.run(&[
        "map-data",
        "-T",
        "specs",
        "--entity",
        "Agent",
        "-s",
        "schema.yaml",
        "-f",
        "jsonl",
        "data",
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        stdout(&out),
        "{\"id\": \"P1\", \"name\": \"Ann\", \"years\": 30}\n\
         {\"id\": \"P2\", \"name\": \"Bob\", \"years\": \"x\"}\n\
         {\"id\": \"P1\", \"nick\": \"Ann\"}\n{\"id\": \"P2\", \"nick\": \"Bob\"}\n"
    );
    let out = f.run(&[
        "map-data",
        "-T",
        "specs",
        "--entity",
        "Nope",
        "-s",
        "schema.yaml",
        "data",
    ]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        last_line(&out),
        "Error: --entity 'Nope' did not match any class_derivation. Available: Organization, \
         Agent, Agent"
    );
}

/// The spec loading failures upstream's `spec_merge` raises, and `SchemaView(None)`.
#[test]
fn spec_loading_failures_are_upstreams() {
    let f = Fixture::new();
    f.write("empty.yaml", "");
    std::fs::create_dir_all(f.root().join("emptydir")).unwrap();
    for (args, want) in [
        (
            vec!["map-data", "-s", "schema.yaml", "data"],
            "Error: SpecMergeError: No YAML files found in the provided paths",
        ),
        (
            vec!["map-data", "-T", "emptydir", "-s", "schema.yaml", "data"],
            "Error: SpecMergeError: No YAML files found in the provided paths",
        ),
        (
            vec!["map-data", "-T", "empty.yaml", "-s", "schema.yaml", "data"],
            "Error: SpecMergeError: No valid spec dicts found in the provided files",
        ),
        (
            vec!["map-data", "-T", "nope.yaml", "-s", "schema.yaml", "data"],
            "Error: FileNotFoundError: Spec path does not exist: nope.yaml",
        ),
        (
            vec!["map-data", "-T", "specs", "data"],
            "Error: AttributeError: 'NoneType' object has no attribute 'name'",
        ),
    ] {
        let out = f.run(&args);
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert_eq!(last_line(&out), want, "{args:?}");
    }
}

// ── --emit-spec ──────────────────────────────────────────────────────────────

/// `_emit_spec_to_file`: `yaml_dumper.dumps(tr.specification)` of the merged spec, after
/// `--entity`, written before the input is read (so even when it then fails).
#[test]
fn emit_spec_writes_the_resolved_spec() {
    let f = Fixture::new();
    let out = f.run(&[
        "map-data",
        "-T",
        "specs",
        "--entity",
        "Agent",
        "-s",
        "schema.yaml",
        "--emit-spec",
        "em.yaml",
        "nope_dir",
    ]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        last_line(&out),
        "Error: FileNotFoundError: [Errno 2] No such file or directory: 'nope_dir'"
    );
    assert_eq!(
        std::fs::read_to_string(f.root().join("em.yaml")).unwrap(),
        "\
id: spec-a
title: B title
class_derivations:
- name: Agent
  populated_from: Person
  slot_derivations:
    id:
      name: id
    name:
      name: name
    years:
      name: years
      populated_from: age
- name: Agent
  populated_from: Person
  slot_derivations:
    id:
      name: id
    nick:
      name: nick
      populated_from: name
"
    );
    // `open(emit_spec, "w")` in a directory that does not exist.
    let out = f.run(&[
        "map-data",
        "-T",
        "specs",
        "-s",
        "schema.yaml",
        "--emit-spec",
        "nodir/em.yaml",
        "data",
    ]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        last_line(&out),
        "Error: FileNotFoundError: [Errno 2] No such file or directory: 'nodir/em.yaml'"
    );
}

// ── click's usage errors ─────────────────────────────────────────────────────

#[test]
fn unknown_output_format_is_a_usage_error() {
    let f = Fixture::new();
    for value in ["xml", "YAML", "auto"] {
        let out = f.run(&["map-data", "-f", value, "-T", "a", "b"]);
        assert_usage_error(
            &out,
            "map-data",
            "INPUT_DATA",
            &format!(
                "Invalid value for '--output-format' / '-f': '{value}' is not one of 'yaml', \
                 'json', 'jsonl', 'tsv', 'csv', 'parquet', 'duckdb'."
            ),
        );
    }
}

#[test]
fn missing_arguments_are_usage_errors() {
    let f = Fixture::new();
    for (args, command, metavars, name) in [
        (vec!["map-data"], "map-data", "INPUT_DATA", "INPUT_DATA"),
        (
            vec!["derive-schema", "-T", "x"],
            "derive-schema",
            "SCHEMA",
            "SCHEMA",
        ),
        (vec!["invert"], "invert", "SCHEMA", "SCHEMA"),
        (
            vec!["validate-spec"],
            "validate-spec",
            "SPEC_FILES...",
            "SPEC_FILES...",
        ),
    ] {
        let out = f.run(&args);
        assert_usage_error(
            &out,
            command,
            metavars,
            &format!("Missing argument '{name}'."),
        );
    }
}

/// `-F` and `--emit-spec` are click `Path`s; options are checked in the order given, before
/// any argument.
#[test]
fn path_options_are_checked_as_click_does() {
    let f = Fixture::new();
    std::fs::create_dir_all(f.root().join("d")).unwrap();
    for (args, message) in [
        (
            vec!["map-data", "-F", "nope.py", "x"],
            "Invalid value for '-F' / '--functions': File 'nope.py' does not exist.",
        ),
        (
            vec!["map-data", "-F", "d", "x"],
            "Invalid value for '-F' / '--functions': File 'd' is a directory.",
        ),
        (
            vec!["map-data", "--emit-spec", "d", "x"],
            "Invalid value for '--emit-spec': File 'd' is a directory.",
        ),
        // No INPUT_DATA either: the option is reported first.
        (
            vec!["map-data", "-F", "nope.py"],
            "Invalid value for '-F' / '--functions': File 'nope.py' does not exist.",
        ),
        (
            vec!["map-data", "x", "-F", "nope.py", "--emit-spec", "d"],
            "Invalid value for '-F' / '--functions': File 'nope.py' does not exist.",
        ),
    ] {
        assert_usage_error(&f.run(&args), "map-data", "INPUT_DATA", message);
    }
    // validate-spec: the option before the (earlier) argument.
    assert_usage_error(
        &f.run(&[
            "validate-spec",
            "nope2.yaml",
            "--source-schema",
            "nope.yaml",
        ]),
        "validate-spec",
        "SPEC_FILES...",
        "Invalid value for '--source-schema': Path 'nope.yaml' does not exist.",
    );
    assert_usage_error(
        &f.run(&["validate-spec", "--emit-spec", "d", "specs"]),
        "validate-spec",
        "SPEC_FILES...",
        "Invalid value for '--emit-spec': File 'd' is a directory.",
    );
}

/// An existing `-F` module: upstream imports it; this port cannot run Python and says so.
#[test]
fn functions_module_is_refused() {
    let f = Fixture::new();
    f.write("ext.py", "");
    let out = f.run(&[
        "map-data",
        "-F",
        "ext.py",
        "-T",
        "specs",
        "-s",
        "schema.yaml",
        "data",
    ]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        last_line(&out),
        "Error: --functions is not supported: linkml-tr-rs cannot load the Python extension \
         module ext.py"
    );
    assert!(out.stdout.is_empty());
}

/// `-v`/`-q` are group options: after the subcommand click does not know them.
#[test]
fn logging_flags_after_the_subcommand_are_refused() {
    let f = Fixture::new();
    let out = f.run(&["map-data", "-v", "x"]);
    assert_eq!(out.status.code(), Some(2));
    let out = f.run(&["-v", "map-data", "-T", "specs", "-s", "schema.yaml", "data"]);
    assert!(out.status.success(), "{}", stderr(&out));
}

// ── --continue-on-error ──────────────────────────────────────────────────────

/// `report_error` prints `  - {err}`, where `_map_rows` has set the row's position in its
/// block (a constants-only block's one row is 0) and the class derivation's name.
#[test]
fn continue_on_error_lines_are_upstreams() {
    let f = Fixture::new();
    f.write(
        "bad.yaml",
        "\
class_derivations:
  Const:
    slot_derivations:
      k:
        value: abc
        range: integer
  Agent:
    populated_from: Person
    slot_derivations:
      id: {}
      x:
        populated_from: age
        expr: \"int({age})\"
",
    );
    let out = f.run(&[
        "map-data",
        "-T",
        "bad.yaml",
        "-s",
        "schema.yaml",
        "--continue-on-error",
        "-f",
        "jsonl",
        "data",
    ]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(stdout(&out), "{\"id\": \"P1\", \"x\": 30}\n");
    let lines: Vec<String> = stderr(&out)
        .lines()
        .filter(|l| l.starts_with("  - ") || l.contains("transformation error"))
        .map(str::to_owned)
        .collect();
    assert_eq!(
        lines,
        [
            "  - invalid literal for int() with base 10: 'abc'; class_derivation=Const; \
             slot_derivation=k; row=0",
            "  - invalid literal for int() with base 10: 'x'; class_derivation=Agent (from \
             Person); slot_derivation=x (from age); row=1",
            "2 transformation error(s)",
        ]
    );
}

/// Single-object input: `_map_data_single` reports its one `TransformationError` without a
/// row; any other exception is not caught.
#[test]
fn continue_on_error_single_object_is_upstreams() {
    let f = Fixture::new();
    f.write(
        "bad.yaml",
        "\
class_derivations:
  Agent:
    populated_from: Person
    slot_derivations:
      id: {}
      x:
        populated_from: age
        expr: \"int({age})\"
",
    );
    f.write("one.yaml", "id: P1\nname: Ann\nage: x\n");
    let out = f.run(&[
        "map-data",
        "-T",
        "bad.yaml",
        "-s",
        "schema.yaml",
        "--source-type",
        "Person",
        "--continue-on-error",
        "one.yaml",
    ]);
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    assert!(
        stderr(&out).ends_with(
            "\n\n1 transformation error:\n  - invalid literal for int() with base 10: 'x'; \
             class_derivation=Agent (from Person); slot_derivation=x (from age)\n"
        ),
        "{}",
        stderr(&out)
    );
    // No `--source-type` and no `tree_root`: `tr.index` raises `ValueError`.
    let out = f.run(&[
        "map-data",
        "-T",
        "bad.yaml",
        "-s",
        "schema.yaml",
        "--continue-on-error",
        "one.yaml",
    ]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        last_line(&out),
        "Error: ValueError: not enough values to unpack (expected 1, got 0)"
    );
}

/// engine.py `transform_spec` raises `FileNotFoundError` when no row block has data.
#[test]
fn no_input_data_is_a_file_not_found_error() {
    let f = Fixture::new();
    std::fs::write(f.root().join("data/Other.tsv"), "id\nX\n").unwrap();
    let out = f.run(&[
        "map-data",
        "-T",
        "specs/b_person.yaml",
        "-s",
        "schema.yaml",
        "data/Other.tsv",
    ]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        last_line(&out),
        "Error: FileNotFoundError: No input data for any class derivation: expected one of \
         ['Person'], found ['Other']"
    );
}

// ── derive-schema ────────────────────────────────────────────────────────────

/// `derive-schema -T ... SCHEMA`: positional schema, several specs; `-s` still works.
#[test]
fn derive_schema_takes_a_positional_schema_and_several_specs() {
    let f = Fixture::new();
    let positional = f.run(&[
        "derive-schema",
        "-T",
        "specs/a_org.yaml",
        "-T",
        "specs/b_person.yaml",
        "schema.yaml",
    ]);
    assert!(positional.status.success(), "{}", stderr(&positional));
    let text = stdout(&positional);
    assert!(
        text.contains("  Organization:\n") && text.contains("  Agent:\n"),
        "{text}"
    );
    let option = f.run(&[
        "derive-schema",
        "-T",
        "specs/a_org.yaml",
        "-T",
        "specs/b_person.yaml",
        "-s",
        "schema.yaml",
    ]);
    assert_eq!(positional.stdout, option.stdout);
    let out = f.run(&["derive-schema", "schema.yaml"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        last_line(&out),
        "Error: SpecMergeError: No YAML files found in the provided paths"
    );
}
