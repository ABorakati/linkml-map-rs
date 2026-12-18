//! Unit conversion: upstream `linkml_map.functions.unit_conversion`.
//!
//! Upstream's `convert_units(magnitude, from_unit, to_unit, system)` hands the
//! units to pint 0.25.3: for UCUM (`ucum_code`, and every unit given only by
//! the spec or by a structured value) through ucumvert 0.3.2's
//! `PintUcumRegistry`, otherwise to pint's default `UnitRegistry`; an
//! `iec61360code` unit has no registry. This module does what those libraries
//! do, from their own definitions:
//!
//! - [`tables`] is generated from the loaded registries and grammar by
//!   `tests/units/gen_tables.py`: every unit, prefix and dimension definition
//!   of both registries, the UCUM grammar's atoms, and the quantity ucumvert
//!   builds for each atom.
//! - [`ucum`] parses a UCUM code as lark's Earley parser parses ucumvert's
//!   grammar, with the same `InvalidUcumError` message, and transforms it into
//!   a pint quantity as `UcumToPintTransformer` does.
//! - [`tokenize`] and [`pinteval`] parse a pint unit expression: CPython 3.12's
//!   tokenizer, pint's string preprocessor and its expression evaluator.
//! - [`registry`] resolves unit names (prefixes, plurals) and computes
//!   dimensionalities, root units and conversions as pint's registry does,
//!   offset and logarithmic units included, keeping pint's memory of the
//!   units it has seen.
//! - [`num`] is the Python arithmetic all of that runs on: `int`, `float` and
//!   `complex`, with Python's results and exceptions.
//!
//! So a unit parses here exactly when it parses upstream, a conversion gives
//! the same bits (pint's factor, in pint's order of operations), and a failure
//! raises the same exception with the same message. What this does not
//! follow is listed in `tests/units_upstream.rs` (`UNMATCHABLE`), each with
//! its reason: they are inputs on which upstream exhausts its resources or
//! never returns, and Python features no unit expression needs (coding
//! cookies, f-string fields).
//!
//! # Extension: molecular weight and valence
//! [`convert_checked_ex`] also takes a `molecular_weight` and a `valence`, from
//! the engine's own `UnitConversionConfiguration` fields (upstream has neither),
//! and bridges mass, amount of substance and equivalents with them. The bridge
//! applies only where upstream would raise `DimensionalityError` (or, with a
//! valence, where the units differ in equivalents against moles, which ucumvert
//! treats as equal), and only when the dimensions differ by exactly one
//! substance dimension for another, which the verified
//! [`check_conversion_with_bridge`] must authorise. It never makes a unit parse.

mod num;
mod pinteval;
mod registry;
#[rustfmt::skip]
#[allow(clippy::approx_constant, clippy::unreadable_literal, clippy::excessive_precision)]
mod tables;
mod tokenize;
mod ucum;

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, PoisonError};

use linkml_map_verified::unit_dimensions::{
    BridgeKind, ConversionPlan, Dimension, check_conversion_with_bridge,
};

use crate::schema::UnitSystem;
use num::{Num, PyErr};
use registry::{Container, Failure, RegKind, Registry};

/// Why a conversion could not be performed. Mirrors the two Python error
/// classes the upstream suite distinguishes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConvError {
    /// A unit does not parse, or the conversion fails for another reason that
    /// is not a dimension mismatch (an offset unit as the source, an IEC 61360
    /// unit).
    Undefined(String),
    /// Both units parse but in different dimensions (`DimensionalityError`),
    /// including molar↔mass (no molecular weight in the token).
    Dimensionality(String, String),
}

/// A failed upstream `convert_units` call: the Python exception class and
/// `str(exception)`, which `_slot_error_context` makes the `TransformationError`
/// message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitError {
    /// The exception class, e.g. `UndefinedUnitError`, `InvalidUcumError`,
    /// `DimensionalityError`, `OffsetUnitCalculusError`, `VisitError`,
    /// `NotImplementedError`.
    pub exception: &'static str,
    /// `str(exception)`.
    pub message: String,
    /// The [`ConvError`] the engine reports for it.
    conv: ConvError,
}

impl UnitError {
    fn undefined(exception: &'static str, message: String, unit: &str) -> Self {
        Self {
            exception,
            message,
            conv: ConvError::Undefined(unit.to_string()),
        }
    }

    fn raised(e: PyErr, unit: &str) -> Self {
        Self::undefined(e.class, e.msg, unit)
    }

    /// A unit expression this port does not evaluate as Python would (see the
    /// module documentation).
    fn unsupported(unit: &str) -> Self {
        Self::undefined(
            "NotImplementedError",
            format!("unit expression not supported by linkml-map-rs: {unit}"),
            unit,
        )
    }

    fn failure(f: Failure, unit: &str) -> Self {
        match f {
            Failure::Raised(e) => Self::raised(e, unit),
            Failure::Unsupported => Self::unsupported(unit),
        }
    }
}

impl std::fmt::Display for UnitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// How a conversion that passed every check computes its value.
#[derive(Debug, Clone)]
enum Conversion {
    /// Equal units: pint returns the value itself.
    Identity,
    /// `value * factor` (`float(factor)` may itself fail).
    Factor(Result<f64, PyErr>),
    /// pint's conversion with an offset or logarithmic unit, done per value.
    NonMultiplicative(registry::NonMultiplicative),
    /// The engine's bridge: `value * from * multiplier / to`, with the root
    /// factors of both units.
    Bridge(BridgeKind, f64, f64),
}

/// What `convert_units(value, from_unit, to_unit, system)` does with a pair of
/// units, worked out once.
#[derive(Debug, Clone)]
struct Plan {
    /// The registry's generation when the plan was made: a plan made before
    /// pint defined another prefixed unit is made again.
    generation: u64,
    /// Up to and including `parse_units(from_unit)`: the normalised units (the
    /// codes themselves outside UCUM) and the source units.
    source: Result<(String, String, Container), UnitError>,
    /// The offset unit check of `magnitude * from_unit_q` (unless the
    /// magnitude is 1).
    offset: Option<UnitError>,
    /// `quantity.to(to_unit)`: worked out the first time a value gets there.
    target: Option<Result<Conversion, UnitError>>,
}

type PlanKey = (RegKind, bool, bool);

/// Plans by registry and bridge flags, then source and target unit.
type Plans = HashMap<PlanKey, HashMap<String, HashMap<String, Plan>>>;

static PLANS: LazyLock<Mutex<Plans>> = LazyLock::new(Mutex::default);

/// At most this many plans are kept per registry and bridge flags.
const MAX_PLANS: usize = 1 << 16;

/// `normalize_unit(unit, system)` then `ureg.parse_units(from_unit)`.
fn plan_source(reg: &mut Registry, from_unit: &str, to_unit: &str) -> Plan {
    let mut plan = Plan {
        generation: 0,
        source: Err(UnitError::unsupported(from_unit)),
        offset: None,
        target: None,
    };
    let normalise = |reg: &mut Registry, unit: &str| -> Result<String, UnitError> {
        if reg.kind() != RegKind::Ucum {
            return Ok(unit.to_string());
        }
        // PARITY: functions/unit_conversion.py::normalize_unit catches pint's
        // UndefinedUnitError and lark's UnexpectedCharacters, but ucumvert
        // raises neither: a failure to parse is InvalidUcumError, and an error
        // in its transformer reaches upstream as lark's VisitError.
        match ucum::from_ucum(unit) {
            Ok(text) => Ok(text),
            Err(ucum::UcumError::Invalid(msg)) => {
                Err(UnitError::undefined("InvalidUcumError", msg, unit))
            }
            Err(ucum::UcumError::Raised(e)) => Err(UnitError::raised(e, unit)),
        }
    };
    plan.source = (|| {
        let from_norm = normalise(reg, from_unit)?;
        let to_norm = normalise(reg, to_unit)?;
        let src = match reg.parse_units(&from_norm) {
            Ok(src) => src,
            Err(Failure::Raised(e)) if e.class == "UndefinedUnitError" => {
                return Err(UnitError::undefined(
                    "UndefinedUnitError",
                    format!("Unknown source unit: {from_norm}"),
                    from_unit,
                ));
            }
            Err(f) => return Err(UnitError::failure(f, from_unit)),
        };
        Ok((from_norm, to_norm, src))
    })();
    if let Ok((_, _, src)) = &plan.source {
        // PARITY: `magnitude * from_unit_q` is `Unit.__mul__`, which builds
        // `Quantity(magnitude, unit)` unchecked for a magnitude of exactly 1
        // and otherwise multiplies, which pint refuses for an offset or
        // logarithmic unit.
        plan.offset = match reg.has_non_multiplicative(src) {
            Ok(false) => None,
            Ok(true) => Some(match src.to_str() {
                Ok(units) => UnitError::undefined(
                    "OffsetUnitCalculusError",
                    registry::offset_error_message(&[units]),
                    from_unit,
                ),
                Err(e) => UnitError::raised(e, from_unit),
            }),
            Err(f) => Some(UnitError::failure(f, from_unit)),
        };
    }
    plan
}

/// The bridge between `src` and `dst`, if the engine's extension applies:
/// their dimensions (with equivalents apart from moles when there is a
/// valence) differ by one substance dimension for another, which
/// [`check_conversion_with_bridge`] authorises.
fn bridge(
    reg: &mut Registry,
    src: &Container,
    dst: &Container,
    has_mw: bool,
    has_valence: bool,
) -> Result<Option<Conversion>, Failure> {
    if !(has_mw || has_valence) || reg.non_multiplicative(src)? || reg.non_multiplicative(dst)? {
        return Ok(None);
    }
    let dims = |reg: &mut Registry, c: &Container| -> Result<Container, Failure> {
        Ok(if has_valence {
            reg.dimensionality_with_equivalents(c)?
        } else {
            reg.dimensionality(c)?
        })
    };
    let (f, t) = (dims(reg, src)?, dims(reg, dst)?);
    let substance = |name: &str| match name {
        "[mass]" => Some(Dimension::Mass),
        "[substance]" => Some(Dimension::AmountOfSubstance),
        "[equivalents]" => Some(Dimension::Equivalents),
        _ => None,
    };
    let diff = f.combine(&t, true)?;
    let [(a, ea), (b, eb)] = diff.0.as_slice() else {
        return Ok(None);
    };
    // `diff` is from / to: the source's substance has exponent 1 there.
    let (from_name, to_name) = match (ea.is_one(), eb.is_one()) {
        (true, false) if eb.is_minus_one() => (a, b),
        (false, true) if ea.is_minus_one() => (b, a),
        _ => return Ok(None),
    };
    let (Some(from_dim), Some(to_dim)) = (substance(from_name), substance(to_name)) else {
        return Ok(None);
    };
    let single = |c: &Container, own: &str, other: &str| {
        c.get(own).is_some_and(Num::is_one) && c.get(other).is_none()
    };
    if !(single(&f, from_name, to_name) && single(&t, to_name, from_name)) {
        return Ok(None);
    }
    // The two substance dimensions differ, so the plan is a bridge or none.
    let Ok(ConversionPlan::Bridge(kind)) =
        check_conversion_with_bridge(from_dim, to_dim, has_mw, has_valence)
    else {
        return Ok(None);
    };
    let factor = |reg: &mut Registry, c: &Container| -> Result<Option<f64>, Failure> {
        Ok(reg.root_units(c)?.0.and_then(|f| f.as_f64()))
    };
    match (factor(reg, src)?, factor(reg, dst)?) {
        (Some(from), Some(to)) => Ok(Some(Conversion::Bridge(kind, from, to))),
        _ => Ok(None),
    }
}

/// `quantity.to(to_unit)`, up to the value.
fn plan_target(
    reg: &mut Registry,
    from_unit: &str,
    to_unit: &str,
    (from_norm, to_norm, src): &(String, String, Container),
    (has_mw, has_valence): (bool, bool),
) -> Result<Conversion, UnitError> {
    let dst = match reg.parse_units(to_norm) {
        Ok(dst) => dst,
        Err(Failure::Raised(e)) if e.class == "UndefinedUnitError" => {
            // PARITY: functions/unit_conversion.py::convert_units names
            // `from_unit` in its "Unknown target unit" message.
            return Err(UnitError::undefined(
                "UndefinedUnitError",
                format!("Unknown target unit: {from_norm}"),
                to_unit,
            ));
        }
        Err(f) => return Err(UnitError::failure(f, to_unit)),
    };
    let dimensionality = || UnitError {
        exception: "DimensionalityError",
        message: format!("Cannot convert from {from_norm} to {to_norm}"),
        conv: ConvError::Dimensionality(from_unit.to_string(), to_unit.to_string()),
    };
    let check = |r: Result<Conversion, Failure>| match r {
        Err(Failure::Raised(e)) if e.class == "DimensionalityError" => Err(dimensionality()),
        Err(f) => Err(UnitError::failure(f, from_unit)),
        Ok(c) => Ok(c),
    };
    let upstream = check(reg.plan_convert(src, &dst).map(|p| match p {
        registry::ConvPlan::Identity => Conversion::Identity,
        registry::ConvPlan::Factor(f) => Conversion::Factor(f),
        registry::ConvPlan::NonMultiplicative(steps) => Conversion::NonMultiplicative(steps),
    }));
    let mut bridged = || {
        bridge(reg, src, &dst, has_mw, has_valence).map_err(|f| UnitError::failure(f, from_unit))
    };
    match upstream {
        Err(e) if e.exception == "DimensionalityError" => Ok(bridged()?.ok_or(e)?),
        // With a valence, equivalents and moles differ, which ucumvert's
        // dimensions do not tell apart.
        Ok(c) if has_valence => Ok(bridged()?.unwrap_or(c)),
        other => other,
    }
}

/// The conversion `convert_units` makes of `value` between the units, from
/// their plan (made, or made again, as needed).
fn conversion(
    kind: RegKind,
    from_unit: &str,
    to_unit: &str,
    flags: (bool, bool),
    value: f64,
) -> Result<Conversion, UnitError> {
    let mut plans = PLANS.lock().unwrap_or_else(PoisonError::into_inner);
    let by_from = plans.entry((kind, flags.0, flags.1)).or_default();
    let generation = registry::generation(kind);
    let fresh = by_from
        .get(from_unit)
        .and_then(|m| m.get(to_unit))
        .is_some_and(|p| p.generation == generation);
    if !fresh {
        let mut reg = Registry::lock(kind);
        let generation = registry::generation(kind);
        let mut plan = plan_source(&mut reg, from_unit, to_unit);
        plan.generation = generation;
        if by_from.values().map(HashMap::len).sum::<usize>() >= MAX_PLANS {
            by_from.clear();
        }
        by_from
            .entry(from_unit.to_string())
            .or_default()
            .insert(to_unit.to_string(), plan);
    }
    let Some(plan) = by_from.get_mut(from_unit).and_then(|m| m.get_mut(to_unit)) else {
        return Err(UnitError::unsupported(from_unit));
    };
    let source = plan.source.as_ref().map_err(Clone::clone)?;
    if let Some(e) = &plan.offset
        && value != 1.0
    {
        return Err(e.clone());
    }
    if let Some(target) = &plan.target {
        return target.clone();
    }
    let mut reg = Registry::lock(kind);
    let target = plan_target(&mut reg, from_unit, to_unit, source, flags);
    plan.target = Some(target.clone());
    target
}

fn convert_core(
    value: f64,
    from_unit: &str,
    to_unit: &str,
    system: UnitSystem,
    molecular_weight: Option<f64>,
    valence: Option<f64>,
) -> Result<f64, UnitError> {
    let kind = match system {
        UnitSystem::Ucum => RegKind::Ucum,
        UnitSystem::Other => RegKind::Default,
        // PARITY: get_unit_registry has no IEC 61360 registry
        // (`"iec61360" not in dir(ureg.sys)`), so it raises NotImplementedError
        // for every conversion.
        UnitSystem::Iec61360 => {
            return Err(UnitError::undefined(
                "NotImplementedError",
                "Unknown unit system: UnitSystem.IEC61360".to_string(),
                from_unit,
            ));
        }
    };
    let mw = molecular_weight.filter(|&v| v > 0.0);
    let val = valence.filter(|&v| v > 0.0);
    let conversion = conversion(
        kind,
        from_unit,
        to_unit,
        (mw.is_some(), val.is_some()),
        value,
    )?;
    match conversion {
        Conversion::Identity => Ok(value),
        Conversion::Factor(Ok(f)) => Ok(value * f),
        Conversion::Factor(Err(e)) => Err(UnitError::raised(e, from_unit)),
        Conversion::NonMultiplicative(steps) => match steps.apply(Num::Float(value)) {
            Ok(n) => n.as_f64().ok_or_else(|| UnitError::unsupported(from_unit)),
            Err(f) => Err(UnitError::failure(f, from_unit)),
        },
        Conversion::Bridge(kind, from, to) => {
            let multiplier = match kind {
                BridgeKind::MassToAmount => 1.0 / mw.unwrap_or(f64::NAN),
                BridgeKind::AmountToMass => mw.unwrap_or(f64::NAN),
                BridgeKind::EquivalentsToAmount => 1.0 / val.unwrap_or(f64::NAN),
                BridgeKind::AmountToEquivalents => val.unwrap_or(f64::NAN),
                BridgeKind::MassToEquivalents => val.unwrap_or(f64::NAN) / mw.unwrap_or(f64::NAN),
                BridgeKind::EquivalentsToMass => mw.unwrap_or(f64::NAN) / val.unwrap_or(f64::NAN),
            };
            Ok(value * from * multiplier / to)
        }
    }
}

/// Upstream `functions.unit_conversion.convert_units(value, from_unit,
/// to_unit, system)`: the converted magnitude, or the exception upstream
/// raises, with its message.
///
/// Unlike [`convert_checked`], equal units are looked up too (upstream's
/// `perform_unit_conversion` skips the call for them, not `convert_units`).
///
/// # Errors
/// A [`UnitError`] naming the exception upstream raises, with its message.
pub fn convert_units(
    value: f64,
    from_unit: &str,
    to_unit: &str,
    system: UnitSystem,
) -> Result<f64, UnitError> {
    convert_core(value, from_unit, to_unit, system, None, None)
}

/// [`convert_units`] with the engine's molecular-weight / valence bridge
/// ([`convert_checked_ex`]): what the engine raises, with upstream's exception
/// class and message.
///
/// # Errors
/// As [`convert_units`]; a bridged conversion fails only as it would without
/// the bridge.
pub fn convert_units_bridged(
    value: f64,
    from_unit: &str,
    to_unit: &str,
    system: UnitSystem,
    molecular_weight: Option<f64>,
    valence: Option<f64>,
) -> Result<f64, UnitError> {
    convert_core(value, from_unit, to_unit, system, molecular_weight, valence)
}

/// Convert `value` from `from_unit` to `to_unit`, distinguishing failure modes.
///
/// `Ok(converted)` when both units parse and are dimensionally compatible
/// (identity `from == to` returns the value unchanged); otherwise a
/// [`ConvError`] naming the offending unit(s).
///
/// # Errors
/// As [`convert_units`], as a [`ConvError`].
pub fn convert_checked(
    value: f64,
    from_unit: &str,
    to_unit: &str,
    system: UnitSystem,
) -> Result<f64, ConvError> {
    convert_checked_ex(value, from_unit, to_unit, system, None, None)
}

/// Like [`convert_checked`] but accepts an analyte `molecular_weight` (g/mol)
/// and/or ion `valence`, enabling substance-specific bridges that are otherwise
/// dimensionally incompatible:
/// - **molar ↔ mass** via `molecular_weight` (e.g. glucose `mg/dL` ↔ `mmol/L`),
/// - **equivalents ↔ molar** via `valence` (e.g. `meq/L` ↔ `mmol/L`),
/// - **equivalents ↔ mass** when both are given.
///
/// It never makes a unit spelling parse that upstream rejects.
///
/// # Errors
/// As [`convert_units_bridged`], as a [`ConvError`].
pub fn convert_checked_ex(
    value: f64,
    from_unit: &str,
    to_unit: &str,
    system: UnitSystem,
    molecular_weight: Option<f64>,
    valence: Option<f64>,
) -> Result<f64, ConvError> {
    if from_unit == to_unit {
        return Ok(value);
    }
    convert_core(value, from_unit, to_unit, system, molecular_weight, valence).map_err(|e| e.conv)
}

/// Convert `value` from `from_unit` to `to_unit` as UCUM codes.
///
/// Returns `Some(converted)` when both units parse and are dimensionally
/// compatible, `None` otherwise. Identity (`from == to`) returns the value
/// unchanged. Use [`convert_checked`] to pass an explicit unit system.
pub fn convert(value: f64, from_unit: &str, to_unit: &str) -> Option<f64> {
    convert_checked(value, from_unit, to_unit, UnitSystem::Ucum).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-6, "expected {b}, got {a}");
    }

    #[test]
    fn length_cm_to_m() {
        approx(convert(100.0, "cm", "m").unwrap(), 1.0);
        approx(convert(1.0, "m", "cm").unwrap(), 100.0);
    }

    #[test]
    fn length_inch_to_cm() {
        approx(convert(1.0, "[in_i]", "cm").unwrap(), 2.54);
        let pint = |from| convert_checked(1.0, from, "cm", UnitSystem::Other);
        approx(pint("in").unwrap(), 2.54);
        approx(pint("inch").unwrap(), 2.54);
    }

    #[test]
    fn mass_mg_to_g() {
        approx(convert(2500.0, "mg", "g").unwrap(), 2.5);
        approx(convert(1.0, "kg", "g").unwrap(), 1000.0);
    }

    #[test]
    fn temperature_from_kelvin() {
        approx(convert(273.15, "K", "Cel").unwrap(), 0.0);
        approx(convert(310.15, "K", "[degF]").unwrap(), 98.6);
        let pint = |to| convert_checked(273.15, "K", to, UnitSystem::Other);
        approx(pint("degC").unwrap(), 0.0);
        approx(pint("degF").unwrap(), 32.0);
    }

    /// PARITY: upstream multiplies the magnitude by the parsed source unit and
    /// converts that with `.to()`, which pint refuses for an offset unit
    /// (`Cel`, `degC`, `degF`) as the source.
    #[test]
    fn an_offset_unit_cannot_be_the_source() {
        let err = convert_units(0.0, "Cel", "K", UnitSystem::Ucum).unwrap_err();
        assert_eq!(err.exception, "OffsetUnitCalculusError");
        assert_eq!(
            err.message,
            "Ambiguous operation with offset unit (degree_Celsius). See \
             https://pint.readthedocs.io/en/stable/user/nonmult.html for guidance."
        );
        assert!(convert(37.0, "Cel", "[degF]").is_none());
        assert!(convert_checked(37.0, "degF", "degC", UnitSystem::Other).is_err());
        // Before the target is even parsed (pint)...
        assert_eq!(
            convert_units(0.0, "degC", "pinknoodles", UnitSystem::Other)
                .unwrap_err()
                .exception,
            "OffsetUnitCalculusError"
        );
        // ...but a magnitude of exactly 1 converts.
        approx(convert(1.0, "Cel", "K").unwrap(), 274.15);
        assert_eq!(
            convert_units(1.0, "degC", "m", UnitSystem::Other)
                .unwrap_err()
                .message,
            "Cannot convert from degC to m"
        );
    }

    #[test]
    fn pressure_mmhg_to_kpa() {
        // 760 mmHg ≈ 101.325 kPa
        approx(convert(760.0, "mm[Hg]", "kPa").unwrap(), 101.325_014);
        approx(
            convert_checked(1.0, "mmHg", "Pa", UnitSystem::Other).unwrap(),
            133.322_387,
        );
    }

    #[test]
    fn ratio_mgdl_to_gl() {
        // 1 mg/dL = 0.01 g/L
        approx(convert(1.0, "mg/dL", "g/L").unwrap(), 0.01);
        // 100 mg/dL = 1 g/L
        approx(convert(100.0, "mg/dL", "g/L").unwrap(), 1.0);
    }

    #[test]
    fn ratio_mmol_per_l_to_umol_per_l() {
        approx(convert(1.0, "mmol/L", "umol/L").unwrap(), 1000.0);
    }

    #[test]
    fn unknown_unit_is_none() {
        assert!(convert(1.0, "smoots", "m").is_none());
        assert!(convert(1.0, "m", "frobnitz").is_none());
    }

    #[test]
    fn cross_dimension_is_none() {
        assert!(convert(1.0, "mg", "mL").is_none());
        assert!(convert(1.0, "Cel", "m").is_none());
    }

    #[test]
    fn molar_to_mass_is_none() {
        // mmol/L → mg/dL needs a molecular weight; we refuse.
        assert!(convert(5.0, "mmol/L", "mg/dL").is_none());
    }

    #[test]
    fn identity_passthrough() {
        approx(convert(42.5, "mg/dL", "mg/dL").unwrap(), 42.5);
    }

    #[test]
    fn time_year_to_month() {
        // 1 a == 12 mo exactly.
        approx(convert(10.0, "a", "mo").unwrap(), 120.0);
        approx(convert(24.0, "mo", "a").unwrap(), 2.0);
    }

    #[test]
    fn velocity_ratio_and_ucum_dot() {
        approx(convert(1.0, "m/s", "cm/s").unwrap(), 100.0);
        // UCUM dot-product form m.s-1 == m/s.
        approx(convert(1.0, "m.s-1", "cm.s-1").unwrap(), 100.0);
    }

    #[test]
    fn checked_distinguishes_error_kinds() {
        assert_eq!(
            convert_checked(1.0, "pinknoodles", "m", UnitSystem::Ucum),
            Err(ConvError::Undefined("pinknoodles".into()))
        );
        // m (length) → ml (volume): same-name-prefix but different dimension.
        assert!(matches!(
            convert_checked(1.0, "m", "ml", UnitSystem::Ucum),
            Err(ConvError::Dimensionality(_, _))
        ));
        // UCUM-only `mo` is undefined under the non-UCUM (pint) system, where
        // `a` is a year.
        assert_eq!(
            convert_checked(10.0, "a", "mo", UnitSystem::Other),
            Err(ConvError::Undefined("mo".into()))
        );
        // …but converts under UCUM.
        assert!(convert_checked(10.0, "a", "mo", UnitSystem::Ucum).is_ok());
    }

    #[test]
    fn medical_activity_enzyme_eq_counts() {
        // Enzyme activity: 1 kat = 6e7 U; 1 ukat = 60 U.
        approx(convert(6e7, "U", "kat").unwrap(), 1.0);
        approx(convert(1.0, "ukat", "U").unwrap(), 60.0);
        // Equivalents scale within.
        approx(convert(1.0, "eq", "meq").unwrap(), 1000.0);
        // Count concentrations (blood counts) as ratios.
        approx(convert(1.0, "10*12/L", "10*9/L").unwrap(), 1000.0);
        // Cross-dimension without a bridge is still refused.
        assert!(convert(1.0, "[IU]", "mg").is_none());
    }

    #[test]
    fn molar_mass_bridge_with_mw() {
        // Glucose MW 180.16 g/mol: 90 mg/dL ≈ 4.996 mmol/L.
        let f = convert_checked_ex(
            90.0,
            "mg/dL",
            "mmol/L",
            UnitSystem::Ucum,
            Some(180.16),
            None,
        )
        .unwrap();
        assert!((f - 4.996).abs() < 0.01, "got {f}");
        // Reverse: 5 mmol/L ≈ 90.08 mg/dL.
        let b = convert_checked_ex(5.0, "mmol/L", "mg/dL", UnitSystem::Ucum, Some(180.16), None)
            .unwrap();
        assert!((b - 90.08).abs() < 0.5, "got {b}");
        // Without molecular weight, the same conversion is a dimensionality error.
        assert!(matches!(
            convert_checked(1.0, "mg/dL", "mmol/L", UnitSystem::Ucum),
            Err(ConvError::Dimensionality(_, _))
        ));
    }

    #[test]
    fn equivalents_molar_bridge_with_valence() {
        // Na+ (valence 1): meq/L == mmol/L.
        approx(
            convert_checked_ex(140.0, "meq/L", "mmol/L", UnitSystem::Ucum, None, Some(1.0))
                .unwrap(),
            140.0,
        );
        // Ca2+ (valence 2): 2 meq/L = 1 mmol/L.
        approx(
            convert_checked_ex(2.0, "meq/L", "mmol/L", UnitSystem::Ucum, None, Some(2.0)).unwrap(),
            1.0,
        );
        // Without a valence `eq` is a mole, as in ucumvert.
        approx(convert(2.0, "meq/L", "mmol/L").unwrap(), 2.0);
        // The valence never makes a pint spelling parse in UCUM.
        assert_eq!(
            convert_checked_ex(2.0, "mEq/L", "mmol/L", UnitSystem::Ucum, None, Some(2.0)),
            Err(ConvError::Undefined("mEq/L".into()))
        );
    }

    /// PARITY: a spec or `ucum_code` unit is parsed by ucumvert's UCUM grammar,
    /// which rejects pint's names, with lark's position and context (values
    /// from upstream v0.6.0's `convert_units`).
    #[test]
    fn ucum_rejects_pint_spellings() {
        for (from, to, bad, column) in [
            ("inch", "cm", "inch", 1),
            ("meter", "cm", "meter", 2),
            ("gram", "kg", "gram", 2),
            ("liter", "mL", "liter", 2),
            ("µg", "mg", "µg", 1),
            ("degC", "K", "degC", 4),
            ("mmHg", "kPa", "mmHg", 3),
            ("IU", "[IU]", "IU", 1),
            ("mEq", "meq", "mEq", 2),
            ("cm", "inch", "inch", 1),
        ] {
            let err = convert_units(1.0, from, to, UnitSystem::Ucum).unwrap_err();
            assert_eq!(err.exception, "InvalidUcumError", "{from} -> {to}");
            let c = bad.chars().nth(column - 1).unwrap();
            let caret = " ".repeat(column - 1);
            assert_eq!(
                err.message,
                format!(
                    "'{bad}' is not a valid UCUM unit: unexpected character '{c}' at \
                     column {column}.\n{bad}\n{caret}^"
                )
            );
            assert!(convert(1.0, from, to).is_none(), "{from} -> {to}");
        }
        // UCUM `ft` is a femtometric ton.
        assert_eq!(
            convert_units(1.0, "ft", "m", UnitSystem::Ucum)
                .unwrap_err()
                .message,
            "Cannot convert from 1 femtometric_ton to 1 meter"
        );
        let empty = convert_units(1.0, "", "m", UnitSystem::Ucum).unwrap_err();
        assert_eq!(
            empty.message,
            "'' is not a valid UCUM unit: unexpected end of input.\n\n^"
        );
    }

    /// Units any UCUM expression builds, as upstream converts them: products,
    /// quotients, exponents, `%`, `[iU]`, and `U` (a micromole per minute).
    #[test]
    fn ucum_expressions_convert_as_upstream() {
        for (from, to, want) in [
            ("g/m2", "kg/m2", 0.002_250_000_000_000_000_3),
            ("mg/m/s", "g/m/s", 0.002_250_000_000_000_000_3),
            ("U", "umol/min", 2.25),
            ("m2", "cm2", 22500.0),
        ] {
            assert_eq!(
                convert_units(2.25, from, to, UnitSystem::Ucum),
                Ok(want),
                "{from} -> {to}"
            );
        }
        // `[iU]` is dimensionless in ucumvert 0.3.2 (0.4.0 made it its own
        // base dimension, and refused this conversion).
        assert_eq!(
            convert_units(2.25, "%", "[iU]", UnitSystem::Ucum),
            Ok(0.0225)
        );
        assert_eq!(
            convert_units(2.25, "%", "m", UnitSystem::Ucum)
                .unwrap_err()
                .message,
            "Cannot convert from 1 percent to 1 meter"
        );
        assert_eq!(
            convert_units(2.25, "%", "ppm", UnitSystem::Other),
            Ok(22500.0)
        );
        // pint reads `m2` as a unit name, which it does not know.
        assert_eq!(
            convert_units(2.25, "g/m2", "kg/m2", UnitSystem::Other)
                .unwrap_err()
                .message,
            "Unknown source unit: g/m2"
        );
    }

    /// PARITY: pint's default registry rejects the UCUM-only codes, and an
    /// unknown target is reported under the source unit's name.
    #[test]
    fn pint_rejects_ucum_spellings() {
        for (from, to, message) in [
            ("[in_i]", "m", "Unknown source unit: [in_i]"),
            ("m", "[in_i]", "Unknown target unit: m"),
            ("Cel", "K", "Unknown source unit: Cel"),
            ("mo", "a", "Unknown source unit: mo"),
            ("meq", "mmol", "Unknown source unit: meq"),
            ("mm[Hg]", "Pa", "Unknown source unit: mm[Hg]"),
        ] {
            let err = convert_units(1.0, from, to, UnitSystem::Other).unwrap_err();
            assert_eq!(err.exception, "UndefinedUnitError");
            assert_eq!(err.message, message);
        }
        assert_eq!(
            convert_units(1.0, "1", "10*3", UnitSystem::Other)
                .unwrap_err()
                .message,
            "Unit expression cannot have a scaling factor."
        );
    }

    /// PARITY: upstream has no IEC 61360 registry, so every conversion of an
    /// `iec61360code` unit fails.
    #[test]
    fn iec61360_never_converts() {
        let err = convert_units(1.0, "cm", "m", UnitSystem::Iec61360).unwrap_err();
        assert_eq!(err.exception, "NotImplementedError");
        assert_eq!(err.message, "Unknown unit system: UnitSystem.IEC61360");
        assert!(convert_checked(1.0, "cm", "m", UnitSystem::Iec61360).is_err());
        // Equal units are never looked up.
        assert_eq!(
            convert_checked(1.0, "cm", "cm", UnitSystem::Iec61360),
            Ok(1.0)
        );
    }

    #[test]
    fn annotation_is_stripped() {
        // nmol/mmol{Cre} dimension matches nmol/mmol
        approx(convert(1.0, "nmol/mmol{Cre}", "nmol/mmol").unwrap(), 1.0);
    }

    /// pint multiplies by `1000.0 ** -1` rather than dividing by 1000 (values
    /// from `convert_units` in upstream v0.6.0-rc1; corpus cases 99c786eba942,
    /// fdf6e7952056).
    #[test]
    fn conversion_is_pints_multiplication_by_a_factor() {
        for (v, from, to, want) in [
            (2.25, "g", "kg", 0.002_250_000_000_000_000_3),
            (2.25, "kg", "g", 2250.0),
            (2.25, "mL", "L", 0.002_250_000_000_000_000_3),
            (2.25, "L", "mL", 2250.0),
            (1.0, "s", "min", 0.016_666_666_666_666_666),
            (2.25, "min", "s", 135.0),
            (1.0, "mg", "kg", 1e-6),
            (2.25, "cm", "m", 0.0225),
            (1.0, "h", "min", 60.0),
            (1.0, "mg/dL", "g/L", 0.01),
        ] {
            assert_eq!(convert(v, from, to).unwrap(), want, "{v} {from} -> {to}");
        }
    }

    /// `convert_units(v, from, to, None)` of pint 0.25.3 (frozen upstream, CPython
    /// 3.12.3): `<>` is one operator that pint ignores, so `m<>g` is `m g`; a `$`,
    /// `!` or a dangling operator is not an error of its own; a `+` or `-` between
    /// units is a `TypeError`, not pint's 0.26 message.
    #[test]
    fn pint_0_25_3_expressions_fail_as_upstream() {
        let fails = |v: f64, from: &str, to: &str| {
            let e = convert_units(v, from, to, UnitSystem::Other).unwrap_err();
            (e.exception, e.message)
        };
        let dimensionality = |from: &str, to: &str| {
            (
                "DimensionalityError",
                format!("Cannot convert from {from} to {to}"),
            )
        };
        assert_eq!(fails(2.25, "m<>g", "m"), dimensionality("m<>g", "m"));
        assert_eq!(fails(2.25, "m<>=g", "m"), dimensionality("m<>=g", "m"));
        assert_eq!(fails(2.25, "m <> g", "m"), dimensionality("m <> g", "m"));
        assert_eq!(fails(2.25, "m", "m<>g"), dimensionality("m", "m<>g"));
        assert_eq!(fails(2.25, "$", "m"), ("AssertionError", String::new()));
        assert_eq!(fails(2.25, "+", "m"), ("AssertionError", String::new()));
        assert_eq!(fails(2.25, "m /", "m"), ("AssertionError", String::new()));
        assert_eq!(fails(2.25, "m⁻", "m"), ("AssertionError", String::new()));
        assert_eq!(
            fails(2.25, "US$", "m"),
            ("UndefinedUnitError", "Unknown source unit: US$".into())
        );
        assert_eq!(
            fails(2.25, "mm ⋅ s", "m"),
            ("UndefinedUnitError", "Unknown source unit: mm ⋅ s".into())
        );
        assert_eq!(fails(2.25, "m ⁻¹", "m"), dimensionality("m ⁻¹", "m"));
        assert_eq!(
            fails(2.25, "2 3 m", "m"),
            (
                "ValueError",
                "Unit expression cannot have a scaling factor.".into()
            )
        );
        assert_eq!(
            fails(1.0, "1 + 2 m", "m"),
            (
                "TypeError",
                "unsupported operand type(s) for +: 'int' and 'ParserHelper'".into()
            )
        );
        assert_eq!(
            fails(1.0, "m - g", "m"),
            (
                "TypeError",
                "unsupported operand type(s) for -: 'ParserHelper' and 'ParserHelper'".into()
            )
        );
        // A magnitude of 1 skips the offset check of `magnitude * unit`, so the
        // delta unit reaches `_validate_and_extract`, which asserts.
        assert_eq!(
            fails(1.0, "mccount/(Np)", "gauss"),
            ("AssertionError", String::new())
        );
        // Any other magnitude multiplies, and that looks the delta unit up.
        assert_eq!(
            fails(0.0, "decibelwatt$abfarad", "ton"),
            (
                "UndefinedUnitError",
                "'delta_decibelwatt' is not defined in the unit registry".into()
            )
        );
    }

    /// `!` is an operator pint does not know, which it skips: `m!` is `m`.
    #[test]
    fn pint_0_25_3_skips_unknown_operators() {
        assert_eq!(convert_units(2.25, "m!", "m", UnitSystem::Other), Ok(2.25));
        assert_eq!(
            convert_units(2.25, "m ^ 2", "m**2", UnitSystem::Other),
            Ok(2.25)
        );
    }

    /// A negative zero keeps its sign through the multiplication.
    #[test]
    fn negative_zero_keeps_its_sign() {
        let converted = convert(-0.0, "kg", "g").unwrap();
        assert_eq!(converted, 0.0);
        assert!(converted.is_sign_negative());
    }

    /// PARITY: Python 3.12's tokenizer does not add "; perhaps you escaped the
    /// end quote?" to an unterminated string (3.13 does). Values from
    /// linkml-map 0.6.0 on CPython 3.12.3.
    #[test]
    fn the_tokenizer_follows_python_3_12() {
        for (unit, col) in [("'abc\\'", 1), ("\"x\\\"", 1), ("m*'a\\'", 3)] {
            let err = convert_units(2.25, unit, "m", UnitSystem::Other).unwrap_err();
            assert_eq!(err.exception, "TokenError", "{unit:?}");
            assert_eq!(
                err.message,
                format!("('unterminated string literal (detected at line 1)', (1, {col}))"),
                "{unit:?}"
            );
        }
    }
}

/// Conversions whose UCUM outcome differs between ucumvert 0.3.2 and 0.4.0;
/// the values are what upstream linkml-map 0.6.0 gives with the frozen oracle
/// (pint 0.25.3, ucumvert 0.3.2).
#[cfg(test)]
mod ucumvert_032 {
    use super::*;

    fn ucum(value: f64, from: &str, to: &str) -> Result<f64, UnitError> {
        convert_units(value, from, to, UnitSystem::Ucum)
    }

    #[test]
    fn bare_annotation_is_not_a_unit() {
        let err = ucum(1.0, "{Cre}", "m").unwrap_err();
        assert_eq!(err.exception, "UndefinedUnitError");
        assert_eq!(err.message, "Unknown source unit: {Cre}");
        // The target's message names the source (upstream's bug, kept).
        let err = ucum(1.0, "m", "{Cre}").unwrap_err();
        assert_eq!(err.exception, "UndefinedUnitError");
        assert_eq!(err.message, "Unknown target unit: 1 meter");
    }

    #[test]
    fn annotations_as_term_operands() {
        assert_eq!(ucum(1.0, "{a}/{b}", "1").unwrap(), 1.0);
        assert_eq!(ucum(1.0, "{a}.{b}", "1").unwrap(), 1.0);
        assert_eq!(ucum(1.0, "m.{a}/{b}", "m").unwrap(), 1.0);
        assert_eq!(ucum(1.0, "/{a}.m", "1/m").unwrap(), 1.0);
        assert_eq!(ucum(1.0, "m/{a}", "m").unwrap(), 1.0);
        assert_eq!(ucum(1.0, "m{a}", "m").unwrap(), 1.0);
        assert_eq!(ucum(3.0, "/{a}", "1").unwrap(), 3.0);
    }

    #[test]
    fn offset_units_in_a_term_are_refused() {
        let err = ucum(1.0, "{a}.Cel", "Cel").unwrap_err();
        assert_eq!(err.exception, "VisitError");
        assert_eq!(
            err.message,
            "Error trying to process rule \"term\":\n\nAmbiguous operation with offset \
             unit (degree_Celsius). See https://pint.readthedocs.io/en/stable/user/\
             nonmult.html for guidance."
        );
        let err = ucum(1.0, "1/Cel", "1").unwrap_err();
        assert_eq!(err.exception, "VisitError");
        assert!(err.message.ends_with(
            "Ambiguous operation with offset unit (dimensionless, degree_Celsius). See \
             https://pint.readthedocs.io/en/stable/user/nonmult.html for guidance."
        ));
        let err = ucum(1.0, "/[degF]", "1").unwrap_err();
        assert_eq!(err.exception, "VisitError");
        assert!(err.message.ends_with(
            "Ambiguous operation with offset unit (degree_Fahrenheit). See \
             https://pint.readthedocs.io/en/stable/user/nonmult.html for guidance."
        ));
    }

    #[test]
    fn units_of_0_3_2() {
        // `/[ly]/cal`: `calorie` is `cal`, and the reciprocal light year.
        assert_eq!(ucum(1.0, "/[ly]/cal", "/[ly]/cal").unwrap(), 1.0);
        assert_eq!(ucum(1.0, "/[ly]/cal", "/[ly]/kcal").unwrap(), 0.001);
        assert_eq!(ucum(1.0, "GiB[uV]", "uV.GiB").unwrap(), 1.0);
        assert_eq!(ucum(1.0, "cal", "J").unwrap(), 4.184);
        assert_eq!(ucum(2.0, "[IU]/mL", "[IU]/L").unwrap(), 2000.0);
        assert!((ucum(1.0, "[in_i]", "m").unwrap() - 0.0254).abs() < 1e-15);
        assert_eq!(ucum(1.0, "B[uV]", "dB[uV]").unwrap(), 10.0);
        assert_eq!(ucum(1.0, "[arb'U]", "[arb'U]").unwrap(), 1.0);
        assert!((ucum(1.0, "Np", "B").unwrap() - 0.868_588_963_806_503_5).abs() < 1e-15);
        assert!((ucum(1.0, "[in_i'H2O]", "Pa").unwrap() - 248.840_070_178_909_97).abs() < 1e-9);
        // `ph` is the mapped phot, `aph` the picohour prefixed (not known to
        // the UCUM registry, which parses `attopicohour` only once defined).
        let err = ucum(1.0, "ph", "s").unwrap_err();
        assert_eq!(err.exception, "DimensionalityError");
        let err = ucum(1.0, "aph", "s").unwrap_err();
        assert_eq!(err.exception, "UndefinedUnitError");
        assert_eq!(err.message, "Unknown source unit: 1 attopicohour");
        // `Cal` is not an atom of 0.3.2.
        assert_eq!(
            ucum(1.0, "Cal", "J").unwrap_err().exception,
            "InvalidUcumError"
        );
    }
}
