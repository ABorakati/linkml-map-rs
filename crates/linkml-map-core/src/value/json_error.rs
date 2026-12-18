//! Where and why Python's `json.loads` rejects a text: the `JSONDecodeError` message.
//!
//! [`json_decode_error`] walks the text the way CPython 3.12's C scanner (`_json.c`
//! `scan_once_unicode`, `_parse_object_unicode`, `_parse_array_unicode`,
//! `scanstring_unicode`, `_match_number_unicode`) and `json.decoder.JSONDecoder.decode`
//! do, and stops at the first error with its message and position. It only locates
//! errors: the values themselves are read by [`super::json::parse_json`].

/// `str(JSONDecodeError)` for `json.loads(text)`, or `None` when `json.loads` accepts
/// the text: `"Expecting value: line 1 column 1 (char 0)"`.
///
/// Positions count code points, as Python's `str` indices do. `text` must already
/// have Python's universal newlines applied when it was read with `open()`.
// PARITY: json/decoder.py `JSONDecodeError`, `JSONDecoder.decode`, `raw_decode`; _json.c.
pub fn json_decode_error(text: &str) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    let (message, pos) = locate(&chars).err()?;
    let before = &chars[..pos.min(chars.len())];
    let line = before.iter().filter(|&&c| c == '\n').count() + 1;
    let column = match before.iter().rposition(|&c| c == '\n') {
        Some(newline) => pos - newline,
        None => pos + 1,
    };
    Some(format!(
        "{message}: line {line} column {column} (char {pos})"
    ))
}

type Scan = Result<usize, (&'static str, usize)>;

/// `JSONDecoder.decode`: the document, then nothing but whitespace.
fn locate(s: &[char]) -> Result<(), (&'static str, usize)> {
    if s.first() == Some(&'\u{feff}') {
        return Err(("Unexpected UTF-8 BOM (decode using utf-8-sig)", 0));
    }
    let start = skip_ws(s, 0);
    let end = scan_once(s, start)?;
    let end = skip_ws(s, end);
    if end != s.len() {
        return Err(("Extra data", end));
    }
    Ok(())
}

fn is_ws(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r')
}

fn skip_ws(s: &[char], mut idx: usize) -> usize {
    while idx < s.len() && is_ws(s[idx]) {
        idx += 1;
    }
    idx
}

fn starts_with(s: &[char], idx: usize, word: &str) -> bool {
    word.chars()
        .enumerate()
        .all(|(k, c)| s.get(idx + k) == Some(&c))
}

/// `scan_once_unicode`: one JSON term at `idx`, returning the index after it. A
/// failure to start a term is `StopIteration(idx)`, which `raw_decode` reports as
/// `Expecting value`.
fn scan_once(s: &[char], idx: usize) -> Scan {
    let Some(&c) = s.get(idx) else {
        return Err(("Expecting value", idx));
    };
    match c {
        '"' => scan_string(s, idx + 1),
        '{' => scan_object(s, idx + 1),
        '[' => scan_array(s, idx + 1),
        'n' if starts_with(s, idx, "null") => Ok(idx + 4),
        't' if starts_with(s, idx, "true") => Ok(idx + 4),
        'f' if starts_with(s, idx, "false") => Ok(idx + 5),
        'N' if starts_with(s, idx, "NaN") => Ok(idx + 3),
        'I' if starts_with(s, idx, "Infinity") => Ok(idx + 8),
        '-' if starts_with(s, idx, "-Infinity") => Ok(idx + 9),
        _ => scan_number(s, idx),
    }
}

/// `_match_number_unicode`: `-?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][-+]?[0-9]+)?`.
fn scan_number(s: &[char], start: usize) -> Scan {
    let digit = |i: usize| s.get(i).is_some_and(char::is_ascii_digit);
    let mut idx = start;
    if s.get(idx) == Some(&'-') {
        idx += 1;
    }
    match s.get(idx) {
        Some('0') => idx += 1,
        Some('1'..='9') => {
            idx += 1;
            while digit(idx) {
                idx += 1;
            }
        }
        _ => return Err(("Expecting value", start)),
    }
    if s.get(idx) == Some(&'.') && digit(idx + 1) {
        idx += 2;
        while digit(idx) {
            idx += 1;
        }
    }
    if matches!(s.get(idx), Some('e' | 'E')) {
        let mut e = idx + 1;
        if matches!(s.get(e), Some('-' | '+')) {
            e += 1;
        }
        if digit(e) {
            while digit(e) {
                e += 1;
            }
            idx = e;
        }
    }
    Ok(idx)
}

/// `scanstring_unicode` (strict): `end` is just after the opening quote.
fn scan_string(s: &[char], end: usize) -> Scan {
    let begin = end - 1;
    let len = s.len();
    let mut end = end;
    loop {
        let mut next = end;
        let mut c = '\0';
        while next < len {
            c = s[next];
            if c == '"' || c == '\\' {
                break;
            }
            if u32::from(c) <= 0x1f {
                return Err(("Invalid control character at", next));
            }
            next += 1;
        }
        if next >= len || !(c == '"' || c == '\\') {
            return Err(("Unterminated string starting at", begin));
        }
        next += 1;
        if c == '"' {
            return Ok(next);
        }
        if next == len {
            return Err(("Unterminated string starting at", begin));
        }
        if s[next] != 'u' {
            end = next + 1;
            if !matches!(s[next], '"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't') {
                return Err(("Invalid \\escape", end - 2));
            }
            continue;
        }
        next += 1;
        end = next + 4;
        if end >= len {
            return Err(("Invalid \\uXXXX escape", next - 1));
        }
        let mut code = 0u32;
        for &d in &s[next..end] {
            let Some(v) = d.to_digit(16) else {
                return Err(("Invalid \\uXXXX escape", end - 5));
            };
            code = code << 4 | v;
        }
        next = end;
        // A high surrogate followed by `\u`: the second escape is read too.
        if (0xd800..=0xdbff).contains(&code)
            && end + 6 < len
            && s[next] == '\\'
            && s[next + 1] == 'u'
        {
            next += 2;
            end += 6;
            for &d in &s[next..end] {
                if d.to_digit(16).is_none() {
                    return Err(("Invalid \\uXXXX escape", end - 5));
                }
            }
        }
    }
}

/// `_parse_object_unicode`: `idx` is just after `{`.
fn scan_object(s: &[char], idx: usize) -> Scan {
    let mut idx = skip_ws(s, idx);
    if s.get(idx) == Some(&'}') {
        return Ok(idx + 1);
    }
    loop {
        if s.get(idx) != Some(&'"') {
            return Err(("Expecting property name enclosed in double quotes", idx));
        }
        idx = skip_ws(s, scan_string(s, idx + 1)?);
        if s.get(idx) != Some(&':') {
            return Err(("Expecting ':' delimiter", idx));
        }
        idx = skip_ws(s, scan_once(s, skip_ws(s, idx + 1))?);
        match s.get(idx) {
            Some('}') => return Ok(idx + 1),
            Some(',') => idx = skip_ws(s, idx + 1),
            _ => return Err(("Expecting ',' delimiter", idx)),
        }
    }
}

/// `_parse_array_unicode`: `idx` is just after `[`.
fn scan_array(s: &[char], idx: usize) -> Scan {
    let mut idx = skip_ws(s, idx);
    if s.get(idx) == Some(&']') {
        return Ok(idx + 1);
    }
    loop {
        idx = skip_ws(s, scan_once(s, idx)?);
        match s.get(idx) {
            Some(']') => return Ok(idx + 1),
            Some(',') => idx = skip_ws(s, idx + 1),
            _ => return Err(("Expecting ',' delimiter", idx)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::json_decode_error;

    /// Messages and positions as CPython 3.12's `json.loads` reports them.
    #[test]
    fn matches_json_loads() {
        let cases = [
            ("", Some("Expecting value: line 1 column 1 (char 0)")),
            (
                "a: 1\n\tb: 2",
                Some("Expecting value: line 1 column 1 (char 0)"),
            ),
            (
                "{\"a\": 1} x",
                Some("Extra data: line 1 column 10 (char 9)"),
            ),
            (
                "[1, 2",
                Some("Expecting ',' delimiter: line 1 column 6 (char 5)"),
            ),
            ("[1,]", Some("Expecting value: line 1 column 4 (char 3)")),
            (
                "{\"a\": 1,}",
                Some("Expecting property name enclosed in double quotes: line 1 column 9 (char 8)"),
            ),
            (
                "{\"a\" 1}",
                Some("Expecting ':' delimiter: line 1 column 6 (char 5)"),
            ),
            (
                "\"ab",
                Some("Unterminated string starting at: line 1 column 1 (char 0)"),
            ),
            (
                "\"a\tb\"",
                Some("Invalid control character at: line 1 column 3 (char 2)"),
            ),
            (
                "\"\\x\"",
                Some("Invalid \\escape: line 1 column 2 (char 1)"),
            ),
            (
                "\"\\u12\"",
                Some("Invalid \\uXXXX escape: line 1 column 3 (char 2)"),
            ),
            (
                "\n\n  - x",
                Some("Expecting value: line 3 column 3 (char 4)"),
            ),
            (
                "{\"a\": [1, -]}",
                Some("Expecting value: line 1 column 11 (char 10)"),
            ),
            ("1e", Some("Extra data: line 1 column 2 (char 1)")),
            (
                "\u{feff}{}",
                Some("Unexpected UTF-8 BOM (decode using utf-8-sig): line 1 column 1 (char 0)"),
            ),
            (
                "{\"é\": 1} ]",
                Some("Extra data: line 1 column 10 (char 9)"),
            ),
            (" [1, {\"a\": NaN, \"b\": -Infinity}] ", None),
            ("-0.5e-3", None),
        ];
        for (text, want) in cases {
            assert_eq!(json_decode_error(text).as_deref(), want, "{text:?}");
        }
    }
}
