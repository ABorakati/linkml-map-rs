//! The helpers the grammar actions call: a port of `Parser/action_helpers.c`
//! and of the `pegen.h` macros (`CHECK`, `RAISE_*`, `EXTRA`, ...), over the
//! values of [`super::ast`].
//!
//! Each helper returns what its C counterpart returns (`NULL` is `None`)
//! and raises the same exceptions; the parts of the tree no error check can
//! look at are not built.

use std::rc::Rc;

use super::ast::{
    Const, Loc, NO_LOC, V, Val, cnst, constant, en, fld, int, items, mk, node, s, seq,
    seq_last_item, text, truthy,
};
use super::parser::{DOT, ELLIPSIS, FSTRING_END, FSTRING_MIDDLE};
pub(crate) use super::runtime::ErrKind;
use super::runtime::{Parser, PyErr};
use super::strings::{
    DecodeError, Decoded, InvalidEscape, decode_string_noting, parse_string_noting,
};

// ── Values of tokens and nodes ────────────────────────────────────────────

/// `p->tokens[i]->level`.
pub(crate) fn tok_level(p: &mut Parser, i: &V) -> V {
    match i {
        Some(Val::Int(i)) if *i >= 0 => int(i64::from(p.tokens[*i as usize].level)),
        _ => None,
    }
}

/// `PyBytes_AS_STRING(t->bytes)`.
pub(crate) fn tok_bytes(p: &mut Parser, t: &V) -> V {
    match t {
        Some(Val::Tok(i)) => {
            let text = String::from_utf8_lossy(p.bytes(*i)).into_owned();
            Some(Val::Str(Rc::from(text)))
        }
        _ => None,
    }
}

/// The location of a token or node (`a->lineno`, ...).
pub(crate) fn loc_of(p: &mut Parser, v: &V) -> Loc {
    match v {
        Some(Val::Tok(i)) => p.tokens[*i].loc(),
        Some(Val::Node(n)) => n.loc,
        _ => Loc::default(),
    }
}

/// `t->metadata` of a token.
fn tok_metadata(p: &Parser, t: &V) -> V {
    match t {
        Some(Val::Tok(i)) => p.tokens[*i].metadata.clone().map(Val::Str),
        _ => None,
    }
}

/// `EXTRA_EXPR(head, tail)`.
fn extra_expr(head: &V, tail: &V) -> Loc {
    let (h, t) = (node_loc(head), node_loc(tail));
    Loc {
        lineno: h.lineno,
        col_offset: h.col_offset,
        end_lineno: t.end_lineno,
        end_col_offset: t.end_col_offset,
    }
}

fn node_loc(v: &V) -> Loc {
    node(v).map(|n| n.loc).unwrap_or_default()
}

fn kind_is(v: &V, kind: &str) -> bool {
    node(v).is_some_and(|n| n.kind == kind)
}

// ── `pegen.h` macros ──────────────────────────────────────────────────────

/// `CHECK(type, result)`.
pub(crate) fn check(p: &mut Parser, r: V) -> V {
    if r.is_none() {
        p.error_indicator = true;
    }
    r
}

/// `CHECK_NULL_ALLOWED(type, result)`.
pub(crate) fn check_null_allowed(p: &mut Parser, r: V) -> V {
    if r.is_none() && p.err.is_some() {
        p.error_indicator = true;
    }
    r
}

/// `CHECK_VERSION(type, version, msg, node)`: `ast.parse` parses for the
/// running version (3.12), so every check passes.
pub(crate) fn check_version(_p: &mut Parser, r: V) -> V {
    r
}

/// `PyUnicode_FromFormat` for the directives the grammar's messages use.
fn c_format(msg: &str, args: &[V]) -> String {
    let mut out = String::new();
    let mut args = args.iter();
    let mut chars = msg.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('%') => out.push('%'),
            Some('s' | 'U' | 'S') => match args.next() {
                Some(Some(Val::Str(t))) => out.push_str(t),
                _ => out.push_str("(null)"),
            },
            Some('d' | 'i') => {
                if let Some(Some(Val::Int(i))) = args.next() {
                    out.push_str(&i.to_string());
                }
            }
            Some(other) => {
                out.push('%');
                out.push(other);
            }
            None => out.push('%'),
        }
    }
    out
}

/// `RAISE_SYNTAX_ERROR(msg, ...)`, `RAISE_INDENTATION_ERROR` and
/// `RAISE_SYNTAX_ERROR_ON_NEXT_TOKEN`.
pub(crate) fn raise_error(
    p: &mut Parser,
    kind: ErrKind,
    use_mark: bool,
    msg: V,
    args: Vec<V>,
) -> V {
    let msg = c_format(text(&msg), &args);
    p.raise_error(kind, use_mark, msg)
}

/// `RAISE_SYNTAX_ERROR_KNOWN_LOCATION(a, msg, ...)`.
pub(crate) fn raise_known_location(p: &mut Parser, a: V, msg: V, args: Vec<V>) -> V {
    let lineno = loc_of(p, &a).lineno;
    let msg = c_format(text(&msg), &args);
    p.raise_error_known_location(ErrKind::Syntax, lineno, msg)
}

/// `RAISE_SYNTAX_ERROR_KNOWN_RANGE(a, b, msg, ...)`.
pub(crate) fn raise_known_range(p: &mut Parser, a: V, _b: V, msg: V, args: Vec<V>) -> V {
    raise_known_location(p, a, msg, args)
}

/// `RAISE_SYNTAX_ERROR_STARTING_FROM(a, msg, ...)`.
pub(crate) fn raise_starting_from(p: &mut Parser, a: V, msg: V, args: Vec<V>) -> V {
    raise_known_location(p, a, msg, args)
}

/// `RAISE_ERROR_KNOWN_LOCATION(p, errtype, lineno, col, end_lineno,
/// end_col, msg, ...)`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn raise_error_known_location(
    p: &mut Parser,
    kind: ErrKind,
    lineno: V,
    _col_offset: V,
    _end_lineno: V,
    _end_col_offset: V,
    msg: V,
    args: Vec<V>,
) -> V {
    let lineno = match lineno {
        Some(Val::Int(l)) => l as i32,
        _ => 0,
    };
    let msg = c_format(text(&msg), &args);
    p.raise_error_known_location(kind, lineno, msg)
}

/// `_RAISE_SYNTAX_ERROR_INVALID_TARGET(p, type, e)`.
pub(crate) fn raise_invalid_target(p: &mut Parser, targets: V, e: V) -> V {
    let targets = match targets {
        Some(Val::Enum(t)) => t,
        _ => "STAR_TARGETS",
    };
    let invalid = check_null_allowed(p, get_invalid_target(&e, targets));
    invalid.as_ref()?;
    let msg = if matches!(targets, "STAR_TARGETS" | "FOR_TARGETS") {
        "cannot assign to %s"
    } else {
        "cannot delete %s"
    };
    let name = get_expr_name(p, invalid.clone());
    raise_known_location(p, invalid, s(msg), vec![name])
}

/// `_PyPegen_get_invalid_target`.
fn get_invalid_target(e: &V, targets: &str) -> V {
    let n = node(e)?;
    match n.kind {
        "List" | "Tuple" => {
            for other in items(&n.f[0]) {
                let child = get_invalid_target(other, targets);
                if child.is_some() {
                    return child;
                }
            }
            None
        }
        "Starred" => {
            if targets == "DEL_TARGETS" {
                return e.clone();
            }
            get_invalid_target(&n.f[0], targets)
        }
        "Compare" => {
            // This is needed, because the `a in b` in `for a in b` gets
            // parsed as a comparison, and so we need to search the left side
            // of the comparison for invalid targets.
            if targets == "FOR_TARGETS" {
                if matches!(items(&n.f[1]).first(), Some(Some(Val::Enum("In")))) {
                    return get_invalid_target(&n.f[0], targets);
                }
                return None;
            }
            e.clone()
        }
        "Name" | "Subscript" | "Attribute" => None,
        _ => e.clone(),
    }
}

// ── Sequences ─────────────────────────────────────────────────────────────

/// `_PyPegen_dummy_name`: a `Name` node with an empty identifier.
pub(crate) fn dummy_name(_p: &mut Parser) -> V {
    Some(Val::Node(Rc::new(super::ast::Node {
        kind: "Name",
        loc: Loc {
            lineno: 1,
            col_offset: 0,
            end_lineno: 1,
            end_col_offset: 0,
        },
        f: vec![s(""), en("Load")],
    })))
}

pub(crate) fn singleton_seq(_p: &mut Parser, a: V) -> V {
    seq(vec![a])
}

pub(crate) fn seq_insert_in_front(_p: &mut Parser, a: V, sq: V) -> V {
    let mut out = vec![a];
    out.extend(items(&sq).iter().cloned());
    seq(out)
}

pub(crate) fn seq_append_to_end(_p: &mut Parser, sq: V, a: V) -> V {
    let mut out = items(&sq).to_vec();
    out.push(a);
    seq(out)
}

pub(crate) fn seq_flatten(_p: &mut Parser, seqs: V) -> V {
    seq(items(&seqs)
        .iter()
        .flat_map(|inner| items(inner).iter().cloned())
        .collect())
}

pub(crate) fn seq_count_dots(p: &mut Parser, sq: V) -> V {
    let mut n = 0;
    for t in items(&sq) {
        if let Some(Val::Tok(i)) = t {
            match p.tokens[*i].ty {
                ELLIPSIS => n += 3,
                DOT => n += 1,
                _ => {}
            }
        }
    }
    int(n)
}

pub(crate) fn join_sequences(_p: &mut Parser, a: V, b: V) -> V {
    let mut out = items(&a).to_vec();
    out.extend(items(&b).iter().cloned());
    seq(out)
}

/// The `field`s of the helper structs (or nodes) of a sequence.
fn fields_of(sq: &V, field: usize) -> V {
    seq(items(sq)
        .iter()
        .map(|e| node(e).and_then(|n| n.f[field].clone()))
        .collect())
}

pub(crate) fn map_names_to_ids(_p: &mut Parser, sq: V) -> V {
    fields_of(&sq, 0)
}

pub(crate) fn cmpop_expr_pair(p: &mut Parser, cmpop: V, expr: V) -> V {
    mk(p, "CmpopExprPair", vec![cmpop, expr], NO_LOC)
}

pub(crate) fn get_cmpops(_p: &mut Parser, sq: V) -> V {
    fields_of(&sq, 0)
}

pub(crate) fn get_exprs(_p: &mut Parser, sq: V) -> V {
    fields_of(&sq, 1)
}

pub(crate) fn key_value_pair(p: &mut Parser, key: V, value: V) -> V {
    mk(p, "KeyValuePair", vec![key, value], NO_LOC)
}

pub(crate) fn get_keys(_p: &mut Parser, sq: V) -> V {
    fields_of(&sq, 0)
}

pub(crate) fn get_values(_p: &mut Parser, sq: V) -> V {
    fields_of(&sq, 1)
}

pub(crate) fn key_pattern_pair(p: &mut Parser, key: V, pattern: V) -> V {
    mk(p, "KeyPatternPair", vec![key, pattern], NO_LOC)
}

pub(crate) fn get_pattern_keys(_p: &mut Parser, sq: V) -> V {
    fields_of(&sq, 0)
}

pub(crate) fn get_patterns(_p: &mut Parser, sq: V) -> V {
    fields_of(&sq, 1)
}

pub(crate) fn name_default_pair(p: &mut Parser, arg: V, value: V, tc: V) -> V {
    let arg = add_type_comment_to_arg(p, arg, tc);
    mk(p, "NameDefaultPair", vec![arg, value], NO_LOC)
}

pub(crate) fn slash_with_default(p: &mut Parser, plain: V, with_defaults: V) -> V {
    mk(p, "SlashWithDefault", vec![plain, with_defaults], NO_LOC)
}

pub(crate) fn star_etc(p: &mut Parser, vararg: V, kwonly: V, kwarg: V) -> V {
    mk(p, "StarEtc", vec![vararg, kwonly, kwarg], NO_LOC)
}

pub(crate) fn augoperator(p: &mut Parser, kind: V) -> V {
    mk(p, "AugOperator", vec![kind], NO_LOC)
}

pub(crate) fn keyword_or_starred(p: &mut Parser, element: V, is_keyword: V) -> V {
    mk(p, "KeywordOrStarred", vec![element, is_keyword], NO_LOC)
}

/// The elements of a `KeywordOrStarred` sequence that are (or are not)
/// keywords; `NULL` when there are none.
fn keywords_or_starred(sq: &V, keywords: bool) -> V {
    let out: Vec<V> = items(sq)
        .iter()
        .filter_map(node)
        .filter(|k| truthy(&k.f[1]) == keywords)
        .map(|k| k.f[0].clone())
        .collect();
    if out.is_empty() { None } else { seq(out) }
}

pub(crate) fn seq_extract_starred_exprs(_p: &mut Parser, kwargs: V) -> V {
    keywords_or_starred(&kwargs, false)
}

pub(crate) fn seq_delete_starred_exprs(_p: &mut Parser, kwargs: V) -> V {
    keywords_or_starred(&kwargs, true)
}

// ── Node helpers ──────────────────────────────────────────────────────────

/// `_PyPegen_join_names_with_dot`.
pub(crate) fn join_names_with_dot(p: &mut Parser, first: V, second: V) -> V {
    let id = format!(
        "{}.{}",
        text(&fld(&first, "Name", 0)),
        text(&fld(&second, "Name", 0))
    );
    let loc = extra_expr(&first, &second);
    mk(p, "Name", vec![s(&id), en("Load")], loc)
}

pub(crate) fn alias_for_star(p: &mut Parser, loc: Loc) -> V {
    mk(p, "alias", vec![s("*"), None], loc)
}

/// `_PyPegen_set_expr_context`.
pub(crate) fn set_expr_context(p: &mut Parser, e: V, ctx: V) -> V {
    let Some(n) = node(&e) else {
        return e;
    };
    let loc = n.loc;
    match n.kind {
        "Name" => {
            let id = n.f[0].clone();
            mk(p, "Name", vec![id, ctx], loc)
        }
        "Tuple" | "List" => {
            let kind = n.kind;
            let elts = items(&n.f[0]).to_vec();
            // `_set_seq_context`: `NULL` for an empty sequence.
            let elts = if elts.is_empty() {
                None
            } else {
                let mut out = Vec::with_capacity(elts.len());
                for el in elts {
                    out.push(set_expr_context(p, el, ctx.clone()));
                }
                seq(out)
            };
            mk(p, kind, vec![elts, ctx], loc)
        }
        "Subscript" => {
            let (value, slice) = (n.f[0].clone(), n.f[1].clone());
            mk(p, "Subscript", vec![value, slice, ctx], loc)
        }
        "Attribute" => {
            let (value, attr) = (n.f[0].clone(), n.f[1].clone());
            mk(p, "Attribute", vec![value, attr, ctx], loc)
        }
        "Starred" => {
            let value = n.f[0].clone();
            let value = set_expr_context(p, value, ctx.clone());
            mk(p, "Starred", vec![value, ctx], loc)
        }
        _ => e,
    }
}

/// `_PyPegen_make_arguments`.
pub(crate) fn make_arguments(
    p: &mut Parser,
    slash_without_default: V,
    slash_with_default: V,
    plain_names: V,
    names_with_default: V,
    star_etc: V,
) -> V {
    let names = |pairs: &V| fields_of(pairs, 0);
    let defaults = |pairs: &V| fields_of(pairs, 1);
    let swd = node(&slash_with_default).map(|n| (n.f[0].clone(), n.f[1].clone()));
    let posonlyargs = match (&slash_without_default, &swd) {
        (Some(_), _) => slash_without_default.clone(),
        (None, Some((plain, with))) => {
            let mut out = items(plain).to_vec();
            out.extend(items(&names(with)).iter().cloned());
            seq(out)
        }
        _ => seq(vec![]),
    };
    let posargs = match (&plain_names, &names_with_default) {
        (Some(_), Some(_)) => {
            let mut out = items(&plain_names).to_vec();
            out.extend(items(&names(&names_with_default)).iter().cloned());
            seq(out)
        }
        (None, Some(_)) => names(&names_with_default),
        (Some(_), None) => plain_names.clone(),
        (None, None) => seq(vec![]),
    };
    let posdefaults = match (&swd, &names_with_default) {
        (Some((_, with)), Some(_)) => {
            let mut out = items(&defaults(with)).to_vec();
            out.extend(items(&defaults(&names_with_default)).iter().cloned());
            seq(out)
        }
        (None, Some(_)) => defaults(&names_with_default),
        (Some((_, with)), None) => defaults(with),
        (None, None) => seq(vec![]),
    };
    let star = node(&star_etc).map(|n| (n.f[0].clone(), n.f[1].clone(), n.f[2].clone()));
    let (vararg, kwonlyargs, kwdefaults, kwarg) = match star {
        Some((vararg, kwonly, kwarg)) => {
            let (kwonlyargs, kwdefaults) = if kwonly.is_some() {
                (names(&kwonly), defaults(&kwonly))
            } else {
                (seq(vec![]), seq(vec![]))
            };
            (vararg, kwonlyargs, kwdefaults, kwarg)
        }
        None => (None, seq(vec![]), seq(vec![]), None),
    };
    mk(
        p,
        "arguments",
        vec![
            posonlyargs,
            posargs,
            vararg,
            kwonlyargs,
            kwdefaults,
            kwarg,
            posdefaults,
        ],
        NO_LOC,
    )
}

/// `_PyPegen_empty_arguments`.
pub(crate) fn empty_arguments(p: &mut Parser) -> V {
    let e = || seq(vec![]);
    mk(
        p,
        "arguments",
        vec![e(), e(), None, e(), e(), None, e()],
        NO_LOC,
    )
}

/// `_PyPegen_function_def_decorators`.
pub(crate) fn function_def_decorators(p: &mut Parser, decorators: V, def: V) -> V {
    let n = node(&def)?;
    let (kind, loc) = (n.kind, n.loc);
    let mut f = n.f.clone();
    f[3] = decorators;
    mk(p, kind, f, loc)
}

/// `_PyPegen_class_def_decorators`.
pub(crate) fn class_def_decorators(p: &mut Parser, decorators: V, def: V) -> V {
    let n = node(&def)?;
    let loc = n.loc;
    let mut f = n.f.clone();
    f[4] = decorators;
    mk(p, "ClassDef", f, loc)
}

/// Whether a `Constant` holds a `complex`.
fn is_complex(e: &V) -> bool {
    matches!(constant(e), Some(Const::Complex))
}

/// `_PyPegen_ensure_imaginary`.
pub(crate) fn ensure_imaginary(p: &mut Parser, exp: V) -> V {
    if !kind_is(&exp, "Constant") || !is_complex(&exp) {
        raise_known_location(
            p,
            exp,
            s("imaginary number required in complex literal"),
            vec![],
        );
        return None;
    }
    exp
}

/// `_PyPegen_ensure_real`.
pub(crate) fn ensure_real(p: &mut Parser, exp: V) -> V {
    if !kind_is(&exp, "Constant") || is_complex(&exp) {
        raise_known_location(p, exp, s("real number required in complex literal"), vec![]);
        return None;
    }
    exp
}

pub(crate) fn make_module(p: &mut Parser, a: V) -> V {
    mk(p, "Module", vec![a, None], NO_LOC)
}

/// `NEW_TYPE_COMMENT(p, t)`: `ast.parse` asks for no type comments, so the
/// tokenizer never produces one.
pub(crate) fn new_type_comment(_p: &mut Parser, t: V) -> V {
    t.map(|_| Val::Str(Rc::from("")))
}

/// `_PyPegen_add_type_comment_to_arg`.
pub(crate) fn add_type_comment_to_arg(_p: &mut Parser, a: V, _tc: V) -> V {
    a
}

/// `_PyPegen_check_barry_as_flufl`: `!=` is the only spelling without
/// `from __future__ import barry_as_FLUFL` (which `ast.parse` does not
/// see); nonzero is failure.
pub(crate) fn check_barry_as_flufl(p: &mut Parser, t: V) -> V {
    match t {
        Some(Val::Tok(i)) => int(i64::from(p.bytes(i) != b"!=")),
        _ => int(0),
    }
}

/// `_PyPegen_check_legacy_stmt`.
pub(crate) fn check_legacy_stmt(_p: &mut Parser, name: V) -> V {
    if !kind_is(&name, "Name") {
        return int(0);
    }
    int(i64::from(matches!(
        text(&fld(&name, "Name", 0)),
        "print" | "exec"
    )))
}

/// `_PyPegen_check_fstring_conversion`: the conversion character must come
/// right after the `!`.
pub(crate) fn check_fstring_conversion(p: &mut Parser, conv_token: V, conv: V) -> V {
    let t = loc_of(p, &conv_token);
    let c = loc_of(p, &conv);
    if t.lineno != c.lineno || t.end_col_offset != c.col_offset {
        return raise_known_range(
            p,
            conv_token,
            conv,
            s("f-string: conversion type must come right after the exclamanation mark"),
            vec![],
        );
    }
    let metadata = tok_metadata(p, &conv_token);
    mk(p, "ResultTokenWithMetadata", vec![conv, metadata], NO_LOC)
}

/// `_PyPegen_setup_full_format_spec`.
pub(crate) fn setup_full_format_spec(p: &mut Parser, colon: V, spec: V, loc: Loc) -> V {
    spec.as_ref()?;
    // An empty format spec is an empty `JoinedStr`, as in 3.11.
    let spec = match items(&spec) {
        [only] if matches!(constant(only), Some(Const::Str(t)) if t.is_empty()) => seq(vec![]),
        _ => spec,
    };
    let res = mk(p, "JoinedStr", vec![spec], loc);
    res.as_ref()?;
    let metadata = tok_metadata(p, &colon);
    mk(p, "ResultTokenWithMetadata", vec![res, metadata], NO_LOC)
}

/// `_PyPegen_get_expr_name`.
pub(crate) fn get_expr_name(_p: &mut Parser, e: V) -> V {
    let n = node(&e)?;
    let name = match n.kind {
        "Attribute" => "attribute",
        "Subscript" => "subscript",
        "Starred" => "starred",
        "Name" => "name",
        "List" => "list",
        "Tuple" => "tuple",
        "Lambda" => "lambda",
        "Call" => "function call",
        "BoolOp" | "BinOp" | "UnaryOp" => "expression",
        "GeneratorExp" => "generator expression",
        "Yield" | "YieldFrom" => "yield expression",
        "Await" => "await expression",
        "ListComp" => "list comprehension",
        "SetComp" => "set comprehension",
        "DictComp" => "dict comprehension",
        "Dict" => "dict literal",
        "Set" => "set display",
        "JoinedStr" | "FormattedValue" => "f-string expression",
        "Constant" => match constant(&e) {
            Some(Const::None) => "None",
            Some(Const::False) => "False",
            Some(Const::True) => "True",
            Some(Const::Ellipsis) => "ellipsis",
            _ => "literal",
        },
        "Compare" => "comparison",
        "IfExp" => "conditional expression",
        "NamedExpr" => "named expression",
        // `Slice`, which never reaches an error check.
        _ => return None,
    };
    s(name)
}

/// `_PyPegen_get_last_comprehension_item`.
pub(crate) fn get_last_comprehension_item(_p: &mut Parser, comprehension: V) -> V {
    let ifs = fld(&comprehension, "comprehension", 2);
    if items(&ifs).is_empty() {
        return fld(&comprehension, "comprehension", 1);
    }
    seq_last_item(&ifs)
}

/// `_PyPegen_collect_call_seqs`.
pub(crate) fn collect_call_seqs(p: &mut Parser, a: V, b: V, loc: Loc) -> V {
    let func = dummy_name(p);
    if b.is_none() {
        return mk(p, "Call", vec![func, a, None], loc);
    }
    let starreds = keywords_or_starred(&b, false);
    let keywords = keywords_or_starred(&b, true);
    let mut args = items(&a).to_vec();
    args.extend(items(&starreds).iter().cloned());
    mk(p, "Call", vec![func, seq(args), keywords], loc)
}

/// `_PyPegen_arguments_parsing_error`.
pub(crate) fn arguments_parsing_error(p: &mut Parser, e: V) -> V {
    let keywords = fld(&e, "Call", 2);
    let kwarg_unpacking = items(&keywords)
        .iter()
        .any(|k| fld(k, "keyword", 0).is_none());
    let msg = if kwarg_unpacking {
        "positional argument follows keyword argument unpacking"
    } else {
        "positional argument follows keyword argument"
    };
    raise_error(p, ErrKind::Syntax, false, s(msg), vec![])
}

/// `_PyPegen_nonparen_genexp_in_call`.
pub(crate) fn nonparen_genexp_in_call(p: &mut Parser, args: V, comprehensions: V) -> V {
    let call_args = fld(&args, "Call", 1);
    let len = items(&call_args).len();
    if len <= 1 {
        return None;
    }
    let last_comprehension = seq_last_item(&comprehensions);
    let first = items(&call_args)[len - 1].clone();
    let last = get_last_comprehension_item(p, last_comprehension);
    raise_known_range(
        p,
        first,
        last,
        s("Generator expression must be parenthesized"),
        vec![],
    )
}

pub(crate) fn interactive_exit(_p: &mut Parser) -> V {
    None
}

// ── Strings ───────────────────────────────────────────────────────────────

/// `_Pypegen_raise_decode_error`: a `UnicodeError` or `ValueError` from
/// decoding becomes a `SyntaxError` (any other error is kept).
fn raise_decode_error(p: &mut Parser, e: DecodeError) {
    let msg = match e {
        DecodeError::Unicode(m) => format!("(unicode error) {m}"),
        DecodeError::Value(m) => format!("(value error) {m}"),
        DecodeError::NonAsciiBytes => return,
    };
    p.err = None;
    p.raise_error(ErrKind::Syntax, false, msg);
}

/// `warn_invalid_escape_sequence` (`Parser/string_parser.c`): the literal's
/// first invalid escape is a `SyntaxWarning` at the line of token `t`, except
/// in the second (error-reporting) pass, and for a `\{` or `\}` of an
/// f-string, which the tokenizer has already reported.
fn warn_invalid_escape(p: &mut Parser, invalid: Option<InvalidEscape>, t: usize) {
    let Some(invalid) = invalid else {
        return;
    };
    if p.call_invalid_rules {
        return;
    }
    let tok = &p.tokens[t];
    if (tok.ty == FSTRING_MIDDLE || tok.ty == FSTRING_END) && invalid.brace {
        return;
    }
    let lineno = tok.lineno;
    p.tok.warn(lineno, invalid.msg);
}

fn str_const(p: &mut Parser, value: String, loc: Loc) -> V {
    mk(p, "Constant", vec![cnst(Const::Str(value)), None], loc)
}

/// `_PyPegen_constant_from_token`: an f-string's literal part, undecoded.
pub(crate) fn constant_from_token(p: &mut Parser, t: V) -> V {
    let Some(Val::Tok(i)) = t else {
        return None;
    };
    let value = String::from_utf8_lossy(p.bytes(i)).into_owned();
    let loc = p.tokens[i].loc();
    str_const(p, value, loc)
}

/// `_PyPegen_decoded_constant_from_token`: a format spec's literal part.
/// A decoding error is not turned into a `SyntaxError` here, so it leaves
/// `ast.parse` as the codec raised it.
pub(crate) fn decoded_constant_from_token(p: &mut Parser, t: V) -> V {
    let Some(Val::Tok(i)) = t else {
        return None;
    };
    let mut invalid = None;
    let decoded = decode_string_noting(false, p.bytes(i), &mut invalid);
    warn_invalid_escape(p, invalid, i);
    match decoded {
        Ok(value) => {
            let loc = p.tokens[i].loc();
            str_const(p, value, loc)
        }
        Err(DecodeError::Unicode(msg)) => {
            p.err = Some(PyErr {
                kind: ErrKind::UnicodeDecode,
                msg,
                lineno: None,
            });
            None
        }
        Err(_) => None,
    }
}

/// `_PyPegen_constant_from_string`: a `STRING` token decoded.
pub(crate) fn constant_from_string(p: &mut Parser, t: V) -> V {
    let Some(Val::Tok(i)) = t else {
        return None;
    };
    let tok_loc = p.tokens[i].loc();
    let mut invalid = None;
    let decoded = parse_string_noting(p.bytes(i), &mut invalid);
    warn_invalid_escape(p, invalid, i);
    match decoded {
        Ok(Decoded::Str(value)) => str_const(p, value, tok_loc),
        Ok(Decoded::Bytes) => mk(p, "Constant", vec![cnst(Const::Bytes), None], tok_loc),
        Err(DecodeError::NonAsciiBytes) => {
            p.raise_error_known_location(
                ErrKind::Syntax,
                tok_loc.lineno,
                "bytes can only contain ASCII literal characters".into(),
            );
            None
        }
        Err(e) => {
            raise_decode_error(p, e);
            None
        }
    }
}

/// `_PyPegen_decode_fstring_part`.
fn decode_fstring_part(p: &mut Parser, is_raw: bool, constant_node: &V, token: usize) -> V {
    let value = match constant(constant_node) {
        Some(Const::Str(v)) => v.clone(),
        _ => String::new(),
    };
    let bytes = value.as_bytes();
    let bytes = if value == "{{" || value == "}}" {
        &bytes[..1]
    } else {
        bytes
    };
    let is_raw = is_raw || !bytes.contains(&b'\\');
    let mut invalid = None;
    let decoded = decode_string_noting(is_raw, bytes, &mut invalid);
    warn_invalid_escape(p, invalid, token);
    match decoded {
        Ok(decoded) => {
            let loc = node_loc(constant_node);
            str_const(p, decoded, loc)
        }
        Err(e) => {
            raise_decode_error(p, e);
            None
        }
    }
}

/// `_PyPegen_joined_str`.
pub(crate) fn joined_str(p: &mut Parser, a: V, raw_expressions: V, b: V) -> V {
    // `unpack_top_level_joined_strs`: debug expressions' `JoinedStr`s are
    // flattened.
    let mut expressions: Vec<V> = Vec::new();
    for e in items(&raw_expressions) {
        if kind_is(e, "JoinedStr") {
            expressions.extend(items(&fld(e, "JoinedStr", 0)).iter().cloned());
        } else {
            expressions.push(e.clone());
        }
    }
    let Some(Val::Tok(start)) = a else {
        return None;
    };
    let Some(Val::Tok(end)) = b else {
        return None;
    };
    let is_raw = p.bytes(start).iter().any(|c| matches!(c, b'r' | b'R'));
    let mut values = Vec::with_capacity(expressions.len());
    for item in expressions {
        if kind_is(&item, "Constant") {
            let decoded = decode_fstring_part(p, is_raw, &item, end);
            decoded.as_ref()?;
            if matches!(constant(&decoded), Some(Const::Str(v)) if v.is_empty()) {
                continue;
            }
            values.push(decoded);
        } else {
            values.push(item);
        }
    }
    let (sl, el) = (loc_of(p, &a), loc_of(p, &b));
    let loc = Loc {
        lineno: sl.lineno,
        col_offset: sl.col_offset,
        end_lineno: el.end_lineno,
        end_col_offset: el.end_col_offset,
    };
    mk(p, "JoinedStr", vec![seq(values)], loc)
}

/// `_PyPegen_formatted_value`.
pub(crate) fn formatted_value(
    p: &mut Parser,
    expression: V,
    debug: V,
    conversion: V,
    format: V,
    closing_brace: V,
    loc: Loc,
) -> V {
    let conversion_expr = fld(&conversion, "ResultTokenWithMetadata", 0);
    let format_expr = fld(&format, "ResultTokenWithMetadata", 0);
    let mut conversion_val: i64 = -1;
    if conversion.is_some() {
        let id = fld(&conversion_expr, "Name", 0);
        let id = text(&id);
        let mut chars = id.chars();
        let first = chars.next();
        if chars.next().is_some() || !matches!(first, Some('s' | 'r' | 'a')) {
            let repr = crate::pyfmt::py_repr_str(id);
            raise_known_location(
                p,
                conversion_expr,
                s("f-string: invalid conversion character %s: expected 's', 'r', or 'a'"),
                vec![s(&repr)],
            );
            return None;
        }
        conversion_val = first.map_or(-1, |c| i64::from(u32::from(c)));
    } else if debug.is_some() && format.is_none() {
        // If no conversion is specified, use !r for debug expressions
        conversion_val = i64::from(b'r');
    }
    let formatted = mk(
        p,
        "FormattedValue",
        vec![expression, int(conversion_val), format_expr.clone()],
        loc,
    );
    if debug.is_none() {
        return formatted;
    }
    // Find the non whitespace token after the "="
    let (end_line, end_offset, metadata) = if conversion.is_some() {
        let l = node_loc(&conversion_expr);
        let m = fld(&conversion, "ResultTokenWithMetadata", 1);
        (l.lineno, l.col_offset, m)
    } else if format.is_some() {
        let l = node_loc(&format_expr);
        let m = fld(&format, "ResultTokenWithMetadata", 1);
        (l.lineno, l.col_offset + 1, m)
    } else {
        (
            loc.end_lineno,
            loc.end_col_offset,
            tok_metadata(p, &closing_brace),
        )
    };
    let value = metadata.map(|m| Val::Const(Rc::new(Const::Str(text(&Some(m)).to_owned()))));
    let debug_text = mk(
        p,
        "Constant",
        vec![value, None],
        Loc {
            lineno: loc.lineno,
            col_offset: loc.col_offset + 1,
            end_lineno: end_line,
            end_col_offset: end_offset - 1,
        },
    );
    debug_text.as_ref()?;
    mk(
        p,
        "JoinedStr",
        vec![seq(vec![debug_text, formatted])],
        Loc {
            lineno: loc.lineno,
            col_offset: loc.col_offset,
            end_lineno: end_line,
            end_col_offset: end_offset,
        },
    )
}

/// `_PyPegen_concatenate_strings`.
pub(crate) fn concatenate_strings(p: &mut Parser, strings: V, loc: Loc) -> V {
    let strings = items(&strings).to_vec();
    let mut f_string_found = false;
    let mut unicode_string_found = false;
    let mut bytes_found = false;
    for elem in &strings {
        if kind_is(elem, "Constant") {
            if matches!(constant(elem), Some(Const::Bytes)) {
                bytes_found = true;
            } else {
                unicode_string_found = true;
            }
        } else {
            f_string_found = true;
        }
    }
    if (unicode_string_found || f_string_found) && bytes_found {
        raise_error(
            p,
            ErrKind::Syntax,
            false,
            s("cannot mix bytes and nonbytes literals"),
            vec![],
        );
        return None;
    }
    if bytes_found {
        return mk(p, "Constant", vec![cnst(Const::Bytes), None], loc);
    }
    if !f_string_found && strings.len() == 1 {
        return strings[0].clone();
    }
    let mut text_value = String::new();
    let mut values: Vec<V> = Vec::new();
    for elem in &strings {
        if kind_is(elem, "Constant") {
            if let Some(Const::Str(t)) = constant(elem) {
                text_value.push_str(t);
            }
            values.push(elem.clone());
        } else {
            values.extend(items(&fld(elem, "JoinedStr", 0)).iter().cloned());
        }
    }
    if !f_string_found {
        return str_const(p, text_value, loc);
    }
    mk(p, "JoinedStr", vec![seq(values)], loc)
}
