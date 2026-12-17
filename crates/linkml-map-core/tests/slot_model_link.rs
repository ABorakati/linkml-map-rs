//! Ties the engine's slot derivation to the decisions of the shared LinkML-Map
//! model in `linkml-map-verified` (`model.rs`) beyond branch selection, which
//! `slot_precedence_link.rs` covers.
//!
//! Each decision of upstream `_derive_slot` the model states (the mappings, the
//! offset, a dotted `populated_from` and its join, which post-processing
//! pipeline runs, the type cast, the cardinality coercion, the datatype range,
//! the nested `class_derivations`, the melt and the unit conversion) has an
//! executable twin (`model_twins.rs`), proved equal to the spec function the
//! model is built from. These tests drive the real engine down every path a twin names, on
//! exhaustive or generated combinations of what the decision observes, and
//! check that the engine's result is the one that path gives. The library calls
//! the model leaves abstract (expression evaluation, `str.split`, JSON, unit
//! conversion and so on) are filled in here with their results on the inputs
//! used.

use std::sync::Arc;

use linkml_map_core::datamodel::{TransformationSpecification, normalise_spec_json};
use linkml_map_core::engine::{LookupIndex, ObjectTransformer};
use linkml_map_core::schema::{
    ClassDef, InMemorySchema, InMemorySchemaBuilder, RangeKind, SchemaProvider, SlotDef, UnitRef,
    UnitSystem,
};
use linkml_map_core::value::Value;
use linkml_map_verified::model::{
    CardinalityObs, CardinalityStep, CastAs, CastStep, CellObs, DatatypeSource, DottedObs,
    DottedRoute, EmObs, JoinObs, JoinRowObs, JoinStep, LookupObs, MappingObs, MappingStep,
    MeltCellObs, MeltObs, MeltSlots, NestedItemObs, NestedOutcome, NestedPfObs, NestedResultObs,
    OffsetObs, OffsetStep, Pipeline, PostObs, PrejoinedObs, ReshapeStep, SchemaUnitObs, ShapeObs,
    StringificationObs, TargetKind, TargetSlotObs, UnitObs, UnitSource, UnitStep, UnitSys, VmObs,
};
use linkml_map_verified::model_twins::{
    cardinality_step, cast_step, datatype_source, dotted_route, join_step, mapping_step,
    melt_copies_id, melt_keeps, melt_slots, nested_plan, offset_step, post_pipeline, reshape_step,
    unit_step,
};
use serde_json::json;

// ── Fixtures ────────────────────────────────────────────────────────────────

fn slot(name: &str, range: RangeKind) -> SlotDef {
    SlotDef {
        name: name.into(),
        range,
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

fn string(name: &str) -> SlotDef {
    slot(name, RangeKind::Type("string".into()))
}

fn class(name: &str) -> ClassDef {
    ClassDef {
        name: name.into(),
        tree_root: true,
        is_a: None,
        mixins: vec![],
    }
}

/// Source class `Person`; `m` and `inch` carry schema units.
fn person() -> InMemorySchema {
    let unit = |name: &str, code: &str, system| SlotDef {
        unit: Some(UnitRef {
            code: code.into(),
            system,
        }),
        ..slot(name, RangeKind::Type("float".into()))
    };
    let mut b = InMemorySchemaBuilder::new()
        .add_type("string")
        .add_type("integer")
        .add_type("float")
        .add_type("boolean")
        .add_class(class("Person"));
    for name in ["id", "name", "s", "v", "f", "cur", "full", "label", "extra"] {
        b = b.add_slot("Person", string(name));
    }
    b.add_slot("Person", slot("n", RangeKind::Type("integer".into())))
        .add_slot("Person", slot("d", RangeKind::Type("integer".into())))
        .add_slot("Person", slot("b", RangeKind::Type("boolean".into())))
        .add_slot("Person", unit("m", "m", UnitSystem::Ucum))
        .add_slot("Person", unit("inch", "inch", UnitSystem::Other))
        .build()
}

/// A target schema whose `Agent.label` is as given (`None`: no `label`), with
/// the nested classes `Thing1{a}`, `Thing2{b}` and the melt class `Measure`.
fn target(label: Option<SlotDef>) -> InMemorySchema {
    let mut b = InMemorySchemaBuilder::new()
        .add_type("string")
        .add_type("integer")
        .add_class(class("Agent"))
        .add_class(class("Thing1"))
        .add_class(class("Thing2"))
        .add_class(class("Measure"))
        .add_slot("Agent", string("id"))
        // Multivalued and range-less, so reading any `label` back cannot fail.
        .add_slot("Agent", label_slot_named("seen", true, RangeKind::None))
        .add_slot("Thing1", string("a"))
        .add_slot("Thing2", string("b"))
        .add_slot("Measure", string("s"))
        .add_slot("Measure", string("z"))
        .add_slot("Measure", string("n"));
    if let Some(label) = label {
        b = b.add_slot("Agent", label);
    }
    b.build()
}

fn label_slot_named(name: &str, multivalued: bool, range: RangeKind) -> SlotDef {
    SlotDef {
        multivalued,
        ..slot(name, range)
    }
}

fn label_slot(multivalued: bool, range: RangeKind) -> SlotDef {
    label_slot_named("label", multivalued, range)
}

fn target_for(t: TargetSlotObs, range: RangeKind) -> Option<InMemorySchema> {
    match t {
        TargetSlotObs::NoTargetSchema => None,
        TargetSlotObs::Missing => Some(target(None)),
        TargetSlotObs::Multivalued => Some(target(Some(label_slot(true, range)))),
        TargetSlotObs::SingleValued => Some(target(Some(label_slot(false, range)))),
    }
}

/// `label` is derived on `Base` and inherited by `Agent` (as in
/// `slot_precedence_link.rs`), so it stays a raw slot derivation; `seen` reads
/// it back with `slot('label')`, which shows the value of a hidden `label`.
fn spec(label: &serde_json::Value, agent: serde_json::Value) -> TransformationSpecification {
    let mut agent = agent;
    agent["is_a"] = json!("Base");
    agent["populated_from"] = json!("Person");
    agent["slot_derivations"] = json!({"id": {}});
    let mut obj = json!({
        "prefixes": {"ex": "http://example.org/"},
        "class_derivations": {
            "Base": {"slot_derivations": {
                "label": label,
                "seen": {"expr": "slot('label')"},
            }},
            "Agent": agent,
        },
    });
    normalise_spec_json(&mut obj);
    serde_json::from_value(obj).unwrap()
}

struct Run<'a> {
    label: serde_json::Value,
    agent: serde_json::Value,
    row: serde_json::Value,
    target: Option<&'a InMemorySchema>,
    index: Option<Arc<LookupIndex>>,
}

impl<'a> Run<'a> {
    fn new(label: serde_json::Value, row: serde_json::Value) -> Self {
        Run {
            label,
            agent: json!({}),
            row,
            target: None,
            index: None,
        }
    }

    /// The engine's `label`, or the error text. A hidden `label` is read
    /// through `seen`.
    fn derive(&self) -> Result<Value, String> {
        let schema = person();
        let target: Option<&dyn SchemaProvider> = self.target.map(|t| t as &dyn SchemaProvider);
        let mut tr =
            ObjectTransformer::new(spec(&self.label, self.agent.clone()), Some(&schema), target);
        if let Some(index) = &self.index {
            tr = tr.with_lookup_index(index.clone());
        }
        let out = tr
            .map_object(&Value::from(&self.row), Some("Person"))
            .map_err(|e| e.to_string())?;
        let Value::Map(m) = out else {
            panic!("expected a mapping, got {out:?}")
        };
        let hidden = self.label.get("hide").and_then(serde_json::Value::as_bool) == Some(true);
        Ok(m.get(if hidden { "seen" } else { "label" })
            .cloned()
            .unwrap_or(Value::Null))
    }
}

fn s(v: &str) -> Value {
    Value::Str(v.into())
}

fn list(items: &[&str]) -> Value {
    Value::List(items.iter().map(|i| s(i)).collect())
}

fn is_err_with(got: &Result<Value, String>, text: &str) -> bool {
    matches!(got, Err(e) if e.contains(text))
}

// ── Mappings: `_apply_mappings` ─────────────────────────────────────────────

/// Every combination of a `None` value and the four outcomes of each table:
/// `value_mappings` shadows `expression_mappings`, a miss in either is `None`,
/// and an expression mapping whose value is `None` raises in `_eval_expr`.
#[test]
fn engine_applies_the_mappings_the_model_names() {
    let vms = [VmObs::Unset, VmObs::Miss, VmObs::HitValue, VmObs::HitNull];
    let ems = [EmObs::Unset, EmObs::Miss, EmObs::HitExpr, EmObs::HitNone];
    for value_null in [false, true] {
        for vm in vms {
            for em in ems {
                let mut label = json!({"populated_from": "name"});
                match vm {
                    VmObs::Unset => {}
                    VmObs::Miss => label["value_mappings"] = json!({"Z": "zz"}),
                    VmObs::HitValue => label["value_mappings"] = json!({"K": "vm-hit"}),
                    VmObs::HitNull => label["value_mappings"] = json!({"K": {"key": "K"}}),
                }
                match em {
                    EmObs::Unset => {}
                    EmObs::Miss => label["expression_mappings"] = json!({"Z": "'zz'"}),
                    EmObs::HitExpr => label["expression_mappings"] = json!({"K": "'em-hit'"}),
                    EmObs::HitNone => label["expression_mappings"] = json!({"K": {"key": "K"}}),
                }
                let row = if value_null {
                    json!({"id": "p1"})
                } else {
                    json!({"id": "p1", "name": "K"})
                };
                let step = mapping_step(MappingObs { value_null, vm, em });
                let got = Run::new(label.clone(), row).derive();
                let ok = match step {
                    MappingStep::Keep if value_null => got == Ok(Value::Null),
                    MappingStep::Keep => got == Ok(s("K")),
                    MappingStep::VmValue => got == Ok(s("vm-hit")),
                    MappingStep::EvalExpr => got == Ok(s("em-hit")),
                    MappingStep::VmNull | MappingStep::Miss => got == Ok(Value::Null),
                    MappingStep::EvalNone => {
                        is_err_with(&got, "'NoneType' object has no attribute 'strip'")
                    }
                };
                assert!(ok, "{label}: model says {step:?}, engine gave {got:?}");
            }
        }
    }
}

// ── Offset: `_apply_offset` ─────────────────────────────────────────────────

#[test]
fn engine_applies_the_offset_the_model_names() {
    for offset_set in [false, true] {
        for value_null in [false, true] {
            for field in [CellObs::Missing, CellObs::Value] {
                for reverse in [false, true] {
                    let mut label = json!({"populated_from": "n"});
                    if offset_set {
                        label["offset"] = json!({
                            "offset_field": "d", "offset_value": 2.0, "offset_reverse": reverse,
                        });
                    }
                    let mut row = json!({"id": "p1"});
                    if !value_null {
                        row["n"] = json!(10);
                    }
                    if field == CellObs::Value {
                        row["d"] = json!(3);
                    }
                    let step = offset_step(OffsetObs {
                        offset_set,
                        value_null,
                        field,
                        reverse,
                    });
                    let got = Run::new(label.clone(), row).derive();
                    let want = match step {
                        OffsetStep::Skip if value_null => Value::Null,
                        OffsetStep::Skip | OffsetStep::NoField => Value::Int(10),
                        OffsetStep::Add => Value::Float(16.0),
                        OffsetStep::Subtract => Value::Float(4.0),
                        OffsetStep::AmbiguousTypeError => unreachable!("no merged row here"),
                    };
                    assert_eq!(got, Ok(want), "{label}: model says {step:?}");
                }
            }
        }
    }
}

// ── Dotted `populated_from` and its join ────────────────────────────────────

fn people_index() -> Arc<LookupIndex> {
    let mut li = LookupIndex::new();
    li.register_table(
        "Person",
        &[Value::from(&json!({"name": "Ann", "extra": "from-join"}))],
        "name",
    );
    li.register_table(
        "Pets",
        &[Value::from(&json!({"owner": "Ann", "species": "cat"}))],
        "owner",
    );
    Arc::new(li)
}

/// The routes of a dotted `populated_from`, alone and where two apply: a join
/// alias wins over the source type's own `Class.field`.
#[test]
fn engine_routes_a_dotted_populated_from_as_the_model_does() {
    let none = DottedObs {
        in_joins: false,
        merged_has_table: false,
        table_is_source_type: false,
        inline_path: false,
        fk_path: false,
    };
    let row = json!({"id": "p1", "name": "Ann", "extra": "from-row"});
    let cases = [
        ("zz.extra", json!({}), none),
        (
            "Person.extra",
            json!({}),
            DottedObs {
                table_is_source_type: true,
                ..none
            },
        ),
        (
            "Person.extra",
            json!({"joins": {"Person": {"join_on": "name"}}}),
            DottedObs {
                in_joins: true,
                table_is_source_type: true,
                ..none
            },
        ),
    ];
    for (pf, agent, obs) in cases {
        let route = dotted_route(obs);
        let mut run = Run::new(json!({"populated_from": pf}), row.clone());
        run.agent = agent.clone();
        run.index = Some(people_index());
        let got = run.derive();
        let ok = match route {
            DottedRoute::Join => got == Ok(s("from-join")),
            DottedRoute::SourceTypeField => got == Ok(s("from-row")),
            DottedRoute::NoJoinOrForeignKey => got.is_err(),
            other => unreachable!("not exercised here: {other:?}"),
        };
        assert!(
            ok,
            "{pf} with {agent}: model says {route:?}, engine gave {got:?}"
        );
    }
}

/// Every path of `_perform_join_resolution` short of a pre-joined row.
#[test]
fn engine_resolves_a_join_as_the_model_does() {
    struct Case {
        join: serde_json::Value,
        has_key: bool,
        index: Option<bool>,
        owner: &'static str,
    }
    let cases = [
        // `join_keys` needs both sides: `source_key` alone raises.
        Case {
            join: json!({"source_key": "name"}),
            has_key: true,
            index: Some(true),
            owner: "Ann",
        },
        Case {
            join: json!({"lookup_key": "owner"}),
            has_key: true,
            index: Some(true),
            owner: "Ann",
        },
        Case {
            join: json!({"source_key": "name", "lookup_key": "owner"}),
            has_key: false,
            index: Some(true),
            owner: "Ann",
        },
        Case {
            join: json!({"source_key": "name", "lookup_key": "owner"}),
            has_key: true,
            index: None,
            owner: "Ann",
        },
        Case {
            join: json!({"source_key": "name", "lookup_key": "owner"}),
            has_key: true,
            index: Some(false),
            owner: "Ann",
        },
        Case {
            join: json!({"source_key": "name", "lookup_key": "owner"}),
            has_key: true,
            index: Some(true),
            owner: "Bob",
        },
        Case {
            join: json!({"source_key": "name", "lookup_key": "owner"}),
            has_key: true,
            index: Some(true),
            owner: "Ann",
        },
    ];
    for c in cases {
        let keys_resolved = c.join.get("join_on").is_some()
            || (c.join.get("source_key").is_some() && c.join.get("lookup_key").is_some());
        let obs = JoinObs {
            prejoined: PrejoinedObs::NotPrejoined,
            keys_resolved,
            key: if c.has_key {
                CellObs::Value
            } else {
                CellObs::Missing
            },
            index: c.index.is_some(),
            lookup: match c.index {
                Some(false) => LookupObs::CatalogError,
                _ if c.owner == "Ann" => LookupObs::Row,
                _ => LookupObs::NoRow,
            },
        };
        let step = join_step(obs);
        let mut row = json!({"id": "p1"});
        if c.has_key {
            row["name"] = json!(c.owner);
        }
        let mut run = Run::new(json!({"populated_from": "Pets.species"}), row);
        run.agent = json!({"joins": {"Pets": c.join.clone()}});
        run.index = match c.index {
            None => None,
            Some(true) => Some(people_index()),
            Some(false) => Some(Arc::new(LookupIndex::new())),
        };
        let got = run.derive();
        let ok = match step {
            JoinStep::KeysError => is_err_with(&got, "must specify 'join_on' or both"),
            JoinStep::NotInitialised => is_err_with(&got, "has not been initialized"),
            JoinStep::CatalogError => is_err_with(&got, "Catalog Error"),
            JoinStep::NoKey | JoinStep::NoMatch => got == Ok(Value::Null),
            JoinStep::Match => got == Ok(s("cat")),
            JoinStep::Prejoined | JoinStep::PrejoinedNoRow => unreachable!(),
        };
        assert!(
            ok,
            "join {}: model says {step:?}, engine gave {got:?}",
            c.join
        );
    }
}

// ── Which post-processing runs ──────────────────────────────────────────────

/// Each pipeline leaves its own trace on two probes: an `integer` range turns
/// `"7"` into `7` in both pipelines, and only the full one expands `ex:foo`
/// for a `uri` range (in `map_object`'s type branch).
#[test]
fn engine_post_processes_as_the_model_selects() {
    #[derive(Clone, Copy, Debug)]
    enum Kind {
        Value,
        Expr,
        ExprNone,
        ValueAndExpr,
        PopulatedFrom,
        PopulatedFromNone,
        Sources,
    }
    let kinds = [
        Kind::Value,
        Kind::Expr,
        Kind::ExprNone,
        Kind::ValueAndExpr,
        Kind::PopulatedFrom,
        Kind::PopulatedFromNone,
        Kind::Sources,
    ];
    for kind in kinds {
        for hide in [false, true] {
            let obs = PostObs {
                source_slot: matches!(
                    kind,
                    Kind::PopulatedFrom | Kind::PopulatedFromNone | Kind::Sources
                ),
                value_null: matches!(kind, Kind::ExprNone | Kind::PopulatedFromNone),
                hide,
                value_set: matches!(kind, Kind::Value | Kind::ValueAndExpr),
                expr_set: matches!(kind, Kind::Expr | Kind::ExprNone | Kind::ValueAndExpr),
            };
            let pipeline = post_pipeline(obs);
            let mut seen = Vec::new();
            for (range, raw) in [("integer", "7"), ("uri", "ex:foo")] {
                let mut label = match kind {
                    Kind::Value => json!({"value": raw}),
                    Kind::Expr => json!({"expr": format!("'{raw}'")}),
                    Kind::ExprNone => json!({"expr": "None"}),
                    Kind::ValueAndExpr => json!({"value": raw, "expr": "'zz'"}),
                    Kind::PopulatedFrom | Kind::PopulatedFromNone => json!({"populated_from": "s"}),
                    Kind::Sources => json!({"sources": ["s"]}),
                };
                label["range"] = json!(range);
                if hide {
                    label["hide"] = json!(true);
                }
                let row = if matches!(kind, Kind::PopulatedFromNone) {
                    json!({"id": "p1"})
                } else {
                    json!({"id": "p1", "s": raw})
                };
                seen.push(Run::new(label, row).derive());
            }
            let want = match pipeline {
                _ if obs.value_null => [Ok(Value::Null), Ok(Value::Null)],
                Pipeline::Full => [Ok(Value::Int(7)), Ok(s("http://example.org/foo"))],
                Pipeline::Light => [Ok(Value::Int(7)), Ok(s("ex:foo"))],
                Pipeline::NoPostProcessing => [Ok(s("7")), Ok(s("ex:foo"))],
            };
            assert_eq!(
                seen, want,
                "{kind:?}, hide {hide}: model selects {pipeline:?}"
            );
        }
    }
}

/// `unit_conversion` with an `expr` takes the light pipeline on the converted
/// value, keyed on the `expr` field although the branch is the conversion.
#[test]
fn unit_conversion_with_expr_takes_the_light_pipeline() {
    for expr_set in [false, true] {
        let pipeline = post_pipeline(PostObs {
            source_slot: false,
            value_null: false,
            hide: false,
            value_set: false,
            expr_set,
        });
        let mut label = json!({
            "populated_from": "f",
            "unit_conversion": {"source_unit": "m", "target_unit": "cm"},
            "range": "integer",
        });
        if expr_set {
            label["expr"] = json!("'unused'");
        }
        let got = Run::new(label, json!({"id": "p1", "f": 2})).derive();
        let want = match pipeline {
            Pipeline::Light => Value::Int(200),
            Pipeline::NoPostProcessing => Value::Float(200.0),
            Pipeline::Full => unreachable!("no source slot"),
        };
        assert_eq!(got, Ok(want), "expr {expr_set}: model selects {pipeline:?}");
    }
}

// ── The type cast of `map_object` ───────────────────────────────────────────

fn target_kind(range: Option<&str>) -> TargetKind {
    match range {
        None | Some("") => TargetKind::Unset,
        Some("string") => TargetKind::String,
        Some("integer") => TargetKind::Integer,
        Some("float" | "double") => TargetKind::Float,
        Some("uri") => TargetKind::Uri,
        Some("curie") => TargetKind::Curie,
        Some(_) => TargetKind::Other,
    }
}

#[test]
fn engine_casts_a_type_ranged_value_as_the_model_says() {
    let row = json!({
        "id": "p1", "s": "7", "n": 10, "b": true, "f": "1.5",
        "cur": "ex:foo", "full": "http://example.org/foo",
    });
    let cases: [(Option<&str>, &str, Value); 9] = [
        (None, "s", s("7")),
        (Some("string"), "n", s("10")),
        // `int(True)`: the cast, not `_coerce_datatype`, which keeps a bool.
        (Some("integer"), "b", Value::Int(1)),
        (Some("float"), "f", Value::Float(1.5)),
        (Some("double"), "f", Value::Float(1.5)),
        (Some("uri"), "cur", s("http://example.org/foo")),
        (Some("curie"), "full", s("ex:foo")),
        (Some("uriorcurie"), "cur", s("ex:foo")),
        (Some("uriorcurie"), "full", s("http://example.org/foo")),
    ];
    for (range, pf, want) in cases {
        let step = cast_step(target_kind(range));
        let raw = Value::from(&row[pf]);
        // The value each step gives on these inputs.
        let expected = match step {
            CastStep::Keep => raw.clone(),
            CastStep::Str
            | CastStep::Int
            | CastStep::Float
            | CastStep::ExpandCurie
            | CastStep::CompressUri => want.clone(),
        };
        assert_eq!(expected, want, "{range:?} {pf}: the twin names {step:?}");
        let mut label = json!({"populated_from": pf});
        if let Some(r) = range {
            label["range"] = json!(r);
        }
        assert_eq!(
            Run::new(label, row.clone()).derive(),
            Ok(want),
            "{range:?} {pf}"
        );
    }
}

// ── Cardinality: `_coerce_cardinality` ──────────────────────────────────────

const SCALAR: &str = "[\"a\", \"b\"]";

fn shape_value(shape: ShapeObs) -> Option<serde_json::Value> {
    match shape {
        ShapeObs::Null => None,
        ShapeObs::Scalar => Some(json!(SCALAR)),
        ShapeObs::List0 => Some(json!([])),
        ShapeObs::List1 => Some(json!(["a"])),
        ShapeObs::ListMany => Some(json!(["a", "b"])),
        ShapeObs::Dict => Some(json!({"k": "v"})),
    }
}

/// What each cardinality step gives on the shapes used (`None`: an error).
fn after_cardinality(step: CardinalityStep, shape: ShapeObs, input: &Value) -> Option<Value> {
    let items = |v: &Value| match v {
        Value::List(items) => items
            .iter()
            .map(|i| match i {
                Value::Str(t) => t.clone(),
                other => panic!("expected a string, got {other:?}"),
            })
            .collect::<Vec<_>>(),
        _ => unreachable!(),
    };
    Some(match step {
        CardinalityStep::Keep => input.clone(),
        CardinalityStep::Wrap => Value::List(vec![input.clone()]),
        CardinalityStep::Split if shape == ShapeObs::Scalar => {
            Value::List(SCALAR.split(',').map(s).collect())
        }
        CardinalityStep::JsonLoads | CardinalityStep::YamlLoad if shape == ShapeObs::Scalar => {
            list(&["a", "b"])
        }
        CardinalityStep::Join => s(&items(input).join(",")),
        CardinalityStep::JsonDumps => s(&serde_json::to_string(&items(input))
            .unwrap()
            .replace(',', ", ")),
        CardinalityStep::YamlDump => s(&format!("[{}]", items(input).join(", "))),
        CardinalityStep::Empty => Value::Null,
        CardinalityStep::First => s("a"),
        CardinalityStep::Split
        | CardinalityStep::JsonLoads
        | CardinalityStep::YamlLoad
        | CardinalityStep::TargetSlotError
        | CardinalityStep::UnknownSyntaxSingle
        | CardinalityStep::NoDelimiterSingle
        | CardinalityStep::UnknownSyntaxMulti
        | CardinalityStep::NoDelimiterMulti
        | CardinalityStep::MultipleValues => return None,
    })
}

/// Every combination of `cast_collection_as`, `stringification` (by delimiter,
/// JSON, YAML, another syntax, neither), `reversed`, the target slot (no target
/// schema, missing, multivalued, single-valued) and the shape of the value.
#[test]
fn engine_coerces_cardinality_as_the_model_says() {
    let casts = [
        CastAs::Unset,
        CastAs::SingleValued,
        CastAs::MultiValued,
        CastAs::MultiValuedList,
        CastAs::MultiValuedDict,
    ];
    let strings = [
        StringificationObs::Unset,
        StringificationObs::Delimiter,
        StringificationObs::Json,
        StringificationObs::Yaml,
        StringificationObs::OtherSyntax,
        StringificationObs::NoDelimiterOrSyntax,
    ];
    let targets = [
        TargetSlotObs::NoTargetSchema,
        TargetSlotObs::Missing,
        TargetSlotObs::Multivalued,
        TargetSlotObs::SingleValued,
    ];
    let shapes = [
        ShapeObs::Null,
        ShapeObs::Scalar,
        ShapeObs::List0,
        ShapeObs::List1,
        ShapeObs::ListMany,
        ShapeObs::Dict,
    ];
    let mut checked = 0;
    for t in targets {
        let schema = target_for(t, RangeKind::None);
        for cast in casts {
            for st in strings {
                for reversed in [false, true] {
                    for shape in shapes {
                        let mut label = json!({"populated_from": "v"});
                        let name = match cast {
                            CastAs::Unset => None,
                            CastAs::SingleValued => Some("SingleValued"),
                            CastAs::MultiValued => Some("MultiValued"),
                            CastAs::MultiValuedList => Some("MultiValuedList"),
                            CastAs::MultiValuedDict => Some("MultiValuedDict"),
                        };
                        if let Some(name) = name {
                            label["cast_collection_as"] = json!(name);
                        }
                        let strg = match st {
                            StringificationObs::Unset => None,
                            StringificationObs::Delimiter => Some(json!({"delimiter": ","})),
                            StringificationObs::Json => Some(json!({"syntax": "JSON"})),
                            StringificationObs::Yaml => Some(json!({"syntax": "YAML"})),
                            StringificationObs::OtherSyntax => Some(json!({"syntax": "TURTLE"})),
                            StringificationObs::NoDelimiterOrSyntax => Some(json!({})),
                        };
                        if let Some(mut strg) = strg {
                            strg["reversed"] = json!(reversed);
                            label["stringification"] = strg;
                        }
                        let mut row = json!({"id": "p1"});
                        if let Some(v) = shape_value(shape) {
                            row["v"] = v;
                        }
                        let input = row.get("v").map_or(Value::Null, Value::from);
                        let obs = CardinalityObs {
                            cast,
                            stringification: st,
                            reversed,
                            target: t,
                            value: shape,
                        };
                        let step = cardinality_step(obs);
                        let want = if shape == ShapeObs::Null {
                            // `v is not None` gates the whole pipeline.
                            Some(Value::Null)
                        } else {
                            after_cardinality(step, shape, &input).filter(|_| {
                                // `_coerce_datatype` then reads the target slot.
                                datatype_source(false, t) != DatatypeSource::TargetSlotError
                            })
                        };
                        // `_reshape_collection` follows: only its `Keep` is linked here.
                        let reshaped = want.as_ref().map_or(ShapeObs::Null, |v| match v {
                            Value::List(_) => ShapeObs::List1,
                            Value::Map(_) => ShapeObs::Dict,
                            Value::Null => ShapeObs::Null,
                            _ => ShapeObs::Scalar,
                        });
                        if reshape_step(false, cast, reshaped) != ReshapeStep::Keep {
                            continue;
                        }
                        let mut run = Run::new(label.clone(), row);
                        run.target = schema.as_ref();
                        let got = run.derive();
                        let ok = match &want {
                            Some(v) => got.as_ref() == Ok(v),
                            None => got.is_err(),
                        };
                        assert!(
                            ok,
                            "{label} on {input:?}, target {t:?}: model says {step:?} (want {want:?}), engine gave {got:?}"
                        );
                        checked += 1;
                    }
                }
            }
        }
    }
    assert!(checked > 1000, "only {checked} combinations checked");
}

/// The datatype the light pipeline coerces to: the spec's `range`, else the
/// target slot's, after the cardinality coercion.
#[test]
fn engine_coerces_the_datatype_the_model_names() {
    let targets = [
        TargetSlotObs::NoTargetSchema,
        TargetSlotObs::Missing,
        TargetSlotObs::Multivalued,
        TargetSlotObs::SingleValued,
    ];
    for range_set in [false, true] {
        for t in targets {
            let schema = target_for(t, RangeKind::Type("integer".into()));
            let mut label = json!({"expr": "'7'"});
            if range_set {
                label["range"] = json!("integer");
            }
            let card = cardinality_step(CardinalityObs {
                cast: CastAs::Unset,
                stringification: StringificationObs::Unset,
                reversed: false,
                target: t,
                value: ShapeObs::Scalar,
            });
            let convert = |v: Value| match datatype_source(range_set, t) {
                DatatypeSource::SpecRange | DatatypeSource::TargetRange => Some(match v {
                    Value::List(_) => Value::List(vec![Value::Int(7)]),
                    _ => Value::Int(7),
                }),
                DatatypeSource::NoDatatype => Some(v),
                DatatypeSource::TargetSlotError => None,
            };
            let want = match card {
                CardinalityStep::Keep => convert(s("7")),
                CardinalityStep::Wrap => convert(list(&["7"])),
                CardinalityStep::TargetSlotError => None,
                other => unreachable!("{other:?}"),
            };
            let mut run = Run::new(label.clone(), json!({"id": "p1"}));
            run.target = schema.as_ref();
            let got = run.derive();
            let ok = match &want {
                Some(v) => got.as_ref() == Ok(v),
                None => got.is_err(),
            };
            assert!(
                ok,
                "{label}, target {t:?}: model wants {want:?}, engine gave {got:?}"
            );
        }
    }
}

// ── Nested `class_derivations`: `_derive_nested_objects` ────────────────────

/// Nested derivations `(name, populated_from, slot, expr)`: an `expr` of `None`
/// gives a hollow object, which is not kept.
#[test]
fn engine_runs_the_nested_plan_the_model_makes() {
    type Nested = (
        &'static str,
        Option<&'static str>,
        &'static str,
        &'static str,
    );
    let thing1: Nested = ("Thing1", None, "a", "'x'");
    let thing2: Nested = ("Thing2", None, "b", "'y'");
    let hollow1: Nested = ("Thing1", None, "a", "None");
    let same1: Nested = ("Thing1", Some("Person"), "a", "'x'");
    let other1: Nested = ("Thing1", Some("Pets"), "a", "'x'");
    let scenarios: Vec<Vec<Nested>> = vec![
        vec![thing1, thing2],
        vec![hollow1, thing2],
        vec![hollow1],
        vec![same1],
        vec![thing1, other1],
    ];
    let targets = [
        TargetSlotObs::NoTargetSchema,
        TargetSlotObs::Missing,
        TargetSlotObs::Multivalued,
        TargetSlotObs::SingleValued,
    ];
    for nested in &scenarios {
        for t in targets {
            let schema = target_for(t, RangeKind::Class("Thing1".into()));
            let items: Vec<NestedItemObs> = nested
                .iter()
                .map(|(_, pf, _, expr)| NestedItemObs {
                    pf: match pf {
                        None => NestedPfObs::Unset,
                        Some("Person") => NestedPfObs::SameAsParent,
                        Some(_) => NestedPfObs::Other,
                    },
                    join_declared: false,
                    joined: JoinRowObs::NoRow,
                    keys_resolved: true,
                    result: if *expr == "None" {
                        NestedResultObs::Hollow
                    } else {
                        NestedResultObs::Object
                    },
                })
                .collect();
            let plan = nested_plan(&items, t);
            let kept: Vec<Value> = plan
                .calls
                .iter()
                .filter(|c| c.kept)
                .map(|c| {
                    let (_, _, slot, expr) = nested[c.index];
                    let mut m = indexmap::IndexMap::new();
                    m.insert(slot.to_owned(), s(expr.trim_matches('\'')));
                    Value::Map(m)
                })
                .collect();
            let want = match plan.outcome {
                NestedOutcome::List => Some(Value::List(kept)),
                NestedOutcome::First => Some(kept[0].clone()),
                NestedOutcome::Null => Some(Value::Null),
                _ => None,
            };
            let mut cds = serde_json::Map::new();
            for (name, pf, slot, expr) in nested {
                let mut cd = json!({"slot_derivations": {*slot: {"expr": expr}}});
                if let Some(pf) = pf {
                    cd["populated_from"] = json!(pf);
                }
                cds.insert((*name).to_owned(), cd);
            }
            let label = json!({"class_derivations": cds});
            let mut run = Run::new(label.clone(), json!({"id": "p1"}));
            run.target = schema.as_ref();
            let got = run.derive();
            let ok = match &want {
                Some(v) => got.as_ref() == Ok(v),
                None => got.is_err(),
            };
            assert!(
                ok,
                "{label}, target {t:?}: model plans {plan:?} (want {want:?}), engine gave {got:?}"
            );
        }
    }
}

// ── Slot-level pivot: `perform_melt` ────────────────────────────────────────

#[test]
fn engine_melts_as_the_model_says() {
    // `s` has a value, `n` is null, `z` is absent.
    let row = json!({"id": "p1", "s": "S", "n": null});
    let cell = |name: &str| match row.get(name) {
        None => MeltCellObs::Absent,
        Some(serde_json::Value::Null) => MeltCellObs::Null,
        Some(_) => MeltCellObs::Value,
    };
    let schema = target(Some(label_slot(true, RangeKind::None)));
    let cases = [
        (
            json!({"direction": "MELT", "source_slots": ["s", "n", "z"], "id_slots": ["id"]}),
            true,
        ),
        (
            json!({"direction": "MELT", "unmelt_to_class": "Measure", "id_slots": ["id"]}),
            true,
        ),
        (
            json!({"direction": "MELT", "unmelt_to_class": "Measure", "id_slots": ["id"]}),
            false,
        ),
        (json!({"direction": "MELT", "id_slots": ["id", "z"]}), false),
        (json!({"direction": "MELT", "id_slots": ["n"]}), false),
    ];
    for (op, with_target) in cases {
        let obs = MeltObs {
            source_slots: op.get("source_slots").is_some(),
            unmelt_to_class: op.get("unmelt_to_class").is_some(),
            target_schema: with_target,
        };
        let id_slots: Vec<&str> = op["id_slots"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        let melted: Vec<&str> = match melt_slots(obs) {
            MeltSlots::SourceSlots => vec!["s", "n", "z"],
            MeltSlots::TargetClassSlots => vec!["s", "z", "n"],
            MeltSlots::NonIdKeys => row
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .filter(|k| !id_slots.contains(k))
                .collect(),
        };
        let mut base = indexmap::IndexMap::new();
        for id in &id_slots {
            if melt_copies_id(cell(id)) {
                base.insert((*id).to_owned(), Value::from(&row[*id]));
            }
        }
        let want: Vec<Value> = melted
            .iter()
            .filter(|name| melt_keeps(cell(name)))
            .map(|name| {
                let mut rec = base.clone();
                rec.insert("variable".into(), s(name));
                rec.insert("value".into(), Value::from(&row[*name]));
                Value::Map(rec)
            })
            .collect();
        let mut run = Run::new(json!({"pivot_operation": op}), row.clone());
        if with_target {
            run.target = Some(&schema);
        }
        assert_eq!(
            run.derive(),
            Ok(Value::List(want)),
            "{op}, target schema {with_target}"
        );
    }
}

// ── Unit conversion: `perform_unit_conversion` ──────────────────────────────

fn unit_obs() -> UnitObs {
    UnitObs {
        value: CellObs::Value,
        slot_found: true,
        schema_unit: SchemaUnitObs::NoUnit,
        spec_unit: false,
        schema_eq_spec: false,
        structured: false,
        value_is_dict: false,
        value_unit: false,
        value_unit_eq_expected: false,
        magnitude: false,
        numeric: true,
        none_if_non_numeric: false,
        from_eq_to: false,
        target_magnitude_slot: false,
    }
}

#[test]
fn engine_converts_units_as_the_model_says() {
    let o = unit_obs();
    let structured = |v: serde_json::Value| json!({"id": "p1", "f": v});
    // (unit_conversion, populated_from, row, observation, value of a conversion)
    let cases: Vec<(
        serde_json::Value,
        &str,
        serde_json::Value,
        UnitObs,
        Option<Value>,
    )> = vec![
        (
            json!({"source_unit": "m", "target_unit": "cm"}),
            "f",
            json!({"id": "p1"}),
            UnitObs {
                value: CellObs::Missing,
                spec_unit: true,
                ..o
            },
            None,
        ),
        (
            json!({"source_unit": "m", "target_unit": "cm"}),
            "zz",
            json!({"id": "p1", "zz": 1}),
            UnitObs {
                slot_found: false,
                spec_unit: true,
                ..o
            },
            None,
        ),
        (
            json!({"source_unit": "cm", "target_unit": "mm"}),
            "m",
            json!({"id": "p1", "m": 2}),
            UnitObs {
                schema_unit: SchemaUnitObs::UcumCode,
                spec_unit: true,
                ..o
            },
            None,
        ),
        (
            json!({"target_unit": "mm"}),
            "f",
            json!({"id": "p1", "f": 2}),
            o,
            None,
        ),
        (
            json!({"target_unit": "cm"}),
            "m",
            json!({"id": "p1", "m": 2}),
            UnitObs {
                schema_unit: SchemaUnitObs::UcumCode,
                ..o
            },
            Some(Value::Float(200.0)),
        ),
        (
            json!({"source_unit": "m", "target_unit": "m"}),
            "f",
            json!({"id": "p1", "f": 2}),
            UnitObs {
                spec_unit: true,
                from_eq_to: true,
                ..o
            },
            Some(Value::Float(2.0)),
        ),
        (
            json!({"source_unit": "m"}),
            "f",
            json!({"id": "p1", "f": 2}),
            UnitObs {
                spec_unit: true,
                from_eq_to: true,
                ..o
            },
            Some(Value::Float(2.0)),
        ),
        // A spec unit converts in UCUM, which knows the year `a` and month `mo`.
        (
            json!({"source_unit": "a", "target_unit": "mo"}),
            "f",
            json!({"id": "p1", "f": 2}),
            UnitObs {
                spec_unit: true,
                ..o
            },
            Some(Value::Float(24.0)),
        ),
        // A schema `symbol` converts in plain pint, which has.
        (
            json!({"target_unit": "cm"}),
            "inch",
            json!({"id": "p1", "inch": 1}),
            UnitObs {
                schema_unit: SchemaUnitObs::Symbol,
                ..o
            },
            Some(Value::Float(2.54)),
        ),
        (
            json!({"source_unit": "m", "target_unit": "cm"}),
            "f",
            json!({"id": "p1", "f": "abc"}),
            UnitObs {
                spec_unit: true,
                numeric: false,
                ..o
            },
            None,
        ),
        (
            json!({"source_unit": "m", "target_unit": "cm", "none_if_non_numeric": true}),
            "f",
            json!({"id": "p1", "f": "abc"}),
            UnitObs {
                spec_unit: true,
                numeric: false,
                none_if_non_numeric: true,
                ..o
            },
            None,
        ),
        (
            json!({"target_unit": "cm", "source_unit_slot": "unit", "source_magnitude_slot": "mag"}),
            "f",
            structured(json!(5)),
            UnitObs {
                structured: true,
                ..o
            },
            None,
        ),
        (
            json!({"target_unit": "cm", "source_unit_slot": "unit", "source_magnitude_slot": "mag"}),
            "f",
            structured(json!({"mag": 2})),
            UnitObs {
                structured: true,
                value_is_dict: true,
                ..o
            },
            None,
        ),
        (
            json!({"source_unit": "m", "target_unit": "cm", "source_unit_slot": "unit", "source_magnitude_slot": "mag"}),
            "f",
            structured(json!({"mag": 2, "unit": "km"})),
            UnitObs {
                spec_unit: true,
                structured: true,
                value_is_dict: true,
                value_unit: true,
                ..o
            },
            None,
        ),
        (
            json!({"target_unit": "cm", "source_unit_slot": "unit", "source_magnitude_slot": "mag"}),
            "f",
            structured(json!({"unit": "m"})),
            UnitObs {
                structured: true,
                value_is_dict: true,
                value_unit: true,
                ..o
            },
            None,
        ),
        (
            json!({"target_unit": "cm", "source_unit_slot": "unit", "source_magnitude_slot": "mag"}),
            "f",
            structured(json!({"unit": "m", "mag": 2})),
            UnitObs {
                structured: true,
                value_is_dict: true,
                value_unit: true,
                magnitude: true,
                ..o
            },
            Some(Value::Float(200.0)),
        ),
    ];
    for (uc, pf, row, obs, converted) in cases {
        let step = unit_step(obs);
        let label = json!({"populated_from": pf, "unit_conversion": uc});
        let got = Run::new(label.clone(), row).derive();
        let ok = match step {
            UnitStep::Null | UnitStep::NonNumericNull => got == Ok(Value::Null),
            UnitStep::NoSuchSlot => is_err_with(&got, "No such slot"),
            UnitStep::SourceUnitMismatch => is_err_with(&got, "ismatch in source units"),
            UnitStep::NoSourceUnit => is_err_with(&got, "No source unit provided"),
            UnitStep::MissingUnit => is_err_with(&got, "Missing unit in structured value"),
            UnitStep::ValueUnitMismatch => is_err_with(&got, "does not match expected"),
            UnitStep::MissingMagnitude => {
                is_err_with(&got, "Missing magnitude in structured value")
            }
            UnitStep::NotADict | UnitStep::NonNumericError | UnitStep::NoUnitField => got.is_err(),
            UnitStep::Convert {
                structured: false, ..
            } => got.as_ref() == Ok(converted.as_ref().expect("a conversion has a value")),
            UnitStep::Convert {
                structured: true, ..
            } => unreachable!("not exercised here"),
        };
        assert!(ok, "{label}: model says {step:?}, engine gave {got:?}");
    }
    // The source of the unit a conversion uses.
    assert!(matches!(
        unit_step(UnitObs {
            schema_unit: SchemaUnitObs::UcumCode,
            ..o
        }),
        UnitStep::Convert {
            from: UnitSource::Schema,
            system: UnitSys::Ucum,
            ..
        }
    ));
}

// ── Error texts of the paths above ──────────────────────────────────────────

// PARITY: `f"Unknown syntax: {syntax}"` and PyYAML's reading of a non-string.
#[test]
fn cardinality_errors_read_as_upstream() {
    let derive = |strg: serde_json::Value, v: serde_json::Value| {
        Run::new(
            json!({"populated_from": "v", "stringification": strg}),
            json!({"id": "p1", "v": v}),
        )
        .derive()
    };
    let got = derive(json!({"syntax": "TURTLE", "reversed": true}), json!("x"));
    assert!(is_err_with(&got, "Unknown syntax: TURTLE"), "{got:?}");
    let got = derive(
        json!({"syntax": "YAML", "reversed": true}),
        json!({"k": "v"}),
    );
    assert!(
        is_err_with(&got, "'dict' object has no attribute 'read'"),
        "{got:?}"
    );
}
