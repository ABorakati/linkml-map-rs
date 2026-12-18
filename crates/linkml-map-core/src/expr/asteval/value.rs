//! The Python values `asteval` computes with, and their basic protocols
//! (truthiness, equality, ordering, hashing, `repr`/`str`).
//!
//! Mutable containers have reference semantics, as in Python, so a statement
//! block can alias and mutate lists and dicts. They live only for the duration
//! of one evaluation; [`Py`] is deliberately not `Send`.

use std::cell::RefCell;
use std::cmp::Ordering;
use std::rc::Rc;
use std::sync::Arc;

use indexmap::IndexMap;

use super::ast::FuncDef;
use crate::pyfmt::{py_float_repr, py_repr_str};
use crate::pynum::{self, BigInt, IntRef};
use crate::temporal::Temporal;
use crate::value::{Form, ProxyObject, PyObject, Repr, Value, fresh_id, singleton_id};

pub(crate) type Rf<T> = Rc<RefCell<T>>;

pub(crate) fn rf<T>(v: T) -> Rf<T> {
    Rc::new(RefCell::new(v))
}

/// A hashable dictionary/set key (Python's `hash`/`==` identity of values:
/// `True`, `1` and `1.0` are one key).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum HKey {
    None,
    Int(i64),
    /// An integer beyond `i64`, or an integral float that large.
    Big(BigInt),
    Float(u64),
    Str(Arc<str>),
    Bytes(Arc<[u8]>),
    Tuple(Vec<HKey>),
    /// A frozenset: its elements' keys in sorted order, so equal frozensets are one key.
    Frozen(Vec<HKey>),
    /// Hashable by identity (objects, functions, types, ranges by value are
    /// tuples instead).
    Id(usize),
    Name(&'static str),
    /// A complex number with a non-zero imaginary part: the bits of both parts,
    /// a zero of either sign as `0.0` (a tuple of two floats is a different key).
    Complex(u64, u64),
}

pub(crate) type PyDict = IndexMap<HKey, (Py, Py)>;
/// A Python `set`, iterating in CPython's order (see [`crate::pyset`]).
pub(crate) type PySet = crate::pyset::PySet<Py>;

impl crate::pyset::SetItem for Py {
    type Key = HKey;

    fn py_hash(&self) -> Result<Option<i64>, String> {
        use crate::pyset::{HASH_NONE, hash_f64, hash_frozenset, hash_i64, hash_tuple};
        // The hash of a tuple of hashes; `None` when any of them is randomised.
        fn tuple_of(items: &[Option<i64>]) -> Option<i64> {
            let hashes: Option<Vec<i64>> = items.iter().copied().collect();
            hashes.map(|h| hash_tuple(&h))
        }
        Ok(match self {
            Py::None => Some(HASH_NONE),
            Py::Bool(b) => Some(hash_i64(i64::from(*b))),
            Py::Int(i) => Some(hash_i64(*i)),
            Py::BigInt(n) => Some(pynum::hash(pynum::IntRef::Big(n))),
            Py::Float(f) => hash_f64(*f),
            // `hash(real) + 1000003 * hash(imag)`, modulo 2**64.
            Py::Complex(r, i) => match (hash_f64(*r), hash_f64(*i)) {
                (Some(hr), Some(hi)) => {
                    let h = (hr as u64).wrapping_add((hi as u64).wrapping_mul(1_000_003)) as i64;
                    Some(if h == -1 { -2 } else { h })
                }
                _ => None,
            },
            Py::Tuple(items) => {
                let mut hashes = Vec::with_capacity(items.len());
                for item in items.iter() {
                    hashes.push(item.py_hash()?);
                }
                tuple_of(&hashes)
            }
            Py::Range(start, stop, step) => {
                let n = range_len(*start, *stop, *step);
                let parts = match n {
                    0 => [Some(hash_i64(0)), Some(HASH_NONE), Some(HASH_NONE)],
                    1 => [Some(hash_i64(1)), Some(hash_i64(*start)), Some(HASH_NONE)],
                    _ => [
                        Some(hash_i64(n)),
                        Some(hash_i64(*start)),
                        Some(hash_i64(*step)),
                    ],
                };
                tuple_of(&parts)
            }
            Py::List(_) | Py::Dict(_) | Py::Set(_) | Py::ByteArray(_) => {
                return Err(format!("unhashable type: '{}'", self.type_name()));
            }
            Py::FrozenSet(s) => {
                let mut hashes = Vec::with_capacity(s.borrow().len());
                for item in s.borrow().iter() {
                    hashes.push(item.py_hash()?);
                }
                let hashes: Option<Vec<i64>> = hashes.into_iter().collect();
                hashes.map(|h| hash_frozenset(&h))
            }
            // str and bytes are randomised per process; everything else hashes
            // by address.
            _ => None,
        })
    }

    fn set_key(&self) -> HKey {
        hkey(self).unwrap_or(HKey::None)
    }

    fn set_eq(&self, other: &Py) -> bool {
        self.is(other) || py_eq(self, other)
    }
}

/// An exception instance.
#[derive(Debug, Clone)]
pub(crate) struct ExcObj {
    pub class: &'static str,
    pub args: Vec<Py>,
}

/// A user-defined function (`asteval.astutils.Procedure`).
#[derive(Debug)]
pub(crate) struct Procedure {
    pub name: String,
    pub def: Arc<FuncDef>,
    /// Leading parameters without defaults.
    pub argnames: Vec<String>,
    /// `(name, evaluated default)` of the parameters with defaults.
    pub kwargs: Vec<(String, Py)>,
    pub is_lambda: bool,
}

/// What an iterator object holds. Python's lazy `map`/`zip`/`filter`/
/// `enumerate`/`reversed`/`iter` objects are materialised up front.
#[derive(Debug)]
pub(crate) struct PyIter {
    pub kind: &'static str,
    pub items: std::collections::VecDeque<Py>,
}

#[derive(Debug, Clone)]
pub(crate) enum Py {
    None,
    Bool(bool),
    Int(i64),
    /// An integer outside `i64`; built only by [`Py::from_big`].
    BigInt(Rc<BigInt>),
    Float(f64),
    Complex(f64, f64),
    Str(Arc<str>),
    Bytes(Arc<[u8]>),
    /// A `bytearray` (CPython 3.12 `Objects/bytearrayobject.c`). Its contents are fixed:
    /// no mutating method exists here, so `append` and item assignment are not supported.
    ByteArray(Arc<[u8]>),
    List(Rf<Vec<Py>>),
    Tuple(Rc<[Py]>),
    Dict(Rf<PyDict>),
    Set(Rf<PySet>),
    /// A `frozenset`: a set that is hashable and has no mutating method.
    FrozenSet(Rf<PySet>),
    /// `range(start, stop, step)`.
    Range(i64, i64, i64),
    Slice(Rc<(Py, Py, Py)>),
    Iter(Rf<PyIter>),
    /// A `DynObj`: the source object (`src`) and its nested objects.
    Obj(Rf<IndexMap<String, Py>>),
    /// A `ProxyObject`: `src` and the objects read through it when the input is
    /// indexed (see [`crate::value::ProxyObject`]).
    Proxy(Rf<ProxyObject>),
    /// A built-in function.
    Builtin(&'static str),
    /// A built-in class (`int`, `str`, `ValueError`, ...).
    Type(&'static str),
    /// A bound built-in method: receiver and method name.
    Method(Rc<(Py, &'static str)>),
    Proc(Rc<Procedure>),
    Exc(Rc<ExcObj>),
    /// An `ast` node object (what `break`/`continue` evaluate to).
    Ast(&'static str),
    Ellipsis,
    /// A `datetime.date` / `datetime.datetime` PyYAML built from the data.
    Temporal(Temporal),
    /// An object the engine holds (a function or method another slot's
    /// expression produced, read back through `slot()`).
    Opaque(Arc<PyObject>),
}

pub(crate) type PyRes<T> = Result<T, Box<ExcObj>>;

/// The result of a float operation as new objects: a NaN, or one in a tuple (`math.frexp`,
/// `divmod`), is renumbered (see [`crate::pynum::nan::new_float`]).
pub(crate) fn new_objects(p: Py) -> Py {
    match p {
        Py::Float(f) => Py::Float(pynum::nan::new_float(f)),
        Py::Tuple(items)
            if items
                .iter()
                .any(|x| matches!(x, Py::Float(f) if f.is_nan())) =>
        {
            Py::tuple(items.iter().cloned().map(new_objects).collect())
        }
        other => other,
    }
}

/// Build an exception to raise.
pub(crate) fn exc(class: &'static str, msg: impl Into<String>) -> Box<ExcObj> {
    Box::new(ExcObj {
        class,
        args: vec![Py::Str(msg.into().into())],
    })
}

pub(crate) fn type_err<T>(msg: impl Into<String>) -> PyRes<T> {
    Err(exc("TypeError", msg))
}

pub(crate) fn value_err<T>(msg: impl Into<String>) -> PyRes<T> {
    Err(exc("ValueError", msg))
}

pub(crate) fn runtime_err<T>(msg: impl Into<String>) -> PyRes<T> {
    Err(exc("RuntimeError", msg))
}

pub(crate) fn overflow_err<T>(msg: impl Into<String>) -> PyRes<T> {
    Err(exc("OverflowError", msg))
}

impl Py {
    pub(crate) fn str(s: impl Into<Arc<str>>) -> Py {
        Py::Str(s.into())
    }

    /// An integer result: [`Py::Int`] when it fits `i64`.
    pub(crate) fn from_big(n: BigInt) -> Py {
        match i64::try_from(&n) {
            Ok(i) => Py::Int(i),
            Err(_) => Py::BigInt(Rc::new(n)),
        }
    }

    pub(crate) fn list(v: Vec<Py>) -> Py {
        Py::List(rf(v))
    }

    pub(crate) fn tuple(v: Vec<Py>) -> Py {
        Py::Tuple(v.into())
    }

    pub(crate) fn is_none(&self) -> bool {
        matches!(self, Py::None)
    }

    /// `type(x).__name__`.
    pub(crate) fn type_name(&self) -> String {
        match self {
            Py::None => "NoneType".into(),
            Py::Bool(_) => "bool".into(),
            Py::Int(_) | Py::BigInt(_) => "int".into(),
            Py::Float(_) => "float".into(),
            Py::Complex(..) => "complex".into(),
            Py::Str(_) => "str".into(),
            Py::Bytes(_) => "bytes".into(),
            Py::ByteArray(_) => "bytearray".into(),
            Py::List(_) => "list".into(),
            Py::Tuple(_) => "tuple".into(),
            Py::Dict(_) => "dict".into(),
            Py::Set(_) => "set".into(),
            Py::FrozenSet(_) => "frozenset".into(),
            Py::Range(..) => "range".into(),
            Py::Slice(_) => "slice".into(),
            Py::Iter(it) => it.borrow().kind.into(),
            Py::Obj(_) => "DynObj".into(),
            Py::Proxy(_) => "ProxyObject".into(),
            Py::Builtin("type" | "open" | "uuid5" | "slot") => "function".into(),
            Py::Builtin("print") => "method".into(),
            Py::Builtin(_) => "builtin_function_or_method".into(),
            Py::Type(_) => "type".into(),
            Py::Method(_) => "builtin_function_or_method".into(),
            Py::Proc(_) => "Procedure".into(),
            Py::Exc(e) => e.class.into(),
            Py::Ast(k) => (*k).into(),
            Py::Ellipsis => "ellipsis".into(),
            Py::Temporal(t) => t.type_name().into(),
            Py::Opaque(o) => o.type_name().into(),
        }
    }

    /// `bool(x)`.
    pub(crate) fn truthy(&self) -> bool {
        match self {
            Py::None => false,
            Py::Bool(b) => *b,
            Py::Int(i) => *i != 0,
            Py::BigInt(_) => true,
            Py::Float(f) => *f != 0.0,
            Py::Complex(r, i) => *r != 0.0 || *i != 0.0,
            Py::Str(s) => !s.is_empty(),
            Py::Bytes(b) | Py::ByteArray(b) => !b.is_empty(),
            Py::List(l) => !l.borrow().is_empty(),
            Py::Tuple(t) => !t.is_empty(),
            Py::Dict(d) => !d.borrow().is_empty(),
            Py::Set(s) | Py::FrozenSet(s) => !s.borrow().is_empty(),
            Py::Range(a, b, c) => range_len(*a, *b, *c) > 0,
            Py::Opaque(o) => o.truthy(),
            _ => true,
        }
    }

    /// Identity (`is`).
    pub(crate) fn is(&self, other: &Py) -> bool {
        match (self, other) {
            (Py::None, Py::None) | (Py::Ellipsis, Py::Ellipsis) => true,
            (Py::Bool(a), Py::Bool(b)) => a == b,
            // CPython caches the small ints; other numbers are fresh objects (a
            // value held in two names is not tracked).
            (Py::Int(a), Py::Int(b)) => a == b && (-5..=256).contains(a),
            (Py::BigInt(a), Py::BigInt(b)) => Rc::ptr_eq(a, b),
            // Only a NaN carries its object (`crate::pynum::nan`); other numbers are not tracked.
            (Py::Float(a), Py::Float(b)) => pynum::nan::same_nan_object(*a, *b),
            (Py::Str(a), Py::Str(b)) => {
                Arc::ptr_eq(a, b)
                    || a.is_empty() && b.is_empty()
                    || (a == b && a.chars().count() == 1 && a.chars().all(|c| (c as u32) < 256))
            }
            (Py::Bytes(a), Py::Bytes(b)) | (Py::ByteArray(a), Py::ByteArray(b)) => {
                Arc::ptr_eq(a, b)
            }
            (Py::List(a), Py::List(b)) => Rc::ptr_eq(a, b),
            (Py::Tuple(a), Py::Tuple(b)) => Rc::ptr_eq(a, b) || (a.is_empty() && b.is_empty()),
            (Py::Dict(a), Py::Dict(b)) => Rc::ptr_eq(a, b),
            (Py::Set(a), Py::Set(b)) | (Py::FrozenSet(a), Py::FrozenSet(b)) => Rc::ptr_eq(a, b),
            (Py::Iter(a), Py::Iter(b)) => Rc::ptr_eq(a, b),
            (Py::Obj(a), Py::Obj(b)) => Rc::ptr_eq(a, b),
            (Py::Proxy(a), Py::Proxy(b)) => a.borrow().identity() == b.borrow().identity(),
            (Py::Proc(a), Py::Proc(b)) => Rc::ptr_eq(a, b),
            (Py::Exc(a), Py::Exc(b)) => Rc::ptr_eq(a, b),
            (Py::Slice(a), Py::Slice(b)) => Rc::ptr_eq(a, b),
            (Py::Method(a), Py::Method(b)) => Rc::ptr_eq(a, b),
            (Py::Builtin(a), Py::Builtin(b)) | (Py::Type(a), Py::Type(b)) => a == b,
            (Py::Ast(a), Py::Ast(b)) => a == b,
            (Py::Opaque(a), Py::Opaque(b)) => a.id() == b.id(),
            (Py::Range(..), Py::Range(..)) => false,
            _ => false,
        }
    }

    /// A stable fake address for `id()` and default reprs.
    pub(crate) fn addr(&self) -> usize {
        match self {
            Py::List(a) => Rc::as_ptr(a) as *const u8 as usize,
            Py::Tuple(a) => Rc::as_ptr(a) as *const u8 as usize,
            Py::Dict(a) => Rc::as_ptr(a) as *const u8 as usize,
            Py::Set(a) | Py::FrozenSet(a) => Rc::as_ptr(a) as *const u8 as usize,
            Py::Obj(a) => Rc::as_ptr(a) as *const u8 as usize,
            Py::Proc(a) => Rc::as_ptr(a) as *const u8 as usize,
            Py::Exc(a) => Rc::as_ptr(a) as *const u8 as usize,
            Py::Iter(a) => Rc::as_ptr(a) as *const u8 as usize,
            Py::Str(a) => a.as_ptr() as usize,
            Py::Int(i) => 0x7f00_0000_0000 + (*i as usize).wrapping_mul(32),
            Py::BigInt(a) => Rc::as_ptr(a) as *const u8 as usize,
            Py::Proxy(p) => 0x7e00_0000_0000 + (p.borrow().identity() as usize).wrapping_mul(16),
            _ => 0x7f00_dead_0000,
        }
    }
}

pub(crate) fn range_len(start: i64, stop: i64, step: i64) -> i64 {
    if step > 0 {
        if start >= stop {
            0
        } else {
            ((stop as i128 - start as i128 - 1) / step as i128 + 1) as i64
        }
    } else if start <= stop {
        0
    } else {
        ((start as i128 - stop as i128 - 1) / (-(step as i128)) + 1) as i64
    }
}

// --- exception classes ------------------------------------------------------

/// `(class, parent)` of every exception class `asteval` exposes (and the few
/// internal ones its machinery raises).
const EXC_PARENTS: &[(&str, &str)] = &[
    ("BaseException", ""),
    ("Exception", "BaseException"),
    ("KeyboardInterrupt", "BaseException"),
    ("SystemExit", "BaseException"),
    ("GeneratorExit", "BaseException"),
    ("ArithmeticError", "Exception"),
    ("AssertionError", "Exception"),
    ("AttributeError", "Exception"),
    ("BufferError", "Exception"),
    ("EOFError", "Exception"),
    ("ImportError", "Exception"),
    ("LookupError", "Exception"),
    ("MemoryError", "Exception"),
    ("NameError", "Exception"),
    ("OSError", "Exception"),
    ("ReferenceError", "Exception"),
    ("RuntimeError", "Exception"),
    ("StopIteration", "Exception"),
    ("SyntaxError", "Exception"),
    ("SystemError", "Exception"),
    ("TypeError", "Exception"),
    ("ValueError", "Exception"),
    ("Warning", "Exception"),
    ("FloatingPointError", "ArithmeticError"),
    ("OverflowError", "ArithmeticError"),
    ("ZeroDivisionError", "ArithmeticError"),
    ("IndexError", "LookupError"),
    ("KeyError", "LookupError"),
    ("UnboundLocalError", "NameError"),
    ("FileNotFoundError", "OSError"),
    ("NotImplementedError", "RuntimeError"),
    ("RecursionError", "RuntimeError"),
    ("IndentationError", "SyntaxError"),
    ("UnicodeError", "ValueError"),
    ("UnicodeDecodeError", "UnicodeError"),
    ("UnicodeEncodeError", "UnicodeError"),
    ("UnicodeTranslateError", "UnicodeError"),
    ("BytesWarning", "Warning"),
    ("DeprecationWarning", "Warning"),
    ("ImportWarning", "Warning"),
    ("RuntimeWarning", "Warning"),
    ("SyntaxWarning", "Warning"),
    ("UnicodeWarning", "Warning"),
];

/// Resolve a builtin name to an exception class (`EnvironmentError` and
/// `IOError` are aliases of `OSError`).
pub(crate) fn exc_class(name: &str) -> Option<&'static str> {
    let name = match name {
        "EnvironmentError" | "IOError" => "OSError",
        n => n,
    };
    EXC_PARENTS
        .iter()
        .find(|(c, _)| *c == name)
        .map(|(c, _)| *c)
}

/// `issubclass(class, base)` for exception classes.
pub(crate) fn exc_subclass(class: &str, base: &str) -> bool {
    let mut cur = class;
    loop {
        if cur == base {
            return true;
        }
        match EXC_PARENTS.iter().find(|(c, _)| *c == cur) {
            Some((_, parent)) if !parent.is_empty() => cur = parent,
            _ => return false,
        }
    }
}

/// The exception classes `asteval` puts in its symbol table.
pub(crate) const EXC_BUILTINS: [&str; 43] = [
    "ArithmeticError",
    "AssertionError",
    "AttributeError",
    "BaseException",
    "BufferError",
    "BytesWarning",
    "DeprecationWarning",
    "EOFError",
    "EnvironmentError",
    "Exception",
    "FloatingPointError",
    "IOError",
    "ImportError",
    "ImportWarning",
    "IndentationError",
    "IndexError",
    "KeyError",
    "KeyboardInterrupt",
    "LookupError",
    "MemoryError",
    "NameError",
    "NotImplementedError",
    "OSError",
    "OverflowError",
    "ReferenceError",
    "RuntimeError",
    "RuntimeWarning",
    "StopIteration",
    "SyntaxError",
    "SyntaxWarning",
    "SystemError",
    "TypeError",
    "UnboundLocalError",
    "UnicodeDecodeError",
    "UnicodeEncodeError",
    "UnicodeError",
    "UnicodeTranslateError",
    "UnicodeWarning",
    "ValueError",
    "Warning",
    "ZeroDivisionError",
    "GeneratorExit",
    "SystemExit",
];

impl ExcObj {
    /// `str(exc)`.
    pub(crate) fn message(&self) -> String {
        match self.args.len() {
            0 => String::new(),
            1 => {
                if self.class == "KeyError" {
                    repr(&self.args[0])
                } else {
                    to_str(&self.args[0])
                }
            }
            _ => repr(&Py::tuple(self.args.clone())),
        }
    }
}

// --- hashing ------------------------------------------------------------------

/// `hash`-key of a value, or `TypeError: unhashable type`.
pub(crate) fn hkey(v: &Py) -> PyRes<HKey> {
    Ok(match v {
        Py::None => HKey::None,
        Py::Bool(b) => HKey::Int(*b as i64),
        Py::Int(i) => HKey::Int(*i),
        Py::BigInt(n) => HKey::Big((**n).clone()),
        Py::Complex(r, i) if *i == 0.0 => hkey(&Py::Float(*r))?,
        // PARITY: CPython's `{-1j, 0-1j}` has one member and `{0.5+2.5j, (0.5, 2.5)}`
        // two; the key was a tuple of the raw bits, which split the first and
        // merged the second.
        Py::Complex(r, i) => {
            use crate::value::complex_part_bits;
            HKey::Complex(complex_part_bits(*r), complex_part_bits(*i))
        }
        Py::Float(f) => {
            if f.is_finite() && f.fract() == 0.0 {
                // An integral float is the integer it equals.
                match i64::try_from(&pynum::float_to_bigint(*f)) {
                    Ok(i) => HKey::Int(i),
                    Err(_) => HKey::Big(pynum::float_to_bigint(*f)),
                }
            } else {
                HKey::Float(f.to_bits())
            }
        }
        Py::Str(s) => HKey::Str(s.clone()),
        Py::Bytes(b) => HKey::Bytes(b.clone()),
        Py::Tuple(t) => HKey::Tuple(t.iter().map(hkey).collect::<PyRes<_>>()?),
        Py::Range(a, b, c) => HKey::Tuple(vec![
            HKey::Name("range"),
            HKey::Int(*a),
            HKey::Int(*b),
            HKey::Int(*c),
        ]),
        Py::Builtin(n) | Py::Type(n) => HKey::Name(n),
        Py::Ellipsis => HKey::Name("Ellipsis"),
        Py::Temporal(t) => HKey::Tuple(vec![
            HKey::Name(t.type_name()),
            HKey::Str(t.eq_key().into()),
        ]),
        Py::FrozenSet(s) => {
            let mut keys = s.borrow().iter().map(hkey).collect::<PyRes<Vec<HKey>>>()?;
            keys.sort();
            HKey::Frozen(keys)
        }
        Py::List(_) | Py::Dict(_) | Py::Set(_) | Py::ByteArray(_) => {
            return type_err(format!("unhashable type: '{}'", v.type_name()));
        }
        Py::Slice(s) => HKey::Tuple(vec![hkey(&s.0)?, hkey(&s.1)?, hkey(&s.2)?]),
        other => HKey::Id(other.addr()),
    })
}

// --- equality and ordering --------------------------------------------------

fn num_of(v: &Py) -> Option<NumV<'_>> {
    match v {
        Py::Bool(b) => Some(NumV::I(IntRef::Small(*b as i64))),
        Py::Int(i) => Some(NumV::I(IntRef::Small(*i))),
        Py::BigInt(n) => Some(NumV::I(IntRef::Big(n))),
        Py::Float(f) => Some(NumV::F(*f)),
        _ => None,
    }
}

#[derive(Clone, Copy)]
pub(crate) enum NumV<'a> {
    I(IntRef<'a>),
    F(f64),
}

pub(crate) fn as_num(v: &Py) -> Option<NumV<'_>> {
    num_of(v)
}

pub(crate) fn cmp_num(a: NumV<'_>, b: NumV<'_>) -> Option<Ordering> {
    match (a, b) {
        (NumV::I(x), NumV::I(y)) => Some(pynum::cmp(x, y)),
        (NumV::F(x), NumV::F(y)) => x.partial_cmp(&y),
        (NumV::I(x), NumV::F(y)) => pynum::cmp_int_f64(x, y),
        (NumV::F(x), NumV::I(y)) => pynum::cmp_int_f64(y, x).map(Ordering::reverse),
    }
}

/// `a == b`.
pub(crate) fn py_eq(a: &Py, b: &Py) -> bool {
    if let (Some(x), Some(y)) = (num_of(a), num_of(b)) {
        return cmp_num(x, y) == Some(Ordering::Equal);
    }
    if (matches!(a, Py::Complex(..)) || matches!(b, Py::Complex(..)))
        && let (Some((a1, b1)), Some((a2, b2))) = (complex_parts(a), complex_parts(b))
    {
        // `complex == int` compares the real part with the integer exactly.
        return match (a, b) {
            (Py::Complex(..), Py::Complex(..)) => a1 == a2 && b1 == b2,
            (Py::Complex(re, im), other) | (other, Py::Complex(re, im)) => {
                *im == 0.0
                    && num_of(other)
                        .is_some_and(|n| cmp_num(NumV::F(*re), n) == Some(Ordering::Equal))
            }
            _ => false,
        };
    }
    match (a, b) {
        (Py::None, Py::None) | (Py::Ellipsis, Py::Ellipsis) => true,
        (Py::Str(x), Py::Str(y)) => x == y,
        (Py::Bytes(x) | Py::ByteArray(x), Py::Bytes(y) | Py::ByteArray(y)) => x == y,
        (Py::List(x), Py::List(y)) => {
            if Rc::ptr_eq(x, y) {
                return true;
            }
            let (x, y) = (x.borrow(), y.borrow());
            x.len() == y.len() && x.iter().zip(y.iter()).all(|(p, q)| p.is(q) || py_eq(p, q))
        }
        (Py::Tuple(x), Py::Tuple(y)) => {
            x.len() == y.len() && x.iter().zip(y.iter()).all(|(p, q)| p.is(q) || py_eq(p, q))
        }
        (Py::Dict(x), Py::Dict(y)) => {
            if Rc::ptr_eq(x, y) {
                return true;
            }
            let (x, y) = (x.borrow(), y.borrow());
            x.len() == y.len()
                && x.iter()
                    .all(|(k, (_, v))| y.get(k).is_some_and(|(_, w)| v.is(w) || py_eq(v, w)))
        }
        (Py::Set(x) | Py::FrozenSet(x), Py::Set(y) | Py::FrozenSet(y)) => {
            if Rc::ptr_eq(x, y) {
                return true;
            }
            x.borrow().set_equal(&y.borrow())
        }
        (Py::Range(a1, b1, c1), Py::Range(a2, b2, c2)) => {
            let (l1, l2) = (range_len(*a1, *b1, *c1), range_len(*a2, *b2, *c2));
            l1 == l2 && (l1 == 0 || (a1 == a2 && (l1 == 1 || c1 == c2)))
        }
        (Py::Slice(x), Py::Slice(y)) => py_eq(&x.0, &y.0) && py_eq(&x.1, &y.1) && py_eq(&x.2, &y.2),
        (Py::Temporal(x), Py::Temporal(y)) => x.py_eq(y),
        _ => a.is(b),
    }
}

/// Rich comparison `a < b` family. `Ok(None)` is "unordered" (NaN).
fn py_cmp_opt(a: &Py, b: &Py, sym: &str) -> PyRes<Option<Ordering>> {
    if let (Some(x), Some(y)) = (num_of(a), num_of(b)) {
        return Ok(cmp_num(x, y));
    }
    match (a, b) {
        (Py::Str(x), Py::Str(y)) => Ok(Some(x.as_bytes().cmp(y.as_bytes()))),
        (Py::Bytes(x) | Py::ByteArray(x), Py::Bytes(y) | Py::ByteArray(y)) => Ok(Some(x.cmp(y))),
        (Py::List(x), Py::List(y)) => {
            let (x, y) = (x.borrow().clone(), y.borrow().clone());
            seq_cmp(&x, &y, sym)
        }
        (Py::Tuple(x), Py::Tuple(y)) => seq_cmp(x, y, sym),
        (Py::Temporal(x), Py::Temporal(y)) if x.py_cmp(y).is_some() => Ok(x.py_cmp(y)),
        _ => type_err(format!(
            "'{sym}' not supported between instances of '{}' and '{}'",
            a.type_name(),
            b.type_name()
        )),
    }
}

fn seq_cmp(x: &[Py], y: &[Py], sym: &str) -> PyRes<Option<Ordering>> {
    for (p, q) in x.iter().zip(y.iter()) {
        if !(p.is(q) || py_eq(p, q)) {
            return py_cmp_opt(p, q, sym);
        }
    }
    Ok(Some(x.len().cmp(&y.len())))
}

fn set_cmp(x: &PySet, y: &PySet) -> Option<Ordering> {
    let sub = x.is_subset(y);
    let sup = y.is_subset(x);
    match (sub, sup) {
        (true, true) => Some(Ordering::Equal),
        (true, false) => Some(Ordering::Less),
        (false, true) => Some(Ordering::Greater),
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rel {
    Lt,
    Le,
    Gt,
    Ge,
}

pub(crate) fn py_rel(a: &Py, b: &Py, rel: Rel) -> PyRes<bool> {
    let sym = match rel {
        Rel::Lt => "<",
        Rel::Le => "<=",
        Rel::Gt => ">",
        Rel::Ge => ">=",
    };
    let ord = if let (Py::Set(x) | Py::FrozenSet(x), Py::Set(y) | Py::FrozenSet(y)) = (a, b) {
        set_cmp(&x.borrow(), &y.borrow())
    } else {
        py_cmp_opt(a, b, sym)?
    };
    Ok(match ord {
        None => false,
        Some(o) => match rel {
            Rel::Lt => o == Ordering::Less,
            Rel::Le => o != Ordering::Greater,
            Rel::Gt => o == Ordering::Greater,
            Rel::Ge => o != Ordering::Less,
        },
    })
}

// --- repr and str -------------------------------------------------------------

pub(crate) fn repr(v: &Py) -> String {
    let mut out = String::new();
    let mut seen = Vec::new();
    write_repr(v, &mut out, &mut seen, true);
    out
}

/// Raise the `ValueError` CPython gives when `str`/`repr` of `v` meets an
/// integer with more than 4300 digits.
pub(crate) fn check_str_digits(v: &Py) -> PyRes<()> {
    fn walk(v: &Py, depth: usize) -> PyRes<()> {
        if depth > 100 {
            return Ok(());
        }
        match v {
            Py::BigInt(n) => pynum::big_to_string(n)
                .map(drop)
                .map_err(super::ops::num_err),
            Py::List(l) => l.borrow().iter().try_for_each(|x| walk(x, depth + 1)),
            Py::Tuple(t) => t.iter().try_for_each(|x| walk(x, depth + 1)),
            Py::Set(s) | Py::FrozenSet(s) => s.borrow().iter().try_for_each(|x| walk(x, depth + 1)),
            Py::Dict(d) => d
                .borrow()
                .values()
                .try_for_each(|(k, x)| walk(k, depth + 1).and_then(|()| walk(x, depth + 1))),
            Py::Obj(o) => o.borrow().values().try_for_each(|x| walk(x, depth + 1)),
            _ => Ok(()),
        }
    }
    walk(v, 0)
}

/// [`to_str`], raising where Python's `str()` would.
pub(crate) fn to_str_checked(v: &Py) -> PyRes<String> {
    check_str_digits(v)?;
    Ok(to_str(v))
}

/// [`repr`], raising where Python's `repr()` would.
/// `ascii()` of a repr: its non-ASCII characters escaped as `\\x`, `\\u` or `\\U`.
pub(crate) fn ascii_escape(r: &str) -> String {
    let mut out = String::new();
    for c in r.chars() {
        if c.is_ascii() {
            out.push(c);
        } else if (c as u32) < 0x100 {
            out.push_str(&format!("\\x{:02x}", c as u32));
        } else if (c as u32) < 0x10000 {
            out.push_str(&format!("\\u{:04x}", c as u32));
        } else {
            out.push_str(&format!("\\U{:08x}", c as u32));
        }
    }
    out
}

pub(crate) fn repr_checked(v: &Py) -> PyRes<String> {
    check_str_digits(v)?;
    Ok(repr(v))
}

pub(crate) fn to_str(v: &Py) -> String {
    match v {
        Py::Str(s) => s.to_string(),
        Py::Exc(e) => e.message(),
        Py::Temporal(t) => t.to_string(),
        Py::Obj(o) => {
            // DynObj.__str__: str(vars(self))
            let mut out = String::new();
            let mut seen = Vec::new();
            write_map(&o.borrow(), &mut out, &mut seen);
            out
        }
        // `ProxyObject.__str__`; a nested object's address is written as its
        // identity, as a `DynObj`'s is above.
        Py::Proxy(p) => p.borrow().python_str_lossy(),
        Py::Opaque(o) => o.str_lossy(),
        other => repr(other),
    }
}

fn write_map(m: &IndexMap<String, Py>, out: &mut String, seen: &mut Vec<usize>) {
    out.push('{');
    for (i, (k, v)) in m.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        out.push_str(&py_repr_str(k));
        out.push_str(": ");
        write_repr(v, out, seen, true);
    }
    out.push('}');
}

pub(crate) fn bytes_repr(b: &[u8]) -> String {
    let quote = if b.contains(&b'\'') && !b.contains(&b'"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::from("b");
    out.push(quote);
    for &c in b {
        match c {
            b'\\' => out.push_str("\\\\"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            c if c as char == quote => {
                out.push('\\');
                out.push(c as char);
            }
            0x20..=0x7e => out.push(c as char),
            c => out.push_str(&format!("\\x{c:02x}")),
        }
    }
    out.push(quote);
    out
}

fn write_repr(v: &Py, out: &mut String, seen: &mut Vec<usize>, _top: bool) {
    match v {
        Py::None => out.push_str("None"),
        Py::Bool(true) => out.push_str("True"),
        Py::Bool(false) => out.push_str("False"),
        Py::Int(i) => out.push_str(&i.to_string()),
        // Past the 4300-digit limit `repr` raises (see `check_str_digits`); this
        // linear-time spelling only serves messages.
        Py::BigInt(n) if n.magnitude().bits() > 14_400 => out.push_str(&format!("{:#x}", &**n)),
        Py::BigInt(n) => out.push_str(&n.to_string()),
        Py::Float(f) => out.push_str(&py_float_repr(*f)),
        Py::Complex(r, i) => out.push_str(&complex_repr(*r, *i)),
        Py::Str(s) => out.push_str(&py_repr_str(s)),
        Py::Bytes(b) => out.push_str(&bytes_repr(b)),
        Py::ByteArray(b) => {
            out.push_str("bytearray(");
            out.push_str(&bytes_repr(b));
            out.push(')');
        }
        Py::List(l) => {
            let id = v.addr();
            if seen.contains(&id) {
                out.push_str("[...]");
                return;
            }
            seen.push(id);
            out.push('[');
            for (i, x) in l.borrow().iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_repr(x, out, seen, false);
            }
            out.push(']');
            seen.pop();
        }
        Py::Tuple(t) => {
            out.push('(');
            for (i, x) in t.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_repr(x, out, seen, false);
            }
            if t.len() == 1 {
                out.push(',');
            }
            out.push(')');
        }
        Py::Dict(d) => {
            let id = v.addr();
            if seen.contains(&id) {
                out.push_str("{...}");
                return;
            }
            seen.push(id);
            out.push('{');
            for (i, (k, val)) in d.borrow().values().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_repr(k, out, seen, false);
                out.push_str(": ");
                write_repr(val, out, seen, false);
            }
            out.push('}');
            seen.pop();
        }
        Py::Set(s) | Py::FrozenSet(s) => {
            let frozen = matches!(v, Py::FrozenSet(_));
            let s = s.borrow();
            if s.is_empty() {
                out.push_str(if frozen { "frozenset()" } else { "set()" });
                return;
            }
            out.push_str(if frozen { "frozenset({" } else { "{" });
            for (i, x) in s.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_repr(x, out, seen, false);
            }
            out.push_str(if frozen { "})" } else { "}" });
        }
        Py::Range(a, b, c) => {
            if *c == 1 {
                out.push_str(&format!("range({a}, {b})"));
            } else {
                out.push_str(&format!("range({a}, {b}, {c})"));
            }
        }
        Py::Slice(s) => {
            out.push_str("slice(");
            write_repr(&s.0, out, seen, false);
            out.push_str(", ");
            write_repr(&s.1, out, seen, false);
            out.push_str(", ");
            write_repr(&s.2, out, seen, false);
            out.push(')');
        }
        Py::Iter(it) => out.push_str(&format!(
            "<{} object at 0x{:x}>",
            it.borrow().kind,
            v.addr()
        )),
        Py::Obj(_) => out.push_str(&format!(
            "<linkml_map.utils.dynamic_object.DynObj object at 0x{:x}>",
            v.addr()
        )),
        Py::Proxy(_) => out.push_str(&format!(
            "<linkml_runtime.index.object_index.ProxyObject object at 0x{:x}>",
            v.addr()
        )),
        Py::Builtin(n) => out.push_str(&format!("<built-in function {n}>")),
        Py::Type(n) => out.push_str(&format!("<class '{n}'>")),
        Py::Method(m) => out.push_str(&format!(
            "<built-in method {} of {} object at 0x{:x}>",
            m.1,
            m.0.type_name(),
            m.0.addr()
        )),
        Py::Proc(p) => {
            let mut sig = p.argnames.join(", ");
            if p.def.params.vararg.is_some() {
                sig.push('*');
                sig.push_str(p.def.params.vararg.as_deref().unwrap_or(""));
            }
            if !p.kwargs.is_empty() {
                if !sig.is_empty() {
                    sig.push_str(", ");
                }
                let kw: Vec<String> = p
                    .kwargs
                    .iter()
                    .map(|(k, d)| format!("{k}={}", repr(d)))
                    .collect();
                sig.push_str(&kw.join(", "));
                if let Some(kw) = &p.def.params.kwarg {
                    sig.push_str(&format!(", **{kw}"));
                }
            }
            out.push_str(&format!("<Procedure {}({sig})>", p.name));
        }
        Py::Exc(e) => {
            out.push_str(e.class);
            out.push('(');
            for (i, a) in e.args.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_repr(a, out, seen, false);
            }
            out.push(')');
        }
        Py::Ast(k) => out.push_str(&format!("<ast.{k} object at 0x{:x}>", v.addr())),
        Py::Ellipsis => out.push_str("Ellipsis"),
        Py::Temporal(t) => out.push_str(&t.repr()),
        Py::Opaque(o) => out.push_str(&o.repr_lossy()),
    }
}

// --- conversion from and to the engine's Value ------------------------------

/// A binding value as Python data. A map becomes a `DynObj`, as the engine's
/// `dynamic_object` builds from the source row.
pub(crate) fn from_value(v: &Value) -> Py {
    match v {
        Value::Null => Py::None,
        Value::Bool(b) => Py::Bool(*b),
        Value::Int(i) => Py::Int(*i),
        Value::BigInt(n) => Py::BigInt(Rc::new((**n).clone())),
        Value::Float(f) => Py::Float(*f),
        Value::Complex(z) => Py::Complex(z.re, z.im),
        Value::Str(s) => Py::str(s.as_str()),
        Value::List(l) => Py::list(l.iter().map(from_value).collect()),
        Value::Map(m) => Py::Obj(rf(m
            .iter()
            .map(|(k, v)| (k.clone(), from_value(v)))
            .collect())),
        Value::Decimal(d) => Py::str(d.to_string()),
        Value::Temporal(t) => Py::Temporal(*t),
        Value::Tuple(items) => Py::tuple(items.iter().map(from_value).collect()),
        Value::Set(s) => Py::Set(rf(s.map_items(from_value))),
        Value::Dict(d) => plain_dict(d.iter().map(|(k, v)| (from_value(k), from_value(v)))),
        Value::Proxy(p) => Py::Proxy(rf((**p).clone())),
        // PARITY: `bytes` is data asteval computes with; any other object is
        // handed over as itself (its identity kept, its operations not ported).
        Value::Opaque(o) => match o.as_bytes() {
            Some(b) => Py::Bytes(b.into()),
            None => Py::Opaque(o.clone()),
        },
    }
}

/// A plain `dict` from key/value pairs; an unhashable key (impossible from a
/// [`Value`]) is dropped.
fn plain_dict(pairs: impl Iterator<Item = (Py, Py)>) -> Py {
    let mut d = PyDict::new();
    for (k, v) in pairs {
        if let Ok(h) = hkey(&k) {
            dict_set(&mut d, h, k, v);
        }
    }
    Py::Dict(rf(d))
}

/// `target`'s final value as an engine [`Value`]: a tuple, set or dict stays
/// one (a dict whose keys are all strings becomes a record map), any other
/// object becomes a [`Value::Opaque`].
pub(crate) fn to_value(v: &Py, depth: usize) -> Value {
    to_value_in(v, depth, &mut Objects::default())
}

/// The engine objects one conversion has made: one per Python object, so an
/// object met twice is the same [`PyObject`] (a YAML alias), as upstream.
#[derive(Default)]
pub(crate) struct Objects {
    ids: std::collections::HashMap<usize, u64>,
    /// The row's `slot` function, as the engine made it (see
    /// [`crate::value::PyObject`]); a fresh one when the engine has none.
    pub(crate) slot: Option<Arc<PyObject>>,
}

impl Objects {
    /// A conversion whose `slot` function is `slot`.
    pub(crate) fn with_slot(slot: Option<Arc<PyObject>>) -> Self {
        Self {
            ids: std::collections::HashMap::new(),
            slot,
        }
    }

    /// The identity of the object at `addr`.
    fn id(&mut self, addr: usize) -> u64 {
        *self.ids.entry(addr).or_insert_with(fresh_id)
    }
}

/// [`to_value`] within one conversion.
pub(crate) fn to_value_in(v: &Py, depth: usize, objs: &mut Objects) -> Value {
    if depth > 200 {
        return Value::Null;
    }
    match v {
        Py::None => Value::Null,
        Py::Bool(b) => Value::Bool(*b),
        Py::Int(i) => Value::Int(*i),
        Py::BigInt(n) => Value::from_bigint((**n).clone()),
        Py::Float(f) => Value::Float(*f),
        Py::Complex(r, i) => Value::from_complex(crate::pynum::complex::Complex64::new(*r, *i)),
        Py::Str(s) => Value::Str(s.to_string()),
        Py::Temporal(t) => Value::Temporal(*t),
        Py::List(l) => Value::List(
            l.borrow()
                .iter()
                .map(|x| to_value_in(x, depth + 1, objs))
                .collect(),
        ),
        Py::Tuple(t) => Value::Tuple(t.iter().map(|x| to_value_in(x, depth + 1, objs)).collect()),
        Py::Set(s) => {
            // `map_items` takes an `Fn`.
            let objs = RefCell::new(objs);
            crate::value::set_value(
                s.borrow()
                    .map_items(|x| to_value_in(x, depth + 1, &mut objs.borrow_mut())),
            )
        }
        Py::Dict(d) => {
            let d = d.borrow();
            if d.values().all(|(k, _)| matches!(k, Py::Str(_))) {
                Value::Map(
                    d.values()
                        .map(|(k, v)| (to_str(k), to_value_in(v, depth + 1, objs)))
                        .collect(),
                )
            } else {
                crate::value::dict_value(
                    d.values()
                        .map(|(k, v)| {
                            (
                                to_value_in(k, depth + 1, objs),
                                to_value_in(v, depth + 1, objs),
                            )
                        })
                        .filter(|(k, _)| k.py_key().is_ok())
                        .collect(),
                )
            }
        }
        Py::Obj(o) => Value::Map(
            o.borrow()
                .iter()
                .map(|(k, v)| (k.clone(), to_value_in(v, depth + 1, objs)))
                .collect(),
        ),
        Py::Proxy(p) => Value::Proxy(Box::new(p.borrow().clone())),
        Py::Opaque(o) => Value::Opaque(o.clone()),
        other => Value::Opaque(object(other, depth, objs)),
    }
}

/// The module `asteval` takes a built-in function from: its `math` names
/// shadow the builtins (`pow` is `math.pow`).
fn builtin_module(name: &str) -> &'static str {
    const MATH: &[&str] = &[
        "acos",
        "acosh",
        "asin",
        "asinh",
        "atan",
        "atan2",
        "atanh",
        "ceil",
        "copysign",
        "cos",
        "cosh",
        "degrees",
        "exp",
        "fabs",
        "factorial",
        "floor",
        "fmod",
        "frexp",
        "fsum",
        "hypot",
        "isinf",
        "isnan",
        "ldexp",
        "log",
        "log10",
        "log1p",
        "modf",
        "pow",
        "radians",
        "sin",
        "sinh",
        "sqrt",
        "tan",
        "tanh",
        "trunc",
    ];
    if MATH.contains(&name) {
        "math"
    } else {
        "builtins"
    }
}

/// `pickle`'s refusal of an object holding the interpreter's output stream
/// (a `Procedure`, `print`): what PyYAML's `represent_object` raises.
fn unpicklable_stream() -> Form {
    Form::Refused {
        class: "TypeError",
        message: "cannot pickle 'TextIOWrapper' instances".to_owned(),
    }
}

/// A function `<function name at 0x…>` of `module`.
fn function(name: &str, module: &str) -> Arc<PyObject> {
    PyObject::named(
        singleton_id("asteval", name),
        "function",
        Repr::Addressed {
            before: format!("<function {name} at "),
            after: ">".to_owned(),
        },
        format!("{module}.{name}"),
    )
}

/// The engine object for a Python object with no data form.
fn object(v: &Py, depth: usize, objs: &mut Objects) -> Arc<PyObject> {
    match v {
        Py::Builtin("slot") => objs
            .slot
            .get_or_insert_with(crate::expr::eval::slot_function)
            .clone(),
        Py::Builtin("type") => function("_type", "asteval.astutils"),
        Py::Builtin("open") => function("_open", "asteval.astutils"),
        Py::Builtin("uuid5") => function("_uuid5", "linkml_map.utils.eval_utils"),
        // `Interpreter._printer`, bound to the interpreter.
        Py::Builtin("print") => PyObject::other(
            singleton_id("asteval", "print"),
            "method",
            Repr::Addressed {
                before:
                    "<bound method Interpreter._printer of <asteval.asteval.Interpreter object at "
                        .to_owned(),
                after: ">>".to_owned(),
            },
            None,
            true,
            unpicklable_stream(),
        ),
        Py::Builtin(name) => PyObject::named(
            singleton_id("builtin", name),
            "builtin_function_or_method",
            Repr::Exact(format!("<built-in function {name}>")),
            format!("{}.{name}", builtin_module(name)),
        ),
        Py::Type(name) => PyObject::builtin_class(name),
        Py::Method(m) => {
            let id = objs.id(Rc::as_ptr(m) as *const u8 as usize);
            let receiver = to_value_in(&m.0, depth + 1, objs);
            PyObject::method_with_id(id, m.1, receiver, &m.0.type_name())
        }
        Py::Proc(p) => PyObject::other(
            objs.id(Rc::as_ptr(p) as *const u8 as usize),
            "Procedure",
            Repr::Exact(repr(v)),
            None,
            true,
            unpicklable_stream(),
        ),
        // `BaseException.__reduce__`: `(type(self), self.args)`.
        Py::Exc(e) => PyObject::other(
            objs.id(Rc::as_ptr(e) as *const u8 as usize),
            e.class,
            Repr::Exact(repr(v)),
            Some(to_str(v)),
            true,
            Form::Apply {
                function: format!("builtins.{}", e.class),
                args: e
                    .args
                    .iter()
                    .map(|a| to_value_in(a, depth + 1, objs))
                    .collect(),
            },
        ),
        Py::Iter(it) => {
            let id = objs.id(Rc::as_ptr(it) as *const u8 as usize);
            let it = it.borrow();
            match it.kind {
                // A dict view: `dict_keys([1, 2])`; pickling refuses it.
                kind @ ("dict_keys" | "dict_values" | "dict_items") => {
                    let items = Py::list(it.items.iter().cloned().collect());
                    PyObject::other(
                        id,
                        kind,
                        Repr::Exact(format!("{kind}({})", repr(&items))),
                        None,
                        !it.items.is_empty(),
                        Form::Refused {
                            class: "TypeError",
                            message: format!("cannot pickle '{kind}' object"),
                        },
                    )
                }
                // PARITY: an iterator reduces to its source and position
                // (`map(f, iter([1, 2]))`), which the materialised iterator here
                // no longer has.
                kind => PyObject::other(
                    id,
                    kind,
                    Repr::Addressed {
                        before: format!("<{kind} object at "),
                        after: ">".to_owned(),
                    },
                    None,
                    true,
                    Form::Unported,
                ),
            }
        }
        // PARITY: a `range` is a value here; two names for one `range` object
        // are two objects (no YAML alias).
        Py::Range(a, b, c) => PyObject::range(fresh_id(), *a, *b, *c),
        Py::Slice(s) => PyObject::other(
            objs.id(Rc::as_ptr(s) as *const u8 as usize),
            "slice",
            Repr::Exact(repr(v)),
            None,
            true,
            Form::Apply {
                function: "builtins.slice".to_owned(),
                args: vec![
                    to_value_in(&s.0, depth + 1, objs),
                    to_value_in(&s.1, depth + 1, objs),
                    to_value_in(&s.2, depth + 1, objs),
                ],
            },
        ),
        Py::Bytes(b) => PyObject::bytes(b),
        // `bytearray.__reduce_ex__(2)` is `(bytearray, (latin-1 text, 'latin-1'))`, or
        // `(bytearray, ())` when empty; `frozenset.__reduce_ex__(2)` is
        // `(frozenset, (list of elements,))`. PyYAML writes either as `!!python/object/apply`.
        Py::ByteArray(b) => {
            let args = if b.is_empty() {
                Vec::new()
            } else {
                vec![
                    Value::Str(b.iter().map(|&c| char::from(c)).collect()),
                    Value::Str("latin-1".to_owned()),
                ]
            };
            PyObject::other(
                fresh_id(),
                "bytearray",
                Repr::Exact(repr(v)),
                Some(to_str(v)),
                v.truthy(),
                Form::Apply {
                    function: "builtins.bytearray".to_owned(),
                    args,
                },
            )
        }
        Py::FrozenSet(s) => {
            let objs = RefCell::new(objs);
            let elements = s
                .borrow()
                .map_items(|x| to_value_in(x, depth + 1, &mut objs.borrow_mut()))
                .to_vec();
            PyObject::other(
                fresh_id(),
                "frozenset",
                Repr::Exact(repr(v)),
                Some(to_str(v)),
                v.truthy(),
                Form::Apply {
                    function: "builtins.frozenset".to_owned(),
                    args: vec![Value::List(elements)],
                },
            )
        }
        Py::Ellipsis => PyObject::ellipsis(),
        Py::Ast(kind) => PyObject::other(
            fresh_id(),
            kind,
            Repr::Addressed {
                before: format!("<ast.{kind} object at "),
                after: ">".to_owned(),
            },
            None,
            true,
            Form::Unported,
        ),
        Py::Opaque(o) => o.clone(),
        // Data, converted by `to_value_in`.
        Py::None
        | Py::Bool(_)
        | Py::Int(_)
        | Py::BigInt(_)
        | Py::Float(_)
        | Py::Complex(..)
        | Py::Str(_)
        | Py::List(_)
        | Py::Tuple(_)
        | Py::Dict(_)
        | Py::Set(_)
        | Py::Obj(_)
        | Py::Proxy(_)
        | Py::Temporal(_) => PyObject::other(
            fresh_id(),
            "object",
            Repr::Exact(repr(v)),
            None,
            v.truthy(),
            Form::Unported,
        ),
    }
}

/// An engine value as plain Python data (maps become dicts).
pub(crate) fn plain_from_value(v: &crate::value::Value) -> Py {
    match v {
        Value::Tuple(l) => Py::tuple(l.iter().map(plain_from_value).collect()),
        Value::Set(s) => Py::Set(rf(s.map_items(plain_from_value))),
        Value::Dict(d) => plain_dict(
            d.iter()
                .map(|(k, v)| (plain_from_value(k), plain_from_value(v))),
        ),
        Value::Map(m) => {
            let mut d = PyDict::new();
            for (k, x) in m {
                d.insert(
                    HKey::Str(k.as_str().into()),
                    (Py::str(k.as_str()), plain_from_value(x)),
                );
            }
            Py::Dict(rf(d))
        }
        Value::List(l) => Py::list(l.iter().map(plain_from_value).collect()),
        other => from_value(other),
    }
}

/// `d[key] = val`: an existing key keeps its original object (`d[1.0] = x` on
/// `{1: y}` leaves the key `1`).
pub(crate) fn dict_set(d: &mut PyDict, h: HKey, key: Py, val: Py) {
    match d.get_mut(&h) {
        Some(entry) => entry.1 = val,
        None => {
            d.insert(h, (key, val));
        }
    }
}

/// `s.add(x)`: an equal element already present stays.
pub(crate) fn set_add(s: &mut PySet, v: Py) -> PyRes<()> {
    s.add(v).map(|_| ()).map_err(|m| exc("TypeError", m))
}

/// `math.frexp`: mantissa in `[0.5, 1)` and the binary exponent.
pub(crate) fn frexp(x: f64) -> (f64, i32) {
    if x == 0.0 || !x.is_finite() {
        return (x, 0);
    }
    let bits = x.to_bits();
    let exp = ((bits >> 52) & 0x7ff) as i32;
    if exp == 0 {
        let (m, e) = frexp(x * 2f64.powi(54));
        return (m, e - 54);
    }
    let m = f64::from_bits((bits & !(0x7ffu64 << 52)) | (1022u64 << 52));
    (m, exp - 1022)
}

/// A number as `(real, imag)` (an integer beyond the float range is `inf`; a
/// caller that raises the `OverflowError` checks first).
pub(crate) fn complex_parts(v: &Py) -> Option<(f64, f64)> {
    match v {
        Py::Complex(r, i) => Some((*r, *i)),
        Py::Int(i) => Some((*i as f64, 0.0)),
        Py::BigInt(n) => Some((
            pynum::big_to_f64(n).unwrap_or(if n.sign() == num_bigint::Sign::Minus {
                f64::NEG_INFINITY
            } else {
                f64::INFINITY
            }),
            0.0,
        )),
        Py::Bool(b) => Some((*b as i64 as f64, 0.0)),
        Py::Float(f) => Some((*f, 0.0)),
        _ => None,
    }
}

/// `repr(complex)`.
pub(crate) fn complex_repr(r: f64, i: f64) -> String {
    pynum::complex::repr(pynum::complex::Complex64::new(r, i))
}
