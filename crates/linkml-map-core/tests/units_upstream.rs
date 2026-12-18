//! Differential test of `linkml_map_core::engine::units` against upstream.
//!
//! `tests/units/units_cases.json` holds `[value, from_unit, to_unit, system,
//! outcome]` cases with what upstream linkml-map 0.6.0's `convert_units` did,
//! in one Python process, in file order (regenerate with
//! `tests/units/generate.py` under the upstream venv). Every case must convert
//! to the same bits, or fail with the same exception and the same message, as
//! upstream. The cases are replayed in order in one process too, as pint's
//! registries remember the prefixed units they have met.
//!
//! [`UNMATCHABLE`] lists what the port does not follow, with the reason; no
//! case of the corpus is among them.

use linkml_map_core::engine::units::convert_units;
use linkml_map_core::schema::UnitSystem;
use serde_json::Value as Json;

/// Inputs on which the port does not do what upstream does, and why. None of
/// them is in the corpus; each is an input class, not a unit spelling.
pub const UNMATCHABLE: &[(&str, &str)] = &[
    (
        "a pint expression whose evaluation recurses more than ~900 frames deep, \
         e.g. 1000 nested parentheses",
        "Python's RecursionError depends on the interpreter's stack, not on the \
         expression; the port raises RecursionError from a fixed depth",
    ),
    (
        "an exponent or magnitude past 20,000 bits, e.g. `m**9**9**9` or `10+99999999`",
        "CPython computes the integer, for minutes and gigabytes, then fails to print \
         it or to make it a float; the port knows the result is too large without \
         computing it and raises the same exception, unless CPython would run out of \
         memory first (MemoryError)",
    ),
    (
        "a NaN unit exponent reaching pint's root-unit cancellation, e.g. `m**nan / m`",
        "pint loops for ever (NaN never compares); the port stops and reports \
         NotImplementedError",
    ),
    (
        "a pint expression with a coding cookie (`# -*- coding: latin-1 -*-`), or with \
         an f-string replacement field (`f'{m}'`, also unclosed: `f'{`)",
        "Python's tokenizer re-decodes the source, or tokenizes the field as code (and \
         reports TokenError or SyntaxError from inside it); the port reports \
         NotImplementedError instead. No unit is written so.",
    ),
];

/// Replays one `[value, from, to, system, outcome]` case; `Some(description)`
/// when the port's answer differs from upstream's.
fn check_case(case: &Json) -> Option<String> {
    let value = case[0].as_f64().unwrap();
    let (from, to) = (case[1].as_str().unwrap(), case[2].as_str().unwrap());
    let system = match case[3].as_str().unwrap() {
        "ucum" => UnitSystem::Ucum,
        "other" => UnitSystem::Other,
        "iec" => UnitSystem::Iec61360,
        other => panic!("unknown system {other}"),
    };
    let outcome = &case[4];
    let got = convert_units(value, from, to, system);
    let ok = match (outcome.get("ok").and_then(Json::as_str), &got) {
        (Some(want), Ok(v)) => {
            let want = match want {
                "nan" => f64::NAN,
                "inf" => f64::INFINITY,
                "-inf" => f64::NEG_INFINITY,
                w => w.parse::<f64>().unwrap(),
            };
            want.to_bits() == v.to_bits() || (want.is_nan() && v.is_nan())
        }
        (Some(_), Err(_)) | (None, Ok(_)) => false,
        (None, Err(e)) => {
            e.exception == outcome["err"].as_str().unwrap()
                && e.message == outcome["msg"].as_str().unwrap()
        }
    };
    (!ok).then(|| {
        format!("{value} {from:?} -> {to:?} ({system:?}): upstream {outcome}, rust {got:?}")
    })
}

#[test]
fn units_match_upstream_convert_units() {
    let cases: Vec<Json> =
        serde_json::from_str(include_str!("units/units_cases.json")).expect("valid JSON");
    let failures: Vec<String> = cases.iter().filter_map(check_case).collect();
    assert!(cases.len() > 4000, "only {} cases", cases.len());
    assert!(
        failures.is_empty(),
        "{} of {} cases differ from upstream:\n{}",
        failures.len(),
        cases.len(),
        failures.join("\n")
    );
}

/// Replays a differential file given in `UNITS_DIFF_CASES` (the same rows as
/// `units_cases.json`, with outcomes from a frozen upstream). Ignored by
/// default: run with `UNITS_DIFF_CASES=<file> cargo test -p linkml-map-core
/// --test units_upstream -- --ignored --nocapture`.
#[test]
#[ignore = "needs UNITS_DIFF_CASES=<rows file>"]
fn units_match_upstream_diff_file() {
    let path = std::env::var("UNITS_DIFF_CASES").expect("UNITS_DIFF_CASES is set");
    let text = std::fs::read_to_string(&path).expect("readable rows file");
    let cases: Vec<Json> = serde_json::from_str(&text).expect("valid JSON");
    let failures: Vec<String> = cases.iter().filter_map(check_case).collect();
    for f in &failures {
        println!("MISMATCH {f}");
    }
    println!("DIFF mismatches {} of {}", failures.len(), cases.len());
    assert!(failures.is_empty(), "{} mismatches", failures.len());
}
