//! Property tests for `Value::py_eq`, the port of Python's `==`: the algebraic
//! laws Python's equality has, checked on the production function over
//! generated values.
//!
//! Every law was first checked against CPython 3.13 (equality is the same in
//! 3.12.3, upstream's interpreter). Two laws CPython does not
//! have are deliberately not stated:
//!
//! - "A container holding NaN never equals anything." CPython compares
//!   container items with `PyObject_RichCompareBool`, which returns true for
//!   the *same* object before calling `==`, so `x = float("nan"); [x] == [x]`
//!   is `True` while `[float("nan")] == [float("nan")]` is `False`. The port
//!   models which object a NaN is (`pynum::nan`); see the test at the end.
//! - Transitivity outside numbers: Python's `==` is not an equivalence on
//!   arbitrary objects, and nothing here relies on it.

mod common;

use common::*;
use indexmap::IndexMap;
use linkml_map_core::decimal::Decimal;
use linkml_map_core::expr::{Bindings, eval_expr_with_mapping};
use linkml_map_core::pynum::BigInt;
use linkml_map_core::pynum::complex::Complex64;
use linkml_map_core::pyset::PySet;
use linkml_map_core::value::{PyDict, Temporal, Value};
use proptest::prelude::*;

// ── Generators ───────────────────────────────────────────────────────────────

/// How a generated number is written down before it becomes a `Value`.
#[derive(Clone, Copy, Debug)]
enum Seed {
    /// An exact integer (an `Int`, or a `BigInt` beyond `i64`).
    Int(i128),
    /// A float.
    Float(f64),
    /// A `Decimal` literal.
    Dec(&'static str),
}

/// Seeds that sit close together: within a group, some are equal in Python and
/// some differ only past a precision edge (`f64`'s 53 bits, `i64`, a decimal
/// fraction no float holds), which is where an inexact comparison would break
/// transitivity.
const GROUPS: &[&[Seed]] = &[
    &[
        Seed::Int(0),
        Seed::Float(0.0),
        Seed::Float(-0.0),
        Seed::Dec("0E-5"),
        Seed::Dec("-0"),
        Seed::Float(5e-324),
    ],
    &[
        Seed::Int(1),
        Seed::Float(1.0),
        Seed::Dec("1.000"),
        Seed::Float(1.000_000_000_000_000_2),
        Seed::Dec("1.0000000000000000000000001"),
    ],
    &[
        Seed::Int(1 << 53),
        Seed::Int((1 << 53) + 1),
        Seed::Float(9_007_199_254_740_992.0),
        Seed::Dec("9007199254740993"),
        Seed::Dec("9007199254740992.0"),
    ],
    &[
        Seed::Int(i64::MAX as i128),
        Seed::Int(i64::MAX as i128 + 1),
        Seed::Int(i64::MIN as i128),
        Seed::Int(i64::MIN as i128 - 1),
        Seed::Float(9_223_372_036_854_775_808.0),
        Seed::Float(-9_223_372_036_854_775_808.0),
        Seed::Dec("9223372036854775808"),
        Seed::Dec("9223372036854775807"),
    ],
    &[Seed::Float(0.1), Seed::Dec("0.1"), Seed::Dec("0.10")],
    &[
        Seed::Float(0.5),
        Seed::Float(-0.25),
        Seed::Dec("0.5"),
        Seed::Dec("-0.250"),
    ],
    &[
        Seed::Int(100_000_000_000_000_000_000),
        Seed::Int(1 << 70),
        Seed::Float(1e20),
        Seed::Float(1_180_591_620_717_411_303_424.0),
        Seed::Dec("1E+20"),
    ],
    &[
        Seed::Float(f64::INFINITY),
        Seed::Float(f64::NEG_INFINITY),
        Seed::Float(f64::NAN),
        Seed::Float(1.7976931348623157e308),
    ],
];

fn int_value(n: i128) -> Value {
    Value::from_bigint(BigInt::from(n))
}

fn dec(text: &str) -> Value {
    Value::Decimal(Decimal::parse_python(text).expect("valid decimal literal"))
}

fn complex(re: f64, im: f64) -> Value {
    Value::from_complex(Complex64::new(re, im))
}

/// The exact decimal expansion of a finite float (Python's `Decimal(x)`), when
/// it is short enough to spell out.
fn exact_decimal(x: f64) -> Option<Value> {
    if !x.is_finite() || (x != 0.0 && x.abs() < 1e-30) {
        return None;
    }
    let text = format!("{x:.120}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    Some(dec(text))
}

/// `seed` as one of the Python types that can hold it: `int` (or `bool` for 0
/// and 1), `float`, `Decimal`, or `complex` with a zero (of either sign) or a
/// non-zero imaginary part. A choice the seed cannot take falls back to its
/// plain form.
fn represent(seed: Seed, choice: u8) -> Value {
    match seed {
        Seed::Int(n) => match choice % 6 {
            0 => int_value(n),
            1 => Value::Float(n as f64),
            2 => dec(&n.to_string()),
            3 => complex(n as f64, 0.0),
            4 => complex(n as f64, -0.0),
            _ => match n {
                0 => Value::Bool(false),
                1 => Value::Bool(true),
                _ => complex(n as f64, 1.0),
            },
        },
        Seed::Float(x) => match choice % 4 {
            0 => Value::Float(x),
            1 => complex(x, 0.0),
            2 => exact_decimal(x).unwrap_or(Value::Float(x)),
            _ => complex(x, 1.0),
        },
        Seed::Dec(text) => dec(text),
    }
}

/// Any number the port models: one from [`GROUPS`] in any representation, or
/// an arbitrary `bool`, `int`, `float` or `complex`.
fn arb_number() -> BoxedStrategy<Value> {
    prop_oneof![
        4 => (prop::sample::select(GROUPS.to_vec()), any::<prop::sample::Index>(), any::<u8>())
            .prop_map(|(group, i, choice)| represent(*i.get(group), choice)),
        1 => any::<bool>().prop_map(Value::Bool),
        1 => any::<i64>().prop_map(Value::Int),
        1 => any::<f64>().prop_map(Value::Float),
        1 => (any::<f64>(), any::<f64>()).prop_map(|(re, im)| complex(re, im)),
        1 => (prop::sample::select(SIGNED_PARTS), prop::sample::select(SIGNED_PARTS))
            .prop_map(|(re, im)| complex(re, im)),
    ]
    .boxed()
}

/// Complex parts where the sign of a zero is the only difference (`-1j` is
/// `complex(-0.0, -1.0)`, `0-1j` is `complex(0.0, -1.0)`).
const SIGNED_PARTS: &[f64] = &[0.0, -0.0, 1.0, -1.0];

/// Three numbers drawn from one group, so that `a == b` and `b == c` hold often
/// enough for transitivity to be exercised.
fn arb_close_numbers() -> BoxedStrategy<(Value, Value, Value)> {
    prop::sample::select(GROUPS.to_vec())
        .prop_flat_map(|group| {
            let one = (any::<prop::sample::Index>(), any::<u8>())
                .prop_map(move |(i, choice)| represent(*i.get(group), choice));
            (one.clone(), one.clone(), one)
        })
        .boxed()
}

/// `datetime`s, many of them the same UTC instant written with a different
/// offset (PyYAML builds an aware datetime from `...-05:00`), plus naive
/// datetimes and dates with the same fields.
fn arb_datetime() -> BoxedStrategy<Value> {
    (0u8..24, 0u8..60, -12i8..=12, 0u8..4)
        .prop_map(|(hour, minute, offset, kind)| {
            let local = i16::from(hour) + i16::from(offset);
            let day = 15 + local.div_euclid(24);
            let local_hour = local.rem_euclid(24);
            let text = match kind {
                0 => format!("2001-12-15T{hour:02}:{minute:02}:00Z"),
                1 => {
                    let sign = if offset < 0 { '-' } else { '+' };
                    let abs = offset.unsigned_abs();
                    format!("2001-12-{day:02} {local_hour:02}:{minute:02}:00{sign}{abs:02}:00")
                }
                2 => format!("2001-12-15 {hour:02}:{minute:02}:00"),
                _ => format!("2001-12-{day:02}"),
            };
            Value::Temporal(Temporal::from_yaml_timestamp(&text).expect("valid timestamp"))
        })
        .boxed()
}

/// Hashable values: numbers, datetimes, strings, `None` and tuples of them.
fn arb_hashable() -> BoxedStrategy<Value> {
    prop_oneof![
        4 => arb_number(),
        2 => arb_datetime(),
        1 => prop::sample::select(vec!["", "1", "a"]).prop_map(|s| Value::Str(s.to_string())),
        1 => Just(Value::Null),
    ]
    .prop_recursive(2, 8, 3, |inner| {
        prop::collection::vec(inner, 0..3).prop_map(Value::Tuple)
    })
    .boxed()
}

/// Any value, containers included: the shared generator's lists and records,
/// and lists, tuples, sets and expression-built dicts of numbers and datetimes.
fn arb_any() -> BoxedStrategy<Value> {
    let leaf = prop_oneof![3 => arb_hashable(), 1 => arb_value()];
    prop_oneof![
        3 => leaf.clone(),
        1 => prop::collection::vec(leaf.clone(), 0..4).prop_map(Value::List),
        1 => prop::collection::vec(arb_hashable(), 0..4).prop_map(|items| {
            Value::Set(Box::new(PySet::from_items(items).expect("hashable items")))
        }),
        1 => prop::collection::vec((arb_hashable(), leaf.clone()), 0..4).prop_map(|pairs| {
            let mut dict = PyDict::new();
            for (k, v) in pairs {
                dict.insert(k, v).expect("hashable key");
            }
            Value::Dict(Box::new(dict))
        }),
        1 => prop::collection::vec((prop::sample::select(vec!["a", "b"]), leaf), 0..3)
            .prop_map(|pairs| {
                Value::Map(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
            }),
    ]
    .boxed()
}

/// True when a NaN float sits anywhere in `v` (a complex part, a container item,
/// a dict key).
fn contains_nan(v: &Value) -> bool {
    match v {
        Value::Float(f) => f.is_nan(),
        Value::Complex(z) => z.re.is_nan() || z.im.is_nan(),
        Value::List(items) | Value::Tuple(items) => items.iter().any(contains_nan),
        Value::Map(m) => m.values().any(contains_nan),
        Value::Set(s) => s.iter().any(contains_nan),
        Value::Dict(d) => d.iter().any(|(k, v)| contains_nan(k) || contains_nan(v)),
        _ => false,
    }
}

fn is_number(v: &Value) -> bool {
    matches!(
        v,
        Value::Bool(_)
            | Value::Int(_)
            | Value::BigInt(_)
            | Value::Float(_)
            | Value::Decimal(_)
            | Value::Complex(_)
    )
}

// ── Laws ─────────────────────────────────────────────────────────────────────

proptest! {
    #![proptest_config(config(512))]

    /// Symmetry: `a == b` exactly when `b == a`, NaN and mixed types included.
    #[test]
    fn py_eq_is_symmetric(a in arb_any(), b in arb_any()) {
        prop_assert_eq!(a.py_eq(&b), b.py_eq(&a), "{:?} vs {:?}", a, b);
    }

    /// Reflexivity: every value without a NaN in it equals a copy of itself.
    #[test]
    fn py_eq_is_reflexive_except_nan(a in arb_any()) {
        if !contains_nan(&a) {
            prop_assert!(a.py_eq(&a.clone()), "not reflexive: {:?}", a);
        }
    }

    /// A NaN float, or a complex number with a NaN part, equals nothing, itself
    /// included (`nan == nan` is `False`: `==` on two floats has no identity
    /// shortcut, only container comparison does).
    #[test]
    fn nan_equals_nothing(b in arb_any(), choice in 0u8..4) {
        let nan = match choice {
            0 => Value::Float(f64::NAN),
            1 => Value::Float(-f64::NAN),
            2 => complex(f64::NAN, 0.0),
            _ => complex(1.0, f64::NAN),
        };
        prop_assert!(!nan.py_eq(&b), "{:?} == {:?}", nan, b);
        prop_assert!(!b.py_eq(&nan), "{:?} == {:?}", b, nan);
        prop_assert!(!nan.py_eq(&nan.clone()));
    }

    /// Transitivity among numbers: Python compares `bool`, `int`, `float`,
    /// `Decimal` and `complex` exactly, never through a rounding conversion,
    /// so equality is transitive across all of them.
    #[test]
    fn py_eq_is_transitive_on_numbers((a, b, c) in arb_close_numbers()) {
        if a.py_eq(&b) && b.py_eq(&c) {
            prop_assert!(a.py_eq(&c), "{:?} == {:?} == {:?} but not {:?} == {:?}", a, b, c, a, c);
        }
    }

    /// The same over arbitrary numbers (mostly unequal; catches a spurious
    /// equality between far-apart values).
    #[test]
    fn py_eq_is_transitive_on_any_numbers(a in arb_number(), b in arb_number(), c in arb_number()) {
        if a.py_eq(&b) && b.py_eq(&c) {
            prop_assert!(a.py_eq(&c), "{:?} == {:?} == {:?} but not {:?} == {:?}", a, b, c, a, c);
        }
    }

    /// Two hashable values without NaN are one dict key / set member exactly
    /// when they are `==` (Python's lookup is hash, then `==`; equal values
    /// must hash alike). Checked for numbers, datetimes and tuples of them.
    #[test]
    fn py_key_agrees_with_py_eq(a in arb_hashable(), b in arb_hashable()) {
        if !contains_nan(&a) && !contains_nan(&b) {
            let same_key = a.py_key().expect("hashable") == b.py_key().expect("hashable");
            prop_assert_eq!(same_key, a.py_eq(&b), "{:?} vs {:?}", a, b);
        }
    }

    /// Numbers equal to 0 or 1 (in any representation) equal `False` / `True`.
    #[test]
    fn bool_coherence(a in arb_number()) {
        if is_number(&a) && !contains_nan(&a) {
            prop_assert_eq!(a.py_eq(&Value::Bool(true)), a.py_eq(&Value::Int(1)));
            prop_assert_eq!(a.py_eq(&Value::Bool(false)), a.py_eq(&Value::Int(0)));
        }
    }
}

/// `True == 1 == 1.0 == Decimal(1) == 1+0j` and `False == 0 == 0.0 == -0.0 ==
/// Decimal(0) == 0j`, pairwise; `True` equals no other integer; `None` equals
/// no number.
#[test]
fn bool_int_float_decimal_complex_coherence() {
    let ones = [
        Value::Bool(true),
        Value::Int(1),
        Value::Float(1.0),
        dec("1"),
        dec("1.00"),
        complex(1.0, 0.0),
        complex(1.0, -0.0),
    ];
    let zeros = [
        Value::Bool(false),
        Value::Int(0),
        Value::Float(0.0),
        Value::Float(-0.0),
        dec("0"),
        dec("-0E+3"),
        complex(0.0, 0.0),
        complex(-0.0, -0.0),
    ];
    for family in [&ones[..], &zeros[..]] {
        for a in family {
            for b in family {
                assert!(a.py_eq(b), "{a:?} != {b:?}");
            }
        }
    }
    for a in &ones {
        for b in &zeros {
            assert!(!a.py_eq(b), "{a:?} == {b:?}");
        }
    }
    for k in [-1, 2, 10, i64::MAX, i64::MIN] {
        assert!(!Value::Bool(true).py_eq(&Value::Int(k)));
        assert!(!Value::Bool(false).py_eq(&Value::Int(k)));
        assert!(!Value::Bool(true).py_eq(&Value::Float(k as f64)));
    }
    for v in ones.iter().chain(&zeros) {
        assert!(!Value::Null.py_eq(v));
    }
}

/// `Decimal(1) == 1+0j` is `True` in CPython (`Decimal` compares with a complex
/// of zero imaginary part through its real part, exactly), as is
/// `Decimal(1) == 1 == 1+0j`.
#[test]
fn decimal_equals_a_complex_with_zero_imaginary_part() {
    assert!(dec("1").py_eq(&complex(1.0, 0.0)));
    assert!(complex(1.0, 0.0).py_eq(&dec("1")));
    assert!(dec("0.5").py_eq(&complex(0.5, -0.0)));
    assert!(dec("1180591620717411303424").py_eq(&complex(1_180_591_620_717_411_303_424.0, 0.0)));
    // `Decimal("0.1")` is not the float `0.1`, so not `0.1+0j` either.
    assert!(!dec("0.1").py_eq(&complex(0.1, 0.0)));
    assert!(!dec("1").py_eq(&complex(1.0, 1.0)));
    assert!(!dec("1").py_eq(&complex(f64::NAN, 0.0)));
}

/// `-1j == 0-1j` (`complex(-0.0, -1.0) == complex(0.0, -1.0)`), so CPython's
/// `len({-1j, 0-1j})` is 1: a zero part is one key whatever its sign.
#[test]
fn complex_keys_ignore_the_sign_of_a_zero_part() {
    let pairs = [
        (complex(-0.0, -1.0), complex(0.0, -1.0)),
        (complex(1.0, -0.0), complex(1.0, 0.0)),
        (complex(-0.0, 0.0), complex(0.0, -0.0)),
    ];
    for (a, b) in pairs {
        assert!(a.py_eq(&b));
        assert_eq!(a.py_key(), b.py_key(), "{a:?} vs {b:?}");
    }
}

fn timestamp(text: &str) -> Value {
    Value::Temporal(Temporal::from_yaml_timestamp(text).expect("valid timestamp"))
}

/// Aware datetimes are equal when they are the same instant, whatever their
/// offsets (CPython compares `utcoffset()`-adjusted values; PyYAML builds
/// `2001-12-14 21:59:43-05:00` with a fixed-offset `timezone`). A naive
/// datetime never equals an aware one, nor a date a datetime.
#[test]
fn aware_datetimes_compare_by_instant() {
    let a = timestamp("2001-12-14 21:59:43-05:00");
    let b = timestamp("2001-12-15T02:59:43Z");
    let naive = timestamp("2001-12-15 02:59:43");
    let date = timestamp("2001-12-15");
    assert!(a.py_eq(&b));
    assert_eq!(a.py_key(), b.py_key());
    assert!(!a.py_eq(&naive));
    assert_ne!(a.py_key(), naive.py_key());
    assert!(!naive.py_eq(&date));
    assert!(!timestamp("2001-12-15 00:00:00").py_eq(&date));
    assert!(!a.py_eq(&timestamp("2001-12-14 21:59:43+05:00")));

    // The same through the expression evaluator: upstream gives `True` for
    // `a == b`, `[a] == [b]` and `{a: 1} == {b: 1}` and `False` for `a != b`
    // (checked against linkml-map 0.6.0 with these timestamps in a YAML row).
    let vars: Bindings = IndexMap::from([("a".to_string(), a), ("b".to_string(), b)]);
    for (expr, want) in [("a == b", true), ("a != b", false), ("[a] == [b]", true)] {
        assert_eq!(
            eval_expr_with_mapping(expr, &vars).expect(expr),
            Value::Bool(want),
            "{expr}"
        );
    }
}

/// CPython: `x = float("nan"); [x] == [x]` is `True`, because list comparison
/// checks identity before `==`. Every NaN PyYAML or `json.loads` reads is one
/// shared object (`SafeConstructor.nan_value`, `json.decoder.NaN`), so upstream
/// gives `True` for `[b] == [b]` and `a == [b]` on a row `{a: [.nan], b: .nan}`
/// (checked against linkml-map 0.6.0, both evaluators), while
/// `[float('nan')] == [float('nan')]` is `False`. The port keeps which object a
/// NaN is in its payload (`pynum::nan`); `b` here is one `float("nan")` object.
/// A bare `f64::NAN` has payload zero, an object the port does not track, and
/// is identical to nothing.
#[test]
fn same_nan_object_in_lists_is_equal() {
    let b = Value::Float(linkml_map_core::pynum::nan::new_float(f64::NAN));
    let vars: Bindings = IndexMap::from([
        ("b".to_string(), b.clone()),
        ("a".to_string(), Value::List(vec![b, Value::Float(1.0)])),
        ("u".to_string(), Value::Float(f64::NAN)),
    ]);
    for (expr, want) in [
        ("[b] == [b]", true),
        ("b == b", false),
        ("b in a", true),
        ("a == a", true),
        ("(b,) == (b,)", true),
        ("{'k': b} == {'k': b}", true),
        ("[b] != [b]", false),
        ("[b + 0] == [b]", false),
        ("[-b] == [b]", false),
        ("[abs(b)] == [b]", false),
        ("[float(b)] == [b]", true),
        ("[max(a)] == [b]", true),
        ("b is b", true),
        ("[float('nan')] == [float('nan')]", false),
        ("[u] == [u]", false),
    ] {
        assert_eq!(
            eval_expr_with_mapping(expr, &vars).expect(expr),
            Value::Bool(want),
            "{expr}"
        );
    }
}
