//! How `hbreader._auto_decode` turns a fetched body into text: `json.detect_encoding` on its
//! first four bytes, then `bytes.decode` with that codec, whose `UnicodeDecodeError` text is
//! CPython 3.12's (`Objects/unicodeobject.c` `PyUnicode_DecodeUTF8Stateful`,
//! `PyUnicode_DecodeUTF16Stateful`, `PyUnicode_DecodeUTF32Stateful`, `Lib/encodings/utf_8_sig.py`).

use super::PyException;

/// `json.detect_encoding(b)` (json/__init__.py L244-271) for the four bytes `hbreader` reads
/// first.
pub(super) fn detect_encoding(b: &[u8]) -> &'static str {
    if b.starts_with(&[0, 0, 0xFE, 0xFF]) || b.starts_with(&[0xFF, 0xFE, 0, 0]) {
        return "utf-32";
    }
    if b.starts_with(&[0xFE, 0xFF]) || b.starts_with(&[0xFF, 0xFE]) {
        return "utf-16";
    }
    if b.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return "utf-8-sig";
    }
    if b.len() >= 4 {
        if b[0] == 0 {
            return if b[1] != 0 { "utf-16-be" } else { "utf-32-be" };
        }
        if b[1] == 0 {
            return if b[2] != 0 || b[3] != 0 {
                "utf-16-le"
            } else {
                "utf-32-le"
            };
        }
    } else if b.len() == 2 {
        if b[0] == 0 {
            return "utf-16-be";
        }
        if b[1] == 0 {
            return "utf-16-le";
        }
    }
    "utf-8"
}

/// `str(UnicodeDecodeError(encoding, data, start, end, reason))`.
fn decode_error(
    encoding: &str,
    data: &[u8],
    start: usize,
    end: usize,
    reason: &str,
) -> PyException {
    let message = if end == start + 1 && start < data.len() {
        format!(
            "'{encoding}' codec can't decode byte 0x{:02x} in position {start}: {reason}",
            data[start]
        )
    } else {
        format!(
            "'{encoding}' codec can't decode bytes in position {start}-{}: {reason}",
            end - 1
        )
    };
    PyException::new("UnicodeDecodeError", message)
}

/// `data.decode(encoding)` for a codec [`detect_encoding`] names.
pub(super) fn decode(data: &[u8], encoding: &str) -> Result<String, PyException> {
    match encoding {
        "utf-8-sig" => {
            // `encodings.utf_8_sig.decode` strips the BOM and decodes the rest, so positions
            // count from after it.
            let rest = data.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(data);
            decode_utf8(rest)
        }
        "utf-16" => match data {
            [0xFF, 0xFE, ..] => decode_utf16(data, 2, false),
            [0xFE, 0xFF, ..] => decode_utf16(data, 2, true),
            _ => decode_utf16(data, 0, false),
        },
        "utf-16-le" => decode_utf16(data, 0, false),
        "utf-16-be" => decode_utf16(data, 0, true),
        "utf-32" => match data {
            [0xFF, 0xFE, 0, 0, ..] => decode_utf32(data, 4, false),
            [0, 0, 0xFE, 0xFF, ..] => decode_utf32(data, 4, true),
            _ => decode_utf32(data, 0, false),
        },
        "utf-32-le" => decode_utf32(data, 0, false),
        "utf-32-be" => decode_utf32(data, 0, true),
        _ => decode_utf8(data),
    }
}

/// The UTF-8 codec. CPython reports the maximal invalid subpart, as Rust's `Utf8Error` does:
/// a byte that cannot start a sequence (`invalid start byte`), a sequence broken by a byte
/// that cannot continue it (`invalid continuation byte`, over the bytes before that one), or
/// one cut short by the end of the data (`unexpected end of data`).
pub(super) fn decode_utf8(data: &[u8]) -> Result<String, PyException> {
    match std::str::from_utf8(data) {
        Ok(text) => Ok(text.to_owned()),
        Err(e) => {
            let start = e.valid_up_to();
            Err(match e.error_len() {
                None => decode_error("utf-8", data, start, data.len(), "unexpected end of data"),
                Some(len) => {
                    let lead = data[start];
                    let reason = if !(0xC2..=0xF4).contains(&lead) {
                        "invalid start byte"
                    } else {
                        "invalid continuation byte"
                    };
                    decode_error("utf-8", data, start, start + len, reason)
                }
            })
        }
    }
}

/// `PyUnicode_DecodeUTF16Stateful` from byte `from` (past a BOM) of `data`.
fn decode_utf16(data: &[u8], from: usize, big_endian: bool) -> Result<String, PyException> {
    let encoding = if big_endian { "utf-16-be" } else { "utf-16-le" };
    let unit = |i: usize| {
        let (a, b) = (u16::from(data[i]), u16::from(data[i + 1]));
        if big_endian { a << 8 | b } else { b << 8 | a }
    };
    let mut out = String::with_capacity(data.len() / 2);
    let mut q = from;
    while data.len() - q >= 2 {
        let ch = unit(q);
        q += 2;
        if !(0xD800..0xE000).contains(&ch) {
            out.push(char::from_u32(u32::from(ch)).unwrap_or('\u{fffd}'));
            continue;
        }
        if ch >= 0xDC00 {
            return Err(decode_error(encoding, data, q - 2, q, "illegal encoding"));
        }
        if data.len() - q < 2 {
            return Err(decode_error(
                encoding,
                data,
                q - 2,
                data.len(),
                "unexpected end of data",
            ));
        }
        let ch2 = unit(q);
        q += 2;
        if !(0xDC00..0xE000).contains(&ch2) {
            return Err(decode_error(
                encoding,
                data,
                q - 4,
                q - 2,
                "illegal UTF-16 surrogate",
            ));
        }
        let cp = 0x10000 + ((u32::from(ch) - 0xD800) << 10) + (u32::from(ch2) - 0xDC00);
        out.push(char::from_u32(cp).unwrap_or('\u{fffd}'));
    }
    if q < data.len() {
        return Err(decode_error(
            encoding,
            data,
            q,
            data.len(),
            "truncated data",
        ));
    }
    Ok(out)
}

/// `PyUnicode_DecodeUTF32Stateful` from byte `from` (past a BOM) of `data`.
fn decode_utf32(data: &[u8], from: usize, big_endian: bool) -> Result<String, PyException> {
    let encoding = if big_endian { "utf-32-be" } else { "utf-32-le" };
    let mut out = String::with_capacity(data.len() / 4);
    let mut q = from;
    while data.len() - q >= 4 {
        let bytes = [data[q], data[q + 1], data[q + 2], data[q + 3]];
        let ch = if big_endian {
            u32::from_be_bytes(bytes)
        } else {
            u32::from_le_bytes(bytes)
        };
        if (0xD800..0xE000).contains(&ch) {
            return Err(decode_error(
                encoding,
                data,
                q,
                q + 4,
                "code point in surrogate code point range(0xd800, 0xe000)",
            ));
        }
        let Some(c) = char::from_u32(ch) else {
            return Err(decode_error(
                encoding,
                data,
                q,
                q + 4,
                "code point not in range(0x110000)",
            ));
        };
        out.push(c);
        q += 4;
    }
    if q < data.len() {
        return Err(decode_error(
            encoding,
            data,
            q,
            data.len(),
            "truncated data",
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn err(data: &[u8]) -> String {
        decode(data, detect_encoding(&data[..4]))
            .unwrap_err()
            .message
    }

    /// Each expected text is what the frozen upstream's `hbreader` raised for the same body.
    #[test]
    fn decode_errors_match_cpython() {
        let utf16 = |s: &str| {
            let mut v = vec![0xFF, 0xFE];
            v.extend(s.encode_utf16().flat_map(u16::to_le_bytes));
            v
        };
        let mut odd = utf16("id: x\n");
        odd.push(b'a');
        let mut high = utf16("id: ");
        high.extend([0x00, 0xD8, b'x', 0x00]);
        let mut low = utf16("id: ");
        low.extend([0x00, 0xDC, b'x', 0x00]);
        let mut utf32: Vec<u8> = vec![0xFF, 0xFE, 0, 0];
        utf32.extend("id: x".chars().flat_map(|c| (c as u32).to_le_bytes()));
        let mut range = utf32.clone();
        range.extend([0, 0, 0x11, 0]);
        let mut trunc = utf32.clone();
        trunc.extend([0, 0]);
        for (data, message) in [
            (
                &b"\x1f\x8b\x08\x00ab"[..],
                "'utf-8' codec can't decode byte 0x8b in position 1: invalid start byte",
            ),
            (
                b"id: x\xff\n",
                "'utf-8' codec can't decode byte 0xff in position 5: invalid start byte",
            ),
            (
                b"id: \xe2\x28\xa1\n",
                "'utf-8' codec can't decode byte 0xe2 in position 4: invalid continuation byte",
            ),
            (
                b"id: x\xe2\x82",
                "'utf-8' codec can't decode bytes in position 5-6: unexpected end of data",
            ),
            (
                b"id: \xed\xa0\x80x\n",
                "'utf-8' codec can't decode byte 0xed in position 4: invalid continuation byte",
            ),
            (
                b"id: \xc0\xafx\n",
                "'utf-8' codec can't decode byte 0xc0 in position 4: invalid start byte",
            ),
            (
                b"id: \xf4\x90\x80\x80x\n",
                "'utf-8' codec can't decode byte 0xf4 in position 4: invalid continuation byte",
            ),
            (
                b"id: \xf0\x9f\x98x\n",
                "'utf-8' codec can't decode bytes in position 4-6: invalid continuation byte",
            ),
            (
                b"\xef\xbb\xbfid\xff",
                "'utf-8' codec can't decode byte 0xff in position 2: invalid start byte",
            ),
            (
                &odd,
                "'utf-16-le' codec can't decode byte 0x61 in position 14: truncated data",
            ),
            (
                &high,
                "'utf-16-le' codec can't decode bytes in position 10-11: illegal UTF-16 surrogate",
            ),
            (
                &low,
                "'utf-16-le' codec can't decode bytes in position 10-11: illegal encoding",
            ),
            (
                &range,
                "'utf-32-le' codec can't decode bytes in position 24-27: code point not in range(0x110000)",
            ),
            (
                &trunc,
                "'utf-32-le' codec can't decode bytes in position 24-25: truncated data",
            ),
        ] {
            assert_eq!(err(data), message);
        }
    }

    #[test]
    fn boms_and_null_patterns_pick_the_codec() {
        let be: Vec<u8> = "id: r".encode_utf16().flat_map(u16::to_be_bytes).collect();
        assert_eq!(detect_encoding(&be[..4]), "utf-16-be");
        assert_eq!(decode(&be, "utf-16-be").unwrap(), "id: r");
        assert_eq!(decode(b"\xef\xbb\xbfid", "utf-8-sig").unwrap(), "id");
        assert_eq!(decode(b"\xff\xfei\x00d\x00", "utf-16").unwrap(), "id");
    }
}
