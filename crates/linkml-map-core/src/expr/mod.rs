//! Restricted expression evaluator for LinkML transformation expressions.
//!
//! Native Rust port of `linkml_map.utils.eval_utils`. See [`eval`] for the
//! evaluator semantics and the module-level tests for the ported doctests.

mod asteval;
mod builtins;
#[cfg(test)]
mod builtins_tests;
mod compound;
pub mod error;
pub mod eval;
pub mod gate;
pub mod lexer;
mod numeric;
#[cfg(test)]
mod opaque_tests;
pub mod parser;
mod pegen;
mod pyformat;
mod pymethods;
pub(crate) mod pystr;
pub mod pywarn;
#[cfg(test)]
mod semantics_tests;
#[cfg(test)]
mod syntax_eval_tests;
#[cfg(test)]
mod syntax_forms_tests;
#[cfg(test)]
mod syntax_tests;
#[rustfmt::skip]
pub(crate) mod pytables;
mod slugify;
pub mod stmt;
mod syntax;

pub(crate) use builtins::py_order;

/// The exception `ast.parse(text, mode="exec")` raises for a text that is
/// not Python: a `SyntaxError` (or its `IndentationError` / `TabError`
/// subclass), or, for the few texts CPython's parser cannot build a tree
/// for, a `MemoryError` (nesting too deep), `ValueError` or
/// `UnicodeDecodeError`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PySyntaxError {
    /// The exception class name.
    pub class: &'static str,
    /// `exc.msg` (`str(exc)` for the classes other than `SyntaxError`'s).
    pub msg: String,
    /// `exc.lineno`; `None` when the exception has no location.
    pub lineno: Option<u32>,
}

impl PySyntaxError {
    /// `str(exc)`: the message and where, `msg (<unknown>, line N)`, or the
    /// bare message when there is no location.
    pub fn str(&self) -> String {
        match self.lineno {
            Some(line) => format!("{} (<unknown>, line {line})", self.msg),
            None => self.msg.clone(),
        }
    }
}

/// `ast.parse(text, mode="exec")`'s exception for a text that is not Python;
/// `None` when it parses.
pub fn python_syntax_error(text: &str) -> Option<PySyntaxError> {
    pegen::parse_error(text).map(|e| PySyntaxError {
        class: e.kind.class(),
        msg: e.msg,
        lineno: e.lineno.map(|l| u32::try_from(l).unwrap_or(0)),
    })
}
pub use error::{ExprError, ExprResult};
pub use eval::WarnedUnbound;
pub use eval::{
    Bindings, DeclaredSlots, FUNCTION_NAMES, INJECTED_EVAL_NAMES, ParsedExpr, eval_expr,
    eval_expr_with_mapping, eval_expr_with_mapping_strict, eval_parsed, eval_parsed_strict,
    expression_asts, parse_expr,
};
pub(crate) use eval::{with_ambiguous_names, with_declared_slots, with_warned_unbound};
pub use gate::{EvalMode, eval_enum_parsed, eval_parsed_gated};
pub use parser::Ast;
pub use pystr::int_literal as python_int_literal;

/// `format(complex(re, im), spec)`, for the asteval port.
pub(crate) fn pyformat_complex(re: f64, im: f64, spec: &str) -> Result<String, String> {
    pyformat::format_complex(crate::pynum::complex::Complex64::new(re, im), spec).map_err(|e| {
        match e {
            ExprError::Eval(m) | ExprError::Uncaught(m) => m,
            other => other.to_string(),
        }
    })
}
pub use pystr::int_value_from_str as python_int_value;

#[cfg(test)]
mod tests {
    // PARITY: the 3.14 test literals mirror upstream Python doctests
    // (_try_numeric / _maybe_coerce_numeric in utils/eval_utils.py); keep the exact
    // value and silence approx_constant rather than diverge from the reference.
    #![allow(clippy::approx_constant)]
    use super::eval::{Bindings, eval_expr, eval_expr_with_mapping, eval_parsed, parse_expr};
    use crate::value::Value;
    use indexmap::IndexMap;

    // --- helpers -----------------------------------------------------------

    /// Evaluate a no-binding expression, unwrapping the result.
    fn e(expr: &str) -> Value {
        eval_expr(expr).expect("eval failed")
    }

    /// Evaluate with bindings supplied as (name, value) pairs.
    fn ev(expr: &str, vars: &[(&str, Value)]) -> Value {
        let mut m: Bindings = IndexMap::new();
        for (k, v) in vars {
            m.insert((*k).to_string(), v.clone());
        }
        eval_expr_with_mapping(expr, &m).expect("eval failed")
    }

    fn s(x: &str) -> Value {
        Value::Str(x.to_string())
    }

    // === eval_expr doctests ===============================================

    #[test]
    fn arithmetic_doctests() {
        // >>> eval_expr('2^6') == 4   (^ is bitwise XOR per doctest)
        assert_eq!(e("2^6"), Value::Int(4));
        // >>> eval_expr('2**6') == 64
        assert_eq!(e("2**6"), Value::Int(64));
        // >>> eval_expr('1 + 2*3**(4^5) / (6 + -7)') == -5.0
        assert_eq!(e("1 + 2*3**(4^5) / (6 + -7)"), Value::Float(-5.0));
        // >>> eval_expr('10 % 3') == 1
        assert_eq!(e("10 % 3"), Value::Int(1));
        // >>> eval_expr('7 // 2') == 3
        assert_eq!(e("7 // 2"), Value::Int(3));
    }

    #[test]
    fn variable_doctests() {
        // >>> eval_expr('{x} + {y}', x=1, y=2) == 3
        assert_eq!(
            ev("{x} + {y}", &[("x", Value::Int(1)), ("y", Value::Int(2))]),
            Value::Int(3)
        );
        // >>> eval_expr('x + y', x=1, y=2) == 3
        assert_eq!(
            ev("x + y", &[("x", Value::Int(1)), ("y", Value::Int(2))]),
            Value::Int(3)
        );
    }

    #[test]
    fn null_propagation_doctests() {
        // >>> print(eval_expr('{x} + {y}', x=None, y=2)) -> None
        assert_eq!(
            ev("{x} + {y}", &[("x", Value::Null), ("y", Value::Int(2))]),
            Value::Null
        );
        // >>> print(eval_expr('x + 1', x=None)) -> None
        assert_eq!(ev("x + 1", &[("x", Value::Null)]), Value::Null);
        // >>> print(eval_expr('x <= 0', x=None)) -> None
        assert_eq!(ev("x <= 0", &[("x", Value::Null)]), Value::Null);
        // >>> print(eval_expr('float(x)', x=None)) -> None
        assert_eq!(ev("float(x)", &[("x", Value::Null)]), Value::Null);
    }

    #[test]
    fn case_doctests() {
        // >>> eval_expr('case((x == "1", "YES"), (True, "NO"))', x=None) == 'NO'
        assert_eq!(
            ev(
                "case((x == \"1\", \"YES\"), (True, \"NO\"))",
                &[("x", Value::Null)]
            ),
            s("NO")
        );
        // >>> eval_expr('case(({x} == "1", "YES"), (True, "NO"))', x=None) == 'NO'
        assert_eq!(
            ev(
                "case(({x} == \"1\", \"YES\"), (True, \"NO\"))",
                &[("x", Value::Null)]
            ),
            s("NO")
        );
    }

    #[test]
    fn comparison_doctests() {
        // >>> eval_expr('1 != 2') -> True
        assert_eq!(e("1 != 2"), Value::Bool(true));
        // >>> eval_expr('1 != 1') -> False
        assert_eq!(e("1 != 1"), Value::Bool(false));
        // >>> eval_expr('"a" in "abc"') -> True
        assert_eq!(e("\"a\" in \"abc\""), Value::Bool(true));
        // >>> eval_expr('1 not in [2, 3]') -> True
        assert_eq!(e("1 not in [2, 3]"), Value::Bool(true));
    }

    #[test]
    fn logical_doctests() {
        // >>> eval_expr('True and False') -> False
        assert_eq!(e("True and False"), Value::Bool(false));
        // >>> eval_expr('True or False') -> True
        assert_eq!(e("True or False"), Value::Bool(true));
        // >>> eval_expr('not True') -> False
        assert_eq!(e("not True"), Value::Bool(false));
    }

    #[test]
    fn function_doctests() {
        // >>> eval_expr('strlen("a" + "bc")') == 3
        assert_eq!(e("strlen(\"a\" + \"bc\")"), Value::Int(3));
        // >>> eval_expr('abs(-5)') == 5
        assert_eq!(e("abs(-5)"), Value::Int(5));
        // >>> eval_expr('int("42")') == 42
        assert_eq!(e("int(\"42\")"), Value::Int(42));
    }

    // === eval_conditional doctest =========================================

    #[test]
    fn eval_conditional_doctest() {
        // >>> x = 10
        // >>> eval_conditional((x < 25, 'low'), (x > 25, 'high'), (True, 'low')) == 'low'
        assert_eq!(
            ev(
                "case((x < 25, \"low\"), (x > 25, \"high\"), (True, \"low\"))",
                &[("x", Value::Int(10))]
            ),
            s("low")
        );
    }

    // === _uuid5 doctests ==================================================

    #[test]
    fn uuid5_doctests() {
        // >>> ns = "https://example.org/ns"
        // >>> _uuid5(ns, "example") == _uuid5(ns, "example") -> True
        let a = ev(
            "uuid5(ns, \"example\")",
            &[("ns", s("https://example.org/ns"))],
        );
        let b = ev(
            "uuid5(ns, \"example\")",
            &[("ns", s("https://example.org/ns"))],
        );
        assert_eq!(a, b);
        // >>> _uuid5(ns, "example") != _uuid5(ns, "different") -> True
        let c = ev(
            "uuid5(ns, \"different\")",
            &[("ns", s("https://example.org/ns"))],
        );
        assert_ne!(a, c);

        // Cross-check against the exact Python two-level algorithm:
        // ns = uuid5(NAMESPACE_URL, "https://example.org/ns"); uuid5(ns, "example")
        let derived = uuid::Uuid::new_v5(
            &uuid::Uuid::NAMESPACE_URL,
            "https://example.org/ns".as_bytes(),
        );
        let expected = uuid::Uuid::new_v5(&derived, "example".as_bytes()).to_string();
        assert_eq!(a, Value::Str(expected));
    }

    // === _try_numeric doctests ============================================

    #[test]
    fn try_numeric_doctests() {
        // >>> _try_numeric(5) -> 5
        assert_eq!(Value::Int(5).try_numeric(), Some(5.0));
        // >>> _try_numeric(3.14) -> 3.14
        assert_eq!(Value::Float(3.14).try_numeric(), Some(3.14));
        // >>> _try_numeric("3.14") -> 3.14
        assert_eq!(s("3.14").try_numeric(), Some(3.14));
        // >>> _try_numeric("abc") -> None
        assert_eq!(s("abc").try_numeric(), None);
        // >>> _try_numeric(None) -> None
        assert_eq!(Value::Null.try_numeric(), None);
        // >>> _try_numeric(True) -> None
        assert_eq!(Value::Bool(true).try_numeric(), None);
    }

    // === _is_numeric doctests =============================================

    #[test]
    fn is_numeric_doctests() {
        // >>> _is_numeric("3.14") -> True
        assert!(s("3.14").is_numeric());
        // >>> _is_numeric("abc") -> False
        assert!(!s("abc").is_numeric());
        // >>> _is_numeric(5) -> True
        assert!(Value::Int(5).is_numeric());
        // >>> _is_numeric("") -> False
        assert!(!s("").is_numeric());
        // >>> _is_numeric(None) -> False
        assert!(!Value::Null.is_numeric());
        // >>> _is_numeric(True) -> False
        assert!(!Value::Bool(true).is_numeric());

        // exercised via the expression-level is_numeric() too
        assert_eq!(e("is_numeric(\"3.14\")"), Value::Bool(true));
        assert_eq!(e("is_numeric(\"abc\")"), Value::Bool(false));
    }

    // === _maybe_coerce_numeric behaviour ==================================
    // Coercion is private to the evaluator; exercised via comparisons.

    #[test]
    fn maybe_coerce_numeric_behaviour() {
        // _maybe_coerce_numeric(1, '1') -> (1, 1): 1 == '1' True after coerce
        assert_eq!(
            ev("x == y", &[("x", Value::Int(1)), ("y", s("1"))]),
            Value::Bool(true)
        );
        // _maybe_coerce_numeric('3.14', 3.14) -> (3.14, 3.14)
        assert_eq!(
            ev("x == y", &[("x", s("3.14")), ("y", Value::Float(3.14))]),
            Value::Bool(true)
        );
        // numeric-string ordering coercion from the module docstring
        assert_eq!(
            ev("x < y", &[("x", s("3.14")), ("y", Value::Int(4))]),
            Value::Bool(true)
        );
        // _maybe_coerce_numeric(1, 'abc') -> (1, 'abc'): 1 == 'abc' is False
        assert_eq!(
            ev("x == y", &[("x", Value::Int(1)), ("y", s("abc"))]),
            Value::Bool(false)
        );
        // _maybe_coerce_numeric('a', 'b') -> ('a', 'b'): 'a' == 'b' is False
        assert_eq!(
            ev("x == y", &[("x", s("a")), ("y", s("b"))]),
            Value::Bool(false)
        );
        // _maybe_coerce_numeric(True, '0') -> (True, '0'): bool not numeric, no coerce
        assert_eq!(
            ev("x == y", &[("x", Value::Bool(true)), ("y", s("0"))]),
            Value::Bool(false)
        );
    }

    // === _distributed_getattr doctests ====================================

    #[test]
    fn distributed_getattr_doctests() {
        // >>> _distributed_getattr([P("Alice"), P("Bob")], "name") -> ['Alice', 'Bob']
        let alice = {
            let mut m = IndexMap::new();
            m.insert("name".to_string(), s("Alice"));
            Value::Map(m)
        };
        let bob = {
            let mut m = IndexMap::new();
            m.insert("name".to_string(), s("Bob"));
            Value::Map(m)
        };
        let people = Value::List(vec![alice, bob]);
        assert_eq!(
            ev("people.name", &[("people", people)]),
            Value::List(vec![s("Alice"), s("Bob")])
        );

        // >>> _distributed_getattr(None, "name") is None -> True
        assert_eq!(ev("x.name", &[("x", Value::Null)]), Value::Null);

        // >>> _distributed_getattr(P("Alice"), "_secret") -> NameError (private attr)
        let mut m = IndexMap::new();
        m.insert("name".to_string(), s("Alice"));
        let mut binds: Bindings = IndexMap::new();
        binds.insert("p".to_string(), Value::Map(m));
        let err = eval_expr_with_mapping("p._secret", &binds);
        assert!(err.is_err(), "private attribute access must error");
        let msg = format!("{}", err.unwrap_err());
        assert!(msg.contains("private attribute"), "got: {msg}");
    }

    // === private-attribute rule (verified `PublicAttr::new`) ==============

    /// Bindings for the private-attribute tests: a record `p`, a list of records
    /// `ps`, a string `s` and an int `n`.
    fn attr_bindings() -> Bindings {
        let rec = |name: &str| {
            let mut m = IndexMap::new();
            m.insert("x_".to_string(), s(name));
            m.insert("é".to_string(), s(name));
            m.insert("_x".to_string(), s("hidden"));
            m.insert("__class__".to_string(), s("hidden"));
            Value::Map(m)
        };
        let mut binds: Bindings = IndexMap::new();
        binds.insert("p".to_string(), rec("Alice"));
        binds.insert(
            "ps".to_string(),
            Value::List(vec![rec("Alice"), rec("Bob")]),
        );
        binds.insert("s".to_string(), s("abc"));
        binds.insert("n".to_string(), Value::Int(3));
        binds
    }

    /// Upstream `_distributed_getattr` refuses every attribute starting with
    /// `_` (dunder or not) with a `NameError` that `_eval_expr` never catches:
    /// the same error, whatever the receiver, for a read or a method call, and
    /// in both evaluation modes (no asteval fallback to null).
    #[test]
    fn private_attribute_refused_on_every_wired_path() {
        use super::error::ExprError;
        use super::gate::{EvalMode, eval_parsed_gated};

        let binds = attr_bindings();
        let cases = [
            ("p.__class__", "__class__"),
            ("p._x", "_x"),
            ("p._", "_"),
            ("p._é", "_é"),
            ("ps._x", "_x"),
            ("ps.__class__", "__class__"),
            ("s._x", "_x"),
            ("n.__class__", "__class__"),
            ("None._x", "_x"),
            // method calls (`syntax::call_value`)
            ("s.__len__()", "__len__"),
            ("s._upper()", "_upper"),
            ("n.__add__(1)", "__add__"),
            ("p._x()", "_x"),
            ("ps.__class__()", "__class__"),
        ];
        for (expr, attr) in cases {
            let want = format!("Access to private attribute '{attr}' is not allowed");
            let parsed = parse_expr(expr).expect("parse failed");
            for mode in [EvalMode::RESTRICTED, EvalMode::UNRESTRICTED] {
                match eval_parsed_gated(&parsed, &binds, mode) {
                    Err(e @ ExprError::Uncaught(_)) => {
                        assert!(!e.is_restricted_rejection(), "{expr}");
                        assert_eq!(e.to_string(), format!("eval error: {want}"), "{expr}");
                    }
                    other => panic!(
                        "{expr} ({mode:?}): expected the private-attribute error, got {other:?}"
                    ),
                }
            }
        }
    }

    /// Names that only *contain* or *end with* `_`, or start with a non-ASCII
    /// letter, are not private.
    #[test]
    fn non_private_attributes_still_resolve() {
        let binds = attr_bindings();
        let eval = |expr: &str| eval_expr_with_mapping(expr, &binds);
        assert_eq!(eval("p.x_").unwrap(), s("Alice"));
        assert_eq!(eval("p.é").unwrap(), s("Alice"));
        assert_eq!(
            eval("ps.x_").unwrap(),
            Value::List(vec![s("Alice"), s("Bob")])
        );
        assert_eq!(eval("s.upper()").unwrap(), s("ABC"));
        assert_eq!(eval("n.real").unwrap(), Value::Int(3));
    }

    /// The receiver is evaluated before the name is checked, as upstream's
    /// `_eval_attribute` resolves `node.value` before `_distributed_getattr`:
    /// an unknown root reports the root, not the private name.
    #[test]
    fn private_attribute_checked_after_receiver() {
        let binds = attr_bindings();
        let msg = eval_expr_with_mapping("nosuch._x", &binds)
            .unwrap_err()
            .to_string();
        assert!(msg.contains("unknown 'nosuch'"), "got: {msg}");
        let msg = eval_expr_with_mapping("nosuch.__len__()", &binds)
            .unwrap_err()
            .to_string();
        assert!(msg.contains("unknown 'nosuch'"), "got: {msg}");
    }

    // === eval_expr_with_mapping contract ==================================

    #[test]
    fn none_literal_short_circuit() {
        // eval_expr_with_mapping: if expr == "None": return None
        let vars: Bindings = IndexMap::new();
        assert_eq!(eval_expr_with_mapping("None", &vars).unwrap(), Value::Null);
    }

    // === parse_expr / eval_parsed (cached-AST API) ========================

    #[test]
    fn parse_once_eval_many_matches_string_path() {
        // A parsed AST evaluated against fresh bindings each time must give the
        // same answer as the string path on every iteration.
        let parsed = parse_expr("{x} + {y}").expect("parse failed");
        for (x, y, want) in [(1i64, 2i64, 3i64), (10, 20, 30), (-5, 5, 0)] {
            let mut vars: Bindings = IndexMap::new();
            vars.insert("x".into(), Value::Int(x));
            vars.insert("y".into(), Value::Int(y));
            let cached = eval_parsed(&parsed, &vars).unwrap();
            let string_path = eval_expr_with_mapping("{x} + {y}", &vars).unwrap();
            assert_eq!(cached, Value::Int(want));
            assert_eq!(cached, string_path);
        }
    }

    #[test]
    fn parsed_none_literal_short_circuit() {
        // parse_expr("None") must reproduce the "None" short-circuit.
        let parsed = parse_expr("None").unwrap();
        let vars: Bindings = IndexMap::new();
        assert_eq!(eval_parsed(&parsed, &vars).unwrap(), Value::Null);
        assert_eq!(parsed.eval(&vars).unwrap(), Value::Null);
    }

    #[test]
    fn parse_expr_propagates_parse_errors() {
        // A syntactically invalid expr is not an error until it is evaluated:
        // upstream parses lazily, the restricted evaluator raises the
        // `SyntaxError`, and asteval swallows it.
        let parsed = parse_expr("{1 + }").unwrap();
        assert!(matches!(
            parsed.eval(&Bindings::new()),
            Err(super::ExprError::Parse(_))
        ));
        assert!(super::expression_asts("{1 + }").is_err());
        // `{1 + 2}` is a valid set display: Python parses it, and only the
        // restricted evaluator rejects it, at evaluation time.
        assert!(parse_expr("{1 + 2}").is_ok());
    }

    #[test]
    fn parsed_expr_is_send_sync_clone() {
        // Compile-time assertion that ParsedExpr can cross thread boundaries
        // and be shared via Arc across the pipeline workers.
        fn assert_send_sync<T: Send + Sync + Clone>() {}
        assert_send_sync::<super::ParsedExpr>();
        let p = parse_expr("x + 1").unwrap();
        let _clone = p.clone();
    }

    #[test]
    fn unbound_name_is_null() {
        // Unbound names resolve to Null, not an error.
        let vars: Bindings = IndexMap::new();
        assert_eq!(
            eval_expr_with_mapping("missing", &vars).unwrap(),
            Value::Null
        );
    }

    // === extra invariant coverage =========================================

    #[test]
    fn equality_native_not_null_propagating() {
        // None == "x" -> False (native equality, NOT null)
        assert_eq!(ev("x == \"x\"", &[("x", Value::Null)]), Value::Bool(false));
        // None == None -> True
        assert_eq!(
            ev("x == y", &[("x", Value::Null), ("y", Value::Null)]),
            Value::Bool(true)
        );
        // None != "x" -> True
        assert_eq!(ev("x != \"x\"", &[("x", Value::Null)]), Value::Bool(true));
    }

    #[test]
    fn string_concatenation_stays_native() {
        // str + str is concatenation, not numeric coercion.
        assert_eq!(e("\"a\" + \"bc\""), s("abc"));
        // numeric strings + numeric strings still concatenate
        assert_eq!(e("\"1\" + \"2\""), s("12"));
    }

    #[test]
    fn arithmetic_coercion_retry() {
        // "3" * 1.5 -> not native (str*float TypeError) -> coerce -> 4.5
        assert_eq!(
            ev("x * y", &[("x", s("3")), ("y", Value::Float(1.5))]),
            Value::Float(4.5)
        );
        // non-numeric operand -> warn + None
        assert_eq!(
            ev("x - y", &[("x", s("abc")), ("y", Value::Int(2))]),
            Value::Null
        );
    }

    #[test]
    fn scalar_function_distribution() {
        // strlen distributes over a list of strings
        let names = Value::List(vec![s("Alice"), s("Bob")]);
        assert_eq!(
            ev("strlen(names)", &[("names", names)]),
            Value::List(vec![Value::Int(5), Value::Int(3)])
        );
    }

    #[test]
    fn list_functions_take_list_directly() {
        let nums = Value::List(vec![Value::Int(3), Value::Int(1), Value::Int(2)]);
        assert_eq!(ev("max(xs)", &[("xs", nums.clone())]), Value::Int(3));
        assert_eq!(ev("min(xs)", &[("xs", nums.clone())]), Value::Int(1));
        assert_eq!(ev("len(xs)", &[("xs", nums)]), Value::Int(3));
        // null-safe: None arg -> None
        assert_eq!(ev("max(x)", &[("x", Value::Null)]), Value::Null);
    }

    #[test]
    fn membership_null_propagation() {
        // None in [..] -> None (membership is null-propagating)
        assert_eq!(
            ev(
                "x in xs",
                &[("x", Value::Null), ("xs", Value::List(vec![Value::Int(1)]))]
            ),
            Value::Null
        );
    }

    #[test]
    fn brace_must_enclose_single_variable() {
        // Restricted syntax (upstream `LinkMLEvaluator._eval_set`): a set display
        // is only the `{x}` reference form.
        let vars: Bindings = IndexMap::new();
        let restricted = |expr: &str| eval_expr_with_mapping(expr, &vars).unwrap_err();
        // {1 + 2} is not a Name/Attribute -> TypeError upstream
        assert!(
            restricted("{1 + 2}")
                .to_string()
                .contains("The {} must enclose a variable")
        );
        // {x, y} encloses two -> ValueError upstream
        assert!(
            restricted("{x, y}")
                .to_string()
                .contains("The {} must enclose a single variable")
        );
        // {x.y} attribute is allowed
        let mut binds: Bindings = IndexMap::new();
        let mut m = IndexMap::new();
        m.insert("y".to_string(), Value::Int(7));
        binds.insert("x".to_string(), Value::Map(m));
        assert_eq!(
            eval_expr_with_mapping("{x.y}", &binds).unwrap(),
            Value::Int(7)
        );
    }

    #[test]
    fn chained_attribute_paths() {
        // person.address.street
        let mut addr = IndexMap::new();
        addr.insert("street".to_string(), s("Main St"));
        let mut person = IndexMap::new();
        person.insert("address".to_string(), Value::Map(addr));
        assert_eq!(
            ev("person.address.street", &[("person", Value::Map(person))]),
            s("Main St")
        );
    }

    // === single-expression subscript + comprehension (fast path) ==========

    #[test]
    fn subscript_on_list_and_string() {
        let xs = Value::List(vec![s("a"), s("b"), s("c")]);
        assert_eq!(ev("xs[0]", &[("xs", xs.clone())]), s("a"));
        assert_eq!(ev("xs[2]", &[("xs", xs.clone())]), s("c"));
        // negative index
        assert_eq!(ev("xs[-1]", &[("xs", xs)]), s("c"));
        // string subscript
        assert_eq!(ev("name[0]", &[("name", s("fred"))]), s("f"));
    }

    #[test]
    fn list_comprehension_for_in_if() {
        // [x for x in xs if x > 2]  →  [3, 4]
        let xs = Value::List(vec![
            Value::Int(1),
            Value::Int(2),
            Value::Int(3),
            Value::Int(4),
        ]);
        assert_eq!(
            ev("[x for x in xs if x > 2]", &[("xs", xs)]),
            Value::List(vec![Value::Int(3), Value::Int(4)])
        );
    }

    #[test]
    fn comprehension_attribute_is_refused_in_restricted_mode() {
        // Upstream `0db653b539`: `LinkMLEvaluator._eval_attribute` resolves the
        // root of `x.attr` outside the comprehension scope, so a loop variable
        // is reported as a comprehension-bound name rather than a typo.
        let mk = |name: &str, date: &str| {
            let mut m = IndexMap::new();
            m.insert("event_name".to_string(), s(name));
            m.insert("important_event_date".to_string(), s(date));
            Value::Map(m)
        };
        let mut vars: Bindings = IndexMap::new();
        vars.insert(
            "events".to_string(),
            Value::List(vec![mk("BIRTH", "1990-01-01")]),
        );
        let expr = "[x.important_event_date for x in events if str(x.event_name) == \"BIRTH\"]";
        let msg = eval_expr_with_mapping(expr, &vars)
            .expect_err("restricted mode refuses attribute access on a loop variable")
            .to_string();
        assert!(
            msg.contains(
                "Attribute access on comprehension-bound 'x' in 'x.event_name' \
                 is not supported."
            ),
            "got: {msg}"
        );
        // A NameError upstream, which `_eval_expr` never turns into the
        // unrestricted fallback: a single expression fails in both modes.
        let parsed = parse_expr(expr).unwrap();
        assert!(parsed.eval_unrestricted(&vars).is_err());
    }

    #[test]
    fn comprehension_root_resolves_outside_the_comprehension_scope() {
        // PARITY: the root is looked up in the expression's own bindings, so a
        // slot that happens to share the loop variable's name wins over the
        // loop variable (upstream `super()._eval_name` bypasses the swapped-in
        // comprehension scope).
        let mut inner = IndexMap::new();
        inner.insert("n".to_string(), Value::Int(7));
        let mut vars: Bindings = IndexMap::new();
        vars.insert("x".to_string(), Value::Map(inner));
        vars.insert(
            "xs".to_string(),
            Value::List(vec![Value::Int(1), Value::Int(2)]),
        );
        assert_eq!(
            eval_expr_with_mapping("[x.n for x in xs]", &vars).unwrap(),
            Value::List(vec![Value::Int(7), Value::Int(7)])
        );
        // Outside any comprehension the scope is gone: `x` is the slot again,
        // and a name that was only ever a loop variable is an unknown root.
        let msg = eval_expr_with_mapping("[1 for y in xs] + [y.n]", &vars)
            .unwrap_err()
            .to_string();
        assert!(msg.contains("unknown 'y' in 'y.n'"), "got: {msg}");
    }

    #[test]
    fn empty_comprehension_yields_empty_list() {
        let xs = Value::List(vec![Value::Int(1)]);
        assert_eq!(
            ev("[x for x in xs if x > 99]", &[("xs", xs)]),
            Value::List(vec![])
        );
        // comprehension over Null iterable: a `TypeError` in the restricted
        // evaluator (it is only an empty iteration inside a statement block).
        let mut vars: Bindings = IndexMap::new();
        vars.insert("xs".to_string(), Value::Null);
        let err = eval_expr_with_mapping("[x for x in xs if x]", &vars).unwrap_err();
        assert_eq!(
            err.to_string(),
            "eval error: 'NoneType' object is not iterable"
        );
        assert!(err.is_restricted_rejection());
    }

    // === multi-statement programs (asteval-style `target` contract) =======
    //
    // Statement blocks run only with `unrestricted_eval`; the bindings passed to
    // `eval_unrestricted` are the source slots, which the block reads as `src.<slot>`.

    /// Source-slot bindings for the personinfo-style object with a list of life events.
    fn src_with_events(events: Vec<(&str, &str)>) -> Bindings {
        let mut binds: Bindings = IndexMap::new();
        let evs: Vec<Value> = events
            .into_iter()
            .map(|(name, date)| {
                let mut m = IndexMap::new();
                m.insert("event_name".to_string(), s(name));
                m.insert("important_event_date".to_string(), s(date));
                Value::Map(m)
            })
            .collect();
        binds.insert("has_important_life_events".to_string(), Value::List(evs));
        binds
    }

    #[test]
    fn program_assignment_then_target() {
        // `target` symbol is the result; assignment binds it.
        let vars: Bindings = IndexMap::new();
        let parsed = parse_expr("d = 5\ntarget = d + 1").unwrap();
        assert!(parsed.is_program(), "should route to the program path");
        assert_eq!(parsed.eval_unrestricted(&vars).unwrap(), Value::Int(6));
    }

    #[test]
    fn program_in_restricted_mode_runs_only_the_first_statement() {
        // PARITY: simpleeval's `parse` keeps `body[0]`; an assignment evaluates
        // its right-hand side and returns it (`_eval_assign`), so the
        // `target = d + 1` line never runs. Upstream
        // `test_statement_block_runs_every_statement` notes "the restricted
        // evaluator used to run only the first and return 20".
        let vars: Bindings = IndexMap::new();
        let parsed = parse_expr("d = 5\ntarget = d + 1").unwrap();
        assert_eq!(parsed.eval(&vars).unwrap(), Value::Int(5));
    }

    #[test]
    fn program_if_is_not_available_in_restricted_mode() {
        let vars: Bindings = IndexMap::new();
        let parsed = parse_expr("if 1:\n  target = 2").unwrap();
        let err = parsed.eval(&vars).unwrap_err();
        assert_eq!(
            err.to_string(),
            "eval error: Sorry, If is not available in this evaluator"
        );
        assert!(err.is_restricted_rejection());
    }

    #[test]
    fn program_target_unset_returns_null() {
        // If `target` is never assigned (guard did not fire), result is Null.
        let vars = src_with_events(vec![("BIRTH", "1990-01-01")]);
        let expr = "d_test = [x.important_event_date for x in src.has_important_life_events if str(x.event_name) == \"DEATH\"]\nif len(d_test):\n    target = d_test[0]";
        let parsed = parse_expr(expr).unwrap();
        assert!(parsed.is_program());
        assert_eq!(parsed.eval_unrestricted(&vars).unwrap(), Value::Null);
    }

    #[test]
    fn program_driving_since_block() {
        // The full personinfo `driving_since` block: comprehension + len guard
        // + subscript [0]. Attribute access on the loop variable is fine in
        // the unrestricted interpreter.
        let vars = src_with_events(vec![
            ("BIRTH", "1990-01-01"),
            ("PASSED_DRIVING_TEST", "2014-03-31"),
            ("FIRST_CAR_ACCIDENT", "2015-01-25"),
        ]);
        let expr = "d_test = [x.important_event_date for x in src.has_important_life_events if str(x.event_name) == \"PASSED_DRIVING_TEST\"]\nif len(d_test):\n    target = d_test[0]";
        let parsed = parse_expr(expr).unwrap();
        assert_eq!(parsed.eval_unrestricted(&vars).unwrap(), s("2014-03-31"));
    }

    #[test]
    fn program_driving_since_block_fails_in_restricted_mode() {
        // Upstream `test_map_data_without_unrestricted_eval_fails`: `src` is
        // unbound, so the comprehension iterates None (a `TypeError`).
        let vars = src_with_events(vec![("PASSED_DRIVING_TEST", "2014-03-31")]);
        let expr = "d_test = [x.important_event_date for x in src.has_important_life_events]\nif len(d_test):\n    target = d_test[0]";
        let parsed = parse_expr(expr).unwrap();
        // `src` is unbound, so the comprehension iterates None: a `TypeError`.
        let err = parsed.eval(&vars).unwrap_err();
        assert!(err.is_restricted_rejection(), "{err}");
        assert!(
            err.to_string()
                .contains("'NoneType' object is not iterable")
        );
    }

    #[test]
    fn program_single_line_if_first_event() {
        // `first_known_event`: indented single-statement body referencing a
        // subscripted attribute path.
        let vars = src_with_events(vec![("BIRTH", "1990-01-01")]);
        let expr = "if src.has_important_life_events:\n  target = src.has_important_life_events[0].important_event_date";
        let parsed = parse_expr(expr).unwrap();
        assert_eq!(parsed.eval_unrestricted(&vars).unwrap(), s("1990-01-01"));
    }

    #[test]
    fn program_missing_src_attr_is_null_not_distributed() {
        // In object mode, `src.<missing>` returns Null (DynObj semantics),
        // never distributing over the map's values into a list.
        let mut binds: Bindings = IndexMap::new();
        binds.insert("id".to_string(), s("P:002"));
        binds.insert("name".to_string(), s("Alison"));
        let expr = "death_dates = [x.important_event_date for x in src.has_important_life_events if str(x.event_name) == \"DEATH\"]\nif len(death_dates):\n  target = death_dates[0]";
        let parsed = parse_expr(expr).unwrap();
        // No life-events key → comprehension over Null → [] → target unset → Null.
        assert_eq!(parsed.eval_unrestricted(&binds).unwrap(), Value::Null);
    }

    #[test]
    fn single_expr_still_takes_fast_path() {
        // A plain expression must NOT be classified as a program.
        let parsed = parse_expr("str({age_in_years}) + ' years'").unwrap();
        assert!(!parsed.is_program(), "single expr must keep the fast path");
        let mut vars: Bindings = IndexMap::new();
        vars.insert("age_in_years".to_string(), Value::Int(33));
        assert_eq!(parsed.eval(&vars).unwrap(), s("33 years"));
    }

    #[test]
    fn two_bools_stay_a_bool_under_the_bitwise_operators() {
        assert_eq!(e("True | True"), Value::Bool(true));
        assert_eq!(e("True & False"), Value::Bool(false));
        assert_eq!(e("True ^ True"), Value::Bool(false));
        assert_eq!(e("True | 2"), Value::Int(3));
    }
}
