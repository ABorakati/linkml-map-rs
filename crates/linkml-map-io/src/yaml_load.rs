//! YAML input with PyYAML `safe_load` semantics.
//!
//! Upstream reads every YAML *data* file with `yaml.safe_load`
//! (`loaders/data_loaders.py::YamlFileLoader`, `cli.py::_map_data_single`,
//! `utils/multi_file_transformer.py`), and transformation specifications the
//! same way (`transformer.py::load_transformer_specification`,
//! `utils/spec_merge.py`). PyYAML implements YAML **1.1**, so the scalars
//! resolve differently from a YAML 1.2 reader such as `serde_yaml`: `yes`/`on`
//! are booleans, `017` is the octal 15, `1_000` is 1000, `1:30` is 90, `~` is
//! null, `2024-01-01` is a `datetime.date`, while `1e3`, `0o7` and `1.0e20`
//! are strings.
//!
//! The documents are composed by a port of PyYAML's own pure-Python reader, scanner,
//! parser and composer (`linkml_map_core::pyyaml`), so the language accepted and the
//! text of every `yaml.YAMLError` (with its `in "<name>", line N, column M` marks) are
//! PyYAML's. The meaning of each scalar comes from PyYAML's implicit resolvers and
//! `SafeConstructor`, ported there too (`flatten_mapping` for `<<` merge keys
//! included).
//!
//! What a Python value becomes:
//!
//! * `datetime.date` / `datetime.datetime` are [`Value::Temporal`].
//! * Integers beyond `i64` are an exact [`Value::BigInt`].
//! * A mapping key that is not a string is kept as the text a JSON/YAML
//!   writer prints for it (`1`, `true`, `null`, `1.5`, `2024-01-01`).
//!   PARITY: upstream keeps the key's type, so PyYAML writes `1: a` where this
//!   port writes `'1': a`; `simplejson` converts the key to text just as here.
//!
//! `!!set` is a [`Value::Set`] of its keys. Not supported (PyYAML builds Python types
//! [`Value`] cannot hold): `!!binary`, `!!omap`, `!!pairs` (a `ConstructorError` here) and
//! recursive aliases.

pub use linkml_map_core::pyyaml::{Graph, GraphNode, LoadError, YamlSource};
use linkml_map_core::value::Value;

/// `list(yaml.safe_load_all(text))` of a `str`: one [`Value`] per document.
///
/// An empty stream has no documents (`safe_load("")` is `None`; callers decide).
///
/// # Errors
/// [`LoadError::Yaml`] (`Type: str(exc)`, marks naming `<unicode string>`) for anything
/// PyYAML raises as a `yaml.YAMLError`, and [`LoadError::Value`] for the plain Python
/// exceptions its constructors raise.
pub fn safe_load_all(text: &str) -> Result<Vec<Value>, LoadError> {
    linkml_map_core::pyyaml::safe_load_all(text, YamlSource::Str)
}

/// `yaml.safe_load(text)` of a `str`: the one document of the text, `None` (here
/// [`Value::Null`]) when it has none.
///
/// PARITY: PyYAML's `Composer.get_single_node` composes the first document, then
/// requires the end of the stream, and only then constructs the document. So a
/// second document (a trailing `---` included) is a `ComposerError` ("expected a
/// single document in the stream"), a `yaml.YAMLError`, even when constructing the
/// first document would have raised a plain Python exception.
///
/// # Errors
/// As [`safe_load_all`], plus [`LoadError::Yaml`] for a second document.
pub fn safe_load(text: &str) -> Result<Value, LoadError> {
    linkml_map_core::pyyaml::safe_load(text, YamlSource::Str)
}

/// `with open(path) as f: yaml.safe_load(f)`: `text` is the file's contents and `name`
/// the path as upstream passed it to `open()` (`f.name`), which the error marks print.
///
/// `open()` reads with universal newlines, so `\r\n` and a lone `\r` become `\n`
/// before PyYAML sees them.
///
/// # Errors
/// As [`safe_load`].
pub fn safe_load_file(text: &str, name: &str) -> Result<Value, LoadError> {
    linkml_map_core::pyyaml::safe_load(&universal_newlines(text), YamlSource::Stream(name))
}

/// `with open(path) as f: yaml.safe_load(f)` as a [`Graph`] of Python objects (aliased
/// collections shared, mapping keys typed); see [`safe_load_file`].
///
/// # Errors
/// As [`safe_load`].
// gate:internal — spec validation helper, not part of the binding-consumed surface.
pub fn safe_load_graph_file(text: &str, name: &str) -> Result<Graph, LoadError> {
    linkml_map_core::pyyaml::safe_load_graph(&universal_newlines(text), YamlSource::Stream(name))
}

/// `list(yaml.safe_load_all(f))` of an open file; see [`safe_load_file`].
///
/// # Errors
/// As [`safe_load_all`].
pub fn safe_load_all_file(text: &str, name: &str) -> Result<Vec<Value>, LoadError> {
    linkml_map_core::pyyaml::safe_load_all(&universal_newlines(text), YamlSource::Stream(name))
}

/// Text as `open()` in text mode hands it over: `\r\n` and a lone `\r` become `\n`.
fn universal_newlines(text: &str) -> std::borrow::Cow<'_, str> {
    if text.contains('\r') {
        text.replace("\r\n", "\n").replace('\r', "\n").into()
    } else {
        text.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(text: &str) -> Value {
        let mut docs = safe_load_all(text).unwrap();
        assert_eq!(docs.len(), 1, "{text:?}");
        docs.remove(0)
    }

    fn json(v: &Value) -> String {
        serde_json::to_string(v).unwrap()
    }

    #[test]
    fn scalars_resolve_as_pyyaml() {
        let v = load(
            "a: 1.0e20\nb: yes\nc: 0o7\nd: 2024-01-01\ne: ~\nf: .inf\ng: 017\nh: 1_000\ni: 1:30\n\
             j: '017'\nk: \"yes\"\nl: |\n  017\nm:\n",
        );
        assert_eq!(
            json(&v),
            r#"{"a":"1.0e20","b":true,"c":"0o7","d":"2024-01-01","e":null,"f":null,"g":15,"h":1000,"i":90,"j":"017","k":"yes","l":"017\n","m":null}"#
        );
        let Value::Map(m) = &v else { panic!() };
        assert!(matches!(m["d"], Value::Temporal(_)));
        assert!(matches!(m["f"], Value::Float(f) if f.is_infinite()));
    }

    #[test]
    fn merge_keys_follow_flatten_mapping() {
        let v = load(
            "base: &b {x: 1, y: 2}\nover: &o {y: 3, z: 4}\n\
             m1: {<<: *b, y: 9}\nm2: {<<: [*b, *o]}\nm3: {a: 0, <<: *b}\nq: {'<<': 5}\n",
        );
        assert_eq!(
            json(&v),
            r#"{"base":{"x":1,"y":2},"over":{"y":3,"z":4},"m1":{"x":1,"y":9},"m2":{"y":2,"z":4,"x":1},"m3":{"x":1,"y":2,"a":0},"q":{"<<":5}}"#
        );
    }

    #[test]
    fn non_string_keys_become_text_and_collections_fail() {
        assert_eq!(
            json(&load("{1: a, true: b, ~: c, 1.5: d, 2024-01-01: e}")),
            r#"{"1":"a","true":"b","null":"c","1.5":"d","2024-01-01":"e"}"#
        );
        assert!(matches!(
            safe_load_all("? [1, 2]\n: x\n"),
            Err(LoadError::Yaml(_))
        ));
    }

    #[test]
    fn documents_bom_and_newlines() {
        assert_eq!(safe_load_all("").unwrap(), Vec::<Value>::new());
        assert_eq!(safe_load_all("a: 1\n---\nb: 2\n").unwrap().len(), 2);
        assert_eq!(
            json(&load("\u{feff}a: 1\r\nb: 2\rc: 3\n")),
            r#"{"a":1,"b":2,"c":3}"#
        );
        // Reader.NON_PRINTABLE
        assert!(matches!(
            safe_load_all("a: \u{1}\n"),
            Err(LoadError::Yaml(_))
        ));
    }

    #[test]
    fn errors_are_classified_like_python_exceptions() {
        // Scanner / parser errors are YAMLError (the CLI then tries JSON).
        assert!(matches!(
            safe_load_all("a: [1, 2\n"),
            Err(LoadError::Yaml(_))
        ));
        assert!(matches!(
            safe_load_all("a: !custom 1\n"),
            Err(LoadError::Yaml(_))
        ));
        // ValueError from the timestamp constructor is not.
        assert!(matches!(
            safe_load_all("a: 2024-13-45\n"),
            Err(LoadError::Value(_))
        ));
    }

    /// `yaml.safe_load`: one document or none; a second one is a `ComposerError`
    /// (a `YAMLError`), even when the first would raise a `ValueError`.
    #[test]
    fn safe_load_takes_exactly_one_document() {
        assert_eq!(safe_load("").unwrap(), Value::Null);
        assert_eq!(safe_load("# only a comment\n").unwrap(), Value::Null);
        assert_eq!(json(&safe_load("---\na: 1\n...\n").unwrap()), r#"{"a":1}"#);
        for text in [
            "a: 1\n---\nb: 2\n",
            "a: 1\n---\n",
            "a: 2024-13-45\n---\nb: 1\n",
        ] {
            assert!(
                matches!(safe_load(text), Err(LoadError::Yaml(_))),
                "{text:?}"
            );
        }
        assert!(matches!(
            safe_load("a: 2024-13-45\n"),
            Err(LoadError::Value(_))
        ));
    }

    /// PyYAML's `scan_plain` stops a plain scalar at a tab, which starts no token;
    /// quoted and block scalars and comments may hold tabs.
    #[test]
    fn a_tab_in_a_plain_scalar_is_a_scanner_error() {
        for text in [
            "k: a\tb\n",
            "id\ta\nr1\tx\n",
            "- a\n-\tb\n",
            "k: a\n  \tb\n",
        ] {
            assert!(
                matches!(safe_load_all(text), Err(LoadError::Yaml(_))),
                "{text:?}"
            );
        }
        assert_eq!(json(&load("k: 'a\tb'\n")), r#"{"k":"a\tb"}"#);
        assert_eq!(json(&load("k: |\n  a\tb\n")), r#"{"k":"a\tb\n"}"#);
        assert_eq!(json(&load("k: a # c\td\n")), r#"{"k":"a"}"#);
    }

    // `yaml.safe_load('a: !!timestamp "2024-01-01\\n"')` is
    // `{'a': datetime.date(2024, 1, 1)}`: `timestamp_regexp` ends in `$`, which
    // also matches before a final newline. Two newlines do not match.
    #[test]
    fn tagged_timestamp_may_end_in_one_newline() {
        let Value::Map(map) = load("a: !!timestamp \"2024-01-01\\n\"\n") else {
            panic!("expected a mapping");
        };
        match &map["a"] {
            Value::Temporal(t) => assert_eq!(t.repr(), "datetime.date(2024, 1, 1)"),
            other => panic!("expected a date, got {other:?}"),
        }
        assert!(matches!(
            safe_load_all("a: !!timestamp \"2024-01-01\\n\\n\"\n"),
            Err(LoadError::Value(_))
        ));
    }
}
