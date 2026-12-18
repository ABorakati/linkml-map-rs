//! `datetime.datetime.fromisoformat(s).isoformat()` of CPython 3.12's C implementation
//! (`Modules/_datetimemodule.c`: `datetime_fromisoformat`, `parse_isoformat_date`,
//! `parse_isoformat_time`, `parse_hh_mm_ss_ff`), which `XSDDateTime` (`utils/metamodelcore.py`
//! L296-340) both validates and normalises a value with.
//!
//! The C code reads the UTF-8 bytes of the string through a NUL-terminated buffer: a
//! position past the end reads as `\0`.

/// The byte at `i`, `\0` past the end.
fn at(b: &[u8], i: usize) -> u8 {
    b.get(i).copied().unwrap_or(0)
}

/// `parse_digits(p, &var, n)`: exactly `n` ASCII digits.
fn digits(b: &[u8], p: usize, n: usize) -> Option<(usize, u32)> {
    let mut v = 0u32;
    for i in 0..n {
        let c = at(b, p + i);
        if !c.is_ascii_digit() {
            return None;
        }
        v = v * 10 + u32::from(c - b'0');
    }
    Some((p + n, v))
}

/// `_find_isoformat_datetime_separator`.
fn separator(b: &[u8]) -> usize {
    let len = b.len();
    if len == 7 {
        return 7;
    }
    if at(b, 4) == b'-' {
        if at(b, 5) == b'W' {
            if len > 8 && at(b, 8) == b'-' {
                if len == 9 {
                    // "Invalid ISO string": the date parse then fails.
                    return 9;
                }
                if len > 10 && at(b, 10).is_ascii_digit() {
                    return 8;
                }
                return 10;
            }
            return 8;
        }
        return 10;
    }
    if at(b, 4) == b'W' {
        let mut idx = 7;
        while idx < len && at(b, idx).is_ascii_digit() {
            idx += 1;
        }
        if idx < 9 {
            return idx;
        }
        return if idx % 2 == 0 { 7 } else { 8 };
    }
    8
}

fn is_leap(y: u32) -> bool {
    y.is_multiple_of(4) && (!y.is_multiple_of(100) || y.is_multiple_of(400))
}

fn days_in_month(y: u32, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if is_leap(y) => 29,
        _ => 28,
    }
}

/// Days before `y`-01-01 since 0001-01-01 (`days_before_year`) plus one.
fn ymd_to_ord(y: u32, m: u32, d: u32) -> i64 {
    let y1 = i64::from(y) - 1;
    let before_year = y1 * 365 + y1 / 4 - y1 / 100 + y1 / 400;
    let before_month: u32 = (1..m).map(|mm| days_in_month(y, mm)).sum();
    before_year + i64::from(before_month) + i64::from(d)
}

fn ord_to_ymd(ord: i64) -> Option<(u32, u32, u32)> {
    if ord < 1 {
        return None;
    }
    let mut y = 1u32;
    // Coarse step, then exact.
    let mut n = ord - 1;
    let n400 = n / 146_097;
    n %= 146_097;
    y += (n400 * 400) as u32;
    let n100 = n / 36_524;
    n %= 36_524;
    let n4 = n / 1461;
    n %= 1461;
    let n1 = n / 365;
    n %= 365;
    y += (n100 * 100 + n4 * 4 + n1) as u32;
    if n1 == 4 || n100 == 4 {
        return Some((y - 1, 12, 31));
    }
    let mut day = n as u32 + 1;
    let mut m = 1;
    while day > days_in_month(y, m) {
        day -= days_in_month(y, m);
        m += 1;
    }
    Some((y, m, day))
}

/// `iso_to_ymd`.
fn iso_to_ymd(year: u32, week: u32, day: u32) -> Option<(u32, u32, u32)> {
    if !(1..=9999).contains(&year) {
        return None;
    }
    if !(1..53).contains(&week) {
        let first_weekday = ymd_to_ord(year, 1, 1) % 7;
        if !(week == 53 && (first_weekday == 4 || (first_weekday == 3 && is_leap(year)))) {
            return None;
        }
    }
    if !(1..8).contains(&day) {
        return None;
    }
    // `iso_week1_monday`
    let first_day = ymd_to_ord(year, 1, 1);
    let first_weekday = (first_day + 6) % 7;
    let mut week1_monday = first_day - first_weekday;
    if first_weekday > 3 {
        week1_monday += 7;
    }
    ord_to_ymd(week1_monday + i64::from(week - 1) * 7 + i64::from(day - 1))
}

/// `parse_isoformat_date`: `(year, month, day)`, not yet range-checked.
fn parse_date(b: &[u8]) -> Option<(u32, u32, u32)> {
    let (mut p, year) = digits(b, 0, 4)?;
    let sep = at(b, p) == b'-';
    if sep {
        p += 1;
    }
    if at(b, p) == b'W' {
        let (q, week) = digits(b, p + 1, 2)?;
        p = q;
        let day = if p < b.len() {
            if sep {
                if at(b, p) != b'-' {
                    return None;
                }
                p += 1;
            }
            digits(b, p, 1)?.1
        } else {
            1
        };
        return iso_to_ymd(year, week, day);
    }
    let (q, month) = digits(b, p, 2)?;
    p = q;
    if sep {
        if at(b, p) != b'-' {
            return None;
        }
        p += 1;
    }
    let (_, day) = digits(b, p, 2)?;
    Some((year, month, day))
}

/// `parse_hh_mm_ss_ff(tstr, tstr_end)`: `(hour, minute, second, microsecond)` and whether
/// something follows (its `1`), or `None` for an error.
fn parse_hh_mm_ss_ff(b: &[u8], start: usize, end: usize) -> Option<([u32; 4], bool)> {
    let mut vals = [0u32; 4];
    let mut p = start;
    let mut has_sep = true;
    for i in 0..3 {
        let (q, v) = digits(b, p, 2)?;
        vals[i] = v;
        let c = at(b, q);
        p = q + 1;
        if i == 0 {
            has_sep = c == b':';
        }
        if p >= end {
            return Some((vals, c != 0));
        }
        if has_sep && c == b':' {
            continue;
        }
        if c == b'.' || c == b',' {
            break;
        }
        if has_sep {
            return None;
        }
        p -= 1;
    }
    let to_parse = end.saturating_sub(p).min(6);
    if to_parse == 0 {
        return None;
    }
    let (mut q, us) = digits(b, p, to_parse)?;
    const CORRECTION: [u32; 5] = [100_000, 10_000, 1000, 100, 10];
    vals[3] = if to_parse < 6 {
        us * CORRECTION[to_parse - 1]
    } else {
        us
    };
    while at(b, q).is_ascii_digit() {
        q += 1;
    }
    Some((vals, at(b, q) != 0))
}

/// The time zone of `parse_isoformat_time`: `None` for none, else the offset in microseconds.
type Tz = Option<i64>;

/// `parse_isoformat_time`.
fn parse_time(b: &[u8], start: usize) -> Option<([u32; 4], Tz)> {
    let end = b.len();
    let mut tz_pos = start;
    loop {
        let c = at(b, tz_pos);
        if c == b'Z' || c == b'+' || c == b'-' {
            break;
        }
        tz_pos += 1;
        if tz_pos >= end {
            break;
        }
    }
    let (vals, more) = parse_hh_mm_ss_ff(b, start, tz_pos)?;
    if tz_pos >= end {
        return if more { None } else { Some((vals, None)) };
    }
    if at(b, tz_pos) == b'Z' {
        return if at(b, tz_pos + 1) != 0 {
            None
        } else {
            Some((vals, Some(0)))
        };
    }
    let sign: i64 = if at(b, tz_pos) == b'-' { -1 } else { 1 };
    let (tz, more) = parse_hh_mm_ss_ff(b, tz_pos + 1, end)?;
    if more {
        return None;
    }
    let seconds = i64::from(tz[0]) * 3600 + i64::from(tz[1]) * 60 + i64::from(tz[2]);
    Some((vals, Some(sign * (seconds * 1_000_000 + i64::from(tz[3])))))
}

/// `datetime.fromisoformat(s).isoformat()`, or `None` where `fromisoformat` raises
/// `ValueError`.
pub(crate) fn fromisoformat_isoformat(s: &str) -> Option<String> {
    let b = s.as_bytes();
    if s.chars().count() < 7 {
        return None;
    }
    let sep = separator(b);
    let (year, month, day) = parse_date(&b[..sep.min(b.len())])?;
    let (time, tz) = if b.len() > sep {
        parse_time(b, sep + 1)?
    } else {
        ([0; 4], None)
    };
    // `new_datetime_ex2`'s range checks.
    if !(1..=9999).contains(&year)
        || !(1..=12).contains(&month)
        || day < 1
        || day > days_in_month(year, month)
        || time[0] > 23
        || time[1] > 59
        || time[2] > 59
    {
        return None;
    }
    let mut out = format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
        time[0], time[1], time[2]
    );
    if time[3] != 0 {
        out.push_str(&format!(".{:06}", time[3]));
    }
    if let Some(offset) = tz {
        // `new_timezone`: strictly within a day.
        if offset.abs() >= 86_400_000_000 {
            return None;
        }
        out.push_str(&utcoffset(offset));
    }
    Some(out)
}

/// `isoformat`'s `+HH:MM[:SS[.ffffff]]` of an offset in microseconds.
fn utcoffset(offset: i64) -> String {
    let sign = if offset < 0 { '-' } else { '+' };
    let us = offset.abs();
    let (secs, micro) = (us / 1_000_000, us % 1_000_000);
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    let mut out = format!("{sign}{h:02}:{m:02}");
    if s != 0 || micro != 0 {
        out.push_str(&format!(":{s:02}"));
        if micro != 0 {
            out.push_str(&format!(".{micro:06}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::fromisoformat_isoformat as f;

    /// Expected values from CPython 3.12's `datetime.fromisoformat(s).isoformat()`.
    #[test]
    fn parses_as_cpython() {
        for (s, want) in [
            ("2020-01-01", Some("2020-01-01T00:00:00")),
            ("20200101", Some("2020-01-01T00:00:00")),
            ("2020-01-01T12:34", Some("2020-01-01T12:34:00")),
            ("2020-01-01 12:34:56.5", Some("2020-01-01T12:34:56.500000")),
            ("2020-01-01X1234", Some("2020-01-01T12:34:00")),
            ("2020-01-01T12:34:56Z", Some("2020-01-01T12:34:56+00:00")),
            ("2020-01-01T12+0530", Some("2020-01-01T12:00:00+05:30")),
            ("2020-W01-1", Some("2019-12-30T00:00:00")),
            ("2020W011", Some("2019-12-30T00:00:00")),
            ("2020-13-01", None),
            ("2020-02-30", None),
            ("2020-01-01T25:00", None),
            ("2020-01", None),
            ("20-01-01", None),
            ("2020-01-01T", None),
            ("2020-01-01T12:3", None),
            ("2020-01-01T12:34:56.", None),
        ] {
            assert_eq!(f(s).as_deref(), want, "{s:?}");
        }
    }
}
