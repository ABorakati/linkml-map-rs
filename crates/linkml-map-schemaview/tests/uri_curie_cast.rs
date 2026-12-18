//! Where upstream turns a CURIE into a URI and back.
//!
//! Upstream `ObjectTransformer.map_object` casts a type-ranged value to a `uri`
//! target with `expand_curie` and to a `curie` target with `compress_uri`, in
//! its type branch, which `_map_value_by_range` reaches only on the full
//! post-processing pipeline of a source class slot. So a `value` / `expr`, a
//! hidden slot and a `uriorcurie` range are never rewritten, and a value the
//! converter cannot expand or compress becomes `None`. The converter holds the
//! source schema's prefixes and the specification's `prefixes`. The shared
//! model states this as `spec_cast_step` (`linkml-map-verified`, `model.rs`).

use linkml_map_core::{
    datamodel::{TransformationSpecification, normalise_spec_json},
    engine::ObjectTransformer,
    value::Value,
};
use linkml_map_schemaview::SchemaViewProvider;

const SCHEMA: &str = r"
id: http://x/s
name: s
prefixes:
  ex: http://example.org/
  linkml: https://w3id.org/linkml/
imports: [linkml:types]
default_range: string
classes:
  Person:
    tree_root: true
    attributes:
      id: {identifier: true}
      name: {}
      full: {}
      plain: {}
      spc: {}
      spfull: {}
      num: {range: integer}
      many: {multivalued: true}
";

fn spec(slots: &str) -> TransformationSpecification {
    let yaml = format!(
        "prefixes:\n  sp: http://spec.org/\nclass_derivations:\n  Agent:\n    populated_from: Person\n    slot_derivations:\n      id: {{}}\n{slots}"
    );
    let mut obj: serde_json::Value = serde_yaml::from_str(&yaml).unwrap();
    normalise_spec_json(&mut obj);
    serde_json::from_value(obj).unwrap()
}

fn row() -> Value {
    let s = |v: &str| Value::Str(v.into());
    Value::Map(
        [
            ("id", s("p1")),
            ("name", s("ex:foo")),
            ("full", s("http://example.org/foo")),
            ("plain", s("plain")),
            ("spc", s("sp:x")),
            ("spfull", s("http://spec.org/y")),
            ("num", Value::Int(3)),
            ("many", Value::List(vec![s("ex:a"), s("ex:b")])),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect(),
    )
}

fn map(slots: &str) -> Result<Value, String> {
    let schema = SchemaViewProvider::from_yaml_str(SCHEMA).unwrap();
    ObjectTransformer::new(spec(slots), Some(&schema), None)
        .map_object(&row(), Some("Person"))
        .map_err(|e| e.to_string())
}

fn get(v: &Value, key: &str) -> Value {
    match v {
        Value::Map(m) => m.get(key).cloned().unwrap_or(Value::Null),
        other => panic!("expected a map, got {other:?}"),
    }
}

fn s(v: &str) -> Value {
    Value::Str(v.into())
}

#[test]
fn uri_and_curie_ranges_cast_a_source_slot() {
    let out = map("      a1: {populated_from: name, range: uri}
      a4: {populated_from: spc, range: uri}
      c1: {populated_from: full, range: curie}
      c3: {populated_from: spfull, range: curie}
      m1: {populated_from: many, range: uri}
")
    .unwrap();
    assert_eq!(get(&out, "a1"), s("http://example.org/foo"));
    // The specification's prefixes are in upstream's converter too.
    assert_eq!(get(&out, "a4"), s("http://spec.org/x"));
    assert_eq!(get(&out, "c1"), s("ex:foo"));
    assert_eq!(get(&out, "c3"), s("sp:y"));
    assert_eq!(
        get(&out, "m1"),
        Value::List(vec![s("http://example.org/a"), s("http://example.org/b")])
    );
}

// PARITY: `Converter.expand` / `Converter.compress` return `None` for a value
// they cannot rewrite, and `map_object` returns that `None`.
#[test]
fn a_value_the_converter_cannot_rewrite_is_none() {
    let out = map("      a2: {populated_from: full, range: uri}
      c2: {populated_from: plain, range: curie}
      n1: {populated_from: num, range: curie}
")
    .unwrap();
    assert_eq!(get(&out, "a2"), Value::Null);
    assert_eq!(get(&out, "c2"), Value::Null);
    assert_eq!(get(&out, "n1"), Value::Null);
}

// PARITY: only the type branch of `map_object` casts, and only to exactly `uri`
// or `curie`: a `value`, an `expr`, a hidden slot and `uriorcurie` keep the CURIE.
#[test]
fn value_expr_hidden_and_uriorcurie_are_not_cast() {
    let out = map("      h1: {populated_from: name, range: uri, hide: true}
      h2: {expr: \"slot('h1')\"}
      e1: {expr: \"'ex:foo'\", range: uri}
      v1: {value: 'ex:foo', range: uri}
      o1: {populated_from: name, range: uriorcurie}
")
    .unwrap();
    assert_eq!(get(&out, "h2"), s("ex:foo"));
    assert_eq!(get(&out, "e1"), s("ex:foo"));
    assert_eq!(get(&out, "v1"), s("ex:foo"));
    assert_eq!(get(&out, "o1"), s("ex:foo"));
}

// PARITY: `Converter.expand` partitions its argument on `:`, so a string
// without one and a non-string both raise.
#[test]
fn expanding_a_non_curie_raises() {
    let err = map("      x: {populated_from: plain, range: uri}\n").unwrap_err();
    assert!(
        err.contains("plain does not appear to be a CURIE - missing a delimiter"),
        "{err}"
    );
    let err = map("      x: {populated_from: num, range: uri}\n").unwrap_err();
    assert!(
        err.contains("'int' object has no attribute 'partition'"),
        "{err}"
    );
}

const CURI_MAP_SCHEMA: &str = r"
id: http://x/s
name: s
prefixes:
  ex: http://example.org/
  linkml: https://w3id.org/linkml/
imports: [linkml:types]
default_curi_maps: [semweb_context]
default_range: string
classes:
  Person:
    tree_root: true
    attributes:
      id: {identifier: true}
      name: {}
      full: {}
      plain: {}
      spc: {}
      spfull: {}
      num: {range: integer}
      many: {multivalued: true}
";

fn map_with(schema: &str, slots: &str, row: Value) -> Value {
    let schema = SchemaViewProvider::from_yaml_str(schema).unwrap();
    ObjectTransformer::new(spec(slots), Some(&schema), None)
        .map_object(&row, Some("Person"))
        .unwrap()
}

// PARITY: transformer.py::Transformer.curie_converter adds only the source
// schema's own `prefixes` and the specification's, so `xsd:` (from the
// `linkml:types` import) and `rdf:` / `foaf:` (from `default_curi_maps`) are
// unknown to it (upstream v0.6.0 maps all three to `None`).
#[test]
fn imported_and_curi_map_prefixes_are_not_in_the_converter() {
    let row = Value::Map(
        [
            ("id", s("p1")),
            ("name", s("xsd:string")),
            ("full", s("rdf:type")),
            ("plain", s("foaf:Person")),
            ("spc", s("http://www.w3.org/2001/XMLSchema#string")),
            ("spfull", s("http://example.org/")),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect(),
    );
    let out = map_with(
        CURI_MAP_SCHEMA,
        "      x1: {populated_from: name, range: uri}
      x2: {populated_from: full, range: uri}
      x3: {populated_from: plain, range: uri}
      c1: {populated_from: spc, range: curie}
      c2: {populated_from: spfull, range: curie}
",
        row,
    );
    assert_eq!(get(&out, "x1"), Value::Null);
    assert_eq!(get(&out, "x2"), Value::Null);
    assert_eq!(get(&out, "x3"), Value::Null);
    assert_eq!(get(&out, "c1"), Value::Null);
    // The URI prefix itself compresses to an empty local part.
    assert_eq!(get(&out, "c2"), s("ex:"));
}

// The schema's own prefixes still come from a `source_schema_patches` block
// (upstream's `apply_schema_patch` sets them on `schemaview.schema`).
#[test]
fn patched_prefixes_are_in_the_converter() {
    let patch = serde_json::json!({
        "prefixes": { "pp": { "prefix_reference": "http://patched.org/" } }
    });
    let schema =
        SchemaViewProvider::from_yaml_str_with_patch(CURI_MAP_SCHEMA, Some(&patch)).unwrap();
    let out = ObjectTransformer::new(
        spec("      x1: {populated_from: name, range: uri}\n"),
        Some(&schema),
        None,
    )
    .map_object(
        &Value::Map(
            [("id", s("p1")), ("name", s("pp:z"))]
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v))
                .collect(),
        ),
        Some("Person"),
    )
    .unwrap();
    assert_eq!(get(&out, "x1"), s("http://patched.org/z"));
}

fn map_spec_yaml(spec_yaml: &str, row: Value) -> Value {
    let mut obj: serde_json::Value = serde_yaml::from_str(spec_yaml).unwrap();
    normalise_spec_json(&mut obj);
    let spec: TransformationSpecification = serde_json::from_value(obj).unwrap();
    let schema = SchemaViewProvider::from_yaml_str(SCHEMA).unwrap();
    ObjectTransformer::new(spec, Some(&schema), None)
        .map_object(&row, Some("Person"))
        .unwrap()
}

fn spec_prefix_row() -> Value {
    Value::Map(
        [
            ("id", s("p1")),
            ("name", s("other:y")),
            ("spc", s("http://spec.org/")),
            ("spfull", s("http://spec.org/zz")),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect(),
    )
}

// PARITY: `curies.Converter.compress` compresses a URI equal to a prefix's URI
// to `prefix:`, for the specification's prefixes as for the schema's.
#[test]
fn a_spec_prefix_uri_itself_compresses_to_an_empty_local_part() {
    let out = map_spec_yaml(
        "prefixes:\n  sp: http://spec.org/\nclass_derivations:\n  Agent:\n    populated_from: Person\n    slot_derivations:\n      c1: {populated_from: spc, range: curie}\n",
        spec_prefix_row(),
    );
    assert_eq!(get(&out, "c1"), s("sp:"));
}

// PARITY: the converter reads each specification prefix's `KeyVal.key`, which an
// explicit `key` overrides (upstream compresses to and expands `other:`).
#[test]
fn an_explicit_key_names_the_spec_prefix() {
    let out = map_spec_yaml(
        "prefixes:\n  sp: {key: other, value: http://spec.org/}\nclass_derivations:\n  Agent:\n    populated_from: Person\n    slot_derivations:\n      c1: {populated_from: spfull, range: curie}\n      u1: {populated_from: name, range: uri}\n",
        spec_prefix_row(),
    );
    assert_eq!(get(&out, "c1"), s("other:zz"));
    assert_eq!(get(&out, "u1"), s("http://spec.org/y"));
}

// PARITY: `Transformer.curie_converter` adds the source schema's own prefixes
// and then the specification's to one `curies.Converter`, whose `add_prefix`
// refuses a prefix (or URI prefix) the schema already declared.
#[test]
fn a_spec_prefix_overlapping_the_schema_raises_on_the_first_cast() {
    let mut obj: serde_json::Value = serde_yaml::from_str(
        "prefixes:\n  ex: http://other.org/\nclass_derivations:\n  Agent:\n    populated_from: Person\n    slot_derivations:\n      u1: {populated_from: name, range: uri}\n",
    )
    .unwrap();
    normalise_spec_json(&mut obj);
    let spec: TransformationSpecification = serde_json::from_value(obj).unwrap();
    let schema = SchemaViewProvider::from_yaml_str(SCHEMA).unwrap();
    let err = ObjectTransformer::new(spec, Some(&schema), None)
        .map_object(&row(), Some("Person"))
        .unwrap_err()
        .cause_line();
    assert!(
        err.contains("ValueError: failed to add ex because of overlaps")
            && err.contains("- primary prefix (ex) match to primary prefix for ex"),
        "{err}"
    );
}
