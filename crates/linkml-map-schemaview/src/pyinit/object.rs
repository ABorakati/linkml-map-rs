//! The Python objects linkml-runtime builds a schema from, as far as its constructors can
//! tell them apart: the values `DupCheckYamlLoader` loads (`extended_str`, `extended_int` and
//! `extended_float` carry the YAML node they came from), the `str` subclasses the metamodel
//! coerces them to, the `JsonObj` a `dict` becomes once it is set on a `YAMLRoot`
//! (`jsonasobj2/_jsonobj.py` `JsonObj.__setattr__`), and metamodel instances.

use std::rc::Rc;

use linkml_map_core::pyfmt::{py_float_repr, py_repr_str};
use linkml_map_core::temporal::Temporal;
use linkml_map_core::value::Value;

use super::unicode_tables::{DECIMAL, ID_CONTINUE, ID_START, NAME_CHAR, NAME_START, SPACE};

/// `TypedNode._s`: where the node started, `(line, column)` from 0.
pub(crate) type Mark = Option<(usize, usize)>;

/// A Python exception, rendered `Type: str(exc)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PyErr(pub(crate) String);

impl PyErr {
    pub(crate) fn new(class: &str, message: impl std::fmt::Display) -> Self {
        PyErr(format!("{class}: {message}"))
    }
}

pub(crate) type PyResult<T> = Result<T, PyErr>;

/// A Python object.
#[derive(Clone, Debug)]
pub(crate) enum Py {
    None,
    Bool(bool),
    /// An `int` (`Value::Int`/`Value::BigInt`) or a `float` (`Value::Float`); `typed` is
    /// `Some(_s)` for the loader's `extended_int`/`extended_float`.
    Num {
        v: Value,
        typed: Option<Mark>,
    },
    /// A `str` of class `class` (`str`, `extended_str`, or a metamodel type); `typed` is
    /// `Some(_s)` when the class is a `TypedNode`.
    Str {
        s: Rc<str>,
        class: &'static str,
        typed: Option<Mark>,
    },
    /// `datetime.date` / `datetime.datetime`.
    Temporal(Temporal),
    List(Rc<Vec<Py>>),
    /// A `dict`, its pairs in order.
    Dict(Rc<Vec<(Py, Py)>>),
    /// A `JsonObj` (the `__dict__` of one, `_if_missing` left out): its keys are `str`.
    JsonObj(Rc<Vec<(Rc<str>, Py)>>),
    /// A metamodel instance: its class and its fields, in dataclass order.
    Obj(Rc<Instance>),
    /// An `EnumDefinitionImpl` instance: its class and code.
    Enum {
        class: &'static str,
        code: Rc<str>,
    },
    /// Another object YAML builds (`bytes`, `set`, an `omap`'s pairs): its type and repr.
    Other {
        type_name: &'static str,
        repr: Rc<str>,
    },
}

/// A metamodel instance.
#[derive(Clone, Debug)]
pub(crate) struct Instance {
    pub(crate) class: &'static str,
    pub(crate) fields: Vec<(&'static str, Py)>,
}

impl Instance {
    pub(crate) fn get(&self, name: &str) -> Py {
        self.fields
            .iter()
            .find(|(n, _)| *n == name)
            .map_or(Py::None, |(_, v)| v.clone())
    }
}

impl Py {
    pub(crate) fn str_of(s: impl Into<Rc<str>>) -> Py {
        Py::Str {
            s: s.into(),
            class: "str",
            typed: None,
        }
    }

    /// `type(x).__name__` as C code names it (`tp_name`): `datetime.date`, `extended_str`.
    pub(crate) fn tp_name(&self) -> &'static str {
        match self {
            Py::None => "NoneType",
            Py::Bool(_) => "bool",
            Py::Num { v, typed } => match (v, typed) {
                (Value::Float(_), Some(_)) => "extended_float",
                (Value::Float(_), None) => "float",
                (_, Some(_)) => "extended_int",
                (_, None) => "int",
            },
            Py::Str { class, .. } => class,
            Py::Temporal(Temporal::Date(_)) => "datetime.date",
            Py::Temporal(Temporal::DateTime(_)) => "datetime.datetime",
            Py::List(_) => "list",
            Py::Dict(_) => "dict",
            Py::JsonObj(_) => "JsonObj",
            Py::Obj(o) => o.class,
            Py::Enum { class, .. } => class,
            Py::Other { type_name, .. } => type_name,
        }
    }

    pub(crate) fn is_int(&self) -> bool {
        matches!(self, Py::Bool(_))
            || matches!(self, Py::Num { v, .. } if !matches!(v, Value::Float(_)))
    }

    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            Py::Str { s, .. } => Some(s),
            _ => None,
        }
    }

    /// `isinstance(x, TypedNode)`, and its `_s`.
    pub(crate) fn typed_node(&self) -> Option<Mark> {
        match self {
            Py::Num { typed, .. } | Py::Str { typed, .. } => *typed,
            _ => None,
        }
    }

    /// `bool(x)`.
    pub(crate) fn truthy(&self) -> bool {
        match self {
            Py::None => false,
            Py::Bool(b) => *b,
            Py::Num { v, .. } => v.is_truthy(),
            Py::Str { s, .. } => !s.is_empty(),
            Py::Temporal(_) | Py::Obj(_) | Py::Enum { .. } | Py::Other { .. } => true,
            Py::List(items) => !items.is_empty(),
            Py::Dict(pairs) => !pairs.is_empty(),
            // `JsonObj.__bool__`: `any(self._keys())`.
            Py::JsonObj(pairs) => pairs.iter().any(|(k, _)| !k.is_empty()),
        }
    }

    /// `is_empty(v)` (`utils/formatutils.py`): `None`, or an empty `dict`, `list` or `JsonObj`.
    pub(crate) fn is_empty(&self) -> bool {
        match self {
            Py::None => true,
            Py::List(_) | Py::Dict(_) | Py::JsonObj(_) => !self.truthy(),
            _ => false,
        }
    }

    /// `repr(x)`.
    pub(crate) fn repr(&self) -> String {
        match self {
            Py::None => "None".to_owned(),
            Py::Bool(b) => if *b { "True" } else { "False" }.to_owned(),
            Py::Num { v, .. } => num_repr(v),
            Py::Str { s, .. } => py_repr_str(s),
            Py::Temporal(t) => t.repr(),
            Py::List(items) => {
                let inner: Vec<String> = items.iter().map(Py::repr).collect();
                format!("[{}]", inner.join(", "))
            }
            Py::Dict(pairs) => {
                let inner: Vec<String> = pairs
                    .iter()
                    .map(|(k, v)| format!("{}: {}", k.repr(), v.repr()))
                    .collect();
                format!("{{{}}}", inner.join(", "))
            }
            Py::JsonObj(pairs) => json_obj_repr(pairs),
            Py::Obj(o) => format!("{}(...)", o.class),
            Py::Enum { class, code } => format!("{class}(text={})", py_repr_str(code)),
            Py::Other { repr, .. } => repr.to_string(),
        }
    }

    /// `str(x)`.
    pub(crate) fn py_str(&self) -> String {
        match self {
            Py::Str { s, .. } => s.to_string(),
            Py::Temporal(t) => t.to_string(),
            Py::Enum { code, .. } => code.to_string(),
            _ => self.repr(),
        }
    }

    /// `a == b`.
    pub(crate) fn py_eq(&self, other: &Py) -> bool {
        match (self, other) {
            (Py::None, Py::None) => true,
            (Py::Str { s: a, .. }, Py::Str { s: b, .. }) => a == b,
            (Py::Bool(a), Py::Bool(b)) => a == b,
            (Py::Bool(a), Py::Num { v, .. }) | (Py::Num { v, .. }, Py::Bool(a)) => {
                Value::Bool(*a).py_eq(v)
            }
            (Py::Num { v: a, .. }, Py::Num { v: b, .. }) => a.py_eq(b),
            (Py::Temporal(a), Py::Temporal(b)) => a.py_eq(b),
            (Py::List(a), Py::List(b)) => {
                a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| x.py_eq(y))
            }
            (Py::Dict(a), Py::Dict(b)) => {
                a.len() == b.len()
                    && a.iter()
                        .all(|(k, v)| b.iter().any(|(k2, v2)| k.py_eq(k2) && v.py_eq(v2)))
            }
            (Py::JsonObj(a), Py::JsonObj(b)) => {
                a.len() == b.len()
                    && a.iter()
                        .all(|(k, v)| b.iter().any(|(k2, v2)| k == k2 && v.py_eq(v2)))
            }
            (Py::Obj(a), Py::Obj(b)) => Rc::ptr_eq(a, b),
            (Py::Enum { class: a, code: c }, Py::Enum { class: b, code: d }) => a == b && c == d,
            _ => false,
        }
    }

    /// `hash(x)` succeeds.
    pub(crate) fn hashable(&self) -> PyResult<()> {
        match self {
            Py::List(_)
            | Py::Dict(_)
            | Py::JsonObj(_)
            | Py::Obj(_)
            | Py::Other {
                type_name: "set", ..
            } => Err(PyErr::new(
                "TypeError",
                format!("unhashable type: '{}'", self.tp_name()),
            )),
            _ => Ok(()),
        }
    }

    /// `len(x)` of a sized object.
    fn len(&self) -> Option<usize> {
        match self {
            Py::Str { s, .. } => Some(s.chars().count()),
            Py::List(items) => Some(items.len()),
            Py::Dict(pairs) => Some(pairs.len()),
            Py::JsonObj(pairs) => Some(pairs.len()),
            _ => None,
        }
    }

    /// `x[i]`.
    fn index(&self, i: usize) -> PyResult<Py> {
        match self {
            Py::Str { s, .. } => s
                .chars()
                .nth(i)
                .map(|c| Py::str_of(c.to_string()))
                .ok_or_else(|| PyErr::new("IndexError", "string index out of range")),
            Py::List(items) => items
                .get(i)
                .cloned()
                .ok_or_else(|| PyErr::new("IndexError", "list index out of range")),
            Py::Dict(pairs) => {
                let key = Py::Num {
                    v: Value::Int(i as i64),
                    typed: None,
                };
                pairs
                    .iter()
                    .find(|(k, _)| k.py_eq(&key))
                    .map(|(_, v)| v.clone())
                    .ok_or_else(|| PyErr::new("KeyError", i))
            }
            // `JsonObj.__getitem__`: `self.__dict__[item]`, whose keys are `str`.
            Py::JsonObj(_) => Err(PyErr::new("KeyError", i)),
            _ => Err(PyErr::new(
                "TypeError",
                format!("'{}' object is not subscriptable", self.tp_name()),
            )),
        }
    }
}

/// `repr()` of an `int` or `float`.
pub(crate) fn num_repr(v: &Value) -> String {
    match v {
        Value::Float(f) => py_float_repr(*f),
        Value::Int(i) => i.to_string(),
        Value::BigInt(n) => n.to_string(),
        other => format!("{other:?}"),
    }
}

/// `ExtendedNamespace.__repr__` of a `JsonObj`.
fn json_obj_repr(pairs: &[(Rc<str>, Py)]) -> String {
    let mut args = Vec::new();
    let mut star = Vec::new();
    for (name, value) in pairs {
        if name.starts_with('_') {
            continue;
        }
        if is_identifier(name) {
            args.push(format!("{name}={}", value.repr()));
        } else {
            star.push(format!("{}: {}", py_repr_str(name), value.repr()));
        }
    }
    if !star.is_empty() {
        args.push(format!("**{{{}}}", star.join(", ")));
    }
    format!("JsonObj({})", args.join(", "))
}

/// `str.isidentifier()`: an XID_Start character (or `_`), then XID_Continue characters.
fn is_identifier(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| in_ranges(c, ID_START)) && chars.all(|c| in_ranges(c, ID_CONTINUE))
}

fn in_ranges(c: char, table: &[(u32, u32)]) -> bool {
    let cp = c as u32;
    table
        .binary_search_by(|&(lo, hi)| {
            if hi < cp {
                std::cmp::Ordering::Less
            } else if lo > cp {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// `c.isspace()`.
pub(crate) fn is_py_space(c: char) -> bool {
    in_ranges(c, SPACE)
}

/// `unicodedata.decimal(c, None)`.
fn decimal_value(c: char) -> Option<u32> {
    let cp = c as u32;
    DECIMAL
        .iter()
        .find(|&&(lo, hi, _)| lo <= cp && cp <= hi)
        .map(|&(lo, _, v)| v + cp - lo)
}

/// `unicodedata.category(c)`: the argument must be a `str` of one character.
fn category_char(c: &Py) -> PyResult<char> {
    let one = c.as_str().and_then(|s| {
        let mut chars = s.chars();
        match (chars.next(), chars.next()) {
            (Some(ch), None) => Some(ch),
            _ => None,
        }
    });
    one.ok_or_else(|| {
        // `_PyArg_BadArgument` names `None` as such, anything else by its type.
        let name = match c {
            Py::None => "None",
            other => other.tp_name(),
        };
        PyErr::new(
            "TypeError",
            format!("category() argument must be a unicode character, not {name}"),
        )
    })
}

/// `rdflib.namespace.is_ncname(name)` (`namespace/__init__.py` L883-899) of a truthy object:
/// `name[0]` and `unicodedata.category` of each character.
pub(crate) fn is_ncname(name: &Py) -> PyResult<bool> {
    const ALLOWED: [char; 8] = ['\u{B7}', '\u{387}', '-', '.', '_', '%', '(', ')'];
    let first = name.index(0)?;
    if !(first.as_str() == Some("_") || in_ranges(category_char(&first)?, NAME_START)) {
        return Ok(false);
    }
    for i in 1..name.len().unwrap_or(0) {
        let c = name.index(i)?;
        if !in_ranges(category_char(&c)?, NAME_CHAR) {
            // `c in ALLOWED_NAME_CHARS`: a list of one-character `str`.
            if ALLOWED.iter().any(|a| {
                c.as_str()
                    .is_some_and(|s| s.chars().eq(std::iter::once(*a)))
            }) {
                continue;
            }
            return Ok(false);
        }
    }
    Ok(true)
}

/// `rdflib.namespace.is_ncname` of a `str`.
pub(crate) fn is_ncname_str(name: &str) -> bool {
    !name.is_empty() && is_ncname(&Py::str_of(name)).unwrap_or(false)
}

/// `int(s)` of a `str`, base 10 (`PyLong_FromUnicodeObject`): Unicode digits and spaces are
/// read as their ASCII forms, then an optional sign and digits with single underscores
/// between them, inside optional whitespace.
pub(crate) fn int_from_str(s: &str) -> PyResult<Value> {
    let invalid = || {
        let mut repr = py_repr_str(s);
        if repr.chars().count() > 200 {
            repr = repr.chars().take(200).collect();
        }
        PyErr::new(
            "ValueError",
            format!("invalid literal for int() with base 10: {repr}"),
        )
    };
    let ascii: String = s
        .chars()
        .map(|c| {
            if c.is_ascii() {
                c
            } else if is_py_space(c) {
                ' '
            } else if let Some(d) = decimal_value(c) {
                char::from_digit(d, 10).unwrap_or('?')
            } else {
                '?'
            }
        })
        .collect();
    let body =
        ascii.trim_matches(|c: char| matches!(c, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r'));
    let (negative, digits) = match body.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, body.strip_prefix('+').unwrap_or(body)),
    };
    let well_formed = !digits.is_empty()
        && !digits.starts_with('_')
        && !digits.ends_with('_')
        && !digits.contains("__")
        && digits.chars().all(|c| c.is_ascii_digit() || c == '_');
    if !well_formed {
        return Err(invalid());
    }
    let clean: String = digits.chars().filter(|&c| c != '_').collect();
    linkml_map_core::pynum::parse_signed_digits(negative, &clean, 10)
        .map(Value::from_bigint)
        .map_err(|_| {
            PyErr::new(
                "ValueError",
                format!(
                    "Exceeds the limit (4300 digits) for integer string conversion: value has \
                     {} digits; use sys.set_int_max_str_digits() to increase the limit",
                    clean.trim_start_matches('0').len().max(1)
                ),
            )
        })
}

/// `int(x)` of an object that is not an `int`.
pub(crate) fn py_int(x: &Py) -> PyResult<Py> {
    let v = match x {
        Py::Bool(b) => Value::Int(i64::from(*b)),
        Py::Num { v, .. } => match v {
            Value::Float(f) if f.is_nan() => {
                return Err(PyErr::new(
                    "ValueError",
                    "cannot convert float NaN to integer",
                ));
            }
            Value::Float(f) if f.is_infinite() => {
                return Err(PyErr::new(
                    "OverflowError",
                    "cannot convert float infinity to integer",
                ));
            }
            Value::Float(f) => Value::from_bigint(linkml_map_core::pynum::float_to_bigint(*f)),
            other => other.clone(),
        },
        Py::Str { s, .. } => int_from_str(s)?,
        other => {
            return Err(PyErr::new(
                "TypeError",
                format!(
                    "int() argument must be a string, a bytes-like object or a real number, \
                     not '{}'",
                    other.tp_name()
                ),
            ));
        }
    };
    Ok(Py::Num { v, typed: None })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Expected values from Python 3.12.
    #[test]
    fn int_parses_as_python() {
        for (s, want) in [
            ("12", Some(12)),
            (" 1_000 ", Some(1000)),
            ("+7", Some(7)),
            ("-0", Some(0)),
            ("\u{0663}", Some(3)),
            ("\u{3000}5\u{2003}", Some(5)),
            ("1__0", None),
            ("_1", None),
            ("1.5", None),
            ("", None),
            ("0x10", None),
        ] {
            assert_eq!(
                int_from_str(s).ok().and_then(|v| match v {
                    Value::Int(i) => Some(i),
                    _ => None,
                }),
                want,
                "{s:?}"
            );
        }
        assert_eq!(
            int_from_str("a'b").unwrap_err().0,
            "ValueError: invalid literal for int() with base 10: \"a'b\""
        );
    }

    /// `is_ncname` reads Unicode categories exactly (expected values from rdflib 7.6 under
    /// Python 3.12).
    #[test]
    fn ncname_reads_unicode_categories() {
        for (s, want) in [
            ("abc", true),
            ("_a", true),
            ("a-b.c", true),
            ("1a", false),
            ("a b", false),
            ("\u{2160}x", true),  // Nl
            ("a\u{0300}", true),  // Mn
            ("\u{0300}a", false), // Mn first
            ("a\u{02B0}", true),  // Lm
            ("\u{02B0}a", false), // Lm first
            ("a\u{00B7}", true),
            ("a%()", true),
            ("a:b", false),
            ("\u{00AA}", true), // Lo
            ("x\u{0660}", true),
            ("\u{1F600}", false),
        ] {
            assert_eq!(is_ncname_str(s), want, "{s:?}");
        }
    }
}
