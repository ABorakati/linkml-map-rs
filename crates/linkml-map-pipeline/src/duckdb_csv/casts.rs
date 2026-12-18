//! `CSVSniffer::CanYouCastIt` (`sniffer/type_detection.cpp`): whether a value read as text would cast to a
//! type of `CSVReaderOptions::auto_type_candidates`, with the strict casts type detection uses.

use crate::join_rows::duckdb_text::{
    CStr, MICROS_PER_DAY, StrpTimeFormat, date_is_valid, days_from_civil, is_digit, is_space,
    parse_double_digit, try_convert_date_special, try_convert_internal, try_convert_time,
    try_parse_utc_offset,
};

/// The `LogicalType`s of `auto_type_candidates`, in its order: type detection tries them from the last.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(super) enum SqlType {
    Varchar,
    Double,
    Bigint,
    TimestampTz,
    Timestamp,
    Date,
    Time,
    Boolean,
    SqlNull,
}

/// `CSVReaderOptions::auto_type_candidates`.
pub(super) const AUTO_TYPE_CANDIDATES: [SqlType; 9] = [
    SqlType::Varchar,
    SqlType::Double,
    SqlType::Bigint,
    SqlType::TimestampTz,
    SqlType::Timestamp,
    SqlType::Date,
    SqlType::Time,
    SqlType::Boolean,
    SqlType::SqlNull,
];

/// A candidate's `dialect_options.date_format` for `DATE` and `TIMESTAMP`, once format detection set one.
#[derive(Default)]
pub(super) struct DateFormats {
    pub(super) date: Option<StrpTimeFormat>,
    pub(super) timestamp: Option<StrpTimeFormat>,
}

/// `CSVSniffer::CanYouCastIt`.
pub(super) fn can_you_cast_it(value: Option<&[u8]>, ty: SqlType, formats: &DateFormats) -> bool {
    let Some(value) = value else {
        return true;
    };
    match ty {
        SqlType::Varchar => true,
        SqlType::Boolean => try_cast_string_bool(value),
        SqlType::Bigint => try_simple_integer_cast(value),
        SqlType::Double => try_double_cast(value),
        SqlType::Date => match &formats.date {
            Some(format) => format.try_parse_date(value).is_some(),
            None => try_convert_date(value, true).is_some(),
        },
        SqlType::Timestamp => match &formats.timestamp {
            Some(format) => format.try_parse_timestamp(value).is_some(),
            None => try_convert_timestamp_strict(value),
        },
        SqlType::Time => try_convert_time(value).is_some(),
        SqlType::TimestampTz => try_cast_timestamp_tz(value),
        // a string never casts to `NULL`
        SqlType::SqlNull => false,
    }
}

/// `TryCastStringBool` with `strict = true`.
fn try_cast_string_bool(v: &[u8]) -> bool {
    let lower: Vec<u8> = v.iter().map(u8::to_ascii_lowercase).collect();
    matches!(
        lower.as_slice(),
        b"t" | b"f" | b"no" | b"yes" | b"true" | b"false"
    )
}

/// `TrySimpleIntegerCast<int64_t>` with `strict = true`: no `+`, no leading zero, no decimals, exponents or
/// underscores; `0x`/`0b` prefixes (whose digits may hold single underscores) and trailing spaces are fine.
fn try_simple_integer_cast(v: &[u8]) -> bool {
    let start = v.iter().take_while(|b| is_space(**b)).count();
    let buf = &v[start..];
    let Some(&first) = buf.first() else {
        return false;
    };
    if first == b'-' {
        return integer_cast_loop(buf, true);
    }
    if buf.len() > 1 && first == b'0' {
        match buf[1] {
            b'x' | b'X' => return radix_cast_loop(&buf[1..], 16),
            b'b' | b'B' => return radix_cast_loop(&buf[1..], 2),
            c if is_digit(c) => return false,
            _ => {}
        }
    }
    integer_cast_loop(buf, false)
}

/// `IntegerCastLoop` (strict, no exponent).
fn integer_cast_loop(buf: &[u8], negative: bool) -> bool {
    let start = if negative {
        1
    } else if buf[0] == b'+' {
        return false;
    } else {
        0
    };
    let mut pos = start;
    let mut result: i64 = 0;
    while pos < buf.len() {
        let c = buf[pos];
        if !is_digit(c) {
            if is_space(c) {
                if buf[pos + 1..].iter().any(|b| !is_space(*b)) {
                    return false;
                }
                pos = buf.len();
                break;
            }
            return false;
        }
        let digit = i64::from(c - b'0');
        if negative {
            if result < (i64::MIN + digit) / 10 {
                return false;
            }
            result = result * 10 - digit;
        } else {
            if result > (i64::MAX - digit) / 10 {
                return false;
            }
            result = result * 10 + digit;
        }
        pos += 1;
    }
    pos > start
}

/// `IntegerHexCastLoop` / `IntegerBinaryCastLoop`: `buf` starts at the `x` or `b`.
fn radix_cast_loop(buf: &[u8], radix: u32) -> bool {
    let is_digit_of = |c: u8| char::from(c).is_digit(radix);
    let mut pos = 1;
    let mut result: i64 = 0;
    while pos < buf.len() {
        let Some(digit) = char::from(buf[pos]).to_digit(radix) else {
            return false;
        };
        pos += 1;
        if pos != buf.len() && buf[pos] == b'_' {
            pos += 1;
            if pos == buf.len() || !is_digit_of(buf[pos]) {
                return false;
            }
        }
        let digit = i64::from(digit);
        let radix = i64::from(radix);
        if result > (i64::MAX - digit) / radix {
            return false;
        }
        result = result * radix + digit;
    }
    pos > 1
}

/// `TryDoubleCast<double>` with `strict = true`: `duckdb_fast_float::from_chars` must read the whole
/// string (no `+`, no leading zero before a digit, no underscores, no trailing spaces).
fn try_double_cast(v: &[u8]) -> bool {
    let start = v.iter().take_while(|b| is_space(**b)).count();
    let buf = &v[start..];
    if buf.is_empty() || buf[0] == b'+' {
        return false;
    }
    if buf.len() >= 2 && buf[0] == b'0' && is_digit(buf[1]) {
        return false;
    }
    let end = parse_number_string(buf).or_else(|| parse_infnan(buf));
    end == Some(buf.len())
}

/// `parse_number_string` (strict): the end of the number, if there is one.
fn parse_number_string(buf: &[u8]) -> Option<usize> {
    let at = |p: usize| buf.get(p).copied();
    let mut p = 0;
    if at(0) == Some(b'-') {
        p += 1;
        match at(p) {
            Some(c) if is_digit(c) || c == b'.' => {}
            _ => return None,
        }
    }
    let start_digits = p;
    let digits = |p: &mut usize| -> Option<usize> {
        let from = *p;
        while at(*p).is_some_and(is_digit) {
            *p += 1;
            if at(*p) == Some(b'_') {
                return None;
            }
        }
        Some(*p - from)
    };
    let mut digit_count = digits(&mut p)?;
    debug_assert!(p >= start_digits);
    if at(p) == Some(b'.') {
        p += 1;
        digit_count += digits(&mut p)?;
    }
    if digit_count == 0 {
        return None;
    }
    if matches!(at(p), Some(b'e' | b'E')) {
        let e = p;
        p += 1;
        if matches!(at(p), Some(b'-' | b'+')) {
            p += 1;
        }
        if at(p).is_some_and(is_digit) {
            digits(&mut p)?;
        } else {
            p = e;
        }
    }
    Some(p)
}

/// `parse_infnan`: `nan`, `nan(...)`, `inf` or `infinity`, any case, after an optional `-`.
fn parse_infnan(buf: &[u8]) -> Option<usize> {
    let first = usize::from(buf.first() == Some(&b'-'));
    let rest = &buf[first..];
    if rest.len() < 3 {
        return None;
    }
    if rest[..3].eq_ignore_ascii_case(b"nan") {
        let mut end = first + 3;
        if buf.get(end) == Some(&b'(') {
            for (i, &c) in buf.iter().enumerate().skip(end + 1) {
                if c == b')' {
                    end = i + 1;
                    break;
                }
                if !(c.is_ascii_alphanumeric() || c == b'_') {
                    break;
                }
            }
        }
        return Some(end);
    }
    if rest[..3].eq_ignore_ascii_case(b"inf") {
        if rest.len() >= 8 && rest[3..8].eq_ignore_ascii_case(b"inity") {
            return Some(first + 8);
        }
        return Some(first + 3);
    }
    None
}

/// A `date_t`: a day, or one of the infinities.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Day {
    Finite(i64),
    Infinity,
    NegInfinity,
}

/// `Date::IsValid`'s range: 5877642-06-25 (BC) to 5881580-07-10.
fn date_in_range(year: i32, month: i32, day: i32) -> bool {
    (year, month, day) >= (-5_877_641, 6, 25)
        && (year, month, day) <= (5_881_580, 7, 10)
        && date_is_valid(year, month, day)
}

/// `Date::TryConvertDate`: the day, the position after it and whether it was a special (`infinity`,
/// `-infinity`, `epoch`). Strict wants a year of two digits or more and nothing but spaces after the date;
/// otherwise only a digit right after it is refused.
fn try_convert_date(input: &[u8], strict: bool) -> Option<(Day, usize, bool)> {
    let buf = CStr(input);
    let len = input.len();
    let mut pos = 0;
    if len == 0 {
        return None;
    }
    while pos < len && is_space(buf.at(pos)) {
        pos += 1;
    }
    if pos >= len {
        return None;
    }
    let mut year_negative = false;
    if buf.at(pos) == b'-' {
        year_negative = true;
        pos += 1;
        if pos >= len {
            return None;
        }
    }
    if !is_digit(buf.at(pos)) {
        let rest = &input[pos..];
        let (day, end) = if let Some(end) = try_convert_date_special(rest, "infinity", 3) {
            let day = if year_negative {
                Day::NegInfinity
            } else {
                Day::Infinity
            };
            (day, end)
        } else {
            (Day::Finite(0), try_convert_date_special(rest, "epoch", 5)?)
        };
        pos += end;
        while pos < len && is_space(buf.at(pos)) {
            pos += 1;
        }
        return (pos == len).then_some((day, pos, true));
    }
    let mut year: i32 = 0;
    let mut year_length = 0;
    while pos < len && is_digit(buf.at(pos)) {
        if year >= 100_000_000 {
            return None;
        }
        year = i32::from(buf.at(pos) - b'0') + year * 10;
        year_length += 1;
        pos += 1;
    }
    if year_length < 2 && strict {
        return None;
    }
    if year_negative {
        year = -year;
    }
    if pos >= len {
        return None;
    }
    let sep = buf.at(pos);
    pos += 1;
    if !matches!(sep, b' ' | b'-' | b'/' | b'\\') {
        return None;
    }
    let month = parse_double_digit(&buf, len, &mut pos)?;
    if pos >= len || buf.at(pos) != sep {
        return None;
    }
    pos += 1;
    if pos >= len {
        return None;
    }
    let day = parse_double_digit(&buf, len, &mut pos)?;
    if len - pos >= 5
        && is_space(buf.at(pos))
        && buf.at(pos + 1) == b'('
        && buf.at(pos + 2).eq_ignore_ascii_case(&b'b')
        && buf.at(pos + 3).eq_ignore_ascii_case(&b'c')
        && buf.at(pos + 4) == b')'
    {
        if year_negative || year == 0 {
            return None;
        }
        year = -year + 1;
        pos += 5;
    }
    if strict {
        while pos < len && is_space(buf.at(pos)) {
            pos += 1;
        }
        if pos < len {
            return None;
        }
    } else if pos < len && is_digit(buf.at(pos)) {
        return None;
    }
    date_in_range(year, month, day)
        .then(|| (Day::Finite(days_from_civil(year, month, day)), pos, false))
}

/// `Timestamp::TryConvertTimestampTZ`: on success, whether the text carried an offset (a `Z`, `±HH[:MM]`,
/// or a special date) and the time zone name after it.
fn try_convert_timestamp_tz(input: &[u8]) -> Option<(bool, &[u8])> {
    let buf = CStr(input);
    let len = input.len();
    let (day, mut pos, mut has_offset) = try_convert_date(input, false)?;
    let Day::Finite(days) = day else {
        // a special only succeeds with nothing after it
        return Some((has_offset, &[]));
    };
    let from_datetime = |micros: i64| {
        days.checked_mul(MICROS_PER_DAY)?
            .checked_add(micros)
            .filter(|v| *v != i64::MAX && *v != -i64::MAX)
    };
    if pos == len {
        return from_datetime(0).map(|_| (has_offset, &[][..]));
    }
    if matches!(buf.at(pos), b' ' | b'T') {
        pos += 1;
    }
    let (time, used) = try_convert_internal(&input[pos.min(len)..], false)?;
    if time > MICROS_PER_DAY {
        return None;
    }
    pos += used;
    from_datetime(time)?;
    let mut tz: &[u8] = &[];
    if pos < len {
        if buf.at(pos) == b'Z' {
            pos += 1;
            has_offset = true;
        } else if try_parse_utc_offset(&buf, &mut pos, len).is_some() {
            has_offset = true;
        } else {
            if buf.at(pos) != b' ' {
                return None;
            }
            pos += 1;
            let start = pos;
            while pos < len
                && (buf.at(pos).is_ascii_alphanumeric()
                    || matches!(buf.at(pos), b'_' | b'/' | b'+' | b'-' | b':'))
            {
                pos += 1;
            }
            tz = &input[start..pos];
        }
        while pos < len && is_space(buf.at(pos)) {
            pos += 1;
        }
        if pos < len {
            return None;
        }
    }
    Some((has_offset, tz))
}

/// `Timestamp::TryConvertTimestamp` with `strict = true`: no offset, and no zone but `UTC`.
fn try_convert_timestamp_strict(input: &[u8]) -> bool {
    match try_convert_timestamp_tz(input) {
        Some((has_offset, tz)) => (tz.is_empty() || tz.eq_ignore_ascii_case(b"utc")) && !has_offset,
        None => false,
    }
}

/// The `VARCHAR` to `TIMESTAMP WITH TIME ZONE` cast of the ICU extension: a timestamp with an offset, or
/// with a time zone ICU knows (case-insensitively, among `pg_timezone_names()`).
///
/// Not modelled: ICU's custom zone IDs (`UTC+3` reads as a zone, `GMT+3` does not), which are refused here.
fn try_cast_timestamp_tz(input: &[u8]) -> bool {
    match try_convert_timestamp_tz(input) {
        Some((true, _)) => true,
        Some((false, tz)) => tz.is_empty() || is_icu_time_zone(tz),
        None => false,
    }
}

/// Whether ICU knows the zone `name` (`ICUHelpers::GetTimeZone`, which falls back to a case-insensitive
/// search of its zone list).
fn is_icu_time_zone(name: &[u8]) -> bool {
    include_str!("icu_time_zones.txt")
        .lines()
        .any(|zone| zone.as_bytes().eq_ignore_ascii_case(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integers_are_strict() {
        for ok in [
            "0",
            "12",
            " 12",
            "12 ",
            "-007",
            "0x1F",
            "0b101",
            "0x1_0",
            "- ",
            "-9223372036854775808",
        ] {
            assert!(try_simple_integer_cast(ok.as_bytes()), "{ok}");
        }
        for bad in [
            "",
            "007",
            "+4",
            "1.5",
            "1e3",
            "1_000",
            "-",
            "0x",
            "9223372036854775808",
            "1 2",
        ] {
            assert!(!try_simple_integer_cast(bad.as_bytes()), "{bad}");
        }
    }

    #[test]
    fn doubles_are_strict() {
        for ok in [
            "1.5",
            "2.",
            ".5",
            "-0.0",
            "1e5",
            "1E+5",
            "inf",
            "-Infinity",
            "nan",
            " 1.5",
            "0.5",
        ] {
            assert!(try_double_cast(ok.as_bytes()), "{ok}");
        }
        for bad in ["", "+1", "01.5", "1_0", "1.5 ", ".", "1e", "infinit", "x"] {
            assert!(!try_double_cast(bad.as_bytes()), "{bad}");
        }
    }

    #[test]
    fn dates_and_timestamps() {
        let none = DateFormats::default();
        let date = |s: &str| can_you_cast_it(Some(s.as_bytes()), SqlType::Date, &none);
        assert!(date("2020-01-01"));
        assert!(date("2020-01-01  "));
        assert!(date("inf"));
        assert!(date("epoch"));
        assert!(!date("2-01-01"));
        assert!(!date("2020-02-30"));
        let ts = |s: &str| can_you_cast_it(Some(s.as_bytes()), SqlType::Timestamp, &none);
        assert!(ts("2020-01-01 10:00:00"));
        assert!(ts("2020-01-01"));
        assert!(ts("2020-01-01 10:00:00 UTC"));
        assert!(!ts("2020-01-01 10:00:00Z"));
        assert!(!ts("2020-01-01 10:00:00+02"));
        assert!(!ts("epoch"));
        let tz = |s: &str| can_you_cast_it(Some(s.as_bytes()), SqlType::TimestampTz, &none);
        assert!(tz("2020-01-01 10:00:00+02"));
        assert!(tz("2020-01-01 10:00:00 europe/paris"));
        assert!(!tz("2020-01-01 10:00:00 Mars/Base"));
    }
}
