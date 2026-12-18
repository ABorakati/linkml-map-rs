//! Decoding string literals as `Parser/string_parser.c` does, with the
//! errors `_PyUnicode_DecodeUnicodeEscapeInternal` and `_PyBytes_DecodeEscape`
//! raise (`Objects/unicodeobject.c`, `Objects/bytesobject.c`).
//!
//! The first invalid escape of a literal is reported as the
//! [`InvalidEscape`] that `warn_invalid_escape_sequence` turns into a
//! `SyntaxWarning`.

use std::fmt::Write as _;

/// Why a literal could not be decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DecodeError {
    /// A `UnicodeDecodeError`: its `str()`.
    Unicode(String),
    /// A `ValueError`: its `str()`.
    Value(String),
    /// A bytes literal with a non-ASCII character (a `SyntaxError` raised at
    /// the token).
    NonAsciiBytes,
}

/// A decoded literal: a `str` or a `bytes` value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Decoded {
    Str(String),
    Bytes,
}

/// The first invalid escape sequence of a decoded literal (the codecs'
/// `first_invalid_escape`), which `warn_invalid_escape_sequence`
/// (`Parser/string_parser.c`) reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InvalidEscape {
    /// The warning's text: `invalid escape sequence '\d'`, or for an octal
    /// escape above `\377` `invalid octal escape sequence '\777'`.
    pub msg: String,
    /// Whether the escaped character is `{` or `}` (which the tokenizer has
    /// already reported inside an f-string).
    pub brace: bool,
}

impl InvalidEscape {
    /// `first_invalid_escape` pointing at `at` (the escaped character, or the
    /// first of three octal digits).
    fn at(at: &[u8]) -> Self {
        let c = at[0];
        let msg = if (b'4'..=b'7').contains(&c) {
            format!(
                "invalid octal escape sequence '\\{}'",
                String::from_utf8_lossy(&at[..at.len().min(3)])
            )
        } else {
            format!("invalid escape sequence '\\{}'", char::from(c))
        };
        InvalidEscape {
            msg,
            brace: c == b'{' || c == b'}',
        }
    }
}

/// `_PyPegen_decode_string`.
#[cfg(test)]
pub(crate) fn decode_string(raw: bool, s: &[u8]) -> Result<String, DecodeError> {
    decode_string_noting(raw, s, &mut None)
}

/// [`decode_string`], noting the literal's first invalid escape in `invalid`.
pub(crate) fn decode_string_noting(
    raw: bool,
    s: &[u8],
    invalid: &mut Option<InvalidEscape>,
) -> Result<String, DecodeError> {
    if raw {
        return Ok(String::from_utf8_lossy(s).into_owned());
    }
    decode_unicode_with_escapes(s, invalid)
}

/// `decode_unicode_with_escapes`: non-ASCII characters become `\UXXXXXXXX`
/// (and a backslash before one `\u005c`) before the `unicode_escape` codec
/// runs, so error positions count in that buffer.
fn decode_unicode_with_escapes(
    s: &[u8],
    invalid: &mut Option<InvalidEscape>,
) -> Result<String, DecodeError> {
    let mut buf: Vec<u8> = Vec::with_capacity(s.len() * 6);
    let end = s.len();
    let mut i = 0;
    while i < end {
        if s[i] == b'\\' {
            buf.push(b'\\');
            i += 1;
            if i >= end || s[i] & 0x80 != 0 {
                buf.extend_from_slice(b"u005c");
                if i >= end {
                    break;
                }
            }
        }
        if s[i] & 0x80 != 0 {
            let start = i;
            while i < end && s[i] & 0x80 != 0 {
                i += 1;
            }
            let mut w = String::new();
            for ch in String::from_utf8_lossy(&s[start..i]).chars() {
                let _ = write!(w, "\\U{:08x}", u32::from(ch));
            }
            buf.extend_from_slice(w.as_bytes());
        } else {
            buf.push(s[i]);
            i += 1;
        }
    }
    // The warning is only given for a literal that decodes.
    unicode_escape(&buf, invalid).map_err(|(start, end, reason)| {
        *invalid = None;
        DecodeError::Unicode(unicode_decode_error_str(&buf, start, end, reason))
    })
}

/// `str()` of the `UnicodeDecodeError` of the `unicodeescape` codec.
fn unicode_decode_error_str(object: &[u8], start: usize, end: usize, reason: &str) -> String {
    if start < object.len() && end == start + 1 {
        format!(
            "'unicodeescape' codec can't decode byte 0x{:02x} in position {start}: {reason}",
            object[start]
        )
    } else {
        format!(
            "'unicodeescape' codec can't decode bytes in position {start}-{}: {reason}",
            end - 1
        )
    }
}

fn hex_digit(c: u8) -> Option<u32> {
    (c as char).to_digit(16)
}

/// `_PyUnicode_DecodeUnicodeEscapeInternal` with the `strict` handler: the
/// decoded text, or the error's `(start, end, reason)`.
fn unicode_escape(
    buf: &[u8],
    invalid: &mut Option<InvalidEscape>,
) -> Result<String, (usize, usize, &'static str)> {
    let end = buf.len();
    let mut out = String::with_capacity(end);
    let mut i = 0;
    while i < end {
        let c = buf[i];
        i += 1;
        if c != b'\\' {
            out.push(char::from(c));
            continue;
        }
        let start = i - 1;
        if i >= end {
            return Err((start, end, "\\ at end of string"));
        }
        let c = buf[i];
        i += 1;
        match c {
            b'\n' => {}
            b'\\' => out.push('\\'),
            b'\'' => out.push('\''),
            b'"' => out.push('"'),
            b'b' => out.push('\u{8}'),
            b'f' => out.push('\u{c}'),
            b't' => out.push('\t'),
            b'n' => out.push('\n'),
            b'r' => out.push('\r'),
            b'v' => out.push('\u{b}'),
            b'a' => out.push('\u{7}'),
            b'0'..=b'7' => {
                let mut ch = u32::from(c - b'0');
                for _ in 0..2 {
                    match buf.get(i) {
                        Some(&d @ b'0'..=b'7') => {
                            ch = (ch << 3) + u32::from(d - b'0');
                            i += 1;
                        }
                        _ => break,
                    }
                }
                if ch > 0o377 && invalid.is_none() {
                    *invalid = Some(InvalidEscape::at(&buf[i - 3..]));
                }
                out.push(char::from_u32(ch).unwrap_or('\u{fffd}'));
            }
            b'x' | b'u' | b'U' => {
                let (count, message) = match c {
                    b'x' => (2, "truncated \\xXX escape"),
                    b'u' => (4, "truncated \\uXXXX escape"),
                    _ => (8, "truncated \\UXXXXXXXX escape"),
                };
                let mut ch: u32 = 0;
                for _ in 0..count {
                    if i >= end {
                        return Err((start, i, message));
                    }
                    let Some(d) = hex_digit(buf[i]) else {
                        return Err((start, i, message));
                    };
                    ch = (ch << 4) + d;
                    i += 1;
                }
                if ch > 0x10ffff {
                    return Err((start, i, "illegal Unicode character"));
                }
                // A lone surrogate is a valid `str` character in Python.
                out.push(char::from_u32(ch).unwrap_or('\u{fffd}'));
            }
            b'N' => {
                let mut message = "malformed \\N character escape";
                if i >= end {
                    return Err((start, i, message));
                }
                if buf[i] == b'{' {
                    i += 1;
                    let name_start = i;
                    while i < end && buf[i] != b'}' {
                        i += 1;
                    }
                    if i >= end {
                        return Err((start, i, message));
                    }
                    if i > name_start {
                        let name = &buf[name_start..i];
                        i += 1;
                        if let Some(ch) = lookup_name(name) {
                            out.push(ch);
                            continue;
                        }
                        message = "unknown Unicode character name";
                    }
                }
                return Err((start, i, message));
            }
            _ => {
                if invalid.is_none() {
                    *invalid = Some(InvalidEscape::at(&buf[i - 1..]));
                }
                out.push('\\');
                out.push(char::from(c));
            }
        }
    }
    Ok(out)
}

/// Whether `v` is a CJK unified ideograph in Unicode 15.0
/// (`Modules/unicodedata.c` `is_unified_ideograph`, CPython 3.12).
fn is_unified_ideograph(v: u32) -> bool {
    matches!(
        v,
        0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0x20000..=0x2A6DF
            | 0x2A700..=0x2B739
            | 0x2B740..=0x2B81D
            | 0x2B820..=0x2CEA1
            | 0x2CEB0..=0x2EBE0
            | 0x30000..=0x3134A
            | 0x31350..=0x323AF
    )
}

/// `_getcode` of `unicodedata` (`ucnhash_capi->getcode(name, len, &ch, 0)`):
/// names and aliases match ignoring case, named sequences do not; Hangul
/// syllable and CJK ideograph names are computed. `unicode_names2` holds
/// newer data and matches loosely, so what it finds is checked against
/// Unicode 15.0's names and aliases.
fn lookup_name(name: &[u8]) -> Option<char> {
    use super::unicode_names::{ALIASES, NAMED};
    let name = std::str::from_utf8(name).ok()?;
    let upper = name.to_ascii_uppercase();
    if upper.starts_with("HANGUL SYLLABLE ") {
        // The jamo names are compared case-sensitively.
        let wanted = format!("HANGUL SYLLABLE {}", &name[16..]);
        let c = unicode_names2::character(&wanted)?;
        let found = unicode_names2::name(c)?.to_string();
        return (found == wanted && ('\u{AC00}'..='\u{D7A3}').contains(&c)).then_some(c);
    }
    if upper.starts_with("CJK UNIFIED IDEOGRAPH-") {
        // Four or five upper-case hex digits must follow.
        let hex = &name[22..];
        if !(hex.len() == 4 || hex.len() == 5)
            || !hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b))
        {
            return None;
        }
        let v = u32::from_str_radix(hex, 16).ok()?;
        return if is_unified_ideograph(v) {
            char::from_u32(v)
        } else {
            None
        };
    }
    if let Ok(i) = ALIASES.binary_search_by(|(alias, _)| (*alias).cmp(upper.as_str())) {
        return char::from_u32(ALIASES[i].1);
    }
    let c = unicode_names2::character(&upper)?;
    let named = NAMED
        .binary_search_by(|&(lo, hi)| {
            if hi < u32::from(c) {
                std::cmp::Ordering::Less
            } else if lo > u32::from(c) {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok();
    (named && unicode_names2::name(c)?.to_string() == upper).then_some(c)
}

/// `_PyBytes_DecodeEscape` with the `strict` handler: `ValueError` text on
/// failure.
fn decode_bytes_with_escapes(
    s: &[u8],
    invalid: &mut Option<InvalidEscape>,
) -> Result<(), DecodeError> {
    let end = s.len();
    let mut i = 0;
    while i < end {
        if s[i] != b'\\' {
            i += 1;
            continue;
        }
        let backslash = i;
        i += 1;
        if i == end {
            *invalid = None;
            return Err(DecodeError::Value("Trailing \\ in string".into()));
        }
        let c = s[i];
        i += 1;
        match c {
            b'0'..=b'7' => {
                let mut value = u32::from(c - b'0');
                for _ in 0..2 {
                    if i < end && (b'0'..=b'7').contains(&s[i]) {
                        value = (value << 3) + u32::from(s[i] - b'0');
                        i += 1;
                    } else {
                        break;
                    }
                }
                if value > 0o377 && invalid.is_none() {
                    *invalid = Some(InvalidEscape::at(&s[i - 3..]));
                }
            }
            b'x' => {
                if i + 1 < end && s[i].is_ascii_hexdigit() && s[i + 1].is_ascii_hexdigit() {
                    i += 2;
                } else {
                    *invalid = None;
                    return Err(DecodeError::Value(format!(
                        "invalid \\x escape at position {backslash}"
                    )));
                }
            }
            b'\n' | b'\\' | b'\'' | b'"' | b'b' | b'f' | b't' | b'n' | b'r' | b'v' | b'a' => {}
            _ => {
                if invalid.is_none() {
                    *invalid = Some(InvalidEscape::at(&s[i - 1..]));
                }
            }
        }
    }
    Ok(())
}

/// `_PyPegen_parse_string`: a `STRING` token's text (prefix, quotes and
/// body) decoded.
#[cfg(test)]
pub(crate) fn parse_string(tok: &[u8]) -> Result<Decoded, DecodeError> {
    parse_string_noting(tok, &mut None)
}

/// [`parse_string`], noting the literal's first invalid escape in `invalid`.
pub(crate) fn parse_string_noting(
    tok: &[u8],
    invalid: &mut Option<InvalidEscape>,
) -> Result<Decoded, DecodeError> {
    let mut i = 0;
    let mut quote = tok[0];
    let mut bytesmode = false;
    let mut rawmode = false;
    if quote.is_ascii_alphabetic() {
        while !bytesmode || !rawmode {
            match quote {
                b'b' | b'B' => bytesmode = true,
                b'u' | b'U' => {}
                b'r' | b'R' => rawmode = true,
                _ => break,
            }
            i += 1;
            quote = tok[i];
        }
    }
    // Skip the leading quote char; the last one must match it.
    let mut s = i + 1;
    let mut len = tok.len() - s - 1;
    if len >= 4 && tok[s] == quote && tok[s + 1] == quote {
        // A triple quoted string.
        s += 2;
        len -= 4;
    }
    let body = &tok[s..s + len];
    // `strchr(s, '\\')` and the ASCII check also see the closing quotes.
    let rest = &tok[s..];
    rawmode = rawmode || !rest.contains(&b'\\');
    if bytesmode {
        if rest.iter().any(|&b| b >= 0x80) {
            return Err(DecodeError::NonAsciiBytes);
        }
        if !rawmode {
            decode_bytes_with_escapes(body, invalid)?;
        }
        return Ok(Decoded::Bytes);
    }
    decode_string_noting(rawmode, body, invalid).map(Decoded::Str)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unicode(s: &str) -> Result<String, DecodeError> {
        decode_string(false, s.as_bytes())
    }

    #[test]
    fn unicode_escape_errors_count_positions_in_the_expanded_buffer() {
        let e = |m: &str| Err(DecodeError::Unicode(m.into()));
        assert_eq!(
            unicode("\\x1"),
            e("'unicodeescape' codec can't decode bytes in position 0-2: truncated \\xXX escape")
        );
        assert_eq!(
            unicode("ä\\x"),
            e("'unicodeescape' codec can't decode bytes in position 10-11: truncated \\xXX escape")
        );
        assert_eq!(
            unicode("\\N{LATIN SMALL LETTER A"),
            e(
                "'unicodeescape' codec can't decode bytes in position 0-22: malformed \\N character escape"
            )
        );
        assert_eq!(
            unicode("\\N{}"),
            e(
                "'unicodeescape' codec can't decode bytes in position 0-2: malformed \\N character escape"
            )
        );
        assert_eq!(
            unicode("\\U11111111"),
            e(
                "'unicodeescape' codec can't decode bytes in position 0-9: illegal Unicode character"
            )
        );
        assert_eq!(
            unicode("\\N{foo}"),
            e(
                "'unicodeescape' codec can't decode bytes in position 0-6: unknown Unicode character name"
            )
        );
    }

    #[test]
    fn named_escapes_follow_unicodedata() {
        assert_eq!(unicode("\\N{latin small letter a}"), Ok("a".into()));
        assert_eq!(unicode("\\N{BEL}"), Ok("\u{7}".into()));
        assert_eq!(unicode("\\N{HANGUL SYLLABLE GA}"), Ok("\u{AC00}".into()));
        assert_eq!(
            unicode("\\N{CJK UNIFIED IDEOGRAPH-4E00}"),
            Ok("\u{4E00}".into())
        );
        assert!(unicode("\\N{CJK UNIFIED IDEOGRAPH-4e00}").is_err());
        assert!(unicode("\\N{latinsmalllettera}").is_err());
        assert!(unicode("\\N{LATIN_SMALL_LETTER_A}").is_err());
    }

    #[test]
    fn bytes_escapes() {
        assert_eq!(
            parse_string(b"b'\\x1'"),
            Err(DecodeError::Value(
                "invalid \\x escape at position 0".into()
            ))
        );
        assert_eq!(
            parse_string(b"b'\xc3\xa4'"),
            Err(DecodeError::NonAsciiBytes)
        );
        assert_eq!(parse_string(b"rb'\\x'"), Ok(Decoded::Bytes));
        assert_eq!(parse_string(b"'''a'''"), Ok(Decoded::Str("a".into())));
    }
}
