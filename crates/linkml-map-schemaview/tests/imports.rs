//! Local `imports` load the way upstream's `SchemaView` loads them.
//!
//! PARITY: linkml_runtime `utils/schemaview.py` (`imports_closure` L480-589,
//! `_load_closure_import` L449-478, `load_import` L346-389, `_get_dict` L419-448,
//! `all_slots` L714-731, `slot_name_mappings` L815-822, `namespaces` L610-625). The fixtures are
//! `tests/data/imports/`; every expected value below is what the frozen upstream answers for
//! them (`SchemaView(path)`, then `imports_closure()`, `all_classes()`,
//! `class_induced_slots(c)`, `slot_name_mappings()`, `expand_curie(c)`, and for the patch cases
//! `linkml_map.utils.schema_patch.apply_schema_patch` first).

use std::path::PathBuf;

use linkml_map_core::schema::{RangeKind, SchemaProvider};
use linkml_map_schemaview::{ImportError, SchemaViewProvider};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("tests/data/imports/{name}.yaml"))
}

fn load(name: &str) -> SchemaViewProvider {
    SchemaViewProvider::load_from_path(&fixture(name)).unwrap_or_else(|e| panic!("{name}: {e:#}"))
}

fn load_err(name: &str, patch: Option<serde_json::Value>) -> String {
    let err = match SchemaViewProvider::load_from_path_with_patch(&fixture(name), patch.as_ref()) {
        Ok(_) => panic!("{name}: loaded, but upstream raises"),
        Err(e) => e,
    };
    assert!(
        err.downcast_ref::<ImportError>().is_some(),
        "{name}: not an import error: {err:#}"
    );
    err.to_string()
}

/// The induced slots of `class` as (name, range), sorted by name: the backend keeps a class's
/// attributes in a hash map, so their order is not upstream's (nor this test's concern).
fn slots(p: &SchemaViewProvider, class: &str) -> Vec<(String, RangeKind)> {
    let mut slots: Vec<(String, RangeKind)> = p
        .induced_slots(class)
        .unwrap_or_else(|e| panic!("{class}: {e}"))
        .into_iter()
        .map(|s| (s.name, s.range))
        .collect();
    slots.sort_by(|a, b| a.0.cmp(&b.0));
    slots
}

fn ty(name: &str) -> RangeKind {
    RangeKind::Type(name.to_owned())
}

/// Closure `['linkml:types', 'common', 'sub/b', 'sub/a', 'main']`.
#[test]
fn imported_classes_slots_enums_and_types_are_found() {
    let p = load("main");
    assert_eq!(
        slots(&p, "Person"),
        [
            ("color".into(), RangeKind::Enum("Color".into())),
            ("home".into(), RangeKind::Class("Address".into())),
            ("id".into(), ty("string")),
            ("size".into(), ty("mytype")),
        ]
    );
    // An imported class takes the root schema's `default_range`, not its own schema's.
    assert_eq!(
        slots(&p, "Address"),
        [
            ("street".into(), ty("string")),
            ("x y".into(), ty("string")),
            ("zip".into(), ty("integer")),
        ]
    );
    assert_eq!(slots(&p, "AClass"), [("a1".into(), ty("string"))]);
    assert_eq!(slots(&p, "BClass"), [("b1".into(), ty("string"))]);
    assert!(p.has_enum("Color"));
    assert!(p.has_type("mytype"));
    assert_eq!(
        p.get_enum("Color").unwrap().permissible_values[0].text,
        "red"
    );
    // `induced_slot(c_slot)` with no class: the imported top-level definition.
    assert_eq!(p.classless_slot_multivalued("c_slot"), Some(Some(true)));
    assert!(p.has_slot_definition("c_slot"));
}

/// `_get_dict`: a later schema's class replaces an earlier one's whole, keeping its position.
#[test]
fn later_schemas_override_earlier_ones_in_closure_order() {
    let p = load("main");
    assert_eq!(
        p.all_class_names(),
        [
            "Address", "Shared", "Dup", "Holder", "BClass", "AClass", "Person"
        ]
    );
    // the root is last
    assert_eq!(slots(&p, "Shared"), [("from_main".into(), ty("string"))]);
    // `sub/b` comes after `common`
    assert_eq!(slots(&p, "Dup"), [("from_b".into(), ty("string"))]);
}

/// `all_slots()` is `['c_slot', 'm_slot', 'p q', 'street', 'x y', 'zip', 'from_main', 'from_b',
/// 'p_q', 'b1', 'a1', 'id', 'color', 'size', 'home']`: the root's top-level `p q` comes before
/// the imported attribute `p_q`, which therefore owns `underscore` name `p_q`.
#[test]
fn slot_name_mappings_follow_all_slots_over_the_closure() {
    let p = load("main");
    assert_eq!(p.slot_name_mapping("p_q").as_deref(), Some("p_q"));
    assert_eq!(p.slot_name_mapping("x_y").as_deref(), Some("x y"));
    assert_eq!(p.slot_name_mapping("m_slot").as_deref(), Some("m_slot"));
}

/// `namespaces()`: every schema's prefixes, in load order (`main`, `sub/a`, `sub/b`, `common`,
/// `linkml:types`), each replacing an earlier binding, so `common`'s `ex` and `types.yaml`'s
/// `schema` replace the root's.
#[test]
fn imported_prefixes_expand_and_replace_the_roots() {
    let p = load("main");
    for (curie, uri) in [
        ("cm:red", "https://example.org/cm/red"),
        ("ex:x", "https://example.org/common/x"),
        ("schema:x", "http://schema.org/x"),
        ("xsd:x", "http://www.w3.org/2001/XMLSchema#x"),
        ("linkml:x", "https://w3id.org/linkml/x"),
    ] {
        assert_eq!(
            p.schema_expand_curie(curie).as_deref(),
            Some(uri),
            "{curie}"
        );
    }
    // `Transformer.curie_converter` still sees the root schema's own prefixes only.
    assert_eq!(
        p.expand_curie("ex:x").as_deref(),
        Some("https://example.org/root/x")
    );
    assert_eq!(p.expand_curie("cm:x"), None);
}

/// `load_import` appends `.yaml` to whatever the import says.
#[test]
fn an_import_with_a_yaml_extension_is_not_found() {
    let msg = load_err("extension", None);
    let want = format!(
        "[Errno 2] No such file or directory: '{}'",
        fixture("common.yaml").display()
    );
    assert_eq!(msg, want);
}

#[test]
fn a_missing_import_raises_file_not_found() {
    let msg = load_err("missing", None);
    assert_eq!(
        msg,
        format!(
            "[Errno 2] No such file or directory: '{}'",
            fixture("not_there").display()
        )
    );
}

/// `map_import` expands a CURIE import through `namespaces()`, which knows no `nope`.
#[test]
fn an_import_with_an_unknown_prefix_raises() {
    assert_eq!(
        load_err("unknown_prefix", None),
        "Unknown CURIE prefix: nope"
    );
}

/// `cycle` imports `cycle_a`, which imports `cycle_b`, which imports both back. The walk stops
/// at visited keys, but the closure is `['cycle_a', 'cycle', 'cycle_b']`: the root is no longer
/// last, and `cycle_b`'s `X` wins.
#[test]
fn an_import_cycle_back_to_the_root_ends_with_the_last_importer() {
    let p = load("cycle");
    assert_eq!(p.all_class_names(), ["X"]);
    assert_eq!(slots(&p, "X"), [("from_cycle_b".into(), RangeKind::None)]);
}

/// `sub/inner` imports `loc:lib` with `loc: schemas/`. A key `map_import` changes is loaded
/// relative to the origin schema, so this is `schemas/lib.yaml` beside `curie.yaml`, not under
/// `sub/`. Closure `['loc:lib', 'sub/inner', 'curie']`.
#[test]
fn a_curie_import_expands_and_resolves_against_the_origin_schema() {
    let p = load("curie");
    assert_eq!(p.all_class_names(), ["Lib", "Root"]);
}

/// `apply_schema_patch` adds a class it does not find to the root schema, which then replaces
/// the imported class of that name whole.
#[test]
fn a_patch_to_an_imported_class_replaces_it() {
    let patch = serde_json::json!({
        "classes": {"Address": {"attributes": {"extra": {"range": "integer"}}}}
    });
    let p = SchemaViewProvider::load_from_path_with_patch(&fixture("main"), Some(&patch)).unwrap();
    assert_eq!(
        p.all_class_names(),
        [
            "Address", "Shared", "Dup", "Holder", "BClass", "AClass", "Person"
        ]
    );
    assert_eq!(slots(&p, "Address"), [("extra".into(), ty("integer"))]);
    // `all_slots`: 'c_slot', 'm_slot', 'p q', 'extra', 'from_main', ...
    assert_eq!(p.slot_name_mapping("x_y"), None);
    assert_eq!(p.slot_name_mapping("extra").as_deref(), Some("extra"));
}

/// The patch is applied before the closure is first read, so a patched import is loaded:
/// closure `['cycle_a', 'cycle', 'cycle_b', 'schemas/lib']`.
#[test]
fn a_patched_import_is_loaded() {
    let patch = serde_json::json!({"imports": ["schemas/lib"]});
    let p =
        SchemaViewProvider::load_from_path_with_patch(&fixture("cycle_a"), Some(&patch)).unwrap();
    assert_eq!(p.all_class_names(), ["X", "Lib"]);
    let msg = load_err("cycle_a", Some(serde_json::json!({"imports": ["absent"]})));
    assert!(msg.ends_with("absent.yaml'"), "{msg}");
}

/// The closure starts from the root's name *now*, but `schema_map` is keyed by the name it was
/// loaded with: a patched `name` is loaded as a file of that name, and the root's own elements
/// drop out of the closure (its header stays: `default_range`, `id`).
#[test]
fn a_patched_name_is_loaded_as_an_import() {
    let patch = serde_json::json!({"name": "common"});
    let p = SchemaViewProvider::load_from_path_with_patch(&fixture("main"), Some(&patch)).unwrap();
    assert_eq!(p.all_class_names(), ["Address", "Shared", "Dup", "Holder"]);
    assert_eq!(p.schema_id().as_deref(), Some("https://example.org/main"));
    assert_eq!(
        slots(&p, "Address"),
        [
            ("street".into(), ty("string")),
            ("x y".into(), ty("string")),
            ("zip".into(), ty("integer")),
        ]
    );
    let msg = load_err("main", Some(serde_json::json!({"name": "renamed"})));
    assert!(msg.ends_with("/renamed.yaml'"), "{msg}");
}
