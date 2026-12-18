//! `jsonschema.Draft202012Validator(schema).iter_errors(instance)` (python-jsonschema 4.26)
//! for the keywords the generated transformer-model schema uses, with the library's
//! message texts and error order, and `ValidationError.json_path`.
//!
//! Applied keywords, in the order each subschema lists them: `$ref` (local `#/$defs/...`),
//! `type`, `anyOf`, `additionalProperties`, `items`, `properties`, `required`, `enum`.
//! `format` asserts nothing without a format checker, and the annotations (`description`,
//! `title`, `examples`, ...) are not keywords that validate; a test checks that the schema
//! uses nothing else.

use serde_json::{Map, Value as Json};

use super::pyobj::{Obj, PyErr, PyResult};

/// One `ValidationError`: its `absolute_path` (instance keys and indices) and `message`.
#[derive(Debug, Clone)]
pub struct SchemaError {
    /// `error.absolute_path`.
    pub path: Vec<Obj>,
    /// `error.message`.
    pub message: String,
}

/// The keywords this port applies; every other key of a subschema must be an annotation.
pub const APPLIED: [&str; 8] = [
    "$ref",
    "type",
    "anyOf",
    "additionalProperties",
    "items",
    "properties",
    "required",
    "enum",
];

/// The non-validating keys the schema uses.
pub const IGNORED: [&str; 9] = [
    "$defs",
    "$id",
    "$schema",
    "description",
    "title",
    "format",
    "examples",
    "metamodel_version",
    "version",
];

/// A validator over `root` (whose `$defs` the `$ref`s name).
pub struct Validator<'s> {
    defs: &'s Map<String, Json>,
    root: &'s Json,
}

impl<'s> Validator<'s> {
    /// A validator for `root`.
    pub fn new(root: &'s Json) -> Self {
        static EMPTY: std::sync::OnceLock<Map<String, Json>> = std::sync::OnceLock::new();
        let defs = root
            .get("$defs")
            .and_then(Json::as_object)
            .unwrap_or_else(|| EMPTY.get_or_init(Map::new));
        Validator { defs, root }
    }

    /// `iter_errors(instance)`, all of them, in the order the generator yields them.
    ///
    /// # Errors
    /// What building a message raises (`repr` of an integer of more than 4300 digits).
    pub fn iter_errors(&self, instance: &Obj) -> PyResult<Vec<SchemaError>> {
        let mut out = Vec::new();
        let mut path = Vec::new();
        self.descend(instance, self.root, &mut path, &mut out)?;
        Ok(out)
    }

    fn error(path: &[Obj], message: String, out: &mut Vec<SchemaError>) {
        out.push(SchemaError {
            path: path.to_vec(),
            message,
        });
    }

    fn descend(
        &self,
        instance: &Obj,
        schema: &Json,
        path: &mut Vec<Obj>,
        out: &mut Vec<SchemaError>,
    ) -> PyResult<()> {
        let Some(schema) = schema.as_object() else {
            // `True` validates everything; the schema has no `False` subschema.
            return Ok(());
        };
        for (keyword, value) in schema {
            match keyword.as_str() {
                "$ref" => {
                    let target = value
                        .as_str()
                        .and_then(|r| r.strip_prefix("#/$defs/"))
                        .and_then(|name| self.defs.get(name))
                        .ok_or_else(|| {
                            PyErr::new("referencing.exceptions.Unresolvable", value.to_string())
                        })?;
                    self.descend(instance, target, path, out)?;
                }
                "type" => {
                    let types: Vec<&str> = match value {
                        Json::String(t) => vec![t.as_str()],
                        Json::Array(ts) => ts.iter().filter_map(Json::as_str).collect(),
                        _ => Vec::new(),
                    };
                    if !types.iter().any(|t| is_type(instance, t)) {
                        let reprs: Vec<String> = types
                            .iter()
                            .map(|t| linkml_map_core::pyfmt::py_repr_str(t))
                            .collect();
                        Self::error(
                            path,
                            format!("{} is not of type {}", instance.repr()?, reprs.join(", ")),
                            out,
                        );
                    }
                }
                "anyOf" => {
                    let subschemas = value.as_array().map(Vec::as_slice).unwrap_or_default();
                    let mut valid = false;
                    for sub in subschemas {
                        let mut errs = Vec::new();
                        self.descend(instance, sub, path, &mut errs)?;
                        if errs.is_empty() {
                            valid = true;
                            break;
                        }
                    }
                    if !valid {
                        Self::error(
                            path,
                            format!(
                                "{} is not valid under any of the given schemas",
                                instance.repr()?
                            ),
                            out,
                        );
                    }
                }
                "additionalProperties" => {
                    let Obj::Dict(d) = instance else { continue };
                    let properties = schema.get("properties").and_then(Json::as_object);
                    let extras: Vec<(Obj, Obj)> = d
                        .borrow()
                        .items()
                        .into_iter()
                        .filter(|(k, _)| {
                            !k.as_str()
                                .is_some_and(|k| properties.is_some_and(|p| p.contains_key(k)))
                        })
                        .collect();
                    if value.is_object() {
                        // PARITY: `for extra in extras` walks a `set`, in hash order; each
                        // extra key has its own path, so the sort by `json_path` orders
                        // their errors whatever the walk.
                        for (k, v) in extras {
                            // PARITY: `descend(..., path=extra)` adds the key to the error's
                            // path only `if path is not None`: under a `None` key the error
                            // keeps its parent's path.
                            let keyed = !k.is_none();
                            if keyed {
                                path.push(k);
                            }
                            let result = self.descend(&v, value, path, out);
                            if keyed {
                                path.pop();
                            }
                            result?;
                        }
                    } else if value == &Json::Bool(false) && !extras.is_empty() {
                        // `sorted(extras, key=str)`: a stable sort of the set's walk, which
                        // only keys with the same `str()` (`1` and `'1'`) leave to hash order.
                        let mut keyed = extras
                            .into_iter()
                            .map(|(k, _)| Ok((k.py_str()?, k)))
                            .collect::<PyResult<Vec<_>>>()?;
                        keyed.sort_by(|a, b| a.0.cmp(&b.0));
                        let reprs = keyed
                            .iter()
                            .map(|(_, k)| k.repr())
                            .collect::<PyResult<Vec<_>>>()?;
                        let verb = if reprs.len() == 1 { "was" } else { "were" };
                        Self::error(
                            path,
                            format!(
                                "Additional properties are not allowed ({} {verb} unexpected)",
                                reprs.join(", ")
                            ),
                            out,
                        );
                    }
                }
                "items" => {
                    let Obj::List(l) = instance else { continue };
                    let items = l.borrow().clone();
                    for (index, item) in items.iter().enumerate() {
                        path.push(Obj::Int(i64::try_from(index).unwrap_or(i64::MAX)));
                        let result = self.descend(item, value, path, out);
                        path.pop();
                        result?;
                    }
                }
                "properties" => {
                    let Obj::Dict(d) = instance else { continue };
                    let Some(properties) = value.as_object() else {
                        continue;
                    };
                    for (property, subschema) in properties {
                        let child = d.borrow().get_str(property);
                        if let Some(child) = child {
                            path.push(Obj::str(property));
                            let result = self.descend(&child, subschema, path, out);
                            path.pop();
                            result?;
                        }
                    }
                }
                "required" => {
                    let Obj::Dict(d) = instance else { continue };
                    for property in value.as_array().map(Vec::as_slice).unwrap_or_default() {
                        let Some(property) = property.as_str() else {
                            continue;
                        };
                        if !d.borrow().contains_str(property) {
                            Self::error(
                                path,
                                format!(
                                    "{} is a required property",
                                    linkml_map_core::pyfmt::py_repr_str(property)
                                ),
                                out,
                            );
                        }
                    }
                }
                "enum" => {
                    let values = value.as_array().map(Vec::as_slice).unwrap_or_default();
                    let matches = values.iter().any(|each| json_equal(each, instance));
                    if !matches {
                        let enums: Vec<Obj> = values.iter().map(Obj::from_json).collect();
                        Self::error(
                            path,
                            format!(
                                "{} is not one of {}",
                                instance.repr()?,
                                Obj::list(enums).repr()?
                            ),
                            out,
                        );
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

/// `TypeChecker.is_type` of the Draft 2020-12 checker.
fn is_type(instance: &Obj, ty: &str) -> bool {
    match ty {
        "object" => matches!(instance, Obj::Dict(_)),
        "array" => matches!(instance, Obj::List(_)),
        "string" => matches!(instance, Obj::Str(_)),
        "null" => instance.is_none(),
        "boolean" => matches!(instance, Obj::Bool(_)),
        "number" => matches!(instance, Obj::Int(_) | Obj::Big(_) | Obj::Float(_)),
        "integer" => match instance {
            Obj::Int(_) | Obj::Big(_) => true,
            Obj::Float(f) => f.is_finite() && f.fract() == 0.0,
            _ => false,
        },
        _ => false,
    }
}

/// `jsonschema._utils.equal(each, instance)` of an `enum` member (always a `str` here).
fn json_equal(each: &Json, instance: &Obj) -> bool {
    match each {
        Json::String(s) => instance.as_str() == Some(s.as_str()),
        other => Obj::from_json(other).py_eq(instance),
    }
}

/// `ValidationError.json_path`.
///
/// # Errors
/// `TypeError` for a key that is neither an `int` (`bool` included) nor a `str`, which
/// `re.match` refuses; `ValueError` for `str()` of an integer of more than 4300 digits.
pub fn json_path(path: &[Obj]) -> PyResult<String> {
    let mut out = String::from("$");
    for elem in path {
        match elem {
            Obj::Int(_) | Obj::Big(_) | Obj::Bool(_) => {
                out.push('[');
                out.push_str(&elem.py_str()?);
                out.push(']');
            }
            Obj::Str(s) => {
                if json_path_compatible(s) {
                    out.push('.');
                    out.push_str(s);
                } else {
                    out.push_str("['");
                    out.push_str(&s.replace('\\', "\\\\").replace('\'', "\\'"));
                    out.push_str("']");
                }
            }
            other => {
                return Err(PyErr::new(
                    "TypeError",
                    format!(
                        "expected string or bytes-like object, got '{}'",
                        other.tp_name()
                    ),
                ));
            }
        }
    }
    Ok(out)
}

/// `_JSON_PATH_COMPATIBLE_PROPERTY_PATTERN.match(s)`: `^[a-zA-Z][a-zA-Z0-9_]*$`, whose `$`
/// also matches before a final newline.
fn json_path_compatible(s: &str) -> bool {
    let s = s.strip_suffix('\n').unwrap_or(s);
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_path_formats_like_jsonschema() {
        let p = |items: Vec<Obj>| json_path(&items).unwrap();
        assert_eq!(p(vec![]), "$");
        assert_eq!(
            p(vec![Obj::str("a"), Obj::Int(0), Obj::str("b_1")]),
            "$.a[0].b_1"
        );
        assert_eq!(p(vec![Obj::str("a b")]), "$['a b']");
        assert_eq!(p(vec![Obj::str("it's\\")]), "$['it\\'s\\\\']");
        assert_eq!(p(vec![Obj::str("_x")]), "$['_x']");
        assert_eq!(p(vec![Obj::str("ab\n")]), "$.ab\n");
        assert_eq!(p(vec![Obj::Bool(true)]), "$[True]");
        assert!(json_path(&[Obj::None]).is_err());
        assert!(json_path(&[Obj::Float(1.5)]).is_err());
    }
}
