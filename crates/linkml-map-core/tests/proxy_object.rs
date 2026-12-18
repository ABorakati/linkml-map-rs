//! Expressions over indexed input see upstream's `ProxyObject`s.
//!
//! Upstream indexes single-object input (`ObjectTransformer.index`), and `Bindings` then binds
//! each slot of a row through `linkml_runtime.index.object_index.ProxyObject`: a reference or an
//! inlined object is a proxy, which follows references on attribute access, raises `ValueError`
//! for a name that is no slot, is equal only to itself and prints as `ProxyFor: {...}`. The
//! expected values were checked against upstream v0.6.0 (`map-data` over the same input; see
//! the corpus cases `3338d7f2708a`, `3c6981516ca9`, `efcaf7d0cc52` and `9bcfde5d19ed`).

use linkml_map_core::datamodel::TransformationSpecification;
use linkml_map_core::engine::ObjectTransformer;
use linkml_map_core::error::Error;
use linkml_map_core::schema::{
    ClassDef, InMemorySchema, InMemorySchemaBuilder, RangeKind, SlotDef,
};
use linkml_map_core::value::Value;

fn class(name: &str, tree_root: bool) -> ClassDef {
    ClassDef {
        name: name.into(),
        tree_root,
        is_a: None,
        mixins: vec![],
    }
}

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

fn identifier() -> SlotDef {
    SlotDef {
        identifier: true,
        ..string("id")
    }
}

fn many(def: SlotDef, inlined: bool) -> SlotDef {
    SlotDef {
        multivalued: true,
        inlined,
        ..def
    }
}

/// Corpus case `3338d7f2708a`'s schema: `Person.boss`, `Person.friends` and `Person.org` are
/// references; the container inlines the people and the organisations.
fn schema() -> InMemorySchema {
    let person = || RangeKind::Class("Person".into());
    InMemorySchemaBuilder::new()
        .add_class(class("Org", false))
        .add_slot("Org", identifier())
        .add_slot("Org", string("label"))
        .add_class(class("Person", false))
        .add_slot("Person", identifier())
        .add_slot("Person", string("name"))
        .add_slot("Person", string("label"))
        .add_slot("Person", slot("boss", person()))
        .add_slot("Person", many(slot("friends", person()), false))
        .add_slot("Person", slot("org", RangeKind::Class("Org".into())))
        .add_class(class("Container", true))
        .add_slot("Container", many(slot("persons", person()), true))
        .add_slot(
            "Container",
            many(slot("orgs", RangeKind::Class("Org".into())), true),
        )
        .build()
}

fn container() -> Value {
    Value::from(&serde_json::json!({
        "persons": [
            {"id": "A", "name": "ann", "label": "LA", "boss": "B", "org": "O1", "friends": ["B", "C"]},
            {"id": "B", "name": "bob", "label": "LB", "boss": "C", "org": "O1"},
            {"id": "C", "name": "cy", "label": "LC", "boss": "A", "friends": ["A"]},
        ],
        "orgs": [{"id": "O1", "label": "OrgOne"}],
    }))
}

/// Map the container with `Agent.x` derived from `expr`; the value of `x` for each person.
fn derive_x(expr: &str, unrestricted: bool) -> Result<Vec<Value>, Error> {
    let spec: TransformationSpecification = serde_json::from_value(serde_json::json!({
        "class_derivations": [
            {
                "name": "Container",
                "populated_from": "Container",
                "slot_derivations": {"persons": {"name": "persons", "populated_from": "persons"}},
            },
            {
                "name": "Agent",
                "populated_from": "Person",
                "slot_derivations": {
                    "id": {"name": "id", "populated_from": "id"},
                    "x": {"name": "x", "expr": expr},
                },
            },
        ],
    }))
    .expect("spec");
    let schema = schema();
    let engine =
        ObjectTransformer::new(spec, Some(&schema), None).with_unrestricted_eval(unrestricted);
    let out = engine.map_container(&container(), Some("Container"))?;
    let Value::Map(out) = out else {
        panic!("expected a map, got {out:?}")
    };
    let Some(Value::List(persons)) = out.get("persons") else {
        panic!("expected persons, got {out:?}")
    };
    Ok(persons
        .iter()
        .map(|p| match p {
            Value::Map(m) => m.get("x").cloned().unwrap_or(Value::Null),
            other => panic!("expected a person, got {other:?}"),
        })
        .collect())
}

fn xs(expr: &str) -> Vec<Value> {
    derive_x(expr, false).unwrap_or_else(|e| panic!("{expr}: {e}"))
}

fn err(expr: &str) -> String {
    derive_x(expr, false)
        .expect_err("expected an error")
        .to_string()
}

fn bools(b: [bool; 3]) -> Vec<Value> {
    b.into_iter().map(Value::Bool).collect()
}

fn strs(s: [&str; 3]) -> Vec<Value> {
    s.into_iter().map(|s| Value::Str(s.into())).collect()
}

// Corpus case 3338d7f2708a.
#[test]
fn attribute_that_is_no_slot_raises_value_error() {
    let e = err("{boss.zzz}");
    assert!(
        e.contains(
            "No such slot zzz as an attribute of Person ancestors or as a slot definition in the \
             schema"
        ),
        "{e}"
    );
}

// Corpus case 3c6981516ca9.
#[test]
fn a_reference_is_equal_only_to_itself() {
    assert_eq!(xs("{boss} == \"B\""), bools([false; 3]));
    assert_eq!(xs("{boss} != 'B'"), bools([true; 3]));
    assert_eq!(xs("{boss} == {boss}"), bools([true; 3]));
    assert_eq!(xs("{boss.boss.boss} == {boss}"), bools([false; 3]));
    // Binding `friends` clears the proxy cache, so its proxy of B is another object.
    assert_eq!(xs("{boss} in {friends}")[0], Value::Bool(false));
}

// Corpus case efcaf7d0cc52.
#[test]
fn str_of_a_reference_is_proxy_for() {
    assert_eq!(
        xs("str({boss})"),
        strs([
            "ProxyFor: {'id': 'B', 'name': 'bob', 'label': 'LB', 'boss': 'C', 'org': 'O1'}",
            "ProxyFor: {'id': 'C', 'name': 'cy', 'label': 'LC', 'boss': 'A', 'friends': ['A']}",
            "ProxyFor: {'id': 'A', 'name': 'ann', 'label': 'LA', 'boss': 'B', 'org': 'O1', \
             'friends': ['B', 'C']}",
        ])
    );
    assert_eq!(
        xs("str({org})")[0],
        Value::Str("ProxyFor: {'id': 'O1', 'label': 'OrgOne'}".into())
    );
}

// Corpus case 9bcfde5d19ed: upstream keeps the proxy in the target object; its JSON writer
// refuses it (see `linkml-map-io`).
#[test]
fn a_bare_reference_stays_a_proxy() {
    let got = xs("{boss}");
    let first = got
        .iter()
        .map(|v| match v {
            Value::Proxy(p) => p.getattr("id").expect("id"),
            other => panic!("expected a proxy, got {other:?}"),
        })
        .collect::<Vec<_>>();
    assert_eq!(first, strs(["B", "C", "A"]));
}

#[test]
fn a_proxy_is_truthy_and_has_no_len() {
    assert_eq!(xs("not {boss}"), bools([false; 3]));
    assert_eq!(xs("{boss} is None"), bools([false; 3]));
    let e = err("len({boss})");
    assert!(
        e.contains("object of type 'ProxyObject' has no len()"),
        "{e}"
    );
    let e = err("int({boss})");
    assert!(
        e.contains(
            "int() argument must be a string, a bytes-like object or a real number, not \
             'ProxyObject'"
        ),
        "{e}"
    );
}

#[test]
fn references_are_followed_to_any_depth() {
    assert_eq!(xs("{boss.boss.name}"), strs(["cy", "ann", "bob"]));
    assert_eq!(xs("{boss}.label"), strs(["LB", "LC", "LA"]));
    assert_eq!(
        xs("{boss.org.label}"),
        vec![
            Value::Str("OrgOne".into()),
            Value::Null,
            Value::Str("OrgOne".into())
        ]
    );
    assert_eq!(xs("len({boss.persons__inverse})"), vec![Value::Int(1); 3]);
}

// PARITY: `Bindings.__getitem__` blesses the subset `{id: ...}` of the row, which the proxy cache
// then returns for that person: `.name` of the stub is None.
#[test]
fn binding_an_identifier_caches_a_stub() {
    assert_eq!(xs("[{boss}, {id}][0].boss.boss.name"), vec![Value::Null; 3]);
    assert_eq!(
        xs("[{boss}, {name}][0].boss.boss.name"),
        strs(["ann", "bob", "cy"])
    );
}

#[test]
fn src_of_a_statement_block_is_the_row_proxy() {
    let got = derive_x("target = str(src)", true).unwrap();
    assert_eq!(
        got[1],
        Value::Str(
            "ProxyFor: {'id': 'B', 'name': 'bob', 'label': 'LB', 'boss': 'C', 'org': 'O1'}".into()
        )
    );
    let got = derive_x("target = src.boss.boss.name", true).unwrap();
    assert_eq!(got, strs(["cy", "ann", "bob"]));
    let got = derive_x("target = src.boss is src.boss", true).unwrap();
    assert_eq!(got, bools([true; 3]));
}

/// Upstream's `ProxyObject.__setattr__` writes through to the shadowed object, and a reference
/// is blessed from the index's own object (`_source_object_cache`), so a statement block that
/// assigns to a referenced object's slot mutates the index: later slots and later rows read the
/// new value. Upstream v0.6.0 over this container (corpus case `3338d7f2708a`'s data) gives
/// `OrgOne!`, `OrgOne!!` and `None` (C has no `org`, so `src.org.label` is an `AttributeError`
/// that asteval swallows).
#[test]
fn assigning_through_a_reference_mutates_the_index() {
    let got = derive_x(
        "src.org.label = src.org.label + '!'\ntarget = src.org.label",
        true,
    )
    .unwrap();
    assert_eq!(
        got,
        vec![
            Value::Str("OrgOne!".into()),
            Value::Str("OrgOne!!".into()),
            Value::Null
        ]
    );
}

/// The assignment is seen by the rest of the block, and nothing persists to the next slot or
/// row for the row's own slots: `dynamic_object` builds a fresh object for every evaluation.
#[test]
fn assigning_to_the_row_is_local_to_the_block() {
    let got = derive_x("src.name = 'zz'\ntarget = src.name", true).unwrap();
    assert_eq!(got, strs(["zz", "zz", "zz"]));
}

/// Map the container (unrestricted) with `Agent` deriving `id` and `slots`; the people as JSON,
/// without their null slots.
fn people(slots: serde_json::Value) -> serde_json::Value {
    let mut derivations = serde_json::json!({"id": {"name": "id", "populated_from": "id"}});
    for (k, v) in slots.as_object().expect("slots") {
        let mut v = v.clone();
        v["name"] = serde_json::json!(k);
        derivations[k] = v;
    }
    let spec: TransformationSpecification = serde_json::from_value(serde_json::json!({
        "class_derivations": [
            {
                "name": "Container",
                "populated_from": "Container",
                "slot_derivations": {"persons": {"name": "persons", "populated_from": "persons"}},
            },
            {"name": "Agent", "populated_from": "Person", "slot_derivations": derivations},
        ],
    }))
    .expect("spec");
    let schema = schema();
    let engine = ObjectTransformer::new(spec, Some(&schema), None).with_unrestricted_eval(true);
    let out = engine
        .map_container(&container(), Some("Container"))
        .expect("map");
    let mut persons = serde_json::to_value(&out).expect("json")["persons"].clone();
    // The dumper leaves out a null slot.
    for p in persons.as_array_mut().expect("persons") {
        p.as_object_mut()
            .expect("person")
            .retain(|_, v| !v.is_null());
    }
    persons
}

/// Every later read of the object sees the assignment: a statement block, a restricted
/// expression and a dotted `populated_from` (`_perform_fk_resolution` reads
/// `_source_object_cache`), in the same row and in later rows. The row's own slots do not: each
/// row is a fresh `dynamic_object` of the input. Upstream v0.6.0 (`map-data
/// --unrestricted-eval`) gives exactly these.
#[test]
fn an_assignment_to_an_indexed_object_is_seen_by_every_later_read() {
    use serde_json::json;
    let bump = "src.org.label = src.org.label + '!'\ntarget = src.org.label";
    assert_eq!(
        people(json!({
            "x": {"expr": bump},
            "y": {"populated_from": "org.label"},
            "z": {"expr": "{org.label}"},
            "w": {"expr": "target = src.org.label"},
        })),
        json!([
            {"id": "A", "x": "OrgOne!", "y": "OrgOne!", "z": "OrgOne!", "w": "OrgOne!"},
            {"id": "B", "x": "OrgOne!!", "y": "OrgOne!!", "z": "OrgOne!!", "w": "OrgOne!!"},
            {"id": "C"},
        ])
    );
    // Each row renames its boss; its own `name` is the input's.
    assert_eq!(
        people(json!({
            "x": {"expr": "src.boss.name = 'Z' + src.name\ntarget = src.boss.name"},
            "y": {"expr": "{boss.name}"},
            "n": {"expr": "{name}"},
            "b2": {"populated_from": "boss.name"},
        })),
        json!([
            {"id": "A", "x": "Zann", "y": "Zann", "n": "ann", "b2": "Zann"},
            {"id": "B", "x": "Zbob", "y": "Zbob", "n": "bob", "b2": "Zbob"},
            {"id": "C", "x": "Zcy", "y": "Zcy", "n": "cy", "b2": "Zcy"},
        ])
    );
    // Through a variable, to a slot the object did not have, and to None.
    assert_eq!(
        people(json!({
            "x": {"expr": "o = src.org\no.label = 'L' + src.id\ntarget = 1"},
            "y": {"expr": "{org.label}"},
            "c": {"expr": "src.org.newslot = 1\ntarget = 2"},
        })),
        json!([
            {"id": "A", "x": 1, "y": "LA", "c": 2},
            {"id": "B", "x": 1, "y": "LB", "c": 2},
            {"id": "C"},
        ])
    );
    assert_eq!(
        people(json!({
            "x": {"expr": "src.org.label = None\ntarget = 1"},
            "y": {"expr": "{org.label}"},
            "z": {"expr": "target = src.org.label"},
        })),
        json!([{"id": "A", "x": 1}, {"id": "B", "x": 1}, {"id": "C"}])
    );
    // Two references deep: the row's own `label` is still the input's.
    assert_eq!(
        people(json!({
            "x": {"expr": "src.boss.boss.label = src.id\ntarget = src.boss.boss.label"},
            "y": {"expr": "target = src.label"},
        })),
        json!([
            {"id": "A", "x": "A", "y": "LA"},
            {"id": "B", "x": "B", "y": "LB"},
            {"id": "C", "x": "C", "y": "LC"},
        ])
    );
}
