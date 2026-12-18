//! The Python objects `yaml.safe_load` builds, with Python's identity and `dict` semantics.
//!
//! Upstream's spec normaliser mutates the loaded dict in place (`setdefault`, `clear` +
//! `update`, item assignment) and shares objects between its input and output, so a
//! collection reached twice (a YAML alias) or a normalisation that fails half-way leaves a
//! state that only reference semantics reproduce: a `list` / `dict` here is a shared,
//! mutable cell ([`Obj::List`], [`Obj::Dict`]) and copying an [`Obj`] copies the reference,
//! as assignment does in Python. A `dict` keeps typed keys with Python's equality
//! (`1 == 1.0 == True`), the first key object and the last value of a repeated key.

use std::cell::RefCell;
use std::fmt::Write as _;
use std::rc::Rc;

use indexmap::IndexMap;
use linkml_map_core::pyfmt::{py_float_repr, py_repr_str};
use linkml_map_core::pynum::{BigInt, big_eq_f64, big_to_f64, big_to_string};
use linkml_map_core::pyset::PySet;
use linkml_map_core::pyyaml::{Graph, GraphNode};
use linkml_map_core::temporal::Temporal;
use linkml_map_core::value::{PyObject, Value, bytes_repr};
use serde_json::Value as Json;

/// A Python exception: its class and `str(exc)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PyErr {
    /// The class name (`TypeError`).
    pub class: &'static str,
    /// `str(exc)`.
    pub message: String,
}

impl PyErr {
    /// A `class(message)` exception.
    pub fn new(class: &'static str, message: impl Into<String>) -> Self {
        PyErr {
            class,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for PyErr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.class, self.message)
    }
}

impl std::error::Error for PyErr {}

/// A result that may carry a Python exception.
pub type PyResult<T> = Result<T, PyErr>;

/// A shared, mutable `list`.
pub type ListRef = Rc<RefCell<Vec<Obj>>>;
/// A shared, mutable `dict`.
pub type DictRef = Rc<RefCell<Dict>>;

/// A Python object a YAML spec loads as.
#[derive(Debug, Clone)]
pub enum Obj {
    /// `None`.
    None,
    /// `bool`.
    Bool(bool),
    /// `int` within `i64`.
    Int(i64),
    /// `int` beyond `i64`.
    Big(Rc<BigInt>),
    /// `float`.
    Float(f64),
    /// `str`.
    Str(Rc<str>),
    /// `datetime.date` / `datetime.datetime`.
    Temporal(Temporal),
    /// `list`.
    List(ListRef),
    /// `dict`.
    Dict(DictRef),
    /// `set` (a `!!set` node): its elements, in the order the loader gave them.
    Set(Vec<Obj>),
    /// `bytes` (a `!!binary` node).
    Bytes(Rc<[u8]>),
}

/// A `dict` key's identity under Python's `__eq__` / `__hash__`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum HKey {
    None,
    /// A number equal to an integer (`True`, `1`, `1.0`), as that integer.
    Int(i64),
    Big(BigInt),
    /// Any other float, by its bits (`-0.0` is the integer 0).
    Float(u64),
    /// PyYAML's one `nan` object (`SafeConstructor.nan_value`): equal to itself only by
    /// identity, which a dict lookup checks first.
    Nan,
    Str(Rc<str>),
    Bytes(Rc<[u8]>),
    Temporal(String),
}

/// A Python `dict`: insertion-ordered, typed keys.
#[derive(Debug, Clone, Default)]
pub struct Dict {
    entries: IndexMap<HKey, (Obj, Obj)>,
}

fn unhashable(o: &Obj) -> PyErr {
    PyErr::new("TypeError", format!("unhashable type: '{}'", o.type_name()))
}

fn hkey(o: &Obj) -> PyResult<HKey> {
    Ok(match o {
        Obj::None => HKey::None,
        Obj::Bool(b) => HKey::Int(i64::from(*b)),
        Obj::Int(i) => HKey::Int(*i),
        Obj::Big(n) => HKey::Big((**n).clone()),
        Obj::Float(f) if f.is_nan() => HKey::Nan,
        Obj::Float(f) if f.is_finite() && f.fract() == 0.0 => {
            let n = linkml_map_core::pynum::float_to_bigint(*f);
            match i64::try_from(&n) {
                Ok(i) => HKey::Int(i),
                Err(_) => HKey::Big(n),
            }
        }
        Obj::Float(f) => HKey::Float(f.to_bits()),
        Obj::Str(s) => HKey::Str(s.clone()),
        Obj::Bytes(b) => HKey::Bytes(b.clone()),
        Obj::Temporal(t) => HKey::Temporal(format!("{}{}", t.type_name(), t.eq_key())),
        Obj::List(_) | Obj::Dict(_) | Obj::Set(_) => return Err(unhashable(o)),
    })
}

impl Dict {
    /// `len(d)`.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// `not d`.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// `d.get(key)`.
    ///
    /// # Errors
    /// `TypeError` for an unhashable key.
    pub fn get(&self, key: &Obj) -> PyResult<Option<Obj>> {
        Ok(self.entries.get(&hkey(key)?).map(|(_, v)| v.clone()))
    }

    /// `d.get(key)` of a `str` key.
    pub fn get_str(&self, key: &str) -> Option<Obj> {
        self.entries
            .get(&HKey::Str(Rc::from(key)))
            .map(|(_, v)| v.clone())
    }

    /// `key in d`.
    ///
    /// # Errors
    /// `TypeError` for an unhashable key.
    pub fn contains(&self, key: &Obj) -> PyResult<bool> {
        Ok(self.entries.contains_key(&hkey(key)?))
    }

    /// `key in d` of a `str` key.
    pub fn contains_str(&self, key: &str) -> bool {
        self.entries.contains_key(&HKey::Str(Rc::from(key)))
    }

    /// `d[key] = value`: an existing equal key keeps its object and place.
    ///
    /// # Errors
    /// `TypeError` for an unhashable key.
    pub fn set(&mut self, key: Obj, value: Obj) -> PyResult<()> {
        match self.entries.entry(hkey(&key)?) {
            indexmap::map::Entry::Occupied(mut e) => e.get_mut().1 = value,
            indexmap::map::Entry::Vacant(e) => {
                e.insert((key, value));
            }
        }
        Ok(())
    }

    /// `d[key] = value` of a `str` key.
    pub fn set_str(&mut self, key: &str, value: Obj) {
        let key = Obj::str(key);
        // A `str` is always hashable.
        let _ = self.set(key, value);
    }

    /// `d.pop(key, None)` of a `str` key.
    pub fn pop_str(&mut self, key: &str) -> Option<Obj> {
        self.entries
            .shift_remove(&HKey::Str(Rc::from(key)))
            .map(|(_, v)| v)
    }

    /// `d.setdefault(key, value)` of a `str` key.
    pub fn setdefault_str(&mut self, key: &str, value: Obj) {
        if !self.contains_str(key) {
            self.set_str(key, value);
        }
    }

    /// `list(d.items())`.
    pub fn items(&self) -> Vec<(Obj, Obj)> {
        self.entries.values().cloned().collect()
    }

    /// `list(d.values())`.
    pub fn values(&self) -> Vec<Obj> {
        self.entries.values().map(|(_, v)| v.clone()).collect()
    }

    /// `list(d)`.
    pub fn keys(&self) -> Vec<Obj> {
        self.entries.values().map(|(k, _)| k.clone()).collect()
    }

    /// `d.clear()`.
    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

impl Obj {
    /// A new `str`.
    pub fn str(s: &str) -> Obj {
        Obj::Str(Rc::from(s))
    }

    /// A new `list`.
    pub fn list(items: Vec<Obj>) -> Obj {
        Obj::List(Rc::new(RefCell::new(items)))
    }

    /// A new `dict`.
    pub fn dict(d: Dict) -> Obj {
        Obj::Dict(Rc::new(RefCell::new(d)))
    }

    /// A new `dict` of `(key, value)` pairs, assigned in order.
    ///
    /// # Errors
    /// `TypeError` for an unhashable key.
    pub fn dict_from(pairs: Vec<(Obj, Obj)>) -> PyResult<Obj> {
        let mut d = Dict::default();
        for (k, v) in pairs {
            d.set(k, v)?;
        }
        Ok(Obj::dict(d))
    }

    /// An `int` of any size.
    pub fn from_big(n: BigInt) -> Obj {
        match i64::try_from(&n) {
            Ok(i) => Obj::Int(i),
            Err(_) => Obj::Big(Rc::new(n)),
        }
    }

    /// The `dict`, if this is one.
    pub fn as_dict(&self) -> Option<&DictRef> {
        match self {
            Obj::Dict(d) => Some(d),
            _ => None,
        }
    }

    /// The `list`, if this is one.
    pub fn as_list(&self) -> Option<&ListRef> {
        match self {
            Obj::List(l) => Some(l),
            _ => None,
        }
    }

    /// The `str`, if this is one.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Obj::Str(s) => Some(s),
            _ => None,
        }
    }

    /// `x is None`.
    pub fn is_none(&self) -> bool {
        matches!(self, Obj::None)
    }

    /// `type(x).__name__`.
    pub fn type_name(&self) -> &'static str {
        match self {
            Obj::None => "NoneType",
            Obj::Bool(_) => "bool",
            Obj::Int(_) | Obj::Big(_) => "int",
            Obj::Float(_) => "float",
            Obj::Str(_) => "str",
            Obj::Temporal(t) => t.type_name(),
            Obj::List(_) => "list",
            Obj::Dict(_) => "dict",
            Obj::Set(_) => "set",
            Obj::Bytes(_) => "bytes",
        }
    }

    /// The C-level `tp_name` (`datetime.date` where `__name__` is `date`).
    pub fn tp_name(&self) -> String {
        match self {
            Obj::Temporal(t) => format!("datetime.{}", t.type_name()),
            other => other.type_name().to_owned(),
        }
    }

    /// `bool(x)`.
    pub fn truthy(&self) -> bool {
        match self {
            Obj::None => false,
            Obj::Bool(b) => *b,
            Obj::Int(i) => *i != 0,
            Obj::Big(_) | Obj::Temporal(_) => true,
            Obj::Float(f) => *f != 0.0,
            Obj::Str(s) => !s.is_empty(),
            Obj::List(l) => !l.borrow().is_empty(),
            Obj::Dict(d) => !d.borrow().is_empty(),
            Obj::Set(items) => !items.is_empty(),
            Obj::Bytes(b) => !b.is_empty(),
        }
    }

    /// Whether `hash(x)` succeeds.
    pub fn hashable(&self) -> bool {
        !matches!(self, Obj::List(_) | Obj::Dict(_) | Obj::Set(_))
    }

    /// `x is y` for containers, `x == y` (with PyYAML's shared `nan`) otherwise: the
    /// comparison `in`, `list.__eq__` and `dict.__eq__` make of their items.
    pub fn same_or_eq(&self, other: &Obj) -> bool {
        match (self, other) {
            (Obj::List(a), Obj::List(b)) if Rc::ptr_eq(a, b) => true,
            (Obj::Dict(a), Obj::Dict(b)) if Rc::ptr_eq(a, b) => true,
            (Obj::Float(a), Obj::Float(b)) if a.is_nan() && b.is_nan() => true,
            _ => self.py_eq(other),
        }
    }

    /// `x == y`.
    pub fn py_eq(&self, other: &Obj) -> bool {
        use Obj::{Big, Bool, Bytes, Dict as D, Float, Int, List, None as N, Str, Temporal as T};
        match (self, other) {
            (N, N) => true,
            (Str(a), Str(b)) => a == b,
            (Bytes(a), Bytes(b)) => a == b,
            (T(a), T(b)) => a.py_eq(b),
            (List(a), List(b)) => {
                if Rc::ptr_eq(a, b) {
                    return true;
                }
                let (a, b) = (a.borrow(), b.borrow());
                a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| x.same_or_eq(y))
            }
            (D(a), D(b)) => {
                if Rc::ptr_eq(a, b) {
                    return true;
                }
                let (a, b) = (a.borrow(), b.borrow());
                a.len() == b.len()
                    && a.entries
                        .iter()
                        .all(|(k, (_, v))| b.entries.get(k).is_some_and(|(_, w)| v.same_or_eq(w)))
            }
            (Bool(_) | Int(_) | Big(_) | Float(_), Bool(_) | Int(_) | Big(_) | Float(_)) => {
                num_eq(self, other)
            }
            _ => false,
        }
    }

    /// `repr(x)`.
    ///
    /// # Errors
    /// `ValueError` for an `int` of more than 4300 digits.
    pub fn repr(&self) -> PyResult<String> {
        let mut out = String::new();
        self.write_repr(&mut out)?;
        Ok(out)
    }

    fn write_repr(&self, out: &mut String) -> PyResult<()> {
        match self {
            Obj::Str(s) => out.push_str(&py_repr_str(s)),
            Obj::Temporal(t) => out.push_str(&t.repr()),
            Obj::List(l) => {
                out.push('[');
                for (i, item) in l.borrow().iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    item.write_repr(out)?;
                }
                out.push(']');
            }
            Obj::Set(items) if items.is_empty() => out.push_str("set()"),
            Obj::Set(items) => {
                out.push('{');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    item.write_repr(out)?;
                }
                out.push('}');
            }
            Obj::Dict(d) => {
                out.push('{');
                for (i, (k, v)) in d.borrow().entries.values().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    k.write_repr(out)?;
                    out.push_str(": ");
                    v.write_repr(out)?;
                }
                out.push('}');
            }
            other => out.push_str(&other.py_str()?),
        }
        Ok(())
    }

    /// `str(x)`.
    ///
    /// # Errors
    /// `ValueError` for an `int` of more than 4300 digits.
    pub fn py_str(&self) -> PyResult<String> {
        Ok(match self {
            Obj::None => "None".to_owned(),
            Obj::Bool(b) => if *b { "True" } else { "False" }.to_owned(),
            Obj::Int(i) => i.to_string(),
            Obj::Big(n) => big_to_string(n).map_err(|e| PyErr::new("ValueError", e.to_string()))?,
            Obj::Float(f) => py_float_repr(*f),
            Obj::Str(s) => s.to_string(),
            Obj::Temporal(t) => t.to_string(),
            Obj::Bytes(b) => bytes_repr(b),
            Obj::List(_) | Obj::Dict(_) | Obj::Set(_) => self.repr()?,
        })
    }

    /// `x.isoformat()` of a date or datetime.
    pub fn isoformat(t: &Temporal) -> String {
        match t {
            Temporal::Date(_) => t.to_string(),
            // `str(datetime)` is `isoformat(sep=" ")`; the date part holds no space.
            Temporal::DateTime(_) => t.to_string().replacen(' ', "T", 1),
        }
    }

    /// `copy.copy(x)`: a new `list` / `dict` holding the same items; any other object is
    /// itself.
    pub fn shallow_copy(&self) -> Obj {
        match self {
            Obj::List(l) => Obj::list(l.borrow().clone()),
            Obj::Dict(d) => Obj::dict(d.borrow().clone()),
            other => other.clone(),
        }
    }

    /// `key in x`.
    ///
    /// # Errors
    /// `TypeError` where Python raises it: `x` is not a container, the key of a `dict` is
    /// unhashable, or a `str` is searched for something not a `str`.
    pub fn contains(&self, key: &Obj) -> PyResult<bool> {
        match self {
            Obj::Dict(d) => d.borrow().contains(key),
            Obj::List(l) => Ok(l.borrow().iter().any(|item| item.same_or_eq(key))),
            Obj::Str(s) => match key {
                Obj::Str(k) => Ok(s.contains(&**k)),
                other => Err(PyErr::new(
                    "TypeError",
                    format!(
                        "'in <string>' requires string as left operand, not {}",
                        other.type_name()
                    ),
                )),
            },
            other => Err(PyErr::new(
                "TypeError",
                format!("argument of type '{}' is not iterable", other.type_name()),
            )),
        }
    }

    /// `x[key] = value`.
    ///
    /// # Errors
    /// `TypeError` unless `x` is a `dict` (a `list` index here is never an `int`).
    pub fn setitem(&self, key: Obj, value: Obj) -> PyResult<()> {
        match self {
            Obj::Dict(d) => d.borrow_mut().set(key, value),
            Obj::List(_) => Err(PyErr::new(
                "TypeError",
                format!(
                    "list indices must be integers or slices, not {}",
                    key.type_name()
                ),
            )),
            other => Err(PyErr::new(
                "TypeError",
                format!(
                    "'{}' object does not support item assignment",
                    other.type_name()
                ),
            )),
        }
    }

    /// `x.get(key)` where `x` must be a `dict`.
    ///
    /// # Errors
    /// `AttributeError` for anything but a `dict`, `TypeError` for an unhashable key.
    pub fn get_attr_get(&self, key: &Obj) -> PyResult<Obj> {
        match self {
            Obj::Dict(d) => Ok(d.borrow().get(key)?.unwrap_or(Obj::None)),
            other => Err(no_attribute(other, "get")),
        }
    }

    /// `x.get(key, default)` of a `str` key where `x` must be a `dict`.
    ///
    /// # Errors
    /// `AttributeError` for anything but a `dict`.
    pub fn get_or(&self, key: &str, default: Obj) -> PyResult<Obj> {
        match self {
            Obj::Dict(d) => Ok(d.borrow().get_str(key).unwrap_or(default)),
            other => Err(no_attribute(other, "get")),
        }
    }

    /// `iter(x)` for a `for` loop: a snapshot of the items of a `list`, the keys of a
    /// `dict`, the characters of a `str`.
    ///
    /// # Errors
    /// `TypeError` for an object that is not iterable.
    pub fn iterate(&self) -> PyResult<Vec<Obj>> {
        match self {
            Obj::List(l) => Ok(l.borrow().clone()),
            Obj::Dict(d) => Ok(d.borrow().keys()),
            Obj::Str(s) => Ok(s
                .chars()
                .map(|c| Obj::str(c.encode_utf8(&mut [0; 4])))
                .collect()),
            other => Err(PyErr::new(
                "TypeError",
                format!("'{}' object is not iterable", other.type_name()),
            )),
        }
    }

    /// The object of a constructed YAML document (`yaml.safe_load`), aliases shared.
    pub fn from_graph(graph: &Graph) -> Obj {
        let Some(root) = graph.root else {
            return Obj::None;
        };
        let mut built: Vec<Option<Obj>> = vec![None; graph.nodes.len()];
        build_node(graph, root, &mut built)
    }

    /// The object `json.loads` would give for `v` (keys are `str`).
    pub fn from_json(v: &Json) -> Obj {
        match v {
            Json::Null => Obj::None,
            Json::Bool(b) => Obj::Bool(*b),
            Json::Number(n) => {
                if let Some(i) = n.as_i64() {
                    Obj::Int(i)
                } else if let Some(u) = n.as_u64() {
                    Obj::from_big(BigInt::from(u))
                } else {
                    Obj::Float(n.as_f64().unwrap_or(f64::NAN))
                }
            }
            Json::String(s) => Obj::str(s),
            Json::Array(items) => Obj::list(items.iter().map(Obj::from_json).collect()),
            Json::Object(m) if linkml_map_core::datamodel::bytes_marker(m).is_some() => Obj::Bytes(
                Rc::from(linkml_map_core::datamodel::bytes_marker(m).unwrap_or_default()),
            ),
            Json::Object(m) => {
                let mut d = Dict::default();
                for (k, v) in m {
                    d.set_str(k, Obj::from_json(v));
                }
                Obj::dict(d)
            }
        }
    }
}

fn no_attribute(o: &Obj, name: &str) -> PyErr {
    PyErr::new(
        "AttributeError",
        format!("'{}' object has no attribute '{name}'", o.type_name()),
    )
}

/// Python's numeric `==` across `bool`, `int` and `float`.
fn num_eq(a: &Obj, b: &Obj) -> bool {
    fn as_int(o: &Obj) -> Option<BigInt> {
        match o {
            Obj::Bool(b) => Some(BigInt::from(i64::from(*b))),
            Obj::Int(i) => Some(BigInt::from(*i)),
            Obj::Big(n) => Some((**n).clone()),
            _ => None,
        }
    }
    match (a, b) {
        (Obj::Float(x), Obj::Float(y)) => x == y,
        (Obj::Float(f), other) | (other, Obj::Float(f)) => {
            as_int(other).is_some_and(|n| big_eq_f64(&n, *f))
        }
        _ => as_int(a) == as_int(b),
    }
}

fn build_node(graph: &Graph, id: usize, built: &mut Vec<Option<Obj>>) -> Obj {
    if let Some(o) = &built[id] {
        return o.clone();
    }
    match &graph.nodes[id] {
        GraphNode::Scalar(v) => {
            let o = from_scalar(v);
            built[id] = Some(o.clone());
            o
        }
        GraphNode::Seq(items) => {
            let list: ListRef = Rc::new(RefCell::new(Vec::new()));
            built[id] = Some(Obj::List(list.clone()));
            let objs: Vec<Obj> = items.iter().map(|&i| build_node(graph, i, built)).collect();
            *list.borrow_mut() = objs;
            Obj::List(list)
        }
        GraphNode::Bytes(data) => {
            let o = Obj::Bytes(Rc::from(&data[..]));
            built[id] = Some(o.clone());
            o
        }
        GraphNode::Set(items) => {
            let objs: Vec<Obj> = items.iter().map(|&i| build_node(graph, i, built)).collect();
            let set = Obj::Set(objs);
            built[id] = Some(set.clone());
            set
        }
        GraphNode::Map(pairs) => {
            let dict: DictRef = Rc::new(RefCell::new(Dict::default()));
            built[id] = Some(Obj::Dict(dict.clone()));
            for &(k, v) in pairs {
                let key = build_node(graph, k, built);
                let value = build_node(graph, v, built);
                // The loader has rejected an unhashable key already.
                let _ = dict.borrow_mut().set(key, value);
            }
            Obj::Dict(dict)
        }
    }
}

fn from_scalar(v: &Value) -> Obj {
    match v {
        Value::Null => Obj::None,
        Value::Bool(b) => Obj::Bool(*b),
        Value::Int(i) => Obj::Int(*i),
        Value::BigInt(n) => Obj::from_big((**n).clone()),
        Value::Float(f) => Obj::Float(*f),
        Value::Str(s) => Obj::str(s),
        Value::Temporal(t) => Obj::Temporal(*t),
        // A scalar node constructs to none of these.
        other => Obj::str(&format!("{other:?}")),
    }
}

impl Obj {
    /// The JSON-shaped [`Value`] the YAML loader would give for this object: a key that is
    /// not a `str` becomes the text a JSON/YAML writer prints for it, a date its `str()`.
    pub fn to_value(&self) -> Value {
        match self {
            Obj::None => Value::Null,
            Obj::Bool(b) => Value::Bool(*b),
            Obj::Int(i) => Value::Int(*i),
            Obj::Big(n) => Value::BigInt(Box::new((**n).clone())),
            Obj::Float(f) => Value::Float(*f),
            Obj::Str(s) => Value::Str(s.to_string()),
            Obj::Temporal(t) => Value::Temporal(*t),
            Obj::List(l) => Value::List(l.borrow().iter().map(Obj::to_value).collect()),
            Obj::Dict(d) => Value::Map(
                d.borrow()
                    .entries
                    .values()
                    .map(|(k, v)| (key_text(k), v.to_value()))
                    .collect(),
            ),
            Obj::Bytes(b) => Value::Opaque(PyObject::bytes(b)),
            // The elements are hashable (the loader rejects an unhashable key).
            Obj::Set(items) => Value::Set(Box::new(
                PySet::from_items(items.iter().map(Obj::to_value)).unwrap_or_default(),
            )),
        }
    }
}

/// `linkml_map_core::pyyaml`'s text of a mapping key that is not a `str`.
fn key_text(k: &Obj) -> String {
    match k {
        Obj::Str(s) => s.to_string(),
        Obj::None => "null".to_owned(),
        Obj::Bool(b) => b.to_string(),
        Obj::Int(i) => i.to_string(),
        Obj::Big(n) => n.to_string(),
        Obj::Float(f) if f.is_nan() => "NaN".to_owned(),
        Obj::Float(f) if f.is_infinite() => {
            if *f > 0.0 { "Infinity" } else { "-Infinity" }.to_owned()
        }
        Obj::Float(f) => py_float_repr(*f),
        Obj::Temporal(t) => t.to_string(),
        other => format!("{other:?}"),
    }
}

/// `float(x)`.
///
/// # Errors
/// `ValueError` for text that is not a float literal, `OverflowError` for an `int` too
/// large, `TypeError` for anything but a number or a `str`.
pub fn py_float(x: &Obj) -> PyResult<f64> {
    match x {
        Obj::Bool(b) => Ok(f64::from(u8::from(*b))),
        #[allow(clippy::cast_precision_loss)]
        Obj::Int(i) => Ok(*i as f64),
        Obj::Big(n) => big_to_f64(n)
            .ok_or_else(|| PyErr::new("OverflowError", "int too large to convert to float")),
        Obj::Float(f) => Ok(*f),
        Obj::Str(s) => linkml_map_core::value::parse_python_float(s).ok_or_else(|| {
            let shown = py_repr_str(s);
            PyErr::new(
                "ValueError",
                format!("could not convert string to float: {shown}"),
            )
        }),
        other => Err(PyErr::new(
            "TypeError",
            format!(
                "float() argument must be a string or a real number, not '{}'",
                other.type_name()
            ),
        )),
    }
}

/// `", ".join(...)` helper for reprs.
pub fn join_reprs(items: &[Obj]) -> PyResult<String> {
    let mut out = String::new();
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        let _ = write!(out, "{}", item.repr()?);
    }
    Ok(out)
}
