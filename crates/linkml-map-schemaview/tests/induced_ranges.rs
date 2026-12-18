//! The range inference of upstream `inference.py::induce_missing_values` over a real
//! `SchemaViewProvider`: `induced_slot(populated_from, block source)` resolves a name that
//! is an attribute of the source class or one of its ancestors (`is_a` and mixins), or a
//! top-level slot definition, or (through `slot_name_mappings()`) the `underscore`d form of
//! any slot or attribute name; anything else raises `ValueError`. An attribute of another
//! class is not a slot definition: `get_slot(slot_name, attributes=False)`.
//!
//! The expected outcomes were produced by upstream `linkml-map` v0.6.0 (`map-data` over a
//! table directory with this schema and a `Person` block reading `out_a` from each name).

use linkml_map_core::{
    datamodel::{TransformationSpecification, normalise_spec_json},
    normalize::check_induced_ranges,
    schema::{RangeKind, SchemaProvider, check_induced_slot, resolve_induced_slot},
};
use linkml_map_schemaview::SchemaViewProvider;

const SCHEMA: &str = r"
id: https://example.org/src
name: src
prefixes:
  linkml: https://w3id.org/linkml/
  ex: https://example.org/
default_prefix: ex
imports: [linkml:types]
slots:
  top_slot: {range: string}
  lives at: {range: string}
classes:
  Base:
    attributes:
      base_attr: {range: string}
  M:
    mixin: true
    attributes:
      mix_attr: {range: string}
  Person:
    is_a: Base
    mixins: [M]
    attributes:
      id: {range: string, identifier: true}
      name: {range: string}
  Order:
    attributes:
      id: {range: string, identifier: true}
      name2: {range: string}
      order note: {range: string}
";

fn provider() -> SchemaViewProvider {
    SchemaViewProvider::from_yaml_str(SCHEMA).expect("schema loads")
}

fn spec(yaml: &str) -> TransformationSpecification {
    let mut v: serde_json::Value = serde_yaml::from_str(yaml).expect("spec yaml");
    normalise_spec_json(&mut v);
    serde_json::from_value(v).expect("spec parses")
}

/// `check_induced_ranges` over a `Person` block whose `out_a` is `slot_derivation`.
fn check(slot_derivation: &str) -> Result<(), String> {
    let spec = spec(&format!(
        "class_derivations:\n- name: Person\n  populated_from: Person\n  slot_derivations:\n    out_a: {slot_derivation}\n"
    ));
    check_induced_ranges(&spec, &provider()).map_err(|e| e.to_string())
}

fn no_such_slot(name: &str) -> String {
    format!(
        "ValueError: No such slot {name} as an attribute of Person ancestors or as a slot \
         definition in the schema"
    )
}

#[test]
fn a_top_level_slot_definition_is_one_and_an_attribute_is_not() {
    let sv = provider();
    assert!(sv.has_slot_definition("top_slot"));
    assert!(sv.has_slot_definition("lives at"));
    // `get_slot(name, attributes=False)`: attributes of any class are not definitions.
    assert!(!sv.has_slot_definition("name2"));
    assert!(!sv.has_slot_definition("name"));
    assert!(!sv.has_slot_definition("nosuch"));
}

#[test]
fn slot_name_mapping_resolves_underscored_names() {
    let sv = provider();
    // `slot_name_mappings()` keys `underscore(s.name)` over `all_slots()`, attributes
    // of every class included.
    assert_eq!(
        sv.slot_name_mapping("lives_at").as_deref(),
        Some("lives at")
    );
    assert_eq!(
        sv.slot_name_mapping("order_note").as_deref(),
        Some("order note")
    );
    assert_eq!(sv.slot_name_mapping("name2").as_deref(), Some("name2"));
    assert_eq!(sv.slot_name_mapping("nosuch"), None);
}

#[test]
fn check_induced_slot_mirrors_induced_slot() {
    let sv = provider();
    for ok in [
        "id",
        "name",
        "base_attr",
        "mix_attr",
        "top_slot",
        "lives at",
        "lives_at",
    ] {
        assert_eq!(check_induced_slot(&sv, ok, "Person"), Ok(()), "{ok}");
    }
    assert_eq!(
        check_induced_slot(&sv, "name2", "Person"),
        Err(no_such_slot("name2"))
    );
    // The recursion through `slot_name_mappings()` names the canonical slot.
    assert_eq!(
        check_induced_slot(&sv, "order_note", "Person"),
        Err(no_such_slot("order note"))
    );
    assert_eq!(check_induced_slot(&sv, "name2", "Order"), Ok(()));
    assert_eq!(check_induced_slot(&sv, "order_note", "Order"), Ok(()));
}

#[test]
fn an_attribute_of_another_class_is_no_such_slot() {
    // Fuzz case c6cd74111a2c: `name2` is an attribute of `Order` only.
    assert_eq!(check("{populated_from: name2}"), Err(no_such_slot("name2")));
    // With no `populated_from`, `expr` or `value`, the slot is copied from its own name.
    let spec = spec(
        "class_derivations:\n- name: Person\n  populated_from: Person\n  slot_derivations:\n    name2: {}\n",
    );
    assert_eq!(
        check_induced_ranges(&spec, &provider()).map_err(|e| e.to_string()),
        Err(no_such_slot("name2"))
    );
}

#[test]
fn neighbouring_names_resolve_as_upstream() {
    assert_eq!(check("{populated_from: top_slot}"), Ok(()));
    assert_eq!(check("{populated_from: base_attr}"), Ok(()));
    assert_eq!(check("{populated_from: mix_attr}"), Ok(()));
    assert_eq!(check("{populated_from: lives_at}"), Ok(()));
    assert_eq!(
        check("{populated_from: order_note}"),
        Err(no_such_slot("order note"))
    );
    assert_eq!(
        check("{populated_from: nosuch}"),
        Err(no_such_slot("nosuch"))
    );
    // A dotted path never raises, and an explicit `range` skips the lookup.
    assert_eq!(check("{populated_from: name2.x}"), Ok(()));
    assert_eq!(check("{populated_from: Order.nosuch}"), Ok(()));
    assert_eq!(check("{populated_from: name2, range: string}"), Ok(()));
    assert_eq!(check("{expr: name2}"), Ok(()));
}

#[test]
fn duplicate_named_blocks_are_each_checked() {
    // Fuzz case c6cd74111a2c: the second `Person` block has no `populated_from`, so
    // `induce_missing_values` sets it to `Person` and checks `name2` against it.
    let second_lacks = spec(
        "class_derivations:
- name: Person
  populated_from: Person
  slot_derivations:
    out_a: {populated_from: id}
- name: Person
  slot_derivations:
    out_a: {populated_from: name2}
",
    );
    assert_eq!(
        check_induced_ranges(&second_lacks, &provider()).map_err(|e| e.to_string()),
        Err(no_such_slot("name2"))
    );
    let first_lacks = spec(
        "class_derivations:
- name: Person
  slot_derivations:
    out_a: {populated_from: name2}
- name: Person
  populated_from: Person
  slot_derivations:
    out_a: {populated_from: id}
",
    );
    assert_eq!(
        check_induced_ranges(&first_lacks, &provider()).map_err(|e| e.to_string()),
        Err(no_such_slot("name2"))
    );
    // A block whose name is a source class reads it: `name2` is `Order`'s.
    let order = spec(
        "class_derivations:
- name: Order
  slot_derivations:
    out_a: {populated_from: name2}
",
    );
    assert_eq!(
        check_induced_ranges(&order, &provider()).map_err(|e| e.to_string()),
        Ok(())
    );
}

#[test]
fn a_top_level_slot_resolves_to_its_own_definition() {
    let sv = provider();
    // `induced_slot` of a top-level slot the class does not use is the slot itself.
    let top = sv.top_level_slot("top_slot").expect("top-level slot");
    assert_eq!(top.name, "top_slot");
    assert_eq!(top.range, RangeKind::Type("string".to_owned()));
    assert!(sv.top_level_slot("name2").is_none());
    let resolved = resolve_induced_slot(&sv, "lives_at", "Person")
        .expect("resolves")
        .expect("known shape");
    assert_eq!(resolved.name, "lives at");
    let own = resolve_induced_slot(&sv, "base_attr", "Person")
        .expect("resolves")
        .expect("known shape");
    assert_eq!(own.name, "base_attr");
}

/// A class whose `slots:` (or an ancestor's) name a slot the schema defines nowhere:
/// `class_induced_slots` raises `ValueError: No such slot ...` for the first such name in
/// `class_slots` order (schemaview.py L1871-1876), so the provider leaves it out of the
/// induced slots and reports it, rather than indexing the empty definition list.
#[test]
fn undefined_listed_slot_is_reported_not_induced() {
    let schema = r"
id: https://example.org/src
name: src
prefixes:
  linkml: https://w3id.org/linkml/
default_prefix: src
imports: [linkml:types]
slots:
  id: {identifier: true}
classes:
  Base:
    slots: [zz, aa]
  Person:
    is_a: Base
    slots: [id]
    attributes:
      name: {}
  Other:
    attributes:
      x: {}
";
    let sv = SchemaViewProvider::from_yaml_str(schema).expect("schema loads");
    let names: Vec<String> = sv
        .induced_slots("Person")
        .expect("induced slots")
        .into_iter()
        .map(|s| s.name)
        .collect();
    assert_eq!(names, ["id", "name"]);
    assert_eq!(sv.undefined_class_slot("Person").as_deref(), Some("zz"));
    assert_eq!(sv.undefined_class_slot("Base").as_deref(), Some("zz"));
    assert_eq!(sv.undefined_class_slot("Other"), None);
    assert_eq!(
        sv.identifier_slot("Person")
            .expect("identifier")
            .map(|s| s.name)
            .as_deref(),
        Some("id")
    );
}
