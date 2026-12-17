//! The target slot whose cardinality shapes a nested `class_derivations` result.
//!
//! `_derive_nested_objects` (object_transformer.py L1164) asks
//! `target_schemaview.induced_slot(slot_derivation.name, target_type)`. A top-level block's
//! `map_object` has no `target_type`, so its lookup is class-less (`induced_slot(name, None)`):
//! the top-level slot of that name, else the attribute if one class declares it, else a stub
//! that is not multivalued; inheritable metaslots then come from the slot's `is_a` ancestors.
//! A nested block's `target_type` is its own name, so its lookup is by class.
//!
//! Every expectation was produced by upstream `linkml-map` v0.6.0 (`linkml-map map-data`) on the
//! same files (differential case fe4e392f9c57 and neighbours).

use std::path::Path;
use std::process::{Command, Output};

use tempfile::tempdir;

const SCHEMA: &str = "\
id: https://example.org/src
name: src
prefixes:
  linkml: https://w3id.org/linkml/
default_prefix: src
imports: [linkml:types]
default_range: string
classes:
  Item:
    attributes:
      id: {identifier: true}
      name: {}
";

/// `Row` nests `InnerRow0` under `inner`, itself nesting `Deep` under `deep`.
const SPEC: &str = "\
class_derivations:
  Row:
    populated_from: Item
    slot_derivations:
      id: null
      inner:
        class_derivations:
        - name: InnerRow0
          populated_from: Item
          slot_derivations:
            out_a: {populated_from: id}
            deep:
              class_derivations:
              - name: Deep
                populated_from: Item
                slot_derivations:
                  d: {populated_from: name}
";

/// `Row.inner` is multivalued; `InnerRow0.deep` is multivalued. `extra` adds to the schema.
fn target(classes: &str, slots: &str) -> String {
    format!(
        "id: https://example.org/tgt\nname: tgt\nprefixes:\n  linkml: https://w3id.org/linkml/\n\
         default_prefix: tgt\nimports: [linkml:types]\ndefault_range: string\n{slots}classes:\n  \
         Row:\n    attributes:\n      id: {{identifier: true}}\n{classes}  InnerRow0:\n    \
         attributes:\n      out_a: {{}}\n      deep: {{range: Deep, multivalued: true}}\n  \
         Deep:\n    attributes:\n      d: {{}}\n"
    )
}

const ROW_INNER: &str =
    "      inner: {range: InnerRow0, multivalued: true, inlined_as_list: true}\n";
/// `Agent` declares a single-valued `inner` too, which makes the class-less lookup ambiguous.
const AGENT_INNER: &str = "  Agent:\n    attributes:\n      inner: {range: InnerRow0}\n";

fn map_data(dir: &Path, spec: &str, target: &str) -> Output {
    std::fs::write(dir.join("schema.yaml"), SCHEMA).unwrap();
    std::fs::write(dir.join("spec.yaml"), spec).unwrap();
    std::fs::write(dir.join("target.yaml"), target).unwrap();
    std::fs::create_dir_all(dir.join("data")).unwrap();
    std::fs::write(dir.join("data/Item.tsv"), "id\tname\ni1\ta\n").unwrap();
    Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
        .arg("map-data")
        .args([
            "-T",
            "spec.yaml",
            "-s",
            "schema.yaml",
            "--target-schema",
            "target.yaml",
        ])
        .args(["-f", "jsonl", "data"])
        .current_dir(dir)
        .output()
        .unwrap()
}

#[track_caller]
fn assert_output(out: &Output, want: &str) {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), want);
}

const SINGLE: &str =
    "{\"id\": \"i1\", \"inner\": {\"out_a\": \"i1\", \"deep\": [{\"d\": \"a\"}]}}\n";
const LIST: &str =
    "{\"id\": \"i1\", \"inner\": [{\"out_a\": \"i1\", \"deep\": [{\"d\": \"a\"}]}]}\n";

#[test]
fn an_attribute_of_one_class_is_found_without_a_class() {
    let tmp = tempdir().unwrap();
    assert_output(&map_data(tmp.path(), SPEC, &target(ROW_INNER, "")), LIST);
}

#[test]
fn an_attribute_of_several_classes_is_a_single_valued_stub() {
    let tmp = tempdir().unwrap();
    let classes = format!("{ROW_INNER}{AGENT_INNER}");
    assert_output(&map_data(tmp.path(), SPEC, &target(&classes, "")), SINGLE);
}

#[test]
fn a_top_level_slot_wins_over_attributes() {
    let tmp = tempdir().unwrap();
    let classes = format!("{ROW_INNER}{AGENT_INNER}");
    let single = "slots:\n  inner: {range: InnerRow0}\n";
    assert_output(
        &map_data(tmp.path(), SPEC, &target(&classes, single)),
        SINGLE,
    );
    let multi = "slots:\n  inner: {range: InnerRow0, multivalued: true}\n";
    assert_output(&map_data(tmp.path(), SPEC, &target(&classes, multi)), LIST);
}

#[test]
fn an_attribute_inherits_multivalued_from_its_is_a_slot_without_a_class() {
    let tmp = tempdir().unwrap();
    let classes = "      inner: {range: InnerRow0, is_a: base_inner}\n";
    let slots = "slots:\n  base_inner: {multivalued: true}\n";
    assert_output(&map_data(tmp.path(), SPEC, &target(classes, slots)), LIST);
}

#[test]
fn a_name_slot_name_mappings_leads_to_an_attribute() {
    let tmp = tempdir().unwrap();
    let spec = SPEC.replace("      inner:\n", "      inner_x:\n");
    let classes = "      inner x: {range: InnerRow0, multivalued: true}\n";
    let want = LIST.replace("\"inner\"", "\"inner_x\"");
    assert_output(&map_data(tmp.path(), &spec, &target(classes, "")), &want);
}

#[test]
fn a_slot_no_class_declares_fails_without_a_class() {
    let tmp = tempdir().unwrap();
    let out = map_data(tmp.path(), SPEC, &target("", ""));
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains(
            "No such slot inner as an attribute of None ancestors or as a slot definition in the \
             schema"
        ),
        "{err}"
    );
}

#[test]
fn a_nested_block_looks_its_slot_up_by_class() {
    // `deep` is multivalued on `InnerRow0` and single-valued on `Agent`: the nested block's
    // lookup is by its own class, `InnerRow0`, so the stub of the class-less lookup is not used.
    let tmp = tempdir().unwrap();
    let classes = format!("{ROW_INNER}{AGENT_INNER}      deep: {{range: Deep}}\n");
    assert_output(&map_data(tmp.path(), SPEC, &target(&classes, "")), SINGLE);
}

/// PARITY: `slot_name_mappings()` is `{underscore(s.name): s for s in all_slots().values()}`, so
/// of two names that underscore alike, the later in `all_slots()` order wins: the top-level slots
/// in declaration order, then each class's attributes, classes in declaration order.
#[test]
fn a_slot_name_mappings_clash_goes_to_the_later_declaration() {
    let spec = SPEC.replace("      inner:\n", "      inner_x:\n");
    let multi = "inner x: {range: InnerRow0, multivalued: true}\n";
    let single = "inner-x: {range: InnerRow0}\n";
    let agent = format!("  Agent:\n    attributes:\n      {single}");
    let row_first = target(&format!("      {multi}{agent}"), "");
    let agent_first = target(&format!("      {multi}"), "")
        .replace("classes:\n  Row:", &format!("classes:\n{agent}  Row:"));
    let slots = |names: &[&str]| format!("slots:\n  {}", names.join("  "));
    let list = LIST.replace("\"inner\"", "\"inner_x\"");
    let one = SINGLE.replace("\"inner\"", "\"inner_x\"");
    for (target, want) in [
        (row_first, &one),
        (agent_first, &list),
        (target("", &slots(&[multi, single])), &one),
        (target("", &slots(&[single, multi])), &list),
        (target(&format!("      {multi}"), &slots(&[single])), &list),
    ] {
        // Hash-map order would vary from run to run.
        for _ in 0..4 {
            let tmp = tempdir().unwrap();
            assert_output(&map_data(tmp.path(), &spec, &target), want);
        }
    }
}
