//! `linkml_runtime`'s `URIorCURIE.is_valid` (`utils/metamodelcore.py`), with the RFC 3986 /
//! CURIE regular expressions of `utils/uri_validator.py`.
//!
//! The normaliser needs it because `ReferenceValidator` records a key a class does not
//! declare as a `ValidationResult` whose `predicate` is a `NodeId` (a `URIorCURIE`): in
//! linkml-runtime's default strict mode, a key that is not a valid URI or CURIE raises
//! `ValueError` there, and the whole normalisation is abandoned.

use std::sync::OnceLock;

use regex::Regex;

struct Patterns {
    uri: Regex,
    relative_ref: Regex,
    curie: Regex,
}

/// The patterns of `uri_validator.py`, composed the same way (`re.VERBOSE`), without the
/// named groups.
fn patterns() -> &'static Patterns {
    static PATTERNS: OnceLock<Patterns> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        let digit = "[0-9]";
        let alpha = "[A-Za-z]";
        let hexdig = "[0-9A-Fa-f]";
        let pct_encoded = format!("% {hexdig} {hexdig}");
        let unreserved = format!(r"(?: {alpha} | {digit} | \- | \. | _ | ~ )");
        let sub_delims = r"(?: ! | \$ | & | ' | \( | \) | \* | \+ | , | ; | = )";
        let pchar = format!("(?: {unreserved} | {pct_encoded} | {sub_delims} | : | @ )");
        let dec_octet = format!(
            "(?: {digit} | [1-9] {digit} | 1 {digit}{{2}} | 2 [0-4] {digit} | 25 [0-5] )"
        );
        let ipv4 = format!(r"{dec_octet} \. {dec_octet} \. {dec_octet} \. {dec_octet}");
        let h16 = format!("(?: {hexdig} ){{1,4}}");
        let ls32 = format!("(?: (?: {h16} : {h16} ) | {ipv4} )");
        let ipv6 = format!(
            "(?: (?: {h16} : ){{6}} {ls32} \
               | :: (?: {h16} : ){{5}} {ls32} \
               | (?: {h16} )? :: (?: {h16} : ){{4}} {ls32} \
               | (?: (?: {h16} : ) {h16} )? :: (?: {h16} : ){{3}} {ls32} \
               | (?: (?: {h16} : ){{1,2}} {h16} )? :: (?: {h16} : ){{2}} {ls32} \
               | (?: (?: {h16} : ){{1,3}} {h16} )? :: {h16} : {ls32} \
               | (?: (?: {h16} : ){{1,4}} {h16} )? :: {ls32} \
               | (?: (?: {h16} : ){{1,5}} {h16} )? :: {h16} \
               | (?: (?: {h16} : ){{1,6}} {h16} )? :: )"
        );
        let ipvfuture = format!(r"v {hexdig}+ \. (?: {unreserved} | {sub_delims} | : )+");
        let ip_literal = format!(r"\[ (?: {ipv6} | {ipvfuture} ) \]");
        let reg_name = format!("(?: {unreserved} | {pct_encoded} | {sub_delims} )*");
        let segment = format!("{pchar}*");
        let segment_nz = format!("{pchar}+");
        let segment_nz_nc = format!("(?: {unreserved} | {pct_encoded} | {sub_delims} | @ )+");
        let scheme = format!(r"(?: {alpha} (?: {alpha} | {digit} | \+ | \- | \. )* )");
        let userinfo = format!("(?: (?: {unreserved} | {pct_encoded} | {sub_delims} | : )* )");
        let host = format!("(?: {ip_literal} | {ipv4} | {reg_name} )");
        let port = format!("(?: ( {digit} )* )");
        let authority = format!("(?: (?: {userinfo} @)? {host} (?: : {port} )? )");
        let path_abempty = format!("( / {segment} )*");
        let path_absolute = format!("( / (?: {segment_nz} (?: / {segment} )* )? )");
        let path_noscheme = format!("( {segment_nz_nc} (?: / {segment} )* )");
        let path_rootless = format!("( {segment_nz} (?: / {segment} )* )");
        let path_empty = "";
        let query = format!(r"(?: (?: {pchar} | / | \? )* )");
        let fragment = query.clone();
        let hier_part = format!(
            "(?: (?: // {authority} {path_abempty} ) | {path_absolute} | {path_rootless} | {path_empty} )"
        );
        let uri = format!(r"(?: {scheme} : {hier_part} (?: \? {query} )? (?: \# {fragment} )? )");
        let relative_ref = format!(
            r"(?: (?: (?: // {authority} (?: {path_abempty} ) ) | (?: {path_absolute} ) | (?: {path_noscheme} ) | (?: {path_empty} ) ) (?: \? {query} )? (?: \# {fragment} )? )"
        );
        let ncname_char = r"(?: [A-Za-z] | [0-9] | \. | \- | _ )";
        let prefix = format!("(?: {alpha} | _ ) (?: {ncname_char} )*");
        let curie = format!("(?: (?: (?: {prefix} )? : )? {relative_ref} )");
        let full = |p: &str| Regex::new(&format!("(?x)^{p}$")).expect("uri_validator pattern");
        Patterns {
            uri: full(&uri),
            relative_ref: full(&relative_ref),
            curie: full(&curie),
        }
    })
}

/// `pattern.match(s)` of a pattern `^...$`: Python's `$` also matches before a final
/// newline.
fn py_full_match(re: &Regex, s: &str) -> bool {
    re.is_match(s) || s.strip_suffix('\n').is_some_and(|t| re.is_match(t))
}

/// `rdflib.namespace.is_ncname` (the prefix of a string the CURIE pattern accepted, so
/// ASCII apart from a final newline).
fn is_ncname(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    let start = |c: char| c == '_' || c.is_ascii_alphabetic();
    start(first)
        && chars.all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(c, '\u{B7}' | '\u{387}' | '-' | '.' | '_' | '%' | '(' | ')')
        })
}

/// `URIorCURIE.is_curie(v)` (no namespace manager).
fn is_curie(v: &str) -> bool {
    if !py_full_match(&patterns().curie, v) {
        return false;
    }
    if v.contains(':') && !v.contains("://") {
        let ns = v.split_once(':').map_or(v, |(ns, _)| ns);
        // `NCName.is_valid(ns)`: the empty prefix is valid.
        return ns.is_empty() || is_ncname(ns);
    }
    false
}

/// `URIorCURIE.is_valid(v)` of a `str`.
pub fn is_uri_or_curie(v: &str) -> bool {
    let p = patterns();
    py_full_match(&p.uri, v) || py_full_match(&p.relative_ref, v) || is_curie(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Expected values from `URIorCURIE.is_valid` under linkml-runtime 1.12.1.
    #[test]
    fn matches_linkml_runtime() {
        for (v, want) in [
            ("foo", true),
            ("foo bar", false),
            ("a:b c", false),
            ("x:y", true),
            ("http://example.org/a b", false),
            ("http://example.org/a", true),
            ("", true),
            ("1abc", true),
            ("1a:b", false),
            ("_:b", true),
            ("ex:a\n", true),
            ("a\nb", false),
            ("é", false),
            ("[x]", false),
            ("a#b", true),
            ("a{b}", false),
            ("%zz", false),
            ("%41", true),
            ("http://[::1]/", true),
            ("http://[::g]/", false),
        ] {
            assert_eq!(is_uri_or_curie(v), want, "{v:?}");
        }
    }
}
