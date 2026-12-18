//! The Python numbers pint computes with: `int` (exact), `float` and, where a
//! negative base meets a fractional power, `complex`, with CPython 3.12's
//! arithmetic and exceptions (`int * float` converts the `int` first,
//! `int / int` rounds the exact quotient once, `int ** -n` is a `float` power,
//! and so on).

use std::cmp::Ordering;

use num_bigint::BigInt;
use num_traits::{Signed, ToPrimitive, Zero};

use crate::pyfmt::py_float_repr;
use crate::pynum::complex::{self, Complex64};
use crate::pynum::{self, IntRef, NumError};

/// A raised Python exception: its class and `str()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PyErr {
    pub class: &'static str,
    pub msg: String,
}

impl PyErr {
    pub fn new(class: &'static str, msg: impl Into<String>) -> Self {
        Self {
            class,
            msg: msg.into(),
        }
    }
}

pub(super) type PyResult<T> = Result<T, PyErr>;

/// Integers beyond this many bits are kept only as [`Num::Huge`]: no value
/// that large survives a conversion upstream (it is too large for a `float`
/// and has more than 4300 digits for `str`).
const MAX_INT_BITS: u64 = 20_000;

/// A Python number.
#[derive(Debug, Clone)]
pub(super) enum Num {
    Int(BigInt),
    /// An `int` too large to keep (more than [`MAX_INT_BITS`] bits), with its
    /// sign: every use of it upstream raises.
    Huge(bool),
    Float(f64),
    Complex(Complex64),
}

fn num_err(e: NumError) -> PyErr {
    match e {
        NumError::ZeroDivision(m) => PyErr::new("ZeroDivisionError", m),
        NumError::Overflow(m) => PyErr::new("OverflowError", m),
        NumError::Value(m) => PyErr::new("ValueError", m),
        NumError::Memory => PyErr::new("MemoryError", ""),
    }
}

fn int_too_large() -> PyErr {
    PyErr::new("OverflowError", pynum::INT_TOO_LARGE_FOR_FLOAT)
}

fn range_error() -> PyErr {
    PyErr::new("OverflowError", "(34, 'Numerical result out of range')")
}

impl Num {
    pub fn int(i: i64) -> Self {
        Num::Int(BigInt::from(i))
    }

    fn from_big(b: BigInt) -> Self {
        if b.bits() > MAX_INT_BITS {
            Num::Huge(b.is_negative())
        } else {
            Num::Int(b)
        }
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            Num::Int(_) | Num::Huge(_) => "int",
            Num::Float(_) => "float",
            Num::Complex(_) => "complex",
        }
    }

    /// `float(self)` for an `int` or `float`.
    pub fn to_f64(&self) -> PyResult<f64> {
        match self {
            Num::Int(i) => pynum::to_f64(IntRef::Big(i)).map_err(num_err),
            Num::Huge(_) => Err(int_too_large()),
            Num::Float(f) => Ok(*f),
            Num::Complex(_) => Err(PyErr::new(
                "TypeError",
                "float() argument must be a string or a real number, not 'complex'",
            )),
        }
    }

    fn to_complex(&self) -> PyResult<Complex64> {
        match self {
            Num::Complex(z) => Ok(*z),
            other => Ok(Complex64::new(other.to_f64()?, 0.0)),
        }
    }

    /// `self == 0`.
    pub fn is_zero(&self) -> bool {
        match self {
            Num::Int(i) => i.is_zero(),
            Num::Huge(_) => false,
            Num::Float(f) => *f == 0.0,
            Num::Complex(z) => z.re == 0.0 && z.im == 0.0,
        }
    }

    /// `self == 1`.
    pub fn is_one(&self) -> bool {
        match self {
            Num::Int(i) => *i == BigInt::from(1),
            Num::Huge(_) => false,
            Num::Float(f) => *f == 1.0,
            Num::Complex(z) => z.re == 1.0 && z.im == 0.0,
        }
    }

    /// `self == -1`.
    pub fn is_minus_one(&self) -> bool {
        match self {
            Num::Int(i) => *i == BigInt::from(-1),
            Num::Huge(_) => false,
            Num::Float(f) => *f == -1.0,
            Num::Complex(z) => z.re == -1.0 && z.im == 0.0,
        }
    }

    pub fn is_nan(&self) -> bool {
        match self {
            Num::Float(f) => f.is_nan(),
            Num::Complex(z) => z.re.is_nan() || z.im.is_nan(),
            _ => false,
        }
    }

    /// `self == other` (numeric equality across `int` and `float`).
    pub fn eq(&self, other: &Num) -> bool {
        match (self, other) {
            (Num::Int(a), Num::Int(b)) => a == b,
            (Num::Huge(_), _) | (_, Num::Huge(_)) => false,
            (Num::Int(a), Num::Float(f)) | (Num::Float(f), Num::Int(a)) => pynum::big_eq_f64(a, *f),
            (Num::Float(a), Num::Float(b)) => a == b,
            (a, b) => match (a.to_complex(), b.to_complex()) {
                (Ok(x), Ok(y)) => x.re == y.re && x.im == y.im,
                _ => false,
            },
        }
    }

    /// `self < other`, `self >= other`, ... for real numbers: `None` when
    /// unordered (a NaN) or a `complex` (which raises `TypeError` upstream).
    pub fn cmp(&self, other: &Num) -> Option<Ordering> {
        match (self, other) {
            (Num::Int(a), Num::Int(b)) => Some(a.cmp(b)),
            (Num::Huge(a), Num::Huge(b)) => (a != b).then_some(b.cmp(a)),
            (Num::Huge(neg), _) => Some(if *neg {
                Ordering::Less
            } else {
                Ordering::Greater
            }),
            (_, Num::Huge(neg)) => Some(if *neg {
                Ordering::Greater
            } else {
                Ordering::Less
            }),
            (Num::Int(a), Num::Float(f)) => pynum::cmp_big_f64(a, *f),
            (Num::Float(f), Num::Int(a)) => pynum::cmp_big_f64(a, *f).map(Ordering::reverse),
            (Num::Float(a), Num::Float(b)) => a.partial_cmp(b),
            _ => None,
        }
    }

    /// `self < 0`.
    pub fn is_negative(&self) -> PyResult<bool> {
        match self {
            Num::Complex(_) => Err(PyErr::new(
                "TypeError",
                "'<' not supported between instances of 'complex' and 'int'",
            )),
            other => Ok(other.cmp(&Num::int(0)) == Some(Ordering::Less)),
        }
    }

    pub fn add(&self, other: &Num) -> PyResult<Num> {
        self.additive(other, false)
    }

    pub fn sub(&self, other: &Num) -> PyResult<Num> {
        self.additive(other, true)
    }

    fn additive(&self, other: &Num, negate: bool) -> PyResult<Num> {
        match (self, other) {
            (Num::Int(a), Num::Int(b)) => Ok(Num::from_big(if negate {
                pynum::sub(IntRef::Big(a), IntRef::Big(b))
            } else {
                pynum::add(IntRef::Big(a), IntRef::Big(b))
            })),
            (Num::Huge(n), Num::Int(_)) => Ok(Num::Huge(*n)),
            (Num::Int(_), Num::Huge(n)) => Ok(Num::Huge(*n != negate)),
            (Num::Huge(_), Num::Huge(_)) => Err(PyErr::new("MemoryError", "")),
            (Num::Complex(_), _) | (_, Num::Complex(_)) => {
                let (a, b) = (self.to_complex()?, other.to_complex()?);
                Ok(Num::Complex(if negate {
                    Complex64::new(a.re - b.re, a.im - b.im)
                } else {
                    Complex64::new(a.re + b.re, a.im + b.im)
                }))
            }
            _ => {
                let (a, b) = (self.to_f64()?, other.to_f64()?);
                Ok(Num::Float(if negate { a - b } else { a + b }))
            }
        }
    }

    pub fn mul(&self, other: &Num) -> PyResult<Num> {
        match (self, other) {
            (Num::Int(a), Num::Int(b)) => {
                if a.bits() + b.bits() > MAX_INT_BITS + 64 {
                    return Ok(Num::Huge(a.is_negative() != b.is_negative()));
                }
                Ok(Num::from_big(pynum::mul(IntRef::Big(a), IntRef::Big(b))))
            }
            (Num::Huge(n), Num::Int(b)) | (Num::Int(b), Num::Huge(n)) => {
                if b.is_zero() {
                    Ok(Num::int(0))
                } else {
                    Ok(Num::Huge(*n != b.is_negative()))
                }
            }
            (Num::Huge(a), Num::Huge(b)) => Ok(Num::Huge(a != b)),
            (Num::Complex(_), _) | (_, Num::Complex(_)) => Ok(Num::Complex(complex::prod(
                self.to_complex()?,
                other.to_complex()?,
            ))),
            _ => Ok(Num::Float(self.to_f64()? * other.to_f64()?)),
        }
    }

    /// `self / other`.
    pub fn truediv(&self, other: &Num) -> PyResult<Num> {
        match (self, other) {
            (Num::Int(a), Num::Int(b)) => pynum::true_div(IntRef::Big(a), IntRef::Big(b))
                .map(Num::Float)
                .map_err(num_err),
            (Num::Huge(_), Num::Int(b)) if b.is_zero() => {
                Err(PyErr::new("ZeroDivisionError", "division by zero"))
            }
            (Num::Huge(_), Num::Int(_)) => {
                Err(PyErr::new("OverflowError", pynum::DIV_TOO_LARGE_FOR_FLOAT))
            }
            (Num::Int(_), Num::Huge(_)) => Ok(Num::Float(0.0)),
            (Num::Huge(_), Num::Huge(_)) => Err(PyErr::new("MemoryError", "")),
            (Num::Complex(_), _) | (_, Num::Complex(_)) => {
                let (a, b) = (self.to_complex()?, other.to_complex()?);
                complex::quot(a, b)
                    .map(Num::Complex)
                    .map_err(|_| PyErr::new("ZeroDivisionError", "complex division by zero"))
            }
            _ => {
                let (a, b) = (self.to_f64()?, other.to_f64()?);
                if b == 0.0 {
                    return Err(PyErr::new("ZeroDivisionError", "float division by zero"));
                }
                Ok(Num::Float(a / b))
            }
        }
    }

    /// `self // other`.
    pub fn floordiv(&self, other: &Num) -> PyResult<Num> {
        match (self, other) {
            (Num::Int(a), Num::Int(b)) => pynum::floordiv(IntRef::Big(a), IntRef::Big(b))
                .map(Num::from_big)
                .map_err(num_err),
            (Num::Complex(_), _) | (_, Num::Complex(_)) => Err(PyErr::new(
                "TypeError",
                format!(
                    "unsupported operand type(s) for //: '{}' and '{}'",
                    self.type_name(),
                    other.type_name()
                ),
            )),
            (Num::Huge(_), _) | (_, Num::Huge(_)) => {
                if let (Num::Int(_) | Num::Huge(_), Num::Int(_) | Num::Huge(_)) = (self, other) {
                    if other.is_zero() {
                        return Err(PyErr::new(
                            "ZeroDivisionError",
                            "integer division or modulo by zero",
                        ));
                    }
                    return Err(PyErr::new("MemoryError", ""));
                }
                let (a, b) = (self.to_f64()?, other.to_f64()?);
                float_floordiv(a, b)
            }
            _ => float_floordiv(self.to_f64()?, other.to_f64()?),
        }
    }

    /// `self ** other`.
    pub fn pow(&self, other: &Num) -> PyResult<Num> {
        match (self, other) {
            (Num::Int(a), Num::Int(b)) if !b.is_negative() && a.magnitude().bits() <= 1 => {
                // 0, 1 and -1: the result is one of them, whatever the exponent.
                Ok(Num::Int(if b.is_zero() || (a.is_negative() && !b.bit(0)) {
                    BigInt::from(1)
                } else {
                    a.clone()
                }))
            }
            (Num::Int(a), Num::Int(b)) if !b.is_negative() => match b.to_u64() {
                Some(e) if a.bits().saturating_mul(e) <= MAX_INT_BITS + 64 => {
                    pynum::pow(IntRef::Big(a), IntRef::Big(b))
                        .map(Num::from_big)
                        .map_err(num_err)
                }
                _ => Ok(Num::Huge(a.is_negative() && b.bit(0))),
            },
            (Num::Huge(n), Num::Int(b)) if !b.is_negative() => {
                if b.is_zero() {
                    Ok(Num::int(1))
                } else {
                    Ok(Num::Huge(*n && b.bit(0)))
                }
            }
            (Num::Int(a), Num::Huge(false)) => {
                if a.is_zero() || *a == BigInt::from(1) {
                    Ok(Num::Int(a.clone()))
                } else if a.magnitude().bits() <= 1 {
                    // -1 to a huge power: its sign depends on a parity this
                    // port does not keep (see UNMATCHABLE).
                    Err(PyErr::new("MemoryError", ""))
                } else {
                    Ok(Num::Huge(false))
                }
            }
            (Num::Complex(_), _) | (_, Num::Complex(_)) => {
                let (a, b) = (self.to_complex()?, other.to_complex()?);
                complex_pow(a, b)
            }
            _ => float_pow(self.to_f64()?, other.to_f64()?),
        }
    }

    /// `-self` as pint computes it (`x * -1`).
    pub fn neg(&self) -> PyResult<Num> {
        self.mul(&Num::int(-1))
    }

    /// `str(self)` (and `repr`).
    pub fn to_str(&self) -> PyResult<String> {
        match self {
            Num::Int(i) => pynum::big_to_string(i).map_err(num_err),
            Num::Huge(_) => Err(PyErr::new(
                "ValueError",
                "Exceeds the limit (4300 digits) for integer string conversion; \
                 use sys.set_int_max_str_digits() to increase the limit",
            )),
            Num::Float(f) => Ok(py_float_repr(*f)),
            Num::Complex(z) => Ok(complex::repr(*z)),
        }
    }

    /// `format(self, "n")` with the C locale.
    pub fn format_n(&self) -> PyResult<String> {
        match self {
            Num::Float(f) => Ok(format_g(*f)),
            Num::Complex(_) => Err(PyErr::new(
                "ValueError",
                "Unknown format code 'n' for object of type 'complex'",
            )),
            other => other.to_str(),
        }
    }

    /// `abs(self)`.
    pub fn abs(&self) -> PyResult<Num> {
        match self {
            Num::Int(i) => Ok(Num::Int(i.abs())),
            Num::Huge(_) => Ok(Num::Huge(false)),
            Num::Float(f) => Ok(Num::Float(f.abs())),
            Num::Complex(z) => complex::abs(*z).map(Num::Float).map_err(num_err),
        }
    }
}

/// CPython's `float // float`.
fn float_floordiv(vx: f64, wx: f64) -> PyResult<Num> {
    if wx == 0.0 {
        return Err(PyErr::new(
            "ZeroDivisionError",
            "float floor division by zero",
        ));
    }
    let mut m = vx % wx;
    let mut div = (vx - m) / wx;
    if m != 0.0 {
        if (wx < 0.0) != (m < 0.0) {
            m += wx;
            div -= 1.0;
        }
    } else {
        m = 0.0f64.copysign(wx);
    }
    let _ = m;
    let floordiv = if div != 0.0 {
        let mut f = div.floor();
        if div - f > 0.5 {
            f += 1.0;
        }
        f
    } else {
        0.0f64.copysign(vx / wx)
    };
    Ok(Num::Float(floordiv))
}

/// CPython's `float_pow`.
pub(super) fn float_pow(iv: f64, iw: f64) -> PyResult<Num> {
    if iw == 0.0 {
        return Ok(Num::Float(1.0));
    }
    if iv.is_nan() {
        return Ok(Num::Float(if iv == 1.0 { 1.0 } else { iv }));
    }
    if iw.is_nan() {
        return Ok(Num::Float(if iv == 1.0 { 1.0 } else { iw }));
    }
    if iv == 0.0 && iw < 0.0 {
        return Err(PyErr::new(
            "ZeroDivisionError",
            "0.0 cannot be raised to a negative power",
        ));
    }
    if iv < 0.0 && iv.is_finite() && iw.is_finite() && iw != iw.floor() {
        return complex_pow(Complex64::new(iv, 0.0), Complex64::new(iw, 0.0));
    }
    let r = iv.powf(iw);
    if r.is_infinite() && iv.is_finite() && iw.is_finite() {
        return Err(range_error());
    }
    Ok(Num::Float(r))
}

fn complex_pow(a: Complex64, b: Complex64) -> PyResult<Num> {
    match complex::pow(a, b) {
        Ok(z) => Ok(Num::Complex(z)),
        Err(NumError::ZeroDivision(_)) => Err(PyErr::new(
            "ZeroDivisionError",
            "0.0 to a negative or complex power",
        )),
        Err(e) => Err(num_err(e)),
    }
}

/// `format(f, "g")` (the default precision, 6).
pub(super) fn format_g(f: f64) -> String {
    if f.is_nan() {
        return "nan".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { "inf".into() } else { "-inf".into() };
    }
    if f == 0.0 {
        return if f.is_sign_negative() {
            "-0".into()
        } else {
            "0".into()
        };
    }
    let (digits, exp) = round_digits(f.abs(), 6);
    let sign = if f < 0.0 { "-" } else { "" };
    let body = if (-4..6).contains(&exp) {
        // Fixed notation with 6 significant digits, trailing zeros removed.
        let mut s = String::new();
        if exp < 0 {
            s.push_str("0.");
            for _ in 0..(-exp - 1) {
                s.push('0');
            }
            s.push_str(&digits);
        } else {
            let point = (exp + 1) as usize;
            s.push_str(&digits[..point]);
            s.push('.');
            s.push_str(&digits[point..]);
        }
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        let mantissa = format!("{}.{}", &digits[..1], &digits[1..]);
        let mantissa = mantissa
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string();
        let sign_e = if exp < 0 { '-' } else { '+' };
        format!("{mantissa}e{sign_e}{:02}", exp.abs())
    };
    format!("{sign}{body}")
}

/// `precision` significant digits of a positive finite `x`, correctly
/// rounded (half to even on an exact tie), and the decimal exponent of the
/// first.
fn round_digits(x: f64, precision: usize) -> (String, i32) {
    // The exact decimal expansion of `x` = m * 2**e.
    let bits = x.to_bits();
    let exp_bits = ((bits >> 52) & 0x7ff) as i32;
    let frac = bits & ((1 << 52) - 1);
    let (m, e) = if exp_bits == 0 {
        (frac, -1074)
    } else {
        (frac | (1 << 52), exp_bits - 1075)
    };
    // value = num / den
    let (num, den) = if e >= 0 {
        (BigInt::from(m) << (e as usize), BigInt::from(1))
    } else {
        (BigInt::from(m), BigInt::from(1) << ((-e) as usize))
    };
    // Find k with 10**k <= value < 10**(k+1).
    let mut k = (x.log10().floor()) as i32;
    let ten = BigInt::from(10);
    let pow10 = |n: i32| -> BigInt { num_traits::pow(ten.clone(), n.unsigned_abs() as usize) };
    let ge = |k: i32| -> bool {
        // value >= 10**k
        if k >= 0 {
            num >= &den * pow10(k)
        } else {
            &num * pow10(k) >= den
        }
    };
    while !ge(k) {
        k -= 1;
    }
    while ge(k + 1) {
        k += 1;
    }
    // scaled = value * 10**(precision-1-k)
    let shift = precision as i32 - 1 - k;
    let (sn, sd) = if shift >= 0 {
        (&num * pow10(shift), den.clone())
    } else {
        (num.clone(), &den * pow10(shift))
    };
    let (mut q, r) = (&sn / &sd, &sn % &sd);
    let twice: BigInt = &r * 2u32;
    match twice.cmp(&sd) {
        Ordering::Greater => q += 1,
        Ordering::Equal => {
            if (&q % 2u32) == BigInt::from(1) {
                q += 1;
            }
        }
        Ordering::Less => {}
    }
    let mut digits = q.to_string();
    if digits.len() > precision {
        digits.pop();
        k += 1;
    }
    (digits, k)
}

/// `int(text)` then, if that raises `ValueError`, `float(text)` for a NUMBER
/// token (`ParserHelper.eval_token`).
pub(super) fn eval_number(text: &str) -> PyResult<Num> {
    // `int()` and `float()` ignore surrounding whitespace, such as the `\r`
    // the tokenizer leaves at the start of a token.
    let digits = text.trim_matches(super::pinteval::is_space);
    if let Some(i) = parse_int(digits)? {
        return Ok(i);
    }
    parse_float(digits).map(Num::Float).ok_or_else(|| {
        PyErr::new(
            "ValueError",
            format!(
                "could not convert string to float: {}",
                crate::pyfmt::py_repr_str(text)
            ),
        )
    })
}

/// `int(text)` for a decimal literal: `None` where it raises `ValueError`
/// (the caller then tries `float`).
fn parse_int(text: &str) -> PyResult<Option<Num>> {
    let bytes = text.as_bytes();
    if bytes.is_empty() || !bytes[0].is_ascii_digit() || !bytes[bytes.len() - 1].is_ascii_digit() {
        return Ok(None);
    }
    let mut prev_us = false;
    for &b in bytes {
        if b == b'_' {
            if prev_us {
                return Ok(None);
            }
            prev_us = true;
        } else if b.is_ascii_digit() {
            prev_us = false;
        } else {
            return Ok(None);
        }
    }
    let digits: String = text.chars().filter(|&c| c != '_').collect();
    match pynum::parse_digits(&digits, 10) {
        Ok(v) => Ok(Some(Num::from_big(v))),
        Err(_) => Ok(None),
    }
}

/// `float(text)` for a literal the tokenizer accepted (underscores between
/// digits allowed); `None` where it raises.
fn parse_float(text: &str) -> Option<f64> {
    let bytes = text.as_bytes();
    let mut prev = b' ';
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'_' {
            let next = bytes.get(i + 1).copied().unwrap_or(b' ');
            if !prev.is_ascii_digit() || !next.is_ascii_digit() {
                return None;
            }
        } else if !(b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-')) {
            return None;
        }
        prev = b;
    }
    let clean: String = text.chars().filter(|&c| c != '_').collect();
    clean.parse::<f64>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn general_format_matches_python() {
        for (f, want) in [
            (123456.5, "123456"),
            (0.0001234565, "0.000123457"),
            (1e-5, "1e-05"),
            (1e16, "1e+16"),
            (123456.0, "123456"),
            (1234567.0, "1.23457e+06"),
            (0.5, "0.5"),
            (2.0, "2"),
            (-1.5, "-1.5"),
        ] {
            assert_eq!(format_g(f), want, "{f}");
        }
    }

    #[test]
    fn number_tokens() {
        assert!(matches!(eval_number("1_000").unwrap(), Num::Int(i) if i == BigInt::from(1000)));
        assert!(matches!(eval_number("1.5").unwrap(), Num::Float(f) if f == 1.5));
        assert!(matches!(eval_number("007").unwrap(), Num::Int(i) if i == BigInt::from(7)));
        assert_eq!(
            eval_number("0x1F").unwrap_err().msg,
            "could not convert string to float: '0x1F'"
        );
        assert!(
            matches!(eval_number(&"9".repeat(5000)).unwrap(), Num::Float(f) if f.is_infinite())
        );
    }
}
