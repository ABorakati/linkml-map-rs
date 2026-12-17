//! Self-contained dimensional unit conversion.
//!
//! This is the Rust analogue of `linkml_map.functions.unit_conversion`, which
//! in Python delegates to `pint` + `ucumvert` (UCUM). Pulling those in would
//! mean a heavyweight optional dependency and a UCUM grammar; for the clinical
//! / SI units that dominate OMOP Measurement mapping a fixed dimensional factor
//! table is both sufficient and dependency-free.
//!
//! # Which spellings parse
//! Upstream resolves a unit in one of two registries, chosen by
//! `perform_unit_conversion` (see [`UnitSystem`]):
//!
//! - **UCUM** (`ucum_code`, and every unit given only by the spec or by a
//!   structured value): `ucumvert`'s UCUM grammar, so only UCUM codes parse:
//!   `m`, `[in_i]`, `Cel`, `mm[Hg]`, `a`, `mo`, `wk`, `meq`, `[IU]`, `10*9`,
//!   `{cells}`, `mmol{Cre}`, `m.s-1`, ... and **not** `meter`, `inch`, `gram`,
//!   `liter`, `µg`, `degC`, `mmHg`, `IU` or `mEq`. `ft` is the UCUM code for a
//!   femtometric ton (a mass), not a foot.
//! - **pint's default registry** (`symbol`, `abbreviation`,
//!   `descriptive_name`): pint names and symbols, so `meter`, `inch`, `gram`,
//!   `µg`, `degC`, `mmHg`, `a` (a year) and `ft` (a foot) parse, while the
//!   UCUM-only codes (`[in_i]`, `Cel`, `mm[Hg]`, `mo`, `wk`, `meq`, `[IU]`,
//!   `10*9`, annotations, the `.` product) do not.
//! - **IEC 61360** (`iec61360code`): upstream has no registry for it, so every
//!   conversion fails.
//!
//! [`ucum_atom`] and [`pint_atom`] list the spellings of each registry this
//! table supports: a spelling is in a list only if upstream's registry accepts
//! it, so the engine never converts a unit upstream rejects. Each registry
//! knows many more units than the table; those are rejected here (a coverage
//! gap, not a divergence in what parses). The units come from
//! `tests/units/units_cases.json`, recorded from upstream v0.6.0.
//!
//! # Model
//! Every known unit is mapped to a [`UnitSpec`]: a dimension tag plus an affine
//! transform to a canonical base unit of that dimension:
//!
//! ```text
//! base_value = value * factor + offset
//! ```
//!
//! Conversion between two units of the *same* dimension is therefore
//!
//! ```text
//! to_value = (value * from.factor + from.offset - to.offset) / to.factor
//! ```
//!
//! `factor`/`offset` are exact for linear units (offset 0) and carry the
//! freezing-point offset for temperature.
//!
//! # Deliberate non-goals (errors)
//! - **Unknown / unparseable units**.
//! - **Cross-dimension conversion** (e.g. `mg` → `mL`).
//! - **Molar ↔ mass conversion** (`mmol/L` ↔ `mg/dL`). These require an
//!   analyte-specific molecular weight that is not present in the unit token,
//!   so — like Python `pint` without a substance context — the conversion
//!   fails. `mol`-family and `g`-family ratios are each internally consistent
//!   (`mmol/L` → `umol/L`, `mg/dL` → `g/L`) but never bridged across.
//!
//! # Extension: molecular weight and valence
//! [`convert_checked_ex`] also takes a `molecular_weight` and a `valence`, from
//! the engine's own `UnitConversionConfiguration` fields (upstream has neither),
//! and bridges mass, amount of substance and equivalents with them. The bridge
//! only changes how two units that both parse are converted; it never makes a
//! unit spelling parse. Without a valence, UCUM's `eq` is a mole, as in
//! `ucumvert`.

use crate::schema::UnitSystem;
use linkml_map_verified::unit_dimensions::{
    BridgeKind, ConversionPlan, Dimension, check_conversion_with_bridge, make_ratio_dim,
};

/// Affine spec for one unit: `base = value * factor + offset`.
#[derive(Debug, Clone, Copy)]
struct UnitSpec {
    dimension: Dimension,
    factor: f64,
    offset: f64,
}

impl UnitSpec {
    const fn linear(dimension: Dimension, factor: f64) -> Self {
        Self {
            dimension,
            factor,
            offset: 0.0,
        }
    }
    const fn affine(dimension: Dimension, factor: f64, offset: f64) -> Self {
        Self {
            dimension,
            factor,
            offset,
        }
    }
}

/// One unit of a registry: its spec and the name pint gives it (which upstream
/// prints in its UCUM and offset-unit error messages).
#[derive(Debug, Clone, Copy)]
struct Atom {
    spec: UnitSpec,
    pint: &'static str,
}

const fn atom(spec: UnitSpec, pint: &'static str) -> Option<Atom> {
    Some(Atom { spec, pint })
}

use Dimension as D;

const METRE: UnitSpec = UnitSpec::linear(D::Length, 1.0);
const KILOMETRE: UnitSpec = UnitSpec::linear(D::Length, 1000.0);
const CENTIMETRE: UnitSpec = UnitSpec::linear(D::Length, 0.01);
const MILLIMETRE: UnitSpec = UnitSpec::linear(D::Length, 0.001);
const MICROMETRE: UnitSpec = UnitSpec::linear(D::Length, 1e-6);
const NANOMETRE: UnitSpec = UnitSpec::linear(D::Length, 1e-9);
const INCH: UnitSpec = UnitSpec::linear(D::Length, 0.0254);
const FOOT: UnitSpec = UnitSpec::linear(D::Length, 0.3048);

const GRAM: UnitSpec = UnitSpec::linear(D::Mass, 1.0);
const KILOGRAM: UnitSpec = UnitSpec::linear(D::Mass, 1000.0);
const MILLIGRAM: UnitSpec = UnitSpec::linear(D::Mass, 0.001);
const MICROGRAM: UnitSpec = UnitSpec::linear(D::Mass, 1e-6);
const NANOGRAM: UnitSpec = UnitSpec::linear(D::Mass, 1e-9);
const PICOGRAM: UnitSpec = UnitSpec::linear(D::Mass, 1e-12);
/// UCUM `ft`: femto- (`1e-15`) metric ton (`1e6 g`).
const FEMTOMETRIC_TON: UnitSpec = UnitSpec::linear(D::Mass, 1e-9);

const LITRE: UnitSpec = UnitSpec::linear(D::Volume, 1.0);
const DECILITRE: UnitSpec = UnitSpec::linear(D::Volume, 0.1);
const CENTILITRE: UnitSpec = UnitSpec::linear(D::Volume, 0.01);
const MILLILITRE: UnitSpec = UnitSpec::linear(D::Volume, 0.001);
const MICROLITRE: UnitSpec = UnitSpec::linear(D::Volume, 1e-6);
const NANOLITRE: UnitSpec = UnitSpec::linear(D::Volume, 1e-9);

// base = value*factor + offset  (offset is the value at 0 of this unit)
const KELVIN: UnitSpec = UnitSpec::affine(D::Temperature, 1.0, 0.0);
const CELSIUS: UnitSpec = UnitSpec::affine(D::Temperature, 1.0, 273.15);
const FAHRENHEIT: UnitSpec = UnitSpec::affine(D::Temperature, 5.0 / 9.0, 273.15 - 32.0 * 5.0 / 9.0);

const SECOND: UnitSpec = UnitSpec::linear(D::Time, 1.0);
const MILLISECOND: UnitSpec = UnitSpec::linear(D::Time, 0.001);
const MINUTE: UnitSpec = UnitSpec::linear(D::Time, 60.0);
const HOUR: UnitSpec = UnitSpec::linear(D::Time, 3600.0);
const DAY: UnitSpec = UnitSpec::linear(D::Time, 86400.0);
const WEEK: UnitSpec = UnitSpec::linear(D::Time, 604800.0);
// Year = 365.25 d; month = year/12 (so 1 a == 12 mo exactly), in both registries.
const YEAR: UnitSpec = UnitSpec::linear(D::Time, 31_557_600.0);
const MONTH: UnitSpec = UnitSpec::linear(D::Time, 2_629_800.0);

const PASCAL: UnitSpec = UnitSpec::linear(D::Pressure, 1.0);
const KILOPASCAL: UnitSpec = UnitSpec::linear(D::Pressure, 1000.0);
const HECTOPASCAL: UnitSpec = UnitSpec::linear(D::Pressure, 100.0);
const MILLIBAR: UnitSpec = UnitSpec::linear(D::Pressure, 100.0);
const BAR: UnitSpec = UnitSpec::linear(D::Pressure, 100000.0);
const MM_HG: UnitSpec = UnitSpec::linear(D::Pressure, 133.322_387_415);
const CM_H2O: UnitSpec = UnitSpec::linear(D::Pressure, 98.0665);
const M_H2O: UnitSpec = UnitSpec::linear(D::Pressure, 9806.65);

const MOLE: UnitSpec = UnitSpec::linear(D::AmountOfSubstance, 1.0);
const MILLIMOLE: UnitSpec = UnitSpec::linear(D::AmountOfSubstance, 0.001);
const MICROMOLE: UnitSpec = UnitSpec::linear(D::AmountOfSubstance, 1e-6);
const NANOMOLE: UnitSpec = UnitSpec::linear(D::AmountOfSubstance, 1e-9);
const PICOMOLE: UnitSpec = UnitSpec::linear(D::AmountOfSubstance, 1e-12);
const FEMTOMOLE: UnitSpec = UnitSpec::linear(D::AmountOfSubstance, 1e-15);

// International units (base: IU): biological activity.
const INTERNATIONAL_UNIT: UnitSpec = UnitSpec::linear(D::Activity, 1.0);

// Enzyme activity (base: U = µmol/min; 1 kat = 6e7 U).
const ENZYME_UNIT: UnitSpec = UnitSpec::linear(D::EnzymeActivity, 1.0);
const MILLIENZYME_UNIT: UnitSpec = UnitSpec::linear(D::EnzymeActivity, 1e-3);
const MICROENZYME_UNIT: UnitSpec = UnitSpec::linear(D::EnzymeActivity, 1e-6);
const KILOENZYME_UNIT: UnitSpec = UnitSpec::linear(D::EnzymeActivity, 1e3);
const KATAL: UnitSpec = UnitSpec::linear(D::EnzymeActivity, 6e7);
const MILLIKATAL: UnitSpec = UnitSpec::linear(D::EnzymeActivity, 6e4);
const MICROKATAL: UnitSpec = UnitSpec::linear(D::EnzymeActivity, 60.0);
const NANOKATAL: UnitSpec = UnitSpec::linear(D::EnzymeActivity, 0.06);

// Equivalents (base: eq).
const EQUIVALENT: UnitSpec = UnitSpec::linear(D::Equivalents, 1.0);
const MILLIEQUIVALENT: UnitSpec = UnitSpec::linear(D::Equivalents, 1e-3);
const MICROEQUIVALENT: UnitSpec = UnitSpec::linear(D::Equivalents, 1e-6);

// Counts (base: 1): UCUM `10*N` factors and plain dimensionless numbers
// (blood-count shorthands like `10*9/L` parse as Count/Volume ratios).
const ONE: UnitSpec = UnitSpec::linear(D::Count, 1.0);
const TEN_3: UnitSpec = UnitSpec::linear(D::Count, 1e3);
const TEN_6: UnitSpec = UnitSpec::linear(D::Count, 1e6);
const TEN_9: UnitSpec = UnitSpec::linear(D::Count, 1e9);
const TEN_12: UnitSpec = UnitSpec::linear(D::Count, 1e12);

/// A UCUM unit atom `ucumvert` parses and maps to a pint unit, with the name
/// pint gives it. `None` for anything else, including every spelling that is
/// only a pint name (`meter`, `inch`, `degC`, `mmHg`, ...).
fn ucum_atom(tok: &str) -> Option<Atom> {
    match tok {
        "m" => atom(METRE, "meter"),
        "km" => atom(KILOMETRE, "kilometer"),
        "cm" => atom(CENTIMETRE, "centimeter"),
        "mm" => atom(MILLIMETRE, "millimeter"),
        "um" => atom(MICROMETRE, "micrometer"),
        "nm" => atom(NANOMETRE, "nanometer"),
        "[in_i]" => atom(INCH, "inch"),
        "[ft_i]" => atom(FOOT, "foot"),

        "g" => atom(GRAM, "gram"),
        "kg" => atom(KILOGRAM, "kilogram"),
        "mg" => atom(MILLIGRAM, "milligram"),
        "ug" => atom(MICROGRAM, "microgram"),
        "ng" => atom(NANOGRAM, "nanogram"),
        "pg" => atom(PICOGRAM, "picogram"),
        // PARITY: UCUM `ft` is femto + `t` (metric ton), not a foot (`[ft_i]`).
        "ft" => atom(FEMTOMETRIC_TON, "femtometric_ton"),

        "L" | "l" => atom(LITRE, "liter"),
        "dL" | "dl" => atom(DECILITRE, "deciliter"),
        "cL" | "cl" => atom(CENTILITRE, "centiliter"),
        "mL" | "ml" => atom(MILLILITRE, "milliliter"),
        "uL" | "ul" => atom(MICROLITRE, "microliter"),
        "nL" | "nl" => atom(NANOLITRE, "nanoliter"),

        "K" => atom(KELVIN, "kelvin"),
        "Cel" => atom(CELSIUS, "degree_Celsius"),
        "[degF]" => atom(FAHRENHEIT, "degree_Fahrenheit"),

        "s" => atom(SECOND, "second"),
        "ms" => atom(MILLISECOND, "millisecond"),
        "min" => atom(MINUTE, "minute"),
        "h" => atom(HOUR, "hour"),
        "d" => atom(DAY, "day"),
        "wk" => atom(WEEK, "week"),
        "a" => atom(YEAR, "year"),
        "mo" => atom(MONTH, "month"),

        "Pa" => atom(PASCAL, "pascal"),
        "kPa" => atom(KILOPASCAL, "kilopascal"),
        "hPa" => atom(HECTOPASCAL, "hectopascal"),
        "mbar" => atom(MILLIBAR, "millibar"),
        "bar" => atom(BAR, "bar"),
        "mm[Hg]" => atom(MM_HG, "millimeter_Hg"),
        "cm[H2O]" => atom(CM_H2O, "centimeter_H2O"),
        "m[H2O]" => atom(M_H2O, "meter_H2O"),

        "mol" => atom(MOLE, "mole"),
        "mmol" => atom(MILLIMOLE, "millimole"),
        "umol" => atom(MICROMOLE, "micromole"),
        "nmol" => atom(NANOMOLE, "nanomole"),
        "pmol" => atom(PICOMOLE, "picomole"),
        "fmol" => atom(FEMTOMOLE, "femtomole"),

        "[IU]" => atom(INTERNATIONAL_UNIT, "international_unit"),

        "U" => atom(ENZYME_UNIT, "enzyme_unit"),
        "mU" => atom(MILLIENZYME_UNIT, "millienzyme_unit"),
        "uU" => atom(MICROENZYME_UNIT, "microenzyme_unit"),
        "kU" => atom(KILOENZYME_UNIT, "kiloenzyme_unit"),
        "kat" => atom(KATAL, "katal"),
        "mkat" => atom(MILLIKATAL, "millikatal"),
        "ukat" => atom(MICROKATAL, "microkatal"),
        "nkat" => atom(NANOKATAL, "nanokatal"),

        "eq" => atom(EQUIVALENT, "equivalents"),
        "meq" => atom(MILLIEQUIVALENT, "milliequivalents"),
        "ueq" => atom(MICROEQUIVALENT, "microequivalents"),

        "1" => atom(ONE, "dimensionless"),
        "10*3" | "10^3" => atom(TEN_3, "_10 ** 3"),
        "10*6" | "10^6" => atom(TEN_6, "_10 ** 6"),
        "10*9" | "10^9" => atom(TEN_9, "_10 ** 9"),
        "10*12" | "10^12" => atom(TEN_12, "_10 ** 12"),
        _ => None,
    }
}

/// A unit pint's default registry parses, with the name pint gives it. `None`
/// for anything else, including the UCUM-only codes (`[in_i]`, `Cel`, `wk`,
/// `mo`, `mm[Hg]`, `meq`, `[IU]`, `10*9`, ...).
fn pint_atom(tok: &str) -> Option<Atom> {
    match tok {
        "m" | "meter" | "metre" => atom(METRE, "meter"),
        "km" => atom(KILOMETRE, "kilometer"),
        "cm" => atom(CENTIMETRE, "centimeter"),
        "mm" => atom(MILLIMETRE, "millimeter"),
        "um" | "µm" | "micrometer" => atom(MICROMETRE, "micrometer"),
        "nm" => atom(NANOMETRE, "nanometer"),
        "in" | "inch" => atom(INCH, "inch"),
        "ft" | "foot" => atom(FOOT, "foot"),

        "g" | "gram" => atom(GRAM, "gram"),
        "kg" => atom(KILOGRAM, "kilogram"),
        "mg" => atom(MILLIGRAM, "milligram"),
        "ug" | "µg" | "mcg" => atom(MICROGRAM, "microgram"),
        "ng" => atom(NANOGRAM, "nanogram"),
        "pg" => atom(PICOGRAM, "picogram"),

        "L" | "l" | "liter" | "litre" => atom(LITRE, "liter"),
        "dL" | "dl" => atom(DECILITRE, "deciliter"),
        "cL" | "cl" => atom(CENTILITRE, "centiliter"),
        "mL" | "ml" => atom(MILLILITRE, "milliliter"),
        "uL" | "ul" | "µL" => atom(MICROLITRE, "microliter"),
        "nL" | "nl" => atom(NANOLITRE, "nanoliter"),

        "K" | "kelvin" => atom(KELVIN, "kelvin"),
        "degC" | "celsius" | "°C" => atom(CELSIUS, "degree_Celsius"),
        "degF" | "fahrenheit" | "°F" => atom(FAHRENHEIT, "degree_Fahrenheit"),

        "s" | "sec" | "second" => atom(SECOND, "second"),
        "ms" => atom(MILLISECOND, "millisecond"),
        "min" => atom(MINUTE, "minute"),
        "h" | "hr" | "hour" => atom(HOUR, "hour"),
        "d" | "day" => atom(DAY, "day"),
        "week" => atom(WEEK, "week"),
        // pint's `a` is the annum (a year).
        "a" | "year" | "yr" => atom(YEAR, "year"),
        "month" => atom(MONTH, "month"),

        "Pa" | "pascal" => atom(PASCAL, "pascal"),
        "kPa" => atom(KILOPASCAL, "kilopascal"),
        "hPa" => atom(HECTOPASCAL, "hectopascal"),
        "mbar" => atom(MILLIBAR, "millibar"),
        "bar" => atom(BAR, "bar"),
        "mmHg" => atom(MM_HG, "millimeter_Hg"),
        "cmH2O" => atom(CM_H2O, "centimeter_H2O"),

        "mol" | "mole" => atom(MOLE, "mole"),
        "mmol" => atom(MILLIMOLE, "millimole"),
        "umol" | "µmol" => atom(MICROMOLE, "micromole"),
        "nmol" => atom(NANOMOLE, "nanomole"),
        "pmol" => atom(PICOMOLE, "picomole"),
        "fmol" => atom(FEMTOMOLE, "femtomole"),

        "U" => atom(ENZYME_UNIT, "enzyme_unit"),
        "mU" => atom(MILLIENZYME_UNIT, "millienzyme_unit"),
        "uU" | "µU" => atom(MICROENZYME_UNIT, "microenzyme_unit"),
        "kU" => atom(KILOENZYME_UNIT, "kiloenzyme_unit"),
        "kat" => atom(KATAL, "katal"),
        "mkat" => atom(MILLIKATAL, "millikatal"),
        "ukat" | "µkat" => atom(MICROKATAL, "microkatal"),
        "nkat" => atom(NANOKATAL, "nanokatal"),

        // pint parses the empty string as dimensionless.
        "" | "1" => atom(ONE, "dimensionless"),
        "count" => atom(ONE, "count"),
        _ => None,
    }
}

/// A unit resolved in one registry.
#[derive(Debug, Clone)]
struct Resolved {
    spec: UnitSpec,
    /// What upstream prints for it in a UCUM `DimensionalityError`
    /// (`str(ureg.from_ucum(unit))`).
    ucum_text: String,
    /// pint's name for the unit, when it is a single (non-ratio) unit.
    pint: Option<&'static str>,
    /// The unit as pint holds it, a `UnitsContainer`: each unit's name, scale
    /// and exponent, in order.
    units: Vec<(&'static str, f64, i32)>,
}

impl Resolved {
    fn scalar(a: Atom) -> Self {
        Self {
            spec: a.spec,
            ucum_text: format!("1 {}", a.pint),
            pint: Some(a.pint),
            units: vec![(a.pint, a.spec.factor, 1)],
        }
    }

    /// `num / den`, or `None` when the two do not make a ratio dimension.
    fn ratio(num: &Self, den: &Self) -> Option<Self> {
        let units = num
            .units
            .iter()
            .copied()
            .chain(den.units.iter().map(|&(n, s, e)| (n, s, -e)))
            .collect();
        Some(Self {
            spec: make_ratio(num.spec, den.spec)?,
            ucum_text: format!("1.0 {} / {}", name_of(num), name_of(den)),
            pint: None,
            units,
        })
    }
}

/// Whether `s` is a UCUM annotation, `{...}` over ASCII 33-126 without braces
/// (`ucumvert`'s `ANNOTATION` terminal).
fn is_ucum_annotation(s: &str) -> bool {
    s.len() >= 2
        && s.starts_with('{')
        && s.ends_with('}')
        && s[1..s.len() - 1]
            .bytes()
            .all(|b| (33..=126).contains(&b) && b != b'{' && b != b'}')
}

/// One UCUM component: an atom, optionally followed by an annotation
/// (`mmol{Cre}`, which only labels the unit), or an annotation alone (`{cells}`,
/// the dimensionless 1).
fn ucum_component(tok: &str) -> Option<Resolved> {
    if is_ucum_annotation(tok) {
        return Some(Resolved {
            spec: ONE,
            ucum_text: "1.0 dimensionless".to_string(),
            pint: Some("dimensionless"),
            units: Vec::new(),
        });
    }
    let unit = match tok.find('{') {
        Some(open) if is_ucum_annotation(&tok[open..]) => &tok[..open],
        _ => tok,
    };
    ucum_atom(unit).map(Resolved::scalar)
}

/// Resolve a UCUM code: one component, a `num/den` ratio, or the UCUM product
/// form `m.s-1` (== `m/s`).
fn resolve_ucum(tok: &str) -> Option<Resolved> {
    let (num, den) = if tok.contains('.') {
        parse_ucum_product(tok)?
    } else if let Some((num, den)) = split_ratio(tok) {
        (num, Some(den))
    } else {
        (tok, None)
    };
    let num = ucum_component(num)?;
    match den {
        None => Some(num),
        Some(den) => Resolved::ratio(&num, &ucum_component(den)?),
    }
}

fn name_of(r: &Resolved) -> &'static str {
    r.pint.unwrap_or("")
}

/// Resolve a pint unit expression: one unit or a `num/den` ratio. pint strips
/// surrounding blanks.
fn resolve_pint(tok: &str) -> Option<Resolved> {
    let tok = tok.trim();
    if let Some((num, den)) = split_ratio(tok) {
        let (num, den) = (pint_atom(num.trim())?, pint_atom(den.trim())?);
        return Resolved::ratio(&Resolved::scalar(num), &Resolved::scalar(den));
    }
    pint_atom(tok).map(Resolved::scalar)
}

/// Build a `num/den` ratio spec from two scalar unit specs.
fn make_ratio(num: UnitSpec, den: UnitSpec) -> Option<UnitSpec> {
    let dim = make_ratio_dim(num.dimension, den.dimension)?;
    // A ratio is affine-free: combined factor = num.factor / den.factor.
    // (Both legs are linear; we never build a ratio from temperature.)
    Some(UnitSpec::linear(dim, num.factor / den.factor))
}

/// Parse a UCUM multiplicative token like `m.s-1` (= m/s) into its numerator
/// and optional denominator. Only exponents of ±1 are supported (a single
/// numerator unit, optionally over a single denominator unit); anything else
/// returns `None`.
fn parse_ucum_product(tok: &str) -> Option<(&str, Option<&str>)> {
    let mut num: Vec<&str> = Vec::new();
    let mut den: Vec<&str> = Vec::new();
    for part in tok.split('.') {
        let (base, exp) = split_exponent(part)?;
        match exp {
            1 => num.push(base),
            -1 => den.push(base),
            _ => return None,
        }
    }
    match (num.as_slice(), den.as_slice()) {
        ([n], [d]) => Some((n, Some(d))),
        ([n], []) => Some((n, None)),
        _ => None,
    }
}

/// Split a UCUM unit-atom into `(base, exponent)`. `s-1` → `("s", -1)`,
/// `m` → `("m", 1)`, `m2` → `("m", 2)`.
fn split_exponent(part: &str) -> Option<(&str, i32)> {
    let bytes = part.as_bytes();
    let mut i = part.len();
    while i > 0 && bytes[i - 1].is_ascii_digit() {
        i -= 1;
    }
    if i == part.len() {
        // No trailing digits → implicit exponent 1.
        return Some((part, 1));
    }
    let (base_end, sign) = if i > 0 && (bytes[i - 1] == b'-' || bytes[i - 1] == b'+') {
        (i - 1, if bytes[i - 1] == b'-' { -1 } else { 1 })
    } else {
        (i, 1)
    };
    let mag: i32 = part[i..].parse().ok()?;
    let base = &part[..base_end];
    if base.is_empty() {
        return None;
    }
    Some((base, sign * mag))
}

/// Split a `num/den` ratio token. Only a single `/` is supported.
/// Returns `None` if there is no `/` or more than one.
fn split_ratio(tok: &str) -> Option<(&str, &str)> {
    let (num, den) = tok.split_once('/')?;

    if den.contains('/') {
        return None;
    }
    if num.is_empty() || den.is_empty() {
        return None;
    }
    Some((num, den))
}

/// Why a conversion could not be performed. Mirrors the two Python error
/// classes the upstream suite distinguishes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConvError {
    /// A unit token is not in the table / not parseable (`UndefinedUnitError`),
    /// or the conversion fails for another reason that is not a dimension
    /// mismatch (an offset unit as the source, an IEC 61360 unit).
    Undefined(String),
    /// Both units are known but in different dimensions (`DimensionalityError`),
    /// including molar↔mass (no molecular weight in the token).
    Dimensionality(String, String),
}

/// A failed upstream `convert_units` call: the Python exception class and
/// `str(exception)`, which `_slot_error_context` makes the `TransformationError`
/// message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitError {
    /// The exception class, e.g. `UndefinedUnitError`, `InvalidUcumError`,
    /// `DimensionalityError`, `OffsetUnitCalculusError`, `NotImplementedError`.
    pub exception: &'static str,
    /// `str(exception)`. For `InvalidUcumError` only the first clause, `'<unit>'
    /// is not a valid UCUM unit`: upstream goes on with the position at which
    /// `lark`'s Earley parser of the UCUM grammar stopped, which this table does
    /// not reproduce.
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
}

impl std::fmt::Display for UnitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// The exception pint raises when it cannot parse `unit`, other than an unknown
/// name, as `(class, message)`, for the spellings this table meets: a `#`
/// comments out the rest of the expression (Python's tokenizer then reports the
/// unclosed `{`), `{` and `.` are not pint operators, and a leading number is a
/// scaling factor, which a unit expression cannot have.
fn pint_parse_error(unit: &str) -> Option<(&'static str, String)> {
    let unit = unit.trim();
    if unit.contains('#') {
        return Some((
            "TokenError",
            "('unexpected EOF in multi-line statement', (1, 0))".to_string(),
        ));
    }
    if let Some(op) = unit.chars().find(|c| matches!(c, '{' | '.')) {
        return Some(("DefinitionSyntaxError", format!("unknown operator '{op}'")));
    }
    let digits = unit.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0 && digits < unit.len() && unit != "1" {
        return Some((
            "ValueError",
            "Unit expression cannot have a scaling factor.".to_string(),
        ));
    }
    None
}

/// Resolve both units the way upstream's `convert_units` does, raising what it
/// raises before any dimension check.
///
/// - UCUM: `normalize_unit` parses the source, then the target (an invalid code
///   is `InvalidUcumError`, which `normalize_unit` does not catch).
/// - pint: `ureg.parse_units(from_unit)` (`Unknown source unit`), then
///   `quantity.to(to_unit)` (`Unknown target unit`, naming the *source* unit).
/// - IEC 61360: `get_unit_registry` raises before either unit is read.
///
/// Then `magnitude * from_unit_q` refuses an offset source unit
/// ([`check_offset_source`]): in UCUM after both units are normalised, in pint
/// before the target is parsed.
fn resolve_pair(
    value: f64,
    from_unit: &str,
    to_unit: &str,
    system: UnitSystem,
) -> Result<(Resolved, Resolved), UnitError> {
    match system {
        UnitSystem::Ucum => {
            let resolve = |unit: &str| {
                resolve_ucum(unit).ok_or_else(|| {
                    UnitError::undefined(
                        "InvalidUcumError",
                        format!("'{unit}' is not a valid UCUM unit"),
                        unit,
                    )
                })
            };
            let (from, to) = (resolve(from_unit)?, resolve(to_unit)?);
            check_offset_source(value, &from, from_unit)?;
            Ok((from, to))
        }
        UnitSystem::Other => {
            let from = match resolve_pint(from_unit) {
                Some(r) => r,
                None => {
                    let (exception, message) = pint_parse_error(from_unit).unwrap_or((
                        "UndefinedUnitError",
                        format!("Unknown source unit: {from_unit}"),
                    ));
                    return Err(UnitError::undefined(exception, message, from_unit));
                }
            };
            check_offset_source(value, &from, from_unit)?;
            let to = match resolve_pint(to_unit) {
                Some(r) => r,
                None => {
                    // PARITY: functions/unit_conversion.py::convert_units names
                    // `from_unit` in its "Unknown target unit" message.
                    let (exception, message) = pint_parse_error(to_unit).unwrap_or((
                        "UndefinedUnitError",
                        format!("Unknown target unit: {from_unit}"),
                    ));
                    return Err(UnitError::undefined(exception, message, to_unit));
                }
            };
            Ok((from, to))
        }
        // PARITY: get_unit_registry has no IEC 61360 registry
        // (`"iec61360" not in dir(ureg.sys)`), so it raises NotImplementedError
        // for every conversion.
        UnitSystem::Iec61360 => Err(UnitError::undefined(
            "NotImplementedError",
            "Unknown unit system: UnitSystem.IEC61360".to_string(),
            from_unit,
        )),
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
/// A [`UnitError`] naming the exception upstream raises: see [`resolve_pair`]
/// for the spellings, then `DimensionalityError` for incompatible units and
/// `OffsetUnitCalculusError` for a source in an offset unit (`Cel`, `degC`,
/// `degF`) unless the magnitude is 1.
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

fn convert_core(
    value: f64,
    from_unit: &str,
    to_unit: &str,
    system: UnitSystem,
    molecular_weight: Option<f64>,
    valence: Option<f64>,
) -> Result<f64, UnitError> {
    let (from, to) = resolve_pair(value, from_unit, to_unit, system)?;
    let (from_spec, to_spec) = (from.spec, to.spec);

    let mw = molecular_weight.filter(|&v| v > 0.0);
    let val = valence.filter(|&v| v > 0.0);
    // `ucumvert` defines `eq` as a mole. Only the valence extension tells
    // equivalents and moles apart.
    let (from_dim, to_dim) = if val.is_some() {
        (from_spec.dimension, to_spec.dimension)
    } else {
        (eq_as_mol(from_spec.dimension), eq_as_mol(to_spec.dimension))
    };

    let dimensionality = || {
        let (f, t) = match system {
            UnitSystem::Ucum => (from.ucum_text.clone(), to.ucum_text.clone()),
            _ => (from_unit.to_string(), to_unit.to_string()),
        };
        UnitError {
            exception: "DimensionalityError",
            message: format!("Cannot convert from {f} to {t}"),
            conv: ConvError::Dimensionality(from_unit.to_string(), to_unit.to_string()),
        }
    };

    match check_conversion_with_bridge(from_dim, to_dim, mw.is_some(), val.is_some()) {
        Ok(ConversionPlan::Direct) => {
            if from_spec.offset == 0.0 && to_spec.offset == 0.0 {
                return Ok(value * multiplicative_factor(&from.units, &to.units));
            }
            if from.units == to.units {
                // pint converts nothing between equal units.
                return Ok(value);
            }
            // base = value*from.factor + from.offset; then invert through `to`.
            let base = value * from_spec.factor + from_spec.offset;
            Ok((base - to_spec.offset) / to_spec.factor)
        }
        Ok(ConversionPlan::Bridge(kind)) => {
            if let Some(mult) = bridge_multiplier(kind, mw, val) {
                // All bridgeable dimensions are linear (offset 0); the multiplier acts
                // on the (numerator's) base value, leaving any shared denominator intact.
                let base = value * from_spec.factor * mult;
                return Ok(base / to_spec.factor);
            }
            Err(dimensionality())
        }
        Err(_) => Err(dimensionality()),
    }
}

/// PARITY: functions/unit_conversion.py::convert_units computes `magnitude *
/// from_unit_q`, and pint refuses to multiply an offset unit (`Cel`, `degC`,
/// `degF`: non-multiplicative) by anything but exactly 1 (`Unit.__mul__`
/// returns `Quantity(1, unit)` for `1` without the offset check). So a
/// temperature converts from an offset unit only when the magnitude is 1.
fn check_offset_source(value: f64, from: &Resolved, from_unit: &str) -> Result<(), UnitError> {
    if from.spec.offset == 0.0 || value == 1.0 {
        return Ok(());
    }
    let name = from.pint.unwrap_or_default();
    Err(UnitError::undefined(
        "OffsetUnitCalculusError",
        format!(
            "Ambiguous operation with offset unit ({name}). See \
             https://pint.readthedocs.io/en/stable/user/nonmult.html for guidance."
        ),
        from_unit,
    ))
}

/// `eq` is a mole in `ucumvert`: an equivalents dimension (alone or as the
/// numerator or denominator of a ratio) as amount of substance.
fn eq_as_mol(dim: Dimension) -> Dimension {
    use linkml_map_verified::unit_dimensions::{RatioDim, ScalarDim};
    let scalar = |s: ScalarDim| {
        if s == ScalarDim::Equivalents {
            ScalarDim::AmountOfSubstance
        } else {
            s
        }
    };
    match dim {
        Dimension::Equivalents => Dimension::AmountOfSubstance,
        Dimension::Ratio(RatioDim { num, den }) => Dimension::Ratio(RatioDim {
            num: scalar(num),
            den: scalar(den),
        }),
        other => other,
    }
}

/// Convert `value` from `from_unit` to `to_unit`, distinguishing failure modes.
///
/// `Ok(converted)` when both units are known and dimensionally compatible
/// (identity `from == to` returns the value unchanged); otherwise an
/// [`ConvError`] naming the offending unit(s).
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
/// The bridge works for both bare scalars and `num/den` ratios that share the
/// same denominator (the common lab-concentration case). It never makes a unit
/// spelling parse that upstream rejects.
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

/// pint's factor between two multiplicative units of one dimension:
/// `ureg._convert` takes `_get_root_units(src / dst)`. `src / dst` is a
/// `UnitsContainer`: the units of `src`, then those of `dst` with their
/// exponents negated, a unit in both merged into one entry (dropped when its
/// exponent is 0). The factor starts at 1 and multiplies in `scale ** exponent`
/// for each, so `g -> kg` is `1000.0 ** -1` and the value is *multiplied* by it
/// (`2.25 g` is `0.0022500000000000003 kg`, not `2.25 / 1000`; `-0.0` keeps its
/// sign), and the litres of `mg/L -> g/L` cancel.
fn multiplicative_factor(
    from: &[(&'static str, f64, i32)],
    to: &[(&'static str, f64, i32)],
) -> f64 {
    let mut container: Vec<(&str, f64, i32)> = from.to_vec();
    for &(name, scale, exp) in to {
        match container.iter_mut().find(|(n, _, _)| *n == name) {
            Some(entry) => entry.2 -= exp,
            None => container.push((name, scale, -exp)),
        }
    }
    container
        .iter()
        .filter(|(_, _, exp)| *exp != 0)
        .fold(1.0, |factor, &(_, scale, exp)| {
            factor
                * if exp == 1 {
                    scale
                } else {
                    scale.powf(f64::from(exp))
                }
        })
}

/// Multiplier `m` such that `to_base = from_base * m` for a verified [`BridgeKind`].
fn bridge_multiplier(kind: BridgeKind, mw: Option<f64>, valence: Option<f64>) -> Option<f64> {
    match kind {
        BridgeKind::MassToAmount => mw.map(|m| 1.0 / m),
        BridgeKind::AmountToMass => mw,
        BridgeKind::EquivalentsToAmount => valence.map(|v| 1.0 / v),
        BridgeKind::AmountToEquivalents => valence,
        BridgeKind::MassToEquivalents => Some(valence? / mw?),
        BridgeKind::EquivalentsToMass => Some(mw? / valence?),
    }
}

/// Convert `value` from `from_unit` to `to_unit`.
///
/// Returns `Some(converted)` when both units are known and dimensionally
/// compatible; returns `None` for unknown units, cross-dimension conversion,
/// or molar↔mass conversion (see module docs). Identity (`from == to`) returns
/// the value unchanged. Resolves tokens as UCUM codes (`system = Ucum`); use
/// [`convert_checked`] to pass an explicit unit system.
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
    /// which rejects pint's names (values from upstream v0.6.0's
    /// `convert_units`).
    #[test]
    fn ucum_rejects_pint_spellings() {
        for (from, to) in [
            ("inch", "cm"),
            ("meter", "cm"),
            ("gram", "kg"),
            ("liter", "mL"),
            ("µg", "mg"),
            ("degC", "K"),
            ("mmHg", "kPa"),
            ("IU", "[IU]"),
            ("mEq", "meq"),
            ("cm", "inch"),
        ] {
            let err = convert_units(1.0, from, to, UnitSystem::Ucum).unwrap_err();
            assert_eq!(err.exception, "InvalidUcumError", "{from} -> {to}");
            let bad = if ucum_atom(from).is_none() { from } else { to };
            assert_eq!(err.message, format!("'{bad}' is not a valid UCUM unit"));
            assert!(convert(1.0, from, to).is_none(), "{from} -> {to}");
        }
        // UCUM `ft` is a femtometric ton.
        assert_eq!(
            convert_units(1.0, "ft", "m", UnitSystem::Ucum)
                .unwrap_err()
                .message,
            "Cannot convert from 1 femtometric_ton to 1 meter"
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

    /// A negative zero keeps its sign through the multiplication.
    #[test]
    fn negative_zero_keeps_its_sign() {
        let converted = convert(-0.0, "kg", "g").unwrap();
        assert_eq!(converted, 0.0);
        assert!(converted.is_sign_negative());
    }
}
