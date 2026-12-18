//! What a successful `map-data` run prints to stderr, as upstream linkml-map v0.6.0.
//!
//! Upstream's `main` sets the root logger's level and installs no handler, so the
//! records its loggers emit at WARNING or above reach stderr through Python's
//! `logging.lastResort` as their bare message, `-v`/`-vv` add nothing and `-q`
//! hides them (`cli.py` L59-69). The pre-flight findings are `click.echo`ed and
//! print whatever the verbosity. The rows of a table are mapped one after
//! another, so each row's warnings appear in input order. Every expected line
//! below is what the upstream CLI printed for the same input.

use std::path::Path;
use std::process::Command;

use tempfile::tempdir;

const SCHEMA: &str = "\
id: https://example.org/src
name: src
prefixes:
  linkml: https://w3id.org/linkml/
imports:
  - linkml:types
classes:
  Person:
    attributes:
      id:
        range: integer
        identifier: true
      name:
        range: string
";

const SPEC: &str = "\
id: https://example.org/spec
class_derivations:
  Person:
    populated_from: Person
    slot_derivations:
      id: null
      a: {expr: \"{name} < 5\"}
      b: {expr: \"'a' in 5\"}
      c: {expr: \"{name} ** 2\"}
      m: {expr: \"nope + {name} * 2.5\"}
";

const PRE_FLIGHT: &str = "\
class_derivations[Person].slot_derivations[c]: [warning] Expression uses 'name' in arithmetic, but it is declared with a non-numeric range on the source class; its value is coerced to a number at runtime. Declare a numeric range to make the intent explicit.
class_derivations[Person].slot_derivations[m]: [warning] Expression references 'nope' which is not a slot on the source class
class_derivations[Person].slot_derivations[m]: [warning] Expression uses 'name' in arithmetic, but it is declared with a non-numeric range on the source class; its value is coerced to a number at runtime. Declare a numeric range to make the intent explicit.
";

/// Forty rows, every third with a non-numeric name: enough for the workers to
/// finish rows out of order.
fn rows() -> String {
    let mut tsv = String::from("id\tname\n");
    for i in 1..=40 {
        if i % 3 == 0 {
            tsv.push_str(&format!("{i}\tx{i}\n"));
        } else {
            tsv.push_str(&format!("{i}\t{i}\n"));
        }
    }
    tsv
}

/// The warnings upstream logs for [`rows`], in input order: the unbound name is
/// reported once per transformer, by the first row that evaluates it.
fn row_warnings() -> String {
    let mut out = String::new();
    for i in 1..=40 {
        let lambda = "Non-numeric operand in <lambda>: 'a', 5; returning None\n";
        if i % 3 == 0 {
            out.push_str(&format!(
                "Non-numeric operand in wrapper: 'x{i}', 5; returning None\n"
            ));
            out.push_str(lambda);
            out.push_str(&format!(
                "Non-numeric operand in safe_power: 'x{i}', 2; returning None\n"
            ));
            out.push_str(&format!(
                "Non-numeric operand in safe_mult: 'x{i}', 2.5; returning None\n"
            ));
        } else {
            out.push_str(lambda);
        }
        if i == 1 {
            out.push_str(
                "Expression references 'nope' which is not a slot on the source class. \
                 Typo or stale reference? Returning None (run in strict mode to surface as \
                 an error).\n",
            );
        }
    }
    out
}

fn run(dir: &Path, flags: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
        .args(flags)
        .arg("map-data")
        .arg("-T")
        .arg(dir.join("spec.yaml"))
        .arg("-s")
        .arg(dir.join("schema.yaml"))
        .arg("-f")
        .arg("jsonl")
        .arg("-o")
        .arg(dir.join("out.jsonl"))
        .arg(dir.join("Person.tsv"))
        .output()
        .expect("run linkml-tr-rs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stderr).expect("utf-8 stderr")
}

fn fixture() -> tempfile::TempDir {
    let dir = tempdir().expect("tempdir");
    std::fs::write(dir.path().join("schema.yaml"), SCHEMA).unwrap();
    std::fs::write(dir.path().join("spec.yaml"), SPEC).unwrap();
    std::fs::write(dir.path().join("Person.tsv"), rows()).unwrap();
    dir
}

#[test]
fn warnings_print_bare_in_input_order_without_statistics() {
    let dir = fixture();
    let expected = format!("{PRE_FLIGHT}{}", row_warnings());
    // Repeat: a worker-order leak shows up only now and then.
    for _ in 0..5 {
        assert_eq!(run(dir.path(), &[]), expected);
    }
}

#[test]
fn verbose_adds_nothing() {
    let dir = fixture();
    let expected = format!("{PRE_FLIGHT}{}", row_warnings());
    assert_eq!(run(dir.path(), &["-v"]), expected);
    assert_eq!(run(dir.path(), &["-vv"]), expected);
}

#[test]
fn quiet_keeps_only_the_pre_flight_findings() {
    let dir = fixture();
    assert_eq!(run(dir.path(), &["-q"]), PRE_FLIGHT);
}

/// object_transformer.py L424-429: a scalar where an object of a class with no
/// identifier is expected is kept as is, with a warning.
#[test]
fn a_scalar_for_a_class_without_identifier_warns() {
    let dir = tempdir().expect("tempdir");
    let schema = "\
id: https://example.org/src
name: src
prefixes:
  linkml: https://w3id.org/linkml/
imports:
  - linkml:types
default_range: string
classes:
  Person:
    tree_root: true
    attributes:
      id:
        identifier: true
      addr:
        range: Address
        multivalued: true
  Address:
    attributes:
      street: {}
";
    let spec = "\
id: https://example.org/spec
class_derivations:
  Person:
    populated_from: Person
    slot_derivations:
      id: null
      addr: null
  Address:
    populated_from: Address
    slot_derivations:
      street: null
";
    std::fs::write(dir.path().join("schema.yaml"), schema).unwrap();
    std::fs::write(dir.path().join("spec.yaml"), spec).unwrap();
    std::fs::write(
        dir.path().join("in.yaml"),
        "id: p1\naddr:\n- street: s\n- \"oops\"\n- 5\n- [1, \"a\"]\n",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
        .current_dir(dir.path())
        .args([
            "map-data",
            "-T",
            "spec.yaml",
            "-s",
            "schema.yaml",
            "-f",
            "yaml",
            "in.yaml",
        ])
        .output()
        .expect("run linkml-tr-rs");
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "Expected an object for Address, which has no identifier, got: 'oops'\n\
         Expected an object for Address, which has no identifier, got: 5\n\
         Expected an object for Address, which has no identifier, got: [1, 'a']\n"
    );
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "id: p1\naddr:\n- street: s\n- oops\n- 5\n- - 1\n  - a\n"
    );
}

/// join_engine.py L226-236: a join whose key column the file lacks is left out of
/// the set-based join, with a warning, and its slots are null.
#[test]
fn a_join_without_its_key_column_warns_and_is_skipped() {
    let dir = tempdir().expect("tempdir");
    let schema = "\
id: https://example.org/src
name: src
prefixes:
  linkml: https://w3id.org/linkml/
imports:
  - linkml:types
default_range: string
classes:
  Person:
    attributes:
      id:
        identifier: true
      ord_ref: {}
  Ord:
    attributes:
      id:
        identifier: true
      name: {}
";
    let spec = |lookup_key: &str| {
        format!(
            "\
id: https://example.org/spec
class_derivations:
  Agent:
    populated_from: Person
    joins:
      Ord:
        source_key: ord_ref
        lookup_key: {lookup_key}
    slot_derivations:
      id: null
      name: {{populated_from: Ord.name}}
"
        )
    };
    let data = dir.path().join("data");
    std::fs::create_dir(&data).unwrap();
    std::fs::write(dir.path().join("schema.yaml"), schema).unwrap();
    std::fs::write(data.join("Ord.csv"), "id,name\no1,n1\n").unwrap();
    let run = |spec_text: String, person: &str| {
        std::fs::write(dir.path().join("spec.yaml"), spec_text).unwrap();
        std::fs::write(data.join("Person.csv"), person).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
            .current_dir(dir.path())
            .args([
                "map-data",
                "-T",
                "spec.yaml",
                "-s",
                "schema.yaml",
                "-f",
                "jsonl",
                "data",
            ])
            .output()
            .expect("run linkml-tr-rs");
        assert!(out.status.success());
        (
            String::from_utf8(out.stderr).unwrap(),
            String::from_utf8(out.stdout).unwrap(),
        )
    };

    let (stderr, stdout) = run(spec("code"), "id,ord_ref\na,o1\n");
    assert_eq!(
        stderr,
        "class_derivations[Agent].joins[Ord]: [warning] Join spec for 'Ord': 'lookup_key=code' \
         is not a slot on source class 'Ord'. Runtime will silently resolve cross-table values \
         to null.\n\
         Join 'Ord' skipped for this input: lookup_key 'code' not in 'Ord'; emitting null.\n"
    );
    assert_eq!(stdout, "{\"id\": \"a\"}\n");

    let (stderr, stdout) = run(spec("id"), "id\na\n");
    assert_eq!(
        stderr,
        "Join 'Ord' skipped for this input: source_key 'ord_ref' not in primary 'Person'; \
         emitting null.\n"
    );
    assert_eq!(stdout, "{\"id\": \"a\"}\n");
}

/// `invert` ends a failed run as every other command does: one `Error: <Type>: <str(exc)>`
/// line carrying the last line of upstream's traceback.
#[test]
fn invert_errors_end_with_the_error_line() {
    let dir = fixture();
    let out = Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
        .current_dir(dir.path())
        .args(["invert", "-T", "spec.yaml", "schema.yaml"])
        .output()
        .expect("run linkml-tr-rs");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        format!(
            "{PRE_FLIGHT}Error: linkml_map.inference.inverter.NonInvertibleSpecificationError: \
             Cannot invert expression {{name}} < 5 in slot derivation: a\n"
        )
    );
}

/// The last stderr lines of a run that fails, from its `Error:` line on.
fn error_text(dir: &Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("run linkml-tr-rs");
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8(out.stderr).unwrap();
    stderr[stderr.find("Error: ").expect("an Error: line")..].to_owned()
}

/// `ReferenceValidator` turns a list field's `null` into `[None]` and leaves an untyped agent's
/// non-`Agent` fields as they are, so pydantic rejects both; every command loading the spec
/// fails alike.
#[test]
fn pydantic_sees_what_reference_validator_shapes() {
    let dir = fixture();
    let spec = |body: &str| {
        std::fs::write(
            dir.path().join("s.yaml"),
            format!(
                "id: s\n{body}class_derivations:\n  Person:\n    populated_from: Person\n    \
                 slot_derivations:\n      id:\n        sources: [id]\n"
            ),
        )
        .unwrap();
    };
    let commands: [&[&str]; 4] = [
        &[
            "map-data",
            "-T",
            "s.yaml",
            "-s",
            "schema.yaml",
            "Person.tsv",
        ],
        &["derive-schema", "-T", "s.yaml", "schema.yaml"],
        &["invert", "-T", "s.yaml", "schema.yaml"],
        &["compile", "-T", "s.yaml", "-s", "schema.yaml"],
    ];

    spec("creator:\n- {id: x, version: 1}\n");
    for args in commands {
        assert_eq!(
            error_text(dir.path(), args),
            "Error: pydantic_core._pydantic_core.ValidationError: 3 validation errors for \
             TransformationSpecification\n\
             creator.0.Person.version\n  Extra inputs are not permitted [type=extra_forbidden, \
             input_value=1, input_type=int]\n    For further information visit \
             https://errors.pydantic.dev/2.14/v/extra_forbidden\n\
             creator.0.Organization.version\n  Extra inputs are not permitted \
             [type=extra_forbidden, input_value=1, input_type=int]\n    For further information \
             visit https://errors.pydantic.dev/2.14/v/extra_forbidden\n\
             creator.0.Software.version\n  Input should be a valid string [type=string_type, \
             input_value=1, input_type=int]\n    For further information visit \
             https://errors.pydantic.dev/2.14/v/string_type\n",
            "{args:?}"
        );
    }

    spec("creator:\n- {type: Bogus, id: x}\n");
    for args in commands {
        assert_eq!(
            error_text(dir.path(), args),
            "Error: KeyError: 'Bogus'\n",
            "{args:?}"
        );
    }

    std::fs::write(
        dir.path().join("s.yaml"),
        "id: s\nclass_derivations:\n  Person:\n    populated_from: Person\n    \
         slot_derivations:\n      id:\n        sources: null\n",
    )
    .unwrap();
    for args in commands {
        assert_eq!(
            error_text(dir.path(), args),
            "Error: pydantic_core._pydantic_core.ValidationError: 1 validation error for \
             TransformationSpecification\n\
             class_derivations.0.slot_derivations.id.sources.0\n  Input should be a valid string \
             [type=string_type, input_value=None, input_type=NoneType]\n    For further \
             information visit https://errors.pydantic.dev/2.14/v/string_type\n",
            "{args:?}"
        );
    }
}

/// `derive-schema` and `invert` run the pre-flight before `SchemaView(schema)`: a schema that
/// is not YAML is a finding quoting PyYAML's `str(exc)`, then the command dies with it.
#[test]
fn derive_schema_and_invert_report_pyyaml_errors() {
    let dir = fixture();
    std::fs::write(dir.path().join("bad.yaml"), "id: x\nclasses: [a\n").unwrap();
    std::fs::write(dir.path().join("dup.yaml"), "id: x\na: 1\na: 2\n").unwrap();
    for command in ["derive-schema", "invert"] {
        let out = Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
            .current_dir(dir.path())
            .args([command, "-T", "spec.yaml", "bad.yaml"])
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8(out.stderr).unwrap(),
            "source_schema: [error] Could not load source schema 'bad.yaml': while parsing a \
             flow sequence\n  in \"bad.yaml\", line 2, column 10\ndid not find expected ',' or \
             ']'\n  in \"bad.yaml\", line 3, column 1\n\
             Error: yaml.parser.ParserError: while parsing a flow sequence\n  in \"bad.yaml\", line 2, \
             column 10\ndid not find expected ',' or ']'\n  in \"bad.yaml\", line 3, column 1\n",
            "{command}"
        );
        let out = Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
            .current_dir(dir.path())
            .args([command, "-T", "spec.yaml", "dup.yaml"])
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8(out.stderr).unwrap(),
            "source_schema: [error] Could not load source schema 'dup.yaml': Duplicate key: \
             \"a\"\nError: ValueError: Duplicate key: \"a\"\n",
            "{command}"
        );
    }
}

/// Serve 404 for every request on a loopback port, until the test ends.
fn serve_404() -> String {
    serve_raw("HTTP/1.0 404 Not Found\r\nContent-Length: 4\r\n\r\nnope")
}

/// Answer every request on a loopback port with `reply`, then close the connection.
fn serve_raw(reply: &'static str) -> String {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(reply.as_bytes());
        }
    });
    base
}

/// `hbreader` reads an imported schema with `read(4)` and then `read()`, whose `_safe_read`
/// raises `IncompleteRead` for a body shorter than its `Content-Length`.
#[test]
fn a_remote_import_cut_short_is_an_incomplete_read() {
    let dir = fixture();
    let schema = std::fs::read_to_string(dir.path().join("schema.yaml")).unwrap();
    let with_import = |base: String| {
        let text = schema.replace(
            "  - linkml:types\n",
            &format!("  - linkml:types\n  - {base}/remote\n"),
        );
        assert_ne!(text, schema);
        std::fs::write(dir.path().join("remote.yaml"), text).unwrap();
    };
    let args = [
        "-q",
        "map-data",
        "-T",
        "spec.yaml",
        "-s",
        "remote.yaml",
        "Person.tsv",
    ];
    with_import(serve_raw(
        "HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nid: https://example.org/r\n",
    ));
    assert_eq!(
        error_text(dir.path(), &args),
        "Error: http.client.IncompleteRead: IncompleteRead(22 bytes read, 74 more expected)\n"
    );
}

/// `SchemaView(url)` reads an `http(s)` schema with `urlopen`: a target schema it cannot fetch
/// is a pre-flight warning quoting urllib's `str(exc)`, and `--target-schema` dies with it.
#[test]
fn a_target_schema_url_is_fetched() {
    let dir = fixture();
    let url = format!("{}/t.yaml", serve_404());
    let refused = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}/t.yaml", listener.local_addr().unwrap())
    };
    std::fs::write(
        dir.path().join("u.yaml"),
        format!("{SPEC}target_schema: {{name: '{url}'}}\n"),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
        .current_dir(dir.path())
        .args([
            "-q",
            "map-data",
            "-T",
            "u.yaml",
            "-s",
            "schema.yaml",
            "Person.tsv",
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        format!(
            "target_schema: [warning] Could not load target schema '{url}': HTTP Error 404: \
             {url}\n{PRE_FLIGHT}"
        )
    );
    for (target, line) in [
        (
            &url,
            format!("urllib.error.HTTPError: HTTP Error 404: {url}"),
        ),
        (
            &refused,
            "urllib.error.URLError: <urlopen error [Errno 111] Connection refused>".to_owned(),
        ),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
            .current_dir(dir.path())
            .args(["-q", "map-data", "-T", "spec.yaml", "-s", "schema.yaml"])
            .args(["--target-schema", target, "Person.tsv"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert_eq!(
            String::from_utf8(out.stderr).unwrap(),
            format!("Error: {line}\n"),
            "{target}"
        );
    }
}

/// `MultiStreamWriter.write_all` opens every output before it pulls the transform generator,
/// whose first pull raises "No input data": the output is left behind, empty.
#[test]
fn a_failure_before_the_first_row_leaves_an_empty_output() {
    let dir = fixture();
    std::fs::rename(dir.path().join("Person.tsv"), dir.path().join("Other.tsv")).unwrap();
    for format in ["json", "jsonl", "yaml", "tsv", "csv"] {
        let out_path = dir.path().join(format!("out.{format}"));
        let out = Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
            .current_dir(dir.path())
            .args([
                "-q",
                "map-data",
                "-T",
                "spec.yaml",
                "-s",
                "schema.yaml",
                "-f",
                format,
            ])
            .arg("-o")
            .arg(&out_path)
            .arg("Other.tsv")
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8(out.stderr).unwrap(),
            format!(
                "{PRE_FLIGHT}Error: FileNotFoundError: No input data for any class derivation: \
                 expected one of ['Person'], found ['Other']\n"
            )
        );
        assert_eq!(std::fs::read(&out_path).unwrap(), b"", "{format}");
    }
}

/// A block that reuses the previous block's joins registers them again (`transform_spec`), so
/// when the first block ran in the join engine (which quotes the key) and the second reads its
/// joins row by row, the second's `CREATE INDEX` meets the keyword key. Here `Other` has no
/// `ref` slot, so its block cannot run in the join engine.
#[test]
fn a_keyword_join_key_fails_when_a_later_block_reuses_the_joins() {
    let dir = tempdir().expect("tempdir");
    std::fs::write(
        dir.path().join("schema.yaml"),
        "id: https://example.org/s\nname: s\nprefixes:\n  linkml: https://w3id.org/linkml/\n\
         imports: [linkml:types]\ndefault_range: string\nclasses:\n  Person:\n    \
         attributes:\n      id: {identifier: true}\n      ref: {}\n  Other:\n    \
         attributes:\n      id: {identifier: true}\n",
    )
    .unwrap();
    let block = |class: &str| {
        format!(
            "  {class}:\n    populated_from: {class}\n    joins:\n      Tab:\n        \
             source_key: ref\n        lookup_key: order\n    slot_derivations:\n      id: {{}}\n"
        )
    };
    let spec = format!("class_derivations:\n{}{}", block("Person"), block("Other"));
    std::fs::write(dir.path().join("spec.yaml"), spec).unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir(&data).unwrap();
    std::fs::write(data.join("Person.tsv"), "id\tref\np1\to1\n").unwrap();
    std::fs::write(data.join("Other.tsv"), "id\tref\nq1\to1\n").unwrap();
    std::fs::write(data.join("Tab.tsv"), "order\tx\no1\ty\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
        .current_dir(dir.path())
        .args([
            "-q",
            "map-data",
            "-T",
            "spec.yaml",
            "-s",
            "schema.yaml",
            "-f",
            "json",
            "data",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(
        stderr,
        format!(
            "Error: _duckdb.ParserException: Parser Error: syntax error at or near \"order\"\n\n\
             LINE 1: CREATE INDEX IF NOT EXISTS idx_Tab_order ON Tab (order)\n{}^\n",
            " ".repeat(57)
        )
    );
}

/// `LookupIndex.register_table` checks a join's name and key against `_IDENTIFIER_RE` and pastes
/// them into its SQL unquoted, so DuckDB's parser refuses one named like a reserved keyword; the
/// join engine checks the identifiers but quotes them.
#[test]
fn a_join_named_like_a_keyword_fails_as_duckdb_parses_it() {
    let dir = tempdir().expect("tempdir");
    let schema = "\
id: https://example.org/s
name: s
prefixes:
  linkml: https://w3id.org/linkml/
imports: [linkml:types]
default_range: string
classes:
  Person:
    attributes:
      id: {identifier: true}
      ref: {}
";
    std::fs::write(dir.path().join("schema.yaml"), schema).unwrap();
    let data = dir.path().join("data");
    // `engine`: without the `Missing` join (no table) the block runs in the join engine.
    let run = |name: &str, key: &str, ext: &str, engine: bool| {
        if data.exists() {
            std::fs::remove_dir_all(&data).unwrap();
        }
        std::fs::create_dir(&data).unwrap();
        if ext == "json" {
            std::fs::write(data.join("Person.json"), r#"[{"id":"p1","ref":"o1"}]"#).unwrap();
            let table = format!(r#"[{{"{key}":"o1","x":"y"}}]"#);
            std::fs::write(data.join(format!("{name}.json")), table).unwrap();
        } else {
            std::fs::write(data.join("Person.tsv"), "id\tref\np1\to1\n").unwrap();
            let table = format!("{key}\tx\no1\ty\n");
            std::fs::write(data.join(format!("{name}.tsv")), table).unwrap();
        }
        let missing = if engine {
            ""
        } else {
            "      Missing:\n        source_key: ref\n        lookup_key: id\n"
        };
        let spec = format!(
            "class_derivations:\n  Person:\n    populated_from: Person\n    joins:\n      \
             \"{name}\":\n        source_key: ref\n        lookup_key: \"{key}\"\n{missing}    \
             slot_derivations:\n      id: {{}}\n"
        );
        std::fs::write(dir.path().join("spec.yaml"), spec).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
            .current_dir(dir.path())
            .args([
                "-q",
                "map-data",
                "-T",
                "spec.yaml",
                "-s",
                "schema.yaml",
                "-f",
                "json",
            ])
            .arg("data")
            .output()
            .unwrap();
        let stderr = String::from_utf8(out.stderr).unwrap();
        match stderr.find("Error: ") {
            Some(at) => stderr[at..].to_owned(),
            None => format!("ok {}", out.status.code().unwrap()),
        }
    };
    let tsv_read = "SELECT * FROM read_csv_auto(?, all_varchar=true...";
    assert_eq!(
        run("Order", "id", "tsv", false),
        format!(
            "Error: _duckdb.ParserException: Parser Error: syntax error at or near \"Order\"\n\n\
             LINE 1: CREATE OR REPLACE TABLE Order AS {tsv_read}\n{}^\n",
            " ".repeat(32)
        )
    );
    assert_eq!(
        run("order", "id", "json", false),
        format!(
            "Error: _duckdb.ParserException: Parser Error: syntax error at or near \"order\"\n\n\
             LINE 1: CREATE OR REPLACE TABLE order AS SELECT CAST(columns(*) AS VARCHAR) \
             FROM read_json_...\n{}^\n",
            " ".repeat(32)
        )
    );
    assert_eq!(
        run("Tab", "order", "tsv", false),
        format!(
            "Error: _duckdb.ParserException: Parser Error: syntax error at or near \"order\"\n\n\
             LINE 1: CREATE INDEX IF NOT EXISTS idx_Tab_order ON Tab (order)\n{}^\n",
            " ".repeat(57)
        )
    );
    assert_eq!(
        run("Tab", "at", "json", false),
        format!(
            "Error: _duckdb.ParserException: Parser Error: syntax error at or near \")\"\n\n\
             LINE 1: CREATE INDEX IF NOT EXISTS idx_Tab_at ON Tab (at)\n{}^\n",
            " ".repeat(56)
        )
    );
    for engine in [false, true] {
        assert_eq!(
            run("my-tab", "id", "tsv", engine),
            "Error: ValueError: Invalid identifier: 'my-tab'\n"
        );
        assert_eq!(
            run("Tab", "a b", "tsv", engine),
            "Error: ValueError: Invalid identifier: 'a b'\n"
        );
    }
    assert_eq!(run("Order", "id", "tsv", true), "ok 0");
    assert_eq!(run("Tab", "order", "json", true), "ok 0");
}

/// Corpus case 9bcfde5d19ed: `{boss}` over indexed input is a `ProxyObject`, which upstream keeps
/// in the target object; its JSON writer's `_asdict` probe raises the proxy's `ValueError`.
#[test]
fn a_bare_reference_fails_when_written_as_json() {
    let case =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/differential/corpus/9bcfde5d19ed");
    for format in ["json", "jsonl"] {
        let out = Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
            .current_dir(&case)
            .args(["map-data", "-s", "schema.yaml", "-T", "spec.yaml"])
            .args(["--source-type", "Container", "-f", format, "data/data.yaml"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert_eq!(
            String::from_utf8(out.stderr).unwrap(),
            "Error: ValueError: No such slot _asdict as an attribute of Person ancestors or as a \
             slot definition in the schema\n",
            "{format}"
        );
    }
}

/// The proxy's YAML (the whole object index and schema view) and CSV / TSV (an address) differ
/// from run to run upstream; Rust refuses it.
#[test]
fn a_bare_reference_is_refused_in_yaml_and_tables() {
    let case =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/differential/corpus/9bcfde5d19ed");
    for format in ["yaml", "tsv", "csv"] {
        let out = Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
            .current_dir(&case)
            .args(["map-data", "-s", "schema.yaml", "-T", "spec.yaml"])
            .args(["--source-type", "Container", "-f", format, "data/data.yaml"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert_eq!(
            String::from_utf8(out.stderr).unwrap(),
            "Error: unrepresentable value: a Python ProxyObject\n",
            "{format}"
        );
    }
}
