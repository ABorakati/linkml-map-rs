//! `linkml-map-schemaview` — A [`SchemaProvider`] backed by the pure-Rust
//! `linkml_schemaview` crate.
//!
//! # Usage
//!
//! ```no_run
//! use std::path::Path;
//! use linkml_map_schemaview::SchemaViewProvider;
//! use linkml_map_core::schema::SchemaProvider;
//!
//! let provider = SchemaViewProvider::load_from_path(
//!     Path::new("my_schema.yaml")
//! ).unwrap();
//!
//! let class = provider.get_class("Person").unwrap();
//! println!("class: {}", class.name);
//! ```

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::OnceLock;

/// The lookup tables of [`SchemaCache`] are read per row by name: a fast hash.
type FastMap<K, V> = HashMap<K, V, foldhash::fast::RandomState>;
type FastSet<K> = HashSet<K, foldhash::fast::RandomState>;

use linkml_map_core::schema::{
    ClassDef, EnumDef, PermissibleValue, RangeKind, SchemaError, SchemaProvider, SchemaResult,
    SlotDef, underscore,
};
use linkml_schemaview::Converter;
use linkml_schemaview::identifier::{Identifier, converter_from_schema};
use linkml_schemaview::schemaview::SchemaView;

mod cyaml;
mod imports;
mod libyaml;
mod pyinit;
mod schema_text;
// gate:internal — linkml-runtime's URI checks, shared with the CLI; not binding-consumed.
pub mod uri_validator;
// gate:internal — error type for the CLI; the Python binding sees it as text.
pub use imports::ImportError;
// gate:internal — schema-loading helpers for the CLI, not binding-consumed.
use schema_text::rawloader_imported;
pub use schema_text::{
    SchemaPyError, is_schema_text, is_schema_url, note_imports_load_after_rawloader,
    note_rawloader_imported, py_exception_str,
};

/// `YAMLLoader().load(text, target_class=SchemaDefinition)` of a schema document whose YAML
/// stream is named `name`, with `linkml.utils.rawloader` imported or not: the loaded
/// `SchemaDefinition` in a type-annotated JSON rendering, or the exception upstream raises,
/// as `Type: str(exc)` (see `pyinit`).
// gate:internal — differential testing helper (`examples/schema_load.rs`).
pub fn load_schema_canonical(
    text: &str,
    name: &str,
    rawloader: bool,
) -> Result<serde_json::Value, String> {
    pyinit::load_schema_definition(text, name, rawloader)
        .map(|s| pyinit::canonical(&s))
        .map_err(pyinit::LoadError::into_message)
}

/// A [`SchemaProvider`] backed by the pure-Rust `linkml_schemaview` crate.
///
/// Load with [`SchemaViewProvider::load_from_path`] or
/// [`SchemaViewProvider::from_yaml_str`].
pub struct SchemaViewProvider {
    sv: SchemaView,
    /// Build-once lookup caches over the (immutable once loaded) schema; see
    /// [`SchemaCache`].
    cache: SchemaCache,
}

/// Memoised answers to the schema queries the engine repeats for every row.
///
/// Python's `SchemaView` caches these (`lru_cache` on `induced_slot`,
/// `class_induced_slots`, `all_enums`, ...). The schema is never mutated after
/// [`SchemaViewProvider`] is constructed, so a cached answer can never go
/// stale. Classes and enums are filled lazily behind a [`OnceLock`] (lock-free
/// reads, shared across worker threads); the maps themselves are fixed at
/// construction.
struct SchemaCache {
    /// The CURIE converter of `SchemaView.namespaces()`, which `expand_curie` reads.
    converter: Converter,
    /// The source schema's own `prefixes` (after `source_schema_patches`,
    /// before `default_curi_maps` and builtin imports are merged in), as
    /// `(prefix, URI prefix)` in declaration order: the schema's half of
    /// upstream `Transformer.curie_converter`.
    own_prefixes: Vec<(String, String)>,
    class_names: Vec<String>,
    enum_names: Vec<String>,
    type_names: Vec<String>,
    enum_set: FastSet<String>,
    type_set: FastSet<String>,
    /// `None` inside: the class did not resolve; callers take the uncached path
    /// (which reports the error).
    classes: FastMap<String, OnceLock<Option<ClassCache>>>,
    enums: FastMap<String, OnceLock<Option<EnumDef>>>,
    /// `typeof` parent of each custom type, first definition wins.
    type_parents: HashMap<String, String>,
    /// `base` of each type that declares one, first definition wins.
    type_bases: HashMap<String, String>,
    schema_id: Option<String>,
    default_range: Option<String>,
    /// `SchemaProvider::tree_root_class`, resolved on first use.
    tree_root: OnceLock<Option<String>>,
    /// `SchemaProvider::classless_slot_multivalued` of every name `get_slot` finds.
    classless_multivalued: FastMap<String, bool>,
    /// The names of `SchemaView.all_slots()`, in its order (see [`SlotOrder`]).
    slot_order: Vec<String>,
    /// Each class's `attributes:` keys, in declaration order (see [`SlotOrder`]).
    class_attributes: HashMap<String, Vec<String>>,
}

/// The CURIE converter of `namespaces` (`SchemaView.namespaces()`, see `imports::Loader`).
fn namespace_converter(
    merged: &linkml_meta::SchemaDefinition,
    namespaces: &[(String, String)],
) -> Converter {
    let mut schema = merged.clone();
    schema.prefixes = Some(
        namespaces
            .iter()
            .map(|(p, r)| {
                (
                    p.clone(),
                    linkml_meta::Prefix {
                        prefix_prefix: p.clone(),
                        prefix_reference: r.clone(),
                    },
                )
            })
            .collect(),
    );
    converter_from_schema(&schema)
}

/// Everything the provider derives from one class's `ClassView`.
struct ClassCache {
    def: ClassDef,
    /// `SchemaProvider::induced_slots`, in declaration order.
    slots: Vec<SlotDef>,
    /// Slot name to the index of the first induced slot of that name.
    slot_index: FastMap<String, usize>,
    /// `SchemaProvider::identifier_slot` (`identifier` or `key`).
    key_or_identifier: Option<SlotDef>,
    /// `SchemaProvider::identifier_slot_without_key`.
    identifier_name: Option<String>,
    abstract_or_mixin: bool,
    ordered_slots: Vec<String>,
    /// `SchemaProvider::undefined_class_slot`.
    undefined_slot: Option<String>,
}

// ── Constructors ──────────────────────────────────────────────────────────────

impl SchemaViewProvider {
    /// Wrap a `SchemaView` holding the merged imports closure, building the [`SchemaCache`].
    /// `own_prefixes` are the source schema's own prefixes
    /// ([`SchemaCache::own_prefixes`]), `converter` that of `SchemaView.namespaces()`, and
    /// `slot_order` the declaration order of the merged classes, slots and attributes.
    fn new(
        sv: SchemaView,
        own_prefixes: Vec<(String, String)>,
        slot_order: SlotOrder,
        converter: Converter,
    ) -> Self {
        let class_order: Vec<String> = slot_order.classes.iter().map(|(c, _)| c.clone()).collect();
        let class_attributes: HashMap<String, Vec<String>> =
            slot_order.classes.iter().cloned().collect();
        let mut p = Self {
            cache: SchemaCache {
                converter,
                own_prefixes,
                class_names: Vec::new(),
                enum_names: Vec::new(),
                type_names: Vec::new(),
                enum_set: FastSet::default(),
                type_set: FastSet::default(),
                classes: FastMap::default(),
                enums: FastMap::default(),
                type_parents: HashMap::new(),
                type_bases: HashMap::new(),
                schema_id: None,
                default_range: None,
                tree_root: OnceLock::new(),
                classless_multivalued: FastMap::default(),
                slot_order: slot_order.all_slots(),
                class_attributes,
            },
            sv,
        };
        let class_names = p.all_class_names_internal(&class_order);
        let enum_names = p.all_enum_names_internal();
        let type_names = p.all_type_names_internal();
        p.cache.enum_set = enum_names.iter().cloned().collect();
        p.cache.type_set = type_names.iter().cloned().collect();
        p.cache.classes = class_names
            .iter()
            .map(|n| (n.clone(), OnceLock::new()))
            .collect();
        p.cache.enums = enum_names
            .iter()
            .map(|n| (n.clone(), OnceLock::new()))
            .collect();
        p.cache.type_parents = p.collect_type_field(|t| t.typeof_.as_ref());
        p.cache.type_bases = p.collect_type_field(|t| t.base.as_ref());
        p.cache.schema_id = p.sv.primary_schema().map(|s| s.id);
        p.cache.default_range = p.sv.primary_schema().and_then(|s| s.default_range);
        p.cache.classless_multivalued = p.collect_classless_multivalued();
        p.cache.class_names = class_names;
        p.cache.enum_names = enum_names;
        p.cache.type_names = type_names;
        p
    }

    /// Load a LinkML schema YAML from a file path, with its imports closure.
    ///
    /// Local imports resolve as upstream's `SchemaView` resolves them: relative to the
    /// importing schema's file, with `.yaml` appended, CURIEs expanded through the schemas'
    /// prefixes (see [`imports`]); `linkml:` imports read the vendored metamodel schemas, and
    /// `http(s):` ones are fetched.
    pub fn load_from_path(path: &Path) -> anyhow::Result<Self> {
        Self::load_from_path_with_patch(path, None)
    }

    /// Load a LinkML schema YAML from a file path, applying an optional
    /// `source_schema_patches` block (LinkML-shaped JSON) before the schema is
    /// indexed. See [`apply_schema_patch_to_definition`].
    pub fn load_from_path_with_patch(
        path: &Path,
        patch: Option<&serde_json::Value>,
    ) -> anyhow::Result<Self> {
        // PARITY: `SchemaView(source)` takes a string `hbreader` deems data for the schema
        // document itself (see [`schema_text`]).
        let source = path.to_string_lossy();
        // PARITY: `Loader._read_source` swaps a `URI_TO_LOCAL` key for linkml_runtime's own copy
        // of the metamodel schema before `hbread` looks at it (`loaders/loader_root.py`
        // L185-188). Its imports are all `linkml:` CURIEs, so the `source_file` upstream records
        // (the file's path in the installed package) is never read.
        if let Some(name) = linkml_map_core::schema::imports::uri_to_local(&source) {
            let text =
                linkml_map_core::schema::imports::builtin_schema_text(name).unwrap_or_default();
            let loaded = load_schema_definition_from_str(text)
                .map_err(|e| anyhow::anyhow!("failed to parse schema YAML: {}", e))?;
            return Self::from_loaded(loaded, None, patch);
        }
        if is_schema_text(&source) {
            return Self::load_schema_text(&source, patch);
        }
        if is_schema_url(&source) {
            return Self::load_schema_url(&source, patch);
        }
        let loaded = load_schema_definition_from_path(path).map_err(|e| {
            // An exception of upstream's own is kept as the root cause.
            if e.is::<SchemaYamlError>() || e.is::<SchemaPyError>() {
                e.context(format!("failed to load schema from {}", path.display()))
            } else {
                anyhow::anyhow!("failed to load schema from {}: {}", path.display(), e)
            }
        })?;
        Self::from_loaded(loaded, Some(path.to_string_lossy().into_owned()), patch)
    }

    /// `SchemaView(text)` of a string that is the schema document: it has no `source_file`,
    /// so its imports resolve against the working directory, and YAML marks name the stream
    /// `<file>`.
    fn load_schema_text(text: &str, patch: Option<&serde_json::Value>) -> anyhow::Result<Self> {
        if text.is_empty() {
            return Err(schema_text::empty_source_error().into());
        }
        let loaded = load_schema_document(text, "<file>", rawloader_imported())?;
        Self::from_loaded(loaded, None, patch)
    }

    /// `SchemaView(url)`: `hbopen`'s URL branch (`hbreader/__init__.py` L177-196) reads the
    /// document with `urlopen`, and the URL it was read from (after redirects) is its
    /// `source_file`, against which its imports resolve.
    fn load_schema_url(url: &str, patch: Option<&serde_json::Value>) -> anyhow::Result<Self> {
        // `urlopen`, `file:` URLs included (`FileHandler`, which wraps an `OSError` in
        // `URLError` and refuses a host that is not this one).
        let fetched = schema_text::open_url(url)?;
        let (text, location) = (fetched.text, fetched.url);
        let loaded = load_schema_document(&text, &location, rawloader_imported())?;
        Self::from_loaded(loaded, Some(location), patch)
    }

    /// Load a LinkML schema from a YAML string.
    pub fn from_yaml_str(yaml: &str) -> anyhow::Result<Self> {
        Self::from_yaml_str_with_patch(yaml, None)
    }

    /// Load a LinkML schema from a YAML string, applying an optional
    /// `source_schema_patches` block before indexing.
    pub fn from_yaml_str_with_patch(
        yaml: &str,
        patch: Option<&serde_json::Value>,
    ) -> anyhow::Result<Self> {
        let loaded = load_schema_definition_from_str(yaml)
            .map_err(|e| anyhow::anyhow!("failed to parse schema YAML: {}", e))?;
        Self::from_loaded(loaded, None, patch)
    }

    /// Apply `patch`, note the schema's own prefixes, load and merge its imports closure
    /// (see [`imports`]) and index the result.
    ///
    /// `source_file` is the path the schema was read from: relative imports resolve against
    /// its directory (against the working directory without one).
    ///
    /// # Errors
    /// The patch does not apply, an import cannot be loaded ([`ImportError`]), or the backend
    /// rejects the merged schema.
    fn from_loaded(
        loaded: LoadedSchema,
        source_file: Option<String>,
        patch: Option<&serde_json::Value>,
    ) -> anyhow::Result<Self> {
        let LoadedSchema {
            mut schema,
            mut prefix_order,
            mut slot_order,
        } = loaded;
        // `SchemaView.schema_map = {schema.name: schema}` is keyed before any patch.
        let loaded_name = schema.name.clone();
        if let Some(patch) = patch {
            apply_schema_patch_to_definition(&mut schema, patch)?;
            // `schema.prefixes[pname] = ...`: a new prefix goes last.
            if let Some(serde_json::Value::Object(prefixes)) = patch.get("prefixes") {
                for name in prefixes.keys() {
                    if !prefix_order.contains(name) {
                        prefix_order.push(name.clone());
                    }
                }
            }
            slot_order.apply_patch(patch);
        }
        let own_prefixes = own_prefixes(&schema, &prefix_order);
        let merged = imports::resolve(
            LoadedSchema {
                schema,
                prefix_order,
                slot_order,
            },
            source_file,
            &loaded_name,
        )?;
        let converter = namespace_converter(&merged.schema, &merged.namespaces);

        let mut sv = SchemaView::new();
        sv.add_schema(merged.schema)
            .map_err(|e| anyhow::anyhow!("SchemaView::add_schema failed: {}", e))?;

        Ok(Self::new(sv, own_prefixes, merged.slot_order, converter))
    }
}

// ── source_schema_patches support ──────────────────────────────────────────────

/// A schema definition as loaded, before `default_curi_maps` and builtin imports are merged in,
/// with the declaration order the backend's hash maps lose.
#[derive(Clone)]
struct LoadedSchema {
    schema: linkml_meta::SchemaDefinition,
    /// Its `prefixes` keys in declaration order (`SchemaDefinition.prefixes` is a `HashMap`).
    prefix_order: Vec<String>,
    slot_order: SlotOrder,
}

/// The declaration order of a schema's top-level slots and of its classes' attributes, which
/// `SchemaView.all_slots()` follows (the backend keeps both in hash maps), and of its classes,
/// which `SchemaView.all_classes()` follows.
#[derive(Default, Clone)]
struct SlotOrder {
    /// `slots:` keys, in order.
    slots: Vec<String>,
    /// `classes:` keys, in order, each with its `attributes:` keys, in order.
    classes: Vec<(String, Vec<String>)>,
}

/// The names of a LinkML collection: the keys of a mapping, or the names of a list's items
/// (a bare name, or an object's `name`), in order.
fn names_in_order(value: Option<&serde_json::Value>) -> Vec<String> {
    match value {
        Some(serde_json::Value::Object(map)) => map.keys().cloned().collect(),
        Some(serde_json::Value::Array(items)) => items
            .iter()
            .filter_map(|item| match item {
                serde_json::Value::String(name) => Some(name.clone()),
                other => other.get("name")?.as_str().map(str::to_owned),
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Append to `names` each of `new` it lacks: a Python `dict` keeps the position of a key it
/// already has and puts a new one last.
fn push_new(names: &mut Vec<String>, new: Vec<String>) {
    for name in new {
        if !names.contains(&name) {
            names.push(name);
        }
    }
}

impl SlotOrder {
    /// The order of `schema` (a loaded YAML document).
    fn of(schema: &serde_json::Value) -> Self {
        let classes = schema.get("classes");
        Self {
            slots: names_in_order(schema.get("slots")),
            classes: names_in_order(classes)
                .into_iter()
                .map(|class| {
                    let class_value = match classes {
                        Some(serde_json::Value::Object(map)) => map.get(&class),
                        Some(serde_json::Value::Array(items)) => items
                            .iter()
                            .find(|item| item.get("name").and_then(|n| n.as_str()) == Some(&class)),
                        _ => None,
                    };
                    let attributes = names_in_order(class_value.and_then(|c| c.get("attributes")));
                    (class, attributes)
                })
                .collect(),
        }
    }

    /// The order after `apply_schema_patch` (`utils/schema_patch.py`): a new class, attribute or
    /// slot is added to its dict, so it goes last.
    fn apply_patch(&mut self, patch: &serde_json::Value) {
        for (class, attributes) in SlotOrder::of(patch).classes {
            match self.classes.iter_mut().find(|(name, _)| *name == class) {
                Some((_, existing)) => push_new(existing, attributes),
                None => self.classes.push((class, attributes)),
            }
        }
        push_new(&mut self.slots, names_in_order(patch.get("slots")));
    }

    /// The order after `{**self, **later}` (`SchemaView._get_dict`): a name keeps the position
    /// it first had, and a class the attributes of its last definition.
    fn overlay(&mut self, later: &SlotOrder) {
        push_new(&mut self.slots, later.slots.clone());
        for (class, attributes) in &later.classes {
            match self.classes.iter_mut().find(|(name, _)| name == class) {
                Some((_, existing)) => existing.clone_from(attributes),
                None => self.classes.push((class.clone(), attributes.clone())),
            }
        }
    }

    /// The names of `SchemaView.all_slots()`, in its order: the top-level slots, then each
    /// class's attributes that no earlier entry names.
    fn all_slots(self) -> Vec<String> {
        let mut names = self.slots;
        for (_, attributes) in self.classes {
            push_new(&mut names, attributes);
        }
        names
    }
}

/// The schema document `SchemaView(source)` reads (`hbread(source)`) and the location it was
/// read from: linkml_runtime's own copy of a metamodel schema its `URI_TO_LOCAL` names,
/// `source` itself when it is the document ([`is_schema_text`]), the URL it was read from
/// when it is one ([`is_schema_url`]), else the file `source` names.
///
/// # Errors
/// The exception upstream raises reading the document, as `Type: str(exc)`.
// gate:internal — schema loading for `derive-schema` and `invert`.
pub fn read_schema_source(source: &str) -> Result<(String, Option<String>), SchemaPyError> {
    // `Loader._read_source` swaps a `URI_TO_LOCAL` key for linkml_runtime's own copy of the
    // metamodel schema first (see `load_from_path_with_patch`); its imports are all `linkml:`
    // CURIEs, so its `source_file` is never read.
    if let Some(name) = linkml_map_core::schema::imports::uri_to_local(source) {
        let text = linkml_map_core::schema::imports::builtin_schema_text(name).unwrap_or_default();
        return Ok((text.to_owned(), None));
    }
    if source.is_empty() {
        return Err(schema_text::empty_source_error());
    }
    if is_schema_text(source) {
        return Ok((source.to_owned(), None));
    }
    if is_schema_url(source) {
        let fetched = schema_text::open_url(source)?;
        return Ok((fetched.text, Some(fetched.url)));
    }
    // `hbopen` opens the file by its absolute path, which is the path its error names.
    let text = std::fs::read_to_string(source).map_err(|e| {
        let message = linkml_map_core::schema::imports::py_os_error(
            &e,
            &linkml_map_core::schema::imports::abspath(source),
        );
        let class = linkml_map_core::schema::imports::exception_class(&message);
        SchemaPyError(format!("{}: {message}", class.unwrap_or("OSError")))
    })?;
    Ok((text, Some(source.to_owned())))
}

fn load_schema_definition_from_path(path: &Path) -> anyhow::Result<LoadedSchema> {
    let yaml = std::fs::read_to_string(path)?;
    load_schema_document(&yaml, &path.to_string_lossy(), rawloader_imported())
}

/// `YAMLLoader().load(text, target_class=SchemaDefinition)` of the schema document read from
/// `location` (a path or URL; `<file>` for text given in place of one), as linkml-runtime
/// loads it (see [`pyinit`]): the YAML marks name the stream after the location's last
/// segment (`os.path.relpath(source_file, base_path)`, where `hbopen` makes `base_path` the
/// file's own directory).
///
/// `rawloader` says whether `linkml.utils.rawloader` has been imported (see [`schema_text`]).
///
/// # Errors
/// The exception upstream raises ([`SchemaYamlError`] or [`SchemaPyError`]), or the schema
/// backend cannot read the `SchemaDefinition` built.
pub(crate) fn load_schema_document(
    text: &str,
    location: &str,
    rawloader: bool,
) -> anyhow::Result<LoadedSchema> {
    let name = location.rsplit('/').next().unwrap_or(location);
    let schema =
        pyinit::load_schema_definition(text, name, rawloader).map_err(|e| -> anyhow::Error {
            match e {
                pyinit::LoadError::Yaml(m) => SchemaYamlError(m).into(),
                pyinit::LoadError::Construct(m) => SchemaPyError(m).into(),
            }
        })?;
    // PARITY: the backend reads the `SchemaDefinition` as linkml-runtime built it, with the
    // values its `__post_init__` coerced (a `description: 5` is the string `'5'`).
    loaded_schema_from_value(pyinit::to_json(&schema))
        .map_err(|e| anyhow::anyhow!("failed to parse schema YAML: {}", e))
}

/// What linkml-runtime raises loading the schema document `text` from a stream named `name`
/// (see [`load_schema_document`]), as `Type: str(exc)`; `None` when it loads.
// gate:internal — schema loading helper.
pub fn schema_document_error(text: &str, name: &str) -> Option<String> {
    schema_document_json(text, name).err()
}

/// The `SchemaDefinition` linkml-runtime loads from the schema document `text`, read from a
/// stream named `name`, as JSON (its fields that are set), or the exception it raises, as
/// `Type: str(exc)` (see [`load_schema_document`]).
///
/// # Errors
/// The exception upstream raises.
// gate:internal — wiring for the CLI and bindings (`set_schema_loader`).
pub fn schema_document_json(text: &str, name: &str) -> Result<serde_json::Value, String> {
    pyinit::load_schema_definition(text, name, rawloader_imported())
        .map(|schema| pyinit::to_json(&schema))
        .map_err(pyinit::LoadError::into_message)
}

/// A schema file that `yaml.load(..., DupCheckYamlLoader)` rejects: the last line of
/// upstream's traceback, `Type: str(exc)` (see [`cyaml`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaYamlError(pub String);

impl std::fmt::Display for SchemaYamlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SchemaYamlError {}

/// What `yaml.load(StringIO(text), DupCheckYamlLoader)` raises for a stream named `name`,
/// as `Type: str(exc)`; `None` when the text loads (see [`cyaml`]).
// gate:internal — schema loading helper, used by the YAML differential example.
pub fn schema_yaml_error(text: &str, name: &str) -> Option<String> {
    cyaml::check(text, name)
}

fn load_schema_definition_from_str(yaml: &str) -> anyhow::Result<LoadedSchema> {
    loaded_schema_from_value(serde_yaml::from_str(yaml)?)
}

/// The schema backend's reading of the schema `value` (LinkML-shaped JSON).
fn loaded_schema_from_value(mut value: serde_json::Value) -> anyhow::Result<LoadedSchema> {
    normalise_python_compatible_metaslots(&mut value, false);
    let prefix_order = value
        .get("prefixes")
        .and_then(serde_json::Value::as_object)
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    let slot_order = SlotOrder::of(&value);
    let schema: linkml_meta::SchemaDefinition = serde_json::from_value(value)?;
    Ok(LoadedSchema {
        schema,
        prefix_order,
        slot_order,
    })
}

/// The schema's own prefixes as `(prefix_prefix, prefix_reference)`, in
/// `order` (any not listed there follow, sorted, so the result is
/// deterministic).
fn own_prefixes(schema: &linkml_meta::SchemaDefinition, order: &[String]) -> Vec<(String, String)> {
    let Some(prefixes) = schema.prefixes.as_ref() else {
        return Vec::new();
    };
    let mut keys: Vec<&String> = order.iter().filter(|k| prefixes.contains_key(*k)).collect();
    let mut rest: Vec<&String> = prefixes.keys().filter(|k| !order.contains(k)).collect();
    rest.sort();
    keys.extend(rest);
    keys.into_iter()
        .map(|k| {
            let p = &prefixes[k];
            (p.prefix_prefix.clone(), p.prefix_reference.clone())
        })
        .collect()
}

// ── builtin prefix resolution (default_curi_maps + builtin `linkml:` imports) ────
//
// The vendored `linkml_schemaview` backend never reads `default_curi_maps`, and it does not
// resolve imports. Its `converter_from_schemas` (identifier.rs) only registers prefixes declared
// inline under `schema.prefixes`, plus a hardcoded `rdfs`/`rdf`/`dcterms` fallback, so
// `add_schema` fails with `CurieError(NotFound("schema"))` on a `slot_uri: schema:...` whose
// prefix only `default_curi_maps: [semweb_context]` or `imports: [linkml:types]` supplies (see
// `tests/golden/flattening`).
//
// Upstream reads them in `SchemaView.namespaces()` (`utils/schemaview.py` L610-625), which
// `expand_curie` uses: the root schema's `default_curi_maps` through `Namespaces.add_prefixmap`
// (which adds a prefix only `elif k not in self`), then the `prefixes` of every schema in
// `schema_map`, the shipped `types.yaml` included, each replacing an earlier binding.
// `imports::resolve` loads the closure (the `linkml:` schemas from the vendored copies), rebuilds
// that mapping, and also hands the backend every prefix any loaded schema declares or brings in,
// so that indexing succeeds. `linkml_map_core::schema::imports::builtin_curi_map` holds the
// `default_curi_maps` contribution.

fn normalise_python_compatible_metaslots(value: &mut serde_json::Value, in_examples: bool) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, child) in map.iter_mut() {
                if key == "deprecated"
                    && let Some(b) = child.as_bool()
                {
                    *child = serde_json::Value::String(b.to_string());
                    continue;
                }
                if key == "in_subset" && child.is_string() {
                    *child = serde_json::Value::Array(vec![child.clone()]);
                    continue;
                }
                // An `Extension` (or `Annotation`) linkml-runtime builds without a value has
                // `value: None`, which the backend's required `extension_value` reads as null.
                if (key == "extensions" || key == "annotations")
                    && let Some(entries) = child.as_object_mut()
                {
                    for entry in entries.values_mut() {
                        if let Some(fields) = entry.as_object_mut()
                            && fields.contains_key("tag")
                            && !fields.contains_key("value")
                        {
                            fields.insert("value".to_owned(), serde_json::Value::Null);
                        }
                    }
                }
                if in_examples && key == "value" && !child.is_string() && !child.is_object() {
                    *child = serde_json::Value::String(match child {
                        serde_json::Value::Null => String::new(),
                        serde_json::Value::Bool(b) => b.to_string(),
                        serde_json::Value::Number(n) => n.to_string(),
                        serde_json::Value::Array(_) | serde_json::Value::Object(_) => {
                            unreachable!()
                        }
                        serde_json::Value::String(_) => unreachable!(),
                    });
                    continue;
                }
                normalise_python_compatible_metaslots(child, key == "examples");
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                normalise_python_compatible_metaslots(item, in_examples);
            }
        }
        _ => {}
    }
}

type JsonMap = serde_json::Map<String, serde_json::Value>;

/// Apply a `source_schema_patches` block (LinkML-shaped JSON) to a parsed
/// [`linkml_meta::SchemaDefinition`] in place.
///
/// Mirrors the Python `linkml_map.utils.schema_patch.apply_schema_patch`
/// semantics: it is **additive** — append `slots`, create-or-update `attributes`,
/// `classes`, `slots`, `enums`, `types`, `subsets`; append unique `imports`; set
/// `prefixes`; and set the scalar header fields (`id`, `name`, `description`,
/// `default_prefix`). Its main use is augmenting auto-generated source schemas
/// (which lack foreign-key `range`s) so object joins resolve.
///
/// Implemented as a serde_json round-trip so it stays faithful to the metamodel
/// without enumerating every field by hand.
pub fn apply_schema_patch_to_definition(
    schema: &mut linkml_meta::SchemaDefinition,
    patch: &serde_json::Value,
) -> anyhow::Result<()> {
    if patch.is_null() {
        return Ok(());
    }
    // PARITY: `if field in patch` tests a `str` in a `bytes`, which raises.
    if patch
        .as_object()
        .is_some_and(|o| linkml_map_core::datamodel::bytes_marker(o).is_some())
    {
        return Err(anyhow::anyhow!(
            "TypeError: a bytes-like object is required, not 'str'"
        ));
    }
    let patch_obj = patch
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("source_schema_patches must be a mapping/object"))?;

    let mut doc = serde_json::to_value(&*schema)
        .map_err(|e| anyhow::anyhow!("failed to serialise source schema for patching: {e}"))?;
    {
        let doc_obj = doc
            .as_object_mut()
            .ok_or_else(|| anyhow::anyhow!("source schema did not serialise to a JSON object"))?;
        merge_schema_patch(doc_obj, patch_obj);
    }
    *schema = serde_json::from_value(doc)
        .map_err(|e| anyhow::anyhow!("failed to apply source_schema_patches: {e}"))?;
    Ok(())
}

fn merge_schema_patch(doc: &mut JsonMap, patch: &JsonMap) {
    use serde_json::Value;

    // Scalar header fields: set.
    for field in ["id", "name", "description", "default_prefix"] {
        if let Some(v) = patch.get(field) {
            doc.insert(field.to_string(), v.clone());
        }
    }

    // imports: append unique.
    if let Some(Value::Array(imports)) = patch.get("imports") {
        let arr = doc
            .entry("imports".to_string())
            .or_insert_with(|| Value::Array(Vec::new()));
        // `SchemaDefinition` serialises a one-element list as its element.
        if let Value::String(single) = arr {
            *arr = Value::Array(vec![Value::String(std::mem::take(single))]);
        }
        if let Some(a) = arr.as_array_mut() {
            for imp in imports {
                if !a.contains(imp) {
                    a.push(imp.clone());
                }
            }
        }
    }

    // prefixes: create-or-set per prefix.
    if let Some(Value::Object(prefixes)) = patch.get("prefixes") {
        let target = doc
            .entry("prefixes".to_string())
            .or_insert_with(|| Value::Object(JsonMap::new()));
        if let Some(t) = target.as_object_mut() {
            for (name, pdef) in prefixes {
                t.insert(name.clone(), pdef.clone());
            }
        }
    }

    // classes: create-or-merge, with slot append + attribute merge.
    if let Some(Value::Object(classes)) = patch.get("classes") {
        let target = doc
            .entry("classes".to_string())
            .or_insert_with(|| Value::Object(JsonMap::new()));
        if let Some(t) = target.as_object_mut() {
            for (cname, cpatch) in classes {
                let entry = t
                    .entry(cname.clone())
                    .or_insert_with(|| Value::Object(named_object(cname)));
                merge_class_patch(entry, cpatch);
            }
        }
    }

    // Simple create-or-update definition maps. The patch uses LinkML names; the
    // serialised SchemaDefinition names top-level slots `slot_definitions`
    // (serde alias `slots`), so map that one key. The rest match 1:1.
    for (patch_key, doc_key) in [
        ("slots", "slot_definitions"),
        ("enums", "enums"),
        ("types", "types"),
        ("subsets", "subsets"),
    ] {
        if let Some(Value::Object(items)) = patch.get(patch_key) {
            let target = doc
                .entry(doc_key.to_string())
                .or_insert_with(|| Value::Object(JsonMap::new()));
            if let Some(t) = target.as_object_mut() {
                for (name, pdef) in items {
                    match t.get_mut(name) {
                        Some(existing) => set_fields(existing, pdef),
                        None => {
                            let mut created = Value::Object(named_object(name));
                            set_fields(&mut created, pdef);
                            t.insert(name.clone(), created);
                        }
                    }
                }
            }
        }
    }
}

fn merge_class_patch(class: &mut serde_json::Value, cpatch: &serde_json::Value) {
    use serde_json::Value;
    let (Some(cobj), Some(cp)) = (class.as_object_mut(), cpatch.as_object()) else {
        return;
    };
    for (key, val) in cp {
        match key.as_str() {
            "slots" => {
                let arr = cobj
                    .entry("slots".to_string())
                    .or_insert_with(|| Value::Array(Vec::new()));
                if let (Some(a), Some(ps)) = (arr.as_array_mut(), val.as_array()) {
                    for s in ps {
                        if !a.contains(s) {
                            a.push(s.clone());
                        }
                    }
                }
            }
            "attributes" => {
                let attrs = cobj
                    .entry("attributes".to_string())
                    .or_insert_with(|| Value::Object(JsonMap::new()));
                if let (Some(am), Some(pm)) = (attrs.as_object_mut(), val.as_object()) {
                    for (an, ad) in pm {
                        match am.get_mut(an) {
                            Some(existing) => set_fields(existing, ad),
                            None => {
                                let mut created = Value::Object(named_object(an));
                                set_fields(&mut created, ad);
                                am.insert(an.clone(), created);
                            }
                        }
                    }
                }
            }
            // Other class-level fields (is_a, mixins, tree_root, ...) are set.
            _ => {
                cobj.insert(key.clone(), val.clone());
            }
        }
    }
}

/// Shallow-set each field from `patch` onto `target` (mirrors Python `setattr`).
fn set_fields(target: &mut serde_json::Value, patch: &serde_json::Value) {
    if let (Some(t), Some(p)) = (target.as_object_mut(), patch.as_object()) {
        for (k, v) in p {
            t.insert(k.clone(), v.clone());
        }
    }
}

/// A fresh JSON object carrying the required `name` field.
fn named_object(name: &str) -> JsonMap {
    let mut m = JsonMap::new();
    m.insert(
        "name".to_string(),
        serde_json::Value::String(name.to_string()),
    );
    m
}

// ── Internal helpers ──────────────────────────────────────────────────────────

impl SchemaViewProvider {
    /// The class names of the merged closure in `SchemaView.all_classes()` order (`order`); any
    /// the declaration order missed follow, sorted.
    fn all_class_names_internal(&self, order: &[String]) -> Vec<String> {
        let mut names = Vec::new();
        self.sv.with_schema_definitions(|schemas| {
            for schema in schemas.values() {
                if let Some(classes) = &schema.classes {
                    names.extend(order.iter().filter(|n| classes.contains_key(*n)).cloned());
                    let mut rest: Vec<String> = classes
                        .keys()
                        .filter(|n| !order.contains(n))
                        .cloned()
                        .collect();
                    rest.sort();
                    names.extend(rest);
                }
            }
        });
        names
    }

    /// [`SchemaProvider::classless_slot_multivalued`] of every top-level slot and attribute name.
    ///
    /// PARITY: linkml_runtime `schemaview.py`. `get_slot(name)` (L875-899) is the top-level
    /// definition, else the one attribute of that name, else (several classes declare it) the
    /// stub `SlotDefinition(name)`. `induced_slot(name, None)` (L1887-1898) then walks
    /// `slot_ancestors(name)` (reflexive, `is_a` and `mixins`, parents read through `get_slot`) and
    /// copies each truthy inheritable metaslot of an ancestor's top-level definition
    /// (`get_slot(anc, attributes=False)`) onto the copy, so `multivalued` is true when the slot
    /// itself or any such ancestor says so.
    fn collect_classless_multivalued(&self) -> FastMap<String, bool> {
        type Def = linkml_meta::SlotDefinition;
        self.sv.with_schema_definitions(|schemas| {
            let mut top_level: HashMap<&str, &Def> = HashMap::new();
            let mut attributes: HashMap<&str, Vec<&Def>> = HashMap::new();
            for schema in schemas.values() {
                for (name, def) in schema.slot_definitions.iter().flatten() {
                    top_level.insert(name, def);
                }
                for class in schema.classes.iter().flat_map(|m| m.values()) {
                    for (name, def) in class.attributes.iter().flatten() {
                        attributes.entry(name).or_default().push(def);
                    }
                }
            }
            // `get_slot(name)`: `None` inside for the ambiguous stub, which has no field set.
            let get_slot = |name: &str| -> Option<Option<&Def>> {
                if let Some(def) = top_level.get(name) {
                    return Some(Some(*def));
                }
                match attributes.get(name).map(Vec::as_slice) {
                    Some([def]) => Some(Some(*def)),
                    Some([_, _, ..]) => Some(None),
                    _ => None,
                }
            };
            let multivalued = |def: Option<&Def>| def.is_some_and(|d| d.multivalued == Some(true));
            let names = top_level.keys().chain(attributes.keys()).copied();
            names
                .map(|name| {
                    let mut seen = HashSet::from([name]);
                    let mut todo = vec![name];
                    let mut found = get_slot(name)
                        .flatten()
                        .is_some_and(|d| multivalued(Some(d)));
                    while let Some(current) = todo.pop() {
                        found |= multivalued(top_level.get(current).copied());
                        let Some(Some(def)) = get_slot(current) else {
                            continue;
                        };
                        let parents = def.mixins.iter().flatten().chain(def.is_a.as_ref());
                        for parent in parents {
                            if seen.insert(parent.as_str()) {
                                todo.push(parent.as_str());
                            }
                        }
                    }
                    (name.to_owned(), found)
                })
                .collect()
        })
    }

    /// Collect all enum names across all loaded schemas.
    fn all_enum_names_internal(&self) -> Vec<String> {
        let mut names = Vec::new();
        self.sv.with_schema_definitions(|schemas| {
            for schema in schemas.values() {
                if let Some(enums) = &schema.enums {
                    for name in enums.keys() {
                        names.push(name.clone());
                    }
                }
            }
        });
        names
    }

    /// The type names of the merged imports closure.
    ///
    /// PARITY: `SchemaView.all_types()` is `_get_dict(TYPES, imports=True)` over the imports
    /// closure, so the builtin types are types exactly when the closure holds `linkml:types`
    /// (every other builtin `linkml:` schema imports it), read from its `types.yaml`. Without
    /// it, `string` is no type (upstream `map_object` then looks a class derivation up for it).
    fn all_type_names_internal(&self) -> Vec<String> {
        let mut names = Vec::new();
        self.sv.with_schema_definitions(|schemas| {
            for schema in schemas.values() {
                if let Some(types) = &schema.types {
                    names.extend(types.keys().cloned());
                }
            }
        });
        names
    }

    /// Classify a range name string into a `RangeKind` by checking whether
    /// it matches a known class, enum, or type across loaded schemas.
    ///
    /// Resolution order: class > enum > type > None.
    fn classify_range(&self, range_name: &str) -> RangeKind {
        // Check classes first
        let mut is_class = false;
        let mut is_enum = false;
        let mut is_type = false;

        self.sv.with_schema_definitions(|schemas| {
            for schema in schemas.values() {
                if schema
                    .classes
                    .as_ref()
                    .map(|m| m.contains_key(range_name))
                    .unwrap_or(false)
                {
                    is_class = true;
                }
                if schema
                    .enums
                    .as_ref()
                    .map(|m| m.contains_key(range_name))
                    .unwrap_or(false)
                {
                    is_enum = true;
                }
                if schema
                    .types
                    .as_ref()
                    .map(|m| m.contains_key(range_name))
                    .unwrap_or(false)
                {
                    is_type = true;
                }
            }
        });

        if is_class {
            RangeKind::Class(range_name.to_owned())
        } else if is_enum {
            RangeKind::Enum(range_name.to_owned())
        } else if is_type {
            RangeKind::Type(range_name.to_owned())
        } else {
            // PARITY: a builtin name such as `integer` is a type only when the imports closure
            // holds `linkml:types` (`range in sv.all_types()` upstream); without it, it is
            // nothing, so values of the slot are neither coerced nor read as numbers.
            RangeKind::None
        }
    }

    /// Convert a `SlotView` (merged effective slot) into our `SlotDef`.
    fn slot_view_to_def(&self, slot_view: &linkml_schemaview::schemaview::SlotView) -> SlotDef {
        let def = slot_view.definition();

        // -- range --
        // PARITY: `SchemaView.induced_slot` falls back to the schema's
        // `default_range` for a slot that declares no range.
        let range = match def.range.as_deref().or(self.cache.default_range.as_deref()) {
            Some(r) => self.classify_range(r),
            None => RangeKind::None,
        };

        // -- multivalued / required / identifier / key --
        let multivalued = def.multivalued.unwrap_or(false);
        let required = def.required.unwrap_or(false);
        let identifier = def.identifier.unwrap_or(false);
        let key = def.key.unwrap_or(false);

        // -- unit: capture the metaslot scheme, mirroring Python's UnitSystem
        //    dispatch (ucum_code → UCUM, iec61360code → IEC61360, else pint). --
        let unit = def.unit.as_ref().and_then(|u| {
            use linkml_map_core::schema::{UnitRef, UnitSystem};
            if let Some(c) = u.ucum_code.clone() {
                Some(UnitRef {
                    code: c,
                    system: UnitSystem::Ucum,
                })
            } else if let Some(c) = u.iec61360code.clone() {
                Some(UnitRef {
                    code: c,
                    system: UnitSystem::Iec61360,
                })
            } else if let Some(c) = u.symbol.clone() {
                Some(UnitRef {
                    code: c,
                    system: UnitSystem::Other,
                })
            } else if let Some(c) = u.abbreviation.clone() {
                Some(UnitRef {
                    code: c,
                    system: UnitSystem::Other,
                })
            } else {
                u.descriptive_name.clone().map(|c| UnitRef {
                    code: c,
                    system: UnitSystem::Other,
                })
            }
        });

        // -- any_of enums: scan any_of branches for enum ranges --
        let any_of_enums = self.collect_any_of_enums(def);

        // -- inlined / inlined_as_list (needed for inverse-spec derivation) --
        let inlined = def.inlined.unwrap_or(false);
        let inlined_as_list = def.inlined_as_list.unwrap_or(false);

        SlotDef {
            name: slot_view.name.clone(),
            range,
            multivalued,
            inlined,
            inlined_as_list,
            required,
            identifier,
            key,
            unit,
            any_of_enums,
        }
    }

    /// Scan the `any_of` expressions on a slot definition and return the names
    /// of any enum ranges found there.
    fn collect_any_of_enums(&self, def: &linkml_meta::SlotDefinition) -> Vec<String> {
        let mut result = Vec::new();
        let Some(any_of) = &def.any_of else {
            return result;
        };
        let enum_names = &self.cache.enum_set;
        for expr in any_of {
            if let Some(range) = &expr.range
                && enum_names.contains(range.as_str())
            {
                result.push(range.clone());
            }
        }
        result
    }

    /// Fetch a `ClassView` by simple name using the SchemaView.
    fn get_class_view(
        &self,
        class_name: &str,
    ) -> SchemaResult<linkml_schemaview::classview::ClassView> {
        self.sv
            .get_class(
                &Identifier::Name(class_name.to_owned()),
                &self.cache.converter,
            )
            .map_err(|e| SchemaError::Other(format!("{e:?}")))?
            .ok_or_else(|| SchemaError::ClassNotFound(class_name.to_owned()))
    }

    fn build_enum(&self, enum_name: &str) -> SchemaResult<EnumDef> {
        let ev = self
            .sv
            .get_enum(
                &Identifier::Name(enum_name.to_owned()),
                &self.cache.converter,
            )
            .map_err(|e| SchemaError::Other(format!("{e:?}")))?
            .ok_or_else(|| SchemaError::EnumNotFound(enum_name.to_owned()))?;

        let pv_keys = ev
            .permissible_value_keys()
            .map_err(|e| SchemaError::Other(format!("{e:?}")))?;

        // Re-read the raw enum definition for descriptions and meanings.
        let enum_def_raw = self
            .sv
            .get_enum_definition(&Identifier::Name(enum_name.to_owned()));

        let pvs = pv_keys
            .iter()
            .map(|key| {
                let raw_pv = enum_def_raw
                    .as_ref()
                    .and_then(|ed| ed.permissible_values.as_ref())
                    .and_then(|pvmap| pvmap.get(key.as_str()));

                PermissibleValue {
                    text: key.clone(),
                    description: raw_pv.and_then(|pv| pv.description.clone()),
                    meaning: raw_pv.and_then(|pv| pv.meaning.clone()),
                    title: raw_pv.and_then(|pv| pv.title.clone()),
                    aliases: raw_pv.and_then(|pv| pv.aliases.clone()).unwrap_or_default(),
                }
            })
            .collect();

        // Upstream `_DYNAMIC_ENUM_SLOTS`: any non-empty one makes the enum open.
        let is_dynamic = enum_def_raw.as_ref().is_some_and(|ed| {
            ed.reachable_from.is_some()
                || ed.matches.is_some()
                || ed.concepts.as_ref().is_some_and(|v| !v.is_empty())
                || ed.include.as_ref().is_some_and(|v| !v.is_empty())
                || ed.minus.as_ref().is_some_and(|v| !v.is_empty())
                || ed.inherits.as_ref().is_some_and(|v| !v.is_empty())
        });

        Ok(EnumDef {
            name: enum_name.to_owned(),
            permissible_values: pvs,
            is_dynamic,
        })
    }

    /// One field (`typeof`, `base`) of every type across the loaded schemas that sets it.
    fn collect_type_field(
        &self,
        field: impl Fn(&linkml_meta::TypeDefinition) -> Option<&String>,
    ) -> HashMap<String, String> {
        let mut values: HashMap<String, String> = HashMap::new();
        self.sv.with_schema_definitions(|schemas| {
            for schema in schemas.values() {
                for (name, t) in schema.types.iter().flatten() {
                    if let Some(value) = field(t) {
                        values.entry(name.clone()).or_insert_with(|| value.clone());
                    }
                }
            }
        });
        values
    }

    /// `SchemaView.class_slots(class_name)` as a set: the `slots` and `attributes` keys of
    /// the class and of every `is_a` / `mixins` ancestor.
    fn class_slot_names(&self, class_name: &str) -> HashSet<String> {
        let mut names = HashSet::new();
        let mut seen = HashSet::new();
        let mut todo = vec![class_name.to_owned()];
        while let Some(name) = todo.pop() {
            if !seen.insert(name.clone()) {
                continue;
            }
            let Ok(Some((class, _))) = self
                .sv
                .get_classdefinition(&Identifier::Name(name), &self.cache.converter)
            else {
                continue;
            };
            names.extend(class.slots.iter().flatten().cloned());
            names.extend(class.attributes.iter().flat_map(|a| a.keys().cloned()));
            todo.extend(class.is_a.iter().cloned());
            todo.extend(class.mixins.iter().flatten().cloned());
        }
        names
    }

    /// Derive everything the provider answers about `class_name` from its
    /// `ClassView`. Errors are those of [`Self::get_class_view`].
    fn build_class_cache(&self, class_name: &str) -> SchemaResult<ClassCache> {
        let cv = self.get_class_view(class_name)?;
        let class_def = cv.def();
        // PARITY: `SchemaView.class_induced_slots` induces `class_slots(class_name)`: the
        // `slots` and `attributes` of the class and its ancestors, in that order. The
        // backend's view also lists a `slot_usage` key no ancestor declares (e.g.
        // personinfo_s2's `FamilialRelationship` refines `related to` but uses
        // `related_to`), which upstream does not, and comes in hash-map order.
        let declared = self.class_slot_names(class_name);
        let order = self.class_slot_order(class_name);
        // PARITY: a name the class (or an ancestor) lists under `slots:` that the schema
        // defines nowhere has a view with no definition; upstream's `induced_slot` raises
        // `ValueError: No such slot ...` for it when `class_induced_slots` reaches it (unless
        // `slot_name_mappings` names a canonical slot), so it is kept out of the induced slots
        // and reported by `undefined_class_slot`.
        let undefined: HashSet<&str> = cv
            .slots()
            .iter()
            .filter(|sv| sv.definitions().is_empty())
            .map(|sv| sv.name.as_str())
            .collect();
        let undefined_slot = order
            .iter()
            .find(|name| {
                undefined.contains(name.as_str())
                    && self
                        .slot_name_mapping(name)
                        .is_none_or(|canonical| canonical == **name)
            })
            .cloned();
        let mut views: Vec<&linkml_schemaview::slotview::SlotView> = cv
            .slots()
            .iter()
            .filter(|sv| declared.contains(&sv.name) && !sv.definitions().is_empty())
            .collect();
        views.sort_by_key(|view| {
            order
                .iter()
                .position(|name| *name == view.name)
                .unwrap_or(usize::MAX)
        });
        // PARITY: `class_induced_slots` raises for the first slot of `class_slots` with neither a
        // definition nor an attribute (`induced_slot`); the backend's view of it has no
        // definition to read.
        if let Some(undefined) = views.iter().find(|sv| sv.definitions().is_empty()) {
            return Err(SchemaError::Other(format!(
                "ValueError: No such slot {} as an attribute of {class_name} ancestors or as a \
                 slot definition in the schema",
                undefined.name
            )));
        }
        let slots: Vec<SlotDef> = views.iter().map(|sv| self.slot_view_to_def(sv)).collect();
        let mut slot_index = FastMap::with_capacity_and_hasher(slots.len(), Default::default());
        for (i, slot) in slots.iter().enumerate() {
            slot_index.entry(slot.name.clone()).or_insert(i);
        }
        Ok(ClassCache {
            def: ClassDef {
                name: cv.name().to_owned(),
                tree_root: class_def.tree_root.unwrap_or(false),
                is_a: class_def.is_a.clone(),
                mixins: class_def.mixins.clone().unwrap_or_default(),
            },
            slots,
            slot_index,
            // `ClassView::key_or_identifier_slot` / `identifier_slot`, skipping a view with no
            // definition (which they would index out of bounds).
            key_or_identifier: cv
                .slots()
                .iter()
                .filter(|sv| !sv.definitions().is_empty())
                .find(|sv| {
                    let d = sv.definition();
                    d.identifier.unwrap_or(false) || d.key.unwrap_or(false)
                })
                .map(|sv| self.slot_view_to_def(sv)),
            identifier_name: cv
                .slots()
                .iter()
                .filter(|sv| !sv.definitions().is_empty())
                .find(|sv| sv.definition().identifier.unwrap_or(false))
                .map(|sv| sv.name.clone()),
            abstract_or_mixin: class_def.abstract_.unwrap_or(false)
                || class_def.mixin.unwrap_or(false),
            ordered_slots: views
                .iter()
                .filter(|sv| sv.definition().list_elements_ordered.unwrap_or(false))
                .map(|sv| sv.name.clone())
                .collect(),
            undefined_slot,
        })
    }

    /// The slot names of `SchemaView.class_slots(class_name)` (linkml-runtime `schemaview.py`
    /// L1993-2015), in its order: for each class of `class_ancestors` (the class, then a
    /// depth-first walk of `mixins` and `is_a` that visits the last parent first), its `slots`
    /// and then its `attributes`, each name where it first occurs.
    fn class_slot_order(&self, class_name: &str) -> Vec<String> {
        let mut ancestors = vec![class_name.to_owned()];
        let mut todo = vec![class_name.to_owned()];
        let mut visited: HashSet<String> = HashSet::new();
        while let Some(name) = todo.pop() {
            let Ok(cv) = self.get_class_view(&name) else {
                visited.insert(name);
                continue;
            };
            visited.insert(name);
            let def = cv.def();
            for parent in def.mixins.iter().flatten().chain(def.is_a.iter()) {
                if !visited.contains(parent) && !ancestors.contains(parent) {
                    todo.push(parent.clone());
                    ancestors.push(parent.clone());
                }
            }
        }
        let mut names = Vec::new();
        for ancestor in &ancestors {
            let Ok(cv) = self.get_class_view(ancestor) else {
                continue;
            };
            push_new(&mut names, cv.def().slots.clone().unwrap_or_default());
            if let Some(attributes) = self.cache.class_attributes.get(ancestor) {
                push_new(&mut names, attributes.clone());
            }
        }
        names
    }

    /// Run `f` on the (memoised) [`ClassCache`] of `class_name`. A class the
    /// schema does not list is derived afresh each time, which also reports
    /// the lookup error.
    fn with_class<R>(&self, class_name: &str, f: impl FnOnce(&ClassCache) -> R) -> SchemaResult<R> {
        if let Some(cached) = self.cache.classes.get(class_name).and_then(|slot| {
            slot.get_or_init(|| self.build_class_cache(class_name).ok())
                .as_ref()
        }) {
            return Ok(f(cached));
        }
        Ok(f(&self.build_class_cache(class_name)?))
    }
}

// ── SchemaProvider impl ───────────────────────────────────────────────────────

impl SchemaProvider for SchemaViewProvider {
    // ── Class queries ────────────────────────────────────────────────────────

    fn get_class(&self, class_name: &str) -> SchemaResult<ClassDef> {
        self.with_class(class_name, |c| c.def.clone())
    }

    fn all_class_names(&self) -> Vec<String> {
        self.cache.class_names.clone()
    }

    fn induced_slots(&self, class_name: &str) -> SchemaResult<Vec<SlotDef>> {
        self.with_class(class_name, |c| c.slots.clone())
    }

    fn undefined_class_slot(&self, class_name: &str) -> Option<String> {
        self.with_class(class_name, |c| c.undefined_slot.clone())
            .ok()
            .flatten()
    }

    fn identifier_slot(&self, class_name: &str) -> SchemaResult<Option<SlotDef>> {
        self.with_class(class_name, |c| c.key_or_identifier.clone())
    }

    fn identifier_slot_without_key(&self, class_name: &str) -> Option<String> {
        // `get_identifier_slot(use_key=False)`: `identifier: true` only.
        self.with_class(class_name, |c| c.identifier_name.clone())
            .ok()
            .flatten()
    }

    fn schema_id(&self) -> Option<String> {
        self.cache.schema_id.clone()
    }

    fn is_abstract_or_mixin(&self, class_name: &str) -> bool {
        self.with_class(class_name, |c| c.abstract_or_mixin)
            .unwrap_or(false)
    }

    fn list_elements_ordered_slots(&self, class_name: &str) -> Vec<String> {
        self.with_class(class_name, |c| c.ordered_slots.clone())
            .unwrap_or_default()
    }

    fn tree_root_class(&self) -> Option<String> {
        self.cache
            .tree_root
            .get_or_init(|| {
                self.cache.class_names.iter().find_map(|name| {
                    self.get_class(name)
                        .is_ok_and(|c| c.tree_root)
                        .then(|| name.clone())
                })
            })
            .clone()
    }

    // ── Slot queries ─────────────────────────────────────────────────────────

    fn induced_slot_ref(&self, slot_name: &str, class_name: &str) -> Option<&SlotDef> {
        let class = self
            .cache
            .classes
            .get(class_name)?
            .get_or_init(|| self.build_class_cache(class_name).ok())
            .as_ref()?;
        class.slot_index.get(slot_name).map(|&i| &class.slots[i])
    }

    // PARITY: `SchemaView.get_slot(slot_name, attributes=False)`, which `induced_slot` reads
    // (linkml_runtime `schemaview.py` L1846): only the top-level `slots:` of the schema and its
    // imports. The backend's `get_slot` also finds class attributes, so an attribute of an
    // unrelated class passed for a slot definition (differential case c6cd74111a2c).
    fn has_slot_definition(&self, slot_name: &str) -> bool {
        self.sv.with_schema_definitions(|schemas| {
            schemas.values().any(|schema| {
                schema
                    .slot_definitions
                    .as_ref()
                    .is_some_and(|slots| slots.contains_key(slot_name))
            })
        })
    }

    // PARITY: `induced_slot(slot_name, class_name)` of a top-level slot the class does not
    // use is the slot's own definition (linkml_runtime `schemaview.py` L1846-1880). The
    // backend's `get_slot` prefers the top-level view (no owner) over attributes.
    fn top_level_slot(&self, slot_name: &str) -> Option<SlotDef> {
        if !self.has_slot_definition(slot_name) {
            return None;
        }
        self.sv
            .get_slot(
                &Identifier::Name(slot_name.to_owned()),
                &self.cache.converter,
            )
            .ok()
            .flatten()
            .map(|view| self.slot_view_to_def(&view))
    }

    // PARITY: `SchemaView.slot_name_mappings()` (linkml_runtime `schemaview.py` L815-822):
    // `{underscore(s.name): s for s in self.all_slots().values()}`, where `all_slots()` (L714-731)
    // is the top-level slots, then each class's attributes not already named, in declaration
    // order; a later entry wins a clash. The backend keeps schemas, slots and attributes in hash
    // maps, so the order is the one the YAML of each schema of the imports closure declares,
    // kept at load and merged in closure order (see `SlotOrder::overlay`).
    fn slot_name_mapping(&self, slot_name: &str) -> Option<String> {
        self.cache
            .slot_order
            .iter()
            .rfind(|name| underscore(name) == slot_name)
            .cloned()
    }

    fn classless_slot_multivalued(&self, slot_name: &str) -> Option<Option<bool>> {
        Some(self.cache.classless_multivalued.get(slot_name).copied())
    }

    fn induced_slot(&self, slot_name: &str, class_name: &str) -> SchemaResult<SlotDef> {
        self.with_class(class_name, |c| {
            c.slot_index.get(slot_name).map(|&i| c.slots[i].clone())
        })?
        .ok_or_else(|| SchemaError::SlotNotFound {
            class: class_name.to_owned(),
            slot: slot_name.to_owned(),
        })
    }

    // ── Enum queries ─────────────────────────────────────────────────────────

    fn get_enum(&self, enum_name: &str) -> SchemaResult<EnumDef> {
        if let Some(cached) = self.cache.enums.get(enum_name).and_then(|slot| {
            slot.get_or_init(|| self.build_enum(enum_name).ok())
                .as_ref()
        }) {
            return Ok(cached.clone());
        }
        self.build_enum(enum_name)
    }

    fn all_enum_names(&self) -> Vec<String> {
        self.cache.enum_names.clone()
    }

    fn has_enum(&self, enum_name: &str) -> bool {
        self.cache.enum_set.contains(enum_name)
    }

    // ── Schema-level queries ─────────────────────────────────────────────────

    fn all_type_names(&self) -> Vec<String> {
        self.cache.type_names.clone()
    }

    fn has_type(&self, type_name: &str) -> bool {
        self.cache.type_set.contains(type_name)
    }

    fn default_range(&self) -> Option<String> {
        self.cache.default_range.clone()
    }

    fn type_ancestors(&self, type_name: &str) -> Vec<String> {
        // Walk the `typeof` chain ourselves: the backend's `type_ancestors`
        // drops a parent that is not defined in a loaded schema (e.g. a custom
        // `typeof: decimal` when `linkml:types` is not loaded). The chain keeps the
        // parent's name, so `schema::checked_type_ancestors` can raise for it as
        // Python's `get_type(parent, strict=True)` does.
        let parents = &self.cache.type_parents;
        let mut chain = vec![type_name.to_owned()];
        while let Some(parent) = parents.get(chain.last().map_or("", String::as_str)) {
            if chain.contains(parent) {
                break;
            }
            chain.push(parent.clone());
        }
        chain
    }

    fn type_base(&self, type_name: &str) -> Option<String> {
        self.cache.type_bases.get(type_name).cloned()
    }

    // ── CURIE / URI coercion ─────────────────────────────────────────────────

    fn schema_expand_curie(&self, curie: &str) -> Option<String> {
        // Already an absolute URI — nothing to expand.
        if curie.contains("://") {
            return None;
        }
        self.cache.converter.expand(curie).ok()
    }

    // PARITY: transformer.py::Transformer.curie_converter adds only
    // `source_schemaview.schema.prefixes` (and the specification's), so a
    // prefix from an import or `default_curi_maps` neither expands nor
    // compresses. `curies.Converter.add_prefix` raises on a second prefix
    // with the same URI prefix; here the first one declared is kept.
    fn expand_curie(&self, curie: &str) -> Option<String> {
        let (prefix, local) = curie.split_once(':')?;
        self.cache
            .own_prefixes
            .iter()
            .find(|(p, _)| p == prefix)
            .map(|(_, base)| format!("{base}{local}"))
    }

    fn compress_uri(&self, uri: &str) -> Option<String> {
        // `curies` matches URI prefixes in a trie: the longest one wins, and
        // the first declared among equal ones.
        let mut best: Option<&(String, String)> = None;
        for entry in &self.cache.own_prefixes {
            if uri.starts_with(entry.1.as_str()) && best.is_none_or(|b| entry.1.len() > b.1.len()) {
                best = Some(entry);
            }
        }
        best.map(|(p, base)| format!("{p}:{}", &uri[base.len()..]))
    }

    // `source_schemaview.schema.prefixes`, which upstream replays into its
    // `curies.Converter` (and whose overlaps with the specification's prefixes
    // it refuses).
    fn declared_prefixes(&self) -> Vec<(String, String)> {
        self.cache.own_prefixes.clone()
    }
}

// ── Built-in type recognition ─────────────────────────────────────────────────

// ── Tests ──────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod patch_tests {
    use super::*;
    use linkml_map_core::schema::{RangeKind, SchemaProvider};

    const SCHEMA: &str = r#"
id: https://example.org/s
name: s
prefixes:
  linkml: https://w3id.org/linkml/
default_range: string
classes:
  Donor:
    attributes:
      donor_id:
        identifier: true
        range: string
  Row:
    attributes:
      DONOR_ID:
        range: string
"#;

    #[test]
    fn patch_adds_fk_range() {
        // Without a patch, DONOR_ID resolves to a scalar type, not a class.
        let plain = SchemaViewProvider::from_yaml_str(SCHEMA).unwrap();
        let s0 = plain.induced_slot("DONOR_ID", "Row").unwrap();
        assert!(
            !matches!(s0.range, RangeKind::Class(_)),
            "unpatched range should not be a class: {:?}",
            s0.range
        );

        // The patch points DONOR_ID at the Donor class (the FK the inferred
        // schema lacked); the object join can now resolve.
        let patch = serde_json::json!({
            "classes": { "Row": { "attributes": { "DONOR_ID": { "range": "Donor" } } } }
        });
        let patched = SchemaViewProvider::from_yaml_str_with_patch(SCHEMA, Some(&patch)).unwrap();
        let s1 = patched.induced_slot("DONOR_ID", "Row").unwrap();
        assert!(
            matches!(s1.range, RangeKind::Class(ref c) if c == "Donor"),
            "patched range should be Class(Donor): {:?}",
            s1.range
        );
    }

    // PARITY: `SchemaView.induced_slot` gives a slot with no range the schema's
    // `default_range`.
    #[test]
    fn slot_without_range_takes_the_default_range() {
        const NO_RANGE: &str = r#"
id: https://example.org/s
name: s
prefixes:
  linkml: https://w3id.org/linkml/
imports:
  - linkml:types
default_range: string
classes:
  Row:
    attributes:
      tags:
        multivalued: true
"#;
        let p = SchemaViewProvider::from_yaml_str(NO_RANGE).unwrap();
        let tags = p.induced_slot("tags", "Row").unwrap();
        assert!(
            matches!(tags.range, RangeKind::Type(ref t) if t == "string"),
            "{:?}",
            tags.range
        );
        let no_default = NO_RANGE.replace("default_range: string\n", "");
        let p = SchemaViewProvider::from_yaml_str(&no_default).unwrap();
        assert_eq!(
            p.induced_slot("tags", "Row").unwrap().range,
            RangeKind::None
        );
    }

    #[test]
    fn patch_creates_new_class_with_attribute() {
        // A patch can introduce a class the inferred schema never had, with its
        // own attributes — e.g. a lookup table referenced by an FK range.
        let patch = serde_json::json!({
            "classes": { "Extra": { "attributes": { "note": { "range": "string" } } } }
        });
        let patched = SchemaViewProvider::from_yaml_str_with_patch(SCHEMA, Some(&patch)).unwrap();
        assert!(patched.all_class_names().iter().any(|c| c == "Extra"));
        let slot = patched.induced_slot("note", "Extra").unwrap();
        assert_eq!(slot.name, "note");
    }

    #[test]
    fn null_patch_is_noop() {
        let mut schema: linkml_meta::SchemaDefinition = serde_yaml::from_str(SCHEMA).unwrap();
        apply_schema_patch_to_definition(&mut schema, &serde_json::Value::Null).unwrap();
        assert!(schema.classes.as_ref().unwrap().contains_key("Row"));
    }

    // A schema that declares neither `schema:` nor `xsd:` under `prefixes:` but
    // relies on `default_curi_maps: [semweb_context]` + `imports: [linkml:types]`
    // to make them resolvable. The vendored backend cannot resolve these on its
    // own, so this used to fail `add_schema` with `CurieError(NotFound("schema"))`.
    const CURI_MAP_SCHEMA: &str = r#"
id: https://example.org/mappings-norm
name: mappings_norm
default_curi_maps:
  - semweb_context
imports:
  - linkml:types
prefixes:
  mappings: https://example.org/mappings-norm/
  linkml: https://w3id.org/linkml/
default_prefix: mappings
default_range: string
classes:
  Entity:
    slots:
      - id
      - name
slots:
  id:
    identifier: true
    slot_uri: schema:identifier
  name:
    slot_uri: rdfs:label
"#;

    #[test]
    fn default_curi_maps_and_builtin_import_resolve_prefixes() {
        // schema: comes from linkml:types; rdfs: from semweb_context — neither is
        // declared inline, yet the strict loader now succeeds.
        let prov = SchemaViewProvider::from_yaml_str(CURI_MAP_SCHEMA).unwrap();
        assert!(prov.all_class_names().iter().any(|c| c == "Entity"));
    }

    #[test]
    fn explicit_prefix_wins_over_curi_map() {
        // PARITY: linkml_runtime's add_prefixmap only adds `k not in self`, so an
        // explicit `prefixes:` entry is never overridden by a curie map.
        let yaml = r#"
id: https://example.org/s
name: s
default_curi_maps:
  - semweb_context
prefixes:
  rdfs: http://example.org/OVERRIDDEN#
default_range: string
classes:
  C:
    attributes:
      x:
        range: string
"#;
        let prov = SchemaViewProvider::from_yaml_str(yaml).unwrap();
        assert_eq!(
            prov.schema_expand_curie("rdfs:x").as_deref(),
            Some("http://example.org/OVERRIDDEN#x")
        );
        assert_eq!(
            prov.schema_expand_curie("foaf:x").as_deref(),
            Some("http://xmlns.com/foaf/0.1/x")
        );
    }

    // PARITY: `SchemaView.all_types()` covers the imports closure, so a schema importing a
    // builtin `linkml:` schema has `string` as a type, and one importing none does not.
    #[test]
    fn builtin_types_are_types_only_when_a_builtin_schema_is_imported() {
        let schema = |imports: &str| {
            format!(
                "id: https://example.org/s\nname: s\nprefixes: {{linkml: https://w3id.org/linkml/}}\n\
                 {imports}types:\n  mytype:\n    typeof: string\n    base: str\nclasses:\n  \
                 C:\n    attributes:\n      x: {{}}\n"
            )
        };
        for (imports, builtin) in [
            ("", false),
            ("imports: [linkml:types]\n", true),
            ("imports: [linkml:meta]\n", true),
        ] {
            let prov = SchemaViewProvider::from_yaml_str(&schema(imports)).unwrap();
            assert!(prov.has_type("mytype"), "{imports}");
            for name in ["string", "uriorcurie", "sparqlpath"] {
                assert_eq!(prov.has_type(name), builtin, "{imports} {name}");
            }
            assert_eq!(prov.all_type_names().len(), if builtin { 20 } else { 1 });
        }
    }
}
