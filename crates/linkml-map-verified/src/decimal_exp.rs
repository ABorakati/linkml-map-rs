//! Verified coefficient and exponent bookkeeping for `linkml-map-core::decimal`.
//!
//! A finite Python `Decimal` is a sign, a coefficient (a non-negative integer)
//! and an exponent. [`DecimalDigits`] holds the coefficient, spelt as Python's
//! `str(int)` (ASCII digits, no leading zero unless it is `0`), together with
//! the exponent, and carries Python's construction limits as a type invariant:
//! `MIN_ETINY <= exp` and `exp + len - 1 <= MAX_EMAX`, where `len` is the number
//! of coefficient digits. Its fields are private and every constructor is a
//! verified function, so every `DecimalDigits` that exists satisfies the
//! invariant, and the exponent arithmetic on it cannot overflow `i64`.
//!
//! All functions in this module are dual-compiled:
//! - Under `cargo`, they compile to zero-dependency Rust directly into `linkml-map-core`.
//! - Under Verus, every function is formally verified against mathematical `int`
//!   arithmetic with zero `i64`/`i128` overflow or underflow for all inputs.

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;
#[cfg(verus_keep_ghost)]
use vstd::string::*;

/// Python's `decimal.MAX_EMAX`: the largest adjusted exponent a `Decimal` can be
/// constructed with (`999_999_999_999_999_999`).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const MAX_EMAX: i64 = 999_999_999_999_999_999;

/// Python's `decimal.MIN_ETINY`: the smallest exponent a `Decimal` can be
/// constructed with (`-1_999_999_999_999_999_997`).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const MIN_ETINY: i64 = -1_999_999_999_999_999_997;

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

    /// An ASCII decimal digit.
    pub open spec fn is_digit_char(c: char) -> bool {
        '0' <= c && c <= '9'
    }

    /// Every character of `s` is an ASCII decimal digit.
    pub open spec fn all_digits(s: Seq<char>) -> bool {
        forall|j: int| 0 <= j < s.len() ==> #[trigger] is_digit_char(s[j])
    }

    /// Python's spelling of a non-negative integer, `str(int)`: at least one
    /// digit, and no leading zero unless the integer is 0.
    pub open spec fn canonical_digits(s: Seq<char>) -> bool {
        s.len() >= 1 && all_digits(s) && (s.len() == 1 || s[0] != '0')
    }

    /// The value of one decimal digit.
    pub open spec fn digit_value(c: char) -> int {
        c as u32 as int - 48
    }

    /// The integer a digit string spells, most significant digit first.
    pub open spec fn spec_digits_value(s: Seq<char>) -> int
        decreases s.len(),
    {
        if s.len() == 0 {
            0
        } else {
            spec_digits_value(s.drop_last()) * 10 + digit_value(s.last())
        }
    }

    /// `10 ** k`.
    pub open spec fn pow10(k: nat) -> int
        decreases k,
    {
        if k == 0 { 1 } else { 10 * pow10((k - 1) as nat) }
    }

    /// The number of digits of the integer a digit string spells, as Python
    /// counts them for the coefficient of `Decimal(text)`: leading zeros do
    /// not count, but a zero coefficient has one digit (`len(str(int(s)))`).
    pub open spec fn spec_significant_len(s: Seq<char>) -> int
        decreases s.len(),
    {
        if s.len() <= 1 {
            s.len() as int
        } else if s[0] == '0' {
            spec_significant_len(s.drop_first())
        } else {
            s.len() as int
        }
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
            coeff_len <= i64::MAX as int,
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

    /// `10 ** k` is positive.
    pub proof fn lemma_pow10_positive(k: nat)
        ensures
            pow10(k) >= 1,
        decreases k,
    {
        if k > 0 {
            lemma_pow10_positive((k - 1) as nat);
        }
    }

    /// A `u64` has at most 20 decimal digits: `10 ** k <= u64::MAX` forces `k < 20`.
    pub proof fn lemma_pow10_u64_digits(k: nat)
        requires
            pow10(k) <= u64::MAX as int,
        ensures
            k < 20,
        decreases k,
    {
        if k >= 20 {
            lemma_pow10_at_least_20(k);
        }
    }

    /// `10 ** k >= 10 ** 20` for `k >= 20`.
    proof fn lemma_pow10_at_least_20(k: nat)
        requires
            k >= 20,
        ensures
            pow10(k) >= 100_000_000_000_000_000_000,
        decreases k,
    {
        if k == 20 {
            assert(pow10(20) == 100_000_000_000_000_000_000) by (compute_only);
        } else {
            lemma_pow10_at_least_20((k - 1) as nat);
        }
    }

    /// A string of ASCII digits is ASCII, so its bytes are its characters.
    pub proof fn lemma_digits_are_ascii(text: &str)
        requires
            all_digits(text@),
        ensures
            text.is_ascii(),
    {
        assert forall|j: int| 0 <= j < text@.len() implies (#[trigger] text@[j]).is_ascii() by {
            assert(is_digit_char(text@[j]));
        }
    }

    /// Appending a digit multiplies the value by ten and adds the digit.
    pub proof fn lemma_digits_value_push(s: Seq<char>, c: char)
        ensures
            spec_digits_value(s.push(c)) == spec_digits_value(s) * 10 + digit_value(c),
    {
        assert(s.push(c).drop_last() =~= s);
    }

    /// Examples: `str(Decimal("00012.50"))` keeps 4 coefficient digits, and the
    /// zero coefficient has one digit however many zeros were written.
    pub proof fn lemma_significant_len_examples()
        ensures
            spec_significant_len(seq!['0', '0', '0', '1', '2', '5', '0']) == 4,
            spec_significant_len(seq!['0', '0', '0']) == 1,
            spec_significant_len(seq!['7']) == 1,
            spec_digits_value(seq!['1', '2', '5', '0']) == 1250,
    {
        assert(spec_significant_len(seq!['0', '0', '0', '1', '2', '5', '0']) == 4) by (compute_only);
        assert(spec_significant_len(seq!['0', '0', '0']) == 1) by (compute_only);
        let s = seq!['1', '2', '5', '0'];
        assert(s.drop_last() =~= seq!['1', '2', '5']);
        assert(s.drop_last().drop_last() =~= seq!['1', '2']);
        assert(s.drop_last().drop_last().drop_last() =~= seq!['1']);
        assert(seq!['1'].drop_last() =~= Seq::<char>::empty());
        reveal_with_fuel(spec_digits_value, 5);
    }
}

crate::verus_only! {
    /// Python's `ROUND_HALF_EVEN` rounding of a non-negative integer `v` to a
    /// whole number of units `m` (`m >= 1`): the quotient `v / m`, plus one
    /// when the remainder is more than half a unit, or exactly half and the
    /// quotient is odd. This is the coefficient libmpdec keeps when it drops
    /// digits (`_mpd_apply_round_excess` with `MPD_ROUND_HALF_EVEN`).
    pub open spec fn spec_round_half_even(v: int, m: int) -> int {
        let q = v / m;
        let r = v % m;
        if 2 * r > m || (2 * r == m && q % 2 == 1) {
            q + 1
        } else {
            q
        }
    }

    /// The number of decimal digits of `v`, `len(str(v))`.
    pub open spec fn spec_ndigits(v: nat) -> int
        decreases v,
    {
        if v < 10 {
            1
        } else {
            1 + spec_ndigits(v / 10)
        }
    }

    /// Every character of a subrange of a digit string is a digit.
    pub proof fn lemma_all_digits_subrange(s: Seq<char>, i: int, j: int)
        requires
            all_digits(s),
            0 <= i <= j <= s.len(),
        ensures
            all_digits(s.subrange(i, j)),
    {
        assert forall|t: int| 0 <= t < j - i implies #[trigger] is_digit_char(s.subrange(i, j)[t]) by {
            assert(is_digit_char(s[i + t]));
        }
    }

    /// `value(a + b) == value(a) * 10 ** len(b) + value(b)`.
    pub proof fn lemma_digits_value_append(a: Seq<char>, b: Seq<char>)
        ensures
            spec_digits_value(a + b) == spec_digits_value(a) * pow10(b.len()) + spec_digits_value(b),
        decreases b.len(),
    {
        if b.len() == 0 {
            assert(a + b =~= a);
        } else {
            let b1 = b.drop_last();
            assert((a + b).drop_last() =~= a + b1);
            assert((a + b).last() == b.last());
            lemma_digits_value_append(a, b1);
            let va = spec_digits_value(a);
            let vb = spec_digits_value(b1);
            let p = pow10(b1.len());
            let c = digit_value(b.last());
            assert(pow10(b.len()) == 10 * p);
            assert((va * p + vb) * 10 + c == va * (10 * p) + (vb * 10 + c)) by (nonlinear_arith);
        }
    }

    /// A digit string of length `n` spells a value in `0 .. 10 ** n`.
    pub proof fn lemma_digits_value_bounds(s: Seq<char>)
        requires
            all_digits(s),
        ensures
            0 <= spec_digits_value(s) < pow10(s.len()),
        decreases s.len(),
    {
        if s.len() > 0 {
            let s1 = s.drop_last();
            lemma_all_digits_subrange(s, 0, s.len() - 1);
            assert(s1 =~= s.subrange(0, s.len() - 1));
            lemma_digits_value_bounds(s1);
            assert(is_digit_char(s[s.len() - 1]));
        }
    }

    /// A digit string spells 0 exactly when every digit is `0`.
    pub proof fn lemma_digits_value_zero(s: Seq<char>)
        requires
            all_digits(s),
        ensures
            (spec_digits_value(s) == 0) <==> (forall|j: int| 0 <= j < s.len() ==> s[j] == '0'),
        decreases s.len(),
    {
        if s.len() > 0 {
            let s1 = s.drop_last();
            lemma_all_digits_subrange(s, 0, s.len() - 1);
            assert(s1 =~= s.subrange(0, s.len() - 1));
            lemma_digits_value_zero(s1);
            lemma_digits_value_bounds(s1);
            let last = s[s.len() - 1];
            assert(is_digit_char(last));
            if spec_digits_value(s) == 0 {
                assert(spec_digits_value(s1) == 0 && digit_value(last) == 0);
                assert forall|j: int| 0 <= j < s.len() implies s[j] == '0' by {
                    if j < s.len() - 1 {
                        assert(s[j] == s1[j]);
                    }
                }
            }
            if forall|j: int| 0 <= j < s.len() ==> s[j] == '0' {
                assert forall|j: int| 0 <= j < s1.len() implies s1[j] == '0' by {
                    assert(s1[j] == s[j]);
                }
                assert(last == '0');
            }
        }
    }

    /// A string of `n` nines spells `10 ** n - 1`.
    pub proof fn lemma_digits_value_nines(s: Seq<char>)
        requires
            forall|j: int| 0 <= j < s.len() ==> s[j] == '9',
        ensures
            spec_digits_value(s) == pow10(s.len()) - 1,
        decreases s.len(),
    {
        if s.len() > 0 {
            let s1 = s.drop_last();
            assert forall|j: int| 0 <= j < s1.len() implies s1[j] == '9' by {
                assert(s1[j] == s[j]);
            }
            lemma_digits_value_nines(s1);
            assert(s[s.len() - 1] == '9');
        }
    }

    /// `"0"` spells 0 and is Python's spelling of it.
    pub proof fn lemma_zero_digits()
        ensures
            spec_digits_value(seq!['0']) == 0,
            canonical_digits(seq!['0']),
    {
        assert(seq!['0'].drop_last() =~= Seq::<char>::empty());
        assert(seq!['0'].last() == '0');
        assert(spec_digits_value(Seq::<char>::empty()) == 0);
    }

    /// `10 ** a <= 10 ** b` for `a <= b`.
    pub proof fn lemma_pow10_monotone(a: nat, b: nat)
        requires
            a <= b,
        ensures
            pow10(a) <= pow10(b),
        decreases b,
    {
        if a < b {
            lemma_pow10_monotone(a, (b - 1) as nat);
            lemma_pow10_positive((b - 1) as nat);
        }
    }

    /// A coefficient spelt as `str(int)` has exactly as many characters as
    /// its value has digits.
    pub proof fn lemma_canonical_ndigits(s: Seq<char>)
        requires
            canonical_digits(s),
        ensures
            spec_ndigits(spec_digits_value(s) as nat) == s.len(),
        decreases s.len(),
    {
        lemma_digits_value_bounds(s);
        if s.len() == 1 {
            assert(s.drop_last() =~= Seq::<char>::empty());
            assert(is_digit_char(s[0]));
        } else {
            let s1 = s.drop_last();
            lemma_all_digits_subrange(s, 0, s.len() - 1);
            assert(s1 =~= s.subrange(0, s.len() - 1));
            assert(s1[0] == s[0]);
            lemma_canonical_ndigits(s1);
            lemma_digits_value_zero(s1);
            lemma_digits_value_bounds(s1);
            let v1 = spec_digits_value(s1);
            let c = digit_value(s[s.len() - 1]);
            assert(is_digit_char(s[s.len() - 1]));
            assert(v1 != 0);
            vstd::arithmetic::div_mod::lemma_fundamental_div_mod_converse(v1 * 10 + c, 10, v1, c);
            assert((spec_digits_value(s) as nat) / 10 == v1 as nat);
        }
    }

    /// Rounding away the last `len(s) - keep` digits of `s` half to even
    /// keeps the first `keep` digits and adds one exactly when the first
    /// dropped digit is above 5, or is 5 and either a later dropped digit is
    /// not 0 or the last kept digit is odd.
    pub proof fn lemma_round_half_even_digits(s: Seq<char>, keep: int)
        requires
            all_digits(s),
            0 <= keep < s.len(),
        ensures
            ({
                let k = s.subrange(0, keep);
                let f = digit_value(s[keep]);
                let rest = s.subrange(keep + 1, s.len() as int);
                let q = spec_digits_value(k);
                let up = f > 5 || (f == 5 && (spec_digits_value(rest) > 0 || q % 2 == 1));
                spec_round_half_even(spec_digits_value(s), pow10((s.len() - keep) as nat))
                    == if up { q + 1 } else { q }
            }),
    {
        let n = s.len() as int;
        let d = (n - keep) as nat;
        let k = s.subrange(0, keep);
        let dd = s.subrange(keep, n);
        let rest = s.subrange(keep + 1, n);
        let c = s[keep];
        assert(s =~= k + dd);
        lemma_digits_value_append(k, dd);
        assert(dd =~= seq![c] + rest);
        lemma_digits_value_append(seq![c], rest);
        assert(seq![c].drop_last() =~= Seq::<char>::empty());
        lemma_all_digits_subrange(s, 0, keep);
        lemma_all_digits_subrange(s, keep, n);
        lemma_all_digits_subrange(s, keep + 1, n);
        lemma_digits_value_bounds(k);
        lemma_digits_value_bounds(dd);
        lemma_digits_value_bounds(rest);
        assert(is_digit_char(s[keep]));
        let q = spec_digits_value(k);
        let r = spec_digits_value(dd);
        let v = spec_digits_value(rest);
        let f = digit_value(c);
        let m = pow10(d);
        let p = pow10((d - 1) as nat);
        assert(m == 10 * p);
        assert(seq![c].last() == c);
        assert(spec_digits_value(Seq::<char>::empty()) == 0);
        assert(spec_digits_value(seq![c]) == f);
        assert(rest.len() == d - 1);
        assert(r == f * p + v);
        vstd::arithmetic::div_mod::lemma_fundamental_div_mod_converse(spec_digits_value(s), m, q, r);
        assert(f >= 6 ==> 2 * r > m) by (nonlinear_arith)
            requires
                r == f * p + v,
                m == 10 * p,
                p >= 1,
                v >= 0,
        ;
        if f <= 4 {
            assert(2 * r < m) by (nonlinear_arith)
                requires
                    r == f * p + v,
                    m == 10 * p,
                    0 <= f <= 4,
                    p >= 1,
                    0 <= v < p,
            ;
        }
        assert(f == 5 ==> 2 * r - m == 2 * v) by (nonlinear_arith)
            requires
                r == f * p + v,
                m == 10 * p,
        ;
    }

    /// Rounding away more digits than there are leaves 0: the value is less
    /// than half a unit.
    pub proof fn lemma_round_half_even_all_dropped(s: Seq<char>, d: nat)
        requires
            all_digits(s),
            d > s.len(),
        ensures
            spec_round_half_even(spec_digits_value(s), pow10(d)) == 0,
    {
        lemma_digits_value_bounds(s);
        lemma_pow10_monotone(s.len(), (d - 1) as nat);
        let v = spec_digits_value(s);
        let p = pow10((d - 1) as nat);
        assert(pow10(d) == 10 * p);
        vstd::arithmetic::div_mod::lemma_fundamental_div_mod_converse(v, pow10(d), 0, v);
    }

    /// Rounding to a unit of 1 changes nothing.
    pub proof fn lemma_round_half_even_unit(v: int)
        requires
            v >= 0,
        ensures
            spec_round_half_even(v, pow10(0)) == v,
    {
        vstd::arithmetic::div_mod::lemma_fundamental_div_mod_converse(v, 1, v, 0);
    }

    /// Examples of the rounding rule: ties go to the even neighbour, anything
    /// past the tie rounds up (`normalize()` of `15e-1000027` is `2E-1000026`,
    /// of `25e-1000027` also `2E-1000026`, of `14e-1000027` `1E-1000026`).
    pub proof fn lemma_round_half_even_examples()
        ensures
            spec_round_half_even(15, 10) == 2,
            spec_round_half_even(25, 10) == 2,
            spec_round_half_even(14, 10) == 1,
            spec_round_half_even(251, 100) == 3,
            spec_round_half_even(250, 100) == 2,
            spec_round_half_even(350, 100) == 4,
            spec_round_half_even(49, 100) == 0,
            spec_round_half_even(50, 100) == 0,
            spec_round_half_even(51, 100) == 1,
            spec_ndigits(9) == 1,
            spec_ndigits(10) == 2,
            spec_ndigits(1000) == 4,
    {
        assert(spec_ndigits(1000) == 4) by (compute_only);
        assert(spec_ndigits(10) == 2) by (compute_only);
    }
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
fn validate_parsed_exp(raw_exp: i128, frac_len: usize, coeff_len: usize) -> Option<i64> {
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

/// Whether every byte is an ASCII decimal digit.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res <==> forall|j: int| 0 <= j < bytes@.len() ==> b'0' <= #[trigger] bytes@[j] <= b'9',
))]
fn all_digit_bytes(bytes: &[u8]) -> bool {
    let mut i: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            i <= bytes@.len(),
            forall|j: int| 0 <= j < i ==> b'0' <= #[trigger] bytes@[j] <= b'9',
        decreases bytes@.len() - i,
    ))]
    while i < bytes.len() {
        if bytes[i] < b'0' || bytes[i] > b'9' {
            return false;
        }
        i += 1;
    }
    true
}

/// Whether some byte of `bytes[from..to]` is not `b'0'`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    requires
        from <= to <= bytes@.len(),
    ensures
        res <==> exists|j: int| from <= j < to && #[trigger] bytes@[j] != b'0',
))]
fn any_nonzero_byte(bytes: &[u8], from: usize, to: usize) -> bool {
    let mut i = from;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            from <= i <= to <= bytes@.len(),
            forall|j: int| from <= j < i ==> #[trigger] bytes@[j] == b'0',
        decreases to - i,
    ))]
    while i < to {
        if bytes[i] != b'0' {
            return true;
        }
        i += 1;
    }
    false
}

/// The bytes `bytes[from..to]`, each read as a character.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    requires
        from <= to <= bytes@.len(),
    ensures
        res@.len() == to - from,
        forall|j: int| 0 <= j < to - from ==> #[trigger] res@[j] == bytes@[from + j] as char,
))]
fn chars_of_bytes(bytes: &[u8], from: usize, to: usize) -> String {
    let mut out = String::new();
    let mut i = from;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            from <= i <= to <= bytes@.len(),
            out@.len() == i - from,
            forall|j: int| 0 <= j < i - from ==> #[trigger] out@[j] == bytes@[from + j] as char,
        decreases to - i,
    ))]
    while i < to {
        out.push(bytes[i] as char);
        i += 1;
    }
    out
}

/// The decimal digits of `u`, as Python's `str(u)` spells them.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        canonical_digits(res@),
        spec_digits_value(res@) == u as int,
        u >= 1 ==> res@[0] != '0',
        u >= 1 ==> pow10((res@.len() - 1) as nat) <= u as int,
        u == 0 ==> res@.len() == 1,
    decreases u,
))]
fn u64_digits(u: u64) -> String {
    let mut digits = if u < 10 {
        String::new()
    } else {
        u64_digits(u / 10)
    };
    #[cfg(verus_keep_ghost)]
    proof_decl! {
        let ghost prefix = digits@;
    }
    digits.push((b'0' + (u % 10) as u8) as char);
    #[cfg(verus_keep_ghost)]
    proof! {
        let c = (b'0' + (u % 10) as u8) as char;
        lemma_digits_value_push(prefix, c);
        assert(digits@ == prefix.push(c));
        assert(digits@[digits@.len() - 1] == c);
        assert forall|j: int| 0 <= j < digits@.len() implies #[trigger] is_digit_char(digits@[j]) by {
            if j < prefix.len() {
                assert(digits@[j] == prefix[j]);
            }
        }
        if u >= 10 {
            assert(u / 10 >= 1);
            assert(digits@[0] == prefix[0]);
            assert(spec_digits_value(prefix) * 10 + (u % 10) as int == u as int);
            let k = (prefix.len() - 1) as nat;
            assert(pow10((k + 1) as nat) == 10 * pow10(k));
            assert(digits@.len() - 1 == k + 1);
        } else {
            assert(prefix.len() == 0);
            assert(spec_digits_value(prefix) == 0);
        }
    }
    digits
}

/// The coefficient digits and the exponent of a finite Python `Decimal`.
///
/// The fields are private and every constructor is verified, so every value
/// satisfies the type invariant [`DecimalDigits::inv`]: the coefficient is
/// spelt as Python's `str(int)` and `MIN_ETINY <= exp`,
/// `exp + coeff_len - 1 <= MAX_EMAX`. That is the range Python's
/// `Decimal(str)` accepts, and every `i64` the methods below compute from it
/// fits without overflow.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug)]
pub struct DecimalDigits {
    /// ASCII digits, no leading zero unless the coefficient is `0`.
    digits: String,
    /// The number of digits (ASCII, so bytes and characters alike).
    len: usize,
    /// The base-10 exponent.
    exp: i64,
}

crate::verus_only! {
    impl DecimalDigits {
        /// The coefficient digits.
        pub closed spec fn view(self) -> Seq<char> {
            self.digits@
        }

        /// The exponent.
        pub closed spec fn spec_exp(self) -> int {
            self.exp as int
        }

        /// The number of digits `normalize()` rounds away under the default context.
        pub open spec fn spec_context_drop(self) -> int {
            spec_normalize_drop(self.spec_exp(), self@.len() as int)
        }

        /// The coefficient `normalize()` keeps under the default context.
        pub open spec fn spec_context_rounded(self) -> int {
            spec_round_half_even(
                spec_digits_value(self@),
                pow10(self.spec_context_drop() as nat),
            )
        }

        /// Python's construction limits on the exponent, and the coefficient
        /// spelt as `str(int)`.
        #[verifier::type_invariant]
        pub closed spec fn inv(self) -> bool {
            self.len as int == self.digits@.len()
                && canonical_digits(self.digits@)
                && valid_decimal_exp(self.exp as int, self.len as int)
        }
    }
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
impl DecimalDigits {
    /// The coefficient and exponent of `Decimal(text)`, from the digits of the
    /// literal with its decimal point removed (`digits`), the exponent written
    /// after `e` (`raw_exp`, 0 without one) and the number of digits after the
    /// point (`frac_len`).
    ///
    /// The coefficient drops leading zeros (a zero coefficient keeps one) and
    /// the exponent is `raw_exp - frac_len`. `None` when `digits` is not a
    /// non-empty run of ASCII digits, or when the exponent is outside
    /// Python's construction limits for that many coefficient digits
    /// (`InvalidOperation` in Python).
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures
            match res {
                Some(d) => all_digits(digits@)
                    && d@.len() == spec_significant_len(digits@)
                    && d@ == digits@.subrange(digits@.len() - d@.len(), digits@.len() as int)
                    && (forall|j: int| 0 <= j < digits@.len() - d@.len() ==> digits@[j] == '0')
                    && d.spec_exp() == raw_exp as int - frac_len as int,
                None => !all_digits(digits@)
                    || !valid_decimal_exp(
                        raw_exp as int - frac_len as int,
                        spec_significant_len(digits@),
                    ),
            },
    ))]
    // UPSTREAM: CPython Modules/_decimal (`PyDecType_FromCStringExact`): the
    // literal is read exactly, then checked against `MIN_ETINY` / `MAX_EMAX`.
    pub fn parse(digits: &str, raw_exp: i128, frac_len: usize) -> Option<Self> {
        if !digits.is_ascii() {
            #[cfg(verus_keep_ghost)]
            proof! {
                if all_digits(digits@) {
                    lemma_digits_are_ascii(digits);
                }
            }
            return None;
        }
        let bytes = digits.as_bytes();
        let n = bytes.len();
        #[cfg(verus_keep_ghost)]
        proof! {
            assert forall|j: int| 0 <= j < n implies #[trigger] digits@[j] == bytes@[j] as char by {}
        }
        if !all_digit_bytes(bytes) {
            #[cfg(verus_keep_ghost)]
            proof! {
                let j = choose|j: int| 0 <= j < n && !(b'0' <= #[trigger] bytes@[j] <= b'9');
                assert(!is_digit_char(digits@[j]));
            }
            return None;
        }
        #[cfg(verus_keep_ghost)]
        proof! {
            assert forall|j: int| 0 <= j < n implies #[trigger] is_digit_char(digits@[j]) by {
                assert(b'0' <= bytes@[j] <= b'9');
            }
        }
        if n == 0 {
            return None;
        }
        // Skip leading zeros, keeping the last digit.
        let mut start: usize = 0;
        #[cfg(verus_keep_ghost)]
        proof! {
            assert(digits@.subrange(0, n as int) =~= digits@);
        }
        #[cfg_attr(verus_keep_ghost, verus_spec(
            invariant
                1 <= n == bytes@.len() == digits@.len(),
                start < n,
                forall|j: int| 0 <= j < n ==> #[trigger] digits@[j] == bytes@[j] as char,
                forall|j: int| 0 <= j < start ==> digits@[j] == '0',
                spec_significant_len(digits@)
                    == spec_significant_len(digits@.subrange(start as int, n as int)),
            decreases n - start,
        ))]
        while start + 1 < n && bytes[start] == b'0' {
            #[cfg(verus_keep_ghost)]
            proof! {
                let rest = digits@.subrange(start as int, n as int);
                assert(rest[0] == '0');
                assert(rest.drop_first() =~= digits@.subrange(start + 1, n as int));
            }
            start += 1;
        }
        #[cfg(verus_keep_ghost)]
        proof! {
            let rest = digits@.subrange(start as int, n as int);
            if start + 1 < n {
                assert(rest[0] != '0');
            }
            assert(spec_significant_len(rest) == n - start);
        }
        let exp = validate_parsed_exp(raw_exp, frac_len, n - start)?;
        let coeff = chars_of_bytes(bytes, start, n);
        #[cfg(verus_keep_ghost)]
        proof! {
            assert(coeff@ =~= digits@.subrange(start as int, n as int));
        }
        Some(DecimalDigits {
            digits: coeff,
            len: n - start,
            exp,
        })
    }

    /// The coefficient and exponent of `Decimal(u)`: the digits of `u`
    /// (`str(u)`) and exponent 0.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures
            canonical_digits(res@),
            spec_digits_value(res@) == u as int,
            res.spec_exp() == 0,
    ))]
    pub fn from_u64(u: u64) -> Self {
        let digits = u64_digits(u);
        #[cfg(verus_keep_ghost)]
        proof! {
            if u >= 1 {
                lemma_pow10_u64_digits((digits@.len() - 1) as nat);
            }
        }
        let text = digits.as_str();
        #[cfg(verus_keep_ghost)]
        proof! {
            lemma_digits_are_ascii(text);
        }
        let len = text.len();
        DecimalDigits {
            digits,
            len,
            exp: 0,
        }
    }

    /// The coefficient `0` with exponent 0.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures
            res@ == seq!['0'],
            res.spec_exp() == 0,
    ))]
    fn zero() -> Self {
        let mut digits = String::new();
        digits.push('0');
        DecimalDigits {
            digits,
            len: 1,
            exp: 0,
        }
    }

    /// The coefficient digits as text.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures
            res@ == self@,
    ))]
    pub fn as_str(&self) -> &str {
        self.digits.as_str()
    }

    /// The coefficient digits as ASCII bytes.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures
            res@.len() == self@.len(),
            forall|j: int| 0 <= j < self@.len() ==> #[trigger] self@[j] == res@[j] as char,
    ))]
    fn bytes(&self) -> &[u8] {
        let text = self.digits.as_str();
        #[cfg(verus_keep_ghost)]
        proof! {
            use_type_invariant(self);
            lemma_digits_are_ascii(text);
        }
        text.as_bytes()
    }

    /// The exponent, within `MIN_ETINY..=MAX_EMAX`.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures
            res as int == self.spec_exp(),
            MIN_ETINY <= res <= MAX_EMAX,
    ))]
    pub fn exp(&self) -> i64 {
        #[cfg(verus_keep_ghost)]
        proof! {
            use_type_invariant(self);
        }
        self.exp
    }

    /// The adjusted exponent `exp + coeff_len - 1` (Python's `adjusted()`),
    /// within `MIN_ETINY..=MAX_EMAX`.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures
            res as int == spec_adjusted_exp(self.spec_exp(), self@.len() as int),
            MIN_ETINY <= res <= MAX_EMAX,
    ))]
    pub fn adjusted(&self) -> i64 {
        #[cfg(verus_keep_ghost)]
        proof! {
            use_type_invariant(self);
            lemma_valid_decimal_exp_fits_i64(self.exp as int, self.len as int);
        }
        self.exp + self.len as i64 - 1
    }

    /// The position of the decimal point counted from the left end of the
    /// coefficient, `exp + coeff_len` (`> MIN_ETINY`, `<= MAX_EMAX + 1`).
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures
            res as int == self.spec_exp() + self@.len(),
            MIN_ETINY < res <= MAX_EMAX + 1,
    ))]
    pub fn point(&self) -> i64 {
        #[cfg(verus_keep_ghost)]
        proof! {
            use_type_invariant(self);
            lemma_valid_decimal_exp_fits_i64(self.exp as int, self.len as int);
        }
        self.exp + self.len as i64
    }

    /// The number of trailing coefficient digits `Decimal.normalize()` rounds
    /// away under the default context: down to `prec = 28` digits, and down to
    /// an exponent of `Etiny = -1_000_026`, whichever drops more.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures
            res as int == spec_normalize_drop(self.spec_exp(), self@.len() as int),
            res >= 0,
    ))]
    fn context_drop(&self) -> i64 {
        #[cfg(verus_keep_ghost)]
        proof! {
            use_type_invariant(self);
            lemma_valid_decimal_exp_fits_i64(self.exp as int, self.len as int);
        }
        let to_precision: i64 = if self.len > CONTEXT_PRECISION {
            (self.len - CONTEXT_PRECISION) as i64
        } else {
            0
        };
        let to_etiny: i64 = if CONTEXT_ETINY > self.exp {
            CONTEXT_ETINY - self.exp
        } else {
            0
        };
        if to_precision >= to_etiny {
            to_precision
        } else {
            to_etiny
        }
    }

    /// The digits `self[0..k]` plus one, spelt as `str(int)` (`129` becomes
    /// `130`, `99` becomes `100`, the empty prefix becomes `1`).
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        requires
            k <= self@.len(),
        ensures
            canonical_digits(res@),
            spec_digits_value(res@) == spec_digits_value(self@.subrange(0, k as int)) + 1,
            res@.len() <= k + 1,
    ))]
    fn incremented_prefix(&self, k: usize) -> String {
        #[cfg(verus_keep_ghost)]
        proof! {
            use_type_invariant(self);
        }
        let bytes = self.bytes();
        // The rightmost digit below `k` that is not 9 takes the carry.
        let mut j = k;
        #[cfg_attr(verus_keep_ghost, verus_spec(
            invariant
                j <= k <= self@.len() == bytes@.len(),
                forall|t: int| 0 <= t < self@.len() ==> #[trigger] self@[t] == bytes@[t] as char,
                forall|t: int| j <= t < k ==> self@[t] == '9',
            decreases j,
        ))]
        while j > 0 && bytes[j - 1] == b'9' {
            j -= 1;
        }
        let mut out = if j == 0 {
            let mut one = String::new();
            one.push('1');
            one
        } else {
            let mut head = chars_of_bytes(bytes, 0, j - 1);
            #[cfg(verus_keep_ghost)]
            proof! {
                assert(is_digit_char(self@[j - 1]));
                assert(self@[j - 1] == bytes@[j - 1] as char);
            }
            head.push((bytes[j - 1] + 1) as char);
            head
        };
        #[cfg(verus_keep_ghost)]
        proof_decl! {
            let ghost base = out@;
        }
        let mut i = j;
        #[cfg_attr(verus_keep_ghost, verus_spec(
            invariant
                j <= i <= k,
                out@.len() == base.len() + (i - j),
                out@.subrange(0, base.len() as int) == base,
                forall|t: int| base.len() <= t < out@.len() ==> out@[t] == '0',
            decreases k - i,
        ))]
        while i < k {
            out.push('0');
            #[cfg(verus_keep_ghost)]
            proof! {
                assert(out@.subrange(0, base.len() as int) =~= base);
            }
            i += 1;
        }
        #[cfg(verus_keep_ghost)]
        proof! {
            let kk = self@.subrange(0, k as int);
            let t = (k - j) as nat;
            let zeros = out@.subrange(base.len() as int, out@.len() as int);
            let nines = self@.subrange(j as int, k as int);
            assert(out@ =~= base + zeros);
            assert(zeros.len() == t);
            lemma_all_digits_subrange(self@, 0, k as int);
            assert forall|u: int| 0 <= u < zeros.len() implies #[trigger] is_digit_char(zeros[u]) by {
                assert(zeros[u] == out@[base.len() + u]);
            }
            assert forall|u: int| 0 <= u < zeros.len() implies zeros[u] == '0' by {
                assert(zeros[u] == out@[base.len() + u]);
            }
            lemma_digits_value_zero(zeros);
            assert(spec_digits_value(zeros) == 0);
            lemma_digits_value_append(base, zeros);
            assert(spec_digits_value(out@) == spec_digits_value(base) * pow10(t));
            assert(nines.len() == t);
            assert forall|u: int| 0 <= u < nines.len() implies nines[u] == '9' by {
                assert(nines[u] == self@[j + u]);
            }
            lemma_digits_value_nines(nines);
            if j == 0 {
                assert(kk =~= nines);
                assert(base == seq!['1']);
                assert(base.drop_last() =~= Seq::<char>::empty());
                assert(base.last() == '1');
                assert(spec_digits_value(Seq::<char>::empty()) == 0);
                assert(spec_digits_value(base) == 1);
                assert(spec_digits_value(kk) == pow10(t) - 1);
                assert(out@[0] == '1');
            } else {
                let head = self@.subrange(0, j - 1);
                let c = self@[j - 1];
                let c1 = (bytes@[j - 1] + 1) as char;
                assert(c == bytes@[j - 1] as char);
                assert(is_digit_char(c));
                assert(base =~= head.push(c1));
                assert(kk =~= head.push(c) + nines);
                lemma_digits_value_push(head, c);
                lemma_digits_value_push(head, c1);
                lemma_digits_value_append(head.push(c), nines);
                let vh = spec_digits_value(head);
                let dc = digit_value(c);
                let p = pow10(t);
                assert(digit_value(c1) == dc + 1);
                assert((vh * 10 + dc + 1) * p == (vh * 10 + dc) * p + p) by (nonlinear_arith);
                assert(spec_digits_value(base) == vh * 10 + dc + 1);
                assert(spec_digits_value(kk) == (vh * 10 + dc) * p + (p - 1));
                assert(out@[0] == base[0]);
                if j >= 2 {
                    assert(self@.len() >= 2);
                    assert(base[0] == self@[0]);
                } else {
                    assert(base[0] == c1);
                }
                lemma_all_digits_subrange(self@, 0, j - 1);
                assert forall|u: int| 0 <= u < base.len() implies #[trigger] is_digit_char(base[u]) by {
                    if u < j - 1 {
                        assert(base[u] == head[u]);
                        assert(is_digit_char(head[u]));
                    }
                }
            }
            assert forall|u: int| 0 <= u < out@.len() implies #[trigger] is_digit_char(out@[u]) by {
                if u < base.len() {
                    assert(out@[u] == base[u]);
                    if j == 0 {
                        assert(is_digit_char(base[u]));
                    } else {
                        assert(is_digit_char(base[u]));
                    }
                } else {
                    assert(out@[u] == zeros[u - base.len()]);
                }
            }
        }
        out
    }

    /// `Decimal.normalize()` under the default context before its trailing
    /// zeros are folded away: the coefficient is rounded half to even to drop
    /// [`DecimalDigits::context_drop`] digits (to 28 significant digits, and
    /// to a multiple of `10 ** Etiny`), and the exponent grows by as many.
    ///
    /// `None` is Python's `decimal.Overflow`: the adjusted exponent is above
    /// the default context's `Emax` (999999), before or after rounding.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures
            res is Some <==> (
                spec_adjusted_exp(self.spec_exp(), self@.len() as int) <= CONTEXT_EMAX as int
                    && spec_adjusted_exp(
                        self.spec_exp() + self.spec_context_drop(),
                        spec_ndigits(self.spec_context_rounded() as nat),
                    ) <= CONTEXT_EMAX as int
            ),
            res matches Some(r) ==> {
                &&& canonical_digits(r@)
                &&& spec_digits_value(r@) == self.spec_context_rounded()
                &&& r.spec_exp() == self.spec_exp() + self.spec_context_drop()
            },
    ))]
    // UPSTREAM: CPython Modules/_decimal/libmpdec/mpdecimal.c (`mpd_qreduce`,
    // `mpd_qfinalize`, `_mpd_check_exp`, `_mpd_check_round`).
    pub fn context_round(&self) -> Option<Self> {
        #[cfg(verus_keep_ghost)]
        proof! {
            use_type_invariant(self);
            lemma_valid_decimal_exp_fits_i64(self.exp as int, self.len as int);
            lemma_digits_value_bounds(self@);
            lemma_canonical_ndigits(self@);
            lemma_zero_digits();
        }
        if self.adjusted() > CONTEXT_EMAX {
            return None;
        }
        let drop = self.context_drop();
        if drop == 0 {
            #[cfg(verus_keep_ghost)]
            proof! {
                lemma_round_half_even_unit(spec_digits_value(self@));
            }
            return Some(self.clone());
        }
        let n = self.len;
        let digits = if drop > n as i64 {
            #[cfg(verus_keep_ghost)]
            proof! {
                lemma_round_half_even_all_dropped(self@, drop as nat);
            }
            Self::zero().digits
        } else {
            let keep = n - drop as usize;
            let bytes = self.bytes();
            let first = bytes[keep];
            let rest_nonzero = any_nonzero_byte(bytes, keep + 1, n);
            #[cfg(verus_keep_ghost)]
            proof! {
                if keep > 0 {
                    assert(is_digit_char(self@[keep - 1]));
                    assert(self@[keep - 1] == bytes@[keep - 1] as char);
                }
            }
            // `b'0'` is even, so a digit's byte has the digit's parity.
            let last_odd = keep > 0 && bytes[keep - 1] % 2 == 1;
            let round_up = first > b'5' || (first == b'5' && (rest_nonzero || last_odd));
            #[cfg(verus_keep_ghost)]
            proof! {
                let kk = self@.subrange(0, keep as int);
                let rest = self@.subrange(keep + 1, n as int);
                lemma_round_half_even_digits(self@, keep as int);
                lemma_all_digits_subrange(self@, keep + 1, n as int);
                lemma_all_digits_subrange(self@, 0, keep as int);
                lemma_digits_value_zero(rest);
                lemma_digits_value_bounds(rest);
                if rest_nonzero {
                    let w = choose|w: int| keep + 1 <= w < n && bytes@[w] != b'0';
                    assert(rest[w - keep - 1] == self@[w]);
                    assert(self@[w] != '0');
                } else {
                    assert forall|w: int| 0 <= w < rest.len() implies rest[w] == '0' by {
                        assert(rest[w] == self@[keep + 1 + w]);
                        assert(bytes@[keep + 1 + w] == b'0');
                    }
                }
                assert(self@[keep as int] == bytes@[keep as int] as char);
                if keep > 0 {
                    let c = self@[keep - 1];
                    assert(c == bytes@[keep - 1] as char);
                    assert(is_digit_char(c));
                    assert(kk =~= kk.drop_last().push(c));
                    lemma_digits_value_push(kk.drop_last(), c);
                    lemma_all_digits_subrange(kk, 0, keep - 1);
                    assert(kk.drop_last() =~= kk.subrange(0, keep - 1));
                    lemma_digits_value_bounds(kk.drop_last());
                    let a = spec_digits_value(kk.drop_last());
                    let b = digit_value(c);
                    vstd::arithmetic::div_mod::lemma_fundamental_div_mod_converse(
                        a * 10 + b,
                        2,
                        a * 5 + b / 2,
                        b % 2,
                    );
                } else {
                    assert(kk =~= Seq::<char>::empty());
                }
                let q = spec_digits_value(kk);
                let f = digit_value(self@[keep as int]);
                assert(rest_nonzero <==> spec_digits_value(rest) > 0);
                assert(last_odd <==> q % 2 == 1);
                assert((first > b'5') <==> f > 5);
                assert((first == b'5') <==> f == 5);
                assert(self.spec_context_rounded() == if round_up { q + 1 } else { q });
            }
            if round_up {
                self.incremented_prefix(keep)
            } else if keep == 0 {
                Self::zero().digits
            } else {
                let kept = chars_of_bytes(bytes, 0, keep);
                #[cfg(verus_keep_ghost)]
                proof! {
                    let kk = self@.subrange(0, keep as int);
                    assert(kept@ =~= kk);
                    lemma_all_digits_subrange(self@, 0, keep as int);
                    if keep >= 2 {
                        assert(kk[0] == self@[0]);
                    }
                }
                kept
            }
        };
        let text = digits.as_str();
        #[cfg(verus_keep_ghost)]
        proof! {
            lemma_digits_are_ascii(text);
            lemma_canonical_ndigits(digits@);
        }
        let len = text.len();
        let exp = self.exp + drop;
        if exp + len as i64 - 1 > CONTEXT_EMAX {
            return None;
        }
        Some(DecimalDigits { digits, len, exp })
    }

    /// The same number with the coefficient's trailing zeros folded into the
    /// exponent (`52.30` becomes `523E-1`); a zero becomes `0` with exponent 0.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures
            self@ == seq!['0'] ==> res@ == seq!['0'] && res.spec_exp() == 0,
            self@ != seq!['0'] ==> {
                &&& 1 <= res@.len() <= self@.len()
                &&& res@ == self@.subrange(0, res@.len() as int)
                &&& forall|j: int| res@.len() <= j < self@.len() ==> self@[j] == '0'
                &&& res@.last() != '0'
                &&& res.spec_exp() == self.spec_exp() + (self@.len() - res@.len())
            },
    ))]
    pub fn trimmed(&self) -> Self {
        #[cfg(verus_keep_ghost)]
        proof! {
            use_type_invariant(self);
        }
        let bytes = self.bytes();
        let n = self.len;
        if bytes[0] == b'0' {
            #[cfg(verus_keep_ghost)]
            proof! {
                assert(self@ =~= seq!['0']);
            }
            return Self::zero();
        }
        // The leading digit is not `0`, so the loop stops before it.
        let mut k: usize = 0;
        #[cfg_attr(verus_keep_ghost, verus_spec(
            invariant
                n as int == self@.len() == bytes@.len(),
                k < n,
                bytes@[0] != b'0',
                forall|j: int| 0 <= j < n ==> #[trigger] self@[j] == bytes@[j] as char,
                forall|j: int| n - k <= j < n ==> self@[j] == '0',
            decreases n - k,
        ))]
        while bytes[n - 1 - k] == b'0' {
            k += 1;
        }
        #[cfg(verus_keep_ghost)]
        proof! {
            lemma_trim_preserves_valid_exp(self.exp as int, n as int, k as int);
            assert(self@[0] != '0');
        }
        let digits = chars_of_bytes(bytes, 0, n - k);
        #[cfg(verus_keep_ghost)]
        proof! {
            assert(digits@ =~= self@.subrange(0, n - k));
            assert(digits@.last() == self@[n - k - 1]);
        }
        DecimalDigits {
            digits,
            len: n - k,
            exp: self.exp + k as i64,
        }
    }
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
impl Clone for DecimalDigits {
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures
            res@ == self@,
            res.spec_exp() == self.spec_exp(),
    ))]
    fn clone(&self) -> Self {
        #[cfg(verus_keep_ghost)]
        proof! {
            use_type_invariant(self);
        }
        DecimalDigits {
            digits: self.digits.clone(),
            len: self.len,
            exp: self.exp,
        }
    }
}

#[cfg(all(test, not(verus_keep_ghost)))]
mod tests {
    use super::*;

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

    fn parts(d: &DecimalDigits) -> (&str, i64) {
        (d.as_str(), d.exp())
    }

    #[test]
    fn parse_strips_leading_zeros_and_checks_the_limits() {
        let d = DecimalDigits::parse("0001250", 0, 2).unwrap();
        assert_eq!(parts(&d), ("1250", -2));
        assert_eq!(d.as_str().len(), 4);
        assert_eq!(parts(&DecimalDigits::parse("000", 3, 0).unwrap()), ("0", 3));
        assert!(DecimalDigits::parse("", 0, 0).is_none());
        assert!(DecimalDigits::parse("1a", 0, 0).is_none());
        assert!(DecimalDigits::parse("\u{663}", 0, 0).is_none());
        assert!(DecimalDigits::parse("10", MAX_EMAX as i128, 0).is_none());
        assert!(DecimalDigits::parse("010", MAX_EMAX as i128 - 1, 0).is_some());
        let tiny = DecimalDigits::parse("5", MIN_ETINY as i128, 0).unwrap();
        assert_eq!((tiny.adjusted(), tiny.point()), (MIN_ETINY, MIN_ETINY + 1));
    }

    #[test]
    fn integers_spell_like_python_str() {
        for u in [0, 7, 10, 12345, u64::MAX] {
            let d = DecimalDigits::from_u64(u);
            assert_eq!(parts(&d), (u.to_string().as_str(), 0));
            assert_eq!(d.as_str().len(), u.to_string().len());
        }
    }

    #[test]
    fn trimming_folds_zeros_into_the_exponent() {
        let t = DecimalDigits::parse("52300", 0, 3).unwrap().trimmed();
        assert_eq!(parts(&t), ("523", -1));
        let z = DecimalDigits::parse("000", 0, 2).unwrap().trimmed();
        assert_eq!(parts(&z), ("0", 0));
        let top = DecimalDigits::parse("100", MAX_EMAX as i128 - 2, 0).unwrap();
        assert_eq!(parts(&top.trimmed()), ("1", MAX_EMAX));
    }

    #[test]
    fn context_round_matches_normalize() {
        let round = |digits: &str, exp: i128| {
            DecimalDigits::parse(digits, exp, 0)
                .unwrap()
                .context_round()
                .map(|d| (d.as_str().to_owned(), d.exp()))
        };
        let long = DecimalDigits::parse(&"1".repeat(30), 0, 0).unwrap();
        assert_eq!(long.context_drop(), 2);
        let tiny = DecimalDigits::parse("1", MIN_ETINY as i128, 0).unwrap();
        assert_eq!(tiny.context_drop(), CONTEXT_ETINY - MIN_ETINY);
        assert_eq!(round("5230", -2), Some(("5230".to_owned(), -2)));
        assert_eq!(
            round("15", -1_000_027),
            Some(("2".to_owned(), CONTEXT_ETINY))
        );
        assert_eq!(
            round("25", -1_000_027),
            Some(("2".to_owned(), CONTEXT_ETINY))
        );
        assert_eq!(
            round("14", -1_000_027),
            Some(("1".to_owned(), CONTEXT_ETINY))
        );
        assert_eq!(
            round("5", -1_000_027),
            Some(("0".to_owned(), CONTEXT_ETINY))
        );
        assert_eq!(
            round("51", -1_000_028),
            Some(("1".to_owned(), CONTEXT_ETINY))
        );
        assert_eq!(
            round("1", -1_000_030),
            Some(("0".to_owned(), CONTEXT_ETINY))
        );
        assert_eq!(
            round(&"9".repeat(29), 0),
            Some((format!("1{}", "0".repeat(28)), 1))
        );
        assert_eq!(
            round("1", CONTEXT_EMAX as i128),
            Some(("1".to_owned(), CONTEXT_EMAX))
        );
        assert_eq!(round("1", CONTEXT_EMAX as i128 + 1), None);
        // Rounding carries the adjusted exponent past Emax.
        assert_eq!(round(&"9".repeat(29), CONTEXT_EMAX as i128 - 28), None);
        assert_eq!(
            round(&format!("{}4", "9".repeat(28)), CONTEXT_EMAX as i128 - 28),
            Some(("9".repeat(28), CONTEXT_EMAX - 27))
        );
    }
}
