//! Verified checked exponent arithmetic for `linkml-map-core::decimal`.
//!
//! All functions in this module are dual-compiled:
//! - Under `cargo`, they compile to zero-dependency Rust directly into `linkml-map-core`.
//! - Under Verus, every function is formally verified against mathematical `int`
//!   arithmetic with zero `i64`/`i128` overflow or underflow for all inputs.

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// Python's `decimal.MAX_EMAX`: the largest adjusted exponent a `Decimal` can be
/// constructed with (`999_999_999_999_999_999`).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const MAX_EMAX: i64 = 999_999_999_999_999_999;

/// Python's `decimal.MIN_ETINY`: the smallest exponent a `Decimal` can be
/// constructed with (`-1_999_999_999_999_999_997`).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const MIN_ETINY: i64 = -1_999_999_999_999_999_997;

/// Symmetric magnitude bound matching [`MAX_EMAX`].
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const MAX_EXP: i64 = MAX_EMAX;

/// Default context precision (`prec = 28`).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const CONTEXT_PRECISION: usize = 28;

/// Default context maximum adjusted exponent (`Emax = 999_999`).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const CONTEXT_EMAX: i64 = 999_999;

/// Default context minimum exponent (`Etiny = Emin - prec + 1 = -1_000_026`).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const CONTEXT_ETINY: i64 = -1_000_026;

/// Longest fixed-point spelling `Decimal::to_fixed_string` will build (`2^28`).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const MAX_FIXED_LEN: i64 = 1 << 28;

crate::verus_only! {
    /// Mathematical specification of a valid Python `Decimal` exponent + coefficient length.
    pub open spec fn valid_decimal_exp(exp: int, coeff_len: int) -> bool {
        coeff_len >= 1
            && MIN_ETINY as int <= exp
            && exp + coeff_len - 1 <= MAX_EMAX as int
    }

    /// Mathematical specification of the adjusted exponent (`exp + coeff_len - 1`).
    pub open spec fn spec_adjusted_exp(exp: int, coeff_len: int) -> int {
        exp + coeff_len - 1
    }

    /// Mathematical specification of the number of digits to drop during `Decimal::normalize`.
    pub open spec fn spec_normalize_drop(exp: int, coeff_len: int) -> int {
        let to_prec: int = if coeff_len > CONTEXT_PRECISION as int {
            coeff_len - CONTEXT_PRECISION as int
        } else {
            0
        };
        let to_etiny: int = if CONTEXT_ETINY as int > exp {
            CONTEXT_ETINY as int - exp
        } else {
            0
        };
        if to_prec >= to_etiny { to_prec } else { to_etiny }
    }

    /// Proof that any valid Python `Decimal` has an adjusted exponent, decimal-point
    /// offset (`exp + coeff_len`), and `CONTEXT_ETINY - exp` difference that all fit
    /// strictly inside `i64` without overflow.
    pub proof fn lemma_valid_decimal_exp_fits_i64(exp: int, coeff_len: int)
        requires
            valid_decimal_exp(exp, coeff_len),
        ensures
            i64::MIN as int <= exp <= i64::MAX as int,
            i64::MIN as int <= spec_adjusted_exp(exp, coeff_len) <= i64::MAX as int,
            i64::MIN as int <= exp + coeff_len <= i64::MAX as int,
            i64::MIN as int <= CONTEXT_ETINY as int - exp <= i64::MAX as int,
    {
    }

    /// Proof that folding `k` trailing zeros (`0 <= k < coeff_len`) into `exp`
    /// preserves the adjusted exponent and keeps the exponent within `[MIN_ETINY, MAX_EMAX]`.
    pub proof fn lemma_trim_preserves_valid_exp(exp: int, coeff_len: int, k: int)
        requires
            valid_decimal_exp(exp, coeff_len),
            0 <= k < coeff_len,
        ensures
            valid_decimal_exp(exp + k, coeff_len - k),
            spec_adjusted_exp(exp + k, coeff_len - k) == spec_adjusted_exp(exp, coeff_len),
    {
    }
}

/// Checked exponent addition within an arbitrary inclusive `[min_exp, max_exp]` range.
///
/// Overflow-free for all `i64` inputs. Returns `Some(a + b)` iff `min_exp <= a + b <= max_exp`
/// in mathematical integer arithmetic.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        match ret {
            Some(r) => r as int == a as int + b as int
                && (min_exp as int) <= (r as int)
                && (r as int) <= (max_exp as int),
            None => (a as int + b as int) < (min_exp as int)
                || (a as int + b as int) > (max_exp as int),
        }
))]
pub fn checked_add_exp_range(a: i64, b: i64, min_exp: i64, max_exp: i64) -> Option<i64> {
    let sum: i128 = (a as i128) + (b as i128);
    if sum >= (min_exp as i128) && sum <= (max_exp as i128) {
        Some(sum as i64)
    } else {
        None
    }
}

/// Checked exponent subtraction within an arbitrary inclusive `[min_exp, max_exp]` range.
///
/// Overflow-free for all `i64` inputs. Returns `Some(a - b)` iff `min_exp <= a - b <= max_exp`
/// in mathematical integer arithmetic.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        match ret {
            Some(r) => r as int == a as int - b as int
                && (min_exp as int) <= (r as int)
                && (r as int) <= (max_exp as int),
            None => (a as int - b as int) < (min_exp as int)
                || (a as int - b as int) > (max_exp as int),
        }
))]
pub fn checked_sub_exp_range(a: i64, b: i64, min_exp: i64, max_exp: i64) -> Option<i64> {
    let diff: i128 = (a as i128) - (b as i128);
    if diff >= (min_exp as i128) && diff <= (max_exp as i128) {
        Some(diff as i64)
    } else {
        None
    }
}

/// Checked exponent addition within the symmetric inclusive range `[-limit, limit]`.
///
/// Overflow-free for all `i64` inputs (returns `None` if `limit < 0`).
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        match ret {
            Some(r) => r as int == a as int + b as int
                && -(limit as int) <= (r as int)
                && (r as int) <= (limit as int),
            None => (a as int + b as int) < -(limit as int)
                || (a as int + b as int) > (limit as int),
        }
))]
pub fn checked_add_exp(a: i64, b: i64, limit: i64) -> Option<i64> {
    if limit < 0 {
        return None;
    }
    checked_add_exp_range(a, b, -limit, limit)
}

/// Checked exponent subtraction within the symmetric inclusive range `[-limit, limit]`.
///
/// Overflow-free for all `i64` inputs (returns `None` if `limit < 0`).
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        match ret {
            Some(r) => r as int == a as int - b as int
                && -(limit as int) <= (r as int)
                && (r as int) <= (limit as int),
            None => (a as int - b as int) < -(limit as int)
                || (a as int - b as int) > (limit as int),
        }
))]
pub fn checked_sub_exp(a: i64, b: i64, limit: i64) -> Option<i64> {
    if limit < 0 {
        return None;
    }
    checked_sub_exp_range(a, b, -limit, limit)
}

/// Checked shift of an exponent by a non-negative `delta: usize` within `[min_exp, max_exp]`.
///
/// Overflow-free for all `i64` / `usize` inputs.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        match ret {
            Some(r) => r as int == exp as int + delta as int
                && (min_exp as int) <= (r as int)
                && (r as int) <= (max_exp as int),
            None => (exp as int + delta as int) < (min_exp as int)
                || (exp as int + delta as int) > (max_exp as int),
        }
))]
pub fn checked_shift_exp_range(exp: i64, delta: usize, min_exp: i64, max_exp: i64) -> Option<i64> {
    let sum: i128 = (exp as i128) + (delta as i128);
    if sum >= (min_exp as i128) && sum <= (max_exp as i128) {
        Some(sum as i64)
    } else {
        None
    }
}

/// Checked shift of an exponent by a non-negative `delta: usize` within `[-limit, limit]`.
///
/// Overflow-free for all `i64` / `usize` inputs (returns `None` if `limit < 0`).
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        match ret {
            Some(r) => r as int == exp as int + delta as int
                && -(limit as int) <= (r as int)
                && (r as int) <= (limit as int),
            None => (exp as int + delta as int) < -(limit as int)
                || (exp as int + delta as int) > (limit as int),
        }
))]
pub fn checked_shift_exp(exp: i64, delta: usize, limit: i64) -> Option<i64> {
    if limit < 0 {
        return None;
    }
    checked_shift_exp_range(exp, delta, -limit, limit)
}

/// Validate a parsed Python decimal exponent (`raw_exp - frac_len`) against
/// Python's absolute construction limits (`MIN_ETINY` and `MAX_EMAX`).
///
/// Overflow-free for all `i128` / `usize` inputs.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        match ret {
            Some(e) => e as int == raw_exp as int - frac_len as int
                && valid_decimal_exp(e as int, coeff_len as int),
            None => !valid_decimal_exp(raw_exp as int - frac_len as int, coeff_len as int),
        }
))]
pub fn validate_parsed_exp(raw_exp: i128, frac_len: usize, coeff_len: usize) -> Option<i64> {
    if coeff_len == 0 {
        return None;
    }
    if raw_exp < (MIN_ETINY as i128) {
        return None;
    }
    let exp: i128 = raw_exp - (frac_len as i128);
    if exp < (MIN_ETINY as i128) || exp > (MAX_EMAX as i128) {
        return None;
    }
    let adjusted: i128 = exp + (coeff_len as i128) - 1;
    if adjusted > (MAX_EMAX as i128) {
        return None;
    }
    Some(exp as i64)
}

/// Compute the adjusted exponent `exp + coeff_len - 1` without `i64` overflow.
///
/// Returns `None` iff `coeff_len == 0` or the mathematical result is outside `i64`.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        match ret {
            Some(adj) => coeff_len >= 1
                && adj as int == spec_adjusted_exp(exp as int, coeff_len as int),
            None => coeff_len == 0
                || spec_adjusted_exp(exp as int, coeff_len as int) < i64::MIN as int
                || spec_adjusted_exp(exp as int, coeff_len as int) > i64::MAX as int,
        }
))]
pub fn adjusted_exp(exp: i64, coeff_len: usize) -> Option<i64> {
    if coeff_len == 0 {
        return None;
    }
    let adj: i128 = (exp as i128) + (coeff_len as i128) - 1;
    if adj >= (i64::MIN as i128) && adj <= (i64::MAX as i128) {
        Some(adj as i64)
    } else {
        None
    }
}

/// Compute the number of digits to drop during `Decimal::normalize` under the
/// default context (`prec = 28`, `Etiny = -1_000_026`), without `i64` overflow.
///
/// Returns `Some(drop)` iff the mathematical drop count fits in `i64`.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        match ret {
            Some(drop) => drop as int == spec_normalize_drop(exp as int, coeff_len as int)
                && drop >= 0,
            None => spec_normalize_drop(exp as int, coeff_len as int) > i64::MAX as int,
        }
))]
pub fn normalize_drop_count(exp: i64, coeff_len: usize) -> Option<i64> {
    let to_precision: i128 = if coeff_len > CONTEXT_PRECISION {
        (coeff_len as i128) - (CONTEXT_PRECISION as i128)
    } else {
        0
    };
    let to_etiny_diff: i128 = (CONTEXT_ETINY as i128) - (exp as i128);
    let to_etiny: i128 = if to_etiny_diff > 0 { to_etiny_diff } else { 0 };
    let drop: i128 = if to_precision >= to_etiny {
        to_precision
    } else {
        to_etiny
    };
    if drop <= (i64::MAX as i128) {
        Some(drop as i64)
    } else {
        None
    }
}

#[cfg(all(test, not(verus_keep_ghost)))]
mod tests {
    use super::*;

    #[test]
    fn checked_add_and_sub_extreme_bounds() {
        assert_eq!(checked_add_exp(i64::MAX, 1, MAX_EXP), None);
        assert_eq!(checked_add_exp(i64::MIN, -1, MAX_EXP), None);
        assert_eq!(checked_add_exp(0, 0, -1), None);
        assert_eq!(checked_add_exp(MAX_EXP, 0, MAX_EXP), Some(MAX_EXP));
        assert_eq!(checked_add_exp(MAX_EXP, 1, MAX_EXP), None);
        assert_eq!(checked_sub_exp(i64::MIN, 1, MAX_EXP), None);
        assert_eq!(checked_sub_exp(i64::MAX, -1, MAX_EXP), None);
        assert_eq!(checked_sub_exp(0, MAX_EXP, MAX_EXP), Some(-MAX_EXP));
        assert_eq!(checked_sub_exp(-1, MAX_EXP, MAX_EXP), None);
        assert_eq!(checked_shift_exp(MAX_EXP - 5, 5, MAX_EXP), Some(MAX_EXP));
        assert_eq!(checked_shift_exp(MAX_EXP - 5, 6, MAX_EXP), None);
        assert_eq!(checked_shift_exp(0, 0, -1), None);
    }

    #[test]
    fn validate_parsed_exp_boundaries() {
        assert_eq!(validate_parsed_exp(MAX_EMAX as i128, 0, 1), Some(MAX_EMAX));
        assert_eq!(validate_parsed_exp(MAX_EMAX as i128, 0, 2), None);
        assert_eq!(
            validate_parsed_exp(MIN_ETINY as i128, 0, 1),
            Some(MIN_ETINY)
        );
        assert_eq!(validate_parsed_exp((MIN_ETINY as i128) - 1, 0, 1), None);
        assert_eq!(validate_parsed_exp(i128::MIN, 10, 1), None);
        assert_eq!(validate_parsed_exp(i128::MAX, 0, 1), None);
        assert_eq!(validate_parsed_exp(0, 0, 0), None);
    }

    #[test]
    fn adjusted_and_normalize_drop_boundaries() {
        assert_eq!(adjusted_exp(0, 0), None);
        assert_eq!(adjusted_exp(i64::MAX, 2), None);
        assert_eq!(adjusted_exp(MIN_ETINY, 1), Some(MIN_ETINY));
        assert_eq!(
            normalize_drop_count(i64::MIN, 1),
            Some((CONTEXT_ETINY as i128 - i64::MIN as i128) as i64)
        );
        assert_eq!(normalize_drop_count(0, usize::MAX), None);
        assert_eq!(
            normalize_drop_count(MIN_ETINY, 1),
            Some(CONTEXT_ETINY - MIN_ETINY)
        );
        assert_eq!(normalize_drop_count(0, 30), Some(2));
    }
}

