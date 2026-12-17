//! Differential test of `linkml_map_core::engine::units` against upstream.
//!
//! `tests/units/units_cases.json` holds `[value, from_unit, to_unit, system,
//! outcome]` cases with what upstream linkml-map 0.6.0's `convert_units` did
//! (regenerate with `tests/units/generate.py` under the upstream venv). A unit
//! the Rust table supports must convert to the same bits, and fail with the
//! same exception and message, as upstream. The value may differ from
//! upstream's in its last bits (relative error at most `1e-14`): pint
//! multiplies the scales along each unit's definition chain in turn, and the
//! table holds one factor per unit. Each spelling the table does not
//! support is a coverage gap: upstream converts it or fails differently, and
//! the case is skipped when the gap list below names it.

use linkml_map_core::engine::units::convert_units;
use linkml_map_core::schema::UnitSystem;
use serde_json::Value as Json;

/// Spellings upstream's registry accepts but the Rust table does not.
const UCUM_GAPS: &[&str] = &["g/m2", "kg/m2", "mg/m/s", "umol/min"];
const PINT_GAPS: &[&str] = &["g/m2", "kg/m2", "mg/m/s", "umol/min"];

#[test]
fn units_match_upstream_convert_units() {
    let cases: Vec<Json> =
        serde_json::from_str(include_str!("units/units_cases.json")).expect("valid JSON");
    let mut failures = Vec::new();
    let mut checked = 0;
    let mut last_bit = 0;
    for case in &cases {
        let value = case[0].as_f64().unwrap();
        let (from, to) = (case[1].as_str().unwrap(), case[2].as_str().unwrap());
        let (system, gaps) = match case[3].as_str().unwrap() {
            "ucum" => (UnitSystem::Ucum, UCUM_GAPS),
            "other" => (UnitSystem::Other, PINT_GAPS),
            "iec" => (UnitSystem::Iec61360, &[][..]),
            other => panic!("unknown system {other}"),
        };
        if gaps.contains(&from) || gaps.contains(&to) {
            continue;
        }
        checked += 1;
        let outcome = &case[4];
        let got = convert_units(value, from, to, system);
        let ok = match (outcome.get("ok").and_then(Json::as_str), &got) {
            (Some(want), Ok(v)) => {
                let want = want.parse::<f64>().unwrap();
                if want.to_bits() != v.to_bits() {
                    last_bit += 1;
                }
                (want - v).abs() <= want.abs() * 1e-14
            }
            (Some(_), Err(_)) | (None, Ok(_)) => false,
            (None, Err(e)) => {
                let class = outcome["err"].as_str().unwrap();
                let msg = outcome["msg"].as_str().unwrap();
                e.exception == class
                    && if class == "InvalidUcumError" {
                        // Upstream adds where lark's parser stopped.
                        msg.starts_with(&format!("{}: ", e.message))
                    } else {
                        e.message == msg
                    }
            }
        };
        if !ok {
            failures.push(format!(
                "{value} {from:?} -> {to:?} ({system:?}): upstream {outcome}, rust {got:?}"
            ));
        }
    }
    assert!(checked > 3000, "only {checked} cases checked");
    eprintln!("{last_bit} of {checked} converted values differ from upstream in the last bits");
    assert!(
        failures.is_empty(),
        "{} of {checked} cases differ from upstream:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
