//! Loading several transformation specification files as one: upstream
//! `linkml_map/utils/spec_merge.py`.
//!
//! Every CLI command that takes `-T` (`map-data`, `derive-schema`, `invert`, `compile`) loads
//! its specifications through `cli.py::_load_specs`, which is
//! `Transformer.load_transformer_specifications` (transformer.py L276-290):
//! [`load_and_merge_specs`], then `normalize_spec`, then `TransformationSpecification(**obj)`.
//! `validate-spec --merge` and `--list-entities` merge with the same function.

use std::path::{Component, Path, PathBuf};

use anyhow::Context as _;
use linkml_map_core::pyyaml::{Graph, GraphNode};
use linkml_map_core::value::Value;
use serde_json::{Map, Value as Json};

/// Upstream's `SpecMergeError` (a `ValueError`): a load or merge failure the code raises on
/// purpose (no spec files found, conflicting derivations). Its `Display` is `str(exc)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpecMergeError(pub String);

impl std::fmt::Display for SpecMergeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SpecMergeError {}

/// The `FileNotFoundError` `resolve_spec_paths` raises for a path that does not exist. Its
/// `Display` is `str(exc)`: `Spec path does not exist: <path>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpecPathNotFound(pub String);

impl std::fmt::Display for SpecPathNotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Spec path does not exist: {}", self.0)
    }
}

impl std::error::Error for SpecPathNotFound {}

/// `spec_merge.resolve_spec_paths`: the files as given, each directory expanded to the
/// `*.yaml` files it holds (recursively), then its `*.yml` files, sorted together as
/// `pathlib.Path`s sort (part by part), and appended in place of the directory.
///
/// # Errors
/// A path that does not exist ([`SpecPathNotFound`]).
// gate:internal — CLI spec loading, not part of the binding-consumed surface.
pub fn resolve_spec_paths(paths: &[impl AsRef<str>]) -> Result<Vec<PathBuf>, SpecPathNotFound> {
    let mut resolved = Vec::new();
    for p in paths {
        let path = PathBuf::from(p.as_ref());
        if !path.exists() {
            return Err(SpecPathNotFound(py_path_str(&path)));
        }
        if path.is_dir() {
            let mut found = Vec::new();
            collect_yaml_files(&path, &mut found);
            // PARITY: `sorted([*path.rglob("*.yaml"), *path.rglob("*.yml")])`: `PurePath.__lt__`
            // compares the parts, so `d/b.yaml` sorts before `d/sub/a.yaml`.
            found.sort_by_key(|f| {
                f.components()
                    .filter(|c| !matches!(c, Component::CurDir))
                    .map(|c| c.as_os_str().to_owned())
                    .collect::<Vec<_>>()
            });
            resolved.extend(found);
        } else {
            resolved.push(path);
        }
    }
    Ok(resolved)
}

fn collect_yaml_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let is_yaml = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e == "yaml" || e == "yml");
        // `Path.rglob` does not follow symlinked directories.
        let is_real_dir = entry.file_type().is_ok_and(|t| t.is_dir());
        if is_real_dir {
            collect_yaml_files(&path, out);
        } else if is_yaml {
            out.push(path);
        }
    }
}

/// `spec_merge.load_spec_file`: a spec dict, or the dict items of a list of partial specs.
/// Anything else is skipped with a warning.
///
/// # Errors
/// The file cannot be read, or is not YAML (upstream's `yaml.safe_load` raises).
// gate:internal — CLI spec loading, not part of the binding-consumed surface.
pub fn load_spec_file(path: &Path) -> anyhow::Result<Vec<Map<String, Json>>> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("reading spec {}", path.display()))?;
    // `yaml.safe_load`: YAML 1.1, so an unquoted `yes`, `017`, `1_000` or `2024-01-01` in a
    // `value:` is not a string.
    // `yaml.safe_load(f)` of the open file, whose name its error marks print.
    let value = linkml_map_io::yaml_load::safe_load_file(&text, &py_path_str(path))
        .with_context(|| format!("parsing transform YAML {}", path.display()))?;
    let mut data = Json::from(&value);
    // A `publication_date` PyYAML built as a date or datetime keeps what pydantic sees of it;
    // so does every other date or datetime in the spec (see `temporal_markers`).
    match (&value, &mut data) {
        (Value::Map(m), Json::Object(o)) => {
            publication_date_json(m, o);
            temporal_markers(m, o);
        }
        (Value::List(items), Json::Array(objs)) => {
            for (item, obj) in items.iter().zip(objs) {
                if let (Value::Map(m), Json::Object(o)) = (item, obj) {
                    publication_date_json(m, o);
                    temporal_markers(m, o);
                }
            }
        }
        _ => {}
    }
    // So do the untyped fields of a permissible value derivation, mapping keys included,
    // which only the graph keeps typed (it loads without error when `safe_load` did).
    if text.contains("permissible_value_derivations")
        && let Ok(graph) = linkml_map_io::yaml_load::safe_load_graph_file(&text, &py_path_str(path))
    {
        match (graph.root.map(|r| &graph.nodes[r]), &mut data) {
            (Some(GraphNode::Map(_)), Json::Object(o)) => {
                pv_derivation_scalars(&graph, graph.root.unwrap_or_default(), o);
            }
            (Some(GraphNode::Seq(items)), Json::Array(objs)) => {
                for (&item, obj) in items.iter().zip(objs) {
                    if let Json::Object(o) = obj {
                        pv_derivation_scalars(&graph, item, o);
                    }
                }
            }
            _ => {}
        }
    }
    Ok(match data {
        Json::Object(map) => vec![map],
        Json::Array(items) => items
            .into_iter()
            .filter_map(|i| match i {
                Json::Object(m) => Some(m),
                _ => None,
            })
            .collect(),
        other => {
            log::warn!(
                "Skipping {}: expected dict or list, got {}",
                py_path_str(path),
                py_type_name(&other)
            );
            Vec::new()
        }
    })
}

/// Replace the JSON of a spec's `publication_date` (or of the first item of a list of them,
/// which `ReferenceValidator` takes) that PyYAML built as a date or datetime with
/// [`linkml_map_core::datamodel::datetime_json`].
fn publication_date_json(spec: &indexmap::IndexMap<String, Value>, obj: &mut Map<String, Json>) {
    let (Some(value), Some(json)) = (
        spec.get("publication_date"),
        obj.get_mut("publication_date"),
    ) else {
        return;
    };
    match (value, json) {
        (Value::Temporal(t), json) => *json = linkml_map_core::datamodel::datetime_json(t),
        (Value::List(items), Json::Array(jsons)) => {
            if let (Some(Value::Temporal(t)), Some(json)) = (items.first(), jsons.first_mut()) {
                *json = linkml_map_core::datamodel::datetime_json(t);
            }
        }
        _ => {}
    }
}

/// Keep what PyYAML built in the fields of a spec's permissible value derivations that
/// pydantic keeps as they are (`Any`): dates, datetimes, non-finite floats and typed
/// mapping keys (`1`, `None`, a date), with
/// [`linkml_map_core::datamodel::python_scalars_json`]. derive-schema's `Missing
/// populated_from or sources for {pv_derivation}` shows them by their `repr`.
///
/// `graph` is the same document loaded with its mapping keys typed (`safe_load` turns
/// them into text).
///
/// PARITY: the spec is read before `normalize_spec`, so both shapes upstream accepts are
/// walked: enum derivations and their permissible value derivations as a mapping of name to
/// derivation or as a list of derivations.
fn pv_derivation_scalars(graph: &Graph, spec: usize, obj: &mut Map<String, Json>) {
    /// The untyped fields, and those whose items hold one (`KeyVal.value`).
    const FIELDS: &[&str] = &[
        "overrides",
        "copy_directives",
        "value_mappings",
        "expression_mappings",
        "expression_to_value_mappings",
        "expression_to_expression_mappings",
    ];
    /// The derivations of a mapping (by name) or of a list, with their JSON.
    fn each<'j>(
        graph: &Graph,
        node: usize,
        json: &'j mut Json,
    ) -> Vec<(usize, &'j mut Map<String, Json>)> {
        match (&graph.nodes[node], json) {
            (GraphNode::Map(_), Json::Object(o)) => o
                .iter_mut()
                .filter_map(|(k, j)| match (graph_get(graph, node, k), j) {
                    (Some(v), Json::Object(j)) => Some((v, j)),
                    _ => None,
                })
                .collect(),
            (GraphNode::Seq(items), Json::Array(objs)) => items
                .iter()
                .zip(objs.iter_mut())
                .filter_map(|(&v, j)| match j {
                    Json::Object(j) => Some((v, j)),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    }
    let (Some(eds), Some(eds_json)) = (
        graph_get(graph, spec, "enum_derivations"),
        obj.get_mut("enum_derivations"),
    ) else {
        return;
    };
    for (ed, ed_json) in each(graph, eds, eds_json) {
        let (Some(pvds), Some(pvds_json)) = (
            graph_get(graph, ed, "permissible_value_derivations"),
            ed_json.get_mut("permissible_value_derivations"),
        ) else {
            continue;
        };
        for (pvd, pvd_json) in each(graph, pvds, pvds_json) {
            for field in FIELDS {
                if let (Some(v), Some(j)) = (graph_get(graph, pvd, field), pvd_json.get_mut(*field))
                {
                    *j = linkml_map_core::datamodel::python_scalars_json(&graph_value(graph, v));
                }
            }
        }
    }
}

/// Replace each date or datetime PyYAML built in a spec's top-level fields with the marker
/// [`linkml_map_core::datamodel::temporal_json`] makes of it, so that pydantic's validation of
/// the spec rejects it where a `str` is wanted (`description: 2020-01-02`). `publication_date`
/// is left to [`publication_date_json`].
fn temporal_markers(spec: &indexmap::IndexMap<String, Value>, obj: &mut Map<String, Json>) {
    for (key, value) in spec {
        if key == "publication_date" {
            continue;
        }
        if let Some(json) = obj.get_mut(key) {
            mark_temporals(value, json);
        }
    }
}

/// `d[key]` of the mapping at `node` with text keys: the last value given for `key`.
fn graph_get(graph: &Graph, node: usize, key: &str) -> Option<usize> {
    let GraphNode::Map(pairs) = &graph.nodes[node] else {
        return None;
    };
    pairs.iter().rev().find_map(|&(k, v)| {
        matches!(&graph.nodes[k], GraphNode::Scalar(Value::Str(s)) if s == key).then_some(v)
    })
}

/// The object at `node`, a mapping with a key that is no `str` as a [`Value::Dict`].
fn graph_value(graph: &Graph, node: usize) -> Value {
    match &graph.nodes[node] {
        GraphNode::Scalar(v) => v.clone(),
        GraphNode::Seq(items) => {
            Value::List(items.iter().map(|&i| graph_value(graph, i)).collect())
        }
        GraphNode::Map(pairs) => {
            let text_keys = pairs
                .iter()
                .all(|&(k, _)| matches!(&graph.nodes[k], GraphNode::Scalar(Value::Str(_))));
            if text_keys {
                let mut map = indexmap::IndexMap::with_capacity(pairs.len());
                for &(k, v) in pairs {
                    if let GraphNode::Scalar(Value::Str(k)) = &graph.nodes[k] {
                        map.insert(k.clone(), graph_value(graph, v));
                    }
                }
                Value::Map(map)
            } else {
                let mut dict = linkml_map_core::value::PyDict::new();
                for &(k, v) in pairs {
                    // A key PyYAML could hash; an unhashable one failed the load.
                    let _ = dict.insert(graph_value(graph, k), graph_value(graph, v));
                }
                linkml_map_core::value::dict_value(dict)
            }
        }
        // A `!!set`: its elements were hashable, or the load failed.
        GraphNode::Set(items) => {
            linkml_map_core::pyset::PySet::from_items(items.iter().map(|&i| graph_value(graph, i)))
                .map_or(Value::Null, linkml_map_core::value::set_value)
        }
        GraphNode::Bytes(data) => Value::Opaque(linkml_map_core::value::PyObject::bytes(data)),
    }
}

/// [`temporal_markers`] for one value, walking a mapping and a list alongside their JSON.
fn mark_temporals(value: &Value, json: &mut Json) {
    match (value, json) {
        (Value::Temporal(t), json) => *json = linkml_map_core::datamodel::temporal_json(t),
        // A `bytes` (`!!binary`) keeps its data for the emitter and its `repr` for validation.
        (Value::Opaque(o), json) if o.as_bytes().is_some() => {
            *json = linkml_map_core::datamodel::bytes_json(o.as_bytes().unwrap_or_default());
        }
        (Value::Map(m), Json::Object(o)) => {
            for (key, v) in m {
                if let Some(j) = o.get_mut(key) {
                    mark_temporals(v, j);
                }
            }
        }
        (Value::List(items), Json::Array(jsons)) => {
            for (v, j) in items.iter().zip(jsons.iter_mut()) {
                mark_temporals(v, j);
            }
        }
        _ => {}
    }
}

/// `spec_merge.load_and_merge_specs`: load the spec files and directories in `paths` and merge
/// them into one spec dict (see [`merge_spec_dicts`]).
///
/// # Errors
/// [`SpecPathNotFound`] for a missing path, [`SpecMergeError`] when no YAML file or no spec
/// dict is found or the specs conflict, or a file that cannot be read or parsed.
// gate:internal — CLI spec loading, not part of the binding-consumed surface.
pub fn load_and_merge_specs(paths: &[impl AsRef<str>]) -> anyhow::Result<Map<String, Json>> {
    let mut merged = load_and_merge_specs_marked(paths)?;
    for value in merged.values_mut() {
        linkml_map_core::datamodel::strip_temporal_markers(value);
    }
    Ok(merged)
}

/// [`load_and_merge_specs`] with the spec's dates and datetimes still in the marked form
/// [`linkml_map_core::datamodel::temporal_json`] gives them, for the validation of the spec
/// (which then restores them with `strip_temporal_markers`).
///
/// # Errors
/// As [`load_and_merge_specs`].
// gate:internal — CLI spec loading, not part of the binding-consumed surface.
pub fn load_and_merge_specs_marked(paths: &[impl AsRef<str>]) -> anyhow::Result<Map<String, Json>> {
    let files = resolve_spec_paths(paths)?;
    if files.is_empty() {
        return Err(SpecMergeError("No YAML files found in the provided paths".to_owned()).into());
    }
    let mut all = Vec::new();
    for file in &files {
        all.extend(load_spec_file(file)?);
    }
    if all.is_empty() {
        return Err(
            SpecMergeError("No valid spec dicts found in the provided files".to_owned()).into(),
        );
    }
    Ok(merge_spec_dicts(all)?)
}

/// Fields whose value changes what is emitted, so fragments must agree on them.
const MUST_AGREE_KEYS: [&str; 1] = ["mint_ids"];
const COLLECTION_KEYS: [&str; 4] = [
    "class_derivations",
    "class_defaults",
    "enum_derivations",
    "slot_derivations",
];

/// `spec_merge.merge_spec_dicts`: class derivations are appended in order (a dict section
/// becomes single-key items, so two derivations of one name are both kept), the other
/// collections are united by name (a conflicting duplicate is an error), scalar fields take
/// the first non-null value (`mint_ids` must agree). A single dict is returned as it is.
///
/// PARITY: the duplicate and agreement checks compare with Python `!=`, under which `1`,
/// `1.0` and `True` are equal; here they are compared as JSON values, which tells them apart.
///
/// # Errors
/// [`SpecMergeError`] for conflicting derivations or `mint_ids`.
// gate:internal — CLI spec loading, not part of the binding-consumed surface.
pub fn merge_spec_dicts(
    specs: Vec<Map<String, Json>>,
) -> Result<Map<String, Json>, SpecMergeError> {
    let mut specs = specs;
    if specs.len() == 1 {
        return Ok(specs.remove(0));
    }
    let mut merged = Map::new();
    let mut class_derivations: Vec<Json> = Vec::new();
    let mut enum_derivations = Map::new();
    let mut class_defaults = Map::new();
    let mut slot_derivations = Map::new();

    fn union(into: &mut Map<String, Json>, from: &Json, what: &str) -> Result<(), SpecMergeError> {
        if let Json::Object(map) = from {
            for (name, body) in map {
                if into.get(name).is_some_and(|existing| existing != body) {
                    return Err(SpecMergeError(format!("Conflicting {what} for '{name}'")));
                }
                into.insert(name.clone(), body.clone());
            }
        }
        Ok(())
    }

    for spec in &specs {
        match spec.get("class_derivations") {
            Some(Json::Array(items)) => class_derivations.extend(items.iter().cloned()),
            Some(Json::Object(map)) => {
                for (name, body) in map {
                    let body = if body.is_null() {
                        Json::Object(Map::new())
                    } else {
                        body.clone()
                    };
                    class_derivations.push(Json::Object(Map::from_iter([(name.clone(), body)])));
                }
            }
            _ => {}
        }
        if let Some(v) = spec.get("class_defaults") {
            union(&mut class_defaults, v, "class_defaults")?;
        }
        if let Some(v) = spec.get("enum_derivations") {
            union(&mut enum_derivations, v, "enum_derivations")?;
        }
        if let Some(v) = spec.get("slot_derivations") {
            union(&mut slot_derivations, v, "slot_derivations")?;
        }
        for (key, value) in spec {
            if MUST_AGREE_KEYS.contains(&key.as_str())
                && !value.is_null()
                && merged.get(key).is_some_and(|m| m != value)
            {
                return Err(SpecMergeError(format!(
                    "Conflicting values for '{key}' across spec files: {} and {}",
                    py_repr(&merged[key.as_str()]),
                    py_repr(value)
                )));
            }
            if !COLLECTION_KEYS.contains(&key.as_str())
                && !merged.contains_key(key)
                && !value.is_null()
            {
                merged.insert(key.clone(), value.clone());
            }
        }
    }

    if !class_derivations.is_empty() {
        merged.insert("class_derivations".into(), Json::Array(class_derivations));
    }
    if !class_defaults.is_empty() {
        merged.insert("class_defaults".into(), Json::Object(class_defaults));
    }
    if !enum_derivations.is_empty() {
        merged.insert("enum_derivations".into(), Json::Object(enum_derivations));
    }
    if !slot_derivations.is_empty() {
        merged.insert("slot_derivations".into(), Json::Object(slot_derivations));
    }
    Ok(merged)
}

/// `spec_merge.class_derivation_names`, in encounter order.
// gate:internal — CLI spec loading, not part of the binding-consumed surface.
pub fn class_derivation_names(spec: &Map<String, Json>) -> Vec<String> {
    match spec.get("class_derivations") {
        Some(Json::Array(items)) => items
            .iter()
            .filter_map(|item| {
                let o = item.as_object()?;
                if let Some(name) = o.get("name") {
                    Some(
                        name.as_str()
                            .map_or_else(|| name.to_string(), str::to_owned),
                    )
                } else if o.len() == 1 {
                    o.keys().next().cloned()
                } else {
                    None
                }
            })
            .collect(),
        Some(Json::Object(map)) => map.keys().cloned().collect(),
        _ => Vec::new(),
    }
}

/// Python `type(x).__name__` of a loaded YAML value.
// gate:internal — CLI spec loading, not part of the binding-consumed surface.
pub fn py_type_name(v: &Json) -> &'static str {
    match v {
        Json::Null => "NoneType",
        Json::Bool(_) => "bool",
        Json::Number(n) if n.is_f64() => "float",
        Json::Number(_) => "int",
        Json::String(_) => "str",
        Json::Array(_) => "list",
        Json::Object(_) => "dict",
    }
}

/// A short Python `repr` of a scalar, for messages.
fn py_repr(v: &Json) -> String {
    match v {
        Json::Null => "None".to_owned(),
        Json::Bool(true) => "True".to_owned(),
        Json::Bool(false) => "False".to_owned(),
        Json::String(s) => format!("'{s}'"),
        other => other.to_string(),
    }
}

/// `str(pathlib.Path(p))`: no leading `./`, no repeated or trailing separators.
// gate:internal — CLI spec loading, not part of the binding-consumed surface.
pub fn py_path_str(path: &Path) -> String {
    linkml_map_io::loaders::py_path_str(path)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn obj(v: Json) -> Map<String, Json> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn path_strings_follow_pathlib() {
        assert_eq!(py_path_str(Path::new("./a/b.yaml")), "a/b.yaml");
        assert_eq!(py_path_str(Path::new("a//b/")), "a/b");
        assert_eq!(py_path_str(Path::new("/x/y.yaml")), "/x/y.yaml");
        assert_eq!(py_path_str(Path::new(".")), ".");
    }

    /// `test_spec_merge.py`: class derivations accumulate, name-keyed collections unite,
    /// scalars take the first non-null value.
    #[test]
    fn merge_unions_by_name_and_first_scalar_wins() {
        let a = obj(
            json!({"title": "A", "class_derivations": {"X": {"populated_from": "x"}},
            "enum_derivations": {"E": {"populated_from": "e"}}}),
        );
        let b = obj(
            json!({"title": "B", "version": "2", "class_derivations": [{"name": "Y"}],
            "enum_derivations": {"E": {"populated_from": "e"}, "F": {}}}),
        );
        let m = merge_spec_dicts(vec![a, b]).unwrap();
        assert_eq!(m["title"], "A");
        assert_eq!(m["version"], "2");
        assert_eq!(
            m["class_derivations"],
            json!([{"X": {"populated_from": "x"}}, {"name": "Y"}])
        );
        assert_eq!(m["enum_derivations"].as_object().unwrap().len(), 2);
        assert_eq!(class_derivation_names(&m), ["X", "Y"]);
    }

    /// Two class derivations of one name are both kept, in file order (upstream only unites
    /// the name-keyed collections).
    #[test]
    fn merge_keeps_duplicate_class_derivation_names() {
        let a = obj(json!({"class_derivations": {"X": {"populated_from": "a"}}}));
        let b = obj(json!({"class_derivations": {"X": null}}));
        let m = merge_spec_dicts(vec![a, b]).unwrap();
        assert_eq!(
            m["class_derivations"],
            json!([{"X": {"populated_from": "a"}}, {"X": {}}])
        );
    }

    #[test]
    fn merge_rejects_conflicts() {
        let a = obj(json!({"enum_derivations": {"E": {"populated_from": "e"}}}));
        let b = obj(json!({"enum_derivations": {"E": {"populated_from": "other"}}}));
        assert_eq!(
            merge_spec_dicts(vec![a, b]).unwrap_err().0,
            "Conflicting enum_derivations for 'E'"
        );
        let a = obj(json!({"mint_ids": true}));
        let b = obj(json!({"mint_ids": false}));
        assert_eq!(
            merge_spec_dicts(vec![a, b]).unwrap_err().0,
            "Conflicting values for 'mint_ids' across spec files: True and False"
        );
    }

    #[test]
    fn list_entities_handles_the_three_shapes() {
        for spec in [
            json!({"class_derivations": {"B": {}, "A": {}}}),
            json!({"class_derivations": [{"name": "B"}, {"name": "A"}]}),
            json!({"class_derivations": [{"B": {}}, {"A": {}}]}),
        ] {
            assert_eq!(class_derivation_names(&obj(spec)), ["B", "A"]);
        }
    }

    /// `resolve_spec_paths` / `load_and_merge_specs` failures carry upstream's exception text.
    #[test]
    fn load_failures_are_upstreams() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("nope.yaml");
        let err = load_and_merge_specs(&[missing.to_str().unwrap()]).unwrap_err();
        assert_eq!(
            err.downcast_ref::<SpecPathNotFound>().unwrap().to_string(),
            format!("Spec path does not exist: {}", missing.display())
        );
        let none: [&str; 0] = [];
        let err = load_and_merge_specs(&none).unwrap_err();
        assert_eq!(
            err.downcast_ref::<SpecMergeError>().unwrap().0,
            "No YAML files found in the provided paths"
        );
        let empty = dir.path().join("empty.yaml");
        std::fs::write(&empty, "").unwrap();
        let scalar = dir.path().join("scalar.yml");
        std::fs::write(&scalar, "42\n").unwrap();
        let err =
            load_and_merge_specs(&[empty.to_str().unwrap(), scalar.to_str().unwrap()]).unwrap_err();
        assert_eq!(
            err.downcast_ref::<SpecMergeError>().unwrap().0,
            "No valid spec dicts found in the provided files"
        );
        // A directory holding only those two is the same.
        let err = load_and_merge_specs(&[dir.path().to_str().unwrap()]).unwrap_err();
        assert!(err.downcast_ref::<SpecMergeError>().is_some(), "{err:#}");
    }

    /// A directory: its `.yaml` and `.yml` files sorted together, part by part.
    #[test]
    fn directory_order_is_pathlib_sort() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("sub")).unwrap();
        for f in ["b.yaml", "a.yml", "sub/0.yaml", "c.txt", "a-b.yaml"] {
            std::fs::write(root.join(f), "{}").unwrap();
        }
        let got: Vec<String> = resolve_spec_paths(&[root.to_str().unwrap()])
            .unwrap()
            .iter()
            .map(|p| p.strip_prefix(root).unwrap().display().to_string())
            .collect();
        assert_eq!(got, ["a-b.yaml", "a.yml", "b.yaml", "sub/0.yaml"]);
    }
}
