//! Verified calendar date/time validation and total-order kernel for `linkml-map-core::temporal`.
//!
//! All functions in this module are dual-compiled:
//! - Under `cargo`, they compile to zero-dependency Rust directly into `linkml-map-core`.
//! - Under Verus, every function is formally verified against mathematical `int`
//!   specifications with zero overflow for all inputs.

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// Python's `datetime.MINYEAR` (`1`).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const MIN_YEAR: i32 = 1;

/// Python's `datetime.MAXYEAR` (`9999`).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const MAX_YEAR: i32 = 9999;

/// Maximum valid microsecond component (`999_999`, matching Python `datetime.datetime`).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const MAX_MICROSECOND: u32 = 999_999;

/// Maximum valid UTC offset magnitude in seconds (`86_399`, strictly less than 24 hours).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const MAX_TZ_OFFSET_SECS: i32 = 86_399;

/// Maximum valid UTC offset magnitude in minutes (`1_439`, strictly less than 24 hours).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const MAX_TZ_OFFSET_MINUTES: i32 = 1_439;

/// Strict total-order comparison result for calendar dates.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalendarOrd {
    Less,
    Equal,
    Greater,
}

#[cfg(not(verus_keep_ghost))]
impl CalendarOrd {
    /// Convert to [`core::cmp::Ordering`].
    #[inline]
    pub const fn to_ordering(self) -> core::cmp::Ordering {
        match self {
            CalendarOrd::Less => core::cmp::Ordering::Less,
            CalendarOrd::Equal => core::cmp::Ordering::Equal,
            CalendarOrd::Greater => core::cmp::Ordering::Greater,
        }
    }
}

crate::verus_only! {
    /// Mathematical Gregorian leap-year predicate (4/100/400 rule).
    pub open spec fn spec_is_leap_year(year: int) -> bool {
        (year % 4 == 0) && (year % 100 != 0 || year % 400 == 0)
    }

    /// Mathematical number of days in `(year, month)` (`0` if `month` is outside `1..=12`).
    pub open spec fn spec_days_in_month(year: int, month: int) -> int {
        if month == 1 || month == 3 || month == 5 || month == 7
            || month == 8 || month == 10 || month == 12
        {
            31
        } else if month == 4 || month == 6 || month == 9 || month == 11 {
            30
        } else if month == 2 {
            if spec_is_leap_year(year) { 29 } else { 28 }
        } else {
            0
        }
    }

    /// Mathematical cumulative days in `year` before the first day of `month` (`1..=12`).
    pub open spec fn spec_days_before_month(year: int, month: int) -> int {
        let leap: int = if spec_is_leap_year(year) { 1 } else { 0 };
        if month == 1 {
            0
        } else if month == 2 {
            31
        } else if month == 3 {
            59 + leap
        } else if month == 4 {
            90 + leap
        } else if month == 5 {
            120 + leap
        } else if month == 6 {
            151 + leap
        } else if month == 7 {
            181 + leap
        } else if month == 8 {
            212 + leap
        } else if month == 9 {
            243 + leap
        } else if month == 10 {
            273 + leap
        } else if month == 11 {
            304 + leap
        } else {
            334 + leap
        }
    }

    /// Mathematical validity of a Python `datetime.date` triple `(year, month, day)`.
    pub open spec fn spec_is_valid_date(year: int, month: int, day: int) -> bool {
        MIN_YEAR as int <= year && year <= MAX_YEAR as int
            && 1 <= month && month <= 12
            && 1 <= day && day <= spec_days_in_month(year, month)
    }

    /// Mathematical validity of a Python `datetime.datetime` time-of-day quadruple.
    pub open spec fn spec_is_valid_time(
        hour: int,
        minute: int,
        second: int,
        microsecond: int,
    ) -> bool {
        0 <= hour && hour <= 23
            && 0 <= minute && minute <= 59
            && 0 <= second && second <= 59
            && 0 <= microsecond && microsecond <= MAX_MICROSECOND as int
    }

    /// Mathematical validity of a Python `datetime.timezone` offset in seconds
    /// (strictly between `-24h` and `+24h`).
    pub open spec fn spec_is_valid_tz_offset_secs(offset_secs: int) -> bool {
        -86_400 < offset_secs && offset_secs < 86_400
    }

    /// Mathematical validity of a Python `datetime.timezone` offset in minutes
    /// (strictly between `-24h` and `+24h`).
    pub open spec fn spec_is_valid_tz_offset_minutes(offset_minutes: int) -> bool {
        -1_440 < offset_minutes && offset_minutes < 1_440
    }

    /// Mathematical lexicographical comparison of `(year, month, day)` triples.
    pub open spec fn spec_cmp_ymd(a: (int, int, int), b: (int, int, int)) -> CalendarOrd {
        if a.0 < b.0 {
            CalendarOrd::Less
        } else if a.0 > b.0 {
            CalendarOrd::Greater
        } else if a.1 < b.1 {
            CalendarOrd::Less
        } else if a.1 > b.1 {
            CalendarOrd::Greater
        } else if a.2 < b.2 {
            CalendarOrd::Less
        } else if a.2 > b.2 {
            CalendarOrd::Greater
        } else {
            CalendarOrd::Equal
        }
    }

    /// Mathematical days elapsed before January 1 of `year` (for `year >= 1`).
    pub open spec fn spec_days_before_year(year: int) -> int {
        let y: int = year - 1;
        y * 365 + y / 4 - y / 100 + y / 400
    }

    /// Mathematical ordinal day offset since `0001-01-01` (`date.toordinal() - 1`).
    pub open spec fn spec_ordinal_days(year: int, month: int, day: int) -> int {
        spec_days_before_year(year) + spec_days_before_month(year, month) + day - 1
    }

    /// Proof that `spec_cmp_ymd` is reflexive.
    pub proof fn lemma_cmp_ymd_reflexive(a: (int, int, int))
        ensures
            spec_cmp_ymd(a, a) == CalendarOrd::Equal,
    {
    }

    /// Proof that `spec_cmp_ymd(a, b) == Equal` iff `a == b`.
    pub proof fn lemma_cmp_ymd_eq_iff(a: (int, int, int), b: (int, int, int))
        ensures
            spec_cmp_ymd(a, b) == CalendarOrd::Equal <==> a == b,
    {
    }

    /// Proof that `spec_cmp_ymd` is antisymmetric.
    pub proof fn lemma_cmp_ymd_antisymmetric(a: (int, int, int), b: (int, int, int))
        ensures
            spec_cmp_ymd(a, b) == CalendarOrd::Less <==> spec_cmp_ymd(b, a) == CalendarOrd::Greater,
            spec_cmp_ymd(a, b) == CalendarOrd::Greater <==> spec_cmp_ymd(b, a) == CalendarOrd::Less,
            spec_cmp_ymd(a, b) == CalendarOrd::Equal <==> spec_cmp_ymd(b, a) == CalendarOrd::Equal,
    {
    }

    /// Proof that `spec_cmp_ymd` is transitive.
    pub proof fn lemma_cmp_ymd_transitive(
        a: (int, int, int),
        b: (int, int, int),
        c: (int, int, int),
    )
        ensures
            (spec_cmp_ymd(a, b) == CalendarOrd::Less && spec_cmp_ymd(b, c) == CalendarOrd::Less)
                ==> spec_cmp_ymd(a, c) == CalendarOrd::Less,
            (spec_cmp_ymd(a, b) == CalendarOrd::Greater && spec_cmp_ymd(b, c) == CalendarOrd::Greater)
                ==> spec_cmp_ymd(a, c) == CalendarOrd::Greater,
            (spec_cmp_ymd(a, b) != CalendarOrd::Greater && spec_cmp_ymd(b, c) != CalendarOrd::Greater)
                ==> spec_cmp_ymd(a, c) != CalendarOrd::Greater,
    {
    }

    /// Proof that advancing `year` by 1 adds 366 days iff `year` is a leap year, else 365.
    pub proof fn lemma_days_before_year_step(year: int)
        requires
            year >= 1,
        ensures
            spec_days_before_year(year + 1) - spec_days_before_year(year)
                == if spec_is_leap_year(year) { 366int } else { 365int },
    {
        let y = year - 1;
        // For any integer year >= 1 and positive d:
        // year / d - (year - 1) / d == if year % d == 0 { 1 } else { 0 }.
        assert(year / 4 - y / 4 == if year % 4 == 0 { 1int } else { 0int }) by (nonlinear_arith)
            requires year >= 1, y == year - 1;
        assert(year / 100 - y / 100 == if year % 100 == 0 { 1int } else { 0int }) by (nonlinear_arith)
            requires year >= 1, y == year - 1;
        assert(year / 400 - y / 400 == if year % 400 == 0 { 1int } else { 0int }) by (nonlinear_arith)
            requires year >= 1, y == year - 1;
        assert(year % 400 == 0 ==> year % 100 == 0) by (nonlinear_arith);
        assert(year % 100 == 0 ==> year % 4 == 0) by (nonlinear_arith);
    }

    /// Proof that `spec_days_before_year` increases by at least `365 * (y2 - y1)` and
    /// at least one full year length of `y1` whenever `y1 < y2`.
    pub proof fn lemma_days_before_year_monotone(y1: int, y2: int)
        requires
            1 <= y1,
            y1 < y2,
        ensures
            spec_days_before_year(y1) + (if spec_is_leap_year(y1) { 366int } else { 365int })
                <= spec_days_before_year(y2),
        decreases y2 - y1,
    {
        lemma_days_before_year_step(y1);
        if y1 + 1 < y2 {
            lemma_days_before_year_monotone(y1 + 1, y2);
        }
    }

    /// Proof that `spec_days_before_month` advances by `spec_days_in_month(year, m)` each month.
    pub proof fn lemma_days_before_month_step(year: int, m: int)
        requires
            1 <= m && m <= 11,
        ensures
            spec_days_before_month(year, m) + spec_days_in_month(year, m)
                == spec_days_before_month(year, m + 1),
    {
    }

    /// Proof that `spec_days_before_month(year, m) + day - 1` is strictly within the year's
    /// day count `[0, 365]` (or `[0, 366]` on leap years) and strictly ordered by `(m, day)`.
    pub proof fn lemma_day_of_year_bounds(year: int, m: int, d: int)
        requires
            1 <= m && m <= 12,
            1 <= d && d <= spec_days_in_month(year, m),
        ensures
            0 <= spec_days_before_month(year, m) + d - 1,
            spec_days_before_month(year, m) + d - 1
                < if spec_is_leap_year(year) { 366int } else { 365int },
    {
    }

    /// Proof that `spec_ordinal_days` is strictly order-preserving with `spec_cmp_ymd`
    /// on all valid calendar dates.
    pub proof fn lemma_ordinal_days_strictly_monotonic(
        a: (int, int, int),
        b: (int, int, int),
    )
        requires
            spec_is_valid_date(a.0, a.1, a.2),
            spec_is_valid_date(b.0, b.1, b.2),
        ensures
            spec_cmp_ymd(a, b) == CalendarOrd::Less
                <==> spec_ordinal_days(a.0, a.1, a.2) < spec_ordinal_days(b.0, b.1, b.2),
            spec_cmp_ymd(a, b) == CalendarOrd::Equal
                <==> spec_ordinal_days(a.0, a.1, a.2) == spec_ordinal_days(b.0, b.1, b.2),
            spec_cmp_ymd(a, b) == CalendarOrd::Greater
                <==> spec_ordinal_days(a.0, a.1, a.2) > spec_ordinal_days(b.0, b.1, b.2),
    {
        lemma_day_of_year_bounds(a.0, a.1, a.2);
        lemma_day_of_year_bounds(b.0, b.1, b.2);
        if a.0 < b.0 {
            lemma_days_before_year_monotone(a.0, b.0);
        } else if a.0 > b.0 {
            lemma_days_before_year_monotone(b.0, a.0);
        }
    }

}

/// Gregorian leap-year predicate (4/100/400 rule), overflow-free for all `i32`.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret == spec_is_leap_year(year as int),
))]
pub fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0) && (year % 100 != 0 || year % 400 == 0)
}

/// Number of days in `(year, month)` (`28..=31` for `1..=12`, `0` otherwise).
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret as int == spec_days_in_month(year as int, month as int),
        (1 <= month && month <= 12) ==> (28 <= ret && ret <= 31),
        (month < 1 || month > 12) ==> ret == 0,
        month == 2 ==> ((ret == 29) <==> spec_is_leap_year(year as int)),
        month == 2 ==> ((ret == 28) <==> !spec_is_leap_year(year as int)),
))]
pub fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Validate a Gregorian calendar date against Python `datetime.date` bounds
/// (`1 <= year <= 9999`, `1 <= month <= 12`, `1 <= day <= days_in_month(year, month)`).
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret == spec_is_valid_date(year as int, month as int, day as int),
))]
pub fn is_valid_date(year: i32, month: u8, day: u8) -> bool {
    if year < MIN_YEAR || year > MAX_YEAR {
        return false;
    }
    if month < 1 || month > 12 {
        return false;
    }
    day >= 1 && day <= days_in_month(year, month)
}

/// Validate a time-of-day quadruple against Python `datetime.datetime` bounds
/// (`0 <= hour <= 23`, `0 <= minute <= 59`, `0 <= second <= 59`, `0 <= microsecond <= 999_999`).
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret == spec_is_valid_time(hour as int, minute as int, second as int, microsecond as int),
))]
pub fn is_valid_time(hour: u8, minute: u8, second: u8, microsecond: u32) -> bool {
    hour <= 23 && minute <= 59 && second <= 59 && microsecond <= MAX_MICROSECOND
}

/// Validate a UTC offset in seconds against Python `datetime.timezone` bounds
/// (strictly between `-86_400` and `+86_400`).
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret == spec_is_valid_tz_offset_secs(offset_secs as int),
))]
pub fn is_valid_tz_offset_secs(offset_secs: i32) -> bool {
    offset_secs >= -MAX_TZ_OFFSET_SECS && offset_secs <= MAX_TZ_OFFSET_SECS
}

/// Validate a UTC offset in minutes against Python `datetime.timezone` bounds
/// (strictly between `-1_440` and `+1_440`).
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret == spec_is_valid_tz_offset_minutes(offset_minutes as int),
        ret <==> spec_is_valid_tz_offset_secs((offset_minutes as int) * 60),
))]
pub fn is_valid_tz_offset_minutes(offset_minutes: i32) -> bool {
    offset_minutes >= -MAX_TZ_OFFSET_MINUTES && offset_minutes <= MAX_TZ_OFFSET_MINUTES
}

/// Chronological comparison of `(year, month, day)` triples.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret == spec_cmp_ymd((a.0 as int, a.1 as int, a.2 as int), (b.0 as int, b.1 as int, b.2 as int)),
))]
pub fn cmp_ymd(a: (i32, u8, u8), b: (i32, u8, u8)) -> CalendarOrd {
    if a.0 < b.0 {
        CalendarOrd::Less
    } else if a.0 > b.0 {
        CalendarOrd::Greater
    } else if a.1 < b.1 {
        CalendarOrd::Less
    } else if a.1 > b.1 {
        CalendarOrd::Greater
    } else if a.2 < b.2 {
        CalendarOrd::Less
    } else if a.2 > b.2 {
        CalendarOrd::Greater
    } else {
        CalendarOrd::Equal
    }
}

/// Days elapsed since `0001-01-01` (`date.toordinal() - 1`).
///
/// Returns `None` iff `(year, month, day)` is not a valid calendar date.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        match ret {
            Some(d) => spec_is_valid_date(year as int, month as int, day as int)
                && d as int == spec_ordinal_days(year as int, month as int, day as int)
                && d >= 0,
            None => !spec_is_valid_date(year as int, month as int, day as int),
        }
))]
pub fn ordinal_days(year: i32, month: u8, day: u8) -> Option<i64> {
    if !is_valid_date(year, month, day) {
        return None;
    }
    let y: i64 = (year as i64) - 1;
    let before_year: i64 = y * 365 + y / 4 - y / 100 + y / 400;
    let leap: i64 = if is_leap_year(year) { 1 } else { 0 };
    let before_month: i64 = match month {
        1 => 0,
        2 => 31,
        3 => 59 + leap,
        4 => 90 + leap,
        5 => 120 + leap,
        6 => 151 + leap,
        7 => 181 + leap,
        8 => 212 + leap,
        9 => 243 + leap,
        10 => 273 + leap,
        11 => 304 + leap,
        _ => 334 + leap,
    };
    Some(before_year + before_month + (day as i64) - 1)
}

#[cfg(all(test, not(verus_keep_ghost)))]
mod tests {
    use super::*;

    #[test]
    fn leap_year_rules_and_extreme_i32() {
        assert!(!is_leap_year(1900));
        assert!(is_leap_year(2000));
        assert!(is_leap_year(2024));
        assert!(!is_leap_year(2023));
        assert!(is_leap_year(0));
        assert!(is_leap_year(-4));
        assert!(!is_leap_year(-100));
        assert!(is_leap_year(-400));
        // Overflow-free at i32::MIN and i32::MAX
        assert!(is_leap_year(i32::MIN));
        assert!(!is_leap_year(i32::MAX));
    }

    #[test]
    fn days_in_month_all_cases() {
        assert_eq!(days_in_month(2024, 0), 0);
        assert_eq!(days_in_month(2024, 13), 0);
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2023, 2), 28);
        assert_eq!(days_in_month(1900, 2), 28);
        assert_eq!(days_in_month(2000, 2), 29);
        for m in [1u8, 3, 5, 7, 8, 10, 12] {
            assert_eq!(days_in_month(2024, m), 31);
        }
        for m in [4u8, 6, 9, 11] {
            assert_eq!(days_in_month(2024, m), 30);
        }
    }

    #[test]
    fn date_time_and_tz_bounds() {
        assert!(is_valid_date(1, 1, 1));
        assert!(is_valid_date(9999, 12, 31));
        assert!(is_valid_date(2024, 2, 29));
        assert!(!is_valid_date(0, 1, 1));
        assert!(!is_valid_date(10000, 1, 1));
        assert!(!is_valid_date(2023, 2, 29));
        assert!(!is_valid_date(2024, 0, 1));
        assert!(!is_valid_date(2024, 13, 1));
        assert!(!is_valid_date(2024, 1, 0));

        assert!(is_valid_time(0, 0, 0, 0));
        assert!(is_valid_time(23, 59, 59, 999_999));
        assert!(!is_valid_time(24, 0, 0, 0));
        assert!(!is_valid_time(0, 60, 0, 0));
        assert!(!is_valid_time(0, 0, 60, 0));
        assert!(!is_valid_time(0, 0, 0, 1_000_000));

        assert!(is_valid_tz_offset_secs(0));
        assert!(is_valid_tz_offset_secs(86_399));
        assert!(is_valid_tz_offset_secs(-86_399));
        assert!(!is_valid_tz_offset_secs(86_400));
        assert!(!is_valid_tz_offset_secs(-86_400));
        assert!(!is_valid_tz_offset_secs(i32::MIN));
        assert!(!is_valid_tz_offset_secs(i32::MAX));

        assert!(is_valid_tz_offset_minutes(1_439));
        assert!(is_valid_tz_offset_minutes(-1_439));
        assert!(!is_valid_tz_offset_minutes(1_440));
        assert!(!is_valid_tz_offset_minutes(-1_440));
    }

    #[test]
    fn cmp_ymd_and_ordinal_days() {
        assert_eq!(cmp_ymd((2024, 1, 1), (2024, 1, 1)), CalendarOrd::Equal);
        assert_eq!(cmp_ymd((2023, 12, 31), (2024, 1, 1)), CalendarOrd::Less);
        assert_eq!(cmp_ymd((2024, 2, 29), (2024, 2, 28)), CalendarOrd::Greater);
        assert_eq!(ordinal_days(1, 1, 1), Some(0));
        assert_eq!(ordinal_days(1, 12, 31), Some(364));
        assert_eq!(ordinal_days(2, 1, 1), Some(365));
        assert_eq!(ordinal_days(2024, 2, 29), Some(738_944));
        assert_eq!(ordinal_days(2024, 3, 1), Some(738_945));
        assert_eq!(ordinal_days(2023, 2, 29), None);
    }
}
