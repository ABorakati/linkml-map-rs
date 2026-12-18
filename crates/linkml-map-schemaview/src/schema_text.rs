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
//! The checks of the other fields are the loader's own (see [`crate::SchemaViewProvider`]).

use std::sync::atomic::{AtomicBool, Ordering};

use linkml_map_core::pyfmt::py_float_repr;
use linkml_map_core::pyyaml::{Graph, GraphNode, YamlSource, safe_load_graph};
use linkml_map_core::schema::imports::{Fetched, exception_class, fetch_url, url_quote};
use linkml_map_core::value::Value;

use crate::uri_validator::is_valid_uri;

/// Whether `linkml.utils.rawloader` has been imported (see the module documentation).
static RAWLOADER_IMPORTED: AtomicBool = AtomicBool::new(false);

/// Record that the command has imported `linkml_map.validator`, and with it
/// `linkml.utils.rawloader`, whose `SchemaDefinition.MissingRequiredField` holds from then on.
// gate:internal — CLI step ordering, not part of the binding-consumed surface.
pub fn note_rawloader_imported() {
    RAWLOADER_IMPORTED.store(true, Ordering::Relaxed);
}

fn rawloader_imported() -> bool {
    RAWLOADER_IMPORTED.load(Ordering::Relaxed)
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

/// `urlopen(Request(quote(url, '/:')))` of `hbopen`'s URL branch, as far as `urllib` decides
/// it before any request is sent: `Request` refuses a URL without a scheme
/// (`urllib/request.py` L330-332: `_splittype` matches `([^/:]+):(.*)`), and the opener has no
/// handler for a scheme other than `http`, `https`, `ftp`, `file` and `data`
/// (`OpenerDirector.open` falls through to `UnknownHandler`, L1405-1408), nor sends an `http`
/// request without a host (`AbstractHTTPHandler.do_request_`, L1290-1292). The request
/// itself is [`fetch_url`]'s.
///
/// PARITY (divergence): `ftp:` and `data:` URLs, which `urllib` opens, are handed to
/// [`fetch_url`] too, which cannot read them.
pub(crate) fn open_url(url: &str) -> Result<Fetched, SchemaPyError> {
    let quoted = url_quote(url);
    let Some((scheme, rest)) = quoted
        .split_once(':')
        .filter(|(scheme, _)| !scheme.is_empty() && !scheme.contains('/'))
    else {
        return Err(SchemaPyError::new(
            "ValueError",
            format!("unknown url type: '{quoted}'"),
        ));
    };
    let scheme = scheme.to_ascii_lowercase();
    if !matches!(scheme.as_str(), "http" | "https" | "ftp" | "file" | "data") {
        return Err(SchemaPyError::new(
            "urllib.error.URLError",
            format!("<urlopen error unknown url type: {scheme}>"),
        ));
    }
    // `_splithost`: the host is what follows `//` up to the next `/`, `#` or `?`.
    let host = rest
        .strip_prefix("//")
        .map(|r| r.split(['/', '#', '?']).next().unwrap_or(""));
    if matches!(scheme.as_str(), "http" | "https") && host.is_none_or(str::is_empty) {
        return Err(SchemaPyError::new(
            "urllib.error.URLError",
            "<urlopen error no host given>",
        ));
    }
    fetch_url(url).map_err(|message| {
        let class = exception_class(&message).unwrap_or("urllib.error.URLError");
        SchemaPyError::new(class, message)
    })
}

/// `hbread("")`: `detect_type` takes the empty string for data, which `hbopen` then cannot
/// open.
pub(crate) fn empty_source_error() -> SchemaPyError {
    SchemaPyError::new(
        "AssertionError",
        "Programming error in file type detection logic",
    )
}

/// The fields of linkml-runtime's `SchemaDefinition` dataclass, the keywords its `__init__`
/// takes (`dataclasses.fields(SchemaDefinition)`).
const SCHEMA_DEFINITION_FIELDS: &[&str] = &[
    "name",
    "id_prefixes",
    "id_prefixes_are_closed",
    "definition_uri",
    "local_names",
    "conforms_to",
    "implements",
    "instantiates",
    "extensions",
    "annotations",
    "description",
    "alt_descriptions",
    "title",
    "deprecated",
    "todos",
    "notes",
    "comments",
    "examples",
    "in_subset",
    "from_schema",
    "imported_from",
    "source",
    "in_language",
    "see_also",
    "deprecated_element_has_exact_replacement",
    "deprecated_element_has_possible_replacement",
    "aliases",
    "structured_aliases",
    "mappings",
    "exact_mappings",
    "close_mappings",
    "related_mappings",
    "narrow_mappings",
    "broad_mappings",
    "created_by",
    "contributors",
    "created_on",
    "last_updated_on",
    "modified_by",
    "status",
    "rank",
    "categories",
    "keywords",
    "id",
    "version",
    "imports",
    "license",
    "prefixes",
    "emit_prefixes",
    "default_curi_maps",
    "default_prefix",
    "default_range",
    "subsets",
    "types",
    "enums",
    "slots",
    "classes",
    "metamodel_version",
    "source_file",
    "source_file_date",
    "source_file_size",
    "generation_date",
    "slot_names_unique",
    "settings",
    "bindings",
];

/// The name `DupCheckYamlLoader` gives a value's type: its scalar constructors wrap a `str`,
/// `int` and `float` with their node's location.
fn loaded_type_name(graph: &Graph, node: usize) -> &'static str {
    match &graph.nodes[node] {
        GraphNode::Seq(_) => "list",
        GraphNode::Map(_) => "dict",
        GraphNode::Scalar(v) => match v {
            Value::Null => "NoneType",
            Value::Bool(_) => "bool",
            Value::Int(_) => "extended_int",
            Value::Float(_) => "extended_float",
            Value::Str(_) => "extended_str",
            Value::Temporal(t) => match t {
                linkml_map_core::temporal::Temporal::Date(_) => "datetime.date",
                linkml_map_core::temporal::Temporal::DateTime(_) => "datetime.datetime",
            },
            _ => "object",
        },
    }
}

/// `str(x)` of a loaded scalar.
fn py_str(value: &Value) -> String {
    match value {
        Value::Null => "None".to_owned(),
        Value::Bool(b) => if *b { "True" } else { "False" }.to_owned(),
        Value::Int(i) => i.to_string(),
        Value::Float(f) => py_float_repr(*f),
        Value::Str(s) => s.clone(),
        Value::Temporal(t) => t.to_string(),
        other => format!("{other:?}"),
    }
}

/// `bool(x)` of a loaded object.
fn truthy(graph: &Graph, node: usize) -> bool {
    match &graph.nodes[node] {
        GraphNode::Seq(items) => !items.is_empty(),
        GraphNode::Map(pairs) => !pairs.is_empty(),
        GraphNode::Scalar(v) => match v {
            Value::Null => false,
            Value::Bool(b) => *b,
            Value::Int(i) => *i != 0,
            Value::Float(f) => *f != 0.0,
            Value::Str(s) => !s.is_empty(),
            _ => true,
        },
    }
}

/// `is_empty(v)` (`utils/formatutils.py`): `None`, or an empty `dict` or `list`.
fn is_empty(graph: &Graph, node: Option<usize>) -> bool {
    match node.map(|n| &graph.nodes[n]) {
        None | Some(GraphNode::Scalar(Value::Null)) => true,
        Some(GraphNode::Seq(items)) => items.is_empty(),
        Some(GraphNode::Map(pairs)) => pairs.is_empty(),
        Some(GraphNode::Scalar(_)) => false,
    }
}

/// `rdflib.namespace.is_ncname(name)` of a non-empty `str`.
///
/// PARITY (approximation): the Unicode general categories rdflib reads are approximated by
/// Rust's `Alphabetic` and `Numeric` properties outside ASCII.
fn is_ncname(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first == '_' || first.is_alphabetic())
        && chars.all(|c| {
            c.is_alphanumeric()
                || matches!(c, '\u{B7}' | '\u{387}' | '-' | '.' | '_' | '%' | '(' | ')')
        })
}

/// `File "<name>", line L, col C: ` of a loaded scalar (`TypedNode.yaml_loc`).
fn yaml_loc(graph: &Graph, node: usize, mark_name: &str) -> String {
    let (line, column) = graph.marks[node];
    format!(
        "File \"{mark_name}\", line {}, col {}: ",
        line + 1,
        column + 1
    )
}

/// Check `text`, a schema document that loads as YAML, as `Loader.load(text,
/// target_class=SchemaDefinition)` does up to its name and id (see the module
/// documentation). `mark_name` is the name the YAML stream had: the file's base name, or
/// `<file>` for text given in place of a location.
///
/// Returns the name `rawloader` gives a schema with none (the end of its id).
///
/// # Errors
/// The exception linkml-runtime raises.
pub(crate) fn check_schema_document(
    text: &str,
    mark_name: &str,
) -> Result<Option<String>, SchemaPyError> {
    // The YAML itself has been checked: a document that does not load is left to the loader.
    let Ok(graph) = safe_load_graph(text, YamlSource::Stream(mark_name)) else {
        return Ok(None);
    };
    let none_result = || {
        SchemaPyError::new(
            "ValueError",
            "Result is not an instance of BaseModel or YAMLRoot: <class 'NoneType'>",
        )
    };
    let Some(root) = graph.root.filter(|&r| truthy(&graph, r)) else {
        return Err(none_result());
    };
    match &graph.nodes[root] {
        GraphNode::Map(pairs) => check_schema_definition(&graph, pairs, mark_name),
        GraphNode::Seq(items) => {
            // `[SchemaDefinition(**as_dict(x)) for x in data]`, then `load` refuses the list.
            for &item in items {
                match &graph.nodes[item] {
                    GraphNode::Map(pairs) => {
                        check_schema_definition(&graph, pairs, mark_name)?;
                    }
                    _ => {
                        return Err(SchemaPyError::new(
                            "TypeError",
                            format!(
                                "linkml_runtime.linkml_model.meta.SchemaDefinition() argument \
                                 after ** must be a mapping, not {}",
                                loaded_type_name(&graph, item)
                            ),
                        ));
                    }
                }
            }
            Err(SchemaPyError::new(
                "ValueError",
                "Result is not an instance of BaseModel or YAMLRoot: <class 'list'>",
            ))
        }
        GraphNode::Scalar(value) => Err(SchemaPyError::new(
            "ValueError",
            format!("Unexpected type {}", py_str(value)),
        )),
    }
}

/// `SchemaDefinition(**data)` up to its name and id.
fn check_schema_definition(
    graph: &Graph,
    pairs: &[(usize, usize)],
    mark_name: &str,
) -> Result<Option<String>, SchemaPyError> {
    let key = |k: usize| match &graph.nodes[k] {
        GraphNode::Scalar(Value::Str(s)) => Some(s.as_str()),
        _ => None,
    };
    // The keywords are unpacked (each must be a `str`) before any is matched to a field.
    if pairs.iter().any(|&(k, _)| key(k).is_none()) {
        return Err(SchemaPyError::new("TypeError", "keywords must be strings"));
    }
    if let Some(unknown) = pairs
        .iter()
        .filter_map(|&(k, _)| key(k))
        .find(|k| !SCHEMA_DEFINITION_FIELDS.contains(k))
    {
        return Err(SchemaPyError::new(
            "TypeError",
            format!("SchemaDefinition.__init__() got an unexpected keyword argument '{unknown}'"),
        ));
    }
    let field = |name: &str| {
        pairs
            .iter()
            .rev()
            .find(|&&(k, _)| key(k) == Some(name))
            .map(|&(_, v)| v)
    };
    let patched = rawloader_imported();
    let missing = |field: &str| {
        SchemaPyError::new(
            "ValueError",
            if patched {
                format!("SchemaDefinition.{field} must be supplied")
            } else {
                format!("{field} must be supplied")
            },
        )
    };

    let (name, id) = (field("name"), field("id"));
    let mut derived = None;
    if is_empty(graph, name) {
        // `rawloader.mrf`: a schema with an id is named after its last segment.
        match id.filter(|&i| patched && truthy(graph, i)) {
            Some(i) => match &graph.nodes[i] {
                GraphNode::Scalar(Value::Str(id)) => {
                    let name = id.replace('#', "/");
                    let name = name.rsplit('/').next().unwrap_or_default().to_owned();
                    check_ncname_text(&name, "")?;
                    derived = Some(name);
                }
                _ => {
                    return Err(SchemaPyError::new(
                        "AttributeError",
                        format!(
                            "'{}' object has no attribute 'replace'",
                            loaded_type_name(graph, i)
                        ),
                    ));
                }
            },
            None => return Err(missing("name")),
        }
    } else if let Some(n) = name {
        check_ncname(graph, n, mark_name)?;
    }

    if is_empty(graph, id) {
        return Err(missing("id"));
    }
    if let Some(i) = id {
        // `URI(self.id)`: `URI.is_valid` matches the id against regular expressions.
        match &graph.nodes[i] {
            GraphNode::Scalar(Value::Str(v)) => {
                if !is_valid_uri(v) {
                    return Err(SchemaPyError::new(
                        "ValueError",
                        format!("'{v}': is not a valid URI"),
                    ));
                }
            }
            _ => {
                return Err(SchemaPyError::new(
                    "TypeError",
                    format!(
                        "expected string or bytes-like object, got '{}'",
                        loaded_type_name(graph, i)
                    ),
                ));
            }
        }
    }
    Ok(derived)
}

/// `SchemaDefinitionName(name)`: `NCName.is_valid(v)` is `is_ncname(v) if v else True`.
fn check_ncname(graph: &Graph, node: usize, mark_name: &str) -> Result<(), SchemaPyError> {
    if !truthy(graph, node) {
        return Ok(());
    }
    match &graph.nodes[node] {
        GraphNode::Scalar(Value::Str(s)) => check_ncname_text(s, &yaml_loc(graph, node, mark_name)),
        // `is_ncname` indexes the value (`name[0]`).
        GraphNode::Map(_) => Err(SchemaPyError::new("KeyError", "0")),
        // PARITY (divergence): a list is read item by item with `unicodedata.category`; it is
        // left to the loader.
        GraphNode::Seq(_) => Ok(()),
        GraphNode::Scalar(_) => Err(SchemaPyError::new(
            "TypeError",
            format!(
                "'{}' object is not subscriptable",
                loaded_type_name(graph, node)
            ),
        )),
    }
}

/// The NCName check of a `str` name; `loc` is its `yaml_loc` (empty for a derived name).
fn check_ncname_text(name: &str, loc: &str) -> Result<(), SchemaPyError> {
    if name.is_empty() || is_ncname(name) {
        Ok(())
    } else {
        Err(SchemaPyError::new(
            "ValueError",
            format!("{loc}{name}: Not a valid NCName"),
        ))
    }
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

    /// `hbopen`'s URL branch refuses these before any request (expected values from upstream).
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
        ] {
            assert_eq!(
                open_url(url).map(|_| ()),
                Err(SchemaPyError(want.into())),
                "{url}"
            );
        }
    }

    fn check(text: &str) -> Result<Option<String>, String> {
        check_schema_document(text, "<file>").map_err(|e| e.0)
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
        assert_eq!(check("{'id': 'http://x/y', 'name': 'n'}"), Ok(None));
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
        assert_eq!(check("{'name': '', 'id': 'h://x'}"), Ok(None));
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
