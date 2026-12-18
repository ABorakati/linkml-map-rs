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
            "TransformationError: No such slot foo as an attribute of Person ancestors or as a \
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
        "TransformationError: Multiple sources for x: {'name': 'Al', 'status': 'ALIVE'}; \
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
        "TransformationError: No such type: \"integer\"; class_derivation=Agent (from Person); \
         slot_derivation=years (from age)"
    );
}
