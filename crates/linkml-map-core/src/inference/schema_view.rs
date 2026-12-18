//! The slice of `linkml_runtime.SchemaView` that `SchemaMapper` uses.
//!
//! Upstream: `linkml_runtime/utils/schemaview.py` (`SchemaView.__init__`,
//! `load_import`, `imports_closure`, `all_classes`, `all_slots`, `all_enums`,
//! `get_class`, `get_slot`, `get_enum`). Unlike [`crate::schema::SchemaProvider`]
//! this keeps the *raw* metamodel objects (every field, in dataclass order), because
//! `SchemaMapper` copies whole definitions into the derived schema.

use std::{cell::RefCell, path::Path, rc::Rc};

use indexmap::IndexMap;

use super::metamodel::{MetamodelResult, Node, Object, Shared, err};
use crate::schema::imports;
use crate::value::Value;

/// `linkml_runtime.SchemaView`, minus everything `SchemaMapper` does not call.
pub struct SchemaView {
    /// `schema_view.schema`: the root `SchemaDefinition`.
    pub schema: Shared<Object>,
    /// `schema_map`, keyed by closure key (`schema.name` for the root, the import
    /// string otherwise).
    schema_map: RefCell<IndexMap<String, Shared<Object>>>,
    /// Memoised `imports_closure`; upstream is `lru_cache`d, and its first call also
    /// injects `from_schema` into every element (`inject_metadata=True`).
    closure: RefCell<Option<Vec<String>>>,
    /// `get_slot` is `lru_cache`d upstream: a lookup is answered from the first result.
    slot_cache: RefCell<std::collections::HashMap<String, Option<Object>>>,
    /// Memoised `namespaces()`.
    namespaces: RefCell<Option<Vec<(String, String)>>>,
}

/// [`SchemaView::imports_closure`]'s walk over `schema_map`.
struct ClosureWalk<'a>(&'a SchemaView);

impl imports::ImportLoader for ClosureWalk<'_> {
    type Error = super::metamodel::MetamodelError;

    fn is_loaded(&self, key: &str) -> bool {
        self.0.schema_map.borrow().contains_key(key)
    }

    fn load(
        &mut self,
        key: &str,
        raw_import: Option<&str>,
        importer: Option<&str>,
    ) -> MetamodelResult<()> {
        let loaded = self.0.load_closure_import(key, raw_import, importer)?;
        self.0
            .schema_map
            .borrow_mut()
            .insert(key.to_owned(), loaded);
        Ok(())
    }

    fn imports(&self, key: &str) -> Vec<String> {
        let map = self.0.schema_map.borrow();
        map.get(key)
            .and_then(|s| s.borrow().list("imports").ok())
            .map(|l| l.borrow().iter().map(Node::py_str).collect())
            .unwrap_or_default()
    }

    fn invalid_import(&self, message: String) -> Self::Error {
        super::metamodel::MetamodelError::new(message)
    }
}

/// Parse YAML text with the loader upstream uses for schemas.
fn parse_yaml(text: &str) -> MetamodelResult<Value> {
    // PARITY: linkml_runtime reads schemas with PyYAML (YAML 1.1: `yes`/`no`/`on`/`off`
    // are booleans, unquoted dates are `datetime.date`); serde_yaml_ng follows YAML
    // 1.2 core scalars. Schemas rarely depend on the difference.
    let json: serde_json::Value = serde_yaml_ng::from_str(text)
        .map_err(|e| super::metamodel::MetamodelError::new(format!("parsing schema YAML: {e}")))?;
    serde_json::from_value(json)
        .map_err(|e| super::metamodel::MetamodelError::new(format!("parsing schema YAML: {e}")))
}

/// The text of a local schema file, failing with the `OSError` text upstream raises.
fn read_schema_file(path: &str) -> MetamodelResult<String> {
    std::fs::read_to_string(path)
        .map_err(|e| super::metamodel::MetamodelError::new(imports::py_os_error(&e, path)))
}

/// `YAMLLoader().load(path, target_class=SchemaDefinition)` followed by
/// `source_file` bookkeeping.
fn load_schema_text(text: &str, source_file: Option<&str>) -> MetamodelResult<Shared<Object>> {
    // PARITY: the registered loader reads the document as linkml-runtime does: a document
    // libyaml rejects, or that is not a `SchemaDefinition` linkml-runtime builds, fails with its
    // error, and the schema is the one it builds (YAML 1.1 scalars, the values `__post_init__`
    // coerces, the name `rawloader` gives a schema with none). The YAML marks name the stream
    // after the file (`os.path.relpath(source_file, base_path)`), `<file>` for text.
    let name = source_file.map_or("<file>", |path| path.rsplit('/').next().unwrap_or(path));
    let value = match imports::load_schema_document(text, name) {
        Some(Ok(json)) => serde_json::from_value(json).map_err(|e| {
            super::metamodel::MetamodelError::new(format!("parsing schema YAML: {e}"))
        })?,
        Some(Err(error)) => return Err(imports::PyException::from_line(&error).into()),
        None => parse_yaml(text)?,
    };
    let Value::Map(map) = value else {
        return err("schema YAML must be a mapping");
    };
    let kwargs: IndexMap<String, Node> = map
        .iter()
        .map(|(k, v)| (k.clone(), Node::from_value(v)))
        .collect();
    let mut schema = Object::construct("SchemaDefinition", kwargs)?;
    if let Some(path) = source_file {
        schema.set("source_file", Node::str(path));
    }
    Ok(Rc::new(RefCell::new(schema)))
}

impl SchemaView {
    /// `SchemaView(path)`.
    pub fn from_path(path: &Path) -> MetamodelResult<SchemaView> {
        let text = std::fs::read_to_string(path).map_err(|e| {
            super::metamodel::MetamodelError::new(format!("reading {}: {e}", path.display()))
        })?;
        SchemaView::from_yaml_str(&text, Some(&path.to_string_lossy()))
    }

    /// `SchemaView(schema_text)`; `source_file` anchors relative imports.
    pub fn from_yaml_str(text: &str, source_file: Option<&str>) -> MetamodelResult<SchemaView> {
        let schema = load_schema_text(text, source_file)?;
        Ok(SchemaView::from_schema(schema))
    }

    /// `SchemaView(schema_definition)`.
    pub fn from_schema(schema: Shared<Object>) -> SchemaView {
        let name = schema.borrow().get("name").py_str();
        SchemaView {
            schema_map: RefCell::new(IndexMap::from([(name, Rc::clone(&schema))])),
            schema,
            closure: RefCell::new(None),
            slot_cache: RefCell::default(),
            namespaces: RefCell::default(),
        }
    }

    /// `SchemaView.namespaces()` (schemaview.py L610-625), `lru_cache`d: the root schema's
    /// `default_curi_maps` (never replacing a prefix), then every prefix of every schema in
    /// `schema_map`, in load order, each replacing an earlier binding.
    fn namespaces(&self) -> MetamodelResult<Vec<(String, String)>> {
        if let Some(ns) = self.namespaces.borrow().as_ref() {
            return Ok(ns.clone());
        }
        let mut ns: Vec<(String, String)> = Vec::new();
        for map_name in self
            .schema
            .borrow()
            .list("default_curi_maps")?
            .borrow()
            .iter()
        {
            for (p, r) in imports::builtin_curi_map(&map_name.py_str()).unwrap_or_default() {
                if !ns.iter().any(|(k, _)| k == p) {
                    ns.push(((*p).to_owned(), (*r).to_owned()));
                }
            }
        }
        for schema in self.schema_map.borrow().values() {
            for (name, prefix) in schema.borrow().dict("prefixes")?.borrow().iter() {
                let (p, r) = match prefix {
                    Node::Obj(o) => {
                        let o = o.borrow();
                        (
                            o.get_str("prefix_prefix").unwrap_or_else(|| name.clone()),
                            o.get("prefix_reference").py_str(),
                        )
                    }
                    other => (name.clone(), other.py_str()),
                };
                match ns.iter_mut().find(|(k, _)| *k == p) {
                    Some(slot) => slot.1 = r,
                    None => ns.push((p, r)),
                }
            }
        }
        *self.namespaces.borrow_mut() = Some(ns.clone());
        Ok(ns)
    }

    /// `map_import(importmap, self.namespaces, imp)` (context_utils.py L62-87).
    fn map_import(&self, imp: &str) -> MetamodelResult<imports::MappedImport> {
        imports::map_import(imp, |s| {
            let ns = self.namespaces().map_err(|e| e.0)?;
            imports::uri_for(ns.iter().map(|(p, r)| (p.as_str(), r.as_str())), s)
        })
        .map_err(super::metamodel::MetamodelError::new)
    }

    /// `SchemaView.load_import(imp, from_schema)` (schemaview.py L346-389), for local files
    /// and `file:` URLs, and the metamodel's own `linkml:` schemas.
    fn load_import(
        &self,
        imp: &str,
        from_source_file: Option<&str>,
    ) -> MetamodelResult<Shared<Object>> {
        let sname = match self.map_import(imp)? {
            imports::MappedImport::Builtin(name) => {
                // `SCHEMA_DIRECTORY/<name>.yaml`: the metamodel schema `linkml_runtime` ships,
                // vendored here. Its own imports are all `linkml:` CURIEs, so the `source_file`
                // upstream records (the file's path in the installed package) is never read.
                let Some(text) = imports::builtin_schema_text(&name) else {
                    return err(imports::missing_builtin_error(&name));
                };
                return load_schema_text(text, None);
            }
            imports::MappedImport::Location(sname) => sname,
        };
        let base_dir = match from_source_file.filter(|s| !s.is_empty()) {
            Some(source_file) if !imports::is_absolute_path(&sname) => {
                Some(imports::dirname(source_file))
            }
            _ => None,
        };
        let (text, source_file) = match imports::schema_source(&sname, base_dir) {
            imports::SchemaSource::File(path) => (read_schema_file(&path)?, path),
            // `urlopen`, `file:` URLs included (`FileHandler`, which wraps an `OSError` in
            // `URLError`).
            imports::SchemaSource::Url(url) => {
                let fetched = imports::fetch_url(&url)?;
                (fetched.text, fetched.url)
            }
            imports::SchemaSource::Data(text) => {
                return Err(imports::inline_data_error(&text).into());
            }
            // `URI_TO_LOCAL`: the same vendored copy a `linkml:` import reads.
            imports::SchemaSource::Builtin(name) => {
                let text = imports::builtin_schema_text(name).unwrap_or_default();
                return load_schema_text(text, None);
            }
        };
        load_schema_text(&text, Some(&source_file))
    }

    /// `SchemaView._load_closure_import` (schemaview.py L449-478).
    fn load_closure_import(
        &self,
        sn: &str,
        raw_import: Option<&str>,
        importer: Option<&str>,
    ) -> MetamodelResult<Shared<Object>> {
        let root_source = self.schema.borrow().get_str("source_file");
        let (Some(raw), Some(importer)) = (raw_import, importer) else {
            return self.load_import(sn, root_source.as_deref());
        };
        let importer_source = self
            .schema_map
            .borrow()
            .get(importer)
            .and_then(|s| s.borrow().get_str("source_file"))
            .filter(|s| !s.is_empty());
        match importer_source {
            Some(source) if !self.map_import(sn)?.is_mapped(sn) => {
                self.load_import(raw, Some(&source))
            }
            _ => self.load_import(sn, root_source.as_deref()),
        }
    }

    /// `imports_closure(imports=True, inject_metadata=True)`.
    fn imports_closure(&self) -> MetamodelResult<Vec<String>> {
        if let Some(c) = self.closure.borrow().as_ref() {
            return Ok(c.clone());
        }
        let root_name = self.schema.borrow().get("name").py_str();
        let closure = imports::imports_closure(&root_name, &mut ClosureWalk(self))?;

        // inject_metadata
        for schema in self.schema_map.borrow().values() {
            let schema = schema.borrow();
            let id = schema.get("id");
            for element_type in ["classes", "enums", "slots", "subsets", "types"] {
                let dict = schema.dict(element_type)?;
                for element in dict.borrow().values() {
                    if let Node::Obj(o) = element {
                        o.borrow_mut().set("from_schema", id.clone());
                    }
                }
            }
            for class in schema.dict("classes")?.borrow().values() {
                let Node::Obj(class) = class else { continue };
                for attribute in class.borrow().dict("attributes")?.borrow().values() {
                    if let Node::Obj(a) = attribute {
                        a.borrow_mut().set("from_schema", id.clone());
                    }
                }
            }
        }
        *self.closure.borrow_mut() = Some(closure.clone());
        Ok(closure)
    }

    /// `_get_dict(element_name, imports=True)`: the closure's dicts merged in order.
    pub(super) fn get_dict(&self, element_name: &str) -> MetamodelResult<IndexMap<String, Node>> {
        let closure = self.imports_closure()?;
        let mut d: IndexMap<String, Node> = IndexMap::new();
        for sn in closure {
            let schema = Rc::clone(&self.schema_map.borrow()[&sn]);
            let mut d1: IndexMap<String, Node> =
                schema.borrow().dict(element_name)?.borrow().clone();
            if element_name == "classes" {
                // For classes that appear in multiple schemas, additively merge rules and
                // classification_rules so imported rules are not silently lost.
                for (k, v) in d1.iter_mut() {
                    let Some(Node::Obj(prev)) = d.get(k) else {
                        continue;
                    };
                    let merged = v.deep_clone();
                    let Node::Obj(merged_obj) = &merged else {
                        continue;
                    };
                    for field in ["rules", "classification_rules"] {
                        let existing = merged_obj.borrow().list(field)?;
                        for rule in prev.borrow().list(field)?.borrow().iter() {
                            if !existing.borrow().iter().any(|r| r.py_eq(rule)) {
                                existing.borrow_mut().push(rule.deep_clone());
                            }
                        }
                    }
                    *v = merged;
                }
            }
            for (k, v) in d1 {
                d.insert(k, v);
            }
        }
        Ok(d)
    }

    /// `get_class(name)`.
    pub fn get_class(&self, name: &str) -> MetamodelResult<Option<Shared<Object>>> {
        Ok(match self.get_dict("classes")?.get(name) {
            Some(Node::Obj(o)) => Some(Rc::clone(o)),
            _ => None,
        })
    }

    /// `get_enum(name)`.
    pub fn get_enum(&self, name: &str) -> MetamodelResult<Option<Shared<Object>>> {
        Ok(match self.get_dict("enums")?.get(name) {
            Some(Node::Obj(o)) => Some(Rc::clone(o)),
            _ => None,
        })
    }

    /// `get_slot(name)` (with `attributes=True`).
    pub fn get_slot(&self, name: &str) -> MetamodelResult<Option<Object>> {
        // PARITY: schemaview.py decorates `get_slot` with `@lru_cache(None)`, so SchemaMapper
        // sees the first answer for a name even if a later derivation merges a new
        // attribute into the (shared) source class: a miss stays a miss.
        if let Some(cached) = self.slot_cache.borrow().get(name) {
            return Ok(cached.clone());
        }
        let found = self.lookup_slot(name)?;
        self.slot_cache
            .borrow_mut()
            .insert(name.to_string(), found.clone());
        Ok(found)
    }

    fn lookup_slot(&self, name: &str) -> MetamodelResult<Option<Object>> {
        if let Some(Node::Obj(o)) = self.get_dict("slots")?.get(name) {
            // `all_slots(attributes=False)` hands out the stored object itself.
            return Ok(Some(o.borrow().clone()));
        }
        let mut found: Option<Object> = None;
        for class in self.get_dict("classes")?.values() {
            let Node::Obj(class) = class else { continue };
            let class = class.borrow();
            let attributes = class.dict("attributes")?;
            if let Some(Node::Obj(attribute)) = attributes.borrow().get(name) {
                if found.is_some() {
                    // slot name is ambiguous: return a stub slot
                    return Ok(Some(Object::new(
                        "SlotDefinition",
                        vec![("name", Node::str(name))],
                    )?));
                }
                let mut slot = attribute.borrow().shallow_copy();
                slot.set("from_schema", class.get("from_schema"));
                slot.set("owner", class.get("name"));
                found = Some(slot);
            }
        }
        Ok(found)
    }
}
