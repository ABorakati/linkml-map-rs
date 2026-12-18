//! The values the generated parser's actions pass around: what `void *`
//! points to in `Parser/parser.c` (tokens, `ast` nodes, `asdl_seq`s, the
//! helper structs of `Parser/pegen.h`, `ast` enumerations and constants).
//!
//! Only what a later error check can look at is kept: node classes, their
//! fields and source locations, and the kind of each constant.

use std::rc::Rc;

use super::runtime::{ErrKind, Parser, PyErr};

/// `NULL` or a value.
pub(crate) type V = Option<Val>;

/// One value of the parser.
#[derive(Clone, Debug)]
pub(crate) enum Val {
    /// A `Token *`: its index in the parser's token array.
    Tok(usize),
    /// An `ast` node or helper struct.
    Node(Rc<Node>),
    /// An `asdl_seq *` (whose elements may be `NULL`).
    Seq(Rc<Vec<V>>),
    /// An `int`.
    Int(i64),
    /// A member of an `ast` enumeration (`Load`, `Add`, `In`, ...), a node
    /// class (`Tuple_kind`) or a `TARGETS_TYPE`.
    Enum(&'static str),
    /// A `char *` or identifier.
    Str(Rc<str>),
    /// A constant (`PyObject *` of a `Constant` node).
    Const(Rc<Const>),
}

/// The `PyObject *` value of a `Constant`, as far as the parser looks at it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Const {
    None,
    True,
    False,
    Ellipsis,
    Int,
    Float,
    Complex,
    Str(String),
    Bytes,
}

/// A source range (`lineno`, `col_offset`, `end_lineno`, `end_col_offset`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Loc {
    pub lineno: i32,
    pub col_offset: i32,
    pub end_lineno: i32,
    pub end_col_offset: i32,
}

/// The location of nodes without attributes (`comprehension`, ...).
pub(crate) const NO_LOC: Loc = Loc {
    lineno: 0,
    col_offset: 0,
    end_lineno: 0,
    end_col_offset: 0,
};

/// An `ast` node (`kind` is its class) or helper struct; fields are in
/// constructor order (see `parser::FIELDS`).
#[derive(Debug)]
pub(crate) struct Node {
    pub kind: &'static str,
    pub loc: Loc,
    pub f: Vec<V>,
}

/// `_PyAST_<kind>(fields..., loc)`: a `NULL` required field raises
/// `ValueError` (`Python/Python-ast.c`).
pub(crate) fn mk(p: &mut Parser, kind: &'static str, f: Vec<V>, loc: Loc) -> V {
    for &(i, name) in super::parser::required_fields(kind) {
        if f[i].is_none() {
            p.err = Some(PyErr {
                kind: ErrKind::Value,
                msg: format!("field '{name}' is required for {kind}"),
                lineno: None,
            });
            return None;
        }
    }
    Some(Val::Node(Rc::new(Node { kind, loc, f })))
}

pub(crate) fn int(i: i64) -> V {
    Some(Val::Int(i))
}

pub(crate) fn s(text: &str) -> V {
    Some(Val::Str(Rc::from(text)))
}

pub(crate) fn en(name: &'static str) -> V {
    Some(Val::Enum(name))
}

pub(crate) fn cnst(c: Const) -> V {
    Some(Val::Const(Rc::new(c)))
}

pub(crate) fn seq(items: Vec<V>) -> V {
    Some(Val::Seq(Rc::new(items)))
}

/// A C truth test: `NULL` and `0` are false.
pub(crate) fn truthy(v: &V) -> bool {
    !matches!(v, None | Some(Val::Int(0)))
}

/// C `==` on the integers and enumerations actions compare.
pub(crate) fn eq(a: &V, b: &V) -> V {
    let r = match (a, b) {
        (Some(Val::Int(x)), Some(Val::Int(y))) => x == y,
        (Some(Val::Enum(x)), Some(Val::Enum(y))) => x == y,
        (None, None) => true,
        _ => false,
    };
    int(i64::from(r))
}

/// C `-` on integers.
pub(crate) fn sub(a: &V, b: &V) -> V {
    match (a, b) {
        (Some(Val::Int(x)), Some(Val::Int(y))) => int(x - y),
        _ => None,
    }
}

impl Val {
    pub(crate) fn node(&self) -> Option<&Node> {
        match self {
            Val::Node(n) => Some(n),
            _ => None,
        }
    }
}

/// The node of a value, if it is one.
pub(crate) fn node(v: &V) -> Option<&Node> {
    v.as_ref().and_then(Val::node)
}

/// The elements of a sequence (`NULL` is empty, as `asdl_seq_LEN(NULL)`).
pub(crate) fn items(v: &V) -> &[V] {
    match v {
        Some(Val::Seq(s)) => s,
        _ => &[],
    }
}

/// `x->v.<kind>.<field>` (`field` is the index of the field in `kind`).
pub(crate) fn fld(v: &V, kind: &str, field: usize) -> V {
    match node(v) {
        Some(n) => {
            debug_assert_eq!(n.kind, kind, "field of {kind} read from a {}", n.kind);
            n.f.get(field).cloned().flatten()
        }
        None => None,
    }
}

/// `e->kind` (an `AugOperator`'s `kind` is its operator).
pub(crate) fn kind_of(v: &V) -> V {
    match node(v) {
        Some(n) if n.kind == "AugOperator" => n.f[0].clone(),
        Some(n) => en(n.kind),
        None => None,
    }
}

pub(crate) fn seq_len(v: &V) -> V {
    int(items(v).len() as i64)
}

pub(crate) fn seq_get(v: &V, i: &V) -> V {
    match i {
        Some(Val::Int(i)) => items(v).get(*i as usize).cloned().flatten(),
        _ => None,
    }
}

pub(crate) fn seq_first_item(v: &V) -> V {
    items(v).first().cloned().flatten()
}

pub(crate) fn seq_last_item(v: &V) -> V {
    items(v).last().cloned().flatten()
}

/// The constant of a `Constant` node.
pub(crate) fn constant(v: &V) -> Option<&Const> {
    match node(v) {
        Some(n) if n.kind == "Constant" => match &n.f[0] {
            Some(Val::Const(c)) => Some(c),
            _ => None,
        },
        _ => None,
    }
}

/// The text of an identifier or string value.
pub(crate) fn text(v: &V) -> &str {
    match v {
        Some(Val::Str(s)) => s,
        _ => "",
    }
}
