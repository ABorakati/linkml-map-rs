//! Which Python `float` object a NaN is.
//!
//! CPython compares the items of a list, tuple or dict, and looks up `in`, `list.count`,
//! `list.index` and set and dict keys, with `PyObject_RichCompareBool`, which answers `True` for
//! the same object before it calls `==` (`Objects/object.c`; `list_richcompare` also skips an
//! identical pair itself). Every value but a NaN equals itself, so identity is only observable
//! through a NaN: `x = float("nan"); [x] == [x]` is `True` while `x == x` is `False`, and
//! `[float("nan")] == [float("nan")]` is `False`.
//!
//! Which NaNs are one object follows from where they come from:
//!
//! - every NaN PyYAML reads is `SafeConstructor.nan_value` (one object, `-inf / inf`, a negative
//!   NaN on x86-64), and every one `json.loads` reads is `json.decoder.NaN`: [`YAML_NAN`],
//!   [`JSON_NAN`];
//! - `math.nan` is one object: [`MATH_NAN`];
//! - every float operation (`+`, `-x`, `abs`, `float("nan")`, `math.sqrt`, ...) makes a new
//!   object, while reading a variable, an item or an attribute, `+x`, `float(x)` of a float,
//!   `max`/`min` and `sorted` hand back the object they were given.
//!
//! The port keeps the object in the NaN's payload, which no output shows (`repr` is `nan` for
//! every NaN, the sign aside, which is kept). A clone of a [`Value::Float`](crate::value::Value)
//! is a new reference to the same object; [`new_float`] gives a NaN result a payload no other
//! object has. A NaN with payload zero (`f64::NAN`, or a hardware result no path renumbered) is
//! identical to nothing, which is what comparing by value alone did before.

// gate:internal — engine-internal, not part of the binding-consumed surface.

use std::sync::atomic::{AtomicU64, Ordering};

const SIGN: u64 = 1 << 63;
const QUIET_NAN: u64 = 0x7FF8_0000_0000_0000;
/// The 51 payload bits below the quiet bit.
const PAYLOAD: u64 = (1 << 51) - 1;
/// Payloads below this are reserved for the shared objects; fresh ones start here.
const FIRST_FRESH: u64 = 16;

/// PyYAML's `SafeConstructor.nan_value` (`-inf_value / inf_value`: the sign bit is set).
pub const YAML_NAN: f64 = f64::from_bits(SIGN | QUIET_NAN | 1);
/// `json.decoder.NaN` (`float('nan')`).
pub const JSON_NAN: f64 = f64::from_bits(QUIET_NAN | 2);
/// `math.nan` (`float('nan')`).
pub const MATH_NAN: f64 = f64::from_bits(QUIET_NAN | 3);

static NEXT: AtomicU64 = AtomicU64::new(FIRST_FRESH);

/// `f` as a new float object: a NaN gets a payload of its own (its sign kept); any other value
/// is returned as it is.
#[inline]
#[must_use]
pub fn new_float(f: f64) -> f64 {
    if f.is_nan() { fresh_nan(f) } else { f }
}

#[cold]
#[inline(never)]
fn fresh_nan(f: f64) -> f64 {
    let payload = loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed) & PAYLOAD;
        // After 2**51 objects the counter wraps; skip the reserved payloads.
        if n >= FIRST_FRESH {
            break n;
        }
    };
    f64::from_bits((f.to_bits() & SIGN) | QUIET_NAN | payload)
}

/// Whether two floats are one NaN object: `a is b` where only identity `==` cannot see matters.
#[inline]
#[must_use]
pub fn same_nan_object(a: f64, b: f64) -> bool {
    a.is_nan() && a.to_bits() == b.to_bits() && a.to_bits() & PAYLOAD != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_nans_are_distinct_objects_and_keep_their_sign() {
        let a = new_float(f64::NAN);
        let b = new_float(f64::NAN);
        assert!(a.is_nan() && b.is_nan());
        assert!(same_nan_object(a, a));
        assert!(!same_nan_object(a, b));
        assert!(new_float(-f64::NAN).is_sign_negative());
        assert!(!new_float(f64::NAN).is_sign_negative());
        // A NaN operand's payload propagates through arithmetic; `new_float` renumbers it.
        let c = new_float(a + 1.0);
        assert!(!same_nan_object(a, c));
    }

    #[test]
    fn shared_objects_are_themselves_and_nothing_else() {
        for x in [YAML_NAN, JSON_NAN, MATH_NAN] {
            assert!(x.is_nan());
            assert!(same_nan_object(x, x));
        }
        assert!(!same_nan_object(YAML_NAN, JSON_NAN));
        assert!(!same_nan_object(JSON_NAN, MATH_NAN));
        assert!(YAML_NAN.is_sign_negative());
        // Untracked NaNs and other floats are identical to nothing here.
        assert!(!same_nan_object(f64::NAN, f64::NAN));
        assert!(!same_nan_object(1.5, 1.5));
        assert_eq!(new_float(1.5).to_bits(), 1.5f64.to_bits());
    }
}
