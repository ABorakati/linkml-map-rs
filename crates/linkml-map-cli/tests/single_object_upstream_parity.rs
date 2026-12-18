//! Single-object input (`map-data FILE` where FILE is neither `.tsv`/`.csv` nor a
//! directory) behaves as upstream linkml-map v0.6.0's `cli.py::_map_data_single`.
//!
//! Upstream reads the whole file with `yaml.safe_load` (then `json.loads` when
//! PyYAML raises a `yaml.YAMLError`), hands the one value to `map_object`, and
//! writes the result with `dump_output`, which opens the output file only once
//! the text is built. Every expected string below is what the upstream CLI
//! printed for the same input (`linkml-map map-data -T spec.yaml -s schema.yaml
//! -f FMT FILE`).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::{TempDir, tempdir};

const SCHEMA: &str = "\
id: https://example.org/so
name: so
prefixes:
  linkml: https://w3id.org/linkml/
imports:
  - linkml:types
default_range: string
classes:
  Rec:
    tree_root: true
    attributes:
      id:
        identifier: true
      a: {}
";

/// Renames both slots, so a value that went through the derivation is easy to
/// tell from one that did not.
const SPEC: &str = "\
id: https://example.org/so-transform
class_derivations:
  Out:
    populated_from: Rec
    slot_derivations:
      ident: {populated_from: id}
      label: {expr: \"a + '!'\"}
";

/// Fails on every object that has an `a`.
const FAILING_SPEC: &str = "\
id: https://example.org/so-transform
class_derivations:
  Out:
    populated_from: Rec
    slot_derivations:
      ident: {populated_from: id}
      label: {expr: \"a.nonexistent()\"}
";

/// `populated_from` names no slot of the source class.
const NO_SUCH_SLOT_SPEC: &str = "\
id: https://example.org/so-transform
class_derivations:
  Out:
    populated_from: Rec
    slot_derivations:
      ident: {populated_from: nosuch}
";

struct Case {
    dir: TempDir,
}

impl Case {
    fn new(spec: &str) -> Self {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("schema.yaml"), SCHEMA).unwrap();
        std::fs::write(dir.path().join("spec.yaml"), spec).unwrap();
        Self { dir }
    }

    fn file(&self, name: &str, text: &str) -> PathBuf {
        let path = self.dir.path().join(name);
        std::fs::write(&path, text).unwrap();
        path
    }

    fn out(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn run(&self, input: &Path, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
            .arg("map-data")
            .arg("-T")
            .arg(self.dir.path().join("spec.yaml"))
            .arg("-s")
            .arg(self.dir.path().join("schema.yaml"))
            .args(args)
            .arg(input)
            .output()
            .expect("runs")
    }

    /// stdout of a run that must succeed.
    fn stdout(&self, input: &Path, args: &[&str]) -> String {
        let output = self.run(input, args);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    /// A run that must fail, write nothing to stdout and create no `-o` file.
    fn fails_without_output(&self, input: &Path, args: &[&str]) -> String {
        let output = self.run(input, args);
        assert!(!output.status.success(), "{input:?} {args:?} succeeded");
        assert_eq!(String::from_utf8_lossy(&output.stdout), "");
        let out = self.out("out.yaml");
        let output_file = self.run(input, &[args, &["-o", out.to_str().unwrap()]].concat());
        assert!(!output_file.status.success());
        assert!(!out.exists(), "{input:?} {args:?} created the output file");
        String::from_utf8_lossy(&output.stderr).into_owned()
    }
}

/// PARITY: `map_object` returns a value that is not a dict unchanged, so a
/// top-level list is written as it was read (after `dump_output`'s own
/// null/empty stripping), not mapped item by item.
#[test]
fn top_level_yaml_list_is_returned_unchanged() {
    let case = Case::new(SPEC);
    let input = case.file("list.yaml", "- {id: r1, a: x}\n- {id: r2, a: null}\n");
    let expected = [
        ("yaml", "- id: r1\n  a: x\n- id: r2\n"),
        (
            "json",
            "[\n  {\n    \"id\": \"r1\",\n    \"a\": \"x\"\n  },\n  {\n    \"id\": \"r2\"\n  }\n]\n",
        ),
        (
            "jsonl",
            "{\"id\": \"r1\", \"a\": \"x\"}\n{\"id\": \"r2\"}\n",
        ),
        ("tsv", "id\ta\nr1\tx\nr2\tNone\n"),
        ("csv", "id,a\nr1,x\nr2,None\n"),
    ];
    for (format, want) in expected {
        assert_eq!(case.stdout(&input, &["-f", format]), want, "{format}");
    }
}

/// A one-item list stays a list (it is not unwrapped to its item).
#[test]
fn one_item_list_stays_a_list() {
    let case = Case::new(SPEC);
    let input = case.file("one.yaml", "- {id: r1, a: x}\n");
    assert_eq!(case.stdout(&input, &["-f", "yaml"]), "- id: r1\n  a: x\n");
    assert_eq!(
        case.stdout(&input, &["-f", "json"]),
        "[\n  {\n    \"id\": \"r1\",\n    \"a\": \"x\"\n  }\n]\n"
    );
    let nested = case.file("nested.yaml", "- - {id: r1}\n");
    assert_eq!(case.stdout(&nested, &["-f", "yaml"]), "- - id: r1\n");
}

/// The same for a JSON array.
#[test]
fn top_level_json_array_is_returned_unchanged() {
    let case = Case::new(SPEC);
    let input = case.file(
        "list.json",
        "[{\"id\": \"r1\", \"a\": \"x\"}, {\"id\": \"r2\"}]\n",
    );
    assert_eq!(
        case.stdout(&input, &["-f", "jsonl"]),
        "{\"id\": \"r1\", \"a\": \"x\"}\n{\"id\": \"r2\"}\n"
    );
    assert_eq!(case.stdout(&input, &["-f", "tsv"]), "id\ta\nr1\tx\nr2\t\n");
}

/// A dict is still mapped (the reference point for the cases above).
#[test]
fn a_dict_is_mapped() {
    let case = Case::new(SPEC);
    let input = case.file("dict.yaml", "id: r1\na: x\n");
    assert_eq!(
        case.stdout(&input, &["-f", "yaml"]),
        "ident: r1\nlabel: x!\n"
    );
}

/// PARITY: `yaml.safe_load` raises `ComposerError` ("expected a single document
/// in the stream") on a second document, a trailing `---` included; `json.loads`
/// then fails on the YAML text (`JSONDecodeError`).
#[test]
fn multi_document_yaml_is_an_error() {
    let case = Case::new(SPEC);
    for (name, text) in [
        ("multi.yaml", "id: r1\na: x\n---\nid: r2\n"),
        ("trailing.yaml", "id: r1\n---\n"),
        ("two_trailing.yaml", "id: r1\n---\n---\n"),
    ] {
        let input = case.file(name, text);
        case.fails_without_output(&input, &["-f", "yaml"]);
        case.fails_without_output(&input, &["-f", "jsonl"]);
    }
    // One document with markers around it is fine.
    let input = case.file("marked.yaml", "---\nid: r1\na: x\n...\n");
    assert_eq!(
        case.stdout(&input, &["-f", "yaml"]),
        "ident: r1\nlabel: x!\n"
    );
}

/// PARITY: when PyYAML rejects the text, `json.loads` reads it, and its
/// `JSONDecodeError` (CPython 3.12 `json.decoder`: message, then line, column and
/// character offset counted in code points) ends the traceback.
#[test]
fn text_neither_parser_reads_is_a_json_decode_error() {
    let case = Case::new(SPEC);
    for (name, text, want) in [
        (
            "multi.yaml",
            "id: r1\na: x\n---\nid: r2\n",
            "Expecting value: line 1 column 1 (char 0)",
        ),
        (
            "control.json",
            "{\"id\": \"r1\", \"a\": \"x\u{1}y\"}\n- z\n",
            "Invalid control character at: line 1 column 21 (char 20)",
        ),
        (
            "extra.json",
            "{\"id\": \"r1\"} {\"id\": \"r2\"}\n",
            "Extra data: line 1 column 14 (char 13)",
        ),
    ] {
        let input = case.file(name, text);
        let stderr = case.fails_without_output(&input, &["-f", "json"]);
        assert_eq!(
            stderr.lines().last(),
            Some(format!("Error: json.decoder.JSONDecodeError: {want}").as_str()),
            "{stderr}"
        );
    }
}

/// PARITY: an empty file, a null document or a file of comments loads as `None`,
/// which `map_object` returns, and `dump_output` raises `ValueError: No output to
/// be printed` before it opens the output file, in every format.
#[test]
fn a_null_document_is_no_output() {
    let case = Case::new(SPEC);
    for (name, text) in [
        ("empty.yaml", ""),
        ("null.yaml", "~\n"),
        ("comment.yaml", "# nothing\n"),
        ("null.json", "null\n"),
    ] {
        let input = case.file(name, text);
        for format in ["yaml", "json", "jsonl", "tsv", "csv"] {
            let stderr = case.fails_without_output(&input, &["-f", format]);
            assert!(
                stderr.contains("No output to be printed"),
                "{name} {format}: {stderr}"
            );
        }
    }
}

/// PARITY: a failed transformation writes nothing: upstream raises out of
/// `map_object` before `dump_output`, and with `--continue-on-error` reports the
/// error and exits 1, still without writing.
#[test]
fn a_failed_object_writes_nothing() {
    let case = Case::new(FAILING_SPEC);
    let input = case.file("dict.yaml", "id: r1\na: x\n");
    case.fails_without_output(&input, &["-f", "yaml"]);
    case.fails_without_output(&input, &["-f", "yaml", "--continue-on-error"]);
    case.fails_without_output(&input, &["-f", "json", "--continue-on-error"]);
}

/// PARITY: `dump_output` raises a flattening `ValueError` for a scalar, and the
/// output file is not created.
#[test]
fn an_unflattenable_value_creates_no_file() {
    let case = Case::new(SPEC);
    let input = case.file("scalar.yaml", "42\n");
    assert_eq!(case.stdout(&input, &["-f", "yaml"]), "42\n...\n");
    case.fails_without_output(&input, &["-f", "tsv"]);
}

/// PARITY: `map_data` sends every input that is neither `.tsv`/`.csv` nor a
/// directory to `_map_data_single`, whatever its extension.
#[test]
fn any_other_extension_is_single_object_input() {
    let case = Case::new(SPEC);
    for name in ["dict.txt", "dict", "dict.YAML"] {
        let input = case.file(name, "id: r1\na: x\n");
        assert_eq!(
            case.stdout(&input, &["-f", "yaml"]),
            "ident: r1\nlabel: x!\n",
            "{name}"
        );
    }
    // `.tab` is not tabular upstream: tab-separated text is neither YAML nor JSON.
    let input = case.file("Rec.tab", "id\ta\nr1\tx\n");
    case.fails_without_output(&input, &["-f", "yaml"]);
}

/// PARITY: with no `-f`, the output format comes from upstream's
/// `EXTENSION_FORMAT_MAP`, YAML for any extension it does not list (`.tab`,
/// `.ndjson`, `.txt`).
#[test]
fn output_format_falls_back_to_yaml_for_unlisted_extensions() {
    let case = Case::new(SPEC);
    let input = case.file("dict.yaml", "id: r1\na: x\n");
    for ext in ["tab", "ndjson", "txt"] {
        let out = case.out(&format!("out.{ext}"));
        let output = case.run(&input, &["-o", out.to_str().unwrap()]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            std::fs::read_to_string(&out).unwrap(),
            "ident: r1\nlabel: x!\n",
            "{ext}"
        );
    }
}

/// PARITY: `_build_additional_outputs` knows only `EXTENSION_FORMAT_MAP`, so
/// `-O extra.tab` is "Cannot infer output format from extension: .tab".
#[test]
fn additional_output_with_an_unlisted_extension_is_an_error() {
    let case = Case::new(SPEC);
    let input = case.file("Rec.tsv", "id\ta\nr1\tx\n");
    for ext in ["tab", "ndjson"] {
        let out = case.out("out.yaml");
        let extra = case.out(&format!("extra.{ext}"));
        let output = case.run(
            &input,
            &["-o", out.to_str().unwrap(), "-O", extra.to_str().unwrap()],
        );
        assert!(!output.status.success(), "-O extra.{ext} succeeded");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(&format!(
                "Cannot infer output format from extension: .{ext}"
            )),
            "{stderr}"
        );
    }
}

/// PARITY: `induce_missing_values` runs when `derived_specification` is first
/// read, which `map_object` does only for a dict; for anything else upstream's
/// pre-flight check reports the bad slot and the value is written unchanged. A
/// dict still fails.
#[test]
fn a_bad_populated_from_fails_only_for_a_dict() {
    let case = Case::new(NO_SUCH_SLOT_SPEC);
    let list = case.file("list.yaml", "[]\n");
    assert_eq!(case.stdout(&list, &["-f", "yaml"]), "[]\n");
    let scalar = case.file("scalar.yaml", "42\n");
    assert_eq!(case.stdout(&scalar, &["-f", "json"]), "42\n");
    let dict = case.file("dict.yaml", "id: r1\n");
    let stderr = case.fails_without_output(&dict, &["-f", "yaml"]);
    assert!(stderr.contains("No such slot nosuch"), "{stderr}");
    // Tabular input still fails up front.
    let table = case.file("Rec.tsv", "id\nr1\n");
    let output = case.run(&table, &["-f", "yaml"]);
    assert!(!output.status.success());
}

/// PARITY: `map_object` returns a value of a source type that is a type (`source_type in
/// sv.all_types()`, object_transformer.py L400) as it is, a mapping too, and `tr.index`'s
/// `dynamic_object` returns it before reading its keys. `all_types()` covers the imports
/// closure, so a builtin type is one only when the schema imports `linkml:types` (or a builtin
/// schema that does); otherwise the name is looked up as a class: `No such class`.
#[test]
fn a_mapping_of_a_type_is_returned_unchanged() {
    let case = Case::new(SPEC);
    let dict = case.file("dict.yaml", "id: r1\nzzz: 1\n");
    for source_type in ["string", "integer", "uriorcurie"] {
        assert_eq!(
            case.stdout(&dict, &["--source-type", source_type, "-f", "json"]),
            "{\n  \"id\": \"r1\",\n  \"zzz\": 1\n}\n",
            "{source_type}"
        );
    }
    std::fs::write(
        case.dir.path().join("schema.yaml"),
        SCHEMA.replace("imports:\n  - linkml:types\n", ""),
    )
    .unwrap();
    let stderr = case.fails_without_output(&dict, &["--source-type", "string", "-f", "json"]);
    assert!(stderr.contains("\"string\""), "{stderr}");
}

/// PARITY: an unknown `--source-type` fails in `tr.index`'s `dynamic_object`, whose
/// `sv.induced_slot(k, target)` calls `get_class(target, strict=True)`: linkml_runtime
/// 1.12.1 `schemaview.py` L869-871 raises `ValueError: No such class: "Nope"`.
#[test]
fn an_unknown_source_type_is_no_such_class() {
    let case = Case::new(SPEC);
    let dict = case.file("dict.yaml", "id: r1\n");
    let stderr = case.fails_without_output(&dict, &["--source-type", "Nope", "-f", "json"]);
    assert_eq!(
        stderr.lines().last(),
        Some("Error: ValueError: No such class: \"Nope\""),
        "{stderr}"
    );
}

/// PARITY: cli.py::map_data L230-245 sends a `.jsonl` file to `_map_data_single` like any
/// other non-tabular file: one YAML-or-JSON document, written by `dump_output` (corpus
/// case `7173c31e9e99`), so a file of two or more lines fails, writing nothing (`json.loads`:
/// `Extra data`, corpus case `bcaaacc62057`).
#[test]
fn jsonl_input_is_single_object_input() {
    let case = Case::new(SPEC);
    let one = case.file("one_line.jsonl", "{\"id\": \"r1\", \"a\": \"x\"}\n");
    for (format, want) in [
        ("yaml", "ident: r1\nlabel: x!\n"),
        ("json", "{\n  \"ident\": \"r1\",\n  \"label\": \"x!\"\n}\n"),
        ("jsonl", "{\"ident\": \"r1\", \"label\": \"x!\"}\n"),
        ("tsv", "ident\tlabel\nr1\tx!\n"),
        ("csv", "ident,label\nr1,x!\n"),
    ] {
        assert_eq!(case.stdout(&one, &["-f", format]), want, "{format}");
    }
    let two = case.file(
        "two_lines.jsonl",
        "{\"id\": \"r1\", \"a\": \"x\"}\n{\"id\": \"r2\"}\n",
    );
    for format in ["yaml", "jsonl"] {
        let stderr = case.fails_without_output(&two, &["-f", format]);
        assert!(
            stderr.contains("Error: json.decoder.JSONDecodeError: Extra data: line 2 column 1 (char 23)"),
            "{stderr}"
        );
    }
}

/// Port extension (`--rust-extensions`, see README "Input"): a `.jsonl` file is
/// streamed one record per line through the stream writers.
#[test]
fn jsonl_input_streams_line_by_line_with_the_extensions() {
    let case = Case::new(SPEC);
    let input = case.file(
        "rows.jsonl",
        "{\"id\": \"r1\", \"a\": \"x\"}\n{\"id\": \"r2\"}\n",
    );
    assert_eq!(
        case.stdout(&input, &["--rust-extensions", "-f", "jsonl"]),
        "{\"ident\": \"r1\", \"label\": \"x!\"}\n{\"ident\": \"r2\"}\n"
    );
}
