//! How `linkml_runtime.SchemaView` resolves a schema's `imports` (`utils/schemaview.py`
//! `imports_closure`, `_load_closure_import` and `load_import`, `utils/context_utils.py`
//! `map_import`, and `hbreader.hbopen`, which locates and fetches the file), shared by the
//! `SchemaProvider` of `linkml-map-schemaview` and [`crate::inference::SchemaView`].
//!
//! Each caller keeps its own `schema_map`; this module holds the walk over it, the path
//! arithmetic, the metamodel schemas `linkml_runtime` ships ([`builtin_schema_text`]) and the
//! fetch of a remote import ([`fetch_url`]), so the two cannot drift apart. Line numbers are
//! those of the `linkml_runtime` (1.12.1) the frozen upstream lock installs.
//!
//! An `importmap` is not supported: no `linkml-map` 0.6.0 code path passes one to `SchemaView`
//! (`cli/cli.py` L379, L494, L575, L622, L650; `transformer/transformer.py` L225-262), so the
//! default `{"linkml:": SCHEMA_DIRECTORY}` is the only one.

use std::collections::{HashSet, VecDeque};

/// The schemas `linkml_runtime` ships under the `linkml:` prefix
/// (`linkml_model/model/schema/*.yaml`, which the default importmap
/// `{"linkml:": SCHEMA_DIRECTORY}` points at).
// gate:internal — import resolution helper, not part of the binding-consumed surface.
pub const BUILTIN_LINKML_SCHEMAS: [&str; 9] = [
    "annotations",
    "array",
    "datasets",
    "extensions",
    "mappings",
    "meta",
    "types",
    "units",
    "validation",
];

/// Return the prefix→URI pairs for a known builtin LinkML curie map, or `None`
/// if we don't bundle that map.
///
/// Currently only `semweb_context` is bundled — the sole `default_curi_maps`
/// entry the LinkML schemas in this repo declare, and a `BIOCONTEXT_CONTEXTS`
/// name. Its contents mirror `prefixcommons`'
/// `prefixcommons/registry/semweb_context.jsonld` (read by `linkml_runtime` via
/// `curie_util.read_biocontext`), verbatim.
// gate:internal — import resolution helper.
pub fn builtin_curi_map(name: &str) -> Option<&'static [(&'static str, &'static str)]> {
    match name {
        "semweb_context" => Some(SEMWEB_CONTEXT),
        _ => None,
    }
}

/// The text of a builtin `linkml:` schema: `linkml_runtime`'s own copy, which upstream reads
/// from `SCHEMA_DIRECTORY/<name>.yaml` (the default importmap `{"linkml:": SCHEMA_DIRECTORY}`,
/// `utils/schemaview.py` `_resolved_importmap`). The files are vendored, unchanged, from the
/// `linkml-runtime` the frozen upstream lock installs; see `linkml_model/README.md`.
///
/// `None` for a name `linkml_runtime` does not ship.
// gate:internal — import resolution helper.
pub fn builtin_schema_text(name: &str) -> Option<&'static str> {
    Some(match name {
        "annotations" => include_str!("linkml_model/annotations.yaml"),
        "array" => include_str!("linkml_model/array.yaml"),
        "datasets" => include_str!("linkml_model/datasets.yaml"),
        "extensions" => include_str!("linkml_model/extensions.yaml"),
        "mappings" => include_str!("linkml_model/mappings.yaml"),
        "meta" => include_str!("linkml_model/meta.yaml"),
        "types" => include_str!("linkml_model/types.yaml"),
        "units" => include_str!("linkml_model/units.yaml"),
        "validation" => include_str!("linkml_model/validation.yaml"),
        _ => return None,
    })
}

/// `FileNotFoundError` for a `linkml:` import `linkml_runtime` does not ship. Upstream names
/// the absolute path in its installed package, which this port cannot know.
// gate:internal — import resolution helper.
pub fn missing_builtin_error(name: &str) -> String {
    format!(
        "[Errno 2] No such file or directory: '<linkml_runtime>/linkml_model/model/schema/{name}.yaml'"
    )
}

/// The `semweb_context` prefix map, copied from `prefixcommons`
/// `prefixcommons/registry/semweb_context.jsonld` (the `@context` object).
/// This is what `linkml_runtime`'s `default_curi_maps: [semweb_context]` expands
/// to. All keys are valid NCNames, so all pass `is_ncname` and are registered.
const SEMWEB_CONTEXT: &[(&str, &str)] = &[
    ("dc", "http://purl.org/dc/terms/"),
    ("dcat", "http://www.w3.org/ns/dcat#"),
    ("dcterms", "http://purl.org/dc/terms/"),
    ("faldo", "http://biohackathon.org/resource/faldo#"),
    ("foaf", "http://xmlns.com/foaf/0.1/"),
    ("idot", "http://identifiers.org/"),
    ("oa", "http://www.w3.org/ns/oa#"),
    ("owl", "http://www.w3.org/2002/07/owl#"),
    ("prov", "http://www.w3.org/ns/prov#"),
    ("rdf", "http://www.w3.org/1999/02/22-rdf-syntax-ns#"),
    ("rdfs", "http://www.w3.org/2000/01/rdf-schema#"),
    ("void", "http://rdfs.org/ns/void#"),
    ("xsd", "http://www.w3.org/2001/XMLSchema#"),
    ("oboInOwl", "http://www.geneontology.org/formats/oboInOwl#"),
];

/// `is_absolute_path` (schemaview.py L218-236) on a POSIX system.
// gate:internal — import resolution helper.
pub fn is_absolute_path(path: &str) -> bool {
    path.starts_with('/') || path.contains("://")
}

/// `os.path.normpath` on a POSIX system.
// gate:internal — import resolution helper.
pub fn normpath(path: &str) -> String {
    if path.is_empty() {
        return ".".to_owned();
    }
    // POSIX keeps exactly two leading slashes, and folds three or more into one.
    let initial = if path.starts_with("//") && !path.starts_with("///") {
        "//"
    } else if path.starts_with('/') {
        "/"
    } else {
        ""
    };
    let mut parts: Vec<&str> = Vec::new();
    for comp in path.split('/') {
        match comp {
            "" | "." => {}
            ".." if !initial.is_empty() && parts.is_empty() => {}
            ".." if parts.last().is_some_and(|p| *p != "..") => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    let joined = format!("{initial}{}", parts.join("/"));
    if joined.is_empty() {
        ".".to_owned()
    } else {
        joined
    }
}

/// `os.path.dirname` on a POSIX system.
// gate:internal — import resolution helper.
pub fn dirname(path: &str) -> &str {
    let head = &path[..path.rfind('/').map_or(0, |i| i + 1)];
    if !head.is_empty() && head.chars().any(|c| c != '/') {
        head.trim_end_matches('/')
    } else {
        head
    }
}

/// `os.path.join(a, b)` on a POSIX system.
fn path_join(a: &str, b: &str) -> String {
    if b.starts_with('/') || a.is_empty() {
        b.to_owned()
    } else if a.ends_with('/') {
        format!("{a}{b}")
    } else {
        format!("{a}/{b}")
    }
}

/// `os.path.abspath`: `normpath(join(os.getcwd(), path))`.
// gate:internal — import resolution helper.
pub fn abspath(path: &str) -> String {
    if path.starts_with('/') {
        return normpath(path);
    }
    let cwd = std::env::current_dir()
        .map(|d| d.to_string_lossy().into_owned())
        .unwrap_or_default();
    normpath(&path_join(&cwd, path))
}

/// The key `imports_closure` files import `import` of the schema keyed `sn` under
/// (schemaview.py L556-577): relative to `sn`'s parent when `sn` looks like a relative
/// path and `import` is neither a CURIE nor a URL, else the import as written.
// gate:internal — import resolution helper.
pub fn closure_key(sn: &str, import: &str) -> String {
    if sn.contains('/') && !sn.contains("://") && !import.contains(':') {
        // `os.path.normpath(str(Path(sn).parent / i))`; `Path` drops `.` segments and
        // trailing slashes first, which `normpath` does too.
        let trimmed = normpath(sn);
        let parent = match trimmed.rfind('/') {
            Some(0) => "/",
            Some(i) => &trimmed[..i],
            None => ".",
        };
        normpath(&path_join(parent, import))
    } else {
        import.to_owned()
    }
}

/// What `map_import` (context_utils.py L62-87) makes of an import with the default
/// importmap.
#[derive(Debug, Clone, PartialEq, Eq)]
// gate:internal — import resolution helper.
pub enum MappedImport {
    /// `linkml:<name>`: `SCHEMA_DIRECTORY/<name>`, the copy of the metamodel schema
    /// `linkml_runtime` ships.
    Builtin(String),
    /// A file path or URL: the import as written, or a CURIE expanded through
    /// `SchemaView.namespaces()`.
    Location(String),
}

impl MappedImport {
    /// `map_import(...) != imp`: whether an importmap or CURIE mapping applies to `imp`.
    pub fn is_mapped(&self, imp: &str) -> bool {
        !matches!(self, MappedImport::Location(s) if s == imp)
    }
}

/// `map_import(importmap, namespaces, imp)` with `importmap = {"linkml:": SCHEMA_DIRECTORY}`.
///
/// `uri_for` is `namespaces().uri_for`, called only for a CURIE whose prefix is not `linkml`
/// (upstream evaluates `namespaces()` lazily there, and caches its first answer).
///
/// # Errors
/// `uri_for`'s `ValueError`s (`Unknown CURIE prefix: ...`, `Not a valid CURIE: ...`).
// gate:internal — import resolution helper.
pub fn map_import(
    imp: &str,
    uri_for: impl FnOnce(&str) -> Result<String, String>,
) -> Result<MappedImport, String> {
    if let Some(name) = imp.strip_prefix("linkml:") {
        // `os.path.join(SCHEMA_DIRECTORY, lname)`: a path without `:`, so no CURIE step.
        return Ok(MappedImport::Builtin(name.to_owned()));
    }
    if imp.contains(':') && !imp.contains(":\\") {
        return uri_for(imp).map(MappedImport::Location);
    }
    Ok(MappedImport::Location(imp.to_owned()))
}

/// `Namespaces.uri_for` (linkml_runtime `utils/namespaces.py` L228-251) over `prefixes`
/// (prefix, namespace), for a string that contains `:`.
///
/// # Errors
/// `Not a valid CURIE: <s>` for a prefix that is not an NCName, `Unknown CURIE prefix: <p>`
/// for one `prefixes` does not bind.
// gate:internal — import resolution helper.
pub fn uri_for<'a>(
    prefixes: impl IntoIterator<Item = (&'a str, &'a str)>,
    s: &str,
) -> Result<String, String> {
    if s.contains("://") || s.contains(":\\") {
        return Ok(s.to_owned());
    }
    let (prefix, local) = s.split_once(':').unwrap_or(("@base", s));
    let prefix = if prefix.is_empty() {
        "@default"
    } else if !is_ncname(prefix) {
        return Err(format!("Not a valid CURIE: {s}"));
    } else {
        prefix
    };
    // `Namespaces.__setitem__` overwrites, so the last binding of a prefix is the one used.
    let mut found = None;
    for (p, ns) in prefixes {
        if p == prefix {
            found = Some(ns);
        }
    }
    match found {
        // `Namespaces.join` is plain concatenation.
        Some(ns) => Ok(format!("{ns}{local}")),
        None => Err(format!("Unknown CURIE prefix: {prefix}")),
    }
}

/// `linkml_runtime.utils.namespaces.is_ncname`, approximately: an XML NCName (a letter or `_`,
/// then letters, digits, `.`, `-` and `_`).
// gate:internal — import resolution helper.
pub fn is_ncname(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_alphabetic() || c == '_')
        && chars.all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// Where `hbreader.hbopen` reads `<sname>.yaml` from when `load_import` hands it `base_dir`.
#[derive(Debug, Clone, PartialEq, Eq)]
// gate:internal — import resolution helper.
pub enum SchemaSource {
    /// A local file: `os.path.abspath(os.path.join(base_dir, source))`, which also becomes
    /// the loaded schema's `source_file`.
    File(String),
    /// A URL (`source` has `://`, or `base_dir` does): `urljoin(base_dir + "/", source)`.
    Url(String),
    /// A string `hbreader` takes for the document itself rather than a location (it is
    /// blank, or has a newline, tab, quote or double space): `default_str_tester`.
    Data(String),
}

/// An `OSError`'s `str()`: `[Errno 2] No such file or directory: '/abs/x.yaml'`.
// gate:internal — import resolution helper.
pub fn py_os_error(e: &std::io::Error, path: &str) -> String {
    match e.raw_os_error() {
        Some(code) => {
            let text = std::io::Error::from_raw_os_error(code).to_string();
            let text = text
                .strip_suffix(&format!(" (os error {code})"))
                .unwrap_or(&text)
                .to_owned();
            format!("[Errno {code}] {text}: '{path}'")
        }
        None => format!("{e}: '{path}'"),
    }
}

/// The class of the Python exception whose `str()` is `message`, for the messages loading an
/// imports closure produces here: an `OSError` subclass for `[Errno N] ...` (CPython picks it by
/// `errno`), `urllib`'s `HTTPError` and `URLError` for a failed fetch, `ValueError` for a CURIE
/// `Namespaces.uri_for` cannot expand and an import `YAMLLoader` cannot build a schema from.
/// `None` for any other message.
// gate:internal — import resolution helper.
pub fn exception_class(message: &str) -> Option<&'static str> {
    if let Some((errno, _)) = message
        .strip_prefix("[Errno ")
        .and_then(|m| m.split_once(']'))
    {
        return Some(match errno {
            "2" => "FileNotFoundError",
            "13" => "PermissionError",
            "21" => "IsADirectoryError",
            "20" => "NotADirectoryError",
            "104" => "ConnectionResetError",
            _ => "OSError",
        });
    }
    if message.starts_with("HTTP Error ") {
        return Some("urllib.error.HTTPError");
    }
    if message.starts_with("<urlopen error ") {
        return Some("urllib.error.URLError");
    }
    if message == REMOTE_DISCONNECTED {
        return Some("http.client.RemoteDisconnected");
    }
    if message.starts_with("IncompleteRead(") {
        return Some("http.client.IncompleteRead");
    }
    if message.starts_with("could not determine a constructor for the tag ") {
        return Some("yaml.constructor.ConstructorError");
    }
    let value_error = [
        "Unknown CURIE prefix: ",
        "Not a valid CURIE: ",
        "Unexpected type ",
    ]
    .iter()
    .any(|p| message.starts_with(p))
        || message.starts_with("Result is not an instance of BaseModel or YAMLRoot")
        || message.ends_with(" is not a valid URI or CURIE");
    value_error.then_some("ValueError")
}

/// `load_import`'s `load_schema_wrap(sname + ".yaml", base_dir=...)`, located as
/// `hbreader.hbopen` would (`detect_type`, then the URL or file-name branch).
// gate:internal — import resolution helper.
pub fn schema_source(sname: &str, base_dir: Option<&str>) -> SchemaSource {
    let source = format!("{sname}.yaml");
    if source.trim().is_empty()
        || ['\r', '\n', '\t', '"', '\'']
            .iter()
            .any(|c| source.contains(*c))
        || source.contains("  ")
    {
        return SchemaSource::Data(source);
    }
    let base = base_dir.filter(|b| !b.is_empty());
    if source.contains("://") || base.is_some_and(|b| b.contains("://")) {
        return SchemaSource::Url(match base {
            Some(b) if !source.contains("://") => url_join(b, &source),
            _ => source,
        });
    }
    SchemaSource::File(match base {
        None => abspath(&source),
        Some(_) if source.starts_with('/') => source,
        Some(b) => abspath(&path_join(b, &source)),
    })
}

/// `urljoin(base + "/", relative)` for a relative path reference.
fn url_join(base: &str, relative: &str) -> String {
    let base = if base.ends_with('/') {
        base.to_owned()
    } else {
        format!("{base}/")
    };
    // Resolve `.` and `..` against the base's path (RFC 3986 section 5.2.4).
    let (head, path) = match base.find("://") {
        Some(i) => {
            let after = &base[i + 3..];
            let path_at = after.find('/').map_or(after.len(), |j| j) + i + 3;
            (&base[..path_at], &base[path_at..])
        }
        None => ("", base.as_str()),
    };
    let mut segments: Vec<&str> = path.split('/').collect();
    segments.pop(); // the empty segment after the trailing slash
    for seg in relative.split('/') {
        match seg {
            "." => {}
            ".." => {
                if segments.len() > 1 {
                    segments.pop();
                }
            }
            other => segments.push(other),
        }
    }
    format!("{head}{}", segments.join("/"))
}

/// What linkml-runtime's schema loader (`yaml.load(text, DupCheckYamlLoader)`, a libyaml
/// `CSafeLoader`) raises for a document named `name`, as `Type: str(exc)`; `None` when it
/// loads. The libyaml port lives in `linkml-map-schemaview`, which registers it here.
pub type SchemaYamlCheck = fn(&str, &str) -> Option<String>;

static SCHEMA_YAML_CHECK: std::sync::OnceLock<SchemaYamlCheck> = std::sync::OnceLock::new();

/// Register the [`SchemaYamlCheck`] the schema loaders of this crate run (the first
/// registration wins).
// gate:internal — wiring for the CLI and bindings, not part of the binding-consumed surface.
pub fn set_schema_yaml_check(check: SchemaYamlCheck) {
    let _ = SCHEMA_YAML_CHECK.set(check);
}

/// The registered [`SchemaYamlCheck`]'s verdict on `text`; `None` when none is registered.
// gate:internal — import resolution helper.
pub fn schema_yaml_error(text: &str, name: &str) -> Option<String> {
    SCHEMA_YAML_CHECK.get().and_then(|check| check(text, name))
}

/// What loading a [`SchemaSource::Data`] import raises: `hbreader` hands the string itself to
/// `YAMLLoader` as the document.
///
/// Such a string reaches the loader only when `import` is a valid `URIorCURIE` (see
/// [`is_uri_or_curie`]), which leaves a `'`; `<import>.yaml` then reads as a plain scalar
/// (`ValueError: Unexpected type <text>`, `loaders/loader_root.py` `_construct_target_class`),
/// an empty document after a leading `#` (`Loader.load`'s `ValueError: Result is not an
/// instance of BaseModel or YAMLRoot: <class 'NoneType'>`), or a YAML error (a quoted scalar,
/// alias, anchor or tag), whose text is libyaml's: the registered [`SchemaYamlCheck`]'s, as
/// `Type: str(exc)` (`hbreader` wraps the string in an unnamed `StringIO`, so the marks name
/// `<file>`).
// gate:internal — import resolution helper.
pub fn inline_data_error(text: &str) -> String {
    if let Some(error) = schema_yaml_error(text, "<file>") {
        return error;
    }
    match serde_yaml_ng::from_str::<serde_yaml_ng::Value>(text) {
        Ok(serde_yaml_ng::Value::String(s)) => format!("Unexpected type {s}"),
        Ok(serde_yaml_ng::Value::Null) => {
            "Result is not an instance of BaseModel or YAMLRoot: <class 'NoneType'>".to_owned()
        }
        Ok(serde_yaml_ng::Value::Tagged(tagged)) => format!(
            "could not determine a constructor for the tag \"{}\"",
            tagged.tag
        ),
        // Unreachable for a valid `URIorCURIE`, which has no `: ` to start a mapping.
        Ok(other) => format!("Unexpected type {other:?}"),
        // Without a registered check, libyaml's scanner and parser messages are not reproduced.
        Err(e) => format!("while parsing {text:?}: {e}"),
    }
}

/// `URIorCURIE.is_valid` (`utils/metamodelcore.py` L111-121), approximately: an RFC 3986 URI
/// reference or a CURIE, which `SchemaDefinition.__post_init__` requires of every import. Only
/// ASCII letters, digits, `-._~:/?#[]@!$&'()*+,;=` and `%` followed by two hex digits may
/// appear, at most one `#`, and `[`/`]` only in an IP-literal host (`://[`).
// gate:internal — import resolution helper.
pub fn is_uri_or_curie(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'%' {
            let hex = |j: usize| bytes.get(j).is_some_and(u8::is_ascii_hexdigit);
            if !(hex(i + 1) && hex(i + 2)) {
                return false;
            }
            i += 3;
            continue;
        }
        if !(b.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&'()*+,;=".contains(&b)) {
            return false;
        }
        i += 1;
    }
    s.matches('#').count() <= 1 && (!s.contains(['[', ']']) || s.contains("://["))
}

/// `urllib.parse.quote(url, '/:')`, which `hbopen` applies to a URL before requesting it:
/// every byte but ASCII letters, digits, `_.-~/:` is percent-encoded, `%` and `#` included.
// gate:internal — import resolution helper.
pub fn url_quote(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for b in url.bytes() {
        if b.is_ascii_alphanumeric() || b"_.-~/:".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A schema `hbopen` fetched: its text, and `response.url` (the URL after redirects), which
/// becomes its `source_file`.
#[derive(Debug, Clone, PartialEq, Eq)]
// gate:internal — import resolution helper.
pub struct Fetched {
    pub text: String,
    pub url: String,
}

/// The `Accept` header `YAMLLoader.load_as_dict` asks `hbreader` to send.
#[cfg(feature = "remote-imports")]
const YAML_ACCEPT: &str = "text/yaml, application/yaml;q=0.9";

/// `hbopen(url)`'s URL branch (`hbreader/__init__.py` L177-196): `Request(quote(url, '/:'))`
/// with the YAML `Accept` header, `urlopen` (proxies from the environment, redirects followed),
/// and the body decoded as UTF-8.
///
/// PARITY (divergence): `hbreader` opens `https:` URLs with `ssl._create_unverified_context()`,
/// so upstream accepts any certificate; this port verifies certificates (against the bundled
/// Mozilla roots) and fails where they do not verify. Also not reproduced: `http.client`'s
/// `BadStatusLine` (a reply whose status line is not HTTP) and `IncompleteRead` (a body cut
/// short of its `Content-Length`), which keep ureq's text in a `URLError`, and the
/// `[Errno 97]` of a bracketed IPv6 host, which `quote` mangles upstream.
///
/// # Errors
/// `urllib`'s text: `HTTP Error <code>: <url>` (`HTTPError`, whose `msg` `hbreader` replaces
/// with the URL) for a status outside 200-299, `<urlopen error <reason>>` (`URLError`) when no
/// response arrives; `[Errno 111] Connection refused` and `[Errno -2] Name or service not
/// known` are spelt as CPython spells them on Linux. A failure reading the reply is raised
/// unwrapped (see `request_error`).
// gate:internal — import resolution helper.
#[cfg(feature = "remote-imports")]
pub fn fetch_url(url: &str) -> Result<Fetched, String> {
    use ureq::ResponseExt;
    let quoted = url_quote(url);
    // PARITY: `HTTPRedirectHandler` gives up on the 302 that would visit a URL a fifth time or
    // follow an eleventh redirect, raising `HTTPError` for it (urllib/request.py L740-750);
    // ureq's limit of ten redirects, returning the last 3xx response, ends a loop on the same
    // URL and a chain at the same response.
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects_will_error(false)
        .build()
        .into();
    let mut response = agent
        .get(&quoted)
        .header("Accept", YAML_ACCEPT)
        .call()
        .map_err(|e| request_error(&e, quoted.starts_with("https:")))?;
    let final_url = response.get_uri().to_string();
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(format!("HTTP Error {status}: {final_url}"));
    }
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };
    let chunked = header("transfer-encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked"));
    let content_length = header("content-length").and_then(|v| v.trim().parse::<u64>().ok());
    let mut bytes = Vec::new();
    let mut reader = response.body_mut().with_config().limit(u64::MAX).reader();
    let mut buf = [0u8; 8192];
    loop {
        match std::io::Read::read(&mut reader, &mut buf) {
            Ok(0) => break,
            Ok(n) => bytes.extend_from_slice(&buf[..n]),
            Err(e) => match content_length.filter(|_| !chunked) {
                // PARITY: `hbreader._auto_decode` reads 4 bytes (`read(4)`, which returns what
                // it gets) and then the rest (`read()`, whose `_safe_read` raises
                // `IncompleteRead` for a body shorter than its `Content-Length`;
                // http/client.py L466-478, L631-643). A body cut within its first 4 bytes is
                // taken as it is.
                Some(_) if bytes.len() < 4 => break,
                Some(length) => {
                    let got = bytes.len() as u64;
                    return Err(format!(
                        "IncompleteRead({} bytes read, {} more expected)",
                        got - 4,
                        length.saturating_sub(got)
                    ));
                }
                None => {
                    let e = ureq::Error::Io(e);
                    return Err(format!("<urlopen error {}>", url_error_reason(&e)));
                }
            },
        }
    }
    // `_auto_decode`: UTF-8 unless a BOM says otherwise (`json.detect_encoding`).
    let text = String::from_utf8(bytes).map_err(|e| e.to_string())?;
    let text = match text.strip_prefix('\u{feff}') {
        Some(rest) => rest.to_owned(),
        None => text,
    };
    Ok(Fetched {
        text,
        url: final_url,
    })
}

/// Without the `remote-imports` feature, an `http(s):` import cannot be read.
///
/// # Errors
/// Always.
// gate:internal — import resolution helper.
#[cfg(not(feature = "remote-imports"))]
pub fn fetch_url(url: &str) -> Result<Fetched, String> {
    Err(format!(
        "cannot fetch {url}: this build has no `remote-imports` feature"
    ))
}

/// The `str()` of what `urlopen` raises for a request that got no response.
///
/// PARITY: `AbstractHTTPHandler.do_open` (urllib/request.py L1344-1352) wraps an `OSError` of
/// sending the request (connecting, and for `https:` the TLS handshake) in `URLError`, but not
/// what `getresponse()` raises reading the reply: a connection closed before a status line is
/// `http.client.RemoteDisconnected` and a reset one `ConnectionResetError`. ureq does not say
/// which stage failed: a reset over `https:` is taken as the handshake's, over `http:` as the
/// reply's (a request this small is sent whole before the peer can reset it).
#[cfg(feature = "remote-imports")]
fn request_error(e: &ureq::Error, https: bool) -> String {
    match e {
        // `ureq::Error::disconnected`: the connection closed before a response.
        ureq::Error::Io(io) if io.to_string() == "Peer disconnected" => {
            REMOTE_DISCONNECTED.to_owned()
        }
        // The peer closed the connection during the TLS handshake.
        ureq::Error::Io(io) if https && io.kind() == std::io::ErrorKind::UnexpectedEof => {
            "<urlopen error [SSL: UNEXPECTED_EOF_WHILE_READING] EOF occurred in violation of \
             protocol (_ssl.c:1000)>"
                .to_owned()
        }
        ureq::Error::Io(io) if !https && io.kind() == std::io::ErrorKind::ConnectionReset => {
            url_error_reason(e)
        }
        _ => format!("<urlopen error {}>", url_error_reason(e)),
    }
}

/// `str(http.client.RemoteDisconnected(...))` (http/client.py L299).
// gate:internal — import resolution helper.
pub const REMOTE_DISCONNECTED: &str = "Remote end closed connection without response";

/// `URLError.reason` for a request that got no response: an `OSError`'s `str()`.
#[cfg(feature = "remote-imports")]
fn url_error_reason(e: &ureq::Error) -> String {
    let reason = match e {
        ureq::Error::Io(io) => match io.raw_os_error() {
            Some(code) => {
                let text = std::io::Error::from_raw_os_error(code).to_string();
                let text = text
                    .strip_suffix(&format!(" (os error {code})"))
                    .unwrap_or(&text)
                    .to_owned();
                format!("[Errno {code}] {text}")
            }
            None => io.to_string(),
        },
        // `socket.gaierror(EAI_NONAME)`.
        ureq::Error::HostNotFound => "[Errno -2] Name or service not known".to_owned(),
        other => other.to_string(),
    };
    // PARITY: rustls refuses a reply that is not a TLS record; OpenSSL (CPython 3.12's `ssl`)
    // reports the same handshake as a bad version.
    if reason == "received corrupt message of type InvalidContentType" {
        return "[SSL: WRONG_VERSION_NUMBER] wrong version number (_ssl.c:1000)".to_owned();
    }
    reason
}

/// The `schema_map` an import walk reads and fills (`SchemaView.schema_map`).
// gate:internal — import resolution helper.
pub trait ImportLoader {
    type Error;
    /// `sn in self.schema_map`.
    fn is_loaded(&self, key: &str) -> bool;
    /// `self.schema_map[sn] = self._load_closure_import(sn, raw_imp, importer_sn)`.
    ///
    /// # Errors
    /// Whatever loading the schema raises.
    fn load(
        &mut self,
        key: &str,
        raw_import: Option<&str>,
        importer: Option<&str>,
    ) -> Result<(), Self::Error>;
    /// `self.schema_map[sn].imports`, in order.
    fn imports(&self, key: &str) -> Vec<String>;
    /// The error for an import that is not a valid `URIorCURIE`, whose text is `message`.
    fn invalid_import(&self, message: String) -> Self::Error;
}

/// `SchemaView.imports_closure(imports=True)` (schemaview.py L480-589) up to, not including,
/// `inject_metadata`: every schema key in the transitive, reflexive closure of `root`, in the
/// order later entries override earlier ones (imports first, depth first, the root last).
///
/// The walk is a stack: a schema's imports are pushed in order and so visited last to first,
/// each one loaded the first time its key is popped. A key already visited is not expanded
/// again, so an import cycle ends there; the duplicates it leaves are dropped at the end,
/// keeping the first.
///
/// # Errors
/// The first [`ImportLoader::load`] error, or an import of a schema reached that is not a valid
/// `URIorCURIE` (upstream's `ValueError` when that schema is built); the keys loaded before it
/// stay in the map.
// gate:internal — import resolution helper.
pub fn imports_closure<L: ImportLoader>(
    root: &str,
    loader: &mut L,
) -> Result<Vec<String>, L::Error> {
    let mut closure: VecDeque<String> = VecDeque::new();
    let mut visited: HashSet<String> = HashSet::new();
    let mut todo: Vec<(String, Option<String>, Option<String>)> =
        vec![(root.to_owned(), None, None)];
    while let Some((sn, raw_import, importer)) = todo.pop() {
        if !loader.is_loaded(&sn) {
            loader.load(&sn, raw_import.as_deref(), importer.as_deref())?;
        }
        if !visited.contains(&sn) {
            let imports = loader.imports(&sn);
            // Building the `SchemaDefinition` validated every import of it, before any of them
            // was loaded.
            if let Some(bad) = imports.iter().find(|i| !is_uri_or_curie(i)) {
                return Err(loader.invalid_import(format!("{bad} is not a valid URI or CURIE")));
            }
            for import in imports {
                // no self imports
                if import == sn {
                    continue;
                }
                let key = closure_key(&sn, &import);
                todo.push((key, Some(import), Some(sn.clone())));
            }
        }
        closure.push_front(sn.clone());
        visited.insert(sn);
    }
    let mut seen = HashSet::new();
    Ok(closure
        .into_iter()
        .filter(|s| seen.insert(s.clone()))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn normpath_matches_posixpath() {
        for (input, want) in [
            ("", "."),
            ("a/./b", "a/b"),
            ("a//b/", "a/b"),
            ("a/../../b", "../b"),
            ("/a/../../b", "/b"),
            ("//a/b", "//a/b"),
            ("///a", "/a"),
            ("./", "."),
            ("sub/../x", "x"),
        ] {
            assert_eq!(normpath(input), want, "{input}");
        }
    }

    #[test]
    fn dirname_matches_posixpath() {
        for (input, want) in [
            ("main.yaml", ""),
            ("p/main.yaml", "p"),
            ("/main.yaml", "/"),
            ("/a/b/", "/a/b"),
            ("a//b", "a"),
            ("file:///x/y.yaml", "file:///x"),
        ] {
            assert_eq!(dirname(input), want, "{input}");
        }
    }

    #[test]
    fn closure_key_is_relative_to_a_path_like_importer() {
        assert_eq!(closure_key("main", "sub/a"), "sub/a");
        assert_eq!(closure_key("sub/a", "b"), "sub/b");
        assert_eq!(closure_key("sub/a", "../c"), "c");
        assert_eq!(closure_key("sub/a", "ex:c"), "ex:c");
        assert_eq!(closure_key("https://x.org/a/b", "c"), "c");
        assert_eq!(closure_key("./sub/a", "./b"), "sub/b");
    }

    #[test]
    fn map_import_and_uri_for() {
        let ns = [("ex", "https://example.org/"), ("loc", "schemas/")];
        let uri = |s: &str| uri_for(ns.iter().copied(), s);
        assert_eq!(
            map_import("linkml:types", uri).unwrap(),
            MappedImport::Builtin("types".into())
        );
        assert_eq!(
            map_import("loc:common", uri).unwrap(),
            MappedImport::Location("schemas/common".into())
        );
        assert_eq!(
            map_import("ex:a", uri).unwrap(),
            MappedImport::Location("https://example.org/a".into())
        );
        assert_eq!(
            map_import("nope:a", uri).unwrap_err(),
            "Unknown CURIE prefix: nope"
        );
        assert_eq!(
            map_import("common", uri).unwrap(),
            MappedImport::Location("common".into())
        );
        assert!(!map_import("common", uri).unwrap().is_mapped("common"));
        assert_eq!(
            uri_for(ns.iter().copied(), "1x:a").unwrap_err(),
            "Not a valid CURIE: 1x:a"
        );
    }

    #[test]
    fn schema_source_locates_like_hbreader() {
        assert_eq!(
            schema_source("b", Some("/x/sub")),
            SchemaSource::File("/x/sub/b.yaml".into())
        );
        assert_eq!(
            schema_source("../b", Some("/x/sub")),
            SchemaSource::File("/x/b.yaml".into())
        );
        assert_eq!(
            schema_source("/abs/b", Some("/x")),
            SchemaSource::File("/abs/b.yaml".into())
        );
        assert_eq!(
            schema_source("b", Some("file:///x/sub")),
            SchemaSource::Url("file:///x/sub/b.yaml".into())
        );
        assert_eq!(
            schema_source("../b", Some("file:///x/sub")),
            SchemaSource::Url("file:///x/b.yaml".into())
        );
        assert_eq!(
            schema_source("https://e.org/s", None),
            SchemaSource::Url("https://e.org/s.yaml".into())
        );
        assert!(matches!(schema_source("a'b", None), SchemaSource::Data(_)));
    }

    /// The import tree of `imports_closure`'s docstring.
    struct Tree(HashMap<&'static str, Vec<String>>, Vec<String>);

    impl ImportLoader for Tree {
        type Error = String;
        fn is_loaded(&self, key: &str) -> bool {
            self.1.iter().any(|k| k == key)
        }
        fn load(&mut self, key: &str, _: Option<&str>, _: Option<&str>) -> Result<(), String> {
            self.1.push(key.to_owned());
            Ok(())
        }
        fn imports(&self, key: &str) -> Vec<String> {
            self.0.get(key).cloned().unwrap_or_default()
        }
        fn invalid_import(&self, message: String) -> String {
            message
        }
    }

    #[test]
    fn closure_order_is_upstreams() {
        let tree = |edges: &[(&'static str, &[&str])]| {
            Tree(
                edges
                    .iter()
                    .map(|(k, v)| (*k, v.iter().map(|s| (*s).to_owned()).collect()))
                    .collect(),
                vec!["main".to_owned()],
            )
        };
        let mut t = tree(&[
            ("main", &["s1", "s2"]),
            ("s1", &["s1_1", "s1_2"]),
            ("s1_2", &["s1_2_1", "s1_2_2"]),
            ("s2", &["s2_1", "s2_2"]),
        ]);
        assert_eq!(
            imports_closure("main", &mut t).unwrap(),
            [
                "s1_1", "s1_2_1", "s1_2_2", "s1_2", "s1", "s2_1", "s2_2", "s2", "main"
            ]
        );
        // load order: the stack pops the last import first
        assert_eq!(t.1[..3], ["main", "s2", "s2_2"]);
        // A cycle back to a visited key ends the walk there, but the key is still put in
        // front, so here the root is no longer last and `b` overrides it.
        let mut t = tree(&[("main", &["a"]), ("a", &["b"]), ("b", &["a", "main"])]);
        assert_eq!(imports_closure("main", &mut t).unwrap(), ["a", "main", "b"]);
    }
}
