//! `format(value, spec)` (the format-spec mini-language, used by f-strings)
//! and printf-style `str % args`.

use std::sync::Arc;

use super::value::*;
use crate::pyfmt::{py_float_repr, py_repr_str};
use crate::pynum::{self, BigInt};
use num_traits::{Signed, ToPrimitive};

#[derive(Default)]
struct Spec {
    fill: Option<char>,
    align: Option<char>,
    sign: Option<char>,
    alt: bool,
    zero: bool,
    width: Option<usize>,
    grouping: Option<char>,
    precision: Option<usize>,
    ty: Option<char>,
}

fn parse_spec(spec: &str) -> PyRes<Spec> {
    let c: Vec<char> = spec.chars().collect();
    let mut i = 0;
    let mut s = Spec::default();
    if c.len() >= 2 && matches!(c[1], '<' | '>' | '=' | '^') {
        s.fill = Some(c[0]);
        s.align = Some(c[1]);
        i = 2;
    } else if !c.is_empty() && matches!(c[0], '<' | '>' | '=' | '^') {
        s.align = Some(c[0]);
        i = 1;
    }
    if i < c.len() && matches!(c[i], '+' | '-' | ' ') {
        s.sign = Some(c[i]);
        i += 1;
    }
    if i < c.len() && c[i] == 'z' {
        i += 1;
    }
    if i < c.len() && c[i] == '#' {
        s.alt = true;
        i += 1;
    }
    if i < c.len() && c[i] == '0' {
        s.zero = true;
        i += 1;
    }
    let mut w = String::new();
    while i < c.len() && c[i].is_ascii_digit() {
        w.push(c[i]);
        i += 1;
    }
    if !w.is_empty() {
        s.width = Some(
            w.parse()
                .map_err(|_| exc("ValueError", "Too many decimal digits in format string"))?,
        );
    }
    if i < c.len() && matches!(c[i], ',' | '_') {
        s.grouping = Some(c[i]);
        i += 1;
    }
    if i < c.len() && c[i] == '.' {
        i += 1;
        let mut p = String::new();
        while i < c.len() && c[i].is_ascii_digit() {
            p.push(c[i]);
            i += 1;
        }
        if p.is_empty() {
            return value_err("Format specifier missing precision");
        }
        s.precision = Some(
            p.parse()
                .map_err(|_| exc("ValueError", "Too many decimal digits in format string"))?,
        );
    }
    if i < c.len() {
        s.ty = Some(c[i]);
        i += 1;
    }
    if i < c.len() {
        return value_err("Invalid format specifier");
    }
    Ok(s)
}

fn pad(body: &str, sign_prefix: &str, s: &Spec, default_align: char, numeric: bool) -> String {
    let width = s.width.unwrap_or(0);
    let len = body.chars().count() + sign_prefix.chars().count();
    if len >= width {
        return format!("{sign_prefix}{body}");
    }
    let n = width - len;
    let (fill, align) = if s.zero && s.fill.is_none() && numeric {
        ('0', '=')
    } else {
        (s.fill.unwrap_or(' '), s.align.unwrap_or(default_align))
    };
    let fill_s = |k: usize| fill.to_string().repeat(k);
    match align {
        '<' => format!("{sign_prefix}{body}{}", fill_s(n)),
        '^' => format!("{}{sign_prefix}{body}{}", fill_s(n / 2), fill_s(n - n / 2)),
        '=' => format!("{sign_prefix}{}{body}", fill_s(n)),
        _ => format!("{}{sign_prefix}{body}", fill_s(n)),
    }
}

fn group(digits: &str, sep: char, size: usize) -> String {
    let n = digits.len();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (n - i).is_multiple_of(size) {
            out.push(sep);
        }
        out.push(ch);
    }
    out
}

/// Exponent in Python's `e` form: at least two digits and an explicit sign.
fn fix_exp(rust: &str, upper: bool) -> String {
    let (mant, exp) = rust.split_once('e').unwrap_or((rust, "0"));
    let (sign, digits) = match exp.strip_prefix('-') {
        Some(d) => ('-', d),
        None => ('+', exp),
    };
    let e = if upper { 'E' } else { 'e' };
    format!("{mant}{e}{sign}{digits:0>2}")
}

fn float_body(x: f64, ty: char, prec: Option<usize>, alt: bool) -> String {
    let upper = ty.is_ascii_uppercase();
    if x.is_nan() {
        return if upper { "NAN" } else { "nan" }.into();
    }
    if x.is_infinite() {
        return if upper { "INF" } else { "inf" }.into();
    }
    let x = x.abs();
    match ty.to_ascii_lowercase() {
        'f' => {
            let s = format!("{x:.*}", prec.unwrap_or(6));
            if alt && prec == Some(0) {
                format!("{s}.")
            } else {
                s
            }
        }
        'e' => fix_exp(&format!("{x:.*e}", prec.unwrap_or(6)), upper),
        '%' => {
            let s = format!("{:.*}", prec.unwrap_or(6), x * 100.0);
            format!("{s}%")
        }
        'g' | 'n' => {
            let p = match prec {
                None => 6,
                Some(0) => 1,
                Some(p) => p,
            };
            let sci = format!("{x:.*e}", p - 1);
            let exp: i32 = sci
                .split_once('e')
                .map_or(0, |(_, e)| e.parse().unwrap_or(0));
            let mut s = if exp >= -4 && exp < p as i32 {
                format!("{x:.*}", (p as i32 - 1 - exp).max(0) as usize)
            } else {
                fix_exp(&sci, upper)
            };
            if !alt {
                s = strip_zeros(&s);
            }
            s
        }
        _ => py_float_repr(x),
    }
}

fn strip_zeros(s: &str) -> String {
    let (mant, rest) = match s.find(['e', 'E']) {
        Some(i) => (&s[..i], &s[i..]),
        None => (s, ""),
    };
    let mant = if mant.contains('.') {
        mant.trim_end_matches('0').trim_end_matches('.')
    } else {
        mant
    };
    format!("{mant}{rest}")
}

fn format_float_spec(x: f64, s: &Spec) -> PyRes<String> {
    let ty = s.ty.unwrap_or(' ');
    let body_core = match ty {
        ' ' => {
            let b = match s.precision {
                None => py_float_repr(x.abs()),
                Some(p) => {
                    // Like 'g' but with at least one digit after the point.
                    let g = float_body(x, 'g', Some(p.max(1)), false);
                    if g.contains(['.', 'e', 'n', 'i']) {
                        g
                    } else {
                        format!("{g}.0")
                    }
                }
            };
            if x.is_nan() { "nan".into() } else { b }
        }
        'e' | 'E' | 'f' | 'F' | 'g' | 'G' | 'n' | '%' => float_body(x, ty, s.precision, s.alt),
        other => {
            return value_err(format!(
                "Unknown format code '{other}' for object of type 'float'"
            ));
        }
    };
    let negative = x.is_sign_negative() && !x.is_nan();
    let sign_prefix = match (negative, s.sign) {
        (true, _) => "-",
        (false, Some('+')) => "+",
        (false, Some(' ')) => " ",
        _ => "",
    };
    let body = if let Some(sep) = s.grouping {
        let (int_part, rest) = match body_core.find(['.', 'e', 'E', '%']) {
            Some(i) => (&body_core[..i], &body_core[i..]),
            None => (&body_core[..], ""),
        };
        if int_part.chars().all(|c| c.is_ascii_digit()) {
            let mut digits = int_part.to_string();
            if s.zero && s.fill.is_none() {
                let width = s.width.unwrap_or(0);
                while group(&digits, sep, 3).chars().count()
                    + rest.chars().count()
                    + sign_prefix.chars().count()
                    < width
                {
                    digits.insert(0, '0');
                }
            }
            format!("{}{rest}", group(&digits, sep, 3))
        } else {
            body_core
        }
    } else {
        body_core
    };
    Ok(pad(&body, sign_prefix, s, '>', true))
}

fn format_int_spec(i: &BigInt, s: &Spec, is_bool: bool) -> PyRes<String> {
    let ty = s.ty.unwrap_or('d');
    match ty {
        'e' | 'E' | 'f' | 'F' | 'g' | 'G' | '%' => {
            let x = pynum::big_to_f64(i)
                .map_or_else(|| overflow_err(pynum::INT_TOO_LARGE_FOR_FLOAT), Ok)?;
            return format_float_spec(x, s);
        }
        _ if s.precision.is_some() => {
            return value_err("Precision not allowed in integer format specifier");
        }
        'd' | 'n' | 'b' | 'o' | 'x' | 'X' | 'c' => {}
        other => {
            return value_err(format!(
                "Unknown format code '{other}' for object of type '{}'",
                if is_bool { "bool" } else { "int" }
            ));
        }
    }
    if ty == 'c' {
        let c = i.to_u32().and_then(char::from_u32);
        return match c {
            Some(c) => Ok(pad(&c.to_string(), "", s, '<', false)),
            None => overflow_err("%c arg not in range(0x110000)"),
        };
    }
    let neg = i.is_negative();
    let mag = i.magnitude();
    let mut body = match ty {
        'b' => mag.to_str_radix(2),
        'o' => mag.to_str_radix(8),
        'x' => mag.to_str_radix(16),
        'X' => mag.to_str_radix(16).to_uppercase(),
        // Decimal conversion has CPython's digit limit.
        _ => pynum::big_to_string(&BigInt::from(mag.clone())).map_err(super::ops::num_err)?,
    };
    let prefix = if s.alt {
        match ty {
            'b' => "0b",
            'o' => "0o",
            'x' => "0x",
            'X' => "0X",
            _ => "",
        }
    } else {
        ""
    };
    let sign = match (neg, s.sign) {
        (true, _) => "-",
        (false, Some('+')) => "+",
        (false, Some(' ')) => " ",
        _ => "",
    };
    let sign_prefix = format!("{sign}{prefix}");
    if let Some(sep) = s.grouping {
        let size = if matches!(ty, 'd' | 'n') { 3 } else { 4 };
        if s.zero && s.fill.is_none() {
            let width = s.width.unwrap_or(0);
            while group(&body, sep, size).chars().count() + sign_prefix.chars().count() < width {
                body.insert(0, '0');
            }
        }
        body = group(&body, sep, size);
    }
    Ok(pad(&body, &sign_prefix, s, '>', true))
}

/// `format(value, spec)`.
pub(crate) fn format_value(v: &Py, spec: &str) -> PyRes<String> {
    if spec.is_empty() {
        return to_str_checked(v);
    }
    let s = parse_spec(spec)?;
    match v {
        Py::Str(text) => {
            match s.ty {
                None | Some('s') => {}
                Some(other) => {
                    return value_err(format!(
                        "Unknown format code '{other}' for object of type 'str'"
                    ));
                }
            }
            if s.sign.is_some() {
                return value_err("Sign not allowed in string format specifier");
            }
            if s.alt {
                return value_err("Alternate form (#) not allowed in string format specifier");
            }
            if s.grouping.is_some() {
                return value_err("Cannot specify ',' with 's'.");
            }
            if s.align == Some('=') {
                return value_err("'=' alignment not allowed in string format specifier");
            }
            let t: String = match s.precision {
                Some(p) => text.chars().take(p).collect(),
                None => text.to_string(),
            };
            Ok(pad(&t, "", &s, '<', false))
        }
        Py::Int(i) => format_int_spec(&BigInt::from(*i), &s, false),
        Py::BigInt(n) => format_int_spec(n, &s, false),
        Py::Bool(b) => {
            if s.ty.is_none() {
                return Ok(pad(if *b { "True" } else { "False" }, "", &s, '<', false));
            }
            format_int_spec(&BigInt::from(*b), &s, true)
        }
        Py::Float(f) => format_float_spec(*f, &s),
        Py::Complex(re, im) => {
            crate::expr::pyformat_complex(*re, *im, spec).map_or_else(value_err, Ok)
        }
        other => type_err(format!(
            "unsupported format string passed to {}.__format__",
            other.type_name()
        )),
    }
}

// --- printf-style -------------------------------------------------------------

fn pct_err<T>(msg: impl Into<String>) -> PyRes<T> {
    type_err(msg)
}

/// `fmt % args` for a `str` format.
pub(crate) fn percent_format(fmt: &str, args: &Py) -> PyRes<String> {
    let chars: Vec<char> = fmt.chars().collect();
    percent_format_chars(&chars, args, false)
}

/// `fmt % args` for a `bytes` (or `bytearray`) format. Each byte is one `char` below
/// 256 while formatting, so the output converts back byte for byte. Matches CPython 3.12
/// `Objects/bytesobject.c` `_PyBytes_FormatEx`: `%b`/`%s` take bytes-like objects only,
/// `%c` an int in `range(256)` or a single byte, and `%r`/`%a` the ASCII repr; the
/// messages and the mapping-key type (bytes) are the bytes formatter's.
pub(crate) fn bytes_percent_format(fmt: &[u8], args: &Py) -> PyRes<Vec<u8>> {
    let chars: Vec<char> = fmt.iter().map(|&b| char::from(b)).collect();
    let out = percent_format_chars(&chars, args, true)?;
    // Every character is below 256: `%r` and `%a` escape the non-ASCII characters of a repr.
    Ok(out.chars().map(|c| c as u8).collect())
}

/// The bytes of a `bytes`-like argument as formatting characters, for `%b` and `%s`.
fn bytes_arg_text(arg: &Py) -> PyRes<String> {
    match arg {
        Py::Bytes(b) | Py::ByteArray(b) => Ok(b.iter().map(|&x| char::from(x)).collect()),
        other => pct_err(format!(
            "%b requires a bytes-like object, or an object that implements __bytes__, not '{}'",
            other.type_name()
        )),
    }
}

fn percent_format_chars(chars: &[char], args: &Py, bytes: bool) -> PyRes<String> {
    let tuple_args: Vec<Py>;
    let mapping: Option<&Py> = match args {
        Py::Dict(_) => Some(args),
        _ => None,
    };
    let positional: &[Py] = match args {
        Py::Tuple(t) => {
            tuple_args = t.to_vec();
            &tuple_args
        }
        other => {
            tuple_args = vec![other.clone()];
            &tuple_args
        }
    };
    let mut next_arg = 0usize;
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c != '%' {
            out.push(c);
            i += 1;
            continue;
        }
        i += 1;
        let mut key: Option<String> = None;
        if chars.get(i) == Some(&'(') {
            let mut depth = 1;
            let mut j = i + 1;
            while j < chars.len() && depth > 0 {
                match chars[j] {
                    '(' => depth += 1,
                    ')' => depth -= 1,
                    _ => {}
                }
                j += 1;
            }
            if depth > 0 {
                return value_err("incomplete format key");
            }
            key = Some(chars[i + 1..j - 1].iter().collect());
            i = j;
        }
        let (mut left, mut plus, mut space, mut alt, mut zero) =
            (false, false, false, false, false);
        while let Some(&f) = chars.get(i) {
            match f {
                '-' => left = true,
                '+' => plus = true,
                ' ' => space = true,
                '#' => alt = true,
                '0' => zero = true,
                _ => break,
            }
            i += 1;
        }
        let take_arg = |next_arg: &mut usize| -> PyRes<Py> {
            if let (Some(k), Some(Py::Dict(d))) = (&key, mapping) {
                // A bytes format looks its key up as bytes.
                let (hk, arg) = if bytes {
                    let b: Arc<[u8]> = k.chars().map(|c| c as u8).collect();
                    (HKey::Bytes(b.clone()), Py::Bytes(b))
                } else {
                    (HKey::Str(k.as_str().into()), Py::str(k.as_str()))
                };
                return match d.borrow().get(&hk) {
                    Some((_, v)) => Ok(v.clone()),
                    None => Err(Box::new(ExcObj {
                        class: "KeyError",
                        args: vec![arg],
                    })),
                };
            }
            if key.is_some() {
                return pct_err("format requires a mapping");
            }
            let v = positional.get(*next_arg).cloned();
            *next_arg += 1;
            v.map_or_else(|| pct_err("not enough arguments for format string"), Ok)
        };
        let mut width: Option<usize> = None;
        if chars.get(i) == Some(&'*') {
            let w = take_arg(&mut next_arg)?;
            let Py::Int(w) = w else {
                return pct_err("* wants int");
            };
            if w < 0 {
                left = true;
            }
            width = Some(w.unsigned_abs() as usize);
            i += 1;
        } else {
            let mut w = String::new();
            while let Some(d) = chars.get(i).filter(|d| d.is_ascii_digit()) {
                w.push(*d);
                i += 1;
            }
            if !w.is_empty() {
                width = w.parse().ok();
            }
        }
        let mut precision: Option<usize> = None;
        if chars.get(i) == Some(&'.') {
            i += 1;
            if chars.get(i) == Some(&'*') {
                let p = take_arg(&mut next_arg)?;
                let Py::Int(p) = p else {
                    return pct_err("* wants int");
                };
                precision = Some(p.max(0) as usize);
                i += 1;
            } else {
                let mut p = String::new();
                while let Some(d) = chars.get(i).filter(|d| d.is_ascii_digit()) {
                    p.push(*d);
                    i += 1;
                }
                precision = Some(p.parse().unwrap_or(0));
            }
        }
        while matches!(chars.get(i), Some('h' | 'l' | 'L')) {
            i += 1;
        }
        let Some(&conv) = chars.get(i) else {
            return value_err("incomplete format");
        };
        i += 1;
        if conv == '%' {
            out.push('%');
            continue;
        }
        let arg = take_arg(&mut next_arg)?;
        let spec = Spec {
            fill: None,
            align: Some(if left { '<' } else { '>' }),
            sign: if plus {
                Some('+')
            } else if space {
                Some(' ')
            } else {
                None
            },
            alt,
            zero: zero && !left,
            width,
            grouping: None,
            precision,
            ty: None,
        };
        let piece = match conv {
            's' | 'r' | 'a' | 'b' if conv != 'b' || bytes => {
                let t = match conv {
                    's' | 'b' if bytes => bytes_arg_text(&arg)?,
                    's' => to_str_checked(&arg)?,
                    // `%r` and `%a` of a bytes format are the `ascii()` of the repr.
                    'r' | 'a' if bytes => ascii_escape(&repr_checked(&arg)?),
                    _ => repr_checked(&arg)?,
                };
                let t: String = match precision {
                    Some(p) => t.chars().take(p).collect(),
                    None => t,
                };
                pad(
                    &t,
                    "",
                    &Spec {
                        zero: false,
                        ..spec
                    },
                    if left { '<' } else { '>' },
                    false,
                )
            }
            'd' | 'i' | 'u' => {
                let n = match &arg {
                    Py::Int(n) => BigInt::from(*n),
                    Py::BigInt(n) => (**n).clone(),
                    Py::Bool(b) => BigInt::from(*b),
                    Py::Float(f) if f.is_finite() => pynum::float_to_bigint(*f),
                    Py::Float(f) if f.is_nan() => {
                        return value_err("cannot convert float NaN to integer");
                    }
                    Py::Float(_) => {
                        return overflow_err("cannot convert float infinity to integer");
                    }
                    other => {
                        return pct_err(format!(
                            "%{conv} format: a real number is required, not {}",
                            other.type_name()
                        ));
                    }
                };
                format_int_spec(
                    &n,
                    &Spec {
                        ty: Some('d'),
                        precision: None,
                        ..spec
                    },
                    false,
                )?
            }
            'o' | 'x' | 'X' => {
                let n = match &arg {
                    Py::Int(n) => BigInt::from(*n),
                    Py::BigInt(n) => (**n).clone(),
                    Py::Bool(b) => BigInt::from(*b),
                    other => {
                        return pct_err(format!(
                            "%{conv} format: an integer is required, not {}",
                            other.type_name()
                        ));
                    }
                };
                format_int_spec(
                    &n,
                    &Spec {
                        ty: Some(conv),
                        precision: None,
                        ..spec
                    },
                    false,
                )?
            }
            'e' | 'E' | 'f' | 'F' | 'g' | 'G' => {
                let x = match &arg {
                    Py::Int(n) => *n as f64,
                    Py::BigInt(n) => pynum::big_to_f64(n)
                        .map_or_else(|| overflow_err(pynum::INT_TOO_LARGE_FOR_FLOAT), Ok)?,
                    Py::Bool(b) => *b as i64 as f64,
                    Py::Float(f) => *f,
                    other => {
                        return pct_err(format!("must be real number, not {}", other.type_name()));
                    }
                };
                format_float_spec(
                    x,
                    &Spec {
                        ty: Some(conv),
                        ..spec
                    },
                )?
            }
            'c' if bytes => {
                let ch = match &arg {
                    Py::Int(n) => match u8::try_from(*n) {
                        Ok(b) => char::from(b),
                        Err(_) => return overflow_err("%c arg not in range(256)"),
                    },
                    Py::Bytes(b) | Py::ByteArray(b) if b.len() == 1 => char::from(b[0]),
                    _ => {
                        return pct_err("%c requires an integer in range(256) or a single byte");
                    }
                };
                pad(
                    &ch.to_string(),
                    "",
                    &Spec {
                        zero: false,
                        ..spec
                    },
                    '>',
                    false,
                )
            }
            'c' => match &arg {
                Py::Int(n) => match u32::try_from(*n).ok().and_then(char::from_u32) {
                    Some(ch) => pad(
                        &ch.to_string(),
                        "",
                        &Spec {
                            zero: false,
                            ..spec
                        },
                        '>',
                        false,
                    ),
                    None => return overflow_err("%c arg not in range(0x110000)"),
                },
                Py::Str(s) if s.chars().count() == 1 => pad(
                    s,
                    "",
                    &Spec {
                        zero: false,
                        ..spec
                    },
                    '>',
                    false,
                ),
                _ => return pct_err("%c requires int or char"),
            },
            other => {
                return value_err(format!(
                    "unsupported format character '{other}' (0x{:x}) at index {}",
                    other as u32,
                    i - 1
                ));
            }
        };
        out.push_str(&piece);
    }
    if mapping.is_none() && next_arg < positional.len() && !matches!(args, Py::Dict(_)) {
        return pct_err(if bytes {
            "not all arguments converted during bytes formatting"
        } else {
            "not all arguments converted during string formatting"
        });
    }
    let _ = py_repr_str;
    Ok(out)
}
