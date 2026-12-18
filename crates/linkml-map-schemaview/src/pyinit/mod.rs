//! `YAMLLoader().load(source, target_class=SchemaDefinition)` of linkml-runtime 1.12.1, from
//! the loaded YAML to the `SchemaDefinition`, with the exceptions it raises on the way.
//!
//! * `Loader._construct_target_class` (`loaders/loader_root.py` L139-161) builds nothing from
//!   a falsy document (`Loader.load` then raises `ValueError: Result is not an instance of
//!   BaseModel or YAMLRoot: <class 'NoneType'>`), a `SchemaDefinition` from each item of a
//!   list (so a list fails), `SchemaDefinition(**data)` from a `dict`, and refuses anything
//!   else (`ValueError: Unexpected type <value>`).
//! * A metamodel class's dataclass `__init__` takes its fields as keywords (anything else is
//!   a `TypeError`) and sets each, which turns a `dict` into a `JsonObj`
//!   (`jsonasobj2/_jsonobj.py` `JsonObj.__setattr__`, `_init_from_dict`). Its
//!   `__post_init__` (`linkml_model/meta.py`, generated) then checks and coerces the fields,
//!   in order, along the `super()` chain: `table.json` holds those statements, read from the
//!   installed sources by `generate_pyinit.py`, and [`Loader::run_ops`] runs them.
//! * The value types the statements coerce to (`metamodelcore.py`: `NCName`, `URI`,
//!   `URIorCURIE`, `Bool`, `XSDDateTime`; the enums of `enumerations.py`; `int`; `str`) check
//!   what they are given as those classes do, and `YAMLRoot._normalize_inlined`
//!   (`utils/yamlutils.py` L111-239) normalises the inlined collections.
//!
//! The result is the `SchemaDefinition` as a [`Py`] tree, which [`to_json`] renders as the
//! JSON the Rust schema backends read.

mod isodate;
mod object;
mod unicode_tables;

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::OnceLock;

pub(crate) use object::{Instance, Py, PyErr, PyResult, is_ncname_str};
use object::{is_ncname, py_int};

use linkml_map_core::value::Value;

use crate::uri_validator::{validate_curie, validate_uri, validate_uri_reference};

/// A field's default (`None`, or `empty_list()` / `empty_dict()`).
#[derive(Debug, Clone, Copy)]
enum Default {
    None,
    List,
    Dict,
}

/// One statement of a generated `__post_init__`.
#[derive(Debug)]
enum Op {
    /// `if self._is_empty(self.f): self.MissingRequiredField("f")`
    Required(&'static str),
    /// `if not isinstance(self.f, T): self.f = T(self.f)`
    Coerce(&'static str, &'static str),
    /// `if self.f is not None and not isinstance(self.f, T): self.f = T(self.f)`
    Opt(&'static str, &'static str),
    /// `if self.f is not None and not isinstance(self.f, C): self.f = C(**as_dict(self.f))`
    OptObj(&'static str, &'static str),
    /// `if not isinstance(self.f, list): self.f = [self.f] if self.f is not None else []`
    Wrap(&'static str),
    /// `self.f = [v if isinstance(v, T) else T(v) for v in self.f]`
    List(&'static str, &'static str),
    /// `self.f = [v if isinstance(v, C) else C(**as_dict(v)) for v in self.f]`
    ListObj(&'static str, &'static str),
    /// `self._normalize_inlined_as_{dict,list}(slot_name, slot_type, key_name, keyed)`
    Inlined {
        slot: &'static str,
        class: &'static str,
        key: &'static str,
        keyed: bool,
        is_list: bool,
    },
    /// `if self.default_prefix is None: self.default_prefix = sfx(str(self.id))`
    DefaultPrefix,
    /// `ArrayExpression.maximum_number_dimensions`: `int`, else `Bool`.
    IntOrBool(&'static str),
}

struct ClassInfo {
    module: &'static str,
    fields: Vec<(&'static str, Default)>,
    ops: Vec<Op>,
}

struct Table {
    classes: HashMap<&'static str, ClassInfo>,
    /// Each type's MRO, by class name.
    types: HashMap<&'static str, Vec<&'static str>>,
    /// Each enum's names (`any(item in klass.__dict__ for klass in cls.__mro__)`).
    enums: HashMap<&'static str, HashSet<&'static str>>,
}

fn leak(s: &str) -> &'static str {
    Box::leak(s.to_owned().into_boxed_str())
}

fn table() -> &'static Table {
    static TABLE: OnceLock<Table> = OnceLock::new();
    TABLE.get_or_init(|| {
        let raw: serde_json::Value =
            serde_json::from_str(include_str!("table.json")).expect("table.json is valid");
        let s = |v: &serde_json::Value| leak(v.as_str().expect("a string"));
        let mut classes = HashMap::new();
        for (name, info) in raw["classes"].as_object().expect("classes") {
            let fields = info["fields"]
                .as_array()
                .expect("fields")
                .iter()
                .map(|f| {
                    let default = match f[1].as_str() {
                        Some("list") => Default::List,
                        Some("dict") => Default::Dict,
                        _ => Default::None,
                    };
                    (s(&f[0]), default)
                })
                .collect();
            let ops = info["ops"]
                .as_array()
                .expect("ops")
                .iter()
                .map(|op| match op[0].as_str().expect("op") {
                    "required" => Op::Required(s(&op[1])),
                    "coerce" => Op::Coerce(s(&op[1]), s(&op[2])),
                    "opt" => Op::Opt(s(&op[1]), s(&op[2])),
                    "opt_obj" => Op::OptObj(s(&op[1]), s(&op[2])),
                    "wrap" => Op::Wrap(s(&op[1])),
                    "list" => Op::List(s(&op[1]), s(&op[2])),
                    "list_obj" => Op::ListObj(s(&op[1]), s(&op[2])),
                    "inlined" => Op::Inlined {
                        slot: s(&op[1]),
                        class: s(&op[2]),
                        key: s(&op[3]),
                        keyed: op[4].as_bool().expect("keyed"),
                        is_list: op[5].as_bool().expect("is_list"),
                    },
                    "default_prefix" => Op::DefaultPrefix,
                    "int_or_bool" => Op::IntOrBool(s(&op[1])),
                    other => panic!("unknown op {other}"),
                })
                .collect();
            classes.insert(
                leak(name),
                ClassInfo {
                    module: s(&info["module"]),
                    fields,
                    ops,
                },
            );
        }
        let types = raw["types"]
            .as_object()
            .expect("types")
            .iter()
            .map(|(k, v)| (leak(k), v.as_array().expect("mro").iter().map(s).collect()))
            .collect();
        let enums = raw["enums"]
            .as_object()
            .expect("enums")
            .iter()
            .map(|(k, v)| {
                (
                    leak(k),
                    v.as_array().expect("names").iter().map(s).collect(),
                )
            })
            .collect();
        Table {
            classes,
            types,
            enums,
        }
    })
}

fn class_info(name: &str) -> &'static ClassInfo {
    table()
        .classes
        .get(name)
        .unwrap_or_else(|| panic!("no metamodel class {name}"))
}

/// The class names `isinstance(x, T)` is true for.
fn mro(x: &Py) -> &'static [&'static str] {
    match x {
        Py::None => &["NoneType"],
        Py::Bool(_) => &["bool", "int"],
        Py::Num { v, typed } => match (v, typed) {
            (Value::Float(_), Some(_)) => &["extended_float", "float", "TypedNode"],
            (Value::Float(_), None) => &["float"],
            (_, Some(_)) => &["extended_int", "int", "TypedNode"],
            (_, None) => &["int"],
        },
        Py::Str { class, .. } => match *class {
            "str" => &["str"],
            "extended_str" => &["extended_str", "str", "TypedNode"],
            other => table().types.get(other).map_or(&["str"], Vec::as_slice),
        },
        Py::Temporal(linkml_map_core::temporal::Temporal::Date(_)) => &["date"],
        Py::Temporal(_) => &["datetime", "date"],
        Py::List(_) => &["list"],
        Py::Dict(_) => &["dict"],
        Py::JsonObj(_) => &["JsonObj", "ExtendedNamespace"],
        Py::Obj(o) => table().types.get(o.class).map_or(&[], Vec::as_slice),
        Py::Enum { class, .. } => table().types.get(class).map_or(&[], Vec::as_slice),
        Py::Other { .. } => &[],
    }
}

fn isinstance(x: &Py, t: &str) -> bool {
    mro(x).contains(&t)
}

fn is_dict_like(x: &Py) -> bool {
    matches!(x, Py::Dict(_) | Py::JsonObj(_))
}

/// `JsonObj(d)` of a `dict` (`_init_from_dict`): `str` keys, each `dict` value a `JsonObj`.
fn json_obj(pairs: &[(Py, Py)]) -> PyResult<Py> {
    let mut out: Vec<(Rc<str>, Py)> = Vec::new();
    for (k, v) in pairs {
        let key: Rc<str> = k.py_str().into();
        let value = match v {
            Py::Dict(inner) => json_obj(inner)?,
            other => other.clone(),
        };
        match out.iter_mut().find(|(name, _)| *name == key) {
            Some(slot) => slot.1 = value,
            None => out.push((key, value)),
        }
    }
    // `ExtendedNamespace.__init__(self, _if_missing=self._if_missing, **{...})`
    if out.iter().any(|(k, _)| &**k == "_if_missing") {
        return Err(PyErr::new(
            "TypeError",
            "jsonasobj2.extendednamespace.ExtendedNamespace.__init__() got multiple values for \
             keyword argument '_if_missing'",
        ));
    }
    Ok(Py::JsonObj(Rc::new(out)))
}

/// `JsonObj.__setattr__`: a `dict` is stored as a `JsonObj`.
fn setattr_value(v: Py) -> PyResult<Py> {
    match &v {
        Py::Dict(pairs) => json_obj(pairs),
        _ => Ok(v),
    }
}

/// `as_dict(obj)` (`jsonasobj2`): a `JsonObj` becomes a `dict`, a list's items likewise.
fn as_dict(x: &Py) -> Py {
    match x {
        Py::JsonObj(pairs) => Py::Dict(Rc::new(
            pairs
                .iter()
                .map(|(k, v)| (Py::str_of(k.clone()), as_dict(v)))
                .collect(),
        )),
        Py::List(items) => Py::List(Rc::new(items.iter().map(as_dict).collect())),
        other => other.clone(),
    }
}

/// `sfx(uri)` (`utils/formatutils.py`).
fn sfx(uri: &str) -> String {
    if uri.ends_with(['/', '#', '_', ':']) {
        uri.to_owned()
    } else {
        format!("{uri}/")
    }
}

/// How a schema is being loaded.
pub(crate) struct Loader<'a> {
    /// The name of the YAML stream, as marks print it (`File "<name>", line L, col C`).
    pub(crate) mark_name: &'a str,
    /// `linkml.utils.rawloader` has been imported, replacing
    /// `SchemaDefinition.MissingRequiredField`.
    pub(crate) rawloader: bool,
}

impl Loader<'_> {
    /// `TypedNode.yaml_loc(v)`.
    fn yaml_loc(&self, v: &Py) -> String {
        match v.typed_node() {
            None => String::new(),
            Some(None) => ": ".to_owned(),
            Some(Some((line, col))) => format!(
                "File \"{}\", line {}, col {}: ",
                self.mark_name,
                line + 1,
                col + 1
            ),
        }
    }

    /// `loc(s)` of `_normalize_inlined`.
    fn loc(&self, v: &Py) -> String {
        let loc = self.yaml_loc(v);
        let loc = if loc == ": " { String::new() } else { loc };
        format!("{loc}{}", v.py_str())
    }

    /// `Loader.load(text, SchemaDefinition)` of the loaded document `data`.
    pub(crate) fn load_document(&self, data: Option<Py>) -> PyResult<Py> {
        let none = || {
            PyErr::new(
                "ValueError",
                "Result is not an instance of BaseModel or YAMLRoot: <class 'NoneType'>",
            )
        };
        let Some(data) = data.filter(Py::truthy) else {
            return Err(none());
        };
        match &data {
            Py::List(items) => {
                for item in items.iter() {
                    self.call_with_mapping("SchemaDefinition", &as_dict(item))?;
                }
                Err(PyErr::new(
                    "ValueError",
                    "Result is not an instance of BaseModel or YAMLRoot: <class 'list'>",
                ))
            }
            Py::Dict(pairs) => self.construct("SchemaDefinition", pairs),
            other => Err(PyErr::new(
                "ValueError",
                format!("Unexpected type {}", other.py_str()),
            )),
        }
    }

    /// `C(**mapping)`.
    fn call_with_mapping(&self, class: &'static str, mapping: &Py) -> PyResult<Py> {
        match mapping {
            Py::Dict(pairs) => self.construct(class, pairs),
            other => Err(PyErr::new(
                "TypeError",
                format!(
                    "{}.{class}() argument after ** must be a mapping, not {}",
                    class_info(class).module,
                    other.tp_name()
                ),
            )),
        }
    }

    /// `C(**as_dict(v))`.
    fn call_as_dict(&self, class: &'static str, v: &Py) -> PyResult<Py> {
        self.call_with_mapping(class, &as_dict(v))
    }

    /// `C(**kwargs)`: the dataclass `__init__`, then `__post_init__`.
    fn construct(&self, class: &'static str, kwargs: &[(Py, Py)]) -> PyResult<Py> {
        let info = class_info(class);
        if kwargs.iter().any(|(k, _)| k.as_str().is_none()) {
            return Err(PyErr::new("TypeError", "keywords must be strings"));
        }
        if let Some((k, _)) = kwargs.iter().find(|(k, _)| {
            let k = k.as_str().unwrap_or_default();
            !info.fields.iter().any(|(f, _)| *f == k)
        }) {
            return Err(PyErr::new(
                "TypeError",
                format!(
                    "{class}.__init__() got an unexpected keyword argument '{}'",
                    k.py_str()
                ),
            ));
        }
        let mut fields = Vec::with_capacity(info.fields.len());
        for &(name, default) in &info.fields {
            let given = kwargs
                .iter()
                .rev()
                .find(|(k, _)| k.as_str() == Some(name))
                .map(|(_, v)| v.clone());
            let value = match (given, default) {
                (Some(v), _) => setattr_value(v)?,
                (None, Default::None) => Py::None,
                (None, Default::List) => Py::List(Rc::default()),
                (None, Default::Dict) => Py::Dict(Rc::default()),
            };
            fields.push((name, value));
        }
        let mut instance = Instance { class, fields };
        self.run_ops(&mut instance, info)?;
        Ok(Py::Obj(Rc::new(instance)))
    }

    fn set(instance: &mut Instance, name: &str, value: Py) -> PyResult<()> {
        let value = setattr_value(value)?;
        if let Some(slot) = instance.fields.iter_mut().find(|(n, _)| *n == name) {
            slot.1 = value;
        }
        Ok(())
    }

    /// `__post_init__`.
    fn run_ops(&self, inst: &mut Instance, info: &ClassInfo) -> PyResult<()> {
        for op in &info.ops {
            match *op {
                Op::Required(f) => {
                    if inst.get(f).is_empty() {
                        self.missing_required_field(inst, f)?;
                    }
                }
                Op::Coerce(f, t) => {
                    let v = inst.get(f);
                    if !isinstance(&v, t) {
                        Self::set(inst, f, self.coerce(t, &v)?)?;
                    }
                }
                Op::Opt(f, t) => {
                    let v = inst.get(f);
                    if !matches!(v, Py::None) && !isinstance(&v, t) {
                        Self::set(inst, f, self.coerce(t, &v)?)?;
                    }
                }
                Op::OptObj(f, c) => {
                    let v = inst.get(f);
                    if !matches!(v, Py::None) && !isinstance(&v, c) {
                        Self::set(inst, f, self.call_as_dict(c, &v)?)?;
                    }
                }
                Op::Wrap(f) => {
                    let v = inst.get(f);
                    if !matches!(v, Py::List(_)) {
                        let items = if matches!(v, Py::None) {
                            Vec::new()
                        } else {
                            vec![v]
                        };
                        Self::set(inst, f, Py::List(Rc::new(items)))?;
                    }
                }
                Op::List(f, t) => {
                    let items = self.list_items(&inst.get(f))?;
                    let out = items
                        .iter()
                        .map(|v| {
                            if isinstance(v, t) {
                                Ok(v.clone())
                            } else {
                                self.coerce(t, v)
                            }
                        })
                        .collect::<PyResult<Vec<_>>>()?;
                    Self::set(inst, f, Py::List(Rc::new(out)))?;
                }
                Op::ListObj(f, c) => {
                    let items = self.list_items(&inst.get(f))?;
                    let out = items
                        .iter()
                        .map(|v| {
                            if isinstance(v, c) {
                                Ok(v.clone())
                            } else {
                                self.call_as_dict(c, v)
                            }
                        })
                        .collect::<PyResult<Vec<_>>>()?;
                    Self::set(inst, f, Py::List(Rc::new(out)))?;
                }
                Op::Inlined {
                    slot,
                    class,
                    key,
                    keyed,
                    is_list,
                } => {
                    let cooked =
                        self.normalize_inlined(&inst.get(slot), class, key, keyed, is_list, slot)?;
                    // `self[slot_name] = cooked_slot` (`ExtendedNamespace.__setitem__`) stores
                    // a `dict` as it is.
                    if let Some(s) = inst.fields.iter_mut().find(|(n, _)| *n == slot) {
                        s.1 = cooked;
                    }
                }
                Op::DefaultPrefix => {
                    if matches!(inst.get("default_prefix"), Py::None) {
                        let id = inst.get("id").py_str();
                        Self::set(inst, "default_prefix", Py::str_of(sfx(&id)))?;
                    }
                }
                Op::IntOrBool(f) => {
                    let v = inst.get(f);
                    if !matches!(v, Py::None) && !v.is_int() {
                        let coerced = match py_int(&v) {
                            Ok(i) => i,
                            Err(e) if e.0.starts_with("OverflowError") => return Err(e),
                            Err(_) => match bool_ctor(&v) {
                                Ok(b) => b,
                                Err(_) => {
                                    return Err(PyErr::new(
                                        "ValueError",
                                        format!(
                                            "None of the candidate types Union[int, Bool] could \
                                             be constructed from {} for slot {f}",
                                            v.repr()
                                        ),
                                    ));
                                }
                            },
                        };
                        Self::set(inst, f, coerced)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// `for v in self.f` after the field was wrapped: a list.
    fn list_items(&self, v: &Py) -> PyResult<Rc<Vec<Py>>> {
        match v {
            Py::List(items) => Ok(items.clone()),
            other => Err(PyErr::new(
                "TypeError",
                format!("'{}' object is not iterable", other.tp_name()),
            )),
        }
    }

    /// `self.MissingRequiredField(field)`.
    fn missing_required_field(&self, inst: &mut Instance, field: &str) -> PyResult<()> {
        if inst.class != "SchemaDefinition" || !self.rawloader {
            return Err(PyErr::new(
                "ValueError",
                format!("{field} must be supplied"),
            ));
        }
        // `rawloader.mrf` (`linkml/utils/rawloader.py` L21-26).
        let id = inst.get("id");
        if field == "name" && id.truthy() {
            let Some(id) = id.as_str() else {
                return Err(PyErr::new(
                    "AttributeError",
                    format!("'{}' object has no attribute 'replace'", id.tp_name()),
                ));
            };
            let id = id.replace('#', "/");
            let name = id.rsplit('/').next().unwrap_or_default().to_owned();
            return Self::set(inst, "name", Py::str_of(name));
        }
        Err(PyErr::new(
            "ValueError",
            format!("SchemaDefinition.{field} must be supplied"),
        ))
    }

    /// `T(v)` of a value type.
    fn coerce(&self, t: &'static str, v: &Py) -> PyResult<Py> {
        match t {
            "str" => return Ok(Py::str_of(v.py_str())),
            "int" => return py_int(v),
            "Bool" => return bool_ctor(v),
            "XSDDateTime" => return xsd_datetime(v),
            _ => {}
        }
        if let Some(names) = table().enums.get(t) {
            return enum_ctor(t, names, v);
        }
        let mro: &[&str] = table().types.get(t).map_or(&[], Vec::as_slice);
        if mro.contains(&"NCName") {
            self.check_ncname(v)?;
            return Ok(Py::Str {
                s: v.py_str().into(),
                class: t,
                typed: None,
            });
        }
        if t == "URI" {
            // `URI.is_valid`: the regular expressions match a `str` only.
            let Some(s) = v.as_str() else {
                return Err(PyErr::new(
                    "TypeError",
                    format!(
                        "expected string or bytes-like object, got '{}'",
                        v.tp_name()
                    ),
                ));
            };
            if !(validate_uri(s) || validate_uri_reference(s)) {
                return Err(PyErr::new(
                    "ValueError",
                    format!("'{s}': is not a valid URI"),
                ));
            }
        }
        if mro.contains(&"URIorCURIE") {
            // `Identifier.__init__` checks `self.is_valid(v)` again: `URIorCURIE.is_valid` (or
            // `URI.is_valid`) for these classes, so it adds nothing.
            if !is_uri_or_curie(v) {
                return Err(PyErr::new(
                    "ValueError",
                    format!("{} is not a valid URI or CURIE", v.py_str()),
                ));
            }
            return Ok(Py::Str {
                s: v.py_str().into(),
                class: t,
                typed: Some(v.typed_node().flatten()),
            });
        }
        // An `extended_str` subclass: `TypedNode.__init__` keeps the value's node.
        Ok(Py::Str {
            s: v.py_str().into(),
            class: t,
            typed: Some(v.typed_node().flatten()),
        })
    }

    /// `NCName.__init__` (`metamodelcore.py` L60-71): `is_ncname(v) if v else True`.
    fn check_ncname(&self, v: &Py) -> PyResult<()> {
        if v.truthy() && !is_ncname(v)? {
            return Err(PyErr::new(
                "ValueError",
                format!("{}{}: Not a valid NCName", self.yaml_loc(v), v.py_str()),
            ));
        }
        Ok(())
    }

    /// `YAMLRoot._normalize_inlined` of the field's value `raw`.
    fn normalize_inlined(
        &self,
        raw: &Py,
        class: &'static str,
        key_name: &'static str,
        keyed: bool,
        is_list: bool,
        slot: &str,
    ) -> PyResult<Py> {
        let info = class_info(class);
        let value_field = info.fields.iter().map(|(f, _)| *f).find(|f| *f != key_name);
        let raw = match raw {
            Py::None => Py::List(Rc::default()),
            Py::Dict(_) | Py::List(_) | Py::JsonObj(_) => raw.clone(),
            other => Py::List(Rc::new(vec![other.clone()])),
        };
        let mut cooked = Cooked {
            loader: self,
            slot,
            key_name,
            keyed,
            is_list,
            keys: Vec::new(),
            list: Vec::new(),
            dict: Vec::new(),
        };
        let key = || Py::str_of(key_name);
        let build = |pairs: Vec<(Py, Py)>| self.construct(class, &pairs);
        match &raw {
            Py::List(entries) => {
                for entry in entries.iter() {
                    match entry {
                        Py::Dict(_) | Py::JsonObj(_) => {
                            let pairs = items(entry);
                            if pairs.len() == 1 {
                                let (lek, lev) = &pairs[0];
                                if lek.py_eq(&key()) && !is_dict_like(lev) {
                                    let obj = build(vec![(key(), lev.clone())])?;
                                    cooked.order_up(lev, obj)?;
                                } else if !(is_dict_like(lev) || matches!(lev, Py::List(_))) {
                                    let mut kwargs = vec![(key(), lek.clone())];
                                    if let Some(vf) = value_field {
                                        kwargs.push((Py::str_of(vf), lev.clone()));
                                    }
                                    let obj = build(kwargs)?;
                                    cooked.order_up(lek, obj)?;
                                } else {
                                    self.form_1(&pairs, class, &mut cooked)?;
                                }
                            } else {
                                let obj = self.call_as_dict(class, entry)?;
                                let k = obj_get(&obj, key_name);
                                cooked.order_up(&k, obj)?;
                            }
                        }
                        Py::List(inner) => {
                            let first = inner.first().cloned().ok_or_else(|| {
                                PyErr::new("IndexError", "list index out of range")
                            })?;
                            let mut kwargs = vec![(key(), first)];
                            let non_key = info.fields.iter().filter(|(f, _)| *f != key_name);
                            for ((f, _), v) in non_key.zip(inner.iter().skip(1)) {
                                kwargs.push((Py::str_of(*f), v.clone()));
                            }
                            let obj = build(kwargs)?;
                            let k = obj_get(&obj, key_name);
                            cooked.order_up(&k, obj)?;
                        }
                        lone => {
                            let obj = build(vec![(key(), lone.clone())])?;
                            cooked.order_up(lone, obj)?;
                        }
                    }
                }
            }
            _ => {
                let pairs = items(&raw);
                let vanilla = pairs
                    .iter()
                    .find(|(k, _)| k.py_eq(&key()))
                    .map(|(_, v)| v)
                    .filter(|v| !matches!(v, Py::None | Py::List(_)) && !is_dict_like(v));
                if let Some(k) = vanilla {
                    let obj = self.call_as_dict(class, &raw)?;
                    cooked.order_up(k, obj)?;
                } else {
                    for (k, v) in &pairs {
                        let v = match v {
                            Py::None => Py::Dict(Rc::default()),
                            other => other.clone(),
                        };
                        if is_dict_like(&v) {
                            self.form_1(&[(k.clone(), v)], class, &mut cooked)?;
                        } else {
                            let mut kwargs = vec![(key(), k.clone())];
                            if let Some(vf) = value_field {
                                kwargs.push((Py::str_of(vf), v));
                            }
                            let obj = build(kwargs)?;
                            cooked.order_up(k, obj)?;
                        }
                    }
                }
            }
        }
        Ok(if is_list {
            Py::List(Rc::new(cooked.list))
        } else {
            Py::Dict(Rc::new(cooked.dict))
        })
    }

    /// `form_1(entries)` of `_normalize_inlined`.
    fn form_1(
        &self,
        entries: &[(Py, Py)],
        class: &'static str,
        cooked: &mut Cooked<'_>,
    ) -> PyResult<()> {
        let key_name = cooked.key_name;
        for (key, raw_obj) in entries {
            let raw_obj = match raw_obj {
                Py::None => Py::Dict(Rc::default()),
                other => other.clone(),
            };
            let has_key = match &raw_obj {
                Py::Dict(pairs) => pairs.iter().any(|(k, _)| k.as_str() == Some(key_name)),
                Py::JsonObj(pairs) => pairs.iter().any(|(k, _)| &**k == key_name),
                Py::List(items) => items.iter().any(|i| i.as_str() == Some(key_name)),
                _ => false,
            };
            let raw_obj = if has_key {
                raw_obj
            } else {
                // `raw_obj = copy(raw_obj); raw_obj[key_name] = key`
                match &raw_obj {
                    Py::Dict(pairs) => {
                        let mut pairs = (**pairs).clone();
                        pairs.push((Py::str_of(key_name), key.clone()));
                        Py::Dict(Rc::new(pairs))
                    }
                    Py::JsonObj(pairs) => {
                        let mut pairs = (**pairs).clone();
                        pairs.push((key_name.into(), key.clone()));
                        Py::JsonObj(Rc::new(pairs))
                    }
                    other => {
                        return Err(PyErr::new(
                            "TypeError",
                            format!(
                                "{} indices must be integers or slices, not str",
                                other.tp_name()
                            ),
                        ));
                    }
                }
            };
            let obj = self.call_as_dict(class, &raw_obj)?;
            cooked.order_up(key, obj)?;
        }
        Ok(())
    }
}

/// `items(d)` of a `dict` or `JsonObj`.
fn items(x: &Py) -> Vec<(Py, Py)> {
    match x {
        Py::Dict(pairs) => (**pairs).clone(),
        Py::JsonObj(pairs) => pairs
            .iter()
            .filter(|(k, _)| &**k != "_root")
            .map(|(k, v)| (Py::str_of(k.clone()), v.clone()))
            .collect(),
        _ => Vec::new(),
    }
}

fn obj_get(obj: &Py, name: &str) -> Py {
    match obj {
        Py::Obj(o) => o.get(name),
        _ => Py::None,
    }
}

/// The collection `_normalize_inlined` builds, with `order_up`.
struct Cooked<'a> {
    loader: &'a Loader<'a>,
    slot: &'a str,
    key_name: &'static str,
    keyed: bool,
    is_list: bool,
    keys: Vec<Py>,
    list: Vec<Py>,
    dict: Vec<(Py, Py)>,
}

impl Cooked<'_> {
    /// `order_up(key, cooked_entry)`.
    fn order_up(&mut self, key: &Py, entry: Py) -> PyResult<()> {
        let entry_key = obj_get(&entry, self.key_name);
        if !entry_key.py_eq(key) {
            return Err(PyErr::new(
                "ValueError",
                format!(
                    "Slot: {} - attribute {} value ({}) does not match key ({})",
                    self.slot,
                    self.key_name,
                    self.loader.loc(&entry_key),
                    self.loader.loc(key)
                ),
            ));
        }
        if self.keyed {
            key.hashable()?;
            if self.keys.iter().any(|k| k.py_eq(key)) {
                return Err(PyErr::new(
                    "ValueError",
                    format!("{}: duplicate key", self.loader.loc(key)),
                ));
            }
            self.keys.push(key.clone());
        }
        if self.is_list {
            self.list.push(entry);
        } else {
            key.hashable()?;
            match self.dict.iter_mut().find(|(k, _)| k.py_eq(key)) {
                Some(slot) => slot.1 = entry,
                None => self.dict.push((key.clone(), entry)),
            }
        }
        Ok(())
    }
}

/// `Bool(v)` (`metamodelcore.py` L205-220).
fn bool_ctor(v: &Py) -> PyResult<Py> {
    if let Py::Bool(b) = v {
        return Ok(Py::Bool(*b));
    }
    let s = v.py_str();
    // `re.match(r"([Tt]rue)|(1)$", s)`: `$` also matches before a final newline.
    let matches = |word: &str, digit: &str| {
        s.starts_with(word)
            || s.starts_with(&word.to_lowercase())
            || s == digit
            || s == format!("{digit}\n")
    };
    if matches("True", "1") {
        Ok(Py::Bool(true))
    } else if matches("False", "0") {
        Ok(Py::Bool(false))
    } else {
        Err(PyErr::new(
            "ValueError",
            format!("{s}: Must be a boolean value"),
        ))
    }
}

/// `XSDDateTime(v)` (`metamodelcore.py` L296-340): the value's `isoformat()`.
fn xsd_datetime(v: &Py) -> PyResult<Py> {
    let iso = match v {
        Py::Temporal(t @ linkml_map_core::temporal::Temporal::DateTime(_)) => {
            // `str(datetime)` is `isoformat(sep=' ')`.
            let s = t.to_string();
            Some(format!("{}T{}", &s[..10], &s[11..]))
        }
        Py::Str { s, .. } => isodate::fromisoformat_isoformat(s),
        _ => None,
    };
    iso.map(Py::str_of).ok_or_else(|| {
        PyErr::new(
            "ValueError",
            format!("{} is not a valid datetime", v.py_str()),
        )
    })
}

/// `EnumClass(v)` (`utils/enumerations.py` `EnumDefinitionImpl.__init__`).
fn enum_ctor(class: &'static str, names: &HashSet<&'static str>, v: &Py) -> PyResult<Py> {
    v.hashable()?;
    match v.as_str() {
        Some(s) if names.contains(s) => Ok(Py::Enum {
            class,
            code: s.into(),
        }),
        _ => Err(PyErr::new(
            "ValueError",
            format!("Unknown {class} enumeration code: {}", v.py_str()),
        )),
    }
}

/// `URIorCURIE.is_valid(v)` (`metamodelcore.py` L111-136).
fn is_uri_or_curie(v: &Py) -> bool {
    let Some(s) = v.as_str() else {
        return false;
    };
    if validate_uri(s) || validate_uri_reference(s) {
        return true;
    }
    // `is_curie`
    if !validate_curie(s) || !s.contains(':') || s.contains("://") {
        return false;
    }
    let (ns, _) = s.split_once(':').unwrap_or_default();
    ns.is_empty() || is_ncname_str(ns)
}

/// Load the schema document `text` (named `mark_name` in YAML marks) as
/// `YAMLLoader().load(text, target_class=SchemaDefinition)` does.
///
/// # Errors
/// The exception upstream raises, as `Type: str(exc)`: PyYAML's ([`LoadError::Yaml`]) or
/// linkml-runtime's ([`LoadError::Construct`]).
pub(crate) fn load_schema_definition(
    text: &str,
    mark_name: &str,
    rawloader: bool,
) -> Result<Py, LoadError> {
    let data = crate::cyaml::load(text, mark_name).map_err(LoadError::Yaml)?;
    let loader = Loader {
        mark_name,
        rawloader,
    };
    loader
        .load_document(data)
        .map_err(|e| LoadError::Construct(e.0))
}

/// Why [`load_schema_definition`] failed, as `Type: str(exc)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LoadError {
    /// `yaml.load(..., DupCheckYamlLoader)` raised.
    Yaml(String),
    /// Building the `SchemaDefinition` raised.
    Construct(String),
}

impl LoadError {
    pub(crate) fn into_message(self) -> String {
        match self {
            LoadError::Yaml(m) | LoadError::Construct(m) => m,
        }
    }
}

/// `json.dumps`-style JSON of a loaded schema for the Rust backends: an instance's fields
/// that are set (not `None`, not an empty list or dict), enums as their code, dates as
/// `str()`.
pub(crate) fn to_json(x: &Py) -> serde_json::Value {
    use serde_json::Value as J;
    match x {
        Py::None => J::Null,
        Py::Bool(b) => J::Bool(*b),
        Py::Num { v, .. } => match v {
            Value::Int(i) => J::from(*i),
            Value::Float(f) => serde_json::Number::from_f64(*f)
                .map_or_else(|| J::String(object::num_repr(v)), J::Number),
            other => J::String(object::num_repr(other)),
        },
        Py::Str { s, .. } => J::String(s.to_string()),
        Py::Enum { code, .. } => J::String(code.to_string()),
        Py::Temporal(t) => J::String(t.to_string()),
        Py::List(items) => J::Array(items.iter().map(to_json).collect()),
        Py::Dict(pairs) => J::Object(
            pairs
                .iter()
                .map(|(k, v)| (k.py_str(), to_json(v)))
                .collect(),
        ),
        Py::JsonObj(pairs) => J::Object(
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), to_json(v)))
                .collect(),
        ),
        Py::Obj(o) => J::Object(
            o.fields
                .iter()
                .filter(|(_, v)| !v.is_empty())
                .map(|(k, v)| ((*k).to_owned(), to_json(v)))
                .collect(),
        ),
        Py::Other { repr, .. } => J::String(repr.to_string()),
    }
}

/// A type-annotated rendering of a loaded object, for comparing with upstream's (see
/// `tests/differential/schema_load_fuzz.py`).
// gate:internal — differential testing helper.
pub(crate) fn canonical(x: &Py) -> serde_json::Value {
    use serde_json::json;
    match x {
        Py::None => serde_json::Value::Null,
        Py::Bool(b) => json!(b),
        Py::Num { v, .. } => json!({"t": x.tp_name(), "v": object::num_repr(v)}),
        Py::Str { s, class, .. } => json!({"t": class, "v": &**s}),
        Py::Temporal(t) => json!({"t": x.tp_name(), "v": t.to_string()}),
        Py::List(items) => serde_json::Value::Array(items.iter().map(canonical).collect()),
        Py::Dict(pairs) => {
            json!({"dict": pairs.iter().map(|(k, v)| json!([canonical(k), canonical(v)])).collect::<Vec<_>>()})
        }
        Py::JsonObj(pairs) => {
            json!({"JsonObj": pairs.iter().map(|(k, v)| json!([&**k, canonical(v)])).collect::<Vec<_>>()})
        }
        Py::Obj(o) => {
            json!({"class": o.class, "fields": o.fields.iter().map(|(k, v)| json!([k, canonical(v)])).collect::<Vec<_>>()})
        }
        Py::Enum { class, code } => json!({"enum": class, "code": &**code}),
        Py::Other { type_name, repr } => json!({"t": type_name, "v": &**repr}),
    }
}
