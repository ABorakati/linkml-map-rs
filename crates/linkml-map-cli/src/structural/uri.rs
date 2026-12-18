//! `linkml_runtime`'s `URIorCURIE.is_valid` (`utils/metamodelcore.py`), with the RFC 3986 /
//! CURIE regular expressions of `utils/uri_validator.py`.
//!
//! The normaliser needs it because `ReferenceValidator` records a key a class does not
//! declare as a `ValidationResult` whose `predicate` is a `NodeId` (a `URIorCURIE`): in
//! linkml-runtime's default strict mode, a key that is not a valid URI or CURIE raises
//! `ValueError` there, and the whole normalisation is abandoned.

use linkml_map_schemaview::uri_validator::{is_valid_uri, validate_curie};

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
    if !validate_curie(v) {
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
    is_valid_uri(v) || is_curie(v)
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
