//! `str.encode("idna")`: CPython's `encodings/idna.py` (IDNA 2003, RFC 3490, with the
//! RFC 3491 nameprep profile of stringprep), its `encodings/punycode.py` (RFC 3492) and the
//! `unicodedata.ucd_3_2_0.normalize("NFKC")` nameprep runs (`Modules/unicodedata.c`
//! `nfd_nfkd` and `nfc_nfkc`). Not UTS #46: `ß` maps to `ss`, there is no `CONTEXTJ`
//! check, and unassigned code points are allowed (`AllowUnassigned`, as for queries).
//!
//! The socket functions encode every `str` host this way (`getaddrinfo`, `gethostbyname`,
//! `gethostbyname_ex`), and `http.client` the tunnel host of a `CONNECT` and its `Host`
//! header. The tables are generated from the frozen interpreter (`idna_tables.rs`).

use super::PyException;
use super::idna_tables::{B1, B2, CCC, COMPOSE, D1, D2, NFKD32, PROHIBITED};

fn unicode_error(message: impl Into<String>) -> PyException {
    PyException::new("UnicodeError", message)
}

fn in_ranges(table: &[(u32, u32)], c: char) -> bool {
    let c = u32::from(c);
    table
        .binary_search_by(|&(lo, hi)| {
            if hi < c {
                std::cmp::Ordering::Less
            } else if lo > c {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

fn lookup<'a>(table: &[(u32, &'a str)], c: char) -> Option<&'a str> {
    let c = u32::from(c);
    table
        .binary_search_by_key(&c, |&(k, _)| k)
        .ok()
        .map(|i| table[i].1)
}

/// `Codec.encode(input)`: the ASCII fast path checks label lengths only; otherwise the
/// labels (split at any of the four IDNA full stops) each go through `ToASCII` and are
/// joined with `.`, a trailing full stop kept.
pub(super) fn encode(input: &str) -> Result<String, PyException> {
    if input.is_empty() {
        return Ok(String::new());
    }
    if input.is_ascii() {
        let labels: Vec<&str> = input.split('.').collect();
        let (last, init) = labels.split_last().unwrap_or((&"", &[]));
        if init.iter().any(|l| l.is_empty() || l.len() >= 64) {
            return Err(unicode_error("label empty or too long"));
        }
        if last.len() >= 64 {
            return Err(unicode_error("label too long"));
        }
        return Ok(input.to_owned());
    }
    let mut labels: Vec<&str> = input
        .split(['.', '\u{3002}', '\u{ff0e}', '\u{ff61}'])
        .collect();
    let trailing_dot = if labels.last() == Some(&"") {
        labels.pop();
        "."
    } else {
        ""
    };
    let mut result = String::new();
    for label in labels {
        if !result.is_empty() {
            result.push('.');
        }
        result.push_str(&to_ascii(label)?);
    }
    result.push_str(trailing_dot);
    Ok(result)
}

/// `ToASCII(label)` (RFC 3490 section 4.1, `UseSTD3ASCIIRules` false).
fn to_ascii(label: &str) -> Result<String, PyException> {
    let checked = |label: String| {
        if (1..64).contains(&label.len()) {
            Ok(label)
        } else {
            Err(unicode_error("label empty or too long"))
        }
    };
    if label.is_ascii() {
        return checked(label.to_owned());
    }
    let label = nameprep(label)?;
    if label.iter().all(char::is_ascii) {
        return checked(label.into_iter().collect());
    }
    if label.starts_with(&['x', 'n', '-', '-']) {
        return Err(unicode_error("Label starts with ACE prefix"));
    }
    checked(format!("xn--{}", punycode(&label)))
}

/// `nameprep(label)`: map (B.1 to nothing, B.2 case folding), normalise (NFKC on Unicode
/// 3.2), prohibit (C.1.2, C.2.2, C.3-C.9, the first offender named) and check bidi.
fn nameprep(label: &str) -> Result<Vec<char>, PyException> {
    let mut mapped = Vec::with_capacity(label.len());
    for c in label.chars() {
        if B1.binary_search(&u32::from(c)).is_ok() {
            continue;
        }
        match lookup(B2, c) {
            Some(m) => mapped.extend(m.chars()),
            None => mapped.push(c),
        }
    }
    let label = nfkc_3_2(&mapped);
    if let Some(&c) = label.iter().find(|&&c| in_ranges(PROHIBITED, c)) {
        return Err(unicode_error(format!(
            "Invalid character {}",
            crate::pyfmt::py_repr_str(&c.to_string())
        )));
    }
    let rand_al: Vec<bool> = label.iter().map(|&c| in_ranges(D1, c)).collect();
    if rand_al.iter().any(|&r| r) {
        if label.iter().any(|&c| in_ranges(D2, c)) {
            return Err(unicode_error("Violation of BIDI requirement 2"));
        }
        if !rand_al[0] || !rand_al[rand_al.len() - 1] {
            return Err(unicode_error("Violation of BIDI requirement 3"));
        }
    }
    Ok(label)
}

const S_BASE: u32 = 0xAC00;
const L_BASE: u32 = 0x1100;
const V_BASE: u32 = 0x1161;
const T_BASE: u32 = 0x11A7;
const L_COUNT: u32 = 19;
const V_COUNT: u32 = 21;
const T_COUNT: u32 = 28;
const N_COUNT: u32 = V_COUNT * T_COUNT;
const S_COUNT: u32 = L_COUNT * N_COUNT;

/// The current canonical combining class (`_getrecord_ex(c)->combining`).
fn combining(c: u32) -> u8 {
    CCC.binary_search_by(|&(lo, hi, _)| {
        if hi < c {
            std::cmp::Ordering::Less
        } else if lo > c {
            std::cmp::Ordering::Greater
        } else {
            std::cmp::Ordering::Equal
        }
    })
    .map_or(0, |i| CCC[i].2)
}

/// `find_nfc_index(nfc_first, c) != -1`.
fn is_first(c: u32) -> bool {
    COMPOSE.binary_search_by_key(&c, |&(f, _, _)| f).is_ok()
}

/// The primary composite of `first` and `last`, if any.
fn compose(first: u32, last: u32) -> Option<u32> {
    COMPOSE
        .binary_search_by_key(&(first, last), |&(f, l, _)| (f, l))
        .ok()
        .map(|i| COMPOSE[i].2)
}

/// `unicodedata.ucd_3_2_0.normalize("NFKC", s)`: `nfd_nfkd` with Unicode 3.2's
/// decompositions (and its normalisation corrections), the canonical sort and then
/// `nfc_nfkc`'s composition, both with the current combining classes and composites.
fn nfkc_3_2(input: &[char]) -> Vec<char> {
    if input.is_empty() {
        return Vec::new();
    }
    let mut data: Vec<u32> = Vec::with_capacity(input.len());
    for &c in input {
        let code = u32::from(c);
        if (S_BASE..S_BASE + S_COUNT).contains(&code) {
            let s_index = code - S_BASE;
            data.push(L_BASE + s_index / N_COUNT);
            data.push(V_BASE + (s_index % N_COUNT) / T_COUNT);
            let t = T_BASE + s_index % T_COUNT;
            if t != T_BASE {
                data.push(t);
            }
        } else if let Some(d) = lookup(NFKD32, c) {
            data.extend(d.chars().map(u32::from));
        } else {
            data.push(code);
        }
    }
    // The canonical sort: a stable insertion sort of each run of non-starters.
    let mut prev = combining(data[0]);
    for i in 1..data.len() {
        let cur = combining(data[i]);
        if prev == 0 || cur == 0 || prev <= cur {
            prev = cur;
            continue;
        }
        let mut o = i - 1;
        loop {
            data.swap(o, o + 1);
            if o == 0 {
                break;
            }
            o -= 1;
            let p = combining(data[o]);
            if p == 0 || p <= cur {
                break;
            }
        }
        prev = combining(data[i]);
    }
    // Composition (`nfc_nfkc`).
    let len = data.len();
    let mut output: Vec<u32> = Vec::with_capacity(len);
    let mut skipped: Vec<usize> = Vec::new();
    let mut i = 0;
    while i < len {
        if let Some(k) = skipped.iter().position(|&s| s == i) {
            skipped.swap_remove(k);
            i += 1;
            continue;
        }
        let mut code = data[i];
        if (L_BASE..L_BASE + L_COUNT).contains(&code)
            && i + 1 < len
            && (V_BASE..V_BASE + V_COUNT).contains(&data[i + 1])
        {
            let l_index = code - L_BASE;
            let v_index = data[i + 1] - V_BASE;
            code = S_BASE + (l_index * V_COUNT + v_index) * T_COUNT;
            i += 2;
            if i < len && T_BASE < data[i] && data[i] < T_BASE + T_COUNT {
                code += data[i] - T_BASE;
                i += 1;
            }
            output.push(code);
            continue;
        }
        if !is_first(code) {
            output.push(code);
            i += 1;
            continue;
        }
        let o = output.len();
        output.push(code);
        let mut i1 = i + 1;
        let mut comb = 0;
        while i1 < len {
            let code1 = data[i1];
            let comb1 = combining(code1);
            if comb != 0 {
                if comb1 == 0 {
                    break;
                }
                if comb >= comb1 {
                    // Blocked.
                    i1 += 1;
                    continue;
                }
            }
            match compose(output[o], code1) {
                None => {
                    if comb1 == 0 {
                        break;
                    }
                    comb = comb1;
                    i1 += 1;
                }
                Some(composite) => {
                    output[o] = composite;
                    skipped.push(i1);
                    i1 += 1;
                    if !is_first(composite) {
                        break;
                    }
                }
            }
        }
        i += 1;
    }
    output
        .into_iter()
        .map(|c| char::from_u32(c).unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

/// `punycode_encode(text)` (RFC 3492): the basic code points, `-` if there were any, then
/// the deltas of the others as generalised variable-length integers.
fn punycode(text: &[char]) -> String {
    let base: String = text.iter().filter(|c| c.is_ascii()).collect();
    let mut extended: Vec<char> = text.iter().copied().filter(|c| !c.is_ascii()).collect();
    extended.sort_unstable();
    extended.dedup();
    let deltas = insertion_unsort(text, &extended);
    let encoded = generate_integers(base.len(), &deltas);
    if base.is_empty() {
        encoded
    } else {
        format!("{base}-{encoded}")
    }
}

/// `insertion_unsort(str, extended)` (section 3.2).
fn insertion_unsort(text: &[char], extended: &[char]) -> Vec<i128> {
    let mut oldchar: i128 = 0x80;
    let mut oldindex: i128 = -1;
    let mut result = Vec::new();
    for &c in extended {
        let char = i128::from(u32::from(c));
        let curlen = text.iter().filter(|&&x| x < c).count() as i128;
        let mut delta = (curlen + 1) * (char - oldchar);
        let (mut index, mut pos): (i128, i128) = (-1, -1);
        loop {
            // `selective_find(str, c, index, pos)`.
            loop {
                pos += 1;
                if pos == text.len() as i128 {
                    index = -1;
                    break;
                }
                let x = text[pos as usize];
                if x == c {
                    index += 1;
                    break;
                } else if x < c {
                    index += 1;
                }
            }
            if index == -1 {
                break;
            }
            delta += index - oldindex;
            result.push(delta - 1);
            oldindex = index;
            delta = 0;
        }
        oldchar = char;
    }
    result
}

/// `T(j, bias)`.
fn threshold(j: i128, bias: i128) -> i128 {
    (36 * (j + 1) - bias).clamp(1, 26)
}

const DIGITS: &[u8; 36] = b"abcdefghijklmnopqrstuvwxyz0123456789";

/// `generate_generalized_integer(N, bias)` (section 3.3).
fn generalized_integer(mut n: i128, bias: i128, out: &mut String) {
    let mut j = 0;
    loop {
        let t = threshold(j, bias);
        if n < t {
            out.push(char::from(DIGITS[n as usize]));
            return;
        }
        out.push(char::from(DIGITS[(t + (n - t) % (36 - t)) as usize]));
        n = (n - t) / (36 - t);
        j += 1;
    }
}

/// `adapt(delta, first, numchars)` (section 3.4).
fn adapt(mut delta: i128, first: bool, numchars: i128) -> i128 {
    delta /= if first { 700 } else { 2 };
    delta += delta / numchars;
    let mut divisions = 0;
    while delta > 455 {
        delta /= 35;
        divisions += 36;
    }
    divisions + (36 * delta / (delta + 38))
}

/// `generate_integers(baselen, deltas)`.
fn generate_integers(baselen: usize, deltas: &[i128]) -> String {
    let mut out = String::new();
    let mut bias = 72;
    for (points, &delta) in deltas.iter().enumerate() {
        generalized_integer(delta, bias, &mut out);
        bias = adapt(delta, points == 0, (baselen + points + 1) as i128);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::encode;

    /// `tests/data/urllib_idna.json`, generated by `tools/gen_idna_tables.py --vectors` from
    /// the frozen upstream's interpreter: what `s.encode("idna")` returns (or raises, as
    /// `!Class: str`) for random strings, and FNV-1a digests, per block of 4096 code points,
    /// of the results for `"a" + c + "b"` and `"\u05d0" + c + "\u05d0"` for every `c`.
    const VECTORS: &str = include_str!("../../../tests/data/urllib_idna.json");

    fn result(s: &str) -> String {
        match encode(s) {
            Ok(r) => r,
            Err(e) => format!("!{}: {}", e.class, e.message),
        }
    }

    fn fnv(mut h: u64, bytes: &[u8]) -> u64 {
        for &b in bytes {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x100_0000_01B3);
        }
        h
    }

    #[test]
    fn strings_encode_as_the_idna_codec_encodes_them() {
        let v: serde_json::Value = serde_json::from_str(VECTORS).unwrap();
        let mut failures = Vec::new();
        for case in v["cases"].as_array().unwrap() {
            let input = case[0].as_str().unwrap();
            let expected = case[1].as_str().unwrap();
            let got = result(input);
            if got != expected {
                failures.push(format!("{input:?}: got {got:?}, upstream {expected:?}"));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn every_code_point_encodes_as_the_idna_codec_encodes_it() {
        let v: serde_json::Value = serde_json::from_str(VECTORS).unwrap();
        let blocks = v["blocks"].as_array().unwrap();
        let mut failures = Vec::new();
        for (b, expected) in blocks.iter().enumerate() {
            let mut h = 0xCBF2_9CE4_8422_2325;
            for c in (b as u32 * 0x1000..(b as u32 + 1) * 0x1000).filter_map(char::from_u32) {
                for s in [format!("a{c}b"), format!("\u{5d0}{c}\u{5d0}")] {
                    h = fnv(h, format!("{}\n", result(&s)).as_bytes());
                }
            }
            if format!("{h:016x}") != expected.as_str().unwrap() {
                failures.push(format!("block {:#x}", b * 0x1000));
            }
        }
        assert!(
            failures.is_empty(),
            "differing blocks: {}",
            failures.join(", ")
        );
    }
}
