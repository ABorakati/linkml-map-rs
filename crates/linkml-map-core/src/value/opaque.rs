//! Python objects that are not data: a function, a class, a bound method,
//! `bytes`, a `range`, a `slice`, an exception, an iterator, `Ellipsis`.
//!
//! An expression can leave one as a slot's value (`target = src.tags.count`,
//! `{len}`, `b'ab'`), and upstream keeps it in the target object until a
//! writer meets it:
//!
//! * JSON (simplejson, and the stdlib `json` the columnar writers stage with)
//!   raises `TypeError: Object of type <type> is not JSON serializable`;
//!   simplejson writes `bytes` as its UTF-8 text.
//! * YAML (the full `yaml.Dumper`, see [`crate::pyyaml`]) writes a function or
//!   class as `!!python/name:<__module__>.<__name__> ''` (`represent_name`),
//!   `bytes` as `!!binary`, and anything else through `__reduce_ex__(2)`
//!   (`represent_object`): `!!python/object/apply:builtins.range [0, 3, 1]`,
//!   or the `TypeError` pickling raises. A repeated object is an anchor and its
//!   aliases (`&id001` / `*id001`), which needs the object's identity.
//! * CSV/TSV write `str()`, which for most of these holds a CPython memory
//!   address (`<function _null_safe.<locals>.wrapper at 0x7f…>`).
//!
//! A [`PyObject`] carries what those need: `type(x).__name__`, the `repr()` (with
//! the place of the address marked, see [`Repr`]), `str()`, truthiness, an
//! identity and the YAML form ([`Form`]).
//!
//! PARITY: memory addresses (`id()`) cannot be reproduced: a `repr()` or `str()`
//! that holds one has no checked form, so the evaluator refuses to format it and
//! the tabular writers refuse to write it (`unrepresentable value`), as for a
//! `ProxyObject`.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use super::{PyKey, Value};

/// A Python object with no data form.
#[derive(Debug)]
pub struct PyObject {
    id: u64,
    type_name: &'static str,
    repr: Repr,
    /// `str()` when it differs from `repr()` (an exception's).
    str_text: Option<String>,
    truthy: bool,
    form: Form,
}

/// The `repr()` of a [`PyObject`].
#[derive(Debug, Clone)]
pub enum Repr {
    /// The whole text, the same in every run (`<class 'list'>`, `b'ab'`).
    Exact(String),
    /// A text holding the object's (or its receiver's) address between
    /// `before` and `after` (`<built-in method count of list object at 0x…>`).
    Addressed { before: String, after: String },
}

/// What YAML makes of a [`PyObject`] (`yaml/representer.py`).
#[derive(Debug)]
pub enum Form {
    /// `represent_name`: a function or class, `!!python/name:<path> ''`.
    Name(String),
    /// A bound built-in method: `represent_name` with a `__module__` of
    /// `None`, so `!!python/name:None.<name> ''`. The receiver stands in for
    /// the method's `__self__` in `==`.
    Method { name: String, receiver: Value },
    /// `represent_binary`.
    Bytes(Box<[u8]>),
    /// `represent_object` of `(function, args)`: a sequence tagged
    /// `!!python/object/apply:<function>`. A `range` and a `slice` compare by
    /// value, an exception by identity.
    Apply { function: String, args: Vec<Value> },
    /// The representer raises `<class>: <message>` (pickling refuses the object).
    Refused {
        class: &'static str,
        message: String,
    },
    /// Not ported: the object's `__reduce_ex__` reaches state this port does
    /// not keep (an iterator's position over its source, materialised here).
    Unported,
}

/// Identities of objects created during the run. Singletons (built-in
/// functions, classes, `Ellipsis`) take [`singleton_id`]s, which have the top bit
/// set, so the two never meet.
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// A fresh identity, as a newly created object has.
#[must_use]
pub fn fresh_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed) & !(1 << 63)
}

/// The identity of a module-level singleton (a function or class), the same
/// wherever the evaluator produces it: FNV-1a of `namespace` and `name`.
#[must_use]
pub fn singleton_id(namespace: &str, name: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in namespace.bytes().chain([0]).chain(name.bytes()) {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h | (1 << 63)
}

impl PyObject {
    /// A function or class: `represent_name` of `path` (`<__module__>.<__name__>`).
    #[must_use]
    pub fn named(
        id: u64,
        type_name: &'static str,
        repr: Repr,
        path: impl Into<String>,
    ) -> Arc<Self> {
        Arc::new(Self {
            id,
            type_name,
            repr,
            str_text: None,
            truthy: true,
            form: Form::Name(path.into()),
        })
    }

    /// A built-in class (`list`, `int`): `<class 'list'>`, `builtins.list`.
    #[must_use]
    pub fn builtin_class(name: &str) -> Arc<Self> {
        Self::named(
            singleton_id("type", name),
            "type",
            Repr::Exact(format!("<class '{name}'>")),
            format!("builtins.{name}"),
        )
    }

    /// `receiver.name` for a built-in method of `receiver`, a fresh object:
    /// `<built-in method name of <type> object at 0x…>`.
    #[must_use]
    pub fn method(name: &str, receiver: Value, receiver_type: &str) -> Arc<Self> {
        Self::method_with_id(fresh_id(), name, receiver, receiver_type)
    }

    /// [`Self::method`] with the identity `id`.
    #[must_use]
    pub fn method_with_id(id: u64, name: &str, receiver: Value, receiver_type: &str) -> Arc<Self> {
        Arc::new(Self {
            id,
            type_name: "builtin_function_or_method",
            repr: Repr::Addressed {
                before: format!("<built-in method {name} of {receiver_type} object at "),
                after: ">".to_owned(),
            },
            str_text: None,
            truthy: true,
            form: Form::Method {
                name: name.to_owned(),
                receiver,
            },
        })
    }

    /// A `bytes` object.
    #[must_use]
    pub fn bytes(data: &[u8]) -> Arc<Self> {
        Arc::new(Self {
            id: fresh_id(),
            type_name: "bytes",
            repr: Repr::Exact(bytes_repr(data)),
            str_text: None,
            truthy: !data.is_empty(),
            form: Form::Bytes(data.into()),
        })
    }

    /// `Ellipsis`, the singleton. PyYAML reduces it to the string
    /// `'Ellipsis'` and fails to unpack that as `(function, args)`.
    #[must_use]
    pub fn ellipsis() -> Arc<Self> {
        Arc::new(Self {
            id: singleton_id("object", "Ellipsis"),
            type_name: "ellipsis",
            repr: Repr::Exact("Ellipsis".to_owned()),
            str_text: None,
            truthy: true,
            form: Form::Refused {
                class: "ValueError",
                message: "dictionary update sequence element #0 has length 1; 2 is required"
                    .to_owned(),
            },
        })
    }

    /// `range(start, stop, step)`.
    #[must_use]
    pub fn range(id: u64, start: i64, stop: i64, step: i64) -> Arc<Self> {
        let repr = if step == 1 {
            format!("range({start}, {stop})")
        } else {
            format!("range({start}, {stop}, {step})")
        };
        Arc::new(Self {
            id,
            type_name: "range",
            repr: Repr::Exact(repr),
            str_text: None,
            truthy: range_len(start, stop, step) > 0,
            form: Form::Apply {
                function: "builtins.range".to_owned(),
                args: vec![Value::Int(start), Value::Int(stop), Value::Int(step)],
            },
        })
    }

    /// Any other object: its type, `repr()`, `str()` (when it differs),
    /// truthiness and YAML form.
    #[must_use]
    pub fn other(
        id: u64,
        type_name: &'static str,
        repr: Repr,
        str_text: Option<String>,
        truthy: bool,
        form: Form,
    ) -> Arc<Self> {
        Arc::new(Self {
            id,
            type_name,
            repr,
            str_text,
            truthy,
            form,
        })
    }

    /// The object's identity (CPython's `id()` stands in for it, never shown).
    #[must_use]
    pub fn id(&self) -> u64 {
        self.id
    }

    /// `type(x).__name__`.
    #[must_use]
    pub fn type_name(&self) -> &'static str {
        self.type_name
    }

    /// The YAML form.
    #[must_use]
    pub fn form(&self) -> &Form {
        &self.form
    }

    /// The bytes of a `bytes` object.
    #[must_use]
    pub fn as_bytes(&self) -> Option<&[u8]> {
        match &self.form {
            Form::Bytes(b) => Some(b),
            _ => None,
        }
    }

    /// `bool(x)`.
    #[must_use]
    pub fn truthy(&self) -> bool {
        self.truthy
    }

    /// `repr()`, or `None` when it holds a memory address.
    #[must_use]
    pub fn repr_checked(&self) -> Option<&str> {
        match &self.repr {
            Repr::Exact(text) => Some(text),
            Repr::Addressed { .. } => None,
        }
    }

    /// `repr()` with a made-up address standing in for CPython's: for
    /// diagnostics only, never for output that must match upstream.
    #[must_use]
    pub fn repr_lossy(&self) -> String {
        match &self.repr {
            Repr::Exact(text) => text.clone(),
            Repr::Addressed { before, after } => {
                format!(
                    "{before}0x{:x}{after}",
                    0x7f00_0000_0000u64 + (self.id & 0xff_ffff) * 16
                )
            }
        }
    }

    /// `str()`, or `None` when it holds a memory address.
    #[must_use]
    pub fn str_checked(&self) -> Option<&str> {
        match &self.str_text {
            Some(text) => Some(text),
            None => self.repr_checked(),
        }
    }

    /// `str()`, with a made-up address (see [`Self::repr_lossy`]).
    #[must_use]
    pub fn str_lossy(&self) -> String {
        match &self.str_text {
            Some(text) => text.clone(),
            None => self.repr_lossy(),
        }
    }

    /// simplejson's (and `json`'s) refusal of the object.
    #[must_use]
    pub fn json_error(&self) -> String {
        format!(
            "TypeError: Object of type {} is not JSON serializable",
            self.type_name
        )
    }

    /// Whether PyYAML would make a repeated occurrence an alias:
    /// `ignore_aliases` exempts `bytes` (and `str`, `int`, ... which are not
    /// objects here).
    #[must_use]
    pub fn yaml_aliasable(&self) -> bool {
        !matches!(self.form, Form::Bytes(_))
    }

    /// `self == other` for two objects.
    #[must_use]
    pub fn py_eq(&self, other: &PyObject) -> bool {
        if self.id == other.id {
            return true;
        }
        match (&self.form, &other.form) {
            (Form::Bytes(a), Form::Bytes(b)) => a == b,
            // PARITY: a bound method is equal to another of the same function and
            // the same `__self__` (identity). The receiver's identity is not kept,
            // so an equal receiver stands in for it.
            (
                Form::Method { name, receiver },
                Form::Method {
                    name: other_name,
                    receiver: other_receiver,
                },
            ) => name == other_name && receiver.py_eq(other_receiver),
            (
                Form::Apply { function, args },
                Form::Apply {
                    function: other_function,
                    args: other_args,
                },
            ) if function == other_function => match function.as_str() {
                "builtins.range" => range_key(args) == range_key(other_args),
                "builtins.slice" => args.iter().zip(other_args).all(|(a, b)| a.py_eq(b)),
                _ => false,
            },
            _ => false,
        }
    }

    /// The key `hash()` / `==` give the object in a dict or set.
    ///
    /// # Errors
    /// `TypeError: unhashable type` for a `slice` of unhashable bounds.
    pub fn py_key(&self) -> Result<PyKey, String> {
        Ok(match &self.form {
            Form::Bytes(b) => PyKey::Bytes(b.to_vec()),
            Form::Method { name, receiver } => match receiver.py_key() {
                Ok(key) => PyKey::Opaque(
                    "method",
                    Box::new(PyKey::Tuple(vec![PyKey::Str(name.clone()), key])),
                ),
                Err(_) => PyKey::Object(self.id),
            },
            Form::Apply { function, args } if function == "builtins.range" => {
                PyKey::Opaque("range", Box::new(PyKey::Tuple(range_key(args))))
            }
            Form::Apply { function, args } if function == "builtins.slice" => PyKey::Opaque(
                "slice",
                Box::new(PyKey::Tuple(
                    args.iter().map(Value::py_key).collect::<Result<_, _>>()?,
                )),
            ),
            _ => PyKey::Object(self.id),
        })
    }
}

/// `len(range(start, stop, step))`.
fn range_len(start: i64, stop: i64, step: i64) -> i128 {
    let (start, stop, step) = (i128::from(start), i128::from(stop), i128::from(step));
    if step > 0 && start < stop {
        (stop - start - 1) / step + 1
    } else if step < 0 && start > stop {
        (start - stop - 1) / (-step) + 1
    } else {
        0
    }
}

/// What `range.__eq__` compares: the length, then the first item when there
/// is one, then the step when there are two or more.
fn range_key(args: &[Value]) -> Vec<PyKey> {
    let int = |v: &Value| match v {
        Value::Int(i) => *i,
        _ => 0,
    };
    let (start, stop, step) = (int(&args[0]), int(&args[1]), int(&args[2]));
    let len = range_len(start, stop, step);
    let mut key = vec![PyKey::Int(i64::try_from(len).unwrap_or(i64::MAX))];
    if len > 0 {
        key.push(PyKey::Int(start));
    }
    if len > 1 {
        key.push(PyKey::Int(step));
    }
    key
}

/// `repr(bytes)`: `b'…'`, or `b"…"` when it holds `'` and no `"`.
#[must_use]
pub fn bytes_repr(data: &[u8]) -> String {
    let quote = if data.contains(&b'\'') && !data.contains(&b'"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(data.len() + 3);
    out.push('b');
    out.push(quote);
    for &c in data {
        match c {
            b'\\' => out.push_str("\\\\"),
            b'\t' => out.push_str("\\t"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            c if char::from(c) == quote => {
                out.push('\\');
                out.push(quote);
            }
            0x20..=0x7e => out.push(char::from(c)),
            c => out.push_str(&format!("\\x{c:02x}")),
        }
    }
    out.push(quote);
    out
}

/// `bytes.decode('utf-8')`, or the text of its `UnicodeDecodeError`
/// (`'utf-8' codec can't decode byte 0xff in position 0: invalid start byte`).
///
/// # Errors
/// The error text, without its class.
pub fn decode_utf8(data: &[u8]) -> Result<&str, String> {
    std::str::from_utf8(data).map_err(|e| {
        let start = e.valid_up_to();
        let (len, reason) = match e.error_len() {
            None => (data.len() - start, "unexpected end of data"),
            Some(1) if matches!(data[start], 0x80..=0xc1 | 0xf5..=0xff) => {
                (1, "invalid start byte")
            }
            Some(n) => (n, "invalid continuation byte"),
        };
        let what = if len == 1 {
            format!("byte 0x{:02x} in position {start}", data[start])
        } else {
            format!("bytes in position {start}-{}", start + len - 1)
        };
        format!("'utf-8' codec can't decode {what}: {reason}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_repr_follows_cpython() {
        assert_eq!(bytes_repr(b"ab"), "b'ab'");
        assert_eq!(bytes_repr(b"a'b"), "b\"a'b\"");
        assert_eq!(bytes_repr(b"a'\"b"), "b'a\\'\"b'");
        assert_eq!(bytes_repr(b"\x00\xff\n\\"), "b'\\x00\\xff\\n\\\\'");
    }

    #[test]
    fn decode_errors_follow_cpython() {
        assert_eq!(decode_utf8(b"ab"), Ok("ab"));
        assert_eq!(
            decode_utf8(b"a\xff").unwrap_err(),
            "'utf-8' codec can't decode byte 0xff in position 1: invalid start byte"
        );
        assert_eq!(
            decode_utf8(b"\xe2\x82").unwrap_err(),
            "'utf-8' codec can't decode bytes in position 0-1: unexpected end of data"
        );
        assert_eq!(
            decode_utf8(b"\xe2(").unwrap_err(),
            "'utf-8' codec can't decode byte 0xe2 in position 0: invalid continuation byte"
        );
    }

    #[test]
    fn equality_is_identity_unless_the_type_compares_values() {
        let len = PyObject::named(
            singleton_id("eval", "len"),
            "function",
            Repr::Addressed {
                before: "<function at ".into(),
                after: ">".into(),
            },
            "x.len",
        );
        let other_len = PyObject::named(
            singleton_id("eval", "len"),
            "function",
            Repr::Exact(String::new()),
            "x.len",
        );
        assert!(len.py_eq(&other_len));
        assert!(PyObject::bytes(b"a").py_eq(&PyObject::bytes(b"a")));
        assert!(!PyObject::bytes(b"a").py_eq(&PyObject::bytes(b"b")));
        assert!(PyObject::range(1, 0, 0, 1).py_eq(&PyObject::range(2, 5, 2, 3)));
        assert!(PyObject::range(1, 0, 3, 1).py_eq(&PyObject::range(2, 0, 3, 1)));
        assert!(!PyObject::range(1, 0, 3, 1).py_eq(&PyObject::range(2, 0, 3, 2)));
        assert!(PyObject::range(1, 0, 1, 1).py_eq(&PyObject::range(2, 0, 1, 5)));
        let m = |r: &str| PyObject::method("upper", Value::Str(r.into()), "str");
        assert!(m("a").py_eq(&m("a")));
        assert!(!m("a").py_eq(&m("b")));
        assert_eq!(len.repr_checked(), None);
        assert!(len.repr_lossy().starts_with("<function at 0x"));
        assert_eq!(
            PyObject::builtin_class("list").repr_checked(),
            Some("<class 'list'>")
        );
    }
}
