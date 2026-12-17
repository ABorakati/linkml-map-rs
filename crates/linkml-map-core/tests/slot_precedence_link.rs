//! Ties the engine's slot derivation to the shared LinkML-Map model in
//! `linkml-map-verified` (`model.rs`).
//!
//! The model states upstream `ObjectTransformer._derive_slot` declaratively and is
//! what the verified kernels' specs refer to, but the engine dispatches through its
//! own `if`/`else if` chain in `engine/mod.rs`. These tests run the real engine and
//! check it against the model's executable twin [`select_branch`] (proved equal to
//! the model's `spec_select_branch`), against the verified [`classify_slot_strategy`]
//! kernel, and against the concrete example lemmas of the model. The differential
//! suite keeps the engine itself in line with upstream, so a model that drifted from
//! upstream would fail here.

use linkml_map_core::datamodel::{TransformationSpecification, normalise_spec_json};
use linkml_map_core::engine::ObjectTransformer;
use linkml_map_core::schema::{
    ClassDef, InMemorySchema, InMemorySchemaBuilder, RangeKind, SlotDef,
};
use linkml_map_core::value::Value;
use linkml_map_verified::model::{Branch, BranchFlags, select_branch};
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

/// The engine's `label` for a row, or the error text.
fn derive_label(label: &serde_json::Value, row: &serde_json::Value) -> Result<Value, String> {
    derive_label_with(label, row, false)
}

/// [`derive_label`], with or without the port's own extensions (`--rust-extensions`).
fn derive_label_with(
    label: &serde_json::Value,
    row: &serde_json::Value,
    rust_extensions: bool,
) -> Result<Value, String> {
    let schema = person();
    let out = ObjectTransformer::new(spec(label.clone()), Some(&schema), None)
        .with_rust_extensions(rust_extensions)
        .map_object(&Value::from(row), Some("Person"))
        .map_err(|e| e.to_string())?;
    let Value::Map(m) = out else {
        panic!("expected a mapping, got {out:?}")
    };
    Ok(m.get("label").cloned().unwrap_or(Value::Null))
}

fn row(with_label: bool) -> serde_json::Value {
    let mut row = json!({"id": "p1", "name": "2", "alias": "from-sources"});
    if with_label {
        row["label"] = json!("from-implicit-copy");
    }
    row
}

/// A `label` slot derivation setting exactly the fields `flags` marks, each to a
/// value whose result tells the branches apart.
fn label_derivation(flags: BranchFlags) -> serde_json::Value {
    let mut label = serde_json::Map::new();
    if flags.value {
        label.insert("value".into(), json!("from-value"));
    }
    if flags.unit_conversion {
        label.insert(
            "unit_conversion".into(),
            json!({"source_unit": "m", "target_unit": "cm"}),
        );
    }
    if flags.pivot_operation {
        label.insert("pivot_operation".into(), json!({"direction": "MELT"}));
    }
    if flags.expr {
        label.insert("expr".into(), json!("'from-expr'"));
    }
    if flags.populated_from {
        label.insert("populated_from".into(), json!("name"));
    }
    if flags.sources {
        label.insert("sources".into(), json!(["alias"]));
    }
    if flags.class_derivations {
        label.insert(
            "class_derivations".into(),
            json!({"Thing": {"slot_derivations": {}}}),
        );
    }
    serde_json::Value::Object(label)
}

/// What the engine's result looks like when it took `branch`.
fn branch_result_matches(
    branch: Branch,
    flags: BranchFlags,
    with_label: bool,
    got: &Result<Value, String>,
) -> bool {
    let is_str = |s: &str| matches!(got, Ok(Value::Str(v)) if v == s);
    let is_null = matches!(got, Ok(Value::Null));
    match branch {
        Branch::Value => is_str("from-value"),
        // `perform_unit_conversion` reads `populated_from` (2 m is 200 cm) and
        // gives null without it; it never reads the slot's own name.
        Branch::UnitConversion if flags.populated_from => {
            matches!(got, Ok(Value::Float(f)) if *f == 200.0)
        }
        Branch::UnitConversion => is_null,
        // A melt turns the row into a list of variable / value records.
        Branch::PivotMelt => matches!(got, Ok(Value::List(_))),
        Branch::Expr => is_str("from-expr"),
        Branch::PopulatedFrom => is_str("2"),
        Branch::Sources => is_str("from-sources"),
        // Without a target schema the nested derivation cannot look up the
        // target slot, which is how upstream fails too.
        Branch::NestedClassDerivations => {
            matches!(got, Err(e) if e.contains("'NoneType' object has no attribute 'induced_slot'"))
        }
        Branch::ImplicitCopy if with_label => is_str("from-implicit-copy"),
        Branch::ImplicitCopy => is_null,
    }
}

fn flags_from_bits(bits: u8) -> BranchFlags {
    BranchFlags {
        value: bits & 1 != 0,
        unit_conversion: bits & 2 != 0,
        pivot_operation: bits & 4 != 0,
        expr: bits & 8 != 0,
        populated_from: bits & 16 != 0,
        sources: bits & 32 != 0,
        class_derivations: bits & 64 != 0,
    }
}

/// Every combination of the seven fields `_derive_slot` tests, on a row with and
/// without a same-name column: the engine takes the branch the model's twin names.
#[test]
fn engine_takes_the_branch_the_model_selects() {
    for bits in 0u8..128 {
        let flags = flags_from_bits(bits);
        let label = label_derivation(flags);
        let branch = select_branch(flags);
        for with_label in [true, false] {
            let got = derive_label(&label, &row(with_label));
            assert!(
                branch_result_matches(branch, flags, with_label, &got),
                "slot derivation {label} on a row {} label: model selects {branch:?}, engine gave {got:?}",
                if with_label { "with" } else { "without" },
            );
        }
    }
}

/// PARITY: upstream's `_derive_slot` never reads `aggregation_operation`, so by default it
/// changes no branch: every combination above, with an aggregation added, still takes the
/// branch the model selects. With `--rust-extensions` the engine's aggregation arm (between
/// `pivot_operation` and `expr`) takes over below the pivot, which is outside the model.
#[test]
fn aggregation_changes_no_branch_by_default() {
    for bits in 0u8..128 {
        let flags = flags_from_bits(bits);
        let mut label = label_derivation(flags);
        label["aggregation_operation"] = json!({"operator": "COUNT"});
        let branch = select_branch(flags);
        for with_label in [true, false] {
            let got = derive_label(&label, &row(with_label));
            assert!(
                branch_result_matches(branch, flags, with_label, &got),
                "slot derivation {label} on a row {} label: model selects {branch:?}, engine gave {got:?}",
                if with_label { "with" } else { "without" },
            );
        }
    }
    let label = json!({"expr": "'from-expr'", "aggregation_operation": {"operator": "COUNT"}});
    assert_eq!(
        derive_label_with(&label, &row(true), true),
        Ok(Value::Int(1))
    );
}

/// The verified kernel agrees with the engine on its 32 input combinations
/// (`copy_included` is whether the row holds `label`).
#[test]
fn engine_branch_order_matches_verified_kernel() {
    for bits in 0u8..32 {
        let (has_value, has_expr, has_populated_from, has_sources, copy_included) = (
            bits & 1 != 0,
            bits & 2 != 0,
            bits & 4 != 0,
            bits & 8 != 0,
            bits & 16 != 0,
        );
        let flags = BranchFlags {
            value: has_value,
            unit_conversion: false,
            pivot_operation: false,
            expr: has_expr,
            populated_from: has_populated_from,
            sources: has_sources,
            class_derivations: false,
        };
        let label = label_derivation(flags);
        let expected = match classify_slot_strategy(
            has_value,
            has_expr,
            has_populated_from,
            has_sources,
            copy_included,
        ) {
            SlotStrategy::Value => Value::Str("from-value".into()),
            SlotStrategy::Expr => Value::Str("from-expr".into()),
            SlotStrategy::PopulatedFrom => Value::Str("2".into()),
            SlotStrategy::Sources => Value::Str("from-sources".into()),
            SlotStrategy::ImplicitCopy => Value::Str("from-implicit-copy".into()),
            SlotStrategy::Omit => Value::Null,
        };
        assert_eq!(
            derive_label(&label, &row(copy_included)),
            Ok(expected),
            "slot derivation {label}, copy_included={copy_included}"
        );
    }
}

/// The concrete example lemmas of `model.rs` (`example_*`), replayed on the engine.
/// (The ambiguous-source examples need a joined nested class; the differential
/// corpus cases they name, `fa1c0134ade9` and `5ff6e29dfc7e`, replay those.)
#[test]
fn model_examples_hold_on_the_engine() {
    let derive = |label: serde_json::Value, row: serde_json::Value| derive_label(&label, &row);
    // example_populated_from_does_not_fall_through
    assert_eq!(
        derive(
            json!({"populated_from": "name", "sources": ["alias"]}),
            json!({"id": "p1", "alias": "a"})
        ),
        Ok(Value::Null)
    );
    // example_empty_expr_is_unset
    assert_eq!(
        derive(
            json!({"expr": "", "populated_from": "name"}),
            json!({"id": "p1", "name": "n"})
        ),
        Ok(Value::Str("n".into()))
    );
    // example_value_mappings_hit_and_miss
    let mapped = json!({"populated_from": "name", "value_mappings": {"M": {"value": "male"}}});
    assert_eq!(
        derive(mapped.clone(), json!({"id": "p1", "name": "M"})),
        Ok(Value::Str("male".into()))
    );
    assert_eq!(
        derive(mapped, json!({"id": "p1", "name": "X"})),
        Ok(Value::Null)
    );
    // example_missing_value_code_is_null
    assert_eq!(
        derive(
            json!({"populated_from": "name", "missing_values": ["-9"]}),
            json!({"id": "p1", "name": "-9"})
        ),
        Ok(Value::Null)
    );
    // example_repeated_source_is_one_candidate
    assert_eq!(
        derive(
            json!({"sources": ["alias", "alias"]}),
            json!({"id": "p1", "alias": "a"})
        ),
        Ok(Value::Str("a".into()))
    );
    // example_implicit_copy
    assert_eq!(
        derive(json!({}), json!({"id": "p1", "label": "l"})),
        Ok(Value::Str("l".into()))
    );
    assert_eq!(derive(json!({}), json!({"id": "p1"})), Ok(Value::Null));
}

/// The model takes the mapping tables by Python truthiness (`has_value_mappings`:
/// some key exists), as upstream's `if (slot_derivation.value_mappings or
/// slot_derivation.expression_mappings) and v is not None:` does, so an empty
/// table leaves the value alone. Upstream v0.6.0 gives `label: '2'` for both
/// (checked against the released wheel). Regression test: the engine's
/// `apply_value_mappings` used to test `is_none()`, so an empty table was a miss
/// and the slot became null.
#[test]
fn empty_mapping_tables_leave_the_value_alone() {
    for table in ["value_mappings", "expression_mappings"] {
        assert_eq!(
            derive_label(&json!({"populated_from": "name", table: {}}), &row(false)),
            Ok(Value::Str("2".into())),
            "empty {table}"
        );
    }
}
