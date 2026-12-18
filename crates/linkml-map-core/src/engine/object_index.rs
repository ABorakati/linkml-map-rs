//! Foreign-key object index for the transform engine.
//!
//! Port of the relevant slice of `linkml_runtime.index.object_index.ObjectIndex`
//! as used by `linkml_map`'s flattening / FK-dereference path.
//!
//! # What it does
//! Some transform specs flatten a *normalized* source model into a
//! *denormalized* target. In the normalized model an object refers to another
//! object **by identifier** (a foreign key), and the referenced objects live in
//! a separate collection on the container, e.g.:
//!
//! ```yaml
//! mappings:
//!   - subject: X:1        # FK — an Entity identifier, not an inlined object
//!     object: Y:1
//!     predicate: P:1
//! entities:               # the referenced objects, keyed by identifier
//!   "X:1": { name: x1 }
//!   "Y:1": { name: y1 }
//! ```
//!
//! A transform like `subject_id: {expr: subject.id}` / `subject_name:
//! {expr: subject.name}` needs `subject` (a scalar id) to *dereference* to the
//! `Entity` object `{id: "X:1", name: "x1"}` so that `.id` / `.name` resolve.
//!
//! [`ObjectIndex`] scans the container's collections once and builds:
//! - a **flat** `id -> object` map (ids are globally unique in the normalized
//!   model, matching how Python keys the `_source_object_cache` by id), and
//! - a **typed** `(class, id) -> object` map when the schema is available.
//!
//! The resolved object always carries its identifier slot back as a field, so
//! `obj.id` works even when the source collection was *inlined as a dict*
//! (identifier is the dict key, not a field of the value).
//!
//! # Upstream's index, and where it exists
//! Upstream builds the index in exactly one place, `ObjectTransformer.index`, which
//! `cli.py::_map_data_single` (YAML / JSON input), `multi_file_transformer` and Python callers
//! invoke; the streaming path (`_map_data_streaming`, a table or directory) never does, so there a
//! foreign key stays its bare identifier. This module only models the index; the callers decide
//! whether one exists (see `RowSegment::is_indexed` in the pipeline).
//!
//! # Typed index (`ObjectIndex._index`)
//! With a schema and a known container class the index is a port of
//! `ObjectIndex._index` over `dynamic_object`'s tree: **every** object in the tree is indexed,
//! the root included, at any depth (an inlined object nested in another object, not only a
//! collection of the container), under `(class name, identifier value)` where the value is the
//! raw, typed value (`1` and `"1"` are different keys; a null identifier is the key
//! `(class, None)`), and the last object registered under a key wins. A dict-keyed collection
//! injects the dict key as the object's identifier (`dynamic_object`'s `setattr`).
//!
//! That index is the [`ProxyWorld`] expressions read through: over typed input the engine binds
//! a row's slots as upstream's `Bindings` does, through `ProxyObject`s
//! ([`ObjectIndex::proxy_row`]), which dereference a reference on attribute access, to any depth.
//!
//! # Schema-optional
//! Without a [`SchemaProvider`] (or when the container's class is unknown to it) the index
//! degrades gracefully: any container slot whose value is a *map of maps* or a *list of
//! identified maps* is indexed by best-effort identifier inference, and FK detection falls back
//! to "scalar value that is a known index id".

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use indexmap::IndexMap;

use crate::{
    schema::{RangeKind, SchemaProvider, check_induced_slot},
    value::{
        DynNode, KeyPart, ObjKey, ProxyRow, ProxyWorld, SlotShape, Value, camelcase, derive_node,
    },
};

/// The identity of the indexed root object.
const ROOT_NODE: u64 = 0;

/// What `_index` collects while [`ObjectIndex::register_object`] walks the tree, in visiting
/// order: an object is visited (numbered) before its children, as `_index` does, though it is
/// built after them.
struct TypedWalk {
    world: ProxyWorld,
    /// The object of each visit, once built.
    nodes: Vec<Option<Arc<DynNode>>>,
    /// Per visit: the object's key, the slot holding it and the visit of its holder.
    parent_links: Vec<(usize, ObjKey, Option<String>, Option<usize>)>,
}

/// An index over a source container, mapping identifiers to their objects.
///
/// `ObjectIndex` is `Send + Sync` — its fields hold only `String`s, [`Value`]s and the shared
/// [`ProxyWorld`], whose objects sit behind locks — so a single built index can be wrapped in
/// `Arc` and shared across rayon / tokio worker threads without any per-row cloning of the index
/// data. The proxy cache of upstream's index is per thread (see [`crate::value::ProxyObject`]).
///
/// The objects are upstream's mutable `DynObj`s: an unrestricted statement block that assigns to
/// a referenced object's slot changes the object in the index
/// ([`crate::value::ProxyObject::set_attr`]), and every later read sees it. Rows that share an
/// index must then be mapped one after another, in order, as upstream's single `map_object`
/// call does (the pipeline does so whenever unrestricted evaluation is on).
#[derive(Debug, Default, Clone)]
pub struct ObjectIndex {
    /// Flat `identifier -> resolved object` (object carries its id field).
    by_id: HashMap<String, Value>,
    /// Typed `(class_name, identifier) -> resolved object`, identifiers as strings.
    by_class_id: HashMap<(String, String), Value>,
    /// Upstream's `ObjectIndex` proper: `_source_object_cache` (`class name -> key -> object`),
    /// `_child_to_parent` and the schema facts its `ProxyObject`s read, built from the schema
    /// (see the module docs); empty when the index was built structurally.
    world: Arc<ProxyWorld>,
    /// Whether [`ObjectIndex::world`] was built (a schema and a container class were known).
    typed_built: bool,
}

// Compile-time proof that ObjectIndex is Send + Sync.
// Value contains only String/bool/i64/f64/Vec/IndexMap — all Send+Sync.
const _: () = {
    fn _assert_send_sync<T: Send + Sync>() {}
    fn _check() {
        _assert_send_sync::<ObjectIndex>();
    }
};

impl ObjectIndex {
    /// Build an index by scanning a container object.
    ///
    /// `container` is the whole source dataset/root object (e.g. a
    /// `MappingSet`). `container_type` names its class. When `schema` knows that class the index
    /// is upstream's typed one (see the module docs); otherwise it falls back to structural
    /// inference over the container's collections.
    pub fn build(
        container: &Value,
        container_type: Option<&str>,
        schema: Option<&dyn SchemaProvider>,
    ) -> Self {
        Self::build_reading(container, container_type, schema, &HashSet::new())
    }

    /// [`ObjectIndex::build`] for expressions that read the attributes `names` (`x.<name>`):
    /// a name that is no slot of an object's class but a top-level slot definition is one
    /// `induced_slot` resolves, which a proxy must know (see `fk_expansion`).
    pub fn build_reading(
        container: &Value,
        container_type: Option<&str>,
        schema: Option<&dyn SchemaProvider>,
        names: &HashSet<String>,
    ) -> Self {
        let mut idx = ObjectIndex::default();
        let map = match container {
            Value::Map(m) => m,
            _ => return idx,
        };

        if let (Some(sp), Some(class)) = (schema, container_type)
            && sp.get_class(class).is_ok()
        {
            idx.index_typed(sp, container, class, names);
            return idx;
        }

        for (slot_name, slot_value) in map {
            // Determine the range class + identifier slot for this collection,
            // schema-first with a structural fallback.
            let (range_class, id_slot): (Option<String>, Option<String>) =
                match (schema, container_type) {
                    (Some(sp), Some(ct)) => match sp.induced_slot(slot_name, ct) {
                        Ok(slot) => {
                            let rc = slot.range_class().map(|s| s.to_string());
                            let id = rc
                                .as_deref()
                                .and_then(|c| sp.identifier_slot(c).ok().flatten().map(|s| s.name));
                            (rc, id)
                        }
                        Err(_) => (None, None),
                    },
                    _ => (None, None),
                };

            idx.index_collection(
                slot_value,
                range_class.as_deref(),
                id_slot.as_deref(),
                schema,
            );
        }

        idx
    }

    // ── typed index (`ObjectIndex._index` over `dynamic_object`) ───────────────

    fn index_typed(
        &mut self,
        sp: &dyn SchemaProvider,
        container: &Value,
        class: &str,
        names: &HashSet<String>,
    ) {
        let mut world = ProxyWorld::default();
        for name in sp.all_class_names() {
            let shapes: HashMap<String, SlotShape> = sp
                .induced_slots(&name)
                .unwrap_or_default()
                .into_iter()
                .map(|s| {
                    let shape = SlotShape {
                        range: s.range.name().unwrap_or_default().to_owned(),
                        multivalued: s.multivalued,
                    };
                    (s.name, shape)
                })
                .collect();
            world.slots.insert(name.clone(), shapes);
            if let Some(id) = sp.identifier_slot_without_key(&name) {
                world.id_slots.insert(name.clone(), id);
            }
            if let Some(key) = sp.identifier_slot(&name).ok().flatten() {
                world.key_slots.insert(name.clone(), key.name);
            }
            world.class_map.insert(camelcase(&name));
            world.classes.insert(name);
        }
        world.top_level_slots = names
            .iter()
            .filter(|n| sp.has_slot_definition(n))
            .cloned()
            .collect();
        let mut walk = TypedWalk {
            world,
            nodes: Vec::new(),
            parent_links: Vec::new(),
        };
        self.register_object(sp, container, class, None, ROOT_NODE, None, &mut walk);
        // `_child_to_parent`, in the order `_index` visits the children.
        let TypedWalk {
            mut world,
            nodes,
            mut parent_links,
        } = walk;
        parent_links.sort_by_key(|link| link.0);
        for (visit, key, slot, parent) in parent_links {
            // PARITY: `_index` stores each object under its key in visiting order (the last
            // one wins) and appends `(parent_key, parent)` to `_child_to_parent[key]`.
            if let Some(Some(node)) = nodes.get(visit) {
                world
                    .objects
                    .entry(key.0.clone())
                    .or_default()
                    .insert(key.1.clone(), Arc::clone(node));
            }
            let parent = parent.and_then(|i| nodes.get(i).cloned().flatten());
            world.parents.entry(key).or_default().push((slot, parent));
        }
        self.world = Arc::new(world);
        self.typed_built = true;
    }

    /// `dynamic_object` + `_index` for one object: its slots are indexed (children first, as the
    /// objects of a dict-keyed collection take their identifier from the key), then the object
    /// itself under `(class, key)`. Returns the object as `dynamic_object` builds it.
    ///
    /// `node` is the object's identity, `parent` the visit number of the object holding it and
    /// the slot it is held in.
    #[allow(clippy::too_many_arguments)]
    fn register_object(
        &mut self,
        sp: &dyn SchemaProvider,
        obj: &Value,
        class: &str,
        key_as_id: Option<(&str, &str)>,
        node: u64,
        parent: Option<(usize, &str)>,
        walk: &mut TypedWalk,
    ) -> Value {
        let Value::Map(m) = obj else {
            return obj.clone();
        };
        // PARITY: `_index` records the object's parent before it visits the children.
        let visit = walk.nodes.len();
        walk.nodes.push(None);
        let mut built: IndexMap<String, Value> = IndexMap::with_capacity(m.len() + 1);
        for (k, v) in m {
            let child = derive_node(node, k);
            let nv = match sp.induced_slot(k, class) {
                Ok(slot) => self.register_slot_value(sp, v, &slot, child, (visit, k), walk),
                // `dynamic_object` raises on a slot the schema does not know; keep the data
                // reachable the way the structural index would.
                Err(_) => {
                    self.index_collection(v, None, None, Some(sp));
                    v.clone()
                }
            };
            built.insert(k.clone(), nv);
        }
        if let Some((id_slot, key)) = key_as_id {
            // PARITY: `setattr(v1, id_slot.name, k1)` replaces an identifier the object carries.
            built.insert(id_slot.to_owned(), Value::Str(key.to_owned()));
        }
        let built = Value::Map(built);
        let dyn_node = Arc::new(DynNode::new(class, built.clone(), node));
        let key = walk.world.key(&dyn_node);
        walk.parent_links.push((
            visit,
            key.clone(),
            parent.map(|(_, slot)| slot.to_owned()),
            parent.map(|(i, _)| i),
        ));
        walk.nodes[visit] = Some(Arc::clone(&dyn_node));
        // PARITY: `_key` uses `get_identifier_slot(cls.name)` (a `key` slot does not count) and
        // `getattr` answers a missing identifier with `None`; the last object under a key wins.
        if let Some(id_slot) = sp.identifier_slot_without_key(class) {
            let id = match &built {
                Value::Map(b) => b.get(&id_slot).unwrap_or(&Value::Null),
                _ => &Value::Null,
            };
            if let Some(id_str) = value_as_id_string(id) {
                self.by_class_id
                    .insert((class.to_owned(), id_str.clone()), built.clone());
                self.by_id.entry(id_str).or_insert_with(|| built.clone());
            }
        }
        built
    }

    fn register_slot_value(
        &mut self,
        sp: &dyn SchemaProvider,
        v: &Value,
        slot: &crate::schema::SlotDef,
        node: u64,
        parent: (usize, &str),
        walk: &mut TypedWalk,
    ) -> Value {
        // A type or an enum is returned as it is; so is a class the schema does not define.
        let Some(range) = slot.range_class().filter(|rc| sp.get_class(rc).is_ok()) else {
            return v.clone();
        };
        if !slot.multivalued {
            return match v {
                Value::Map(_) => self.register_object(sp, v, range, None, node, Some(parent), walk),
                other => other.clone(),
            };
        }
        match v {
            Value::List(items) => Value::List(
                items
                    .iter()
                    .enumerate()
                    .map(|(i, item)| {
                        let child = derive_node(node, &i.to_string());
                        self.register_object(sp, item, range, None, child, Some(parent), walk)
                    })
                    .collect(),
            ),
            Value::Map(entries) => {
                // PARITY: the identifier (or key slot) takes the dict key (`use_key=True`).
                let id_slot = sp.identifier_slot(range).ok().flatten().map(|s| s.name);
                Value::Map(
                    entries
                        .iter()
                        .map(|(key, item)| {
                            let key_as_id = id_slot.as_deref().map(|s| (s, key.as_str()));
                            let item_is_object = matches!(item, Value::Map(_));
                            let built = self.register_object(
                                sp,
                                item,
                                range,
                                key_as_id.filter(|_| item_is_object),
                                derive_node(node, key),
                                Some(parent),
                                walk,
                            );
                            (key.clone(), built)
                        })
                        .collect(),
                )
            }
            other => other.clone(),
        }
    }

    // ── lookups ──────────────────────────────────────────────────────────────────

    /// The proxy world of the typed index: what `ProxyObject`s over this input reach.
    pub fn proxy_world(&self) -> Option<&Arc<ProxyWorld>> {
        self.typed_built.then_some(&self.world)
    }

    /// Upstream's `Bindings` over `row`, an object of `class` of this (typed) input.
    pub fn proxy_row(&self, class: &str, row: &IndexMap<String, Value>) -> Option<ProxyRow> {
        let world = self.proxy_world()?;
        Some(ProxyRow::new(Arc::clone(world), class, row.clone()))
    }

    /// Index a single collection value (dict-of-objects or list-of-objects).
    fn index_collection(
        &mut self,
        collection: &Value,
        range_class: Option<&str>,
        id_slot: Option<&str>,
        schema: Option<&dyn SchemaProvider>,
    ) {
        match collection {
            // Inlined-as-dict: the key IS the identifier; the value may omit it.
            Value::Map(entries) => {
                for (key, val) in entries {
                    if let Value::Map(_) = val {
                        let obj = ensure_id_field(val, id_slot, key);
                        self.insert(range_class, key, obj);
                    }
                }
            }
            // Inlined-as-list: each item carries its identifier inline.
            Value::List(items) => {
                for item in items {
                    if let Value::Map(m) = item {
                        // Resolve the id field: schema id_slot, else structural.
                        let id_key = id_slot
                            .and_then(|s| m.get(s))
                            .or_else(|| infer_id_value(m))
                            .and_then(value_as_id_string);
                        if let Some(id) = id_key {
                            self.insert(range_class, &id, item.clone());
                        }
                    }
                }
            }
            _ => {}
        }
        let _ = schema;
    }

    fn insert(&mut self, range_class: Option<&str>, id: &str, obj: Value) {
        if let Some(rc) = range_class {
            self.by_class_id
                .insert((rc.to_string(), id.to_string()), obj.clone());
        }
        // Flat index: first writer wins is fine (ids are unique). Don't clobber
        // a typed entry with a less-specific one.
        self.by_id.entry(id.to_string()).or_insert(obj);
    }

    /// Look up a referenced object by `(class, id)`, falling back to the flat
    /// `id` index when the class is unknown / not indexed typed.
    pub fn get(&self, class: Option<&str>, id: &str) -> Option<&Value> {
        if let Some(c) = class
            && let Some(v) = self.by_class_id.get(&(c.to_string(), id.to_string()))
        {
            return Some(v);
        }
        self.by_id.get(id)
    }

    /// `f` of the object of exactly this class and identifier, without
    /// [`ObjectIndex::get`]'s fallback to an object of another class: upstream's
    /// `_source_object_cache.get((class, id))`, as it is now (a statement block may have
    /// assigned to it; see [`crate::value::ProxyObject::set_attr`]).
    // gate:internal — engine-only reader, not part of the binding-consumed surface.
    pub fn read_in_class<R>(
        &self,
        class: &str,
        id: &str,
        f: impl FnOnce(&Value) -> R,
    ) -> Option<R> {
        if self.typed_built {
            // The key is the *string* `str(fk_value)`: an object whose identifier is an integer
            // is never found by it.
            let key = KeyPart::Py(crate::value::PyKey::Str(id.to_owned()));
            return self.world.objects.get(class)?.get(&key).map(|n| n.read(f));
        }
        self.by_class_id
            .get(&(class.to_string(), id.to_string()))
            .map(f)
    }

    /// True if `id` is a known identifier in the flat index.
    pub fn contains_id(&self, id: &str) -> bool {
        self.by_id.contains_key(id)
    }

    /// Whether the index is upstream's typed one: a schema and the container's class were known
    /// when it was built (see the module docs).
    pub fn is_typed(&self) -> bool {
        self.typed_built
    }

    /// True if the index holds no objects.
    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty() && self.world.objects.is_empty()
    }

    /// Number of objects in the flat index.
    pub fn len(&self) -> usize {
        self.by_id.len()
    }
}

/// The failure of `dynamic_object(obj, sv, class)`, which `ObjectTransformer.index` builds its tree
/// with: a key the schema does not know on a class aborts the run before any row is mapped,
/// whatever the spec reads. `None` when `obj` is acceptable.
///
/// Mirrors `linkml_map.utils.dynamic_object.dynamic_object`: a type or an enum, and a value
/// that is not a mapping, are returned as they are; every key of a mapping must be an induced
/// slot of its class, and the value is checked against the slot's class range, as a list or
/// dict of objects when multivalued.
pub fn dynamic_object_error(sp: &dyn SchemaProvider, obj: &Value, class: &str) -> Option<String> {
    if sp.has_enum(class) || sp.has_type(class) {
        return None;
    }
    let Value::Map(m) = obj else { return None };
    for (k, v) in m {
        let Ok(slot) = sp.induced_slot(k, class) else {
            if sp.get_class(class).is_err() {
                // PARITY: `get_class(strict=True)` (linkml_runtime 1.12.1 `schemaview.py`
                // L869-871).
                return Some(format!("ValueError: No such class: \"{class}\""));
            }
            // PARITY: `dynamic_object.py` L38, `sv.induced_slot(k, target)`: a top-level slot
            // the class does not use (or a name `slot_name_mappings()` leads to) still
            // resolves; its value is not followed (a range class cannot be told). An attribute
            // of an unrelated class does not.
            match check_induced_slot(sp, k, class) {
                Ok(()) => continue,
                Err(message) => return Some(message),
            }
        };
        let RangeKind::Class(range) = &slot.range else {
            continue;
        };
        let items: Vec<&Value> = match v {
            Value::List(items) if slot.multivalued => items.iter().collect(),
            Value::Map(entries) if slot.multivalued => entries.values().collect(),
            other if !slot.multivalued => vec![other],
            _ => continue,
        };
        if let Some(err) = items
            .into_iter()
            .find_map(|item| dynamic_object_error(sp, item, range))
        {
            return Some(err);
        }
    }
    None
}

/// Return a clone of `obj` (a `Value::Map`) guaranteed to carry its identifier
/// as a field. When the object was inlined-as-dict the identifier is the dict
/// key and may be missing from the value; we inject it under `id_slot` (or a
/// best-effort `"id"` when no schema id slot is known).
fn ensure_id_field(obj: &Value, id_slot: Option<&str>, id_value: &str) -> Value {
    let mut m = match obj {
        Value::Map(m) => m.clone(),
        other => return other.clone(),
    };
    let key = id_slot.unwrap_or("id");
    if !m.contains_key(key) {
        m.insert(key.to_string(), Value::Str(id_value.to_string()));
    }
    Value::Map(m)
}

/// Best-effort identifier inference for a list-inlined object without schema:
/// prefer a field literally named `id`.
fn infer_id_value(m: &indexmap::IndexMap<String, Value>) -> Option<&Value> {
    m.get("id")
}

fn value_as_id_string(v: &Value) -> Option<String> {
    match v {
        Value::Str(s) => Some(s.clone()),
        Value::Int(i) => Some(i.to_string()),
        Value::BigInt(n) => Some(n.to_string()),
        _ => None,
    }
}
