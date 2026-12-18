//! Python `datetime.date` / `datetime.datetime` values, as PyYAML's
//! `SafeLoader` produces them.
//!
//! An unquoted YAML scalar such as `2024-01-01` or `2024-01-01 10:30:00Z`
//! resolves to the `!!timestamp` tag, which `yaml.safe_load` constructs as a
//! `datetime.date` / `datetime.datetime` (`SafeConstructor.construct_yaml_timestamp`).
//! Upstream then carries those objects through the transform untouched, and
//! what they look like afterwards depends on the writer: PyYAML emits them as
//! plain timestamps (`2024-01-01`, `2024-01-01 10:30:00+00:00`), the TSV/CSV
//! writers use `str()`, and `simplejson` refuses them (`TypeError: Object of type
//! date is not JSON serializable`). [`Value`](crate::value::Value) therefore
//! needs a value that is *not* a string but prints like one: [`Temporal`].
//!
//! Only what upstream can observe is modelled: construction from a YAML
//! timestamp, `str()` (= `isoformat(' ')` for a datetime, `isoformat()` for a
//! date) and equality.

use std::fmt;

use linkml_map_verified::temporal_calendar;
use linkml_map_verified::yaml_timestamp::{self, TzText};

/// A calendar date (`datetime.date`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Date {
    year: u16,
    month: u8,
    day: u8,
}

/// A date and time of day (`datetime.datetime`), naive or with a fixed UTC
/// offset (`datetime.timezone`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DateTime {
    date: Date,
    hour: u8,
    minute: u8,
    second: u8,
    microsecond: u32,
    /// Offset from UTC in minutes; `None` for a naive datetime.
    utc_offset_minutes: Option<i32>,
}

/// A value PyYAML builds from a `!!timestamp` scalar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Temporal {
    /// `datetime.date`.
    Date(Date),
    /// `datetime.datetime`.
    DateTime(DateTime),
}

impl Temporal {
    /// Python's `repr()`: `datetime.date(2024, 1, 1)`,
    /// `datetime.datetime(2024, 1, 1, 10, 0, tzinfo=datetime.timezone.utc)`.
    pub fn repr(&self) -> String {
        match self {
            Temporal::Date(d) => format!("datetime.date({}, {}, {})", d.year, d.month, d.day),
            Temporal::DateTime(dt) => {
                let d = dt.date;
                let mut out = format!(
                    "datetime.datetime({}, {}, {}, {}, {}",
                    d.year, d.month, d.day, dt.hour, dt.minute
                );
                // The seconds and microseconds are dropped while zero.
                if dt.second != 0 || dt.microsecond != 0 {
                    out.push_str(&format!(", {}", dt.second));
                }
                if dt.microsecond != 0 {
                    out.push_str(&format!(", {}", dt.microsecond));
                }
                match dt.utc_offset_minutes {
                    None => {}
                    Some(0) => out.push_str(", tzinfo=datetime.timezone.utc"),
                    Some(minutes) => out.push_str(&format!(
                        ", tzinfo=datetime.timezone({})",
                        timedelta_repr(minutes)
                    )),
                }
                out.push(')');
                out
            }
        }
    }

    /// The value as pydantic validates it for a `date` field: a date itself, the date of a
    /// datetime whose time is zero (whatever its offset), `None` for any other datetime.
    // gate:internal — spec loading, not part of the binding-consumed surface.
    pub fn midnight_date(&self) -> Option<Self> {
        match self {
            Temporal::Date(_) => Some(*self),
            Temporal::DateTime(dt) => ((dt.hour, dt.minute, dt.second, dt.microsecond)
                == (0, 0, 0, 0))
                .then_some(Temporal::Date(dt.date)),
        }
    }

    /// The Python class name (`type(v).__name__`), as it appears in upstream's
    /// error messages: `"date"` or `"datetime"`.
    pub fn type_name(&self) -> &'static str {
        match self {
            Temporal::Date(_) => "date",
            Temporal::DateTime(_) => "datetime",
        }
    }
}

impl Temporal {
    /// Python's ordering of two values (`a < b`): dates with dates, datetimes
    /// with datetimes of the same awareness; `None` is Python's `TypeError`
    /// (a date against a datetime, a naive against an aware datetime).
    pub fn py_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        match (self, other) {
            (Temporal::Date(a), Temporal::Date(b)) => Some(
                temporal_calendar::cmp_ymd(
                    (i32::from(a.year), a.month, a.day),
                    (i32::from(b.year), b.month, b.day),
                )
                .to_ordering(),
            ),
            (Temporal::DateTime(a), Temporal::DateTime(b))
                if a.utc_offset_minutes.is_some() == b.utc_offset_minutes.is_some() =>
            {
                Some(a.utc_microseconds().cmp(&b.utc_microseconds()))
            }
            _ => None,
        }
    }

    /// Python's `a == b`: dates by their fields; datetimes of the same
    /// awareness as `py_cmp` orders them, so two aware datetimes are equal when
    /// they are the same instant whatever their offsets
    /// (`2001-12-14 21:59:43-05:00 == 2001-12-15 02:59:43+00:00`); a date never
    /// equals a datetime, nor a naive datetime an aware one.
    // PARITY: CPython `datetime_richcompare` subtracts the `utcoffset()`s of two
    // aware datetimes before comparing; plain field equality said `False`.
    pub fn py_eq(&self, other: &Self) -> bool {
        self.py_cmp(other) == Some(std::cmp::Ordering::Equal)
    }

    /// A text two values share exactly when they are [`Temporal::py_eq`]
    /// (with the same [`Temporal::type_name`]): the dict-key / set-member
    /// identity CPython's `hash` and `==` give them. An aware datetime is keyed
    /// by its UTC instant, anything else by its `str()`.
    pub fn eq_key(&self) -> String {
        match self {
            Temporal::DateTime(dt) if dt.utc_offset_minutes.is_some() => {
                format!("utc {}", dt.utc_microseconds())
            }
            _ => self.to_string(),
        }
    }
}

impl Date {
    /// Days since 0001-01-01 (`date.toordinal() - 1`).
    fn ordinal_days(&self) -> i64 {
        temporal_calendar::ordinal_days(i32::from(self.year), self.month, self.day)
            .expect("Date invariant: valid Gregorian date")
    }
}

impl DateTime {
    /// Microseconds since 0001-01-01T00:00 UTC (the local time when naive).
    fn utc_microseconds(&self) -> i128 {
        let seconds = i128::from(self.date.ordinal_days()) * 86_400
            + i128::from(self.hour) * 3_600
            + i128::from(self.minute) * 60
            + i128::from(self.second)
            - i128::from(self.utc_offset_minutes.unwrap_or(0)) * 60;
        seconds * 1_000_000 + i128::from(self.microsecond)
    }
}

/// `repr(timedelta(minutes=minutes))`: `days` floors, `seconds` is the
/// non-negative remainder, and zero parts are left out.
fn timedelta_repr(minutes: i32) -> String {
    let total = i64::from(minutes) * 60;
    let (days, seconds) = (total.div_euclid(86_400), total.rem_euclid(86_400));
    let mut parts = Vec::new();
    if days != 0 {
        parts.push(format!("days={days}"));
    }
    if seconds != 0 {
        parts.push(format!("seconds={seconds}"));
    }
    if parts.is_empty() {
        parts.push("0".to_owned());
    }
    format!("datetime.timedelta({})", parts.join(", "))
}

impl Temporal {
    /// `SafeConstructor.construct_yaml_timestamp`: build the value from the
    /// scalar text, which must match the constructor's `timestamp_regexp`
    /// (the implicit resolver's pattern is a subset of it). Matching the text
    /// and converting its groups to integers is the verified kernel
    /// [`yaml_timestamp::scan_timestamp`]; the range checks are Python's
    /// `datetime.date`, `datetime.timezone` and `datetime.datetime`.
    ///
    /// Out-of-range fields (`2024-13-45`, hour 25, a UTC offset of a day or
    /// more) raise `ValueError` upstream, which `yaml.safe_load` lets through;
    /// they are an `Err` with Python's message here.
    pub fn from_yaml_timestamp(text: &str) -> Result<Self, String> {
        // PARITY: PyYAML 6.0.3 `construct_yaml_timestamp` matches the whole
        // pattern first, so text that does not match fails (`AttributeError` on
        // `None.groupdict()`) before any field is range-checked.
        let fields = yaml_timestamp::scan_timestamp(text.as_bytes())
            .ok_or_else(|| format!("timestamp does not match PyYAML's pattern: {text:?}"))?;
        let Some(time) = fields.time else {
            return Ok(Temporal::Date(checked_date(
                fields.year,
                fields.month,
                fields.day,
            )?));
        };
        // PARITY: the `timezone(delta)` argument is built before
        // `datetime.datetime(...)` is called, so an out-of-range offset is
        // reported ahead of an out-of-range date or time.
        let utc_offset_minutes = match time.tz {
            TzText::Naive => None,
            TzText::Utc => Some(0),
            TzText::OffsetMinutes(minutes) => {
                if !temporal_calendar::is_valid_tz_offset_minutes(minutes) {
                    // CPython's `new_timezone`: "... not %R." of the timedelta.
                    return Err(format!(
                        "offset must be a timedelta strictly between -timedelta(hours=24) \
                         and timedelta(hours=24), not {}.",
                        timedelta_repr(minutes)
                    ));
                }
                Some(minutes)
            }
        };
        // `datetime.datetime` checks the date, then the time.
        let date = checked_date(fields.year, fields.month, fields.day)?;
        let (hour, minute, second, microsecond) =
            (time.hour, time.minute, time.second, time.microsecond);
        if !temporal_calendar::is_valid_time(hour, minute, second, microsecond) {
            if hour > 23 {
                return Err("hour must be in 0..23".to_owned());
            }
            if minute > 59 {
                return Err("minute must be in 0..59".to_owned());
            }
            return Err("second must be in 0..59".to_owned());
        }
        Ok(Temporal::DateTime(DateTime {
            date,
            hour,
            minute,
            second,
            microsecond,
            utc_offset_minutes,
        }))
    }
}

/// `datetime.date(year, month, day)`'s range checks (`check_date_args`), in
/// its order and with its messages.
fn checked_date(year: u16, month: u8, day: u8) -> Result<Date, String> {
    if !temporal_calendar::is_valid_date(i32::from(year), month, day) {
        if year < 1 {
            return Err(format!("year {year} is out of range"));
        }
        if !(1..=12).contains(&month) {
            return Err("month must be in 1..12".to_owned());
        }
        return Err("day is out of range for month".to_owned());
    }
    Ok(Date { year, month, day })
}

impl fmt::Display for Date {
    /// `date.isoformat()` (= `str(date)`).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

impl fmt::Display for DateTime {
    /// `datetime.isoformat(' ')` (= `str(datetime)`): `YYYY-MM-DD HH:MM:SS`,
    /// `.ffffff` when the microsecond is non-zero, `+HH:MM` for an aware one.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} {:02}:{:02}:{:02}",
            self.date, self.hour, self.minute, self.second
        )?;
        if self.microsecond != 0 {
            write!(f, ".{:06}", self.microsecond)?;
        }
        if let Some(offset) = self.utc_offset_minutes {
            let sign = if offset < 0 { '-' } else { '+' };
            write!(f, "{sign}{:02}:{:02}", offset.abs() / 60, offset.abs() % 60)?;
        }
        Ok(())
    }
}

impl fmt::Display for Temporal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Temporal::Date(d) => d.fmt(f),
            Temporal::DateTime(dt) => dt.fmt(f),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn show(text: &str) -> String {
        Temporal::from_yaml_timestamp(text).unwrap().to_string()
    }

    // Expected strings from `str(yaml.safe_load(text))` under PyYAML 6.0.3.
    #[test]
    fn str_matches_python() {
        assert_eq!(show("2024-01-01"), "2024-01-01");
        assert_eq!(show("2024-1-5"), "2024-01-05");
        assert_eq!(show("2024-01-01T10:30:00Z"), "2024-01-01 10:30:00+00:00");
        assert_eq!(show("2024-01-01 1:02:03"), "2024-01-01 01:02:03");
        assert_eq!(
            show("2001-12-14t21:59:43.10-05:00"),
            "2001-12-14 21:59:43.100000-05:00"
        );
        assert_eq!(
            show("2024-01-01 10:00:00.1234567 +5"),
            "2024-01-01 10:00:00.123456+05:00"
        );
        assert_eq!(show("2024-01-01 10:00:00."), "2024-01-01 10:00:00");
    }

    #[test]
    fn repr_matches_python() {
        let r = |t: &str| Temporal::from_yaml_timestamp(t).unwrap().repr();
        assert_eq!(r("2024-01-01"), "datetime.date(2024, 1, 1)");
        assert_eq!(
            r("2024-01-01 10:00:00Z"),
            "datetime.datetime(2024, 1, 1, 10, 0, tzinfo=datetime.timezone.utc)"
        );
        assert_eq!(
            r("2024-01-01 10:00:05.25-05:00"),
            "datetime.datetime(2024, 1, 1, 10, 0, 5, 250000, \
             tzinfo=datetime.timezone(datetime.timedelta(days=-1, seconds=68400)))"
        );
        assert_eq!(
            r("2024-01-01 10:00:00"),
            "datetime.datetime(2024, 1, 1, 10, 0)"
        );
    }

    #[test]
    fn invalid_fields_are_errors() {
        for bad in [
            "2024-13-01",
            "2023-02-29",
            "0000-01-01",
            "2024-01-01 25:00:00",
            "2024-01-01 10:60:00",
            "2024-01-01 10:00:00+24:00",
        ] {
            assert!(Temporal::from_yaml_timestamp(bad).is_err(), "{bad}");
        }
        assert_eq!(show("2024-02-29"), "2024-02-29");
    }

    fn err(text: &str) -> String {
        Temporal::from_yaml_timestamp(text).unwrap_err()
    }

    const OFFSET_RANGE: &str =
        "offset must be a timedelta strictly between -timedelta(hours=24) and timedelta(hours=24)";

    // `timestamp_regexp` ends in `$`, which also matches before a final `\n`
    // (`yaml.safe_load('!!timestamp "2024-01-01\\n"')` is `date(2024, 1, 1)`).
    #[test]
    fn trailing_newline_matches_like_python_dollar() {
        assert_eq!(show("2024-01-01\n"), "2024-01-01");
        assert_eq!(show("2024-01-01 10:00:00\n"), "2024-01-01 10:00:00");
        assert_eq!(show("2024-01-01T10:00:00Z\n"), "2024-01-01 10:00:00+00:00");
        assert_eq!(show("2024-01-01 10:00:00.\n"), "2024-01-01 10:00:00");
        assert_eq!(
            show("2024-01-01 10:00:00 +05:00\n"),
            "2024-01-01 10:00:00+05:00"
        );
        let no_match = |t: &str| err(t).starts_with("timestamp does not match");
        assert!(no_match("2024-01-01\n\n"));
        assert!(no_match("2024-01-01\r"));
        assert!(no_match("2024-01-01 10:00:00 \n"));
        assert!(no_match("2024-01-01 10:00:00+05:\n"));
    }

    // Upstream matches the whole pattern before converting anything, builds the
    // `timezone` before calling `datetime(...)`, and `datetime(...)` checks the
    // date before the time. Expected messages from `str(exc)` under CPython 3.12.3.
    #[test]
    fn errors_come_in_upstream_order() {
        // No match wins over out-of-range fields (`AttributeError` upstream).
        for text in [
            "2024-13-01x",
            "0000-01-01 x",
            "2024-02-30T",
            "2024-13-45 25:00",
        ] {
            assert!(
                err(text).starts_with("timestamp does not match"),
                "{text}: {}",
                err(text)
            );
        }
        // The offset is checked before the date and the time.
        assert_eq!(
            err("2024-13-01 10:00:00+24:00"),
            format!("{OFFSET_RANGE}, not datetime.timedelta(days=1).")
        );
        assert_eq!(
            err("0000-01-01 25:00:00+24"),
            format!("{OFFSET_RANGE}, not datetime.timedelta(days=1).")
        );
        assert_eq!(
            err("2024-01-01 25:00:00-24:00"),
            format!("{OFFSET_RANGE}, not datetime.timedelta(days=-1).")
        );
        assert_eq!(
            err("2024-01-01 10:00:00-23:60"),
            format!("{OFFSET_RANGE}, not datetime.timedelta(days=-1).")
        );
        assert_eq!(
            err("2024-01-01 10:00:00+99:99"),
            format!("{OFFSET_RANGE}, not datetime.timedelta(days=4, seconds=16740).")
        );
        assert_eq!(
            err("9999-12-31 23:59:59.9999999-99:99"),
            format!("{OFFSET_RANGE}, not datetime.timedelta(days=-5, seconds=69660).")
        );
        // Then the date, then the time.
        assert_eq!(err("0000-13-40 10:00:00"), "year 0 is out of range");
        assert_eq!(err("2024-00-01"), "month must be in 1..12");
        assert_eq!(err("2024-01-00"), "day is out of range for month");
        assert_eq!(err("2024-02-30 25:00:00"), "day is out of range for month");
        assert_eq!(err("2024-01-01 25:61:00"), "hour must be in 0..23");
        assert_eq!(err("2024-01-01 10:60:60"), "minute must be in 0..59");
        assert_eq!(err("2024-01-01 10:00:60"), "second must be in 0..59");
        // In range: `+5:99` is `timedelta(hours=5, minutes=99)`.
        assert_eq!(
            show("2024-01-01 10:00:00+5:99"),
            "2024-01-01 10:00:00+06:39"
        );
        assert_eq!(
            show("2024-01-01 10:00:00+23:59"),
            "2024-01-01 10:00:00+23:59"
        );
        assert_eq!(
            show("2024-01-01 10:00:00-00:00"),
            "2024-01-01 10:00:00+00:00"
        );
    }
}
