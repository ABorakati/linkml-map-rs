//! What linkml-runtime's `SchemaView(source)` does with the string it is given before the
//! schema is indexed: `load_schema_wrap(source)` (`utils/schemaview.py` L208-215), i.e.
//! `YAMLLoader().load(source, target_class=SchemaDefinition)`.
//!
//! * `hbreader.hbread` (via `Loader._read_source`, `loaders/loader_root.py` L163-193) takes a
//!   string for the document itself, not a location, when `default_str_tester` says so: it
//!   is blank, or holds a newline, carriage return, tab, double space or quote
//!   ([`is_schema_text`]). An empty string is a location `hbopen` cannot open
//!   (`AssertionError: Programming error in file type detection logic`).
//! * `Loader._construct_target_class` (L139-161) builds nothing from a falsy document
//!   (`Loader.load` then raises `ValueError: Result is not an instance of BaseModel or
//!   YAMLRoot: <class 'NoneType'>`), a `SchemaDefinition` from each item of a list (so a
//!   list fails), and refuses a scalar (`ValueError: Unexpected type <value>`).
//! * `SchemaDefinition(**data)` refuses a key that is not a `str` or not one of its fields,
//!   then its `__post_init__` (`linkml_model/meta.py`) requires `name` and `id`, and checks
//!   that the name is an NCName (`File "<name>", line L, col C: <name>: Not a valid NCName`)
//!   and the id a URI.
//!
//! A missing name or id is reported through `MissingRequiredField`, which
//! `linkml.utils.rawloader` replaces when it is imported (`linkml/utils/rawloader.py`
//! L21-30): the field is then named `SchemaDefinition.<field>`, and a missing name is taken
//! from the end of the id. `linkml_map.validator` imports it (through
//! `JsonSchemaGenerator`), so the patch holds from the first time a command reaches the
//! validator: see [`note_rawloader_imported`].
//!
//! [`crate::pyinit`] builds the `SchemaDefinition` as linkml-runtime does, with the
//! exceptions it raises.

use std::sync::atomic::{AtomicBool, Ordering};

use linkml_map_core::schema::imports::{Fetched, fetch_url};

/// Whether `linkml.utils.rawloader` has been imported (see the module documentation).
static RAWLOADER_IMPORTED: AtomicBool = AtomicBool::new(false);

/// Record that the command has imported `linkml_map.validator`, and with it
/// `linkml.utils.rawloader`, whose `SchemaDefinition.MissingRequiredField` holds from then on.
// gate:internal — CLI step ordering, not part of the binding-consumed surface.
pub fn note_rawloader_imported() {
    RAWLOADER_IMPORTED.store(true, Ordering::Relaxed);
}

pub(crate) fn rawloader_imported() -> bool {
    RAWLOADER_IMPORTED.load(Ordering::Relaxed)
}

/// Whether the command reads a schema's imports only once `linkml.utils.rawloader` has been
/// imported.
static IMPORTS_AFTER_RAWLOADER: AtomicBool = AtomicBool::new(false);

/// Record that the command reads the imports closure of the schemas it loads only after it
/// has imported `linkml_map.validator`: `SchemaView` reads it lazily, and `map-data` and
/// `compile` first need it in `_pre_flight_validate`, while this port loads it with the root.
// gate:internal — CLI step ordering, not part of the binding-consumed surface.
pub fn note_imports_load_after_rawloader() {
    IMPORTS_AFTER_RAWLOADER.store(true, Ordering::Relaxed);
}

/// Whether an import is loaded with `rawloader`'s patch in place.
pub(crate) fn imports_rawloader() -> bool {
    rawloader_imported() || IMPORTS_AFTER_RAWLOADER.load(Ordering::Relaxed)
}

/// An exception linkml-runtime raises while loading a schema, as `Type: str(exc)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaPyError(pub String);

impl SchemaPyError {
    fn new(class: &str, message: impl std::fmt::Display) -> Self {
        SchemaPyError(format!("{class}: {message}"))
    }
}

impl std::fmt::Display for SchemaPyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SchemaPyError {}

/// `str(exc)` of an exception rendered as `Type: str(exc)`.
pub fn py_exception_str(rendered: &str) -> &str {
    rendered.split_once(": ").map_or(rendered, |(_, rest)| rest)
}

/// `hbreader.default_str_tester(source)`: the string is the document itself, not a file name
/// or URL.
pub fn is_schema_text(source: &str) -> bool {
    // `str.strip()` also strips the separators U+001C..U+001F.
    source
        .chars()
        .all(|c| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
        || ['\r', '\n', '\t', '"', '\'']
            .iter()
            .any(|c| source.contains(*c))
        || source.contains("  ")
}

/// `hbreader.detect_type(source)` is `HBType.URL`: a string that is not the document
/// ([`is_schema_text`]) and holds `://` is opened with `urlopen`, not as a file.
// gate:internal — schema loading helper, not part of the binding-consumed surface.
pub fn is_schema_url(source: &str) -> bool {
    !is_schema_text(source) && source.contains("://")
}

/// `urlopen(Request(quote(url, '/:')))` of `hbopen`'s URL branch and its `read()`: see
/// [`fetch_url`], whose `urllib` port refuses a URL without a scheme (`ValueError: unknown url
/// type: ...`), a scheme no handler opens (`URLError`) and an `http` request without a host
/// as `urllib` does.
pub(crate) fn open_url(url: &str) -> Result<Fetched, SchemaPyError> {
    fetch_url(url).map_err(|e| SchemaPyError::new(e.class, e.message))
}

/// `hbread("")`: `detect_type` takes the empty string for data, which `hbopen` then cannot
/// open.
pub(crate) fn empty_source_error() -> SchemaPyError {
    SchemaPyError::new(
        "AssertionError",
        "Programming error in file type detection logic",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `hbreader.default_str_tester`.
    #[test]
    fn text_is_told_from_a_location() {
        for (s, want) in [
            ("schema.yaml", false),
            ("https://example.org/s", false),
            ("{'name': 'https://x'}", true),
            ("a  b", true),
            ("a b", false),
            ("", true),
            ("  ", true),
            ("a\tb", true),
            ("say \"x\"", true),
        ] {
            assert_eq!(is_schema_text(s), want, "{s:?}");
        }
    }

    /// `hbopen`'s URL branch refuses these (expected values from upstream).
    #[test]
    fn urls_urllib_cannot_open() {
        assert!(is_schema_url("https://example.org/s"));
        assert!(!is_schema_url("{'name': 'https://x'}"));
        assert!(!is_schema_url("schema.yaml"));
        for (url, want) in [
            (
                "id: https://example.org/t",
                "urllib.error.URLError: <urlopen error unknown url type: id>",
            ),
            ("a/b://c", "ValueError: unknown url type: 'a/b://c'"),
            ("://x", "ValueError: unknown url type: '://x'"),
            (
                "foo://bar",
                "urllib.error.URLError: <urlopen error unknown url type: foo>",
            ),
            (
                "http:///x",
                "urllib.error.URLError: <urlopen error no host given>",
            ),
            // `DataHandler`, `FTPHandler` and `FileHandler` (`quote` has made the `,` `%2C`).
            (
                "data://text/plain,abc",
                "ValueError: not enough values to unpack (expected 2, got 1)",
            ),
            (
                "ftp:///x.yaml",
                "urllib.error.URLError: <urlopen error ftp error: no host given>",
            ),
            // The file is `stat`ed before the host is looked at.
            (
                "file://127.0.0.2/",
                "urllib.error.URLError: <urlopen error file not on local host>",
            ),
            (
                "file:///nonexistent/x.yaml",
                "urllib.error.URLError: <urlopen error [Errno 2] No such file or directory: \
                 '/nonexistent/x.yaml'>",
            ),
        ] {
            assert_eq!(
                open_url(url).map(|_| ()),
                Err(SchemaPyError(want.into())),
                "{url}"
            );
        }
    }

    fn check(text: &str) -> Result<(), String> {
        crate::pyinit::load_schema_definition(text, "<file>", false)
            .map(|_| ())
            .map_err(crate::pyinit::LoadError::into_message)
    }

    /// linkml-runtime 1.10 under linkml-map 0.6.0's lock, without `rawloader`.
    #[test]
    fn schema_documents_fail_as_linkml_runtime_does() {
        assert_eq!(
            check("{'name': 'https://example.org/x'}"),
            Err(
                "ValueError: File \"<file>\", line 1, col 10: https://example.org/x: Not a \
                 valid NCName"
                    .into()
            )
        );
        assert_eq!(
            check("{'name': 'abc'}"),
            Err("ValueError: id must be supplied".into())
        );
        assert_eq!(check("{'id': 'http://x/y', 'name': 'n'}"), Ok(()));
        assert_eq!(
            check("['https://x']"),
            Err(
                "TypeError: linkml_runtime.linkml_model.meta.SchemaDefinition() argument \
                 after ** must be a mapping, not extended_str"
                    .into()
            )
        );
        assert_eq!(
            check("'https://x'"),
            Err("ValueError: Unexpected type https://x".into())
        );
        assert_eq!(
            check("{'a': 1, 'name': 'https://x'}"),
            Err(
                "TypeError: SchemaDefinition.__init__() got an unexpected keyword argument 'a'"
                    .into()
            )
        );
        assert_eq!(
            check("{1: 'https://x'}"),
            Err("TypeError: keywords must be strings".into())
        );
        assert_eq!(
            check("{'name': {'name': 'https://x'}}"),
            Err("KeyError: 0".into())
        );
        assert_eq!(
            check(" "),
            Err(
                "ValueError: Result is not an instance of BaseModel or YAMLRoot: <class \
                 'NoneType'>"
                    .into()
            )
        );
        assert_eq!(
            check("{'id': 'https://x'}"),
            Err("ValueError: name must be supplied".into())
        );
        assert_eq!(
            check("{'name': 'n1', 'id': 'not a uri'}"),
            Err("ValueError: 'not a uri': is not a valid URI".into())
        );
        assert_eq!(
            check("{'name': 'n1', 'id': 5}"),
            Err("TypeError: expected string or bytes-like object, got 'extended_int'".into())
        );
        assert_eq!(
            check("{'name': 5}"),
            Err("TypeError: 'extended_int' object is not subscriptable".into())
        );
        assert_eq!(check("{'name': '', 'id': 'h://x'}"), Ok(()));
        assert_eq!(
            check("[{'id': 'http://x', 'name': 'a'}]"),
            Err(
                "ValueError: Result is not an instance of BaseModel or YAMLRoot: <class \
                 'list'>"
                    .into()
            )
        );
    }
}
