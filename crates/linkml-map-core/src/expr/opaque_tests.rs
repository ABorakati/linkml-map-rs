//! Python objects with no data form ([`Value::Opaque`]) in the restricted
//! evaluator: functions, bound methods, classes, `bytes` and `Ellipsis`, and
//! what PyYAML's full `Dumper` writes for each. Expected text was produced by
//! upstream v0.6.0 (`eval_utils.eval_expr` then `yaml.dump(v,
//! default_flow_style=False, allow_unicode=True)`) under CPython 3.12.

use super::eval::{Bindings, eval_expr_with_mapping};
use crate::pyyaml::{DumpOptions, try_dump_yaml};
use crate::value::Value;

fn eval(expr: &str) -> Value {
    let vars: Bindings = [("x".to_owned(), Value::Str("s".to_owned()))]
        .into_iter()
        .collect();
    eval_expr_with_mapping(expr, &vars).unwrap_or_else(|e| panic!("{expr}: {e}"))
}

#[track_caller]
fn expect_yaml(expr: &str, want: &str) {
    let got = try_dump_yaml(&eval(expr), DumpOptions::default())
        .unwrap_or_else(|e| panic!("{expr}: {e}"));
    assert_eq!(got, want, "{expr}");
}

#[track_caller]
fn expect_error(expr: &str, want: &str) {
    let vars = Bindings::default();
    let err = eval_expr_with_mapping(expr, &vars)
        .expect_err(expr)
        .to_string();
    assert!(err.contains(want), "{expr}: {err}");
}

#[test]
fn functions_and_methods_dump_as_python_names() {
    expect_yaml("len", "!!python/name:linkml_map.utils.eval_utils.len ''\n");
    expect_yaml("x.upper", "!!python/name:None.upper ''\n");
    expect_yaml("list", "!!python/name:builtins.list ''\n");
}

#[test]
fn a_repeated_object_is_anchored_once() {
    expect_yaml(
        "[len, len]",
        "- &id001 !!python/name:linkml_map.utils.eval_utils.len ''\n- *id001\n",
    );
    expect_yaml(
        r#"{"a": [len], "b": len}"#,
        "a:\n- &id001 !!python/name:linkml_map.utils.eval_utils.len ''\nb: *id001\n",
    );
}

#[test]
fn bytes_dump_as_binary() {
    expect_yaml("b'ab'", "!!binary |\n  YWI=\n");
    expect_yaml(
        "[b'ab' * 40]",
        "- !!binary |\n  YWJhYmFiYWJhYmFiYWJhYmFiYWJhYmFiYWJhYmFiYWJhYmFiYWJhYmFiYWJhYmFiYWJhYmFiYWJh\n  YmFiYWJhYmFiYWJhYmFiYWJhYmFiYWI=\n",
    );
}

#[test]
fn ellipsis_is_refused_by_the_representer() {
    let err = try_dump_yaml(&eval("..."), DumpOptions::default()).unwrap_err();
    assert_eq!(
        err.to_string(),
        "ValueError: dictionary update sequence element #0 has length 1; 2 is required"
    );
}

#[test]
fn identity_follows_cpython() {
    for (expr, want) in [
        ("x.upper is x.upper", false),
        ("len is len", true),
        ("b'a' is b'a'", true),
        ("b'ab' is b'ab'", false),
        ("... is ...", true),
    ] {
        assert_eq!(eval(expr), Value::Bool(want), "{expr}");
    }
}

#[test]
fn bytes_operators() {
    expect_yaml("b'ab' + b'c'", "!!binary |\n  YWJj\n");
    expect_yaml("b'ab' * 2", "!!binary |\n  YWJhYg==\n");
    expect_yaml("2 * b'ab'", "!!binary |\n  YWJhYg==\n");
    expect_yaml("b'ab'[1:]", "!!binary |\n  Yg==\n");
    expect_yaml("b'abc'[::-1]", "!!binary |\n  Y2Jh\n");
    for (expr, want) in [
        ("b'ab' * 'x'", Value::Null),
        ("97 in b'ab'", Value::Bool(true)),
        ("300 in b'ab'", Value::Null),
        ("'a' in b'ab'", Value::Null),
        ("b'' in b'ab'", Value::Bool(true)),
        ("b'b' in b'ab'", Value::Bool(true)),
        ("b'ab' < b'b'", Value::Bool(true)),
        ("b'ab' < 'b'", Value::Null),
        ("b'ab' + 1", Value::Null),
        ("b'ab'[-1]", Value::Int(98)),
        ("b'ab' == b'ab'", Value::Bool(true)),
        ("b'' or 1", Value::Int(1)),
        ("b'a' and 2", Value::Int(2)),
    ] {
        assert_eq!(eval(expr), want, "{expr}");
    }
    expect_error(
        "b'ab'['x']",
        "byte indices must be integers or slices, not str",
    );
    expect_error("b'ab'[5]", "index out of range");
}

/// CPython 3.12 quotes the type in `str.__getitem__`'s `TypeError`, whatever
/// the index (`'ab'['x']`, `'ab'[...]`).
#[test]
fn string_index_type_error_quotes_the_type() {
    let vars: Bindings = [("x".to_owned(), Value::Str("ab".to_owned()))]
        .into_iter()
        .collect();
    for (expr, want) in [
        ("x['k']", "string indices must be integers, not 'str'"),
        ("x[1.5]", "string indices must be integers, not 'float'"),
        ("x[...]", "string indices must be integers, not 'ellipsis'"),
    ] {
        let err = eval_expr_with_mapping(expr, &vars)
            .expect_err(expr)
            .to_string();
        assert!(err.ends_with(want), "{expr}: {err}");
    }
}
