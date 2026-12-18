//! `linkml_runtime/utils/uri_validator.py`: the RFC 3986 URI, relative-reference and CURIE
//! regular expressions that `URI.is_valid` and `URIorCURIE.is_valid`
//! (`utils/metamodelcore.py`) match a value against.

use std::sync::OnceLock;

use regex::Regex;

struct Patterns {
    uri: Regex,
    relative_ref: Regex,
    curie: Regex,
}

// gate:internal — the module serves the schema loader and the CLI's structural checks.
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
pub fn py_full_match(re: &Regex, s: &str) -> bool {
    re.is_match(s) || s.strip_suffix('\n').is_some_and(|t| re.is_match(t))
}

/// `validate_uri(v)`: `v` is an absolute URI.
pub fn validate_uri(v: &str) -> bool {
    py_full_match(&patterns().uri, v)
}

/// `validate_uri_reference(v)`: `v` is a relative reference.
pub fn validate_uri_reference(v: &str) -> bool {
    py_full_match(&patterns().relative_ref, v)
}

/// `validate_curie(v)`: `v` matches the CURIE pattern.
pub fn validate_curie(v: &str) -> bool {
    py_full_match(&patterns().curie, v)
}

/// `URI.is_valid(v)` of a `str`: an absolute URI or a relative reference.
pub fn is_valid_uri(v: &str) -> bool {
    validate_uri(v) || validate_uri_reference(v)
}
