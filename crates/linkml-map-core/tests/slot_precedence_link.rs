//! Pins the engine's slot-derivation branch order to the verified
//! [`classify_slot_strategy`] kernel.
//!
//! `classify_slot_strategy` is proved in `linkml-map-verified`, but the engine
//! dispatches through its own `if`/`else if` chain in `engine/mod.rs`. This test
//! runs the real engine on every combination of `value`, `expr`,
//! `populated_from` and `sources`, and checks it selects the branch the verified
//! kernel names. If the proof's order and the engine's order ever drift apart,
//! this fails; the differential suite keeps the engine itself in line with
//! upstream `ObjectTransformer._derive_slot`.

use linkml_map_core::datamodel::{TransformationSpecification, normalise_spec_json};
use linkml_map_core::engine::ObjectTransformer;
use linkml_map_core::schema::{
    ClassDef, InMemorySchema, InMemorySchemaBuilder, RangeKind, SlotDef,
};
use linkml_map_core::value::Value;
use linkml_map_verified::slot_precedence::{SlotStrategy, classify_slot_strategy};
use serde_json::json;

fn slot(name: &str) -> SlotDef {
    SlotDef {
        name: name.into(),
        range: RangeKind::Type("string".into()),
        multivalued: false,
        inlined: false,
        inlined_as_list: false,
        required: false,
        identifier: false,
        key: false,
        unit: None,
        any_of_enums: vec![],
    }
}

/// Source class `Person{id, name, alias, label}`; `label` feeds the implicit
/// same-name copy.
fn person() -> InMemorySchema {
    InMemorySchemaBuilder::new()
        .add_type("string")
        .add_class(ClassDef {
            name: "Person".into(),
            tree_root: true,
            is_a: None,
            mixins: vec![],
        })
        .add_slot("Person", slot("id"))
        .add_slot("Person", slot("name"))
        .add_slot("Person", slot("alias"))
        .add_slot("Person", slot("label"))
        .build()
}

/// `label` is derived on `Base` and inherited by `Agent`, so it is a raw slot
/// derivation: `induce_missing_values` does not add a `populated_from` to it,
/// and every branch of `_derive_slot` is reachable.
fn spec(label: serde_json::Value) -> TransformationSpecification {
    let mut obj = json!({ "class_derivations": {
        "Base": {"slot_derivations": {"label": label}},
        "Agent": {"is_a": "Base", "populated_from": "Person",
                  "slot_derivations": {"id": {}}},
    }});
    normalise_spec_json(&mut obj);
    serde_json::from_value(obj).unwrap()
}

/// The `label` the engine produces, or `None` when it is absent or null.
fn derived_label(label: serde_json::Value) -> Option<String> {
    let schema = person();
    let row = json!({
        "id": "p1",
        "name": "from-populated_from",
        "alias": "from-sources",
        "label": "from-implicit-copy",
    });
    let out = ObjectTransformer::new(spec(label), Some(&schema), None)
        .map_object(&Value::from(&row), Some("Person"))
        .unwrap_or_else(|e| panic!("map_object failed: {e}"));
    let Value::Map(m) = out else {
        panic!("expected a mapping, got {out:?}")
    };
    match m.get("label") {
        None | Some(Value::Null) => None,
        Some(Value::Str(s)) => Some(s.clone()),
        Some(v) => panic!("non-string label {v:?}"),
    }
}

#[test]
fn engine_branch_order_matches_verified_kernel() {
    for bits in 0u8..16 {
        let (has_value, has_expr, has_populated_from, has_sources) =
            (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0, bits & 8 != 0);
        let mut label = serde_json::Map::new();
        if has_value {
            label.insert("value".into(), json!("from-value"));
        }
        if has_expr {
            label.insert("expr".into(), json!("'from-expr'"));
        }
        if has_populated_from {
            label.insert("populated_from".into(), json!("name"));
        }
        if has_sources {
            label.insert("sources".into(), json!(["alias"]));
        }

        let expected = match classify_slot_strategy(
            has_value,
            has_expr,
            has_populated_from,
            has_sources,
            true,
        ) {
            SlotStrategy::Value => Some("from-value"),
            SlotStrategy::Expr => Some("from-expr"),
            SlotStrategy::PopulatedFrom => Some("from-populated_from"),
            SlotStrategy::Sources => Some("from-sources"),
            SlotStrategy::ImplicitCopy => Some("from-implicit-copy"),
            SlotStrategy::Omit => None,
        };
        let label = serde_json::Value::Object(label);
        assert_eq!(
            derived_label(label.clone()).as_deref(),
            expected,
            "slot derivation {label}"
        );
    }
}
