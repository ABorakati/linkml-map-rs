//! Upstream's `ProxyObject` (`linkml_runtime.index.object_index`): what an expression sees of an
//! object of indexed input.
//!
//! Upstream indexes single-object input (`cli.py::_map_data_single` calls `tr.index(...)`), and
//! from then on `Bindings.get_ctxt_obj_and_dict` binds every slot of a row through a proxy: the
//! row is turned into a `dynamic_object`, blessed into a `ProxyObject`, and each slot is read
//! through `ProxyObject.__getattr__`, which maps an inlined object to a proxy of it and a foreign
//! key to a proxy of the object it names (`ProxyObject._map`). A proxy then answers attribute
//! access the same way, so `{boss.boss.label}` follows references to any depth.
//!
//! `ProxyObject` defines `__str__` (`ProxyFor: ` and the shadowed object's `str`), `__getattr__`
//! (the slot check, the read and the mapping, and `<slot>__inverse` for the objects holding this
//! one), `__setattr__` and a `__class__` property; nothing else. So a proxy is always truthy, is
//! equal only to itself (identity: `{boss} == "B"` is false), hashes by identity, and its `repr`
//! is the default `<linkml_runtime.index.object_index.ProxyObject object at 0x...>`.
//!
//! Identity is the proxy cache's (`ObjectIndex.bless`): within one cache generation the same
//! `(class, key)` blesses to the same proxy, and `get_ctxt_obj_and_dict` clears the cache each
//! time it binds a name. The cache is modelled per thread ([`bless`], [`clear_cache`]); a row is
//! evaluated on one thread and its first name read clears the cache, as upstream's does.
//!
//! [`ProxyRow`] is upstream's `Bindings` for an indexed row: a name is bound the first time an
//! expression reads it, in reading order, which decides which proxies are the same object.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, PoisonError, RwLock};

use indexmap::IndexMap;

use super::{PyDict, PyKey, Value, dict_value};

/// A `dynamic_object` instance: the `DynObj` a proxy shadows.
///
/// The object is mutable, as a Python object is: `ProxyObject.__setattr__` writes through to it
/// ([`ProxyObject::set_attr`]), and every proxy of it, and the index holding it, sees the change.
/// A lock keeps the node `Send + Sync`; it is only ever taken for one read or one write, never
/// across a call that could take another.
#[derive(Debug)]
pub struct DynNode {
    /// The schema class (`_db._class_map[type(obj).__name__].name`).
    class: String,
    /// `vars(obj)`, as `dynamic_object` holds it: a [`Value::Map`]. An inlined object in it is
    /// still a map; whether it is a `DynObj` follows from the slot's range (see [`dyn_shape`]).
    attrs: RwLock<Value>,
    /// The object's identity, which `str(obj)` exposes for a nested object (its address).
    node: u64,
}

impl DynNode {
    /// A node of `class` holding `attrs` (a [`Value::Map`]), with identity `node`.
    pub(crate) fn new(class: impl Into<String>, attrs: Value, node: u64) -> Self {
        Self {
            class: class.into(),
            attrs: RwLock::new(attrs),
            node,
        }
    }

    /// `f` of the object as a map value, as it is now.
    pub(crate) fn read<R>(&self, f: impl FnOnce(&Value) -> R) -> R {
        // A panic while the lock was held cannot leave the value half-written: a write is one
        // `insert`.
        f(&self.attrs.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// `getattr(obj, attr)` of the `DynObj` itself: `None` for an attribute it lacks.
    fn get(&self, attr: &str) -> Option<Value> {
        self.read(|a| match a {
            Value::Map(m) => m.get(attr).cloned(),
            _ => None,
        })
    }

    /// The names of `vars(obj)`, in order.
    fn keys(&self) -> Vec<String> {
        self.read(|a| match a {
            Value::Map(m) => m.keys().cloned().collect(),
            _ => Vec::new(),
        })
    }

    /// `setattr(obj, attr, value)`.
    fn set(&self, attr: &str, value: Value) {
        let mut attrs = self.attrs.write().unwrap_or_else(PoisonError::into_inner);
        match &mut *attrs {
            Value::Map(m) => {
                m.insert(attr.to_owned(), value);
            }
            other => *other = Value::Map(IndexMap::from([(attr.to_owned(), value)])),
        }
    }
}

/// The induced slot `ProxyObject.__getattr__` and `dynamic_object` read: its range and whether it
/// is multivalued.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SlotShape {
    pub(crate) range: String,
    pub(crate) multivalued: bool,
}

/// What `ObjectIndex._key` makes of an object: the identifier value as a dict key, or for a class
/// without an identifier `str(obj)`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum KeyPart {
    /// A hashable value: an identifier, or the `str` of an object with no nested object.
    Py(PyKey),
    /// `str(obj)` of an object holding another object, whose `repr` is its address: equal only
    /// for the same object.
    Address(String),
}

/// `ObjectIndex._key(obj)`: `(class name, key)`.
pub(crate) type ObjKey = (String, KeyPart);

/// One entry of `ObjectIndex._child_to_parent`: the slot that held the object and the object
/// holding it (`None` for the root).
pub(crate) type ParentEntry = (Option<String>, Option<Arc<DynNode>>);

/// What a proxy reaches through `_db`: upstream's `ObjectIndex` over one container, and the
/// schema facts `ProxyObject` and `dynamic_object` read.
#[derive(Debug, Default)]
pub struct ProxyWorld {
    /// `_source_object_cache`: class -> key -> object.
    pub(crate) objects: HashMap<String, HashMap<KeyPart, Arc<DynNode>>>,
    /// `induced_slot(slot, class)` for every class.
    pub(crate) slots: HashMap<String, HashMap<String, SlotShape>>,
    /// Top-level slot definitions an expression may read on a class that does not use them
    /// (`induced_slot` resolves them; their range is not known here).
    pub(crate) top_level_slots: HashSet<String>,
    /// The schema's classes.
    pub(crate) classes: HashSet<String>,
    /// The keys of `_class_map` (`camelcase` of every class name).
    pub(crate) class_map: HashSet<String>,
    /// `get_identifier_slot(class)`: what `_key` reads.
    pub(crate) id_slots: HashMap<String, String>,
    /// `get_identifier_slot(class, use_key=True)`: what `dynamic_object` sets from a dict key.
    pub(crate) key_slots: HashMap<String, String>,
    /// `_child_to_parent`.
    pub(crate) parents: HashMap<ObjKey, Vec<ParentEntry>>,
}

/// An error `ProxyObject` raises: the Python class and message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyError {
    /// `ValueError` (an unknown slot) or `KeyError`.
    pub class: &'static str,
    /// `str(exception)`.
    pub message: String,
}

/// `str()` or `repr()` of a proxy whose text holds an object address, which differs from run to
/// run upstream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AddressInText;

/// `linkml_runtime.utils.formatutils.camelcase`.
pub(crate) fn camelcase(txt: &str) -> String {
    let cleaned = txt.trim().replace(',', "");
    let mut spaced = String::with_capacity(cleaned.len());
    let mut in_us = false;
    for c in cleaned.chars() {
        if c == '_' {
            if !in_us {
                spaced.push(' ');
            }
            in_us = true;
        } else {
            spaced.push(c);
            in_us = false;
        }
    }
    spaced
        .split_whitespace()
        .map(|w| {
            let mut cs = w.chars();
            let first = cs.next().map(|c| c.to_uppercase().collect::<String>());
            first.unwrap_or_default() + cs.as_str()
        })
        .collect()
}

/// A child identity derived from its holder's (`node`) and its place in it, so the same nested
/// object reached twice has the same identity.
pub(crate) fn derive_node(node: u64, step: &str) -> u64 {
    let mut h = std::hash::DefaultHasher::new();
    node.hash(&mut h);
    step.hash(&mut h);
    h.finish() | 1
}

static NEXT_ID: AtomicU64 = AtomicU64::new(2);

/// A new identity (an even number: derived ones are odd).
fn fresh_id() -> u64 {
    NEXT_ID.fetch_add(2, Ordering::Relaxed)
}

impl ProxyWorld {
    /// `induced_slot(attr, class)`; `None` where upstream raises.
    fn slot(&self, class: &str, attr: &str) -> Option<Option<&SlotShape>> {
        match self.slots.get(class).and_then(|s| s.get(attr)) {
            Some(shape) => Some(Some(shape)),
            None if self.top_level_slots.contains(attr) => Some(None),
            None => None,
        }
    }

    fn is_class(&self, name: &str) -> bool {
        self.classes.contains(name)
    }

    /// `ObjectIndex._key(obj)`.
    pub(crate) fn key(&self, obj: &DynNode) -> ObjKey {
        let part = match self.id_slots.get(&obj.class) {
            Some(id_slot) => {
                let id = obj.get(id_slot).unwrap_or(Value::Null);
                match id.py_key() {
                    Ok(k) => KeyPart::Py(k),
                    // An unhashable identifier: never a cache hit.
                    Err(_) => KeyPart::Address(format!("#{}", obj.node)),
                }
            }
            None => match self.object_str(obj) {
                Ok(s) => KeyPart::Py(PyKey::Str(s)),
                Err(marked) => KeyPart::Address(marked),
            },
        };
        (obj.class.clone(), part)
    }

    /// `str(obj)` of a `DynObj` (`str(vars(self))`): `Err` with the text, nested objects written
    /// as their identities, when it holds an object (whose `repr` is its address).
    fn object_str(&self, obj: &DynNode) -> Result<String, String> {
        let mut out = String::from("{");
        let mut address = false;
        let attrs = obj.read(Value::clone);
        let entries = match &attrs {
            Value::Map(m) => Some(m.iter()),
            _ => None,
        };
        for (i, (k, v)) in entries.into_iter().flatten().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            out.push_str(&crate::pyfmt::py_repr_str(k));
            out.push_str(": ");
            let node = derive_node(obj.node, k);
            match self.slots.get(&obj.class).and_then(|s| s.get(k)) {
                Some(shape) if self.is_class(&shape.range) => {
                    address |= write_dyn(v, dyn_shape(v, shape.multivalued), node, &mut out);
                }
                _ => out.push_str(&crate::expr::eval::py_repr(v)),
            }
        }
        out.push('}');
        if address { Err(out) } else { Ok(out) }
    }

    /// `ObjectIndex._source_object_cache.get((class, value))`.
    fn source_object(&self, class: &str, value: &Value) -> Option<&Arc<DynNode>> {
        let key = KeyPart::Py(value.py_key().ok()?);
        self.objects.get(class)?.get(&key)
    }

    /// `ProxyObject._map(v, range)` for the value of slot `attr` of `owner`, as `dynamic_object`
    /// built it from the raw `v`.
    fn map_slot(
        self: &Arc<Self>,
        owner: u64,
        attr: &str,
        v: &Value,
        shape: Option<&SlotShape>,
    ) -> Value {
        let node = derive_node(owner, attr);
        let Some(shape) = shape.filter(|s| self.is_class(&s.range)) else {
            // A type or an enum (or a top-level slot of unknown range): `dynamic_object` left the
            // value as it is and nothing in it is a reference.
            return v.clone();
        };
        let range = shape.range.as_str();
        match (shape.multivalued, v) {
            (true, Value::List(items)) => Value::List(
                items
                    .iter()
                    .enumerate()
                    .map(|(i, x)| {
                        let n = derive_node(node, &i.to_string());
                        self.map(x, range, matches!(x, Value::Map(_)), n)
                    })
                    .collect(),
            ),
            (true, Value::Map(entries)) => {
                // PARITY: `dynamic_object` sets the identifier (or key) of each object of a
                // dict-keyed collection to its key (`setattr(v1, id_slot.name, k1)`).
                let key_slot = self.key_slots.get(range);
                let mut d = PyDict::new();
                for (k, x) in entries {
                    let n = derive_node(node, k);
                    let mapped = match (x, key_slot) {
                        (Value::Map(m), Some(slot)) => {
                            let mut m = m.clone();
                            m.insert(slot.clone(), Value::Str(k.clone()));
                            self.map(&Value::Map(m), range, true, n)
                        }
                        _ => self.map(x, range, matches!(x, Value::Map(_)), n),
                    };
                    let _ = d.insert(Value::Str(k.clone()), mapped);
                }
                dict_value(d)
            }
            (true, other) => self.map(other, range, false, node),
            (false, other) => self.map(other, range, matches!(other, Value::Map(_)), node),
        }
    }

    /// `ProxyObject._map(obj, in_range)`; `is_dyn` says whether a map here is a `DynObj`.
    fn map(self: &Arc<Self>, v: &Value, range: &str, is_dyn: bool, node: u64) -> Value {
        match v {
            Value::List(items) => Value::List(
                items
                    .iter()
                    .enumerate()
                    .map(|(i, x)| self.map(x, range, false, derive_node(node, &i.to_string())))
                    .collect(),
            ),
            Value::Map(m) if is_dyn => Value::Proxy(Box::new(bless(
                self,
                Arc::new(DynNode::new(range, Value::Map(m.clone()), node)),
            ))),
            Value::Map(m) => {
                let mut d = PyDict::new();
                for (k, x) in m {
                    let _ = d.insert(
                        Value::Str(k.clone()),
                        self.map(x, range, false, derive_node(node, k)),
                    );
                }
                dict_value(d)
            }
            Value::Dict(_) | Value::Proxy(_) => v.clone(),
            scalar => {
                // A foreign key: `in_range in self._db._class_map`, then the source cache.
                if !self.class_map.contains(range) {
                    return v.clone();
                }
                match self.source_object(range, scalar) {
                    Some(obj) => Value::Proxy(Box::new(bless(self, Arc::clone(obj)))),
                    // PARITY: a dangling reference is returned as it is (after a warning).
                    None => v.clone(),
                }
            }
        }
    }
}

/// Whether a map in the value of a slot whose range is a class is a `DynObj` at the top level:
/// `dynamic_object` builds one from a dict of a single-valued slot; the items of a multivalued
/// one are handled by [`ProxyWorld::map_slot`] and [`write_dyn`].
fn dyn_shape(v: &Value, multivalued: bool) -> DynShape {
    match (multivalued, v) {
        (true, Value::List(_)) => DynShape::Items,
        (true, Value::Map(_)) => DynShape::Values,
        (false, Value::Map(_)) => DynShape::Object,
        _ => DynShape::Plain,
    }
}

#[derive(Clone, Copy)]
enum DynShape {
    /// The value is a `DynObj`.
    Object,
    /// The items of the list that are dicts are `DynObj`s.
    Items,
    /// The values of the dict that are dicts are `DynObj`s.
    Values,
    /// No `DynObj` at the top.
    Plain,
}

/// Write the `repr` of `v` with each `DynObj` as `<#identity>`; true when there was one.
fn write_dyn(v: &Value, shape: DynShape, node: u64, out: &mut String) -> bool {
    match (shape, v) {
        (DynShape::Object, Value::Map(_)) => {
            out.push_str(&format!("<#{node}>"));
            true
        }
        (DynShape::Items, Value::List(items)) => {
            let mut any = false;
            out.push('[');
            for (i, x) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                let n = derive_node(node, &i.to_string());
                let s = if matches!(x, Value::Map(_)) {
                    DynShape::Object
                } else {
                    DynShape::Plain
                };
                any |= write_dyn(x, s, n, out);
            }
            out.push(']');
            any
        }
        (DynShape::Values, Value::Map(m)) => {
            let mut any = false;
            out.push('{');
            for (i, (k, x)) in m.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                out.push_str(&crate::pyfmt::py_repr_str(k));
                out.push_str(": ");
                let s = if matches!(x, Value::Map(_)) {
                    DynShape::Object
                } else {
                    DynShape::Plain
                };
                any |= write_dyn(x, s, derive_node(node, k), out);
            }
            out.push('}');
            any
        }
        _ => {
            out.push_str(&crate::expr::eval::py_repr(v));
            false
        }
    }
}

/// Upstream's `ProxyObject`: a `DynObj` seen through the index.
#[derive(Debug, Clone)]
pub struct ProxyObject {
    obj: Arc<DynNode>,
    world: Arc<ProxyWorld>,
    /// `id(self)`.
    serial: u64,
}

impl ProxyObject {
    /// Python identity: two proxies are the same object (`is`, and so `==`) exactly when this
    /// is equal.
    pub fn identity(&self) -> u64 {
        self.serial
    }

    /// `str(proxy)`: `ProxyFor: ` and `str(vars(shadowed))`. `Err` when the text holds the
    /// address of a nested object.
    ///
    /// # Errors
    /// [`AddressInText`] when the shadowed object holds another object.
    pub fn python_str(&self) -> Result<String, AddressInText> {
        self.world
            .object_str(&self.obj)
            .map(|s| format!("ProxyFor: {s}"))
            .map_err(|_| AddressInText)
    }

    /// [`ProxyObject::python_str`], with nested objects written by their identities; for
    /// diagnostics only.
    pub fn python_str_lossy(&self) -> String {
        let s = match self.world.object_str(&self.obj) {
            Ok(s) | Err(s) => s,
        };
        format!("ProxyFor: {s}")
    }

    /// `ProxyObject.__setattr__(key, value)`: `setattr(self._shadowed, key, value)`.
    ///
    /// PARITY: the shadowed object is the object itself, not a copy. A reference is blessed from
    /// the index's own object (`_source_object_cache`), so an assignment to it is seen by every
    /// later read of that object: the rest of the block, later slots and later rows
    /// (`{org.label}`, `populated_from: org.label`), for as long as the index lives. A row's own
    /// object is built afresh for every evaluation (`dynamic_object` in
    /// `get_ctxt_obj_and_dict`), so an assignment to `src.<slot>` stays in its block.
    ///
    /// Not modelled: an object inlined in an indexed object is a copy here (a node built from the
    /// holder's value when it is read), while upstream's is the indexed object itself, so an
    /// assignment reached through `src.<reference>.<inlined object>` stays in its block.
    // gate:internal — engine-internal (asteval `setattr`), not binding-consumed.
    pub fn set_attr(&self, key: &str, value: Value) {
        self.obj.set(key, value);
    }

    /// `ProxyObject.__getattr__(attr)` (the caller has refused private names).
    ///
    /// # Errors
    /// `ValueError` for a name that is no slot of the object's class (`induced_slot` raises),
    /// `KeyError` for `<slot>__inverse` on an object the root holds itself.
    pub fn getattr(&self, attr: &str) -> Result<Value, ProxyError> {
        // PARITY: object_index.py::ProxyObject.__getattr__, `if p.endswith("__inverse")`: the
        // objects holding this one under the slot named by the rest, every parent blessed first
        // (`_parents`).
        if let Some(stem) = attr
            .strip_suffix("__inverse")
            .map(|_| attr.replace("__inverse", ""))
        {
            let key = self.world.key(&self.obj);
            let mut out = Vec::new();
            if let Some(entries) = self.world.parents.get(&key) {
                let mut blessed = Vec::with_capacity(entries.len());
                for (rel, parent) in entries {
                    let Some(parent) = parent else {
                        // `bless(None)`: `_key(None)` reads `_class_map["NoneType"]`.
                        return Err(ProxyError {
                            class: "KeyError",
                            message: "'NoneType'".into(),
                        });
                    };
                    blessed.push((rel, bless(&self.world, Arc::clone(parent))));
                }
                for (rel, p) in blessed {
                    if rel.as_deref() == Some(stem.as_str()) {
                        out.push(Value::Proxy(Box::new(p)));
                    }
                }
            }
            return Ok(Value::List(out));
        }
        let Some(shape) = self.world.slot(&self.obj.class, attr) else {
            return Err(ProxyError {
                class: "ValueError",
                message: format!(
                    "No such slot {attr} as an attribute of {} ancestors or as a slot definition in the schema",
                    self.obj.class
                ),
            });
        };
        // `DynObj.__getattr__`: a missing attribute is None.
        let v = self.obj.get(attr).unwrap_or(Value::Null);
        Ok(self.world.map_slot(self.obj.node, attr, &v, shape))
    }
}

thread_local! {
    /// `ObjectIndex._proxy_object_cache`, per index.
    static CACHE: RefCell<HashMap<(usize, ObjKey), ProxyObject>> = RefCell::new(HashMap::new());
    /// The indexed row being evaluated (see [`with_proxy_row`]).
    static ROW: RefCell<Option<Rc<ProxyRow>>> = const { RefCell::new(None) };
}

/// `ObjectIndex.bless(obj)`: the cached proxy of `obj`'s key, or a new one.
fn bless(world: &Arc<ProxyWorld>, obj: Arc<DynNode>) -> ProxyObject {
    let key = (Arc::as_ptr(world) as usize, world.key(&obj));
    CACHE.with(|c| {
        c.borrow_mut()
            .entry(key)
            .or_insert_with(|| ProxyObject {
                obj,
                world: Arc::clone(world),
                serial: fresh_id(),
            })
            .clone()
    })
}

/// `ObjectIndex.clear_proxy_object_cache()`.
fn clear_cache() {
    CACHE.with(|c| c.borrow_mut().clear());
}

/// Upstream's `Bindings` over one row of indexed input: the row's slots, each bound the first
/// time an expression reads it (`Bindings.__getitem__` -> `get_ctxt_obj_and_dict({name: v})`).
#[derive(Debug)]
pub struct ProxyRow {
    world: Arc<ProxyWorld>,
    class: String,
    row: IndexMap<String, Value>,
    bound: RefCell<HashMap<String, Value>>,
}

impl ProxyRow {
    /// The bindings of `row`, an object of `class` of the input `world` indexes.
    pub fn new(world: Arc<ProxyWorld>, class: &str, row: IndexMap<String, Value>) -> Self {
        Self {
            world,
            class: class.to_owned(),
            row,
            bound: RefCell::new(HashMap::new()),
        }
    }

    /// `get_ctxt_obj_and_dict(source_obj)`: clear the proxy cache, bless the row (`source_obj`)
    /// as a `dynamic_object` of the row's class, and bind its slots as the proxy reads them.
    fn context(&self, source_obj: IndexMap<String, Value>) -> ProxyObject {
        clear_cache();
        let node = Arc::new(DynNode::new(
            self.class.clone(),
            Value::Map(source_obj),
            fresh_id(),
        ));
        let ctxt = bless(&self.world, node);
        let mut bound = self.bound.borrow_mut();
        for k in ctxt.obj.keys() {
            // PARITY: object_transformer.py::Bindings.get_ctxt_obj_and_dict, `if not
            // k.startswith("_")`; such a name stays unbound (None).
            let v = if k.starts_with('_') {
                Value::Null
            } else {
                // The index was checked with `dynamic_object`, so every key is a slot.
                ctxt.getattr(&k).unwrap_or(Value::Null)
            };
            bound.insert(k, v);
        }
        drop(bound);
        ctxt
    }

    /// The same bindings over `row`, a later state of the row: a name bound already keeps its
    /// value (upstream's `Bindings.bindings` caches it, and the proxy's value of it is a copy),
    /// one bound later reads `row`.
    pub(crate) fn with_row(&self, row: IndexMap<String, Value>) -> Self {
        Self {
            world: Arc::clone(&self.world),
            class: self.class.clone(),
            row,
            bound: RefCell::new(self.bound.borrow().clone()),
        }
    }

    /// Whether the row has the slot `name`.
    pub fn contains(&self, name: &str) -> bool {
        self.row.contains_key(name)
    }

    /// The value `name` is bound to, binding it on its first read; `None` when the row has no
    /// such slot.
    pub fn binding(&self, name: &str) -> Option<Value> {
        if let Some(v) = self.bound.borrow().get(name) {
            return Some(v.clone());
        }
        let v = self.row.get(name)?;
        let mut subset = IndexMap::with_capacity(1);
        subset.insert(name.to_owned(), v.clone());
        self.context(subset);
        Some(
            self.bound
                .borrow()
                .get(name)
                .cloned()
                .unwrap_or(Value::Null),
        )
    }

    /// `bindings.get_ctxt_obj_and_dict()`: the whole row as a proxy (`src` of an unrestricted
    /// block), every slot rebound through it.
    pub fn context_object(&self) -> ProxyObject {
        self.context(self.row.clone())
    }
}

/// Run `f` with `row` as the indexed row whose slots expressions read (see [`ProxyRow`]).
pub fn with_proxy_row<T>(row: &Rc<ProxyRow>, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<Rc<ProxyRow>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let prev = self.0.take();
            ROW.with(|r| *r.borrow_mut() = prev);
        }
    }
    let _restore = Restore(ROW.with(|r| r.replace(Some(Rc::clone(row)))));
    f()
}

/// The indexed row being evaluated, if any.
pub fn current_proxy_row() -> Option<Rc<ProxyRow>> {
    ROW.with(|r| r.borrow().clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camelcase_matches_formatutils() {
        assert_eq!(camelcase("named thing"), "NamedThing");
        assert_eq!(camelcase("my_class"), "MyClass");
        assert_eq!(camelcase("Person"), "Person");
        assert_eq!(camelcase("a__b,c"), "ABc");
        assert_eq!(camelcase("person"), "Person");
    }
}
