//! The imports closure of the source or target schema, merged into the one schema the backend
//! indexes.
//!
//! PARITY: linkml_runtime `utils/schemaview.py`. Upstream keeps every schema of the closure in
//! `schema_map` and answers each question through `_get_dict` (L419-448), which merges the
//! element dicts of `imports_closure()` (L480-589) in order: a later schema's definition of a
//! name replaces an earlier one's whole (classes merge only `rules`, which the engine does not
//! read), and the name keeps the position it first had. The backend indexes one schema at a
//! time and resolves names first-added-first, so the closure is merged here, with that rule,
//! into one `SchemaDefinition` carrying the root schema's header (`id`, `name`,
//! `default_range`, ...), which is all `SchemaView` reads from `self.schema`.
//!
//! Like upstream, the root schema is the one in `schema_map` under its name as loaded; the
//! walk starts from its name *now*, which a `source_schema_patches` `name` can change, and the
//! patch is applied before the walk (`Transformer._apply_source_schema_patches` runs before
//! anything reads the closure).
//!
//! `linkml:` imports stay stand-ins: `linkml:types` carries the prefixes of the shipped
//! `types.yaml`, and every other builtin schema imports it; their types are added by name
//! elsewhere (`SchemaViewProvider::all_type_names_internal`).

use linkml_map_core::schema::imports::{
    BUILTIN_LINKML_SCHEMAS, ImportLoader, MappedImport, SchemaSource, builtin_curi_map,
    builtin_import_prefixes, dirname, imports_closure, is_absolute_path, map_import, py_os_error,
    schema_source, uri_for,
};

use crate::{LoadedSchema, SlotOrder, load_schema_definition_from_str, own_prefixes, push_new};

/// An import that could not be loaded, with the text of the exception upstream raises
/// (`FileNotFoundError`, `ValueError` from `Namespaces.uri_for`, ...).
///
/// Upstream raises it the first time the closure is read, which every command does before
/// any output; `validate-spec` does not catch it, unlike a schema that cannot be read at all.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
// gate:internal — CLI error classification, not part of the binding-consumed surface.
pub struct ImportError(pub String);

impl ImportError {
    /// The last line of upstream's traceback: `Type: message` for the `OSError` an
    /// unreadable import raises (`[Errno 2] ...` is a `FileNotFoundError`), the bare
    /// message otherwise.
    pub fn py_line(&self) -> String {
        let class = match self
            .0
            .strip_prefix("[Errno ")
            .and_then(|m| m.split_once(']'))
        {
            Some(("2", _)) => "FileNotFoundError",
            Some(("13", _)) => "PermissionError",
            Some(("21", _)) => "IsADirectoryError",
            Some(("20", _)) => "NotADirectoryError",
            Some(_) => "OSError",
            None => return self.0.clone(),
        };
        format!("{class}: {}", self.0)
    }
}

/// One schema of `schema_map`.
struct Entry {
    loaded: LoadedSchema,
    /// `SchemaDefinition.source_file`: the path as given for the root, the absolute
    /// normalised path (or URL) for an import, `None` for a schema read from a string.
    source_file: Option<String>,
}

/// `SchemaView.schema_map` while the closure is walked.
struct Loader {
    /// `self.schema.name` as loaded: the root schema's key.
    root_key: String,
    map: Vec<(String, Entry)>,
    /// `SchemaView.namespaces()`, which is `lru_cache`d: once read (for a CURIE import),
    /// later schemas no longer reach it.
    namespaces: Option<Vec<(String, String)>>,
}

impl Loader {
    fn entry(&self, key: &str) -> Option<&Entry> {
        self.map.iter().find(|(k, _)| k == key).map(|(_, e)| e)
    }

    fn root(&self) -> &Entry {
        self.entry(&self.root_key)
            .expect("the root schema is in schema_map")
    }

    /// `SchemaView.namespaces()` (schemaview.py L610-625): the root schema's
    /// `default_curi_maps` (`add_prefixmap`, which never replaces a prefix), then every
    /// prefix of every schema in `schema_map`, in load order, each replacing the last.
    fn compute_namespaces(&self) -> Vec<(String, String)> {
        fn set(ns: &mut Vec<(String, String)>, p: &str, r: &str, replace: bool) {
            match ns.iter_mut().find(|(k, _)| k == p) {
                Some(slot) if replace => slot.1 = r.to_owned(),
                Some(_) => {}
                None => ns.push((p.to_owned(), r.to_owned())),
            }
        }
        let mut ns: Vec<(String, String)> = Vec::new();
        let root = &self.root().loaded.schema;
        for map_name in root.default_curi_maps.iter().flatten() {
            for (p, r) in builtin_curi_map(map_name).unwrap_or_default() {
                set(&mut ns, p, r, false);
            }
        }
        for (_, entry) in &self.map {
            for (p, r) in own_prefixes(&entry.loaded.schema, &entry.loaded.prefix_order) {
                set(&mut ns, &p, &r, true);
            }
        }
        ns
    }

    fn namespaces(&mut self) -> &[(String, String)] {
        if self.namespaces.is_none() {
            self.namespaces = Some(self.compute_namespaces());
        }
        self.namespaces.as_deref().unwrap_or_default()
    }

    /// `map_import(importmap, self.namespaces, imp)`.
    fn map_import(&mut self, imp: &str) -> Result<MappedImport, ImportError> {
        map_import(imp, |s| {
            let ns = self.namespaces();
            uri_for(ns.iter().map(|(p, r)| (p.as_str(), r.as_str())), s)
        })
        .map_err(ImportError)
    }

    /// `SchemaView.load_import(imp, from_schema)` (schemaview.py L346-389).
    fn load_import(&mut self, imp: &str, from_key: &str) -> Result<Entry, ImportError> {
        let sname = match self.map_import(imp)? {
            MappedImport::Builtin(name) => return builtin_stand_in(&name),
            MappedImport::Location(sname) => sname,
        };
        let from_source = self
            .entry(from_key)
            .and_then(|e| e.source_file.as_deref())
            .filter(|s| !s.is_empty());
        let base_dir = match from_source {
            Some(source_file) if !is_absolute_path(&sname) => Some(dirname(source_file)),
            _ => None,
        };
        let (path, source_file) = match schema_source(&sname, base_dir) {
            SchemaSource::File(path) => (path.clone(), path),
            SchemaSource::Url(url) => match url.strip_prefix("file://") {
                // `urlopen` reads a `file:` URL from the local file system.
                Some(path) => (path.to_owned(), url),
                // PARITY (divergence): upstream fetches the schema over the network; this
                // port does not.
                None => {
                    return Err(ImportError(format!(
                        "cannot load import {imp} from {url}: remote imports are not supported"
                    )));
                }
            },
            SchemaSource::Data(text) => {
                // `hbreader` parses such a string as the YAML document itself.
                return Err(ImportError(format!(
                    "import {imp}: {text:?} is not a schema"
                )));
            }
        };
        let text =
            std::fs::read_to_string(&path).map_err(|e| ImportError(py_os_error(&e, &path)))?;
        let loaded = load_schema_definition_from_str(&text)
            .map_err(|e| ImportError(format!("loading import {imp} from {path}: {e}")))?;
        Ok(Entry {
            loaded,
            source_file: Some(source_file),
        })
    }
}

impl ImportLoader for Loader {
    type Error = ImportError;

    fn is_loaded(&self, key: &str) -> bool {
        self.entry(key).is_some()
    }

    /// `SchemaView._load_closure_import` (schemaview.py L449-478).
    fn load(
        &mut self,
        sn: &str,
        raw_import: Option<&str>,
        importer: Option<&str>,
    ) -> Result<(), ImportError> {
        let root_key = self.root_key.clone();
        let entry = match (raw_import, importer) {
            // the root schema, under a name it was not loaded with
            (None, _) | (_, None) => self.load_import(sn, &root_key)?,
            (Some(raw), Some(importer)) => {
                // an importmap or CURIE entry governs this key, or the importer has no
                // location to resolve against: resolve against the origin schema
                let importer_has_file = self
                    .entry(importer)
                    .and_then(|e| e.source_file.as_deref())
                    .is_some_and(|s| !s.is_empty());
                if self.map_import(sn)?.is_mapped(sn) || !importer_has_file {
                    self.load_import(sn, &root_key)?
                } else {
                    self.load_import(raw, importer)?
                }
            }
        };
        self.map.push((sn.to_owned(), entry));
        Ok(())
    }

    fn imports(&self, key: &str) -> Vec<String> {
        self.entry(key)
            .and_then(|e| e.loaded.schema.imports.clone())
            .unwrap_or_default()
    }
}

/// A builtin `linkml:` schema, which upstream reads from `linkml_runtime`'s own copy.
fn builtin_stand_in(name: &str) -> Result<Entry, ImportError> {
    if !BUILTIN_LINKML_SCHEMAS.contains(&name) {
        return Err(ImportError(format!(
            "[Errno 2] No such file or directory: '<linkml_runtime>/linkml_model/model/schema/{name}.yaml'"
        )));
    }
    let prefixes: serde_json::Map<String, serde_json::Value> =
        builtin_import_prefixes(&format!("linkml:{name}"))
            .unwrap_or_default()
            .iter()
            .map(|(p, r)| {
                (
                    (*p).to_owned(),
                    serde_json::json!({"prefix_prefix": p, "prefix_reference": r}),
                )
            })
            .collect();
    let mut doc = serde_json::json!({
        "id": format!("https://w3id.org/linkml/{name}"),
        "name": name,
        "prefixes": prefixes,
    });
    if name != "types" {
        doc["imports"] = serde_json::json!(["linkml:types"]);
    }
    let loaded = load_schema_definition_from_str(&doc.to_string())
        .map_err(|e| ImportError(format!("linkml:{name}: {e}")))?;
    Ok(Entry {
        loaded,
        source_file: None,
    })
}

/// The root schema and its imports closure, merged.
pub(crate) struct Merged {
    /// One schema: the root's header, every element of the closure (later schemas win), and
    /// every prefix the closure declares, so the backend can index all of them.
    pub schema: linkml_meta::SchemaDefinition,
    /// The declaration order of the merged classes, slots and attributes.
    pub slot_order: SlotOrder,
    /// `SchemaView.namespaces()`.
    pub namespaces: Vec<(String, String)>,
}

/// Load the imports closure of `root` (already patched) and merge it.
///
/// `source_file` is where the root was read from (`None` for a string, whose imports then
/// resolve against the working directory, as upstream's do).
pub(crate) fn resolve(
    root: LoadedSchema,
    source_file: Option<String>,
    loaded_name: &str,
) -> Result<Merged, ImportError> {
    let walk_from = root.schema.name.clone();
    let mut loader = Loader {
        root_key: loaded_name.to_owned(),
        map: vec![(
            loaded_name.to_owned(),
            Entry {
                loaded: root,
                source_file,
            },
        )],
        namespaces: None,
    };
    let closure = imports_closure(&walk_from, &mut loader)?;
    let namespaces = loader.namespaces().to_vec();
    Ok(merge(&loader, &closure, namespaces))
}

/// `_get_dict` over `closure`, into one schema.
fn merge(loader: &Loader, closure: &[String], namespaces: Vec<(String, String)>) -> Merged {
    let mut schema = loader.root().loaded.schema.clone();
    schema.classes = None;
    schema.slot_definitions = None;
    schema.enums = None;
    schema.types = None;
    schema.subsets = None;
    let mut slot_order = SlotOrder::default();
    let mut imports: Vec<String> = Vec::new();
    for key in closure {
        let Some(entry) = loader.entry(key) else {
            continue;
        };
        let s = &entry.loaded.schema;
        fn overlay<V: Clone>(
            into: &mut Option<std::collections::HashMap<String, V>>,
            from: Option<&std::collections::HashMap<String, V>>,
        ) {
            if let Some(from) = from {
                let into = into.get_or_insert_with(Default::default);
                for (k, v) in from {
                    into.insert(k.clone(), v.clone());
                }
            }
        }
        overlay(&mut schema.classes, s.classes.as_ref());
        overlay(&mut schema.slot_definitions, s.slot_definitions.as_ref());
        overlay(&mut schema.enums, s.enums.as_ref());
        overlay(&mut schema.types, s.types.as_ref());
        overlay(&mut schema.subsets, s.subsets.as_ref());
        slot_order.overlay(&entry.loaded.slot_order);
        push_new(&mut imports, s.imports.clone().unwrap_or_default());
    }
    schema.imports = Some(imports);

    // `namespaces()` first, then whatever else any schema in `schema_map` declares or
    // brings in, so every CURIE the backend indexes resolves; the converter the provider
    // expands CURIEs with is built from `namespaces` alone.
    let mut prefixes: Vec<(String, String)> = namespaces.clone();
    let mut add = |p: &str, r: &str| {
        if !prefixes.iter().any(|(k, _)| k == p) {
            prefixes.push((p.to_owned(), r.to_owned()));
        }
    };
    for (_, entry) in &loader.map {
        let s = &entry.loaded.schema;
        for (p, r) in own_prefixes(s, &entry.loaded.prefix_order) {
            add(&p, &r);
        }
        for map_name in s.default_curi_maps.iter().flatten() {
            for (p, r) in builtin_curi_map(map_name).unwrap_or_default() {
                add(p, r);
            }
        }
        for import in s.imports.iter().flatten() {
            for (p, r) in builtin_import_prefixes(import).unwrap_or_default() {
                add(p, r);
            }
        }
    }
    schema.prefixes = Some(
        prefixes
            .into_iter()
            .map(|(p, r)| {
                (
                    p.clone(),
                    linkml_meta::Prefix {
                        prefix_prefix: p,
                        prefix_reference: r,
                    },
                )
            })
            .collect(),
    );
    Merged {
        schema,
        slot_order,
        namespaces,
    }
}
