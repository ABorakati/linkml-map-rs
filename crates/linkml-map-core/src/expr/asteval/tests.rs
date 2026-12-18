//! Unit tests for the `asteval` port. Expected values come from running
//! upstream `asteval` 1.0.10 on the same text.

use indexmap::IndexMap;

use super::*;
use crate::value::Value;

fn run(text: &str) -> Result<Value, ExecError> {
    run_with(text, IndexMap::new())
}

fn run_with(text: &str, src: IndexMap<String, Value>) -> Result<Value, ExecError> {
    let Ok(parsed) = compile(text) else {
        return Ok(Value::Null);
    };
    let src = build_src(src.iter(), None);
    execute(&parsed, text, src, None, true)
}

fn int(i: i64) -> Value {
    Value::Int(i)
}

fn s(x: &str) -> Value {
    Value::Str(x.to_string())
}

#[test]
fn basics() {
    assert_eq!(run("target = 1").unwrap(), int(1));
    assert_eq!(run("target = 1 + 2 * 3").unwrap(), int(7));
    assert_eq!(run("x = 1\ntarget = x + 1").unwrap(), int(2));
    assert_eq!(run("pass").unwrap(), Value::Null);
    assert_eq!(run("target = 1\npass").unwrap(), int(1));
}

#[test]
fn syntax_errors_are_swallowed() {
    for text in [
        "1 +",
        "x = ",
        "if :",
        "))",
        "'a",
        "1.id",
        "target = (",
        "target = 1 2",
        "@",
        "target = $x",
        "if 1:\ntarget = 1",
        "  target = 1",
        "target = 1\n  target = 2",
        "else: 1",
        "target = [1,",
        "global target\ntarget = 1x",
    ] {
        assert_eq!(run(text).unwrap(), Value::Null, "{text:?}");
    }
}

#[test]
fn statements() {
    assert_eq!(run("target = 1\ntarget += 1").unwrap(), int(2));
    assert_eq!(run("target = 5\ntarget -= 2").unwrap(), int(3));
    assert_eq!(
        run("target = [1]\ntarget *= 2").unwrap(),
        Value::List(vec![int(1), int(1)])
    );
    assert_eq!(run("tmp = 1\ndel tmp\ntarget = 1").unwrap(), int(1));
    assert_eq!(run("a, b = 1, 2\ntarget = a + b").unwrap(), int(3));
    assert_eq!(run("tmp, target = [1, 2]").unwrap(), int(2));
    assert_eq!(
        run("x = [1, 2]\nfor i in x:\n    target = i").unwrap(),
        int(2)
    );
    assert_eq!(
        run("target = 0\nfor i in [1, 2, 3]:\n    target += i").unwrap(),
        int(6)
    );
    assert_eq!(
        run("target = 0\nwhile target < 3:\n    target += 1").unwrap(),
        int(3)
    );
    assert_eq!(
        run("if 0:\n    target = 1\nelif 1:\n    target = 2\nelse:\n    target = 3").unwrap(),
        int(2)
    );
    assert_eq!(
        run("if not 0: target = 1\nelse: target = 2").unwrap(),
        int(1)
    );
    assert_eq!(
        run("try:\n    target = 1 / 0\nexcept ZeroDivisionError:\n    target = 'z'").unwrap(),
        s("z")
    );
    assert_eq!(
        run("def f(x):\n    return x * 2\ntarget = f(3)").unwrap(),
        int(6)
    );
    assert_eq!(run("target = (lambda a, b=2: a * b)(3)").unwrap(), int(6));
    assert_eq!(run("target: int = 3").unwrap(), Value::Null);
    assert_eq!(run("assert 1 == 1\ntarget = 'ok'").unwrap(), s("ok"));
    assert_eq!(run("target = x = 5").unwrap(), int(5));
    assert_eq!(run("import math\ntarget = 1").unwrap(), Value::Null);
    assert_eq!(run("target = 'a' 'b'").unwrap(), s("ab"));
    assert_eq!(run("target = 0x10").unwrap(), int(16));
    assert_eq!(run("global target\ntarget = 1").unwrap(), Value::Null);
}

#[test]
fn namespace() {
    assert_eq!(
        run("target = list(range(3))").unwrap(),
        Value::List(vec![int(0), int(1), int(2)])
    );
    assert_eq!(
        run("target = pi").unwrap(),
        Value::Float(std::f64::consts::PI)
    );
    assert_eq!(run("target = sqrt(4)").unwrap(), Value::Float(2.0));
    assert_eq!(run("target = pow(2, 3)").unwrap(), Value::Float(8.0));
    assert_eq!(run("target = type(1)").unwrap(), s("int"));
    assert_eq!(
        run("target = isinstance(1, int)").unwrap(),
        Value::Bool(true)
    );
    assert_eq!(run("target = chr(65)").unwrap(), s("A"));
    assert_eq!(run("target = repr('a')").unwrap(), s("'a'"));
    assert_eq!(
        run("target = divmod(7, 2)").unwrap(),
        Value::Tuple(vec![int(3), int(1)])
    );
    assert_eq!(
        run("target = enumerate([5])").unwrap(),
        Value::List(vec![Value::Tuple(vec![int(0), int(5)])])
    );
    for f in [
        "upper('a')",
        "strlen('abc')",
        "coalesce(None, 1)",
        "slugify('A b')",
        "uuid()",
        "foo(1)",
        "getattr(src, 'a')",
    ] {
        let r = run(&format!("target = {f}"));
        assert!(matches!(r, Err(ExecError::Undefined { .. })), "{f}: {r:?}");
    }
}

#[test]
fn error_policy() {
    // The block stops at the error and keeps `target`.
    assert_eq!(run("target = 0\ntarget = None.a").unwrap(), int(0));
    assert_eq!(
        run("target = 1\ntarget = 1 / 0\ntarget = 2").unwrap(),
        int(1)
    );
    assert_eq!(
        run("target = 1\ntarget = [1][5]\ntarget = 2").unwrap(),
        int(1)
    );
    // `del target` makes the final read a KeyError.
    assert!(matches!(run("del target"), Err(ExecError::Uncaught(_))));
    // break at top level silently skips the rest.
    assert_eq!(run("break\ntarget = 1").unwrap(), Value::Null);
}

#[test]
fn quirks() {
    // A `raise` directly in a try body has no exc_info: a typed handler fails.
    assert_eq!(
        run("try:\n  raise ValueError('x')\nexcept ValueError:\n  target = 1").unwrap(),
        Value::Null
    );
    // ... but a bare except catches it.
    assert_eq!(
        run("try:\n  raise ValueError('x')\nexcept:\n  target = 1").unwrap(),
        int(1)
    );
    // `del` of a missing name inside try is silently swallowed (no error recorded).
    assert_eq!(
        run("try:\n  del nothere\nexcept KeyError:\n  target = 1\ntarget = 2").unwrap(),
        int(2)
    );
    // Functions see and restore the flat symbol table.
    assert_eq!(run("def f():\n  target = 5\nf()\n").unwrap(), Value::Null);
    assert_eq!(
        run("def f(n):\n  return 0 if n == 0 else 1 + f(n - 1)\ntarget = f(20)").unwrap(),
        int(20)
    );
    assert_eq!(
        run("def f(n):\n  return 0 if n == 0 else 1 + f(n - 1)\ntarget = f(200)").unwrap(),
        Value::Null
    );
}

#[test]
fn src_access() {
    let mut src = IndexMap::new();
    src.insert("a".to_string(), int(1));
    src.insert("name".to_string(), s("bob"));
    src.insert(
        "events".to_string(),
        Value::List(vec![Value::Map(
            [("year".to_string(), int(2000))].into_iter().collect(),
        )]),
    );
    assert_eq!(run_with("target = src.a + 1", src.clone()).unwrap(), int(2));
    assert_eq!(
        run_with("target = src.missing", src.clone()).unwrap(),
        Value::Null
    );
    assert_eq!(
        run_with("target = src.name.upper()", src.clone()).unwrap(),
        s("BOB")
    );
    assert_eq!(
        run_with("target = [e.year for e in src.events]", src.clone()).unwrap(),
        Value::List(vec![int(2000)])
    );
    assert_eq!(
        run_with("target = a", src).unwrap_err(),
        run("target = a").unwrap_err()
    );
}

fn list(v: &[Value]) -> Value {
    Value::List(v.to_vec())
}

#[test]
fn interrupt_flags_survive_a_handled_error() {
    // Verified against asteval 1.0.10: `raise_exception` leaves `_interrupt` set, so
    // the statements after a handled error in a loop body are skipped.
    let t = "target = 0\nfor i in range(3):\n    try:\n        x = 1 / 0\n    except ZeroDivisionError:\n        target += 1\n    target += 10";
    assert_eq!(run(t).unwrap(), int(3));
    // `continue` in a `while` skips the next test, so this would never end; the
    // step limit turns the upstream hang into an error.
    let t = "i = 0\nwhile i < 3:\n    i += 1\n    continue\ntarget = i";
    assert!(matches!(run(t), Err(ExecError::Uncaught(_))));
}

#[test]
fn error_list_decides_whether_a_typed_except_matches() {
    // One level of nesting leaves an error with `exc_info`: the handler runs.
    assert_eq!(
        run("try:\n    x = unknown\nexcept NameError:\n    target = 'ne'").unwrap(),
        s("ne")
    );
    // Deeper nesting is deduplicated to the innermost error, which has none:
    // `None()` is called and the block aborts.
    assert!(matches!(
        run("try:\n    x = 1 + (2 + unknown)\nexcept NameError:\n    target = 'ne'"),
        Err(ExecError::Undefined { .. })
    ));
    // `except <not a Python builtin>` catches everything; `except <builtin non-class>` fails.
    assert_eq!(
        run("try:\n    x = 1 / 0\nexcept sqrt:\n    target = 's'").unwrap(),
        s("s")
    );
    assert_eq!(
        run("try:\n    x = 1 / 0\nexcept len:\n    target = 'l'").unwrap(),
        Value::Null
    );
    assert_eq!(
        run("try:\n    x = 1 / 0\nexcept object:\n    target = 'o'").unwrap(),
        s("o")
    );
}

#[test]
fn flat_symbol_table_and_calls() {
    assert_eq!(
        run("x = 1\ndef f():\n    x = 10\n    return x\nf()\ntarget = x").unwrap(),
        int(1)
    );
    assert_eq!(
        run("x = 1\ndef f():\n    return x\nx = 2\ntarget = f()").unwrap(),
        int(2)
    );
    assert_eq!(
        run("def f(a, b=2, *c, **d):\n    return [a, b, len(c), len(d)]\ntarget = f(1, 5, 6, 7, k=1)")
            .unwrap(),
        list(&[int(1), int(2), int(3), int(1)])
    );
    assert_eq!(
        run("def f(a):\n    return a\ntarget = f()").unwrap(),
        Value::Null
    );
    // `i` is gone once the comprehension ends: the call raises a NameError.
    assert!(matches!(
        run("target = [lambda: i for i in range(2)][0]()"),
        Err(ExecError::Undefined { .. })
    ));
}

#[test]
fn comprehension_variables_leak_only_on_error() {
    assert!(matches!(
        run("y = [z for z in range(3)]\ntarget = z"),
        Err(ExecError::Undefined { .. })
    ));
    assert_eq!(
        run("try:\n    y = [zz for zz in range(3) if 1 / 0]\nexcept ZeroDivisionError:\n    pass\ntarget = zz")
            .unwrap(),
        int(0)
    );
}

#[test]
fn aliasing_and_in_place_methods() {
    assert_eq!(
        run("a = b = []\na.append(1)\ntarget = b").unwrap(),
        list(&[int(1)])
    );
    assert_eq!(
        run("x = [1, 2]\ny = x\ny += [3]\ntarget = x").unwrap(),
        list(&[int(1), int(2)])
    );
    assert_eq!(
        run("x = {'a': [1]}\ny = dict(x)\ny['a'].append(2)\ntarget = x['a']").unwrap(),
        list(&[int(1), int(2)])
    );
}

#[test]
fn formatting() {
    assert_eq!(
        run("target = f'{1234567.891:,.2f}|{255:#x}|{\"a\":*^5}|{1:03d}'").unwrap(),
        s("1,234,567.89|0xff|**a**|001")
    );
    assert_eq!(
        run("target = '%5.2f|%-4s|%03d' % (3.14159, 'a', 7)").unwrap(),
        s(" 3.14|a   |007")
    );
    assert_eq!(run("target = f'{100:.3}'").unwrap(), Value::Null);
}

// PARITY: a replacement field is `star_expressions` (CPython 3.12), so a
// starred field parses; asteval then refuses the `Starred` node. Parenthesised,
// it is still `cannot use starred expression here`.
#[test]
fn starred_fstring_fields_parse() {
    for text in [
        "x = f'{*[1]}'\ntarget = 1",
        "x = f'{*[1], 2}'\ntarget = 1",
        "x = f'{\n*[1]\n}'\ntarget = 1",
        "x = f'{1:{*[2]}}'\ntarget = 1",
    ] {
        assert!(compile(text).is_ok(), "{text:?}");
    }
    assert!(compile("x = f'{(*[1])}'").is_err());
}

#[test]
fn numeric_semantics() {
    assert_eq!(
        run("target = [7 // -2, -7 % 3, 5.5 % 2, round(2.675, 2), round(2.5), 2 ** -1]").unwrap(),
        list(&[
            int(-4),
            int(2),
            Value::Float(1.5),
            Value::Float(2.67),
            int(2),
            Value::Float(0.5)
        ])
    );
    assert_eq!(run("target = sum([0.1] * 10)").unwrap(), Value::Float(1.0));
    assert_eq!(run("target = 2 ** 10001").unwrap(), Value::Null);
    assert_eq!(run("target = 1 << 1001").unwrap(), Value::Null);
}

#[test]
fn string_length_limit() {
    // asteval's MAX_STR_LEN is 2 << 17.
    assert_eq!(run("target = len('a' * 262144)").unwrap(), int(262144));
    assert_eq!(run("target = 'a' * 262145").unwrap(), Value::Null);
    assert_eq!(
        run("x = 'a' * 262144\ntarget = len(x + 'b')").unwrap(),
        Value::Null
    );
}

/// A `datetime.date` PyYAML built from the data stays a date in a statement
/// block (corpus: examples sweep `personinfo-to-agent.transform.yaml`, whose
/// `driving_since` block picks a date out of `src.has_important_life_events`).
#[test]
fn dates_from_the_source_stay_dates() {
    use crate::temporal::Temporal;
    let date = |t: &str| Value::Temporal(Temporal::from_yaml_timestamp(t).unwrap());
    let mut event = IndexMap::new();
    event.insert("when".to_string(), date("2014-03-31"));
    let mut src = IndexMap::new();
    src.insert("born".to_string(), date("1990-01-01"));
    src.insert("events".to_string(), Value::List(vec![Value::Map(event)]));
    let r = |text: &str| run_with(text, src.clone()).unwrap();
    assert_eq!(r("target = src.born"), date("1990-01-01"));
    assert_eq!(
        r("d = [e.when for e in src.events]\nif len(d):\n    target = d[0]"),
        date("2014-03-31")
    );
    assert_eq!(r("target = str(src.born)"), s("1990-01-01"));
    assert_eq!(r("target = repr(src.born)"), s("datetime.date(1990, 1, 1)"));
    assert_eq!(r("target = src.born == src.born"), Value::Bool(true));
    assert_eq!(r("target = src.born == '1990-01-01'"), Value::Bool(false));
    assert_eq!(
        r("target = src.born < src.events[0].when"),
        Value::Bool(true)
    );
}

/// Aware datetimes are equal (and one dict key / set member) when they are the
/// same instant (checked against asteval 1.0.10 on CPython 3.13, with `src`
/// holding what PyYAML builds from these timestamps).
#[test]
fn aware_datetimes_compare_by_instant() {
    use crate::temporal::Temporal;
    let stamp = |t: &str| Value::Temporal(Temporal::from_yaml_timestamp(t).unwrap());
    let mut src = IndexMap::new();
    src.insert("a".to_string(), stamp("2001-12-14 21:59:43-05:00"));
    src.insert("b".to_string(), stamp("2001-12-15T02:59:43Z"));
    src.insert("n".to_string(), stamp("2001-12-15 02:59:43"));
    src.insert("d".to_string(), stamp("2001-12-15"));
    let r = |text: &str| run_with(text, src.clone()).unwrap();
    assert_eq!(r("target = src.a == src.b"), Value::Bool(true));
    assert_eq!(r("target = src.a != src.b"), Value::Bool(false));
    assert_eq!(r("target = [src.a] == [src.b]"), Value::Bool(true));
    assert_eq!(r("target = {src.a: 1} == {src.b: 1}"), Value::Bool(true));
    assert_eq!(r("target = len({src.a, src.b})"), int(1));
    assert_eq!(r("target = src.a == src.n"), Value::Bool(false));
    assert_eq!(r("target = src.d == src.n"), Value::Bool(false));
}

/// A complex key: a zero part keys the same whatever its sign, and a complex
/// number is never the tuple of its parts (asteval 1.0.10 on CPython 3.13).
#[test]
fn complex_set_members_and_dict_keys() {
    assert_eq!(run("target = len({-1j, 0-1j})").unwrap(), int(1));
    assert_eq!(run("target = len({0.5+2.5j, (0.5, 2.5)})").unwrap(), int(2));
    assert_eq!(
        run("target = {-1j: 1} == {0-1j: 1}").unwrap(),
        Value::Bool(true)
    );
}

#[test]
fn non_ascii_identifiers_follow_cpython_normalisation() {
    // Checked against asteval 1.0.10 on CPython 3.13.
    // `src.ﬁle` reads the attribute `file`.
    let mut src = IndexMap::new();
    src.insert("file".to_owned(), int(7));
    assert_eq!(run_with("target = src.\u{fb01}le", src).unwrap(), int(7));
    // `𝐓rue` normalises to `True`: `ast.parse` raises, asteval records a
    // parse failure, and upstream swallows it.
    assert_eq!(run("target = \u{1d413}rue").unwrap(), Value::Null);
    // `𝐚𝐧𝐝` is the plain name `and`, not the keyword: asteval reports
    // `NameError: name 'and' is not defined`...
    assert!(matches!(
        run("target = \u{1d41a}\u{1d427}\u{1d41d}"),
        Err(ExecError::Undefined { .. })
    ));
    // ...so between two operands it is a syntax error, not `1 and 2`.
    assert_eq!(
        run("target = 1 \u{1d41a}\u{1d427}\u{1d41d} 2").unwrap(),
        Value::Null
    );
}

/// Which NaN object a value is, as `asteval` 1.0.10 under linkml-map 0.6.0 sees it on the row
/// `{a: [.nan, 1.0], b: .nan, c: .NaN}` (PyYAML's one `nan_value`): container comparison, `in`,
/// `list.count`/`index`, `is` and dict keys see one object, and a float operation makes a new
/// one.
#[test]
fn nan_identity_follows_the_object() {
    let nan = Value::Float(crate::pynum::nan::YAML_NAN);
    let src = IndexMap::from([
        (
            "a".to_string(),
            Value::List(vec![nan.clone(), Value::Float(1.0)]),
        ),
        ("b".to_string(), nan.clone()),
        ("c".to_string(), nan),
    ]);
    let b = Value::Bool;
    for (text, want) in [
        ("target = [src.b] == [src.c]", b(true)),
        ("x = src.b\ntarget = [x] == [x]", b(true)),
        ("target = src.b == src.b", b(false)),
        ("target = src.b in src.a", b(true)),
        ("target = src.a.count(src.b)", int(1)),
        ("target = src.a.index(src.b)", int(0)),
        ("target = src.b is src.c", b(true)),
        ("target = len({src.b, src.c})", int(1)),
        (
            "d = {}\nd[src.b] = 1\nd[src.c] = 2\ntarget = len(d)",
            int(1),
        ),
        ("target = (src.b, 1) == (src.c, 1)", b(true)),
        ("target = [src.b.real] == [src.b]", b(true)),
        ("target = [min(src.b, 1)] == [src.b]", b(true)),
        ("target = [src.b + 0] == [src.b]", b(false)),
        ("target = [-src.b] == [src.b]", b(false)),
        ("target = [src.b * 1] == [src.b]", b(false)),
        ("target = [abs(src.b)] == [src.b]", b(false)),
        ("target = [fabs(src.b)] == [src.b]", b(false)),
        ("target = [round(src.b, 2)] == [src.b]", b(false)),
        ("target = [sum([src.b])] == [src.b]", b(false)),
        ("x = float('nan')\ntarget = [x] == [x]", b(true)),
        ("target = [float('nan')] == [float('nan')]", b(false)),
        ("target = copysign(1, src.b)", Value::Float(-1.0)),
    ] {
        assert_eq!(run_with(text, src.clone()).unwrap(), want, "{text}");
    }
}

/// `python_syntax_error` reports what CPython 3.12's `ast.parse(text, mode="exec")`
/// raises: class, `msg` and `lineno` (expected values from running it).
/// A source and the class, message and line its `SyntaxError` has (`None`: it parses).
type SyntaxCase<'a> = (&'a str, Option<(&'a str, &'a str, u32)>);

#[test]
fn syntax_error_matches_cpython() {
    let cases: &[SyntaxCase] = &[
        ("name +", Some(("SyntaxError", "invalid syntax", 1))),
        ("(name", Some(("SyntaxError", "'(' was never closed", 1))),
        ("name)", Some(("SyntaxError", "unmatched ')'", 1))),
        ("1abc", Some(("SyntaxError", "invalid decimal literal", 1))),
        (
            "'abc",
            Some((
                "SyntaxError",
                "unterminated string literal (detected at line 1)",
                1,
            )),
        ),
        (
            "\"\"\"a\nb",
            Some((
                "SyntaxError",
                "unterminated triple-quoted string literal (detected at line 2)",
                1,
            )),
        ),
        (
            "f(x for x in y, 1)",
            Some((
                "SyntaxError",
                "Generator expression must be parenthesized",
                1,
            )),
        ),
        ("[1, 2", Some(("SyntaxError", "'[' was never closed", 1))),
        ("{'a': 1", Some(("SyntaxError", "'{' was never closed", 1))),
        (
            "1 = name",
            Some((
                "SyntaxError",
                "cannot assign to literal here. Maybe you meant '==' instead of '='?",
                1,
            )),
        ),
        (
            "x + 1 = 2",
            Some((
                "SyntaxError",
                "cannot assign to expression here. Maybe you meant '==' instead of '='?",
                1,
            )),
        ),
        (
            "x + 1 = y = 2",
            Some(("SyntaxError", "cannot assign to expression", 1)),
        ),
        (
            "True = 1",
            Some(("SyntaxError", "cannot assign to True", 1)),
        ),
        (
            "f() += 1",
            Some((
                "SyntaxError",
                "'function call' is an illegal expression for augmented assignment",
                1,
            )),
        ),
        (
            "del f()",
            Some(("SyntaxError", "cannot delete function call", 1)),
        ),
        (
            "f(a b)",
            Some((
                "SyntaxError",
                "invalid syntax. Perhaps you forgot a comma?",
                1,
            )),
        ),
        ("a b", Some(("SyntaxError", "invalid syntax", 1))),
        ("x = [a b", Some(("SyntaxError", "'[' was never closed", 1))),
        (
            "[x for x i y]",
            Some((
                "SyntaxError",
                "invalid syntax. Perhaps you forgot a comma?",
                1,
            )),
        ),
        ("f(lambda a b)", Some(("SyntaxError", "invalid syntax", 1))),
        (
            "a if b",
            Some(("SyntaxError", "expected 'else' after 'if' expression", 1)),
        ),
        ("a if b :else c", Some(("SyntaxError", "invalid syntax", 1))),
        (
            "print x",
            Some((
                "SyntaxError",
                "Missing parentheses in call to 'print'. Did you mean print(...)?",
                1,
            )),
        ),
        ("if x", Some(("SyntaxError", "expected ':'", 1))),
        ("if x y", Some(("SyntaxError", "invalid syntax", 1))),
        ("try x", Some(("SyntaxError", "expected ':'", 1))),
        ("def f x", Some(("SyntaxError", "expected '('", 1))),
        (
            "if x:",
            Some((
                "IndentationError",
                "expected an indented block after 'if' statement on line 1",
                1,
            )),
        ),
        (
            "for x in y:\n",
            Some((
                "IndentationError",
                "expected an indented block after 'for' statement on line 1",
                1,
            )),
        ),
        ("  x", Some(("IndentationError", "unexpected indent", 1))),
        ("x $ y", Some(("SyntaxError", "invalid syntax", 1))),
        ("(\n1 $ 2", Some(("SyntaxError", "'(' was never closed", 1))),
        ("1 +\n(\n2 $", Some(("SyntaxError", "invalid syntax", 1))),
        (
            "a \\ b",
            Some((
                "SyntaxError",
                "unexpected character after line continuation character",
                1,
            )),
        ),
        (
            "x\n\"abc\\\ndef",
            Some((
                "SyntaxError",
                "unterminated string literal (detected at line 3)",
                2,
            )),
        ),
        ("(1 = 2", Some(("SyntaxError", "'(' was never closed", 1))),
        (
            "f(k=)",
            Some(("SyntaxError", "expected argument value expression", 1)),
        ),
        (
            "f(a.b=1)",
            Some((
                "SyntaxError",
                "expression cannot contain assignment, perhaps you meant \"==\"?",
                1,
            )),
        ),
        (
            "f(**a=1)",
            Some((
                "SyntaxError",
                "cannot assign to keyword argument unpacking",
                1,
            )),
        ),
        ("f(*)", Some(("SyntaxError", "Invalid star expression", 1))),
        (
            "{1:}",
            Some((
                "SyntaxError",
                "expression expected after dictionary key and ':'",
                1,
            )),
        ),
        (
            "{1: 2, 3}",
            Some(("SyntaxError", "':' expected after dictionary key", 1)),
        ),
        (
            "(a = 1)",
            Some((
                "SyntaxError",
                "invalid syntax. Maybe you meant '==' or ':=' instead of '='?",
                1,
            )),
        ),
        (
            "x[1=2]",
            Some((
                "SyntaxError",
                "cannot assign to literal here. Maybe you meant '==' instead of '='?",
                1,
            )),
        ),
        (
            "(a.b := 1)",
            Some((
                "SyntaxError",
                "cannot use assignment expressions with attribute",
                1,
            )),
        ),
        (
            "f'{x}-{y}",
            Some((
                "SyntaxError",
                "unterminated f-string literal (detected at line 1)",
                1,
            )),
        ),
        (
            "0777",
            Some((
                "SyntaxError",
                "leading zeros in decimal integer literals are not permitted; use an 0o prefix for octal integers",
                1,
            )),
        ),
        (
            "0x",
            Some(("SyntaxError", "invalid hexadecimal literal", 1)),
        ),
        (
            "€",
            Some(("SyntaxError", "invalid character '€' (U+20AC)", 1)),
        ),
        (
            "\u{1}",
            Some(("SyntaxError", "invalid non-printable character U+0001", 1)),
        ),
        ("x = 1 $", Some(("SyntaxError", "invalid syntax", 1))),
        (
            "if x:\n  pass\n else:\n  pass",
            Some((
                "IndentationError",
                "unindent does not match any outer indentation level",
                3,
            )),
        ),
        (
            "(1, 2]",
            Some((
                "SyntaxError",
                "closing parenthesis ']' does not match opening parenthesis '('",
                1,
            )),
        ),
        (
            "(\n1]",
            Some((
                "SyntaxError",
                "closing parenthesis ']' does not match opening parenthesis '(' on line 1",
                2,
            )),
        ),
        (
            "x = 1\n1abc",
            Some(("SyntaxError", "invalid decimal literal", 2)),
        ),
        (
            "a, f() = 2",
            Some((
                "SyntaxError",
                "cannot assign to function call here. Maybe you meant '==' instead of '='?",
                1,
            )),
        ),
        (
            "f(), a = 2",
            Some((
                "SyntaxError",
                "invalid syntax. Maybe you meant '==' or ':=' instead of '='?",
                1,
            )),
        ),
        (
            "{1, 2} = 3",
            Some((
                "SyntaxError",
                "cannot assign to set display here. Maybe you meant '==' instead of '='?",
                1,
            )),
        ),
        (
            "[a] : int = 1",
            Some((
                "SyntaxError",
                "only single target (not list) can be annotated",
                1,
            )),
        ),
        (
            "1: int",
            Some(("SyntaxError", "illegal target for annotation", 1)),
        ),
        ("x = 1\nif x:\n    pass", None),
    ];
    for (text, want) in cases {
        let got = crate::expr::python_syntax_error(text);
        let got = got.as_ref().map(|e| (e.class, e.msg.as_str(), e.lineno));
        let want = want.map(|(c, m, l)| (c, m, Some(l)));
        assert_eq!(got, want, "{text:?}");
    }
}
