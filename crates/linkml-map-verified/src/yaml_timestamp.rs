//! Verified scanner for the text of a YAML `!!timestamp` scalar, for
//! `linkml-map-core::temporal`.
//!
//! Upstream never calls `datetime.fromisoformat` or `strptime`: a date or
//! datetime only reaches a transform through `yaml.safe_load`, whose
//! `SafeConstructor.construct_yaml_timestamp` (PyYAML 6.0.x,
//! `yaml/constructor.py`) matches the scalar against `timestamp_regexp` and
//! builds the value from the named groups:
//!
//! ```text
//! ^(?P<year>[0-9][0-9][0-9][0-9])
//!  -(?P<month>[0-9][0-9]?)
//!  -(?P<day>[0-9][0-9]?)
//!  (?:(?:[Tt]|[ \t]+)
//!  (?P<hour>[0-9][0-9]?)
//!  :(?P<minute>[0-9][0-9])
//!  :(?P<second>[0-9][0-9])
//!  (?:\.(?P<fraction>[0-9]*))?
//!  (?:[ \t]*(?P<tz>Z|(?P<tz_sign>[-+])(?P<tz_hour>[0-9][0-9]?)
//!  (?::(?P<tz_minute>[0-9][0-9]))?))?)?$
//! ```
//!
//! [`scan_timestamp`] returns exactly the integers `construct_yaml_timestamp`
//! computes from those groups before it calls `datetime.date`,
//! `datetime.timezone` and `datetime.datetime` (whose range checks live in
//! [`crate::temporal_calendar`] and in core):
//!
//! * `year`, `month`, `day`, `hour`, `minute`, `second`: `int(group)`;
//! * the microsecond: `fraction[:6]` right-padded with `0` to six digits, then
//!   `int()`, and `0` when the group is absent or empty (so 7 or more digits are
//!   accepted and truncated, not rounded);
//! * the offset: `timedelta(hours=int(tz_hour), minutes=int(tz_minute or 0))`,
//!   negated for `-`, in minutes; `Z` is `timezone.utc`; no `tz` group is naive.
//!
//! The grammar has no week dates, ordinal dates, basic (separator-free) format,
//! `,` decimal mark, lower-case `z` or seconds in the offset: all of those fail
//! to match. Python's `$` (without `re.MULTILINE`) also matches just before a
//! final `\n`, so one trailing newline is accepted.
//!
//! The specification below is that regular expression transcribed group by
//! group over the match's group spans (`match.span(name)`); the kernel is a
//! deterministic left-to-right scanner. It is proved to accept exactly the
//! strings with a match, to return the fields every match assigns (the grammar
//! is unambiguous, so there is only one), and, as all slice indexing is checked
//! by Verus, never to read out of bounds. The regular expression runs over a
//! `str` and the kernel over its UTF-8 bytes: every byte the pattern can match
//! is ASCII and no byte of a multi-byte UTF-8 sequence is, so a match uses the
//! same positions in both.

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// The `tz` group of a timestamp, as `construct_yaml_timestamp` turns it into
/// a `tzinfo`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TzText {
    /// No `tz` group: a naive datetime (`tzinfo=None`).
    Naive,
    /// `Z`: `datetime.timezone.utc`.
    Utc,
    /// `tz_sign tz_hour [: tz_minute]`: `±timedelta(hours=tz_hour,
    /// minutes=tz_minute)`, in minutes (not yet range-checked).
    OffsetMinutes(i32),
}

/// The time-of-day groups of a timestamp, converted as
/// `construct_yaml_timestamp` converts them (not yet range-checked).
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeText {
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub microsecond: u32,
    pub tz: TzText,
}

/// The fields of a timestamp scalar, converted as `construct_yaml_timestamp`
/// converts them (not yet range-checked). `time` is `None` for a date.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimestampText {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub time: Option<TimeText>,
}

crate::verus_only! {
    /// A group's span in the text (`match.span(name)`), as byte positions.
    pub struct Span {
        pub start: int,
        pub end: int,
    }

    /// `(?P<tz_sign>[-+])(?P<tz_hour>[0-9][0-9]?)(?::(?P<tz_minute>[0-9][0-9]))?`
    pub struct SignedTzGroups {
        pub tz_sign: Span,
        pub tz_hour: Span,
        pub tz_minute: Option<Span>,
    }

    /// `(?P<tz>Z|<signed>)`; `signed` is `None` for `Z`.
    pub struct TzGroups {
        pub tz: Span,
        pub signed: Option<SignedTzGroups>,
    }

    /// The groups of the optional time part.
    pub struct TimeGroups {
        pub hour: Span,
        pub minute: Span,
        pub second: Span,
        pub fraction: Option<Span>,
        pub tz: Option<TzGroups>,
    }

    /// The groups of a whole match; `time` is `None` when the optional time
    /// part did not participate (`values['hour']` is `None`).
    pub struct TimestampGroups {
        pub year: Span,
        pub month: Span,
        pub day: Span,
        pub time: Option<TimeGroups>,
    }

    /// `[0-9]`.
    pub open spec fn is_ascii_digit(b: u8) -> bool {
        48 <= b && b <= 57
    }

    /// `[ \t]`.
    pub open spec fn is_blank(b: u8) -> bool {
        b == 32 || b == 9
    }

    /// The text has byte `b` at position `i`.
    pub open spec fn byte_is(s: Seq<u8>, i: int, b: u8) -> bool {
        0 <= i < s.len() && s[i] == b
    }

    /// The span lies in the text and holds only `[0-9]`.
    pub open spec fn digits_in(s: Seq<u8>, sp: Span) -> bool {
        0 <= sp.start <= sp.end <= s.len()
            && forall|i: int| sp.start <= i < sp.end ==> is_ascii_digit(#[trigger] s[i])
    }

    /// The span is `lo` to `hi` characters wide (`[0-9]` is one, `[0-9][0-9]?`
    /// one or two, `[0-9][0-9]` two).
    pub open spec fn width_in(sp: Span, lo: int, hi: int) -> bool {
        lo <= sp.end - sp.start <= hi
    }

    /// `s[a..b]` lies in the text and holds only `[ \t]`.
    pub open spec fn blanks_in(s: Seq<u8>, a: int, b: int) -> bool {
        0 <= a <= b <= s.len() && forall|i: int| a <= i < b ==> is_blank(#[trigger] s[i])
    }

    /// `$` without `re.MULTILINE`: the end of the text, or just before a final
    /// `\n`.
    pub open spec fn dollar(s: Seq<u8>, p: int) -> bool {
        p == s.len() || (p + 1 == s.len() && s[p] == 10)
    }

    /// `(?P<tz>Z|(?P<tz_sign>[-+])(?P<tz_hour>[0-9][0-9]?)(?::(?P<tz_minute>[0-9][0-9]))?)`
    pub open spec fn tz_group_matches(s: Seq<u8>, z: TzGroups) -> bool {
        match z.signed {
            None => byte_is(s, z.tz.start, 90) && z.tz.end == z.tz.start + 1,
            Some(g) => {
                &&& g.tz_sign == (Span { start: z.tz.start, end: z.tz.start + 1 })
                &&& (byte_is(s, z.tz.start, 45) || byte_is(s, z.tz.start, 43))
                &&& g.tz_hour.start == g.tz_sign.end
                &&& width_in(g.tz_hour, 1, 2)
                &&& digits_in(s, g.tz_hour)
                &&& match g.tz_minute {
                    None => z.tz.end == g.tz_hour.end,
                    Some(m) => {
                        &&& byte_is(s, g.tz_hour.end, 58)
                        &&& m.start == g.tz_hour.end + 1
                        &&& width_in(m, 2, 2)
                        &&& digits_in(s, m)
                        &&& z.tz.end == m.end
                    },
                }
            },
        }
    }

    /// `(?:[ \t]*(?P<tz>...))?$` from position `p`.
    pub open spec fn tz_tail_matches(s: Seq<u8>, p: int, tz: Option<TzGroups>) -> bool {
        match tz {
            None => dollar(s, p),
            Some(z) => blanks_in(s, p, z.tz.start) && tz_group_matches(s, z) && dollar(s, z.tz.end),
        }
    }

    /// `(?:\.(?P<fraction>[0-9]*))?(?:[ \t]*(?P<tz>...))?$` from position `p`.
    pub open spec fn fraction_tail_matches(
        s: Seq<u8>,
        p: int,
        fraction: Option<Span>,
        tz: Option<TzGroups>,
    ) -> bool {
        match fraction {
            None => tz_tail_matches(s, p, tz),
            Some(f) => {
                &&& byte_is(s, p, 46)
                &&& f.start == p + 1
                &&& digits_in(s, f)
                &&& tz_tail_matches(s, f.end, tz)
            },
        }
    }

    /// `(?:[Tt]|[ \t]+)` over `s[a..b]`.
    pub open spec fn separator(s: Seq<u8>, a: int, b: int) -> bool {
        (b == a + 1 && (byte_is(s, a, 84) || byte_is(s, a, 116))) || (a < b && blanks_in(s, a, b))
    }

    /// `(?:(?:[Tt]|[ \t]+)(?P<hour>[0-9][0-9]?):(?P<minute>[0-9][0-9]):(?P<second>[0-9][0-9])
    /// <fraction> <tz>)?$` from position `p`.
    pub open spec fn time_tail_matches(s: Seq<u8>, p: int, time: Option<TimeGroups>) -> bool {
        match time {
            None => dollar(s, p),
            Some(t) => {
                &&& separator(s, p, t.hour.start)
                &&& width_in(t.hour, 1, 2)
                &&& digits_in(s, t.hour)
                &&& byte_is(s, t.hour.end, 58)
                &&& t.minute.start == t.hour.end + 1
                &&& width_in(t.minute, 2, 2)
                &&& digits_in(s, t.minute)
                &&& byte_is(s, t.minute.end, 58)
                &&& t.second.start == t.minute.end + 1
                &&& width_in(t.second, 2, 2)
                &&& digits_in(s, t.second)
                &&& fraction_tail_matches(s, t.second.end, t.fraction, t.tz)
            },
        }
    }

    /// `timestamp_regexp.match(text)` succeeds with group spans `g`.
    pub open spec fn timestamp_matches(s: Seq<u8>, g: TimestampGroups) -> bool {
        &&& g.year == (Span { start: 0, end: 4 })
        &&& digits_in(s, g.year)
        &&& byte_is(s, 4, 45)
        &&& g.month.start == 5
        &&& width_in(g.month, 1, 2)
        &&& digits_in(s, g.month)
        &&& byte_is(s, g.month.end, 45)
        &&& g.day.start == g.month.end + 1
        &&& width_in(g.day, 1, 2)
        &&& digits_in(s, g.day)
        &&& time_tail_matches(s, g.day.end, g.time)
    }

    /// `int(s[a:b])` for a run of ASCII digits.
    pub open spec fn digits_value(s: Seq<u8>, a: int, b: int) -> int
        decreases b - a,
    {
        if b <= a {
            0
        } else {
            digits_value(s, a, b - 1) * 10 + (s[b - 1] as int - 48)
        }
    }

    /// `int(values[name])` for a group's span.
    pub open spec fn int_of(s: Seq<u8>, sp: Span) -> int {
        digits_value(s, sp.start, sp.end)
    }

    /// `10 ** n`.
    pub open spec fn pow10(n: nat) -> nat
        decreases n,
    {
        if n == 0 {
            1
        } else {
            10 * pow10((n - 1) as nat)
        }
    }

    /// The microsecond `construct_yaml_timestamp` builds: `fraction[:6]`,
    /// right-padded with `'0'` to six digits (each pad multiplies by ten), then
    /// `int()`; `0` when `values['fraction']` is `None` or empty.
    pub open spec fn microsecond_of(s: Seq<u8>, fraction: Option<Span>) -> int {
        match fraction {
            None => 0,
            Some(f) => {
                let k: int = if f.end - f.start < 6 { f.end - f.start } else { 6 };
                digits_value(s, f.start, f.start + k) * pow10((6 - k) as nat)
            },
        }
    }

    /// The `tzinfo` `construct_yaml_timestamp` builds: `tz_sign` set gives
    /// `timezone(±timedelta(hours=tz_hour, minutes=tz_minute or 0))`, else a
    /// `tz` group gives `timezone.utc`, else `None`.
    pub open spec fn tz_assigns(s: Seq<u8>, tz: Option<TzGroups>, r: TzText) -> bool {
        match tz {
            None => r == TzText::Naive,
            Some(z) => match z.signed {
                None => r == TzText::Utc,
                Some(g) => {
                    let minutes: int = match g.tz_minute {
                        None => 0,
                        Some(m) => int_of(s, m),
                    };
                    let delta: int = 60 * int_of(s, g.tz_hour) + minutes;
                    match r {
                        TzText::OffsetMinutes(o) => o as int == if byte_is(s, g.tz_sign.start, 45) {
                            -delta
                        } else {
                            delta
                        },
                        _ => false,
                    }
                },
            },
        }
    }

    /// The time fields `construct_yaml_timestamp` builds from the time groups.
    pub open spec fn time_assigns(
        s: Seq<u8>,
        time: Option<TimeGroups>,
        r: Option<TimeText>,
    ) -> bool {
        match time {
            None => r is None,
            Some(t) => match r {
                None => false,
                Some(rt) => {
                    &&& rt.hour as int == int_of(s, t.hour)
                    &&& rt.minute as int == int_of(s, t.minute)
                    &&& rt.second as int == int_of(s, t.second)
                    &&& rt.microsecond as int == microsecond_of(s, t.fraction)
                    &&& tz_assigns(s, t.tz, rt.tz)
                },
            },
        }
    }

    /// The fields `construct_yaml_timestamp` builds from a match's groups.
    pub open spec fn assigns(s: Seq<u8>, g: TimestampGroups, r: TimestampText) -> bool {
        &&& r.year as int == int_of(s, g.year)
        &&& r.month as int == int_of(s, g.month)
        &&& r.day as int == int_of(s, g.day)
        &&& time_assigns(s, g.time, r.time)
    }

    /// A greedy run of digits from `start` ending at `ge`: it stopped at `max`
    /// digits, at the end of the text or at a non-digit.
    pub open spec fn greedy_digits(s: Seq<u8>, start: int, ge: int, max: int) -> bool {
        &&& digits_in(s, Span { start, end: ge })
        &&& ge - start <= max
        &&& (ge - start == max || ge == s.len() || !is_ascii_digit(s[ge]))
    }

    /// Position `p` is the end of the text or holds a non-digit.
    pub open spec fn ends_digits(s: Seq<u8>, p: int) -> bool {
        p == s.len() || (0 <= p < s.len() && !is_ascii_digit(s[p]))
    }

    /// A greedy run of blanks from `start` ending at `ge`.
    pub open spec fn greedy_blanks(s: Seq<u8>, start: int, ge: int) -> bool {
        blanks_in(s, start, ge) && (ge == s.len() || !is_blank(s[ge]))
    }

    /// `10 ** n` for the exponents the kernel uses.
    pub proof fn lemma_pow10_table()
        ensures
            pow10(0) == 1,
            pow10(1) == 10,
            pow10(2) == 100,
            pow10(3) == 1000,
            pow10(4) == 10000,
            pow10(5) == 100000,
            pow10(6) == 1000000,
    {
        reveal_with_fuel(pow10, 7);
    }

    /// `10 ** k * 10 ** (6 - k) == 10 ** 6` and `10 ** k <= 10 ** 6` for `k <= 6`.
    pub proof fn lemma_pow10_split(k: int)
        requires
            0 <= k <= 6,
        ensures
            pow10(k as nat) * pow10((6 - k) as nat) == 1000000,
            pow10(k as nat) <= 1000000,
            k <= 5 ==> pow10(k as nat) <= 100000,
    {
        lemma_pow10_table();
        let (a, b) = (k as nat, (6 - k) as nat);
        if k == 0 {
            assert(a == 0 && b == 6);
            assert(pow10(a) == 1 && pow10(b) == 1000000);
            assert(pow10(a) * pow10(b) == 1nat * 1000000nat);
        } else if k == 1 {
            assert(a == 1 && b == 5);
            assert(pow10(a) == 10 && pow10(b) == 100000);
            assert(pow10(a) * pow10(b) == 10nat * 100000nat);
        } else if k == 2 {
            assert(a == 2 && b == 4);
            assert(pow10(a) == 100 && pow10(b) == 10000);
            assert(pow10(a) * pow10(b) == 100nat * 10000nat);
        } else if k == 3 {
            assert(a == 3 && b == 3);
            assert(pow10(a) == 1000 && pow10(b) == 1000);
            assert(pow10(a) * pow10(b) == 1000nat * 1000nat);
        } else if k == 4 {
            assert(a == 4 && b == 2);
            assert(pow10(a) == 10000 && pow10(b) == 100);
            assert(pow10(a) * pow10(b) == 10000nat * 100nat);
        } else if k == 5 {
            assert(a == 5 && b == 1);
            assert(pow10(a) == 100000 && pow10(b) == 10);
            assert(pow10(a) * pow10(b) == 100000nat * 10nat);
        } else {
            assert(a == 6 && b == 0);
            assert(pow10(a) == 1000000 && pow10(b) == 1);
            assert(pow10(a) * pow10(b) == 1000000nat * 1nat);
        }
    }

    /// Any digit run starting where a greedy run starts, no longer than its
    /// limit and followed by a non-digit (or the end), ends where the greedy
    /// run ends.
    pub proof fn lemma_digit_run_end(s: Seq<u8>, start: int, ge: int, max: int, sp: Span)
        requires
            greedy_digits(s, start, ge, max),
            sp.start == start,
            sp.end - start <= max,
            digits_in(s, sp),
            ends_digits(s, sp.end),
        ensures
            sp.end == ge,
    {
        if sp.end < ge {
            assert(is_ascii_digit(s[sp.end]));
        } else if sp.end > ge {
            assert(is_ascii_digit(s[ge]));
        }
    }

    /// Any blank run starting where a greedy one starts and followed by a
    /// non-blank ends where the greedy run ends.
    pub proof fn lemma_blank_run_end(s: Seq<u8>, start: int, ge: int, oe: int)
        requires
            greedy_blanks(s, start, ge),
            blanks_in(s, start, oe),
            0 <= oe < s.len(),
            !is_blank(s[oe]),
        ensures
            oe == ge,
    {
        if oe < ge {
            assert(is_blank(s[oe]));
        } else if oe > ge {
            assert(is_blank(s[ge]));
        }
    }

    /// A `tz` group starts with `Z`, `-` or `+`.
    pub proof fn lemma_tz_group_first(s: Seq<u8>, z: TzGroups)
        requires
            tz_group_matches(s, z),
        ensures
            0 <= z.tz.start < s.len(),
            s[z.tz.start] == 90 || s[z.tz.start] == 45 || s[z.tz.start] == 43,
            z.tz.start < z.tz.end <= s.len(),
    {
    }

    /// What may follow a digit run when the `tz` tail starts at `p`.
    pub proof fn lemma_tz_tail_first(s: Seq<u8>, p: int, tz: Option<TzGroups>)
        requires
            0 <= p,
            tz_tail_matches(s, p, tz),
        ensures
            p == s.len() || (p < s.len() && (s[p] == 10 || is_blank(s[p]) || s[p] == 90
                || s[p] == 45 || s[p] == 43)),
            ends_digits(s, p),
    {
        if let Some(z) = tz {
            lemma_tz_group_first(s, z);
            if p < z.tz.start {
                assert(is_blank(s[p]));
            }
        }
    }

    /// What may follow the seconds when the fraction tail starts at `p`.
    pub proof fn lemma_fraction_tail_first(
        s: Seq<u8>,
        p: int,
        fraction: Option<Span>,
        tz: Option<TzGroups>,
    )
        requires
            0 <= p,
            fraction_tail_matches(s, p, fraction, tz),
        ensures
            ends_digits(s, p),
    {
        if fraction is None {
            lemma_tz_tail_first(s, p, tz);
        }
    }

    /// What may follow the day when the time tail starts at `p`.
    pub proof fn lemma_time_tail_first(s: Seq<u8>, p: int, time: Option<TimeGroups>)
        requires
            0 <= p,
            time_tail_matches(s, p, time),
        ensures
            ends_digits(s, p),
            p == s.len() || (p < s.len() && (s[p] == 10 || s[p] == 84 || s[p] == 116
                || is_blank(s[p]))),
    {
        if let Some(t) = time {
            if !(t.hour.start == p + 1 && (byte_is(s, p, 84) || byte_is(s, p, 116))) {
                assert(is_blank(s[p]));
            }
        }
    }
}

/// `[0-9]`.
#[cfg_attr(verus_keep_ghost, verus_spec(r =>
    ensures
        r == is_ascii_digit(b),
))]
// `u8::is_ascii_digit` has no Verus specification (giving it one would need
// `assume_specification`), so the range is spelt out.
#[allow(clippy::manual_is_ascii_check)]
fn is_digit(b: u8) -> bool {
    (b'0'..=b'9').contains(&b)
}

/// `[ \t]`.
#[cfg_attr(verus_keep_ghost, verus_spec(r =>
    ensures
        r == is_blank(b),
))]
fn is_blank_byte(b: u8) -> bool {
    b == b' ' || b == b'\t'
}

/// `$`: position `p` is the end of the text or just before a final `\n`.
#[cfg_attr(verus_keep_ghost, verus_spec(r =>
    requires
        p <= s@.len(),
    ensures
        r == dollar(s@, p as int),
))]
fn at_dollar(s: &[u8], p: usize) -> bool {
    p == s.len() || (p + 1 == s.len() && s[p] == b'\n')
}

/// The end of the longest run of at most `max` digits from `start`.
#[cfg_attr(verus_keep_ghost, verus_spec(end =>
    requires
        start <= s@.len(),
    ensures
        start <= end <= s@.len(),
        greedy_digits(s@, start as int, end as int, max as int),
))]
fn digit_run(s: &[u8], start: usize, max: usize) -> usize {
    let mut end = start;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            start <= end <= s@.len(),
            end - start <= max,
            digits_in(s@, Span { start: start as int, end: end as int }),
        decreases s@.len() - end,
    ))]
    while end < s.len() && end - start < max && is_digit(s[end]) {
        end += 1;
    }
    end
}

/// The end of the run of blanks from `start`.
#[cfg_attr(verus_keep_ghost, verus_spec(end =>
    requires
        start <= s@.len(),
    ensures
        start <= end <= s@.len(),
        greedy_blanks(s@, start as int, end as int),
))]
fn blank_run(s: &[u8], start: usize) -> usize {
    let mut end = start;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            start <= end <= s@.len(),
            blanks_in(s@, start as int, end as int),
        decreases s@.len() - end,
    ))]
    while end < s.len() && is_blank_byte(s[end]) {
        end += 1;
    }
    end
}

/// `int(s[start:end])` for a run of at most six digits.
#[cfg_attr(verus_keep_ghost, verus_spec(v =>
    requires
        start <= end <= s@.len(),
        end - start <= 6,
        digits_in(s@, Span { start: start as int, end: end as int }),
    ensures
        v as int == digits_value(s@, start as int, end as int),
        (v as int) < pow10((end - start) as nat),
))]
fn digits_value_u32(s: &[u8], start: usize, end: usize) -> u32 {
    let mut v: u32 = 0;
    let mut i = start;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            start <= i <= end,
            end <= s@.len(),
            end - start <= 6,
            digits_in(s@, Span { start: start as int, end: end as int }),
            v as int == digits_value(s@, start as int, i as int),
            (v as int) < pow10((i - start) as nat),
        decreases end - i,
    ))]
    while i < end {
        #[cfg(verus_keep_ghost)]
        proof! {
            lemma_pow10_split((i - start) as int);
            assert(is_ascii_digit(s@[i as int]));
            assert(pow10((i + 1 - start) as nat) == 10 * pow10((i - start) as nat));
        }
        v = v * 10 + (s[i] - b'0') as u32;
        i += 1;
    }
    v
}

/// `10 ** e` for `e <= 6`.
#[cfg_attr(verus_keep_ghost, verus_spec(r =>
    requires
        e <= 6,
    ensures
        r as int == pow10(e as nat),
))]
fn pow10_u32(e: usize) -> u32 {
    #[cfg(verus_keep_ghost)]
    proof! {
        lemma_pow10_table();
    }
    match e {
        0 => 1,
        1 => 10,
        2 => 100,
        3 => 1_000,
        4 => 10_000,
        5 => 100_000,
        _ => 1_000_000,
    }
}

/// `(?:[ \t]*(?P<tz>Z|[-+]HH?(?::MM)?))?$` from `p`, converted to a `tzinfo`.
#[cfg_attr(verus_keep_ghost, verus_spec(r =>
    requires
        p <= s@.len(),
    ensures
        match r {
            Some(tz) => (exists|z: Option<TzGroups>| tz_tail_matches(s@, p as int, z))
                && forall|z: Option<TzGroups>| tz_tail_matches(s@, p as int, z)
                    ==> tz_assigns(s@, z, tz),
            None => forall|z: Option<TzGroups>| !tz_tail_matches(s@, p as int, z),
        },
))]
fn scan_tz_tail(s: &[u8], p: usize) -> Option<TzText> {
    if at_dollar(s, p) {
        #[cfg(verus_keep_ghost)]
        proof! {
            assert(tz_tail_matches(s@, p as int, None));
            assert forall|z: Option<TzGroups>| tz_tail_matches(s@, p as int, z)
                implies tz_assigns(s@, z, TzText::Naive) by {
                if let Some(g) = z {
                    lemma_tz_group_first(s@, g);
                    if p < g.tz.start {
                        assert(is_blank(s@[p as int]));
                    }
                }
            }
        }
        return Some(TzText::Naive);
    }
    let zb = blank_run(s, p);
    #[cfg(verus_keep_ghost)]
    proof! {
        // Every `tz` group starts where the blanks stop.
        assert forall|z: Option<TzGroups>| #[trigger] tz_tail_matches(s@, p as int, z)
            implies z is Some && z->Some_0.tz.start == zb as int by {
            if let Some(g) = z {
                lemma_tz_group_first(s@, g);
                lemma_blank_run_end(s@, p as int, zb as int, g.tz.start);
            }
        }
    }
    if zb < s.len() && s[zb] == b'Z' {
        if at_dollar(s, zb + 1) {
            #[cfg(verus_keep_ghost)]
            proof! {
                let w = TzGroups { tz: Span { start: zb as int, end: zb + 1 }, signed: None };
                assert(tz_tail_matches(s@, p as int, Some(w)));
            }
            return Some(TzText::Utc);
        }
        return None;
    }
    if zb < s.len() && (s[zb] == b'+' || s[zb] == b'-') {
        let negative = s[zb] == b'-';
        let he = digit_run(s, zb + 1, 2);
        #[cfg(verus_keep_ghost)]
        proof! {
            // Every `tz_hour` ends where the greedy run stops.
            assert forall|z: Option<TzGroups>| #[trigger] tz_tail_matches(s@, p as int, z)
                implies z->Some_0.signed is Some
                    && z->Some_0.signed->Some_0.tz_hour
                        == (Span { start: zb + 1, end: he as int }) by {
                let g = z->Some_0;
                let sg = g.signed->Some_0;
                if sg.tz_minute is None {
                    assert(ends_digits(s@, sg.tz_hour.end));
                }
                lemma_digit_run_end(s@, zb + 1, he as int, 2, sg.tz_hour);
            }
        }
        if he == zb + 1 {
            return None;
        }
        let tz_hour = digits_value_u32(s, zb + 1, he);
        #[cfg(verus_keep_ghost)]
        proof! {
            lemma_pow10_table();
        }
        if at_dollar(s, he) {
            let magnitude = (tz_hour as i32) * 60;
            #[cfg(verus_keep_ghost)]
            proof! {
                let w = TzGroups {
                    tz: Span { start: zb as int, end: he as int },
                    signed: Some(SignedTzGroups {
                        tz_sign: Span { start: zb as int, end: zb + 1 },
                        tz_hour: Span { start: zb + 1, end: he as int },
                        tz_minute: None,
                    }),
                };
                assert(tz_tail_matches(s@, p as int, Some(w)));
            }
            return Some(TzText::OffsetMinutes(if negative {
                -magnitude
            } else {
                magnitude
            }));
        }
        if he < s.len() && s[he] == b':' {
            let me = digit_run(s, he + 1, 2);
            if me - he == 3 && at_dollar(s, me) {
                let tz_minute = digits_value_u32(s, he + 1, me);
                let magnitude = (tz_hour as i32) * 60 + tz_minute as i32;
                #[cfg(verus_keep_ghost)]
                proof! {
                    let w = TzGroups {
                        tz: Span { start: zb as int, end: me as int },
                        signed: Some(SignedTzGroups {
                            tz_sign: Span { start: zb as int, end: zb + 1 },
                            tz_hour: Span { start: zb + 1, end: he as int },
                            tz_minute: Some(Span { start: he + 1, end: me as int }),
                        }),
                    };
                    assert(tz_tail_matches(s@, p as int, Some(w)));
                }
                return Some(TzText::OffsetMinutes(if negative {
                    -magnitude
                } else {
                    magnitude
                }));
            }
            #[cfg(verus_keep_ghost)]
            proof! {
                assert forall|z: Option<TzGroups>| !tz_tail_matches(s@, p as int, z) by {
                    if tz_tail_matches(s@, p as int, z) {
                        let sg = z->Some_0.signed->Some_0;
                        if let Some(m) = sg.tz_minute {
                            lemma_digit_run_end(s@, he + 1, me as int, 2, m);
                        }
                    }
                }
            }
        }
        return None;
    }
    None
}

/// `(?:\.(?P<fraction>[0-9]*))?` and the `tz` tail from `p`, converted to the
/// microsecond and the `tzinfo`.
#[cfg_attr(verus_keep_ghost, verus_spec(r =>
    requires
        p <= s@.len(),
    ensures
        match r {
            Some((microsecond, tz)) => (exists|f: Option<Span>, z: Option<TzGroups>|
                fraction_tail_matches(s@, p as int, f, z))
                && forall|f: Option<Span>, z: Option<TzGroups>|
                    fraction_tail_matches(s@, p as int, f, z)
                    ==> microsecond as int == microsecond_of(s@, f) && tz_assigns(s@, z, tz),
            None => forall|f: Option<Span>, z: Option<TzGroups>|
                !fraction_tail_matches(s@, p as int, f, z),
        },
))]
fn scan_fraction_tail(s: &[u8], p: usize) -> Option<(u32, TzText)> {
    if p < s.len() && s[p] == b'.' {
        let fs = p + 1;
        let fe = digit_run(s, fs, s.len() - fs);
        #[cfg(verus_keep_ghost)]
        proof! {
            // The fraction is the whole run of digits after the `.`.
            assert forall|f: Option<Span>, z: Option<TzGroups>|
                #[trigger] fraction_tail_matches(s@, p as int, f, z)
                implies f == Some(Span { start: fs as int, end: fe as int }) by {
                if f is None {
                    lemma_tz_tail_first(s@, p as int, z);
                } else {
                    let ff = f->Some_0;
                    lemma_tz_tail_first(s@, ff.end, z);
                    lemma_digit_run_end(s@, fs as int, fe as int, s@.len() - fs, ff);
                }
            }
        }
        // `fraction[:6]`, then one `'0'` per missing digit.
        let kept = if fe - fs < 6 { fe - fs } else { 6 };
        let head = digits_value_u32(s, fs, fs + kept);
        let scale = pow10_u32(6 - kept);
        #[cfg(verus_keep_ghost)]
        proof! {
            lemma_pow10_split(kept as int);
            assert((head as int) * (scale as int) < 1000000) by (nonlinear_arith)
                requires
                    (head as int) < pow10(kept as nat),
                    pow10(kept as nat) * pow10((6 - kept) as nat) == 1000000,
                    scale as int == pow10((6 - kept) as nat),
                    head >= 0,
            ;
        }
        let microsecond = head * scale;
        let tz = scan_tz_tail(s, fe)?;
        #[cfg(verus_keep_ghost)]
        proof! {
            let z = choose|z: Option<TzGroups>| tz_tail_matches(s@, fe as int, z);
            assert(fraction_tail_matches(
                s@,
                p as int,
                Some(Span { start: fs as int, end: fe as int }),
                z,
            ));
        }
        Some((microsecond, tz))
    } else {
        let tz = scan_tz_tail(s, p)?;
        #[cfg(verus_keep_ghost)]
        proof! {
            let z = choose|z: Option<TzGroups>| tz_tail_matches(s@, p as int, z);
            assert(fraction_tail_matches(s@, p as int, None, z));
        }
        Some((0, tz))
    }
}

/// The optional time part `(?:(?:[Tt]|[ \t]+)HH?:MM:SS<fraction><tz>)?$` from
/// `p`, converted to time fields (`None` inside for a date).
#[cfg_attr(verus_keep_ghost, verus_spec(r =>
    requires
        p <= s@.len(),
    ensures
        match r {
            Some(time) => (exists|t: Option<TimeGroups>| time_tail_matches(s@, p as int, t))
                && forall|t: Option<TimeGroups>| time_tail_matches(s@, p as int, t)
                    ==> time_assigns(s@, t, time),
            None => forall|t: Option<TimeGroups>| !time_tail_matches(s@, p as int, t),
        },
))]
fn scan_time_tail(s: &[u8], p: usize) -> Option<Option<TimeText>> {
    if at_dollar(s, p) {
        #[cfg(verus_keep_ghost)]
        proof! {
            assert(time_tail_matches(s@, p as int, None));
            assert forall|t: Option<TimeGroups>| time_tail_matches(s@, p as int, t)
                implies t is None by {
                if let Some(tt) = t {
                    let t_sep = byte_is(s@, p as int, 84) || byte_is(s@, p as int, 116);
                    if !(tt.hour.start == p + 1 && t_sep) {
                        assert(is_blank(s@[p as int]));
                    }
                }
            }
        }
        return Some(None);
    }
    // `(?:[Tt]|[ \t]+)`
    let hs = if p < s.len() && (s[p] == b'T' || s[p] == b't') {
        p + 1
    } else {
        let b = blank_run(s, p);
        if b == p {
            #[cfg(verus_keep_ghost)]
            proof! {
                assert forall|t: Option<TimeGroups>| !time_tail_matches(s@, p as int, t) by {
                    if let Some(tt) = t {
                        if time_tail_matches(s@, p as int, t) {
                            assert(is_blank(s@[p as int]));
                        }
                    }
                }
            }
            return None;
        }
        b
    };
    #[cfg(verus_keep_ghost)]
    proof! {
        // Every match has a time part, and its hour starts at `hs`.
        assert forall|t: Option<TimeGroups>| #[trigger] time_tail_matches(s@, p as int, t)
            implies t is Some && t->Some_0.hour.start == hs as int by {
            if let Some(tt) = t {
                assert(is_ascii_digit(s@[tt.hour.start]));
                let t_sep = byte_is(s@, p as int, 84) || byte_is(s@, p as int, 116);
                if !(tt.hour.start == p + 1 && t_sep) {
                    // A blank separator: the greedy run took all of it.
                    assert(is_blank(s@[p as int]));
                    lemma_blank_run_end(s@, p as int, hs as int, tt.hour.start);
                }
            }
        }
    }
    let he = digit_run(s, hs, 2);
    #[cfg(verus_keep_ghost)]
    proof! {
        assert forall|t: Option<TimeGroups>| #[trigger] time_tail_matches(s@, p as int, t)
            implies t->Some_0.hour.end == he as int by {
            lemma_digit_run_end(s@, hs as int, he as int, 2, t->Some_0.hour);
        }
    }
    if he == hs || he >= s.len() || s[he] != b':' {
        return None;
    }
    let mie = digit_run(s, he + 1, 2);
    #[cfg(verus_keep_ghost)]
    proof! {
        assert forall|t: Option<TimeGroups>| #[trigger] time_tail_matches(s@, p as int, t)
            implies t->Some_0.minute.end == mie as int by {
            lemma_digit_run_end(s@, he + 1, mie as int, 2, t->Some_0.minute);
        }
    }
    if mie - he != 3 || mie >= s.len() || s[mie] != b':' {
        return None;
    }
    let se = digit_run(s, mie + 1, 2);
    #[cfg(verus_keep_ghost)]
    proof! {
        assert forall|t: Option<TimeGroups>| #[trigger] time_tail_matches(s@, p as int, t)
            implies t->Some_0.second.end == se as int by {
            let tt = t->Some_0;
            lemma_fraction_tail_first(s@, tt.second.end, tt.fraction, tt.tz);
            lemma_digit_run_end(s@, mie + 1, se as int, 2, tt.second);
        }
    }
    if se - mie != 3 {
        return None;
    }
    let hour = digits_value_u32(s, hs, he);
    let minute = digits_value_u32(s, he + 1, mie);
    let second = digits_value_u32(s, mie + 1, se);
    #[cfg(verus_keep_ghost)]
    proof! {
        lemma_pow10_table();
        // Every match goes on with a fraction tail at `se`.
        assert forall|t: Option<TimeGroups>| #[trigger] time_tail_matches(s@, p as int, t)
            implies fraction_tail_matches(s@, se as int, t->Some_0.fraction, t->Some_0.tz) by {
        }
    }
    let (microsecond, tz) = scan_fraction_tail(s, se)?;
    let time = TimeText {
        hour: hour as u8,
        minute: minute as u8,
        second: second as u8,
        microsecond,
        tz,
    };
    #[cfg(verus_keep_ghost)]
    proof! {
        let (f, z) = choose|f: Option<Span>, z: Option<TzGroups>|
            fraction_tail_matches(s@, se as int, f, z);
        let w = TimeGroups {
            hour: Span { start: hs as int, end: he as int },
            minute: Span { start: he + 1, end: mie as int },
            second: Span { start: mie + 1, end: se as int },
            fraction: f,
            tz: z,
        };
        assert(time_tail_matches(s@, p as int, Some(w)));
    }
    Some(Some(time))
}

/// Match `text` (the scalar's UTF-8 bytes) against PyYAML's `timestamp_regexp`
/// and convert the groups as `SafeConstructor.construct_yaml_timestamp` does.
/// `None` is a failed match (upstream: `AttributeError` on `None.groupdict()`).
/// The fields are not range-checked: that is `datetime`'s job.
#[cfg_attr(verus_keep_ghost, verus_spec(r =>
    ensures
        match r {
            Some(fields) => (exists|g: TimestampGroups| timestamp_matches(s@, g))
                && forall|g: TimestampGroups| #[trigger] timestamp_matches(s@, g)
                    ==> assigns(s@, g, fields),
            None => forall|g: TimestampGroups| !timestamp_matches(s@, g),
        },
))]
pub fn scan_timestamp(s: &[u8]) -> Option<TimestampText> {
    if s.len() < 5 {
        return None;
    }
    let ye = digit_run(s, 0, 4);
    if ye != 4 || s[4] != b'-' {
        return None;
    }
    let me = digit_run(s, 5, 2);
    #[cfg(verus_keep_ghost)]
    proof! {
        assert forall|g: TimestampGroups| #[trigger] timestamp_matches(s@, g)
            implies g.month.end == me as int by {
            lemma_digit_run_end(s@, 5, me as int, 2, g.month);
        }
    }
    if me == 5 || me >= s.len() || s[me] != b'-' {
        return None;
    }
    let ds = me + 1;
    let de = digit_run(s, ds, 2);
    #[cfg(verus_keep_ghost)]
    proof! {
        assert forall|g: TimestampGroups| #[trigger] timestamp_matches(s@, g)
            implies g.day.end == de as int by {
            lemma_time_tail_first(s@, g.day.end, g.time);
            lemma_digit_run_end(s@, ds as int, de as int, 2, g.day);
        }
    }
    if de == ds {
        return None;
    }
    let year = digits_value_u32(s, 0, 4);
    let month = digits_value_u32(s, 5, me);
    let day = digits_value_u32(s, ds, de);
    #[cfg(verus_keep_ghost)]
    proof! {
        lemma_pow10_table();
    }
    #[cfg(verus_keep_ghost)]
    proof! {
        // Every match goes on with a time tail at `de`.
        assert forall|g: TimestampGroups| #[trigger] timestamp_matches(s@, g)
            implies time_tail_matches(s@, de as int, g.time) by {
        }
    }
    let time = scan_time_tail(s, de)?;
    let fields = TimestampText {
        year: year as u16,
        month: month as u8,
        day: day as u8,
        time,
    };
    #[cfg(verus_keep_ghost)]
    proof! {
        let t = choose|t: Option<TimeGroups>| time_tail_matches(s@, de as int, t);
        let w = TimestampGroups {
            year: Span { start: 0, end: 4 },
            month: Span { start: 5, end: me as int },
            day: Span { start: ds as int, end: de as int },
            time: t,
        };
        assert(timestamp_matches(s@, w));
    }
    Some(fields)
}

#[cfg(all(test, not(verus_keep_ghost)))]
mod tests {
    use super::*;

    fn time(hour: u8, minute: u8, second: u8, microsecond: u32, tz: TzText) -> Option<TimeText> {
        Some(TimeText {
            hour,
            minute,
            second,
            microsecond,
            tz,
        })
    }

    fn ts(year: u16, month: u8, day: u8, time: Option<TimeText>) -> Option<TimestampText> {
        Some(TimestampText {
            year,
            month,
            day,
            time,
        })
    }

    // Expected groups from `SafeConstructor.timestamp_regexp.match(text)` under
    // PyYAML 6.0.3 and CPython 3.12.3 (`None` = no match).
    #[test]
    fn matches_pyyaml_regexp() {
        use TzText::*;
        let cases: &[(&str, Option<TimestampText>)] = &[
            ("2024-01-01", ts(2024, 1, 1, None)),
            ("2024-1-5", ts(2024, 1, 5, None)),
            ("0000-99-99", ts(0, 99, 99, None)),
            ("2024-01-01\n", ts(2024, 1, 1, None)),
            ("2024-01-01\n\n", None),
            ("2024-01-01\r", None),
            ("2024-01-01 ", None),
            ("2024-001-01", None),
            ("2024-01-001", None),
            ("24-01-01", None),
            ("20240101", None),
            ("2024-W01-1", None),
            ("2024-001", None),
            ("2024-01", None),
            ("", None),
            ("2024-", None),
            (
                "2024-01-01T10:30:00Z",
                ts(2024, 1, 1, time(10, 30, 0, 0, Utc)),
            ),
            (
                "2024-01-01t1:02:03",
                ts(2024, 1, 1, time(1, 2, 3, 0, Naive)),
            ),
            (
                "2024-01-01 \t 10:00:00",
                ts(2024, 1, 1, time(10, 0, 0, 0, Naive)),
            ),
            ("2024-01-01T 10:00:00", None),
            ("2024-01-01Tt10:00:00", None),
            ("2024-01-01T10:00", None),
            ("2024-01-01T100:00:00", None),
            ("2024-01-01T10:0:00", None),
            ("2024-01-01T10:00:0", None),
            ("2024-01-01T10:00:000", None),
            (
                "2024-01-01T10:00:00.",
                ts(2024, 1, 1, time(10, 0, 0, 0, Naive)),
            ),
            (
                "2024-01-01T10:00:00.5",
                ts(2024, 1, 1, time(10, 0, 0, 500_000, Naive)),
            ),
            (
                "2024-01-01T10:00:00.123456789",
                ts(2024, 1, 1, time(10, 0, 0, 123_456, Naive)),
            ),
            ("2024-01-01T10:00:00..5", None),
            ("2024-01-01T10:00:00.5.", None),
            ("2024-01-01T10:00:00,5", None),
            ("2024-01-01T10:00:00z", None),
            (
                "2024-01-01T10:00:00 Z",
                ts(2024, 1, 1, time(10, 0, 0, 0, Utc)),
            ),
            (
                "2024-01-01T10:00:00Z\n",
                ts(2024, 1, 1, time(10, 0, 0, 0, Utc)),
            ),
            ("2024-01-01T10:00:00 ", None),
            (
                "2024-01-01T10:00:00+5",
                ts(2024, 1, 1, time(10, 0, 0, 0, OffsetMinutes(300))),
            ),
            (
                "2024-01-01T10:00:00-05:30",
                ts(2024, 1, 1, time(10, 0, 0, 0, OffsetMinutes(-330))),
            ),
            (
                "2024-01-01T10:00:00.25 \t-99:99",
                ts(2024, 1, 1, time(10, 0, 0, 250_000, OffsetMinutes(-6039))),
            ),
            (
                "2024-01-01T10:00:00-00:00",
                ts(2024, 1, 1, time(10, 0, 0, 0, OffsetMinutes(0))),
            ),
            ("2024-01-01T10:00:00+123", None),
            ("2024-01-01T10:00:00+1:3", None),
            ("2024-01-01T10:00:00+12:345", None),
            ("2024-01-01T10:00:00+05:", None),
            ("2024-01-01T10:00:00+0530", None),
            ("2024-01-01T10:00:00+05:00:00", None),
            ("2024-01-01T10:00:00+", None),
            ("٢٠٢٤-01-01", None),
        ];
        for (text, expected) in cases {
            assert_eq!(scan_timestamp(text.as_bytes()), *expected, "{text:?}");
        }
    }
}
