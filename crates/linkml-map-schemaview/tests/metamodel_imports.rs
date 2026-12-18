//! `linkml:` imports read the metamodel schemas `linkml_runtime` ships, `http:` imports are
//! fetched, and an import `hbreader` takes for inline data fails as upstream's does.
//!
//! PARITY: linkml_runtime 1.12.1 `utils/schemaview.py` (`_resolved_importmap` maps `linkml:` to
//! `SCHEMA_DIRECTORY`, `load_import` L346-389, `imports_closure` L480-589), `hbreader.hbopen`
//! (`quote(url, '/:')`, the YAML `Accept` header, `response.url` as the schema's location) and
//! `loaders/loader_root.py` (`_construct_target_class`). Every expected value is what the frozen
//! upstream's `SchemaView` answers for the same schema.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use linkml_map_core::schema::{RangeKind, SchemaProvider, coercible_datatype};
use linkml_map_schemaview::{ImportError, SchemaViewProvider};

/// A schema importing `linkml:meta`, with an attribute whose `underscore` name clashes with the
/// metamodel slot `close mappings`, and a top-level slot redefining the metamodel's `range`.
const META: &str = r"
id: https://ex.org/s
name: s
imports:
  - linkml:meta
classes:
  Person:
    tree_root: true
    attributes:
      name: {}
      close-mappings: {}
slots:
  range:
    range: integer
";

fn load(yaml: &str) -> SchemaViewProvider {
    SchemaViewProvider::from_yaml_str(yaml).unwrap_or_else(|e| panic!("{e:#}"))
}

fn import_error(yaml: &str) -> String {
    let err = match SchemaViewProvider::from_yaml_str(yaml) {
        Ok(_) => panic!("loaded, but upstream raises"),
        Err(e) => e,
    };
    err.downcast_ref::<ImportError>()
        .unwrap_or_else(|| panic!("not an import error: {err:#}"))
        .py_line()
}

/// `SchemaView(META)`: closure `['linkml:types', 'linkml:mappings', 'linkml:extensions',
/// 'linkml:annotations', 'linkml:units', 'linkml:meta', 's']`, 47 classes in that order, the
/// metamodel's enums, subsets' prefixes and types, and two `tree_root` classes.
#[test]
fn linkml_meta_contributes_the_metamodel_in_closure_order() {
    let p = load(META);
    let classes = p.all_class_names();
    assert_eq!(classes.len(), 47);
    assert_eq!(
        classes[..4],
        ["AnyValue", "extension", "extensible", "annotatable"]
    );
    assert_eq!(
        classes[44..],
        ["type_mapping", "extra_slots_expression", "Person"]
    );
    let mut enums = p.all_enum_names();
    enums.sort();
    assert_eq!(
        enums,
        [
            "alias_predicate_enum",
            "obligation_level_enum",
            "presence_enum",
            "pv_formula_options",
            "relational_role_enum"
        ]
    );
    assert_eq!(p.all_type_names().len(), 19);
    assert!(p.has_type("sparqlpath") && p.has_type("uri"));
    // `[c.name for c in sv.all_classes().values() if c.tree_root]`
    let roots: Vec<String> = classes
        .iter()
        .filter(|c| p.get_class(c).is_ok_and(|d| d.tree_root))
        .cloned()
        .collect();
    assert_eq!(roots, ["schema_definition", "Person"]);
    // `namespaces()` holds every prefix of the closure.
    assert_eq!(
        p.schema_expand_curie("skos:x").as_deref(),
        Some("http://www.w3.org/2004/02/skos/core#x")
    );
    assert_eq!(
        p.schema_expand_curie("OIO:x").as_deref(),
        Some("http://www.geneontology.org/formats/oboInOwl#x")
    );
}

/// `slot_name_mappings()` over 237 slots: the user's attribute `close-mappings` comes after every
/// top-level slot, so it wins `close_mappings` from the metamodel's `close mappings`; the
/// metamodel's `exact mappings` keeps `exact_mappings`. The user's `range` replaces the
/// metamodel's, and the metamodel's `name` is a top-level slot `induced_slot` finds.
#[test]
fn metamodel_slots_and_a_clashing_user_slot() {
    let p = load(META);
    assert_eq!(
        p.slot_name_mapping("close_mappings").as_deref(),
        Some("close-mappings")
    );
    assert_eq!(
        p.slot_name_mapping("exact_mappings").as_deref(),
        Some("exact mappings")
    );
    assert_eq!(
        p.top_level_slot("range").map(|s| s.range),
        Some(RangeKind::Type("integer".into()))
    );
    assert!(p.has_slot_definition("slot_uri"));
    assert!(p.has_slot_definition("name"));
    // Without the user's attribute, the metamodel's slot is the mapping.
    let p = load(&META.replace("      close-mappings: {}\n", ""));
    assert_eq!(
        p.slot_name_mapping("close_mappings").as_deref(),
        Some("close mappings")
    );
}

/// `all_types()` comes from `types.yaml` through the closure: with no `linkml:` import a builtin
/// name is no type, so a range of `integer` is nothing and coerces nothing
/// (`coercible_datatype`'s `range_name not in sv.all_types()`).
#[test]
fn builtin_types_come_only_from_an_imported_types_yaml() {
    let schema = |imports: &str| {
        format!(
            "id: https://ex.org/s\nname: s\n{imports}classes:\n  C:\n    attributes:\n      \
             n: {{range: integer}}\n"
        )
    };
    let bare = load(&schema(""));
    assert_eq!(bare.induced_slot("n", "C").unwrap().range, RangeKind::None);
    assert_eq!(coercible_datatype(&bare, Some("integer")).unwrap(), None);
    assert!(bare.all_type_names().is_empty());
    for imports in [
        "imports: [linkml:types]\n",
        "imports: [linkml:validation]\n",
    ] {
        let p = load(&schema(imports));
        assert_eq!(
            p.induced_slot("n", "C").unwrap().range,
            RangeKind::Type("integer".into()),
            "{imports}"
        );
        assert_eq!(
            coercible_datatype(&p, Some("integer")).unwrap(),
            Some("integer")
        );
        assert_eq!(p.all_type_names().len(), 19, "{imports}");
    }
}

#[test]
fn a_linkml_import_runtime_does_not_ship_is_not_found() {
    let yaml = "id: https://ex.org/s\nname: s\nimports: [linkml:nothere]\n";
    assert!(
        import_error(yaml).starts_with(
            "FileNotFoundError: [Errno 2] No such file or directory: '<linkml_runtime>/"
        ),
        "{}",
        import_error(yaml)
    );
}

/// An import must be a valid `URIorCURIE` (`SchemaDefinition.__post_init__`); one with a `'` is
/// inline data to `hbreader`, which `YAMLLoader` reads as the document itself.
#[test]
fn invalid_and_inline_data_imports_fail_as_upstream() {
    let schema = |import: &str| {
        let doc = serde_json::json!({
            "id": "https://ex.org/s", "name": "s",
            "prefixes": {"ex": "http://x.org/"},
            "imports": ["linkml:types", import],
        });
        doc.to_string()
    };
    for (import, line) in [
        ("a b", "ValueError: a b is not a valid URI or CURIE"),
        ("a  b", "ValueError: a  b is not a valid URI or CURIE"),
        ("x\"y", "ValueError: x\"y is not a valid URI or CURIE"),
        ("a<b", "ValueError: a<b is not a valid URI or CURIE"),
        ("ex:é", "ValueError: ex:é is not a valid URI or CURIE"),
        ("a#b#c", "ValueError: a#b#c is not a valid URI or CURIE"),
        ("%zz", "ValueError: %zz is not a valid URI or CURIE"),
        ("a'b", "ValueError: Unexpected type a'b.yaml"),
        (
            "'a",
            "yaml.scanner.ScannerError: while scanning a quoted scalar\n  in \"<file>\", line 1, column 1\n\
             found unexpected end of stream\n  in \"<file>\", line 1, column 8",
        ),
        (
            "&a'b",
            "yaml.scanner.ScannerError: while scanning an anchor\n  in \"<file>\", line 1, column 1\n\
             did not find expected alphabetic or numeric character\n  in \"<file>\", line 1, \
             column 3",
        ),
        (
            "'a'",
            "yaml.parser.ParserError: did not find expected <document start>\n  in \"<file>\", line 1, \
             column 4",
        ),
        (
            "ex:a'b",
            "ValueError: Unexpected type http://x.org/a'b.yaml",
        ),
        (
            "#'a",
            "ValueError: Result is not an instance of BaseModel or YAMLRoot: <class 'NoneType'>",
        ),
        (
            "!a'b",
            "yaml.constructor.ConstructorError: could not determine a constructor for the tag \"!a'b.yaml\"\n  \
             in \"<file>\", line 1, column 1",
        ),
    ] {
        assert_eq!(import_error(&schema(import)), line, "{import}");
    }
}

/// One request the test server answered: its path and `Accept` header.
type Requests = Arc<Mutex<Vec<(String, String)>>>;

/// Serve `routes` (path → status, extra headers, body) on a loopback port until the test ends.
fn serve(routes: Vec<(&'static str, u16, &'static str, &'static str)>) -> (String, Requests) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let requests: Requests = Arc::default();
    let seen = Arc::clone(&requests);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let path = line.split(' ').nth(1).unwrap_or_default().to_owned();
            let mut accept = String::new();
            loop {
                let mut header = String::new();
                reader.read_line(&mut header).unwrap();
                if header.trim().is_empty() {
                    break;
                }
                if let Some((name, value)) = header.split_once(':')
                    && name.eq_ignore_ascii_case("accept")
                {
                    accept = value.trim().to_owned();
                }
            }
            seen.lock().unwrap().push((path.clone(), accept));
            let (status, headers, body) = routes
                .iter()
                .find(|(p, ..)| *p == path)
                .map_or((404, "", ""), |(_, s, h, b)| (*s, *h, *b));
            let response = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).unwrap();
        }
    });
    (base, requests)
}

const REMOTE_B: &str = "id: https://ex.org/b\nname: b\nimports: [c]\nclasses:\n  Person:\n    \
                        attributes:\n      colour: {range: Colour}\n";
const REMOTE_C: &str =
    "id: https://ex.org/c\nname: c\nenums:\n  Colour:\n    permissible_values:\n      red: {}\n";

fn importing(import: &str) -> String {
    format!("id: https://ex.org/m\nname: m\nimports:\n  - {import}\n")
}

/// `hbopen`: the URL is `quote`d (`?` and `=` become `%3F` and `%3D`), asked for with the YAML
/// `Accept` header, and a relative import of the fetched schema resolves against its URL.
#[test]
fn an_http_import_is_fetched_with_its_relative_imports() {
    let (base, requests) = serve(vec![
        ("/sub/b.yaml", 200, "", REMOTE_B),
        ("/sub/c.yaml", 200, "", REMOTE_C),
        ("/sub/q%3Fx%3D1.yaml", 200, "", REMOTE_B),
    ]);
    for import in [format!("{base}/sub/b"), format!("{base}/sub/q?x=1")] {
        let p = load(&importing(&import));
        assert_eq!(
            p.induced_slot("colour", "Person").unwrap().range,
            RangeKind::Enum("Colour".into()),
            "{import}"
        );
    }
    let requests = requests.lock().unwrap().clone();
    let paths: Vec<&str> = requests.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(
        paths,
        [
            "/sub/b.yaml",
            "/sub/c.yaml",
            "/sub/q%3Fx%3D1.yaml",
            "/sub/c.yaml"
        ]
    );
    assert!(
        requests
            .iter()
            .all(|(_, accept)| accept == "text/yaml, application/yaml;q=0.9")
    );
}

/// A redirected schema's location is `response.url`, so its relative imports resolve there.
#[test]
fn a_redirected_import_resolves_against_where_it_landed() {
    let (base, requests) = serve(vec![
        ("/old/b.yaml", 302, "Location: /sub/b.yaml\r\n", ""),
        ("/sub/b.yaml", 200, "", REMOTE_B),
        ("/sub/c.yaml", 200, "", REMOTE_C),
    ]);
    let p = load(&importing(&format!("{base}/old/b")));
    assert!(p.has_enum("Colour"));
    let paths: Vec<String> = requests
        .lock()
        .unwrap()
        .iter()
        .map(|(p, _)| p.clone())
        .collect();
    assert_eq!(paths, ["/old/b.yaml", "/sub/b.yaml", "/sub/c.yaml"]);
}

/// `HTTPError` (`HTTP Error <code>: <url>`, the URL as `quote`d) and `URLError`.
#[test]
fn a_failed_fetch_raises_urllib_errors() {
    let (base, _) = serve(vec![]);
    assert_eq!(
        import_error(&importing(&format!("{base}/sub/sp%20ace"))),
        format!("urllib.error.HTTPError: HTTP Error 404: {base}/sub/sp%2520ace.yaml")
    );
    // Nothing listens on a port just released.
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    assert_eq!(
        import_error(&importing(&format!("http://127.0.0.1:{port}/x"))),
        "urllib.error.URLError: <urlopen error [Errno 111] Connection refused>"
    );
}

/// A server that reads one request per connection and writes `answer` (`None`: closes
/// without a response).
fn serve_raw(answer: Option<&'static [u8]>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buf = [0u8; 4096];
            let _ = std::io::Read::read(&mut stream, &mut buf);
            if let Some(bytes) = answer {
                let _ = stream.write_all(bytes);
            }
        }
    });
    format!("127.0.0.1:{}", addr.port())
}

/// What `urllib` raises for a server that fails in other ways: a connection closed before
/// any response (`http.client.RemoteDisconnected`, which `urlopen` does not wrap), a redirect
/// loop (`HTTPError` for the 302 that would repeat), and a TLS handshake against a plain HTTP
/// server (OpenSSL's `WRONG_VERSION_NUMBER`) or one that closes the connection. Probed with
/// the frozen upstream against loopback servers.
#[test]
fn a_failing_server_raises_what_urllib_raises() {
    let closed = serve_raw(None);
    assert_eq!(
        import_error(&importing(&format!("http://{closed}/x"))),
        "http.client.RemoteDisconnected: Remote end closed connection without response"
    );
    let looping = serve_raw(Some(
        b"HTTP/1.1 302 Found\r\nLocation: /again\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    ));
    assert_eq!(
        import_error(&importing(&format!("http://{looping}/x"))),
        format!("urllib.error.HTTPError: HTTP Error 302: http://{looping}/again")
    );
    let plain = serve_raw(Some(
        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    ));
    assert_eq!(
        import_error(&importing(&format!("https://{plain}/x"))),
        "urllib.error.URLError: <urlopen error [SSL: WRONG_VERSION_NUMBER] wrong version number (_ssl.c:1000)>"
    );
    // Closed during the handshake: `URLError`, as `h.request` raised it.
    assert_eq!(
        import_error(&importing(&format!("https://{closed}/x"))),
        "urllib.error.URLError: <urlopen error [SSL: UNEXPECTED_EOF_WHILE_READING] EOF occurred in violation of protocol (_ssl.c:1000)>"
    );
}

/// `http.client`'s own exceptions surface unwrapped, under their class: a status line that is
/// not HTTP, a protocol it does not know, a chunked body cut short within `hbreader`'s first
/// `read(4)` (the 3 bytes of the first chunk read) and a gzipped body `hbreader` decodes as
/// UTF-8. Probed with
/// the frozen upstream against loopback servers.
#[test]
fn http_client_errors_keep_their_class() {
    for (answer, line) in [
        (
            &b"garbage\r\n"[..],
            "http.client.BadStatusLine: garbage\r\n",
        ),
        (
            b"HTTP/2.0 200 OK\r\n\r\n",
            "http.client.UnknownProtocol: HTTP/2.0",
        ),
        (
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nid:\r\n1",
            "http.client.IncompleteRead: IncompleteRead(3 bytes read)",
        ),
        (
            b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\n\x1f\x8b\x08\x00",
            "UnicodeDecodeError: 'utf-8' codec can't decode byte 0x8b in position 1: invalid start byte",
        ),
    ] {
        let server = serve_raw(Some(answer));
        assert_eq!(
            import_error(&importing(&format!("http://{server}/x"))),
            line,
            "{answer:?}"
        );
    }
}

/// `urlopen` opens a `file:` import with `FileHandler`, which wraps the `OSError` of a
/// missing file in `URLError`.
#[test]
fn a_missing_file_url_import_is_a_url_error() {
    let dir = std::env::temp_dir().join(format!("linkml-map-file-url-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let d = dir.to_str().unwrap();
    std::fs::write(dir.join("b.yaml"), REMOTE_B).unwrap();
    std::fs::write(dir.join("c.yaml"), REMOTE_C).unwrap();
    assert!(load(&importing(&format!("file://{d}/b"))).has_enum("Colour"));
    assert_eq!(
        import_error(&importing(&format!("file://{d}/nope"))),
        format!(
            "urllib.error.URLError: <urlopen error [Errno 2] No such file or directory: '{d}/nope.yaml'>"
        )
    );
    let _ = std::fs::remove_dir_all(&dir);
}
