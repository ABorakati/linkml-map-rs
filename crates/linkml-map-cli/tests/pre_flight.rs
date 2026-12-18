//! Upstream's `map-data` pre-flight (`cli.py::_pre_flight_validate`, L253-308) and the spec
//! loading around it.
//!
//! Before anything else (`--entity`, the identifier check, the input), `map-data` prints every
//! finding of the static spec checks to stderr as `path: [severity] message`: the deprecated-field
//! scan of the loaded spec, a failure of the derived specification (path `""`), then the
//! validator's findings over the derived specification. Findings never stop the run, and
//! `--strict` does not change them; what the validator raises does (`SchemaView`'s
//! `No such class` for a broken class hierarchy), and so does a `KeyError` of the derived
//! specification, which the pre-flight does not catch.
//!
//! Every expectation was produced by upstream `linkml-map` v0.6.0 (the frozen lock: pydantic
//! 2.14.1) on the same files.

use std::path::Path;
use std::process::{Command, Output};

use tempfile::tempdir;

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
      age:
        range: integer
      status: {}
  Org:
    attributes:
      id:
        identifier: true
      label: {}
";

const TARGET: &str = "\
id: https://example.org/t
name: t
prefixes:
  linkml: https://w3id.org/linkml/
imports:
  - linkml:types
default_range: string
classes:
  Agent:
    attributes:
      id:
        identifier: true
      label:
        required: true
      years:
        range: integer
";

/// Run `map-data` over `Person.tsv` in `dir` with `spec` and the schemas above (the target
/// schema only with `target`).
fn map_data(dir: &Path, schema: &str, spec: &str, target: bool, extra: &[&str]) -> Output {
    std::fs::write(dir.join("schema.yaml"), schema).unwrap();
    std::fs::write(dir.join("target.yaml"), TARGET).unwrap();
    std::fs::write(dir.join("spec.yaml"), spec).unwrap();
    std::fs::write(
        dir.join("Person.tsv"),
        "id\tname\tage\tstatus\n1\tAl\t3\tALIVE\n",
    )
    .unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"));
    cmd.arg("map-data")
        .args(["-T", "spec.yaml", "-s", "schema.yaml"]);
    if target {
        cmd.args(["--target-schema", "target.yaml"]);
    }
    cmd.args(extra)
        .arg("Person.tsv")
        .current_dir(dir)
        .output()
        .unwrap()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// The pre-flight findings the run printed, in order.
fn findings(out: &Output) -> Vec<String> {
    stderr(out)
        .lines()
        .filter(|l| {
            [": [error] ", ": [warning] ", ": [info] "]
                .iter()
                .any(|s| l.contains(s))
        })
        .map(str::to_owned)
        .collect()
}

/// The text after `Error: `: the last line of upstream's traceback, and the lines after it.
fn error(out: &Output) -> String {
    let err = stderr(out);
    err.split_once("Error: ")
        .map(|(_, e)| e.trim_end().to_owned())
        .unwrap_or_default()
}

#[test]
fn findings_are_printed_in_upstream_order_and_strict_leaves_them() {
    // `foo` has a range, so the derived spec induces `populated_from: foo` without failing,
    // and the validator then checks the induced name.
    let spec = "\
class_derivations:
  Agent:
    populated_from: Person
    slot_derivations:
      id: {}
      label:
        populated_from: name
      foo:
        range: string
      bar:
        expr: \"{nm} + 1\"
";
    let tmp = tempdir().unwrap();
    for extra in [&[][..], &["--strict"][..]] {
        let out = map_data(tmp.path(), SCHEMA, spec, true, extra);
        assert_eq!(
            findings(&out),
            [
                "class_derivations[Agent].slot_derivations[foo]: [error] Slot 'foo' not found on \
                 target class 'Agent'",
                "class_derivations[Agent].slot_derivations[foo]: [error] Source slot 'foo' \
                 (populated_from) not found on source class",
                "class_derivations[Agent].slot_derivations[bar]: [error] Slot 'bar' not found on \
                 target class 'Agent'",
                "class_derivations[Agent].slot_derivations[bar]: [warning] Expression references \
                 'nm' which is not a slot on the source class",
            ],
            "{}",
            stderr(&out)
        );
        // The run goes on, and fails where the runtime does.
        assert_eq!(
            error(&out),
            "linkml_map.transformer.errors.TransformationError: No such slot foo as an attribute of Person ancestors or as a \
             slot definition in the schema; class_derivation=Agent (from Person); \
             slot_derivation=foo (from foo)"
        );
    }
}

#[test]
fn a_failed_derived_spec_is_a_finding_then_the_spec_as_loaded_is_checked() {
    let spec = "\
class_derivations:
  Agent:
    populated_from: Person
    slot_derivations:
      id: {}
      label:
        populated_from: nme
";
    let tmp = tempdir().unwrap();
    let out = map_data(tmp.path(), SCHEMA, spec, true, &[]);
    assert_eq!(
        findings(&out),
        [
            ": [error] No such slot nme as an attribute of Person ancestors or as a slot \
             definition in the schema",
            "class_derivations[Agent].slot_derivations[label]: [error] Source slot 'nme' \
             (populated_from) not found on source class",
        ]
    );
}

#[test]
fn the_pre_flight_sees_the_spec_before_entity_filtering() {
    let spec = "\
class_derivations:
  Agent:
    populated_from: Person
    slot_derivations:
      id: {}
      label:
        populated_from: name
  Bogus:
    populated_from: Nope
    slot_derivations:
      x: {}
";
    let tmp = tempdir().unwrap();
    let out = map_data(
        tmp.path(),
        SCHEMA,
        spec,
        true,
        &["--entity", "Agent", "-f", "json"],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        findings(&out),
        [
            "class_derivations[Bogus]: [error] Target class 'Bogus' not found in target schema",
            "class_derivations[Bogus]: [error] Source class 'Nope' (populated_from) not found in \
             source schema",
        ]
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "[\n{\n  \"id\": \"1\",\n  \"label\": \"Al\"\n}\n]\n"
    );
}

#[test]
fn an_is_a_naming_a_missing_class_fails_the_pre_flight() {
    let schema = SCHEMA.replace(
        "  Person:\n",
        "  Person:\n    mixins: [Phantom]\n    is_a: Ghost\n",
    );
    let spec = "\
class_derivations:
  Agent:
    populated_from: Person
    slot_derivations:
      id: {}
";
    let tmp = tempdir().unwrap();
    // `class_ancestors` visits the last parent pushed first: `is_a` before the mixins.
    for target in [false, true] {
        let out = map_data(tmp.path(), &schema, spec, target, &["-f", "json"]);
        assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
        assert_eq!(error(&out), "ValueError: No such class: \"Ghost\"");
        assert!(out.stdout.is_empty());
    }

    // `validate-spec` shares the validator, and fails the same way.
    let out = Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
        .args([
            "validate-spec",
            "spec.yaml",
            "--source-schema",
            "schema.yaml",
        ])
        .current_dir(tmp.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(error(&out), "ValueError: No such class: \"Ghost\"");
}

#[test]
fn a_key_error_of_the_derived_spec_is_not_caught() {
    // Synthesising the `Org` join looks the `is_a` parent up: `KeyError`.
    let spec = "\
class_derivations:
  Agent:
    populated_from: Person
    is_a: Missing
    slot_derivations:
      id: {}
      label:
        expr: \"{Org.label}\"
";
    let tmp = tempdir().unwrap();
    let out = map_data(tmp.path(), SCHEMA, spec, false, &[]);
    assert_eq!(
        error(&out),
        "KeyError: \"No class derivation named 'Missing'\""
    );
    assert!(findings(&out).is_empty(), "{}", stderr(&out));

    // Without a cross-table reference the pre-flight passes, and the runtime's ancestor lookup
    // raises the same `KeyError` (transformer.py `_find_class_derivation_by_name`).
    let spec = spec.replace(
        "        expr: \"{Org.label}\"\n",
        "        populated_from: name\n",
    );
    let out = map_data(tmp.path(), SCHEMA, &spec, false, &[]);
    assert_eq!(
        error(&out),
        "KeyError: \"No class derivation named 'Missing'\""
    );
}

#[test]
fn deprecated_fields_are_findings_and_conflicts_fail_the_load() {
    let spec = "\
source_schema: whatever
class_derivations:
  Person:
    slot_derivations:
      id: {}
      name:
        derived_from: [name]
";
    let tmp = tempdir().unwrap();
    let out = map_data(tmp.path(), SCHEMA, spec, false, &["-f", "json"]);
    assert_eq!(
        findings(&out),
        [
            "$.SlotDerivation: [warning] 1 SlotDerivation(s) use 'derived_from', which is \
             deprecated and ignored by the runtime: name. This field can be removed \u{2014} \
             source slot dependencies are derivable from 'expr'. 'derived_from' will be removed \
             in a future version.",
            "$.source_schema: [warning] 'source_schema' is set to a bare string, which is \
             deprecated. Use the SchemaReference object form 'source_schema: {name: ...}'. The \
             string form will be removed in a future version.",
        ]
    );

    let spec = "\
class_derivations:
  Person:
    slot_derivations:
      id: {}
enum_derivations:
  E:
    permissible_value_derivations:
      A:
        sources: [A]
        populated_from: A
";
    let out = map_data(tmp.path(), SCHEMA, spec, false, &[]);
    assert_eq!(
        error(&out),
        "linkml_map.transformer.errors.SpecificationError: PermissibleValueDerivation 'A' sets \
         both 'populated_from' and 'sources'. These are alternative spellings of the same field; \
         set only 'populated_from' (which now accepts a list)."
    );
}

#[test]
fn a_spec_the_model_rejects_fails_with_pydantics_text() {
    let spec = "\
class_derivations:
  Agent:
    populated_from: Person
    foo: 1
    slot_derivations:
      id:
        hide: maybe
        offset: {offset_value: x}
";
    let tmp = tempdir().unwrap();
    let out = map_data(tmp.path(), SCHEMA, spec, false, &[]);
    assert_eq!(
        error(&out),
        "pydantic_core._pydantic_core.ValidationError: 4 validation errors for \
         TransformationSpecification
class_derivations.0.slot_derivations.id.hide
  Input should be a valid boolean, unable to interpret input [type=bool_parsing, input_value='maybe', input_type=str]
    For further information visit https://errors.pydantic.dev/2.14/v/bool_parsing
class_derivations.0.slot_derivations.id.offset.offset_value
  Input should be a valid number, unable to parse string as a number [type=float_parsing, input_value='x', input_type=str]
    For further information visit https://errors.pydantic.dev/2.14/v/float_parsing
class_derivations.0.slot_derivations.id.offset.offset_field
  Field required [type=missing, input_value={'offset_value': 'x'}, input_type=dict]
    For further information visit https://errors.pydantic.dev/2.14/v/missing
class_derivations.0.foo
  Extra inputs are not permitted [type=extra_forbidden, input_value=1, input_type=int]
    For further information visit https://errors.pydantic.dev/2.14/v/extra_forbidden"
    );
}

/// An unquoted date or datetime in a `str` field (`description: 2020-01-02`) is pydantic's
/// `string_type` error, in every command that loads the spec, where it used to pass as a string.
/// `validate-spec` (which checks the spec as JSON Schema) still accepts it, as upstream does.
#[test]
fn a_date_in_a_str_field_fails_with_pydantics_text_in_every_command() {
    let spec = "\
class_derivations:
  Agent:
    populated_from: Person
    description: 2020-01-02
    slot_derivations:
      id:
        description: 2020-01-02 10:00:00
";
    let want = "\
pydantic_core._pydantic_core.ValidationError: 2 validation errors for TransformationSpecification
class_derivations.0.description
  Input should be a valid string [type=string_type, input_value=datetime.date(2020, 1, 2), input_type=date]
    For further information visit https://errors.pydantic.dev/2.14/v/string_type
class_derivations.0.slot_derivations.id.description
  Input should be a valid string [type=string_type, input_value=datetime.datetime(2020, 1, 2, 10, 0), input_type=datetime]
    For further information visit https://errors.pydantic.dev/2.14/v/string_type";
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    let out = map_data(dir, SCHEMA, spec, false, &[]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(error(&out), want);
    for args in [
        &["compile", "-T", "spec.yaml", "-s", "schema.yaml"][..],
        &["derive-schema", "-T", "spec.yaml", "schema.yaml"][..],
        &["invert", "-T", "spec.yaml", "schema.yaml"][..],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert_eq!(error(&out), want, "{args:?}");
    }
    let out = Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
        .args(["validate-spec", "spec.yaml"])
        .current_dir(dir)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "spec.yaml: ok\n");
}

#[test]
fn a_nested_derivation_inherits_populated_from_for_its_errors() {
    // `spec_normalizer._inherit_populated_from`: `Inner` reads `Person`, so its error says so.
    let spec = "\
class_derivations:
  Agent:
    populated_from: Person
    slot_derivations:
      id: {}
      label:
        populated_from: name
      state:
        class_derivations:
          Inner:
            slot_derivations:
              x:
                sources: [name, status]
";
    let tmp = tempdir().unwrap();
    let out = map_data(tmp.path(), SCHEMA, spec, false, &[]);
    assert_eq!(
        error(&out),
        "linkml_map.transformer.errors.TransformationError: Multiple sources for x: {'name': 'Al', 'status': 'ALIVE'}; \
         class_derivation=Inner (from Person); slot_derivation=x"
    );
}

/// A source schema without the `linkml:types` import whose `MyNum` is a `typeof: integer`.
const UNTYPED_SCHEMA: &str = "\
id: https://example.org/s
name: s
prefixes:
  linkml: https://w3id.org/linkml/
types:
  MyNum:
    typeof: integer
classes:
  Person:
    attributes:
      id:
        identifier: true
      name: {}
      age:
        range: MyNum
      status: {}
";

const AGE_SPEC: &str = "\
class_derivations:
  Agent:
    populated_from: Person
    slot_derivations:
      id: {}
      label:
        populated_from: name
      years:
        populated_from: age
";

/// linkml-runtime's `SchemaView.type_ancestors` looks every type on a `typeof` chain up with
/// `get_type(name, strict=True)`, so a chain naming a type the schema lacks raises
/// `ValueError: No such type: ...` wherever upstream reads it: the pre-flight's string-typed
/// slot check (single-valued source slots), the tabular loader's numeric-column detection
/// (every source slot), and the datatype coercion of a target slot (per row, inside the
/// `TransformationError` context).
#[test]
fn a_typeof_naming_a_missing_type_raises_where_upstream_reads_it() {
    let tmp = tempdir().unwrap();
    let out = map_data(tmp.path(), UNTYPED_SCHEMA, AGE_SPEC, true, &["-f", "json"]);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert_eq!(error(&out), "ValueError: No such type: \"integer\"");
    assert!(findings(&out).is_empty(), "{}", stderr(&out));
    assert!(out.stdout.is_empty());

    // A multivalued slot is not read by the pre-flight, but the loader reads it.
    let schema = UNTYPED_SCHEMA.replace(
        "range: MyNum\n",
        "range: MyNum\n        multivalued: true\n",
    );
    let out = map_data(tmp.path(), &schema, AGE_SPEC, true, &["-f", "json"]);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert_eq!(error(&out), "ValueError: No such type: \"integer\"");
    assert!(out.stdout.is_empty());

    // The target schema's chain is read when the row's value is coerced.
    let target = TARGET
        .replace(
            "imports:\n  - linkml:types\ndefault_range: string\n",
            "types:\n  T:\n    typeof: integer\n",
        )
        .replace("range: integer", "range: T");
    std::fs::write(tmp.path().join("target_t.yaml"), target).unwrap();
    let out = map_data(
        tmp.path(),
        SCHEMA,
        AGE_SPEC,
        false,
        &["--target-schema", "target_t.yaml", "-f", "json"],
    );
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert_eq!(
        error(&out),
        "linkml_map.transformer.errors.TransformationError: No such type: \"integer\"; class_derivation=Agent (from Person); \
         slot_derivation=years (from age)"
    );
}

/// `compile`, `derive-schema` and `invert` run the same pre-flight (cli.py L587, L620, L648):
/// the loader's findings, then the validator's over the spec (derived for `compile`, whose
/// transformer has the source schema; as loaded for the other two) against `SCHEMA` and,
/// with no target schema given, the spec's own `target_schema` when that file exists. `slot`
/// is not one of upstream's `FUNCTIONS`, so calling it is a reference to an unknown slot.
#[test]
fn every_command_runs_the_pre_flight() {
    let spec = "\
target_schema: target.yaml
class_derivations:
  Agent:
    populated_from: Person
    sources: [Person]
    slot_derivations:
      id: {}
      label:
        populated_from: name
      years:
        expr: \"{nm} + 1\"
      extra:
        expr: \"slot('id')\"
";
    let expected = [
        "$.ClassDerivation: [warning] 1 ClassDerivation(s) use 'sources', which is deprecated: \
         Agent. Use 'populated_from' instead. 'sources' will be removed in a future version.",
        "$.target_schema: [warning] 'target_schema' is set to a bare string, which is \
         deprecated. Use the SchemaReference object form 'target_schema: {name: ...}'. The \
         string form will be removed in a future version.",
        "class_derivations[Agent].slot_derivations[years]: [warning] Expression references 'nm' \
         which is not a slot on the source class",
        "class_derivations[Agent].slot_derivations[extra]: [error] Slot 'extra' not found on \
         target class 'Agent'",
        "class_derivations[Agent].slot_derivations[extra]: [warning] Expression references \
         'slot' which is not a slot on the source class",
    ];
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    // Writes the files `map-data` reads; its own findings are the same.
    let out = map_data(dir, SCHEMA, spec, false, &[]);
    assert_eq!(findings(&out), expected, "{}", stderr(&out));
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap()
    };
    for args in [
        &["compile", "-T", "spec.yaml", "-s", "schema.yaml"][..],
        &["derive-schema", "-T", "spec.yaml", "schema.yaml"][..],
        &["invert", "-T", "spec.yaml", "schema.yaml"][..],
    ] {
        let out = run(args);
        assert_eq!(findings(&out), expected, "{args:?}: {}", stderr(&out));
    }
    // `derive-schema` and `invert` load the schema in the validator: one that cannot be read
    // is a finding, then the command's own `SchemaView(schema)` fails.
    let missing = dir.canonicalize().unwrap().join("nope.yaml");
    let missing = missing.to_str().unwrap();
    for command in ["derive-schema", "invert"] {
        let out = run(&[command, "-T", "spec.yaml", "nope.yaml"]);
        assert_eq!(out.status.code(), Some(1));
        assert_eq!(
            findings(&out)[2],
            format!(
                "source_schema: [error] Could not load source schema 'nope.yaml': [Errno 2] No \
                 such file or directory: '{missing}'"
            )
        );
        let last = stderr(&out).lines().last().unwrap_or("").to_owned();
        assert!(
            last.ends_with(&format!(
                "FileNotFoundError: [Errno 2] No such file or directory: '{missing}'"
            )),
            "{command}: {last}"
        );
    }
}

/// A source class listing a slot the schema does not define: the validator's
/// `class_induced_slots` raises upstream's `ValueError` in every command's pre-flight, before
/// any finding is printed.
#[test]
fn a_class_with_an_undefined_slot_fails_every_pre_flight() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/invert/inputs");
    let spec = root.join("bad__dotted_pf.spec.yaml");
    let spec = spec.to_str().unwrap();
    let schema = root.join("bad.yaml");
    let schema = schema.to_str().unwrap();
    let data = root.to_str().unwrap();
    for args in [
        &["map-data", "-T", spec, "-s", schema, data][..],
        &["validate-spec", "--source-schema", schema, spec][..],
        &["derive-schema", "-T", spec, schema][..],
        &["compile", "-T", spec, "-s", schema][..],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?}: {}", stderr(&out));
        assert!(findings(&out).is_empty(), "{args:?}: {}", stderr(&out));
        assert_eq!(
            error(&out),
            "ValueError: No such slot undefined_slot as an attribute of UsesUndefined ancestors \
             or as a slot definition in the schema",
            "{args:?}"
        );
    }
}

/// A list of lists in a slot derivation's `sources`: the model's own validator raises
/// `NotImplementedError` while the spec is loaded, in every command, rather than pydantic's
/// `ValidationError`.
#[test]
fn a_list_of_lists_is_not_implemented_in_every_command() {
    let spec = "\
class_derivations:
  Agent:
    populated_from: Person
    slot_derivations:
      id: {}
      label:
        sources: [[name]]
";
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    let out = map_data(dir, SCHEMA, spec, false, &[]);
    let last = |out: &Output| stderr(out).lines().last().unwrap_or("").to_owned();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        last(&out),
        "Error: NotImplementedError: List of Lists: [['name']]"
    );
    for args in [
        &["compile", "-T", "spec.yaml", "-s", "schema.yaml"][..],
        &["derive-schema", "-T", "spec.yaml", "schema.yaml"][..],
        &["invert", "-T", "spec.yaml", "schema.yaml"][..],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert!(
            last(&out).ends_with("NotImplementedError: List of Lists: [['name']]")
                && !last(&out).contains("ValidationError"),
            "{args:?}: {}",
            last(&out)
        );
    }
}

/// The short `value_mappings` form with a falsy value (`a: ''`): upstream's normaliser reads
/// the mapping as already expanded and `_add_pk` raises `TypeError`, in every command.
#[test]
fn a_falsy_short_form_mapping_fails_every_command() {
    let spec = "\
class_derivations:
  Agent:
    populated_from: Person
    slot_derivations:
      id: {}
      label:
        populated_from: name
        value_mappings:
          a: ''
";
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    let out = map_data(dir, SCHEMA, spec, false, &[]);
    let last = |out: &Output| stderr(out).lines().last().unwrap_or("").to_owned();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        last(&out),
        "Error: TypeError: 'str' object does not support item assignment"
    );
    for args in [
        &["compile", "-T", "spec.yaml", "-s", "schema.yaml"][..],
        &["derive-schema", "-T", "spec.yaml", "schema.yaml"][..],
        &["invert", "-T", "spec.yaml", "schema.yaml"][..],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert!(
            last(&out).ends_with("TypeError: 'str' object does not support item assignment"),
            "{args:?}: {}",
            last(&out)
        );
    }
}

/// `SchemaView(schema)` hands a string that is not a file to hbreader, which reads it as
/// YAML text (`default_str_tester`), and linkml-runtime's `SchemaDefinition.__post_init__`
/// checks what it builds: `map-data -s` and `compile -s` raise its `ValueError`. A schema
/// file without an `id` fails the same way (`map-data` loads it before the pre-flight
/// imports `linkml.utils.rawloader`, so the message is linkml-runtime's own).
#[test]
fn a_schema_given_as_text_is_loaded_as_yaml() {
    let spec = "class_derivations:\n  Agent:\n    populated_from: Person\n";
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    std::fs::write(dir.join("noid.yaml"), "name: noid\n").unwrap();
    let last = |out: &Output| stderr(out).lines().last().unwrap_or("").to_owned();
    let ncname =
        "Error: ValueError: File \"<file>\", line 1, col 10: https://x: Not a valid NCName";
    let out = map_data(dir, SCHEMA, spec, false, &[]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    for (args, expected) in [
        (
            &[
                "map-data",
                "-T",
                "spec.yaml",
                "-s",
                "{'name': 'https://x'}",
                "Person.tsv",
            ][..],
            ncname,
        ),
        (
            &[
                "map-data",
                "-T",
                "spec.yaml",
                "-s",
                "noid.yaml",
                "Person.tsv",
            ][..],
            "Error: ValueError: id must be supplied",
        ),
        (
            &["compile", "-T", "spec.yaml", "-s", "{'name': 'https://x'}"][..],
            ncname,
        ),
        // `derive-schema` and `invert` load the schema after the pre-flight, which has
        // imported `linkml.utils.rawloader`.
        (
            &["derive-schema", "-T", "spec.yaml", "{'name': 'https://x'}"][..],
            ncname,
        ),
        (
            &["invert", "-T", "spec.yaml", "{'name': 'https://x'}"][..],
            ncname,
        ),
        (
            &["derive-schema", "-T", "spec.yaml", "noid.yaml"][..],
            "Error: ValueError: SchemaDefinition.id must be supplied",
        ),
        (
            &["invert", "-T", "spec.yaml", "noid.yaml"][..],
            "Error: ValueError: SchemaDefinition.id must be supplied",
        ),
        (
            &["derive-schema", "-T", "spec.yaml", "{}\n"][..],
            "Error: ValueError: Result is not an instance of BaseModel or YAMLRoot: <class \
             'NoneType'>",
        ),
        (
            &["invert", "-T", "spec.yaml", "a: 1\nname: x"][..],
            "Error: TypeError: SchemaDefinition.__init__() got an unexpected keyword argument 'a'",
        ),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert_eq!(last(&out), expected, "{args:?}");
    }
}

/// linkml-runtime's `__post_init__` coerces a field's value to the field's type (a
/// `description: 5` is the string `'5'`, a `required: 'true'` the boolean), so a schema with
/// such values loads for every command.
// PARITY: the schema backends read the `SchemaDefinition` as linkml-runtime builds it.
#[test]
fn schema_values_linkml_runtime_coerces_load() {
    let schema = SCHEMA
        .replace("name: s\n", "name: s\ndescription: 5\n")
        .replace(
            "      name: {}\n",
            "      name:\n        range: 5\n        description: 6\n        required: 'true'\n",
        );
    let spec = "\
class_derivations:
  Person:
    populated_from: Person
    slot_derivations:
      name: {}
      age: {}
";
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    let out = map_data(dir, &schema, spec, false, &["--source-type", "Person"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "age: 3\nname: Al\n");
    let out = Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
        .args(["derive-schema", "-T", "spec.yaml", "schema.yaml"])
        .current_dir(dir)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("description: '6'"),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

/// `derive-schema` and `invert` read a `URI_TO_LOCAL` metamodel URL from linkml_runtime's own
/// copy (`Loader._read_source`), without a request.
#[test]
fn derive_schema_reads_a_metamodel_url_from_the_vendored_copy() {
    let spec = "class_derivations:\n  Person:\n    populated_from: Person\n";
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    std::fs::write(dir.join("spec.yaml"), spec).unwrap();
    for command in ["derive-schema", "invert"] {
        let out = Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
            .args([
                command,
                "-T",
                "spec.yaml",
                "https://w3id.org/linkml/types.yaml",
            ])
            .current_dir(dir)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0), "{command}: {}", stderr(&out));
    }
    let out = Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
        .args([
            "derive-schema",
            "-T",
            "spec.yaml",
            "https://w3id.org/linkml/types.yaml",
        ])
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&out.stdout)
            .starts_with("name: types-derived\nid: https://w3id.org/linkml/types-derived\n"),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}
