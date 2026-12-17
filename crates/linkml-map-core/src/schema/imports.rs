//! How `linkml_runtime.SchemaView` resolves a schema's `imports` (`utils/schemaview.py`
//! `imports_closure`, `_load_closure_import` and `load_import`, `utils/context_utils.py`
//! `map_import`, and `hbreader.hbopen`, which locates the file), shared by the
//! `SchemaProvider` of `linkml-map-schemaview` and [`crate::inference::SchemaView`].
//!
//! Each caller keeps its own `schema_map`; this module holds the walk over it and the
//! path arithmetic, so the two cannot drift apart. Line numbers are those of the
//! `linkml_runtime` the frozen upstream lock installs.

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

/// Return the prefixes of a builtin `linkml:` schema, which this port does not
/// read, or `None` for anything we don't bundle.
///
/// Only `linkml:types` is bundled — it is the sole builtin import the repo's
/// fixtures use, and (as in real Python) it is imported to make `xsd:`/`schema:`
/// resolvable. Its prefixes mirror `linkml_runtime`'s
/// `linkml_model/model/schema/types.yaml` `prefixes:` block, verbatim.
// gate:internal — import resolution helper.
pub fn builtin_import_prefixes(import: &str) -> Option<&'static [(&'static str, &'static str)]> {
    match import {
        "linkml:types" => Some(LINKML_TYPES_PREFIXES),
        _ => None,
    }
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

/// The `prefixes:` block of LinkML's builtin `types` schema, copied from
/// `linkml_runtime`'s `linkml_model/model/schema/types.yaml`. Importing
/// `linkml:types` is how a schema makes `schema:`/`xsd:` resolvable without
/// listing them inline.
const LINKML_TYPES_PREFIXES: &[(&str, &str)] = &[
    ("linkml", "https://w3id.org/linkml/"),
    ("xsd", "http://www.w3.org/2001/XMLSchema#"),
    ("shex", "http://www.w3.org/ns/shex#"),
    ("schema", "http://schema.org/"),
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
/// The first [`ImportLoader::load`] error; the keys loaded before it stay in the map.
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
            for import in loader.imports(&sn) {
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
