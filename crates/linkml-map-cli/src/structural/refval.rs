//! `linkml_runtime.processing.referencevalidator.ReferenceValidator.normalize` (linkml-runtime
//! 1.12.1) over the derived `transformer_model` schema, with `expand_all = True`, as
//! `spec_normalizer._shape_normalizer()` configures it.
//!
//! Only the normalised object matters to `validate-spec` (the `Report` is discarded), and
//! whether normalisation raises: `_normalize_and_collect_messages` swallows the exception
//! and validates the dict as far as it was normalised. So this port returns the object, or
//! the exception, and reproduces every place a report entry itself raises (the
//! `ValidationResult` of a key the class does not declare is refused when the key is not
//! a valid URI or CURIE, `str()` of a subject holding an integer of more than 4300
//! digits). `ReferenceValidator` never mutates its input; it copies.
//!
//! The derived schema's facts are vendored in `transformer_model.derived.json` (see
//! `tools/gen_structural_model.py`), which refuses to regenerate them when the model uses
//! a feature not ported here (aliases, rules, classification rules, slot constraints,
//! collection-form annotations).

use std::collections::HashMap;
use std::sync::OnceLock;

use indexmap::IndexMap;
use serde::Deserialize;

use super::pyobj::{Dict, Obj, PyErr, PyResult, py_float};
use super::uri::is_uri_or_curie;

/// One induced attribute of a class (`SlotDefinition`).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Attr {
    name: String,
    range: Option<String>,
    #[serde(default)]
    multivalued: bool,
    #[serde(default)]
    inlined: bool,
    #[serde(default)]
    inlined_as_list: bool,
    #[serde(default)]
    identifier: bool,
    #[serde(default)]
    key: bool,
    #[serde(default)]
    designates_type: bool,
    #[serde(default)]
    required: bool,
    #[serde(default)]
    recommended: bool,
}

#[derive(Debug, Deserialize)]
struct RawClass {
    any: bool,
    tree_root: bool,
    attributes: Vec<Attr>,
}

#[derive(Debug, Deserialize)]
struct RawModel {
    classes: IndexMap<String, RawClass>,
    enums: HashMap<String, Vec<String>>,
    types: HashMap<String, String>,
}

/// A class of the derived schema.
#[derive(Debug)]
pub struct Class {
    name: String,
    /// `class_uri == "linkml:Any"`.
    any: bool,
    attributes: IndexMap<String, Attr>,
}

/// The derived `transformer_model` schema, as far as `ReferenceValidator` reads it.
#[derive(Debug)]
pub struct Model {
    classes: IndexMap<String, Class>,
    enums: HashMap<String, Vec<String>>,
    /// Type name to its `XSD_OR_BASE_TO_PYTHON` key.
    types: HashMap<String, String>,
    root: String,
}

/// The vendored model.
pub fn model() -> &'static Model {
    static MODEL: OnceLock<Model> = OnceLock::new();
    MODEL.get_or_init(|| {
        let raw: RawModel = serde_json::from_str(include_str!("transformer_model.derived.json"))
            .expect("vendored transformer_model.derived.json");
        let roots: Vec<&String> = raw
            .classes
            .iter()
            .filter(|(_, c)| c.tree_root)
            .map(|(n, _)| n)
            .collect();
        assert_eq!(roots.len(), 1, "one tree_root class");
        let root = roots[0].clone();
        let classes = raw
            .classes
            .into_iter()
            .map(|(name, c)| {
                let attributes = c
                    .attributes
                    .into_iter()
                    .map(|a| (a.name.clone(), a))
                    .collect();
                (
                    name.clone(),
                    Class {
                        name,
                        any: c.any,
                        attributes,
                    },
                )
            })
            .collect();
        Model {
            classes,
            enums: raw.enums,
            types: raw.types,
            root,
        }
    })
}

/// What a slot's range names.
enum RangeElement<'m> {
    Class(&'m Class),
    Enum(&'m [String]),
    Type(&'m str),
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CollectionForm {
    NonCollection,
    List,
    ExpandedDict,
}

impl Model {
    /// `ReferenceValidator.normalize(input_object)`: against the schema's root class.
    ///
    /// # Errors
    /// What the Python raises.
    pub fn normalize(&self, input: &Obj) -> PyResult<Obj> {
        // `_create_index_slot`.
        let mut slot = Attr {
            name: "temp".to_owned(),
            range: Some(self.root.clone()),
            inlined: true,
            ..Attr::default()
        };
        if matches!(input, Obj::List(_)) {
            slot.inlined_as_list = true;
            slot.multivalued = true;
        }
        self.normalize_slot_value(input, &slot)
    }

    /// `_slot_range_element`.
    fn range_element(&self, slot: &Attr) -> RangeElement<'_> {
        let Some(range) = slot.range.as_deref() else {
            return RangeElement::None;
        };
        if let Some(c) = self.classes.get(range) {
            RangeElement::Class(c)
        } else if let Some(e) = self.enums.get(range) {
            RangeElement::Enum(e)
        } else if let Some(t) = self.types.get(range) {
            RangeElement::Type(t)
        } else {
            RangeElement::None
        }
    }

    /// `_identifier_slot`.
    fn identifier_slot(class: &Class) -> Option<&Attr> {
        class.attributes.values().find(|a| a.identifier || a.key)
    }

    /// `_slot_as_simple_dict_value_slot`.
    fn simple_dict_value_slot(&self, slot: &Attr) -> Option<&Attr> {
        if !slot.inlined || slot.inlined_as_list {
            return None;
        }
        let RangeElement::Class(class) = self.range_element(slot) else {
            return None;
        };
        let mut non_pk = class
            .attributes
            .values()
            .filter(|a| !a.identifier && !a.key);
        match (non_pk.next(), non_pk.next()) {
            (Some(only), None) => Some(only),
            _ => None,
        }
    }

    /// `infer_slot_collection_form` (no `collection_form` annotations; `expand_all`).
    fn infer_form(slot: &Attr) -> CollectionForm {
        if !slot.multivalued {
            CollectionForm::NonCollection
        } else if !slot.inlined || slot.inlined_as_list {
            CollectionForm::List
        } else {
            CollectionForm::ExpandedDict
        }
    }

    /// `normalize_slot_value`.
    fn normalize_slot_value(&self, input: &Obj, slot: &Attr) -> PyResult<Obj> {
        let range_element = self.range_element(slot);
        let form = Self::infer_form(slot);
        let copied = input.shallow_copy();
        let pk = match range_element {
            RangeElement::Class(c) => Self::identifier_slot(c).map(|a| a.name.as_str()),
            _ => None,
        };
        let normalized = self.normalize_to_collection_form(form, copied, slot, pk)?;
        // The report of a required or recommended slot left empty: `str(input_object)`.
        if (slot.required || slot.recommended) && !normalized.truthy() {
            input.py_str()?;
        }
        let simple = self.simple_dict_value_slot(slot);
        if let (Obj::Dict(d), true) = (&normalized, slot.multivalued) {
            let items = d.borrow().items();
            let mut out = Dict::default();
            for (k, v) in items {
                let value = self.normalize_instance(&v, simple.unwrap_or(slot))?;
                out.set(k, value)?;
            }
            return Ok(Obj::dict(out));
        }
        if is_list_of_lists(&normalized) {
            return Err(PyErr::new(
                "NotImplementedError",
                format!("List of Lists: {}", normalized.py_str()?),
            ));
        }
        if let Obj::List(l) = &normalized {
            let items = l.borrow().clone();
            let out = items
                .iter()
                .map(|v| self.normalize_instance(v, slot))
                .collect::<PyResult<Vec<_>>>()?;
            return Ok(Obj::list(out));
        }
        self.normalize_instance(&normalized, slot)
    }

    /// `normalize_to_collection_form` (`ensure_non_collection`, `ensure_list`,
    /// `ensure_expanded_dict`).
    fn normalize_to_collection_form(
        &self,
        form: CollectionForm,
        input: Obj,
        slot: &Attr,
        pk: Option<&str>,
    ) -> PyResult<Obj> {
        // A list of lists is linearised only for a `linkml:elements` slot, which the model
        // has none of.
        if is_list_of_lists(&input) {
            return Ok(input);
        }
        match form {
            CollectionForm::NonCollection => Ok(match &input {
                Obj::List(l) => l.borrow().first().cloned().unwrap_or(Obj::None),
                // `_is_dict_collection` needs a multivalued slot.
                _ => input,
            }),
            CollectionForm::List => match &input {
                Obj::List(_) => Ok(input),
                Obj::Dict(d) => {
                    let items = d.borrow().items();
                    let mut out = Vec::with_capacity(items.len());
                    for (k, v) in items {
                        let v = match pk {
                            Some(pk) => {
                                let v = v.shallow_copy();
                                v.setitem(Obj::str(pk), k)?;
                                v
                            }
                            None => v,
                        };
                        out.push(v);
                    }
                    Ok(Obj::list(out))
                }
                _ => Ok(Obj::list(vec![input])),
            },
            CollectionForm::ExpandedDict => match &input {
                Obj::List(l) => {
                    let items = l.borrow().clone();
                    let pk_obj = pk.map_or(Obj::None, Obj::str);
                    let mut out = Dict::default();
                    for v in items {
                        let key = v.get_attr_get(&pk_obj)?;
                        out.set(key, v)?;
                    }
                    Ok(Obj::dict(out))
                }
                Obj::Dict(d) => {
                    let items = d.borrow().items();
                    let simple = self.simple_dict_value_slot(slot);
                    let simple_values = simple.is_some()
                        && items
                            .iter()
                            .any(|(_, v)| !v.is_none() && v.as_dict().is_none() && v.truthy());
                    let mut out = Dict::default();
                    for (k, v) in items {
                        let v = match simple {
                            Some(simple) if simple_values => simple_to_dict(v, &simple.name),
                            _ => v,
                        };
                        let value = add_pk(v, pk, &k)?;
                        out.set(k, value)?;
                    }
                    Ok(Obj::dict(out))
                }
                // `ensure_expanded_dict` returns nothing for anything else.
                _ => Ok(Obj::None),
            },
        }
    }

    /// `normalize_instance`.
    fn normalize_instance(&self, input: &Obj, slot: &Attr) -> PyResult<Obj> {
        if input.is_none() {
            return Ok(Obj::None);
        }
        match self.range_element(slot) {
            RangeElement::Class(class) => {
                if slot.inlined {
                    if let Obj::Dict(_) = input {
                        self.normalize_object(input, class)
                    } else {
                        // The `DictCollectionFormConstraint` report: `str(input_object)`.
                        input.py_str()?;
                        Ok(input.clone())
                    }
                } else {
                    self.normalize_reference(input, class)
                }
            }
            RangeElement::Enum(values) => {
                // `input_object not in target.permissible_values` (a dict).
                if !input.hashable() {
                    return Err(PyErr::new(
                        "TypeError",
                        format!("unhashable type: '{}'", input.type_name()),
                    ));
                }
                let known = input
                    .as_str()
                    .is_some_and(|s| values.iter().any(|v| v == s));
                if !known {
                    input.py_str()?;
                }
                Ok(input.clone())
            }
            RangeElement::Type(kind) => normalize_type(input, Some(kind)),
            RangeElement::None => Ok(input.clone()),
        }
    }

    /// `normalize_reference`.
    fn normalize_reference(&self, input: &Obj, class: &Class) -> PyResult<Obj> {
        let Some(pk) = Self::identifier_slot(class) else {
            return Err(PyErr::new(
                "AssertionError",
                format!("Cannot normalize: no primary key for {}", class.name),
            ));
        };
        let kind = pk
            .range
            .as_deref()
            .and_then(|r| self.types.get(r))
            .map(String::as_str);
        normalize_type(input, kind)
    }

    /// `normalize_object`.
    fn normalize_object(&self, input: &Obj, target: &Class) -> PyResult<Obj> {
        let Obj::Dict(d) = input else {
            return Err(PyErr::new(
                "AssertionError",
                "Cannot normalize: expected dict",
            ));
        };
        if target.any {
            return Ok(input.clone());
        }
        // The loop runs over the declared class's attributes even after `designates_type`
        // has switched `target` (the `values()` view is taken once).
        let declared = target;
        let mut target = target;
        for slot in declared.attributes.values() {
            let present = d.borrow().contains_str(&slot.name);
            if (slot.required || slot.recommended) && !present && !(slot.identifier || slot.key) {
                // The report's `str(input_object)`.
                input.py_str()?;
            }
            if slot.designates_type && present {
                let value = d.borrow().get_str(&slot.name).unwrap_or(Obj::None);
                // `_class_name_from_value` of a `string` slot.
                let name = match slot.range.as_deref() {
                    Some("uriorcurie") => {
                        return Err(PyErr::new("NotImplementedError", ""));
                    }
                    Some("curie") => {
                        let text = value.py_str()?;
                        text.split(':').next().unwrap_or_default().to_owned()
                    }
                    _ => value.py_str()?,
                };
                target = self.classes.get(&name).ok_or_else(|| {
                    PyErr::new("KeyError", Obj::str(&name).repr().unwrap_or(name))
                })?;
            }
        }
        let mut out = Dict::default();
        let items = d.borrow().items();
        for (k, v) in items {
            // PARITY: a key no attribute is named after is matched against each attribute's
            // `alias` (`a.alias == k`); none has one, so a `None` key is taken for the first
            // attribute and its value normalised as that slot's.
            let attr = match &k {
                Obj::Str(name) => target.attributes.get(&**name),
                Obj::None => target.attributes.values().next(),
                _ => None,
            };
            match attr {
                Some(attr) => {
                    let value = self.normalize_slot_value(&v, attr)?;
                    out.set(k, value)?;
                }
                None => {
                    // The `ClosedClassConstraint` report: `str(input_object)`, then the key
                    // becomes a `NodeId` (`URIorCURIE`), which strict mode validates.
                    input.py_str()?;
                    let valid = match &k {
                        Obj::None => true,
                        Obj::Str(s) => is_uri_or_curie(s),
                        _ => false,
                    };
                    if !valid {
                        return Err(PyErr::new(
                            "ValueError",
                            format!("{} is not a valid URI or CURIE", k.py_str()?),
                        ));
                    }
                    out.set(k, v)?;
                }
            }
        }
        Ok(Obj::dict(out))
    }
}

/// `_is_list_of_lists`.
fn is_list_of_lists(x: &Obj) -> bool {
    x.as_list()
        .is_some_and(|l| matches!(l.borrow().first(), Some(Obj::List(_))))
}

/// `_simple_to_dict`.
fn simple_to_dict(v: Obj, name: &str) -> Obj {
    if v.as_dict().is_some() {
        return v;
    }
    let mut d = Dict::default();
    d.set_str(name, v);
    Obj::dict(d)
}

/// `_add_pk`.
fn add_pk(obj: Obj, pk: Option<&str>, key: &Obj) -> PyResult<Obj> {
    let pk_obj = pk.map_or(Obj::None, Obj::str);
    if obj.is_none() {
        let mut d = Dict::default();
        d.set(pk_obj, key.clone())?;
        return Ok(Obj::dict(d));
    }
    if !obj.contains(&pk_obj)? {
        let copied = obj.shallow_copy();
        copied.setitem(pk_obj, key.clone())?;
        return Ok(copied);
    }
    Ok(obj)
}

/// `normalize_type` for the type kinds the model's slots use (`XSD_OR_BASE_TO_PYTHON`
/// keys); the slots carry no `maximum_value` / `minimum_value` / `pattern` /
/// `equals_string` to check afterwards.
///
/// Where a coercion fails with `ValueError` the report's `ValidationResult` takes
/// `str(input_object)`, which raises again for an integer of more than 4300 digits.
fn normalize_type(input: &Obj, kind: Option<&str>) -> PyResult<Obj> {
    if input.is_none() {
        return Ok(Obj::None);
    }
    let Some(kind) = kind else {
        return Ok(input.clone());
    };
    match kind {
        "xsd:string" => match input {
            Obj::Str(_) => Ok(input.clone()),
            _ => Ok(Obj::str(&input.py_str()?)),
        },
        "xsd:boolean" => match input {
            Obj::Bool(_) => Ok(input.clone()),
            _ => {
                // `Bool(v)`: `bool_true.match(str(v))` / `bool_false.match(str(v))`, else a
                // (caught) `ValueError`.
                let text = input.py_str()?;
                Ok(match bool_text(&text) {
                    Some(b) => Obj::Bool(b),
                    None => input.clone(),
                })
            }
        },
        "xsd:float" => match input {
            Obj::Float(_) => Ok(input.clone()),
            _ => match py_float(input) {
                Ok(f) => Ok(Obj::Float(f)),
                Err(e) if e.class == "ValueError" => {
                    input.py_str()?;
                    Ok(input.clone())
                }
                Err(e) => Err(e),
            },
        },
        "xsd:date" => match input {
            // `str(XSDDate(s))` is `s` when valid; otherwise the (caught) error leaves it.
            Obj::Str(_) => Ok(input.clone()),
            Obj::Temporal(t @ linkml_map_core::temporal::Temporal::Date(_)) => {
                Ok(Obj::str(&Obj::isoformat(t)))
            }
            // `XSDDate(datetime)`: not a valid date, a caught `ValueError`.
            Obj::Temporal(_) => Ok(input.clone()),
            // `XSDDate.is_valid` runs `re.match` on it.
            other => Err(PyErr::new(
                "TypeError",
                format!(
                    "expected string or bytes-like object, got '{}'",
                    other.tp_name()
                ),
            )),
        },
        "URIorCURIE" => {
            // A `str` comes back unchanged, valid or not; anything else is `str()`-ed by
            // `str.__new__`, then refused by `is_valid` (a caught `ValueError`).
            if !matches!(input, Obj::Str(_)) {
                input.py_str()?;
            }
            Ok(input.clone())
        }
        "URI" => match input {
            Obj::Str(_) => Ok(input.clone()),
            // `str.__new__`, then `URI.is_valid` runs `re.match` on the object.
            other => {
                other.py_str()?;
                Err(PyErr::new(
                    "TypeError",
                    format!(
                        "expected string or bytes-like object, got '{}'",
                        other.tp_name()
                    ),
                ))
            }
        },
        other => panic!("type kind {other} is not ported (see gen_structural_model.py)"),
    }
}

/// `Bool.bool_true.match(text)` / `Bool.bool_false.match(text)`: `([Tt]rue)|(1)$`, so a
/// text starting with `True` / `true`, or `1` (before an optional final newline).
fn bool_text(text: &str) -> Option<bool> {
    let only = |digit: &str| text == digit || text.strip_suffix('\n') == Some(digit);
    if text.starts_with("True") || text.starts_with("true") || only("1") {
        Some(true)
    } else if text.starts_with("False") || text.starts_with("false") || only("0") {
        Some(false)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every range an attribute (or a primary key of a referenced class) uses is a class,
    /// an enum, or a type whose coercion is ported.
    #[test]
    fn every_range_is_ported() {
        let m = model();
        for class in m.classes.values() {
            for attr in class.attributes.values() {
                if let RangeElement::Type(kind) = m.range_element(attr) {
                    let _ = normalize_type(&Obj::str("x"), Some(kind));
                }
                if let (RangeElement::Class(c), false) = (m.range_element(attr), attr.inlined) {
                    let pk = Model::identifier_slot(c).expect("a referenced class has a key");
                    let kind = pk.range.as_deref().and_then(|r| m.types.get(r));
                    let _ = normalize_type(&Obj::str("x"), kind.map(String::as_str));
                }
            }
        }
    }

    #[test]
    fn bool_text_follows_the_regexes() {
        assert_eq!(bool_text("True"), Some(true));
        assert_eq!(bool_text("truex"), Some(true));
        assert_eq!(bool_text("1"), Some(true));
        assert_eq!(bool_text("1\n"), Some(true));
        assert_eq!(bool_text("10"), None);
        assert_eq!(bool_text("False"), Some(false));
        assert_eq!(bool_text("0"), Some(false));
        assert_eq!(bool_text("yes"), None);
        assert_eq!(bool_text("1.0"), None);
    }
}
