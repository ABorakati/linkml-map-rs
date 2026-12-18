//! Attributes and methods of Python scalars: `s.upper()`, `x.real`, `n.bit_length()`.
//!
//! Upstream's restricted evaluator resolves `obj.attr` with `getattr` (after
//! distributing over lists and dicts, see `_distributed_getattr`), with no
//! allow-list of attributes (`allowed_attrs` is never passed) and with only the
//! leading-underscore check of `LinkMLEvaluator._eval_attribute`'s helper. So a
//! call such as `name.upper()` or `n.to_bytes(2, 'big')` reaches the real
//! Python method. Only scalars get here: a list or a dict distributes the
//! attribute over its items, and a scalar item is `str`, `int`, `float` or
//! `bool`, whose public attributes are the tables below.
//!
//! PARITY: a bound method that is *not* called (`s.upper`), and a result that
//! is `bytes` (`s.encode()`, `n.to_bytes(..)`), have no [`Value`]: they raise an
//! "unrepresentable" error
//! (see [`ExprError::unrepresentable`]). Mutating methods of lists and dicts
//! are never reachable (attribute access distributes over them).
//!
//! `str.casefold()` reads CPython's full case folding from the generated tables.

use super::error::{ExprError, ExprResult};
use super::eval::type_name;
use super::pyformat;
use super::pystr;
use super::pytables::{self, CASE_IGNORABLE, LOWERCASE, TITLECASE_LETTERS, UPPERCASE};
use crate::pynum::complex::Complex64;
use crate::pynum::{self, BigInt, IntRef};
use crate::pyset::PySet;
use crate::value::{PyDict, Value, dict_value, set_value};

/// What `getattr(scalar, name)` finds.
pub(super) enum Lookup {
    /// A method (a bound builtin when not called).
    Method,
    /// A data attribute (`real`, `imag`, `numerator`, `denominator`).
    Data(Value),
    /// No such attribute.
    Missing,
}

const STR_METHODS: &[&str] = &[
    "capitalize",
    "casefold",
    "center",
    "count",
    "encode",
    "endswith",
    "expandtabs",
    "find",
    "format",
    "format_map",
    "index",
    "isalnum",
    "isalpha",
    "isascii",
    "isdecimal",
    "isdigit",
    "isidentifier",
    "islower",
    "isnumeric",
    "isprintable",
    "isspace",
    "istitle",
    "isupper",
    "join",
    "ljust",
    "lower",
    "lstrip",
    "maketrans",
    "partition",
    "removeprefix",
    "removesuffix",
    "replace",
    "rfind",
    "rindex",
    "rjust",
    "rpartition",
    "rsplit",
    "rstrip",
    "split",
    "splitlines",
    "startswith",
    "strip",
    "swapcase",
    "title",
    "translate",
    "upper",
    "zfill",
];
const TUPLE_METHODS: &[&str] = &["count", "index"];
const SET_METHODS: &[&str] = &[
    "add",
    "clear",
    "copy",
    "difference",
    "difference_update",
    "discard",
    "intersection",
    "intersection_update",
    "isdisjoint",
    "issubset",
    "issuperset",
    "pop",
    "remove",
    "symmetric_difference",
    "symmetric_difference_update",
    "union",
    "update",
];
const INT_METHODS: &[&str] = &[
    "as_integer_ratio",
    "bit_count",
    "bit_length",
    "conjugate",
    "from_bytes",
    "is_integer",
    "to_bytes",
];
const COMPLEX_METHODS: &[&str] = &["conjugate"];
const FLOAT_METHODS: &[&str] = &[
    "as_integer_ratio",
    "conjugate",
    "fromhex",
    "hex",
    "is_integer",
];

/// `getattr(recv, name)` for a scalar `recv`.
pub(super) fn lookup(recv: &Value, name: &str) -> Lookup {
    let methods = match recv {
        Value::Str(_) => STR_METHODS,
        Value::Int(_) | Value::BigInt(_) | Value::Bool(_) => INT_METHODS,
        Value::Float(_) => FLOAT_METHODS,
        Value::Complex(_) => COMPLEX_METHODS,
        Value::Tuple(_) => TUPLE_METHODS,
        Value::Set(_) => SET_METHODS,
        _ => return Lookup::Missing,
    };
    if methods.contains(&name) {
        return Lookup::Method;
    }
    match (recv, name) {
        (Value::Int(i), "real" | "numerator") => Lookup::Data(Value::Int(*i)),
        (Value::BigInt(n), "real" | "numerator") => Lookup::Data(Value::BigInt(n.clone())),
        (Value::Bool(b), "real" | "numerator") => Lookup::Data(Value::Int(i64::from(*b))),
        (Value::Int(_) | Value::BigInt(_) | Value::Bool(_), "imag") => Lookup::Data(Value::Int(0)),
        (Value::Int(_) | Value::BigInt(_) | Value::Bool(_), "denominator") => {
            Lookup::Data(Value::Int(1))
        }
        (Value::Complex(z), "real") => Lookup::Data(Value::Float(z.re)),
        (Value::Complex(z), "imag") => Lookup::Data(Value::Float(z.im)),
        (Value::Float(f), "real") => Lookup::Data(Value::Float(*f)),
        (Value::Float(_), "imag") => Lookup::Data(Value::Float(0.0)),
        _ => Lookup::Missing,
    }
}

/// `getattr(scalar, attr)` as a value: the attribute access `scalar.attr`
/// outside a call.
///
/// A missing attribute is an `AttributeError`.
pub(super) fn scalar_getattr(recv: &Value, attr: &str) -> ExprResult<Value> {
    // `bytes` and a class have methods of their own, not modelled; a function,
    // a method and `Ellipsis` have no public attribute.
    if let Value::Opaque(o) = recv
        && matches!(o.type_name(), "bytes" | "type")
    {
        return Err(ExprError::unrepresentable(o.type_name()));
    }
    match lookup(recv, attr) {
        Lookup::Data(v) => Ok(v),
        // PARITY: the bound method itself, a new object each time
        // (`!!python/name:None.upper ''` in YAML).
        Lookup::Method => Ok(Value::Opaque(crate::value::PyObject::method(
            attr,
            recv.clone(),
            python_type(recv),
        ))),
        Lookup::Missing => Err(ExprError::Uncaught(format!(
            "AttributeError: '{}' object has no attribute '{attr}'",
            python_type(recv)
        ))),
    }
}

/// `.attr` inside a `str.format` replacement field: data attributes only.
///
/// PARITY (deliberate divergence, security): upstream
/// `utils/eval_utils.py::LinkMLEvaluator._eval_attribute` overrides
/// simpleeval's attribute hook, which drops simpleeval's block on `.format` /
/// `.format_map`. Python's format-field traversal then reaches any attribute,
/// so `'{0.__globals__}'.format(uuid5)` exposes module globals (and through
/// them `os.environ`). Only scalar data attributes resolve here, so those
/// expressions fail with `AttributeError`. Suggested upstream issue: re-apply
/// simpleeval's `DISALLOW_METHODS` check in `_eval_attribute`.
pub(super) fn format_getattr(recv: &Value, attr: &str) -> ExprResult<Value> {
    scalar_getattr(recv, attr)
}

fn python_type(v: &Value) -> &'static str {
    match v {
        Value::Null => "NoneType",
        Value::List(_) => "list",
        Value::Map(_) => "dict",
        other => type_name(other),
    }
}

fn type_error(message: impl Into<String>) -> ExprError {
    ExprError::Eval(message.into())
}

// === argument binding ======================================================

/// A method's positional and keyword arguments, bound to its parameters.
struct Bound(Vec<Option<Value>>);

impl Bound {
    /// Bind `args` and `kwargs` to `params` (`(name, keyword_allowed)`),
    /// requiring the first `required`.
    fn new(
        method: &str,
        params: &[(&str, bool)],
        required: usize,
        args: Vec<Value>,
        kwargs: Vec<(String, Value)>,
    ) -> ExprResult<Self> {
        // `_PyArg_UnpackKeywords` counts keywords too, and says "keyword"
        // when every argument is one.
        let total = args.len() + kwargs.len();
        if total > params.len() {
            return Err(type_error(format!(
                "{method}() takes at most {} {}argument{} ({total} given)",
                params.len(),
                if args.is_empty() { "keyword " } else { "" },
                if params.len() == 1 { "" } else { "s" },
            )));
        }
        let mut slots: Vec<Option<Value>> = vec![None; params.len()];
        for (slot, value) in slots.iter_mut().zip(args) {
            *slot = Some(value);
        }
        for (key, value) in kwargs {
            match params.iter().position(|(name, kw)| *kw && *name == key) {
                Some(i) if slots[i].is_none() => slots[i] = Some(value),
                Some(i) => {
                    return Err(type_error(format!(
                        "argument for {method}() given by name ('{key}') and position ({})",
                        i + 1
                    )));
                }
                // PARITY: CPython 3.12's `_PyArg_UnpackKeywords` wording (3.13
                // says "{method}() got an unexpected keyword argument '{key}'").
                None => {
                    return Err(type_error(format!(
                        "'{key}' is an invalid keyword argument for {method}()"
                    )));
                }
            }
        }
        if slots.iter().take(required).any(Option::is_none) {
            return Err(type_error(format!(
                "{method}() takes at least {required} argument{} ({} given)",
                if required == 1 { "" } else { "s" },
                slots.iter().flatten().count()
            )));
        }
        Ok(Self(slots))
    }

    fn get(&self, i: usize) -> Option<&Value> {
        self.0[i].as_ref()
    }

    /// A required or optional `str` argument.
    fn str(&self, method: &str, i: usize) -> ExprResult<Option<&str>> {
        match self.get(i) {
            None => Ok(None),
            Some(Value::Str(s)) => Ok(Some(s)),
            Some(other) => Err(type_error(format!(
                "{method}() argument must be str, not {}",
                python_type(other)
            ))),
        }
    }

    /// An optional integer argument (`None` counts as absent when `none_ok`).
    fn int(&self, method: &str, i: usize, none_ok: bool) -> ExprResult<Option<i64>> {
        match self.get(i) {
            None => Ok(None),
            Some(Value::Null) if none_ok => Ok(None),
            Some(Value::Int(n)) => Ok(Some(*n)),
            Some(Value::Bool(b)) => Ok(Some(i64::from(*b))),
            Some(Value::BigInt(_)) => Err(ExprError::Uncaught(
                "OverflowError: Python int too large to convert to C ssize_t".into(),
            )),
            Some(other) => Err(type_error(format!(
                "{method}() argument must be an integer, not '{}'",
                python_type(other)
            ))),
        }
    }

    /// A slice-style index (`start`/`end`): an integer beyond `i64` clamps, as
    /// `_PyEval_SliceIndex` does, instead of overflowing.
    fn index(&self, method: &str, i: usize) -> ExprResult<Option<i64>> {
        match self.get(i) {
            Some(Value::BigInt(n)) => Ok(Some(if n.sign() == num_bigint::Sign::Minus {
                i64::MIN
            } else {
                i64::MAX
            })),
            _ => self.int(method, i, true),
        }
    }
}

/// The `TypeError` message CPython 3.12.3 raises when a keyword argument
/// reaches the built-in method `method` of a `type_name` object that takes
/// none, or `None` when the method takes keywords (`str.split`, `list.sort`,
/// ...) or is not a method of the type. The check comes before any other
/// (a missing positional argument included).
///
/// PARITY: CPython 3.12 names a method by its type (`str.upper() takes no
/// keyword arguments`), except the `METH_VARARGS` ones it had not yet moved to
/// Argument Clinic, the search methods of `str` and `bytes` and the multi-
/// argument `set` methods (`count() takes no keyword arguments`); 3.13 names
/// those by their type too. Tables from `dir()` on CPython 3.12.3.
pub(super) fn keyword_refusal(type_name: &str, method: &str) -> Option<String> {
    const STR_SEARCH: &[&str] = &[
        "count",
        "endswith",
        "find",
        "index",
        "rfind",
        "rindex",
        "startswith",
    ];
    const STR: &[&str] = &[
        "capitalize",
        "casefold",
        "center",
        "format_map",
        "isalnum",
        "isalpha",
        "isascii",
        "isdecimal",
        "isdigit",
        "isidentifier",
        "islower",
        "isnumeric",
        "isprintable",
        "isspace",
        "istitle",
        "isupper",
        "join",
        "ljust",
        "lower",
        "lstrip",
        "maketrans",
        "partition",
        "removeprefix",
        "removesuffix",
        "replace",
        "rjust",
        "rpartition",
        "rstrip",
        "strip",
        "swapcase",
        "title",
        "translate",
        "upper",
        "zfill",
    ];
    const BYTES: &[&str] = &[
        "capitalize",
        "center",
        "fromhex",
        "isalnum",
        "isalpha",
        "isascii",
        "isdigit",
        "islower",
        "isspace",
        "istitle",
        "isupper",
        "join",
        "ljust",
        "lower",
        "lstrip",
        "maketrans",
        "partition",
        "removeprefix",
        "removesuffix",
        "replace",
        "rjust",
        "rpartition",
        "rstrip",
        "strip",
        "swapcase",
        "title",
        "upper",
        "zfill",
    ];
    const LIST: &[&str] = &[
        "append", "clear", "copy", "count", "extend", "index", "insert", "pop", "remove", "reverse",
    ];
    const DICT: &[&str] = &[
        "clear",
        "copy",
        "fromkeys",
        "get",
        "items",
        "keys",
        "pop",
        "popitem",
        "setdefault",
        "values",
    ];
    const INT: &[&str] = &[
        "as_integer_ratio",
        "bit_count",
        "bit_length",
        "conjugate",
        "is_integer",
    ];
    const FLOAT: &[&str] = &[
        "as_integer_ratio",
        "conjugate",
        "fromhex",
        "hex",
        "is_integer",
    ];
    const SEQ: &[&str] = &["count", "index"];
    const SET_MULTI: &[&str] = &[
        "difference",
        "difference_update",
        "intersection",
        "intersection_update",
        "union",
        "update",
    ];
    const SET: &[&str] = &[
        "add",
        "clear",
        "copy",
        "discard",
        "isdisjoint",
        "issubset",
        "issuperset",
        "pop",
        "remove",
        "symmetric_difference",
        "symmetric_difference_update",
    ];
    const FROZENSET_MULTI: &[&str] = &["difference", "intersection", "union"];
    const FROZENSET: &[&str] = &[
        "copy",
        "isdisjoint",
        "issubset",
        "issuperset",
        "symmetric_difference",
    ];
    let (bare, typed): (&[&str], &[&str]) = match type_name {
        "str" => (STR_SEARCH, STR),
        "bytes" => (STR_SEARCH, BYTES),
        "list" => (&[], LIST),
        "dict" => (&[], DICT),
        "int" | "bool" => (&[], INT),
        "float" => (&[], FLOAT),
        "complex" => (&[], &["conjugate"]),
        "tuple" | "range" => (&[], SEQ),
        "set" => (SET_MULTI, SET),
        "frozenset" => (FROZENSET_MULTI, FROZENSET),
        _ => return None,
    };
    if bare.contains(&method) {
        Some(format!("{method}() takes no keyword arguments"))
    } else if typed.contains(&method) {
        Some(format!("{type_name}.{method}() takes no keyword arguments"))
    } else {
        None
    }
}

fn no_args(method: &str, args: &[Value], kwargs: &[(String, Value)]) -> ExprResult<()> {
    if args.is_empty() && kwargs.is_empty() {
        Ok(())
    } else {
        Err(type_error(format!(
            "{method}() takes no arguments ({} given)",
            args.len() + kwargs.len()
        )))
    }
}

// === dispatch ==============================================================

/// Call method `name` of the scalar `recv`.
///
/// # Errors
/// What the Python method raises (`TypeError`, `ValueError`, ...), or an
/// "unrepresentable" error for a result that has no [`Value`].
pub(super) fn call_method(
    recv: &Value,
    name: &str,
    args: Vec<Value>,
    kwargs: Vec<(String, Value)>,
) -> ExprResult<Value> {
    if !kwargs.is_empty()
        && let Some(message) = keyword_refusal(python_type(recv), name)
    {
        return Err(type_error(message));
    }
    // A method handed an object with no data form (a function, `bytes`) is
    // not modelled.
    if let Some(found) = std::iter::once(recv)
        .chain(&args)
        .chain(kwargs.iter().map(|(_, v)| v))
        .find(|v| super::eval::holds_object(v))
    {
        return Err(ExprError::unrepresentable(match found {
            Value::Opaque(o) => o.type_name(),
            _ => "object",
        }));
    }
    match recv {
        Value::Str(s) => str_method(s, name, args, kwargs),
        Value::Int(_) | Value::BigInt(_) | Value::Bool(_) => {
            let n = match recv {
                Value::Int(i) => IntRef::Small(*i),
                Value::Bool(b) => IntRef::Small(i64::from(*b)),
                Value::BigInt(n) => IntRef::Big(n),
                _ => unreachable!(),
            };
            int_method(n, matches!(recv, Value::Bool(_)), name, args, kwargs)
        }
        Value::Float(f) => float_method(*f, name, args, kwargs),
        Value::Complex(z) => match name {
            "conjugate" => {
                no_args(name, &args, &kwargs)?;
                Ok(Value::from_complex(Complex64::new(z.re, -z.im)))
            }
            _ => Err(type_error(format!(
                "'complex' object has no method '{name}'"
            ))),
        },
        Value::List(items) => list_method(items, name, args, kwargs),
        Value::Tuple(items) => tuple_method(items, name, args, kwargs),
        Value::Set(set) => set_method(set, name, args, kwargs),
        other => Err(type_error(format!(
            "'{}' object has no method '{name}'",
            python_type(other)
        ))),
    }
}

// === list ==================================================================

/// A method of a list reached inside a statement block.
///
/// PARITY: the Python list is mutated in place and keeps the change; `Value`s
/// are copied out of their bindings, so a mutating method (`append`, `sort`,
/// `pop`, ...) returns what Python returns but changes nothing the expression
/// can read back.
fn list_method(
    items: &[Value],
    name: &str,
    args: Vec<Value>,
    kwargs: Vec<(String, Value)>,
) -> ExprResult<Value> {
    let index_error = |what: &str| ExprError::Uncaught(format!("IndexError: {what}"));
    match name {
        "copy" => {
            no_args(name, &args, &kwargs)?;
            Ok(Value::List(items.to_vec()))
        }
        "clear" | "reverse" => {
            no_args(name, &args, &kwargs)?;
            Ok(Value::Null)
        }
        "append" => {
            Bound::new(name, &[("object", false)], 1, args, kwargs)?;
            Ok(Value::Null)
        }
        "extend" => {
            let bound = Bound::new(name, &[("iterable", false)], 1, args, kwargs)?;
            super::builtins::py_iter(bound.get(0).expect("required"))?;
            Ok(Value::Null)
        }
        "insert" => {
            let bound = Bound::new(
                name,
                &[("index", false), ("object", false)],
                2,
                args,
                kwargs,
            )?;
            bound.int(name, 0, false)?;
            Ok(Value::Null)
        }
        "count" => {
            let bound = Bound::new(name, &[("value", false)], 1, args, kwargs)?;
            let needle = bound.get(0).expect("required");
            Ok(Value::Int(
                items.iter().filter(|v| v.rich_eq(needle)).count() as i64,
            ))
        }
        "index" => {
            let bound = Bound::new(
                name,
                &[("value", false), ("start", false), ("stop", false)],
                1,
                args,
                kwargs,
            )?;
            let needle = bound.get(0).expect("required");
            let (start, end) = adjust_indices(
                items.len(),
                bound.int(name, 1, false)?,
                bound.int(name, 2, false)?,
            );
            let found = (start..end.max(start)).find(|&i| items[i].rich_eq(needle));
            found
                .map(|i| Value::Int(i as i64))
                .ok_or_else(|| type_error("value is not in list"))
        }
        "pop" => {
            let bound = Bound::new(name, &[("index", false)], 0, args, kwargs)?;
            if items.is_empty() {
                return Err(index_error("pop from empty list"));
            }
            let i = bound.int(name, 0, false)?.unwrap_or(-1);
            let len = items.len() as i64;
            let resolved = if i < 0 { i + len } else { i };
            usize::try_from(resolved)
                .ok()
                .and_then(|i| items.get(i))
                .cloned()
                .ok_or_else(|| index_error("pop index out of range"))
        }
        "remove" => {
            let bound = Bound::new(name, &[("value", false)], 1, args, kwargs)?;
            let needle = bound.get(0).expect("required");
            if items.iter().any(|v| v.rich_eq(needle)) {
                Ok(Value::Null)
            } else {
                Err(type_error("list.remove(x): x not in list"))
            }
        }
        "sort" => {
            let bound = Bound::new(name, &[("key", true), ("reverse", true)], 0, args, kwargs)?;
            if !matches!(bound.get(0), None | Some(Value::Null)) {
                return Err(ExprError::unrepresentable("function"));
            }
            // Raises the `TypeError` of an unorderable pair, like `list.sort`.
            super::builtins::call_function("sorted", vec![Value::List(items.to_vec())])?;
            Ok(Value::Null)
        }
        _ => Err(type_error(format!("'list' object has no method '{name}'"))),
    }
}

// === tuple =================================================================

/// `tuple.count` and `tuple.index`.
fn tuple_method(
    items: &[Value],
    name: &str,
    args: Vec<Value>,
    kwargs: Vec<(String, Value)>,
) -> ExprResult<Value> {
    match name {
        "count" => {
            let bound = Bound::new(name, &[("value", false)], 1, args, kwargs)?;
            let needle = bound.get(0).expect("required");
            Ok(Value::Int(
                items.iter().filter(|v| v.rich_eq(needle)).count() as i64,
            ))
        }
        "index" => {
            let bound = Bound::new(
                name,
                &[("value", false), ("start", false), ("stop", false)],
                1,
                args,
                kwargs,
            )?;
            let needle = bound.get(0).expect("required");
            let (start, end) = adjust_indices(
                items.len(),
                bound.int(name, 1, false)?,
                bound.int(name, 2, false)?,
            );
            (start..end.max(start))
                .find(|&i| items[i].rich_eq(needle))
                .map(|i| Value::Int(i as i64))
                .ok_or_else(|| type_error("tuple.index(x): x not in tuple"))
        }
        _ => Err(type_error(format!("'tuple' object has no method '{name}'"))),
    }
}

// === set ===================================================================

/// A set method's argument: a set, or the elements of any other iterable.
enum SetArg<'a> {
    Set(&'a PySet<Value>),
    Items(Vec<Value>),
}

fn set_arg(v: &Value) -> ExprResult<SetArg<'_>> {
    Ok(match v {
        Value::Set(s) => SetArg::Set(s),
        other => SetArg::Items(super::builtins::py_iter(other)?.into_owned()),
    })
}

/// The methods of a set. The receiver is a copy of the bound value, so a
/// mutating method (`add`, `update`, ...) returns what Python returns (`None`)
/// and changes nothing the expression can read back.
///
/// Each follows the CPython method it mirrors (`set_difference_multi`,
/// `set_update`, ...) so the result iterates in the same order.
fn set_method(
    set: &PySet<Value>,
    name: &str,
    args: Vec<Value>,
    kwargs: Vec<(String, Value)>,
) -> ExprResult<Value> {
    let hashable = ExprError::Eval;
    if !kwargs.is_empty() {
        return Err(type_error(format!("{name}() takes no keyword arguments")));
    }
    let one = |args: &[Value]| -> ExprResult<()> {
        if args.len() == 1 {
            Ok(())
        } else {
            Err(type_error(format!(
                "set.{name}() takes exactly one argument ({} given)",
                args.len()
            )))
        }
    };
    let no_arguments = |args: &[Value]| -> ExprResult<()> {
        if args.is_empty() {
            Ok(())
        } else {
            Err(type_error(format!(
                "set.{name}() takes no arguments ({} given)",
                args.len()
            )))
        }
    };
    match name {
        "add" => {
            one(&args)?;
            set.clone().add(args[0].clone()).map_err(hashable)?;
            Ok(Value::Null)
        }
        "clear" => {
            no_arguments(&args)?;
            Ok(Value::Null)
        }
        "copy" => {
            no_arguments(&args)?;
            Ok(set_value(set.copy()))
        }
        "discard" => {
            one(&args)?;
            set.clone().discard(&args[0]).map_err(hashable)?;
            Ok(Value::Null)
        }
        "remove" => {
            one(&args)?;
            if set.clone().discard(&args[0]).map_err(hashable)? {
                Ok(Value::Null)
            } else {
                Err(ExprError::Uncaught(format!(
                    "KeyError: {}",
                    super::eval::py_repr(&args[0])
                )))
            }
        }
        "pop" => {
            no_arguments(&args)?;
            set.clone()
                .pop()
                .ok_or_else(|| ExprError::Uncaught("KeyError: 'pop from an empty set'".to_owned()))
        }
        "union" => {
            let mut out = set.copy();
            for a in &args {
                match set_arg(a)? {
                    SetArg::Set(o) => out.merge(o),
                    SetArg::Items(items) => out.update_items(items).map_err(hashable)?,
                }
            }
            Ok(set_value(out))
        }
        "update" => {
            let mut out = set.clone();
            for a in &args {
                match set_arg(a)? {
                    SetArg::Set(o) => out.merge(o),
                    SetArg::Items(items) => out.update_items(items).map_err(hashable)?,
                }
            }
            Ok(Value::Null)
        }
        "intersection" | "intersection_update" => {
            // `set_intersection_multi`: the first argument meets the receiver
            // itself, each further one the running result.
            let mut out: Option<PySet<Value>> = None;
            for a in &args {
                let left = out.as_ref().unwrap_or(set);
                out = Some(match set_arg(a)? {
                    SetArg::Set(o) => left.intersection(o),
                    SetArg::Items(items) => left.intersection_items(items).map_err(hashable)?,
                });
            }
            if name == "intersection_update" {
                return Ok(Value::Null);
            }
            Ok(set_value(out.unwrap_or_else(|| set.copy())))
        }
        "difference" | "difference_update" => {
            let mut out: Option<PySet<Value>> = None;
            for a in &args {
                match out.as_mut() {
                    None => {
                        out = Some(match set_arg(a)? {
                            SetArg::Set(o) => set.difference(o),
                            SetArg::Items(items) => {
                                set.difference_items(items).map_err(hashable)?
                            }
                        });
                    }
                    Some(result) => match set_arg(a)? {
                        SetArg::Set(o) => result.difference_update(o),
                        SetArg::Items(items) => {
                            result.difference_update_items(items).map_err(hashable)?;
                        }
                    },
                }
            }
            if name == "difference_update" {
                return Ok(Value::Null);
            }
            Ok(set_value(out.unwrap_or_else(|| set.copy())))
        }
        "symmetric_difference" | "symmetric_difference_update" => {
            one(&args)?;
            let out = match set_arg(&args[0])? {
                SetArg::Set(o) => set.symmetric_difference(o),
                SetArg::Items(items) => set.symmetric_difference_items(items).map_err(hashable)?,
            };
            if name == "symmetric_difference_update" {
                return Ok(Value::Null);
            }
            Ok(set_value(out))
        }
        "isdisjoint" | "issubset" | "issuperset" => {
            one(&args)?;
            let other = match set_arg(&args[0])? {
                SetArg::Set(o) => o.clone(),
                SetArg::Items(items) => PySet::from_items(items).map_err(hashable)?,
            };
            Ok(Value::Bool(match name {
                "isdisjoint" => set.is_disjoint(&other),
                "issubset" => set.is_subset(&other),
                _ => other.is_subset(set),
            }))
        }
        _ => Err(type_error(format!("'set' object has no method '{name}'"))),
    }
}

// === int and float =========================================================

fn int_method(
    n: IntRef<'_>,
    is_bool: bool,
    name: &str,
    args: Vec<Value>,
    kwargs: Vec<(String, Value)>,
) -> ExprResult<Value> {
    let value = |n: IntRef<'_>| match n {
        IntRef::Small(i) => Value::Int(i),
        IntRef::Big(b) => Value::from_bigint(b.clone()),
    };
    match name {
        "conjugate" => {
            no_args(name, &args, &kwargs)?;
            Ok(value(n))
        }
        "bit_length" => {
            no_args(name, &args, &kwargs)?;
            Ok(Value::from_bigint(BigInt::from(pynum::bit_length(
                &n.to_big(),
            ))))
        }
        "bit_count" => {
            no_args(name, &args, &kwargs)?;
            Ok(Value::from_bigint(BigInt::from(pynum::bit_count(
                &n.to_big(),
            ))))
        }
        "is_integer" => {
            no_args(name, &args, &kwargs)?;
            Ok(Value::Bool(true))
        }
        "as_integer_ratio" => {
            no_args(name, &args, &kwargs)?;
            Ok(Value::Tuple(vec![value(n), Value::Int(1)]))
        }
        // `to_bytes` yields bytes; `from_bytes` needs bytes, which no expression can build.
        "to_bytes" | "from_bytes" => {
            let _ = is_bool;
            Err(ExprError::unrepresentable("bytes"))
        }
        _ => Err(type_error(format!("'int' object has no method '{name}'"))),
    }
}

fn float_method(
    f: f64,
    name: &str,
    args: Vec<Value>,
    kwargs: Vec<(String, Value)>,
) -> ExprResult<Value> {
    match name {
        "conjugate" => {
            no_args(name, &args, &kwargs)?;
            Ok(Value::Float(f))
        }
        "is_integer" => {
            no_args(name, &args, &kwargs)?;
            Ok(Value::Bool(f.is_finite() && f == f.trunc()))
        }
        "hex" => {
            no_args(name, &args, &kwargs)?;
            Ok(Value::Str(float_hex(f)))
        }
        "as_integer_ratio" => {
            no_args(name, &args, &kwargs)?;
            float_ratio(f)
        }
        "fromhex" => {
            let bound = Bound::new(name, &[("string", false)], 1, args, kwargs)?;
            let text = bound.str(name, 0)?.expect("required");
            parse_float_hex(text).map(|f| Value::Float(crate::pynum::nan::new_float(f)))
        }
        _ => Err(type_error(format!("'float' object has no method '{name}'"))),
    }
}

/// `float.hex()`.
fn float_hex(f: f64) -> String {
    if f.is_nan() {
        return "nan".into();
    }
    if f.is_infinite() {
        return if f < 0.0 { "-inf" } else { "inf" }.into();
    }
    let sign = if f.is_sign_negative() { "-" } else { "" };
    if f == 0.0 {
        return format!("{sign}0x0.0p+0");
    }
    let bits = f.to_bits();
    let raw_exp = ((bits >> 52) & 0x7ff) as i64;
    let fraction = bits & ((1u64 << 52) - 1);
    let (lead, exp) = if raw_exp == 0 {
        (0, -1022)
    } else {
        (1, raw_exp - 1023)
    };
    let sign_exp = if exp < 0 { '-' } else { '+' };
    format!("{sign}0x{lead}.{fraction:013x}p{sign_exp}{}", exp.abs())
}

/// `float.as_integer_ratio()`.
fn float_ratio(f: f64) -> ExprResult<Value> {
    if f.is_nan() {
        return Err(type_error("cannot convert NaN to integer ratio"));
    }
    if f.is_infinite() {
        return Err(ExprError::Uncaught(
            "OverflowError: cannot convert Infinity to integer ratio".into(),
        ));
    }
    if f == 0.0 {
        return Ok(Value::Tuple(vec![Value::Int(0), Value::Int(1)]));
    }
    let bits = f.to_bits();
    let raw_exp = ((bits >> 52) & 0x7ff) as i32;
    let fraction = bits & ((1u64 << 52) - 1);
    let (mut mantissa, mut exp) = if raw_exp == 0 {
        (fraction, -1074)
    } else {
        (fraction | (1u64 << 52), raw_exp - 1075)
    };
    let trailing = mantissa.trailing_zeros() as i32;
    mantissa >>= trailing;
    exp += trailing;
    let numerator = BigInt::from(mantissa) * if f < 0.0 { -1 } else { 1 };
    if exp >= 0 {
        Ok(Value::Tuple(vec![
            Value::from_bigint(numerator << exp as usize),
            Value::Int(1),
        ]))
    } else {
        Ok(Value::Tuple(vec![
            Value::from_bigint(numerator),
            Value::from_bigint(BigInt::from(1) << (-exp) as usize),
        ]))
    }
}

/// `float.fromhex(text)`.
fn parse_float_hex(text: &str) -> ExprResult<f64> {
    let bad = || type_error("invalid hexadecimal floating-point string");
    let t = text.trim_matches(pystr::is_py_space);
    let (negative, t) = match t.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    let lower = t.to_ascii_lowercase();
    let value = match lower.as_str() {
        "inf" | "infinity" => f64::INFINITY,
        "nan" => f64::NAN,
        _ => {
            let body = lower.strip_prefix("0x").unwrap_or(&lower);
            let (mantissa, exp) = match body.split_once('p') {
                Some((m, e)) => (m, e.parse::<i32>().map_err(|_| bad())?),
                None => (body, 0),
            };
            let (int_part, frac_part) = mantissa.split_once('.').unwrap_or((mantissa, ""));
            if int_part.is_empty() && frac_part.is_empty() {
                return Err(bad());
            }
            let mut value = 0.0_f64;
            for c in int_part.chars() {
                value = value * 16.0 + f64::from(c.to_digit(16).ok_or_else(bad)?);
            }
            let mut scale = 1.0 / 16.0;
            for c in frac_part.chars() {
                value += f64::from(c.to_digit(16).ok_or_else(bad)?) * scale;
                scale /= 16.0;
            }
            let scaled = value * 2f64.powi(exp);
            if scaled.is_infinite() {
                return Err(ExprError::Uncaught(
                    "OverflowError: hexadecimal value too large to represent as a float".into(),
                ));
            }
            scaled
        }
    };
    Ok(if negative { -value } else { value })
}

// === str ===================================================================

fn str_method(
    s: &str,
    name: &str,
    args: Vec<Value>,
    kwargs: Vec<(String, Value)>,
) -> ExprResult<Value> {
    let text = |v: String| Ok(Value::Str(v));
    let flag = |b: bool| Ok(Value::Bool(b));
    let count = |n: usize| Ok(Value::Int(n as i64));
    match name {
        "upper" | "lower" | "title" | "capitalize" | "swapcase" | "casefold" => {
            no_args(name, &args, &kwargs)?;
            text(match name {
                "upper" => pystr::upper(s),
                "lower" => pystr::lower(s),
                "title" => pystr::title(s),
                "capitalize" => pystr::capitalize(s),
                "swapcase" => swapcase(s),
                _ => casefold(s),
            })
        }
        "isalnum" | "isalpha" | "isascii" | "isdecimal" | "isdigit" | "isidentifier"
        | "islower" | "isnumeric" | "isprintable" | "isspace" | "istitle" | "isupper" => {
            no_args(name, &args, &kwargs)?;
            flag(str_predicate(s, name))
        }
        "strip" | "lstrip" | "rstrip" => {
            let bound = Bound::new(name, &[("chars", false)], 0, args, kwargs)?;
            let chars = match bound.get(0) {
                None | Some(Value::Null) => None,
                Some(Value::Str(c)) => Some(c.as_str()),
                Some(other) => {
                    return Err(type_error(format!(
                        "{name} arg must be None or str, not {}",
                        python_type(other)
                    )));
                }
            };
            text(pystr::strip(s, chars, name != "rstrip", name != "lstrip").to_owned())
        }
        "split" | "rsplit" => {
            let bound = Bound::new(name, &[("sep", true), ("maxsplit", true)], 0, args, kwargs)?;
            let maxsplit = bound.int(name, 1, false)?.unwrap_or(-1);
            let sep = match bound.get(0) {
                None | Some(Value::Null) => None,
                Some(Value::Str(sep)) => Some(sep.as_str()),
                Some(other) => {
                    return Err(type_error(format!(
                        "must be str or None, not {}",
                        python_type(other)
                    )));
                }
            };
            let parts = if name == "split" {
                match sep {
                    None => pystr::split_whitespace(s, maxsplit),
                    Some(sep) => pystr::split_sep(s, sep, maxsplit)
                        .ok_or_else(|| type_error("empty separator"))?,
                }
            } else {
                rsplit(s, sep, maxsplit)?
            };
            Ok(Value::List(parts.into_iter().map(Value::Str).collect()))
        }
        "splitlines" => {
            let bound = Bound::new(name, &[("keepends", true)], 0, args, kwargs)?;
            let keepends = bound.get(0).is_some_and(Value::is_truthy);
            Ok(Value::List(
                splitlines(s, keepends)
                    .into_iter()
                    .map(Value::Str)
                    .collect(),
            ))
        }
        "join" => {
            let bound = Bound::new(name, &[("iterable", false)], 1, args, kwargs)?;
            let items = super::builtins::py_iter(bound.get(0).expect("required"))?;
            let mut parts = Vec::with_capacity(items.len());
            for (i, item) in items.iter().enumerate() {
                match item {
                    Value::Str(p) => parts.push(p.as_str()),
                    other => {
                        return Err(type_error(format!(
                            "sequence item {i}: expected str instance, {} found",
                            python_type(other)
                        )));
                    }
                }
            }
            text(parts.join(s))
        }
        "replace" => {
            // PARITY: CPython 3.12's `str.replace` takes no keywords (refused
            // by `keyword_refusal`; 3.13 added `count=`) and checks its arity
            // with `_PyArg_CheckPositional`.
            if !(2..=3).contains(&args.len()) {
                return Err(type_error(format!(
                    "replace expected {} arguments, got {}",
                    if args.len() < 2 {
                        "at least 2"
                    } else {
                        "at most 3"
                    },
                    args.len()
                )));
            }
            let bound = Bound::new(
                name,
                &[("old", false), ("new", false), ("count", false)],
                2,
                args,
                kwargs,
            )?;
            let arg_str = |i: usize| match bound.get(i) {
                Some(Value::Str(v)) => Ok(v.as_str()),
                other => Err(type_error(format!(
                    "replace() argument {} must be str, not {}",
                    i + 1,
                    other.map_or("NoneType", python_type)
                ))),
            };
            let old = arg_str(0)?;
            let new = arg_str(1)?;
            let limit = bound.int(name, 2, false)?.unwrap_or(-1);
            text(replace(s, old, new, limit))
        }
        "startswith" | "endswith" => {
            let bound = Bound::new(
                name,
                &[("prefix", false), ("start", false), ("end", false)],
                1,
                args,
                kwargs,
            )?;
            let start = bound.index(name, 1)?;
            let end = bound.index(name, 2)?;
            let chars: Vec<char> = s.chars().collect();
            let (start, end) = adjust_indices(chars.len(), start, end);
            let window: String = if start <= end {
                chars[start..end].iter().collect()
            } else {
                String::new()
            };
            let matches = |affix: &str| {
                start <= chars.len()
                    && end >= start
                    && if name == "startswith" {
                        window.starts_with(affix)
                    } else {
                        window.ends_with(affix)
                    }
            };
            match bound.get(0).expect("required") {
                Value::Str(affix) => flag(matches(affix)),
                // Looked at in turn: a non-string affix is a `TypeError` only when no
                // earlier one has matched.
                Value::Tuple(affixes) => {
                    for affix in affixes {
                        match affix {
                            Value::Str(a) if matches(a) => return flag(true),
                            Value::Str(_) => {}
                            other => {
                                return Err(type_error(format!(
                                    "tuple for {name} must only contain str, not {}",
                                    python_type(other)
                                )));
                            }
                        }
                    }
                    flag(false)
                }
                other => Err(type_error(format!(
                    "{name} first arg must be str or a tuple of str, not {}",
                    python_type(other)
                ))),
            }
        }
        "find" | "rfind" | "index" | "rindex" | "count" => {
            let bound = Bound::new(
                name,
                &[("sub", false), ("start", false), ("end", false)],
                1,
                args,
                kwargs,
            )?;
            // PARITY: CPython 3.12's `parse_args_finds_unicode` names neither
            // the method nor the argument (3.13: "find() argument 1 must be
            // str, not int").
            let sub: Vec<char> = match bound.get(0) {
                Some(Value::Str(sub)) => sub.chars().collect(),
                other => {
                    return Err(type_error(format!(
                        "must be str, not {}",
                        other.map_or("NoneType", python_type)
                    )));
                }
            };
            let hay: Vec<char> = s.chars().collect();
            let (start, end) =
                adjust_indices(hay.len(), bound.index(name, 1)?, bound.index(name, 2)?);
            if name == "count" {
                return count(count_sub(&hay, &sub, start, end));
            }
            let found = if name.starts_with('r') {
                find_sub(&hay, &sub, start, end, true)
            } else {
                find_sub(&hay, &sub, start, end, false)
            };
            match found {
                Some(i) => Ok(Value::Int(i as i64)),
                None if name.ends_with("index") => Err(type_error("substring not found")),
                None => Ok(Value::Int(-1)),
            }
        }
        "center" | "ljust" | "rjust" => {
            let bound = Bound::new(
                name,
                &[("width", false), ("fillchar", false)],
                1,
                args,
                kwargs,
            )?;
            let width = bound.int(name, 0, false)?.expect("required");
            let fill = match bound.str(name, 1)? {
                None => ' ',
                Some(f) => {
                    let mut it = f.chars();
                    match (it.next(), it.next()) {
                        (Some(c), None) => c,
                        _ => {
                            return Err(type_error(
                                "The fill character must be exactly one character long",
                            ));
                        }
                    }
                }
            };
            text(justify(s, name, width, fill)?)
        }
        "zfill" => {
            let bound = Bound::new(name, &[("width", false)], 1, args, kwargs)?;
            let width = bound.int(name, 0, false)?.expect("required");
            text(zfill(s, width)?)
        }
        "partition" | "rpartition" => {
            let bound = Bound::new(name, &[("sep", false)], 1, args, kwargs)?;
            let sep = bound.str(name, 0)?.expect("required");
            if sep.is_empty() {
                return Err(type_error("empty separator"));
            }
            let found = if name == "partition" {
                s.find(sep)
            } else {
                s.rfind(sep)
            };
            let parts = match found {
                Some(i) => [
                    s[..i].to_owned(),
                    sep.to_owned(),
                    s[i + sep.len()..].to_owned(),
                ],
                None if name == "partition" => [s.to_owned(), String::new(), String::new()],
                None => [String::new(), String::new(), s.to_owned()],
            };
            Ok(Value::Tuple(parts.into_iter().map(Value::Str).collect()))
        }
        "removeprefix" | "removesuffix" => {
            let bound = Bound::new(name, &[("affix", false)], 1, args, kwargs)?;
            let affix = bound.str(name, 0)?.expect("required");
            text(
                if name == "removeprefix" {
                    s.strip_prefix(affix)
                } else {
                    s.strip_suffix(affix)
                }
                .unwrap_or(s)
                .to_owned(),
            )
        }
        "expandtabs" => {
            let bound = Bound::new(name, &[("tabsize", true)], 0, args, kwargs)?;
            text(expandtabs(s, bound.int(name, 0, false)?.unwrap_or(8))?)
        }
        "translate" => {
            let bound = Bound::new(name, &[("table", false)], 1, args, kwargs)?;
            text(translate(s, bound.get(0).expect("required"))?)
        }
        "format" => text(pyformat::str_format(s, &args, &kwargs)?),
        "format_map" => {
            let bound = Bound::new(name, &[("mapping", false)], 1, args, kwargs)?;
            // A non-mapping is only an error once a field looks something up.
            let kw: Vec<(String, Value)> = match bound.get(0).expect("required") {
                Value::Map(m) => m.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
                // `mapping[key]` is looked up with the field's text: a string key.
                Value::Dict(d) => d
                    .iter()
                    .filter_map(|(k, v)| match k {
                        Value::Str(k) => Some((k.clone(), v.clone())),
                        _ => None,
                    })
                    .collect(),
                _ => Vec::new(),
            };
            text(pyformat::str_format(s, &[], &kw)?)
        }
        // bytes, and a dict keyed by integers.
        "encode" => {
            Bound::new(
                name,
                &[("encoding", true), ("errors", true)],
                0,
                args,
                kwargs,
            )?;
            Err(ExprError::unrepresentable("bytes"))
        }
        "maketrans" => maketrans(args, kwargs),
        _ => Err(type_error(format!("'str' object has no method '{name}'"))),
    }
}

/// `str.maketrans(x[, y[, z]])`: a dict from code points to code points,
/// strings or `None`.
fn maketrans(args: Vec<Value>, kwargs: Vec<(String, Value)>) -> ExprResult<Value> {
    if !kwargs.is_empty() {
        return Err(type_error("maketrans() takes no keyword arguments"));
    }
    let value_error = |m: &str| ExprError::Eval(m.to_owned());
    let mut table = PyDict::new();
    let put = |table: &mut PyDict, k: Value, v: Value| table.insert(k, v).map_err(ExprError::Eval);
    match args.as_slice() {
        [x] => {
            let pairs: Vec<(Value, Value)> = match x {
                Value::Dict(d) => d.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
                Value::Map(m) => m
                    .iter()
                    .map(|(k, v)| (Value::Str(k.clone()), v.clone()))
                    .collect(),
                _ => {
                    return Err(type_error(
                        "if you give only one argument to maketrans it must be a dict",
                    ));
                }
            };
            for (k, v) in pairs {
                let key = match k {
                    Value::Str(s) => {
                        let mut chars = s.chars();
                        match (chars.next(), chars.next()) {
                            (Some(c), None) => Value::Int(i64::from(u32::from(c))),
                            _ => {
                                return Err(value_error(
                                    "string keys in translate table must be of length 1",
                                ));
                            }
                        }
                    }
                    int @ (Value::Int(_) | Value::Bool(_)) => int,
                    _ => {
                        return Err(type_error(
                            "keys in translate table must be strings or integers",
                        ));
                    }
                };
                put(&mut table, key, v)?;
            }
        }
        [Value::Str(x), Value::Str(y), rest @ ..] if rest.len() <= 1 => {
            let (xs, ys): (Vec<char>, Vec<char>) = (x.chars().collect(), y.chars().collect());
            if xs.len() != ys.len() {
                return Err(value_error(
                    "the first two maketrans arguments must have equal length",
                ));
            }
            for (a, b) in xs.iter().zip(&ys) {
                put(
                    &mut table,
                    Value::Int(i64::from(u32::from(*a))),
                    Value::Int(i64::from(u32::from(*b))),
                )?;
            }
            match rest {
                [] => {}
                [Value::Str(z)] => {
                    for c in z.chars() {
                        put(&mut table, Value::Int(i64::from(u32::from(c))), Value::Null)?;
                    }
                }
                _ => return Err(type_error("maketrans() argument 3 must be str")),
            }
        }
        [_, _, ..] if args.len() <= 3 => {
            return Err(type_error("maketrans() arguments must be str"));
        }
        _ => {
            return Err(type_error(format!(
                "maketrans expected 1 to 3 arguments, got {}",
                args.len()
            )));
        }
    }
    Ok(dict_value(table))
}

/// CPython's `ADJUST_INDICES`: `start` and `end` of a `find`-style call, clamped
/// to `0..=len` after counting negatives from the end (`start` may exceed `len`).
fn adjust_indices(len: usize, start: Option<i64>, end: Option<i64>) -> (usize, usize) {
    let len_i = len as i64;
    let mut end = end.unwrap_or(len_i);
    if end > len_i {
        end = len_i;
    } else if end < 0 {
        end = (end + len_i).max(0);
    }
    let mut start = start.unwrap_or(0);
    if start < 0 {
        start = (start + len_i).max(0);
    }
    (start as usize, end as usize)
}

fn count_sub(hay: &[char], sub: &[char], start: usize, end: usize) -> usize {
    if end < start || end - start < sub.len() {
        return 0;
    }
    if sub.is_empty() {
        return end - start + 1;
    }
    let mut n = 0;
    let mut i = start;
    while i + sub.len() <= end {
        if hay[i..i + sub.len()] == *sub {
            n += 1;
            i += sub.len();
        } else {
            i += 1;
        }
    }
    n
}

fn find_sub(
    hay: &[char],
    sub: &[char],
    start: usize,
    end: usize,
    from_right: bool,
) -> Option<usize> {
    if end < start || end - start < sub.len() {
        return None;
    }
    let last = end - sub.len();
    let matches = |i: &usize| hay[*i..*i + sub.len()] == *sub;
    if from_right {
        (start..=last).rev().find(matches)
    } else {
        (start..=last).find(matches)
    }
}

fn replace(s: &str, old: &str, new: &str, limit: i64) -> String {
    if limit < 0 {
        return s.replace(old, new);
    }
    let limit = usize::try_from(limit).unwrap_or(usize::MAX);
    if old.is_empty() {
        // Insert `new` before each of the first `limit` characters and, if
        // there is room left, at the end.
        let mut out = String::new();
        let mut done = 0;
        for c in s.chars() {
            if done < limit {
                out.push_str(new);
                done += 1;
            }
            out.push(c);
        }
        if done < limit {
            out.push_str(new);
        }
        return out;
    }
    s.replacen(old, new, limit)
}

fn rsplit(s: &str, sep: Option<&str>, maxsplit: i64) -> ExprResult<Vec<String>> {
    let limit = if maxsplit < 0 {
        usize::MAX
    } else {
        maxsplit as usize
    };
    let mut parts: Vec<String> = Vec::new();
    match sep {
        Some("") => return Err(type_error("empty separator")),
        Some(sep) => {
            let mut rest = s;
            while parts.len() < limit {
                match rest.rfind(sep) {
                    Some(i) => {
                        parts.push(rest[i + sep.len()..].to_owned());
                        rest = &rest[..i];
                    }
                    None => break,
                }
            }
            parts.push(rest.to_owned());
        }
        None => {
            let mut rest = s;
            while parts.len() < limit {
                rest = rest.trim_end_matches(pystr::is_py_space);
                if rest.is_empty() {
                    break;
                }
                match rest.rfind(pystr::is_py_space) {
                    Some(i) => {
                        let word_start = i + rest[i..].chars().next().map_or(1, char::len_utf8);
                        parts.push(rest[word_start..].to_owned());
                        rest = &rest[..i];
                    }
                    None => {
                        parts.push(rest.to_owned());
                        rest = "";
                        break;
                    }
                }
            }
            let rest = rest.trim_end_matches(pystr::is_py_space);
            if !rest.is_empty() {
                parts.push(rest.to_owned());
            }
        }
    }
    parts.reverse();
    Ok(parts)
}

fn splitlines(s: &str, keepends: bool) -> Vec<String> {
    let mut out = Vec::new();
    let mut line = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        let is_break = matches!(
            c,
            '\n' | '\r'
                | '\x0b'
                | '\x0c'
                | '\x1c'
                | '\x1d'
                | '\x1e'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        );
        if !is_break {
            line.push(c);
            continue;
        }
        if keepends {
            line.push(c);
            if c == '\r' && chars.peek() == Some(&'\n') {
                line.push('\n');
                chars.next();
            }
        } else if c == '\r' && chars.peek() == Some(&'\n') {
            chars.next();
        }
        out.push(std::mem::take(&mut line));
    }
    if !line.is_empty() {
        out.push(line);
    }
    out
}

fn justify(s: &str, method: &str, width: i64, fill: char) -> ExprResult<String> {
    let len = s.chars().count();
    let width = usize::try_from(width).unwrap_or(0);
    if width > 10_000_000 {
        return Err(ExprError::unrepresentable("a string of that width"));
    }
    if width <= len {
        return Ok(s.to_owned());
    }
    let pad = width - len;
    let (left, right) = match method {
        "ljust" => (0, pad),
        "rjust" => (pad, 0),
        // `left = pad / 2 + (pad & width & 1)`, as `str.center`.
        _ => {
            let left = pad / 2 + (pad & width & 1);
            (left, pad - left)
        }
    };
    let fill = |n: usize| fill.to_string().repeat(n);
    Ok(format!("{}{s}{}", fill(left), fill(right)))
}

fn zfill(s: &str, width: i64) -> ExprResult<String> {
    let len = s.chars().count();
    let width = usize::try_from(width).unwrap_or(0);
    if width > 10_000_000 {
        return Err(ExprError::unrepresentable("a string of that width"));
    }
    if width <= len {
        return Ok(s.to_owned());
    }
    let zeros = "0".repeat(width - len);
    Ok(match s.chars().next() {
        Some(sign @ ('+' | '-')) => format!("{sign}{zeros}{}", &s[1..]),
        _ => format!("{zeros}{s}"),
    })
}

fn expandtabs(s: &str, tabsize: i64) -> ExprResult<String> {
    let tabsize = usize::try_from(tabsize).unwrap_or(0);
    let mut out = String::with_capacity(s.len());
    let mut column = 0usize;
    for c in s.chars() {
        match c {
            '\t' => {
                if tabsize > 0 {
                    let spaces = tabsize - column % tabsize;
                    if spaces > 10_000_000 {
                        return Err(ExprError::unrepresentable("a string of that width"));
                    }
                    out.extend(std::iter::repeat_n(' ', spaces));
                    column += spaces;
                }
            }
            '\n' | '\r' => {
                out.push(c);
                column = 0;
            }
            _ => {
                out.push(c);
                column += 1;
            }
        }
    }
    Ok(out)
}

fn translate(s: &str, table: &Value) -> ExprResult<String> {
    // `table[ord(c)]`: a lookup error leaves the character alone.
    let lookup = |c: char| -> Option<Value> {
        match table {
            Value::Map(m) => m.get(&(c as u32).to_string()).cloned(),
            Value::Dict(d) => d
                .get(&Value::Int(i64::from(c as u32)))
                .ok()
                .flatten()
                .cloned(),
            Value::List(items) | Value::Tuple(items) => items.get(c as usize).cloned(),
            Value::Str(chars) => chars
                .chars()
                .nth(c as usize)
                .map(|x| Value::Str(x.to_string())),
            _ => None,
        }
    };
    if !matches!(
        table,
        Value::Map(_) | Value::Dict(_) | Value::List(_) | Value::Tuple(_) | Value::Str(_)
    ) {
        return Err(type_error(format!(
            "'{}' object is not subscriptable",
            python_type(table)
        )));
    }
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match lookup(c) {
            None => out.push(c),
            Some(Value::Null) => {}
            Some(Value::Str(r)) => out.push_str(&r),
            Some(Value::Int(n)) => out.push(
                u32::try_from(n)
                    .ok()
                    .and_then(char::from_u32)
                    .ok_or_else(|| type_error("character mapping must be in range(0x110000)"))?,
            ),
            Some(_) => {
                return Err(type_error(
                    "character mapping must return integer, None or str",
                ));
            }
        }
    }
    Ok(out)
}

// === predicates and case ===================================================

fn in_ranges(ranges: &[(u32, u32)], c: char) -> bool {
    let cp = c as u32;
    ranges
        .binary_search_by(|&(lo, hi)| {
            if cp < lo {
                std::cmp::Ordering::Greater
            } else if cp > hi {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// `c.isalpha()`.
pub(super) fn is_alpha(c: char) -> bool {
    if c.is_ascii() {
        c.is_ascii_alphabetic()
    } else {
        in_ranges(pytables::ALPHA, c)
    }
}

/// An identifier's first character (`XID_Start` or `_`).
pub(super) fn is_identifier_start(c: char) -> bool {
    if c.is_ascii() {
        c.is_ascii_alphabetic() || c == '_'
    } else {
        in_ranges(pytables::XID_START, c)
    }
}

/// An identifier's later characters (`XID_Continue`).
pub(super) fn is_identifier_continue(c: char) -> bool {
    if c.is_ascii() {
        c.is_ascii_alphanumeric() || c == '_'
    } else {
        in_ranges(pytables::XID_CONTINUE, c)
    }
}

fn is_titlecase(c: char) -> bool {
    TITLECASE_LETTERS.binary_search(&(c as u32)).is_ok()
}

fn str_predicate(s: &str, name: &str) -> bool {
    let all = |f: fn(char) -> bool| s.chars().all(f);
    match name {
        "isascii" => s.is_ascii(),
        "isalpha" => !s.is_empty() && all(is_alpha),
        "isdecimal" => {
            !s.is_empty()
                && all(|c| c.is_ascii_digit() || (!c.is_ascii() && pystr::is_decimal_digit(c)))
        }
        "isdigit" => {
            !s.is_empty()
                && all(|c| c.is_ascii_digit() || (!c.is_ascii() && in_ranges(pytables::DIGIT, c)))
        }
        "isnumeric" => {
            !s.is_empty()
                && all(|c| c.is_ascii_digit() || (!c.is_ascii() && in_ranges(pytables::NUMERIC, c)))
        }
        "isalnum" => {
            !s.is_empty()
                && all(|c| {
                    is_alpha(c)
                        || c.is_ascii_digit()
                        || (!c.is_ascii() && in_ranges(pytables::NUMERIC, c))
                })
        }
        "isspace" => !s.is_empty() && all(pystr::is_py_space),
        "isprintable" => all(|c| {
            if c.is_ascii() {
                (' '..='~').contains(&c)
            } else {
                !in_ranges(pytables::NON_PRINTABLE, c)
            }
        }),
        "isidentifier" => {
            let mut chars = s.chars();
            chars.next().is_some_and(is_identifier_start) && chars.all(is_identifier_continue)
        }
        "islower" => {
            let mut cased = false;
            for c in s.chars() {
                if is_upper(c) || is_titlecase(c) {
                    return false;
                }
                if is_lower(c) {
                    cased = true;
                }
            }
            cased
        }
        "isupper" => {
            let mut cased = false;
            for c in s.chars() {
                if is_lower(c) || is_titlecase(c) {
                    return false;
                }
                if is_upper(c) {
                    cased = true;
                }
            }
            cased
        }
        _ => {
            // istitle
            let (mut cased, mut previous_cased) = (false, false);
            for c in s.chars() {
                if is_upper(c) || is_titlecase(c) {
                    if previous_cased {
                        return false;
                    }
                    previous_cased = true;
                    cased = true;
                } else if is_lower(c) {
                    if !previous_cased {
                        return false;
                    }
                    previous_cased = true;
                    cased = true;
                } else {
                    previous_cased = false;
                }
            }
            cased
        }
    }
}

fn is_cased(c: char) -> bool {
    pystr::is_cased(c)
}

fn is_upper(c: char) -> bool {
    in_ranges(UPPERCASE, c)
}

fn is_lower(c: char) -> bool {
    in_ranges(LOWERCASE, c)
}

/// `str.swapcase()`: lowercase letters become their full uppercase mapping,
/// uppercase ones their lowercase (capital sigma becoming final sigma where the
/// Final_Sigma context holds).
fn swapcase(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let ignorable = |c: char| in_ranges(CASE_IGNORABLE, c);
    let mut out = String::with_capacity(s.len());
    for (i, &c) in chars.iter().enumerate() {
        if c == '\u{3a3}' {
            let before = chars[..i].iter().rev().find(|&&p| !ignorable(p));
            let after = chars[i + 1..].iter().find(|&&n| !ignorable(n));
            let final_sigma =
                before.is_some_and(|&p| is_cased(p)) && !after.is_some_and(|&n| is_cased(n));
            out.push(if final_sigma { '\u{3c2}' } else { '\u{3c3}' });
        } else if is_upper(c) {
            pystr::push_lower_char(&mut out, c);
        } else if is_lower(c) {
            pystr::push_upper(&mut out, c);
        } else {
            out.push(c);
        }
    }
    out
}

fn casefold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        pystr::push_casefold(&mut out, c);
    }
    out
}
