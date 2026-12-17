//! Verified dimensional analysis and unit-compatibility kernel for `linkml-map-core::engine::units`.
//!
//! All functions in this module are dual-compiled:
//! - Under `cargo`, they compile to zero-dependency Rust directly into `linkml-map-core`.
//! - Under Verus, every function and algebraic law is formally verified against
//!   exact mathematical specifications:
//!   - `dims_compatible` is an equivalence relation (reflexive, symmetric, transitive).
//!   - `check_conversion_compatible` accepts iff dimensions match and rejects all mismatches.
//!   - `scalar_dim_of` / `from_scalar_dim` form a verified round-trip bijection on ratio-eligible
//!     dimensions while excluding affine/composite dimensions (`Temperature`, `Pressure`, `Ratio`).
//!   - `classify_bridge` and `check_conversion_with_bridge` verify substance-bridge soundness
//!     (distinct dimensions required, substance parameters required, matching denominators required,
//!     and exact symmetry/invertibility of every bridge).

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// The non-ratio dimensions usable as numerator or denominator of a [`RatioDim`].
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScalarDim {
    Length,
    Mass,
    Volume,
    AmountOfSubstance,
    Time,
    Activity,
    EnzymeActivity,
    Equivalents,
    Count,
}

/// A compound ratio dimension `num / den`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RatioDim {
    pub num: ScalarDim,
    pub den: ScalarDim,
}

/// A physical dimension. Direct conversion is only defined within one dimension.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dimension {
    Length,
    Mass,
    Volume,
    Temperature,
    Time,
    Pressure,
    AmountOfSubstance,
    /// International units (IU) — arbitrary biological activity. Scales within
    /// itself (IU↔mIU); cannot convert to mass without a substance-specific
    /// potency, so it stays its own dimension.
    Activity,
    /// Enzyme catalytic activity (U = µmol/min, katal = mol/s).
    EnzymeActivity,
    /// Equivalents (Eq) — moles × valence. Bridges to molar only with a valence.
    Equivalents,
    /// Dimensionless counts (cells, particles): `10*9`, `/uL`, etc.
    Count,
    /// A ratio `numerator_dimension / denominator_dimension`.
    Ratio(RatioDim),
}

/// Error returned when two dimensions are not compatible for conversion.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DimMismatch {
    pub src: Dimension,
    pub tgt: Dimension,
}

/// Substance-specific bridge connecting two otherwise-incompatible dimensions
/// (bare scalars or `num/den` ratios sharing the same denominator).
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BridgeKind {
    /// Mass → amount of substance (`1 / molecular_weight`).
    MassToAmount,
    /// Amount of substance → mass (`molecular_weight`).
    AmountToMass,
    /// Equivalents → amount of substance (`1 / valence`).
    EquivalentsToAmount,
    /// Amount of substance → equivalents (`valence`).
    AmountToEquivalents,
    /// Mass → equivalents (`valence / molecular_weight`).
    MassToEquivalents,
    /// Equivalents → mass (`molecular_weight / valence`).
    EquivalentsToMass,
}

/// Verified conversion plan for converting from `src` to `tgt`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConversionPlan {
    /// Same dimension: direct affine/linear conversion.
    Direct,
    /// Different dimensions connected by an authorized substance bridge.
    Bridge(BridgeKind),
}

crate::verus_only! {
    /// Specification of dimensional compatibility (exact equality).
    pub open spec fn spec_dims_compatible(a: Dimension, b: Dimension) -> bool {
        a == b
    }

    /// Specification of [`scalar_dim_of`].
    pub open spec fn spec_scalar_dim_of(dim: Dimension) -> Option<ScalarDim> {
        match dim {
            Dimension::Length => Some(ScalarDim::Length),
            Dimension::Mass => Some(ScalarDim::Mass),
            Dimension::Volume => Some(ScalarDim::Volume),
            Dimension::AmountOfSubstance => Some(ScalarDim::AmountOfSubstance),
            Dimension::Time => Some(ScalarDim::Time),
            Dimension::Activity => Some(ScalarDim::Activity),
            Dimension::EnzymeActivity => Some(ScalarDim::EnzymeActivity),
            Dimension::Equivalents => Some(ScalarDim::Equivalents),
            Dimension::Count => Some(ScalarDim::Count),
            Dimension::Temperature => None,
            Dimension::Pressure => None,
            Dimension::Ratio(_) => None,
        }
    }

    /// Specification of [`from_scalar_dim`].
    pub open spec fn spec_from_scalar_dim(s: ScalarDim) -> Dimension {
        match s {
            ScalarDim::Length => Dimension::Length,
            ScalarDim::Mass => Dimension::Mass,
            ScalarDim::Volume => Dimension::Volume,
            ScalarDim::AmountOfSubstance => Dimension::AmountOfSubstance,
            ScalarDim::Time => Dimension::Time,
            ScalarDim::Activity => Dimension::Activity,
            ScalarDim::EnzymeActivity => Dimension::EnzymeActivity,
            ScalarDim::Equivalents => Dimension::Equivalents,
            ScalarDim::Count => Dimension::Count,
        }
    }

    /// Specification of [`make_ratio_dim`].
    pub open spec fn spec_make_ratio_dim(num: Dimension, den: Dimension) -> Option<Dimension> {
        match (spec_scalar_dim_of(num), spec_scalar_dim_of(den)) {
            (Some(n), Some(d)) => Some(Dimension::Ratio(RatioDim { num: n, den: d })),
            _ => None,
        }
    }

    /// Specification of [`bridge_parts`].
    pub open spec fn spec_bridge_parts(d: Dimension) -> Option<(ScalarDim, Option<ScalarDim>)> {
        match d {
            Dimension::Mass => Some((ScalarDim::Mass, None)),
            Dimension::AmountOfSubstance => Some((ScalarDim::AmountOfSubstance, None)),
            Dimension::Equivalents => Some((ScalarDim::Equivalents, None)),
            Dimension::Ratio(r) => Some((r.num, Some(r.den))),
            _ => None,
        }
    }

    /// Inverse direction of a [`BridgeKind`].
    pub open spec fn spec_invert_bridge(k: BridgeKind) -> BridgeKind {
        match k {
            BridgeKind::MassToAmount => BridgeKind::AmountToMass,
            BridgeKind::AmountToMass => BridgeKind::MassToAmount,
            BridgeKind::EquivalentsToAmount => BridgeKind::AmountToEquivalents,
            BridgeKind::AmountToEquivalents => BridgeKind::EquivalentsToAmount,
            BridgeKind::MassToEquivalents => BridgeKind::EquivalentsToMass,
            BridgeKind::EquivalentsToMass => BridgeKind::MassToEquivalents,
        }
    }

    /// Specification of [`classify_bridge`].
    pub open spec fn spec_classify_bridge(
        from: Dimension,
        to: Dimension,
        has_mw: bool,
        has_valence: bool,
    ) -> Option<BridgeKind> {
        match (spec_bridge_parts(from), spec_bridge_parts(to)) {
            (Some((f_num, f_den)), Some((t_num, t_den))) => {
                if f_den != t_den {
                    None
                } else if has_mw && f_num == ScalarDim::Mass && t_num == ScalarDim::AmountOfSubstance {
                    Some(BridgeKind::MassToAmount)
                } else if has_mw && f_num == ScalarDim::AmountOfSubstance && t_num == ScalarDim::Mass {
                    Some(BridgeKind::AmountToMass)
                } else if has_valence && f_num == ScalarDim::Equivalents && t_num == ScalarDim::AmountOfSubstance {
                    Some(BridgeKind::EquivalentsToAmount)
                } else if has_valence && f_num == ScalarDim::AmountOfSubstance && t_num == ScalarDim::Equivalents {
                    Some(BridgeKind::AmountToEquivalents)
                } else if has_mw && has_valence && f_num == ScalarDim::Mass && t_num == ScalarDim::Equivalents {
                    Some(BridgeKind::MassToEquivalents)
                } else if has_mw && has_valence && f_num == ScalarDim::Equivalents && t_num == ScalarDim::Mass {
                    Some(BridgeKind::EquivalentsToMass)
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    /// Specification of [`check_conversion_with_bridge`].
    pub open spec fn spec_check_conversion_with_bridge(
        src: Dimension,
        tgt: Dimension,
        has_mw: bool,
        has_valence: bool,
    ) -> Result<ConversionPlan, DimMismatch> {
        if spec_dims_compatible(src, tgt) {
            Ok(ConversionPlan::Direct)
        } else {
            match spec_classify_bridge(src, tgt, has_mw, has_valence) {
                Some(kind) => Ok(ConversionPlan::Bridge(kind)),
                None => Err(DimMismatch { src, tgt }),
            }
        }
    }

    /// Proof: dimensional compatibility is reflexive.
    pub proof fn lemma_dims_compatible_reflexive(a: Dimension)
        ensures
            spec_dims_compatible(a, a),
    {
    }

    /// Proof: dimensional compatibility is symmetric.
    pub proof fn lemma_dims_compatible_symmetric(a: Dimension, b: Dimension)
        ensures
            spec_dims_compatible(a, b) == spec_dims_compatible(b, a),
    {
    }

    /// Proof: dimensional compatibility is transitive.
    pub proof fn lemma_dims_compatible_transitive(a: Dimension, b: Dimension, c: Dimension)
        requires
            spec_dims_compatible(a, b),
            spec_dims_compatible(b, c),
        ensures
            spec_dims_compatible(a, c),
    {
    }

    /// Proof: `scalar_dim_of` is a left inverse of `from_scalar_dim`.
    pub proof fn lemma_scalar_dim_roundtrip(s: ScalarDim)
        ensures
            spec_scalar_dim_of(spec_from_scalar_dim(s)) == Some(s),
    {
    }

    /// Proof: `from_scalar_dim` recovers the exact `Dimension` whenever `scalar_dim_of` succeeds.
    pub proof fn lemma_scalar_dim_injective(d: Dimension, s: ScalarDim)
        requires
            spec_scalar_dim_of(d) == Some(s),
        ensures
            spec_from_scalar_dim(s) == d,
    {
    }

    /// Proof: affine/non-ratio dimensions (`Temperature`, `Pressure`) and nested `Ratio`
    /// dimensions can never appear as a ratio leg.
    pub proof fn lemma_ratio_dim_excludes_affine_and_nested(num: Dimension, den: Dimension)
        requires
            matches!(num, Dimension::Temperature | Dimension::Pressure | Dimension::Ratio(_))
                || matches!(den, Dimension::Temperature | Dimension::Pressure | Dimension::Ratio(_)),
        ensures
            spec_make_ratio_dim(num, den).is_none(),
    {
    }

    /// Proof: substance bridges never fire on identical dimensions.
    pub proof fn lemma_bridge_requires_distinct_dims(
        from: Dimension,
        to: Dimension,
        has_mw: bool,
        has_valence: bool,
    )
        requires
            from == to,
        ensures
            spec_classify_bridge(from, to, has_mw, has_valence).is_none(),
    {
    }

    /// Proof: without molecular weight or valence, no substance bridge is ever permitted.
    pub proof fn lemma_bridge_requires_substance_param(from: Dimension, to: Dimension)
        ensures
            spec_classify_bridge(from, to, false, false).is_none(),
    {
    }

    /// Proof: every substance bridge is symmetric and invertible (and inversion is an involution).
    pub proof fn lemma_bridge_symmetric_invertible(
        from: Dimension,
        to: Dimension,
        has_mw: bool,
        has_valence: bool,
    )
        ensures
            match spec_classify_bridge(from, to, has_mw, has_valence) {
                Some(k) =>
                    spec_classify_bridge(to, from, has_mw, has_valence)
                        == Some(spec_invert_bridge(k))
                    && spec_invert_bridge(spec_invert_bridge(k)) == k,
                None => spec_classify_bridge(to, from, has_mw, has_valence).is_none(),
            },
    {
    }

    /// Proof: any valid bridge requires matching denominators (both scalar or same ratio denominator).
    pub proof fn lemma_bridge_preserves_denominator(
        from: Dimension,
        to: Dimension,
        has_mw: bool,
        has_valence: bool,
    )
        requires
            spec_classify_bridge(from, to, has_mw, has_valence).is_some(),
        ensures
            spec_bridge_parts(from).is_some(),
            spec_bridge_parts(to).is_some(),
            spec_bridge_parts(from).unwrap().1 == spec_bridge_parts(to).unwrap().1,
    {
    }

    /// Proof: without substance parameters, incompatible dimensions are always rejected.
    pub proof fn lemma_incompatible_without_bridge_rejected(src: Dimension, tgt: Dimension)
        requires
            !spec_dims_compatible(src, tgt),
        ensures
            spec_check_conversion_with_bridge(src, tgt, false, false)
                == Err(DimMismatch { src, tgt }),
    {
    }
}

/// Verified equality on [`ScalarDim`].
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret == (a == b),
))]
pub fn scalar_dim_eq(a: ScalarDim, b: ScalarDim) -> bool {
    matches!(
        (a, b),
        (ScalarDim::Length, ScalarDim::Length)
            | (ScalarDim::Mass, ScalarDim::Mass)
            | (ScalarDim::Volume, ScalarDim::Volume)
            | (ScalarDim::AmountOfSubstance, ScalarDim::AmountOfSubstance)
            | (ScalarDim::Time, ScalarDim::Time)
            | (ScalarDim::Activity, ScalarDim::Activity)
            | (ScalarDim::EnzymeActivity, ScalarDim::EnzymeActivity)
            | (ScalarDim::Equivalents, ScalarDim::Equivalents)
            | (ScalarDim::Count, ScalarDim::Count)
    )
}

/// Verified equality on [`RatioDim`].
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret == (a == b),
))]
pub fn ratio_dim_eq(a: RatioDim, b: RatioDim) -> bool {
    scalar_dim_eq(a.num, b.num) && scalar_dim_eq(a.den, b.den)
}

/// Check whether two physical dimensions are directly compatible.
///
/// Proved to be an equivalence relation (reflexive, symmetric, transitive)
/// matching exact structural equality on [`Dimension`].
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret == spec_dims_compatible(a, b),
))]
pub fn dims_compatible(a: Dimension, b: Dimension) -> bool {
    match (a, b) {
        (Dimension::Length, Dimension::Length) => true,
        (Dimension::Mass, Dimension::Mass) => true,
        (Dimension::Volume, Dimension::Volume) => true,
        (Dimension::Temperature, Dimension::Temperature) => true,
        (Dimension::Time, Dimension::Time) => true,
        (Dimension::Pressure, Dimension::Pressure) => true,
        (Dimension::AmountOfSubstance, Dimension::AmountOfSubstance) => true,
        (Dimension::Activity, Dimension::Activity) => true,
        (Dimension::EnzymeActivity, Dimension::EnzymeActivity) => true,
        (Dimension::Equivalents, Dimension::Equivalents) => true,
        (Dimension::Count, Dimension::Count) => true,
        (Dimension::Ratio(ra), Dimension::Ratio(rb)) => ratio_dim_eq(ra, rb),
        _ => false,
    }
}

/// Map a non-ratio dimension to its [`ScalarDim`] (for ratio composition).
///
/// `Temperature`, `Pressure`, and `Ratio` cannot appear as a ratio leg and map to `None`.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret == spec_scalar_dim_of(dim),
))]
pub fn scalar_dim_of(dim: Dimension) -> Option<ScalarDim> {
    match dim {
        Dimension::Length => Some(ScalarDim::Length),
        Dimension::Mass => Some(ScalarDim::Mass),
        Dimension::Volume => Some(ScalarDim::Volume),
        Dimension::AmountOfSubstance => Some(ScalarDim::AmountOfSubstance),
        Dimension::Time => Some(ScalarDim::Time),
        Dimension::Activity => Some(ScalarDim::Activity),
        Dimension::EnzymeActivity => Some(ScalarDim::EnzymeActivity),
        Dimension::Equivalents => Some(ScalarDim::Equivalents),
        Dimension::Count => Some(ScalarDim::Count),
        Dimension::Temperature | Dimension::Pressure | Dimension::Ratio(_) => None,
    }
}

/// Embed a [`ScalarDim`] back into [`Dimension`].
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret == spec_from_scalar_dim(s),
))]
pub fn from_scalar_dim(s: ScalarDim) -> Dimension {
    match s {
        ScalarDim::Length => Dimension::Length,
        ScalarDim::Mass => Dimension::Mass,
        ScalarDim::Volume => Dimension::Volume,
        ScalarDim::AmountOfSubstance => Dimension::AmountOfSubstance,
        ScalarDim::Time => Dimension::Time,
        ScalarDim::Activity => Dimension::Activity,
        ScalarDim::EnzymeActivity => Dimension::EnzymeActivity,
        ScalarDim::Equivalents => Dimension::Equivalents,
        ScalarDim::Count => Dimension::Count,
    }
}

/// Construct a [`Dimension::Ratio`] from numerator and denominator dimensions
/// when both are ratio-eligible scalar dimensions.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret == spec_make_ratio_dim(num, den),
))]
pub fn make_ratio_dim(num: Dimension, den: Dimension) -> Option<Dimension> {
    let num_dim = match scalar_dim_of(num) {
        Some(n) => n,
        None => return None,
    };
    let den_dim = match scalar_dim_of(den) {
        Some(d) => d,
        None => return None,
    };
    Some(Dimension::Ratio(RatioDim {
        num: num_dim,
        den: den_dim,
    }))
}

/// Check direct conversion compatibility between `src_dim` and `tgt_dim`.
///
/// Proves that incompatible dimensions are ALWAYS rejected with [`DimMismatch`]
/// and identical dimensions are ALWAYS accepted with `Ok(())`.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        match ret {
            Ok(()) => spec_dims_compatible(src_dim, tgt_dim),
            Err(e) => !spec_dims_compatible(src_dim, tgt_dim)
                && e.src == src_dim
                && e.tgt == tgt_dim,
        }
))]
pub fn check_conversion_compatible(
    src_dim: Dimension,
    tgt_dim: Dimension,
) -> Result<(), DimMismatch> {
    if dims_compatible(src_dim, tgt_dim) {
        Ok(())
    } else {
        Err(DimMismatch {
            src: src_dim,
            tgt: tgt_dim,
        })
    }
}

/// Extract `(numerator_dim, optional_denominator_dim)` for dimensions eligible
/// to participate in a substance bridge (`Mass`, `AmountOfSubstance`, `Equivalents`,
/// or any `Ratio` whose numerator carries one of those).
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret == spec_bridge_parts(d),
))]
pub fn bridge_parts(d: Dimension) -> Option<(ScalarDim, Option<ScalarDim>)> {
    match d {
        Dimension::Mass => Some((ScalarDim::Mass, None)),
        Dimension::AmountOfSubstance => Some((ScalarDim::AmountOfSubstance, None)),
        Dimension::Equivalents => Some((ScalarDim::Equivalents, None)),
        Dimension::Ratio(r) => Some((r.num, Some(r.den))),
        _ => None,
    }
}

/// Verified equality on `Option<ScalarDim>`.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret == (a == b),
))]
fn opt_scalar_dim_eq(a: Option<ScalarDim>, b: Option<ScalarDim>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => scalar_dim_eq(x, y),
        _ => false,
    }
}

/// Classify whether a substance bridge connects `from` to `to` given the
/// availability of a positive `molecular_weight` (`has_mw`) and/or `valence`
/// (`has_valence`).
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret == spec_classify_bridge(from, to, has_mw, has_valence),
))]
pub fn classify_bridge(
    from: Dimension,
    to: Dimension,
    has_mw: bool,
    has_valence: bool,
) -> Option<BridgeKind> {
    let (f_num, f_den) = match bridge_parts(from) {
        Some(p) => p,
        None => return None,
    };
    let (t_num, t_den) = match bridge_parts(to) {
        Some(p) => p,
        None => return None,
    };
    if !opt_scalar_dim_eq(f_den, t_den) {
        return None;
    }
    if has_mw {
        match (f_num, t_num) {
            (ScalarDim::Mass, ScalarDim::AmountOfSubstance) => {
                return Some(BridgeKind::MassToAmount);
            }
            (ScalarDim::AmountOfSubstance, ScalarDim::Mass) => {
                return Some(BridgeKind::AmountToMass);
            }
            _ => {}
        }
    }
    if has_valence {
        match (f_num, t_num) {
            (ScalarDim::Equivalents, ScalarDim::AmountOfSubstance) => {
                return Some(BridgeKind::EquivalentsToAmount);
            }
            (ScalarDim::AmountOfSubstance, ScalarDim::Equivalents) => {
                return Some(BridgeKind::AmountToEquivalents);
            }
            _ => {}
        }
    }
    if has_mw && has_valence {
        match (f_num, t_num) {
            (ScalarDim::Mass, ScalarDim::Equivalents) => {
                return Some(BridgeKind::MassToEquivalents);
            }
            (ScalarDim::Equivalents, ScalarDim::Mass) => {
                return Some(BridgeKind::EquivalentsToMass);
            }
            _ => {}
        }
    }
    None
}

/// Check conversion compatibility between `src_dim` and `tgt_dim`, allowing an
/// authorized substance bridge when `has_mw` / `has_valence` are provided.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret == spec_check_conversion_with_bridge(src_dim, tgt_dim, has_mw, has_valence),
))]
pub fn check_conversion_with_bridge(
    src_dim: Dimension,
    tgt_dim: Dimension,
    has_mw: bool,
    has_valence: bool,
) -> Result<ConversionPlan, DimMismatch> {
    if dims_compatible(src_dim, tgt_dim) {
        return Ok(ConversionPlan::Direct);
    }
    match classify_bridge(src_dim, tgt_dim, has_mw, has_valence) {
        Some(kind) => Ok(ConversionPlan::Bridge(kind)),
        None => Err(DimMismatch {
            src: src_dim,
            tgt: tgt_dim,
        }),
    }
}

#[cfg(all(test, not(verus_keep_ghost)))]
mod tests {
    use super::*;

    const ALL_SCALARS: [ScalarDim; 9] = [
        ScalarDim::Length,
        ScalarDim::Mass,
        ScalarDim::Volume,
        ScalarDim::AmountOfSubstance,
        ScalarDim::Time,
        ScalarDim::Activity,
        ScalarDim::EnzymeActivity,
        ScalarDim::Equivalents,
        ScalarDim::Count,
    ];

    fn sample_dimensions() -> Vec<Dimension> {
        let mut dims = vec![
            Dimension::Length,
            Dimension::Mass,
            Dimension::Volume,
            Dimension::Temperature,
            Dimension::Time,
            Dimension::Pressure,
            Dimension::AmountOfSubstance,
            Dimension::Activity,
            Dimension::EnzymeActivity,
            Dimension::Equivalents,
            Dimension::Count,
        ];
        for &n in &ALL_SCALARS {
            for &d in &ALL_SCALARS {
                dims.push(Dimension::Ratio(RatioDim { num: n, den: d }));
            }
        }
        dims
    }

    #[test]
    fn dims_compatible_is_equivalence_relation() {
        let dims = sample_dimensions();
        for &a in &dims {
            assert!(dims_compatible(a, a));
            assert_eq!(check_conversion_compatible(a, a), Ok(()));
            for &b in &dims {
                assert_eq!(dims_compatible(a, b), dims_compatible(b, a));
                assert_eq!(dims_compatible(a, b), a == b);
                if a != b {
                    assert_eq!(
                        check_conversion_compatible(a, b),
                        Err(DimMismatch { src: a, tgt: b })
                    );
                }
            }
        }
    }

    #[test]
    fn scalar_dim_roundtrip_and_exclusions() {
        for &s in &ALL_SCALARS {
            let d = from_scalar_dim(s);
            assert_eq!(scalar_dim_of(d), Some(s));
        }
        assert_eq!(scalar_dim_of(Dimension::Temperature), None);
        assert_eq!(scalar_dim_of(Dimension::Pressure), None);
        let ratio = Dimension::Ratio(RatioDim {
            num: ScalarDim::Mass,
            den: ScalarDim::Volume,
        });
        assert_eq!(scalar_dim_of(ratio), None);
        assert_eq!(make_ratio_dim(Dimension::Mass, Dimension::Volume), Some(ratio));
        assert_eq!(make_ratio_dim(Dimension::Temperature, Dimension::Time), None);
        assert_eq!(make_ratio_dim(ratio, Dimension::Time), None);
    }

    #[test]
    fn bridge_classification_and_symmetry() {
        let mg_dl = Dimension::Ratio(RatioDim {
            num: ScalarDim::Mass,
            den: ScalarDim::Volume,
        });
        let mmol_l = Dimension::Ratio(RatioDim {
            num: ScalarDim::AmountOfSubstance,
            den: ScalarDim::Volume,
        });
        let meq_l = Dimension::Ratio(RatioDim {
            num: ScalarDim::Equivalents,
            den: ScalarDim::Volume,
        });
        let mmol_s = Dimension::Ratio(RatioDim {
            num: ScalarDim::AmountOfSubstance,
            den: ScalarDim::Time,
        });

        // No parameters -> rejected.
        assert_eq!(
            check_conversion_with_bridge(mg_dl, mmol_l, false, false),
            Err(DimMismatch {
                src: mg_dl,
                tgt: mmol_l,
            })
        );
        // With MW -> Mass <-> Amount.
        assert_eq!(
            check_conversion_with_bridge(mg_dl, mmol_l, true, false),
            Ok(ConversionPlan::Bridge(BridgeKind::MassToAmount))
        );
        assert_eq!(
            check_conversion_with_bridge(mmol_l, mg_dl, true, false),
            Ok(ConversionPlan::Bridge(BridgeKind::AmountToMass))
        );
        // Mismatched denominators -> rejected even with MW + valence.
        assert_eq!(
            check_conversion_with_bridge(mg_dl, mmol_s, true, true),
            Err(DimMismatch {
                src: mg_dl,
                tgt: mmol_s,
            })
        );
        // With valence -> Eq <-> Amount.
        assert_eq!(
            check_conversion_with_bridge(meq_l, mmol_l, false, true),
            Ok(ConversionPlan::Bridge(BridgeKind::EquivalentsToAmount))
        );
        assert_eq!(
            check_conversion_with_bridge(mmol_l, meq_l, false, true),
            Ok(ConversionPlan::Bridge(BridgeKind::AmountToEquivalents))
        );
        // Mass <-> Eq requires both MW and valence.
        assert_eq!(
            check_conversion_with_bridge(mg_dl, meq_l, true, false),
            Err(DimMismatch {
                src: mg_dl,
                tgt: meq_l,
            })
        );
        assert_eq!(
            check_conversion_with_bridge(mg_dl, meq_l, false, true),
            Err(DimMismatch {
                src: mg_dl,
                tgt: meq_l,
            })
        );
        assert_eq!(
            check_conversion_with_bridge(mg_dl, meq_l, true, true),
            Ok(ConversionPlan::Bridge(BridgeKind::MassToEquivalents))
        );
        assert_eq!(
            check_conversion_with_bridge(meq_l, mg_dl, true, true),
            Ok(ConversionPlan::Bridge(BridgeKind::EquivalentsToMass))
        );
        // Same dimension always produces Direct.
        assert_eq!(
            check_conversion_with_bridge(mg_dl, mg_dl, true, true),
            Ok(ConversionPlan::Direct)
        );
    }
}
