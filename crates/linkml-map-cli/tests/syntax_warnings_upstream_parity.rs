//! The `SyntaxWarning`s CPython's parser prints while upstream linkml-map v0.6.0 reads an
//! expression, and the expression forms simpleeval refuses.
//!
//! `ast.parse` and `compile` report an invalid escape sequence (`"\d"`), an invalid octal
//! escape (`"\777"`), `\{` in an f-string and a number run into a keyword (`1if`) through
//! `warnings.warn_explicit` with no registry, so the default filter prints every one, as
//! `<unknown>:LINE: SyntaxWarning: MESSAGE`, whatever `-q` says. Upstream parses an
//! expression at every site that reads it: join synthesis twice (`extract_table_references`,
//! `extract_braced_reference_roots`), the validator's `_scan_expr` (twice when the expression
//! has an `expr` and its class is in the source schema), then `_parse_cached` once per
//! process, and asteval on every row. Every expected text below is what the upstream CLI
//! printed for the same input.

use std::path::Path;
use std::process::{Command, Output};

use tempfile::{TempDir, tempdir};

const SCHEMA: &str = "\
id: https://example.org/s
name: s
prefixes:
  linkml: https://w3id.org/linkml/
default_prefix: s
imports: [linkml:types]
enums:
  Col:
    permissible_values: {red: {}, blue: {}}
classes:
  Person:
    tree_root: true
    attributes:
      id: {identifier: true}
      name: {}
      age: {range: integer}
      col: {range: Col}
";

const ROWS: &str = "id\tname\tage\np1\tA\t1\np2\tB\t2\n";

fn fixture(expr: &str) -> TempDir {
    let dir = tempdir().expect("tempdir");
    let spec = format!(
        "class_derivations:\n  Person:\n    populated_from: Person\n    slot_derivations:\n      \
         id: {{}}\n      name:\n        expr: {}\n",
        serde_json::to_string(expr).unwrap()
    );
    std::fs::write(dir.path().join("schema.yaml"), SCHEMA).unwrap();
    std::fs::write(dir.path().join("spec.yaml"), spec).unwrap();
    std::fs::write(dir.path().join("Person.tsv"), ROWS).unwrap();
    dir
}

fn cli(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("run linkml-tr-rs")
}

fn map_data(dir: &Path, flags: &[&str]) -> Output {
    let mut args = flags.to_vec();
    args.extend([
        "map-data",
        "-T",
        "spec.yaml",
        "-s",
        "schema.yaml",
        "-f",
        "jsonl",
        "Person.tsv",
    ]);
    cli(dir, &args)
}

fn text(bytes: &[u8]) -> &str {
    std::str::from_utf8(bytes).expect("utf-8")
}

fn lines(line: &str, times: usize) -> String {
    format!("{line}\n").repeat(times)
}

const ESCAPE_D: &str = "<unknown>:1: SyntaxWarning: invalid escape sequence '\\d'";

/// Join synthesis (2), the pre-flight validator (2) and `_parse_cached` (1, cached for
/// the second row).
#[test]
fn an_invalid_escape_warns_once_per_parse_site() {
    let dir = fixture(r#""\d" + name"#);
    let out = map_data(dir.path(), &[]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(text(&out.stderr), lines(ESCAPE_D, 5));
    assert_eq!(
        text(&out.stdout),
        "{\"id\": \"p1\", \"name\": \"\\\\dA\"}\n{\"id\": \"p2\", \"name\": \"\\\\dB\"}\n"
    );
}

#[test]
fn quiet_does_not_hide_syntax_warnings() {
    let dir = fixture(r#""\d" + name"#);
    let out = map_data(dir.path(), &["-q"]);
    assert_eq!(text(&out.stderr), lines(ESCAPE_D, 5));
}

/// `--unrestricted-eval` adds `_is_statement_block`'s `compile(..., "eval")`, cached too.
#[test]
fn unrestricted_eval_adds_the_statement_block_check() {
    let dir = fixture(r#""\d" + name"#);
    let out = cli(
        dir.path(),
        &[
            "map-data",
            "--unrestricted-eval",
            "-T",
            "spec.yaml",
            "-s",
            "schema.yaml",
            "-f",
            "jsonl",
            "Person.tsv",
        ],
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(text(&out.stderr), lines(ESCAPE_D, 6));
}

/// A statement block is parsed by asteval on every row: synthesis (2), validator (2) and
/// asteval for each of the two rows; `_is_statement_block`'s eval-mode parse fails before
/// it reaches the string.
#[test]
fn a_statement_block_warns_on_every_row() {
    let dir = fixture("x = \"\\d\"\ntarget = x + src.name");
    let out = cli(
        dir.path(),
        &[
            "map-data",
            "--unrestricted-eval",
            "-T",
            "spec.yaml",
            "-s",
            "schema.yaml",
            "-f",
            "jsonl",
            "Person.tsv",
        ],
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(text(&out.stderr), lines(ESCAPE_D, 6));
    assert_eq!(
        text(&out.stdout),
        "{\"id\": \"p1\", \"name\": \"\\\\dA\"}\n{\"id\": \"p2\", \"name\": \"\\\\dB\"}\n"
    );
}

/// The tokenizer's warnings (`\{` in an f-string, a number run into a keyword) and the
/// string parser's (an octal escape above `\377`), in source order within one parse.
#[test]
fn tokenizer_and_octal_warnings() {
    let dir = fixture(r#"f"\{name}" + "\777""#);
    let out = map_data(dir.path(), &[]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let pair = "<unknown>:1: SyntaxWarning: invalid escape sequence '\\{'\n\
                <unknown>:1: SyntaxWarning: invalid octal escape sequence '\\777'\n";
    assert_eq!(text(&out.stderr), pair.repeat(5));
    assert_eq!(
        text(&out.stdout),
        "{\"id\": \"p1\", \"name\": \"\\\\A\u{1ff}\"}\n{\"id\": \"p2\", \"name\": \"\\\\B\u{1ff}\"}\n"
    );

    let dir = fixture("1if name else 2");
    let out = map_data(dir.path(), &[]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        text(&out.stderr),
        lines("<unknown>:1: SyntaxWarning: invalid decimal literal", 5)
    );
}

/// A parse that fails still warns first; `_parse_cached` does not cache the failure, so
/// the row parses (and warns) again.
#[test]
fn a_failing_parse_warns_before_the_error() {
    let dir = fixture(r#""\d" +"#);
    let out = map_data(dir.path(), &[]);
    assert!(!out.status.success());
    assert_eq!(
        text(&out.stderr),
        format!(
            "{}: [error] invalid syntax (<unknown>, line 1)\n{ESCAPE_D}\n\
             Error: SyntaxError: invalid syntax (<unknown>, line 1)\n",
            lines(ESCAPE_D, 5)
        )
    );
}

/// validate-spec's semantic phase: `_scan_expr` from `_build_joined_class_map` and from
/// `_validate_slot_derivation`.
#[test]
fn validate_spec_warns_from_the_semantic_phase() {
    let dir = fixture(r#""\d" + name"#);
    let out = cli(
        dir.path(),
        &[
            "validate-spec",
            "--source-schema",
            "schema.yaml",
            "spec.yaml",
        ],
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(text(&out.stderr), lines(ESCAPE_D, 2));
    assert_eq!(text(&out.stdout), "spec.yaml: ok\n");
}

/// simpleeval looks a node's handler up before it visits the node's children, so a
/// `Yield`, `YieldFrom` or `Await` anywhere is refused by name.
#[test]
fn yield_and_await_are_not_available() {
    for (expr, node) in [
        ("(yield)", "Yield"),
        ("f\"{yield}\"", "Yield"),
        ("yield name", "Yield"),
        ("yield from name", "YieldFrom"),
        ("await name", "Await"),
        ("-await name ** 2", "Await"),
    ] {
        let dir = fixture(expr);
        let out = map_data(dir.path(), &[]);
        assert!(!out.status.success(), "{expr}");
        assert_eq!(
            text(&out.stderr),
            format!(
                "Error: linkml_map.transformer.errors.TransformationError: Sorry, {node} is not available in this evaluator; \
                 class_derivation=Person (from Person); slot_derivation=name\n"
            ),
            "{expr}"
        );
    }
}

/// `ast.parse` takes a bare tuple as an expression statement; simpleeval evaluates it.
#[test]
fn a_bare_tuple_is_an_expression() {
    let dir = fixture("1, 2");
    let out = map_data(dir.path(), &[]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        text(&out.stdout),
        "{\"id\": \"p1\", \"name\": [1, 2]}\n{\"id\": \"p2\", \"name\": [1, 2]}\n"
    );
}

/// simpleeval evaluates `body[0]` of the module: the first statement, not the last.
#[test]
fn restricted_eval_reads_the_first_statement() {
    let dir = fixture("name; 1/0");
    let out = map_data(dir.path(), &[]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        text(&out.stdout),
        "{\"id\": \"p1\", \"name\": \"A\"}\n{\"id\": \"p2\", \"name\": \"B\"}\n"
    );
}

/// `ReferenceValidator.normalize` expands the `{key: value}` short form of every `KeyVal`
/// mapping on class, enum and permissible-value derivations, not only slot derivations.
#[test]
fn keyval_short_forms_load_on_every_derivation() {
    let dir = tempdir().expect("tempdir");
    std::fs::write(dir.path().join("schema.yaml"), SCHEMA).unwrap();
    std::fs::write(dir.path().join("Person.tsv"), ROWS).unwrap();
    std::fs::write(
        dir.path().join("spec.yaml"),
        "class_derivations:
  Person:
    populated_from: Person
    value_mappings: {a: b}
    expression_mappings: {c: '1'}
    slot_derivations:
      id: {}
      name:
        expression_to_value_mappings: {'name == \"A\"': yes}
enum_derivations:
  Col:
    populated_from: Col
    value_mappings: {red: blue}
    expression_to_value_mappings: {'x': y}
    permissible_value_derivations:
      blue:
        populated_from: red
        value_mappings: {red: blue}
",
    )
    .unwrap();
    let out = map_data(dir.path(), &[]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(text(&out.stderr), "");
    assert_eq!(
        text(&out.stdout),
        "{\"id\": \"p1\", \"name\": \"A\"}\n{\"id\": \"p2\", \"name\": \"B\"}\n"
    );
}

/// schema_mapper.py L312-316: the message shows `str(pv_derivation)`, pydantic's
/// `field=repr(value)` list.
#[test]
fn a_permissible_value_derivation_without_sources_shows_the_model() {
    let dir = tempdir().expect("tempdir");
    std::fs::write(dir.path().join("schema.yaml"), SCHEMA).unwrap();
    std::fs::write(
        dir.path().join("spec.yaml"),
        "enum_derivations:
  Col:
    populated_from: Col
    permissible_value_derivations:
      blue:
        description: \"it's\"
        comments: [a, \"b\\\"c\"]
        implements: x
        copy_directives: {foo: {copy_all: true}}
        overrides: {a: [1, true]}
        value_mappings: {red: 1}
        hide: true
",
    )
    .unwrap();
    let out = cli(
        dir.path(),
        &["derive-schema", "-T", "spec.yaml", "schema.yaml"],
    );
    assert!(!out.status.success());
    assert_eq!(
        text(&out.stderr),
        "Error: ValueError: Missing populated_from or sources for description=\"it's\" \
         implements=['x'] comments=['a', 'b\"c'] name='blue' copy_directives={'foo': \
         CopyDirective(element_name='foo', copy_all=True, exclude_all=None, exclude=None, \
         include=None, add=None)} overrides={'a': [1, True]} is_a=None mixins=[] \
         value_mappings={'red': KeyVal(key='red', value=1)} expression_mappings={} \
         expression_to_value_mappings={} expression_to_expression_mappings={} \
         mirror_source=None expr=None populated_from=[] sources=[] hide=True\n"
    );
}

/// The untyped fields of a permissible value derivation (`overrides`, a `KeyVal`'s
/// `value`, a copy directive's lists) show what PyYAML built by its `repr`: dates and
/// datetimes, non-finite floats and mapping keys that are no `str`.
#[test]
fn a_permissible_value_derivation_shows_python_scalars() {
    let dir = tempdir().expect("tempdir");
    std::fs::write(dir.path().join("schema.yaml"), SCHEMA).unwrap();
    std::fs::write(
        dir.path().join("spec.yaml"),
        "enum_derivations:
  Col:
    populated_from: Col
    permissible_value_derivations:
      blue:
        overrides: {d: 2020-01-02, t: 2020-01-02 10:11:12.5, z: 2001-12-14t21:59:43.10-05:00, \
         f: [.inf, -.inf, .nan], n: null, 2020-01-03: k, 1: one, null: none, 1.5: f}
        value_mappings: {red: 2020-01-02, green: {value: 2020-01-02 03:04:05}}
        copy_directives: {c: {element_name: c, exclude: 2020-01-02}}
",
    )
    .unwrap();
    let out = cli(
        dir.path(),
        &["derive-schema", "-T", "spec.yaml", "schema.yaml"],
    );
    assert!(!out.status.success());
    assert_eq!(
        text(&out.stderr),
        "Error: ValueError: Missing populated_from or sources for description=None implements=[] \
         comments=[] name='blue' copy_directives={'c': CopyDirective(element_name='c', \
         copy_all=None, exclude_all=None, exclude=datetime.date(2020, 1, 2), include=None, \
         add=None)} overrides={'d': datetime.date(2020, 1, 2), 't': datetime.datetime(2020, 1, 2, \
         10, 11, 12, 500000), 'z': datetime.datetime(2001, 12, 14, 21, 59, 43, 100000, \
         tzinfo=datetime.timezone(datetime.timedelta(days=-1, seconds=68400))), 'f': [inf, -inf, \
         nan], 'n': None, datetime.date(2020, 1, 3): 'k', 1: 'one', None: 'none', 1.5: 'f'} \
         is_a=None mixins=[] value_mappings={'red': KeyVal(key='red', value=datetime.date(2020, \
         1, 2)), 'green': KeyVal(key='green', value=datetime.datetime(2020, 1, 2, 3, 4, 5))} \
         expression_mappings={} expression_to_value_mappings={} \
         expression_to_expression_mappings={} mirror_source=None expr=None populated_from=[] \
         sources=[] hide=None\n"
    );
}

/// `_eval_formattedvalue` evaluates the format spec before the value.
#[test]
fn an_fstring_format_spec_is_evaluated_first() {
    let dir = fixture("f\"{1/0:{[][0]}}\"");
    let out = map_data(dir.path(), &[]);
    assert!(!out.status.success());
    assert_eq!(
        text(&out.stderr),
        "Error: linkml_map.transformer.errors.TransformationError: list index out of range; class_derivation=Person \
         (from Person); slot_derivation=name\n"
    );
}

/// `_scan_expr`'s `ast.walk` over the exec-mode parse meets every expression of every
/// statement: annotations, deleted targets, decorators, defaults, class bases, `type`
/// aliases, `match` subjects, guards and value patterns, exception types and
/// attribute or subscript targets. A name an annotated assignment or a `type` alias
/// binds is a `Store`-context name, not a reference.
#[test]
fn validate_spec_sees_names_in_every_statement() {
    let refs = |names: &[&str]| -> String {
        let mut out = String::from("spec.yaml:\n");
        for n in names {
            out.push_str(&format!(
                "  class_derivations[Person].slot_derivations[name]: [warning] Expression \
                 references '{n}' which is not a slot on the source class\n"
            ));
        }
        out
    };
    for (expr, names) in [
        ("foo:bar", &["bar"][..]),
        ("x: int = qq", &["qq"]),
        ("a.b: qq = rr", &["a", "qq", "rr"]),
        ("a[i]: qq", &["a", "i", "qq"]),
        ("foo: int\nfoo", &[]),
        ("del qq", &["qq"]),
        ("del qq.x, rr[ss]", &["qq", "rr", "ss"]),
        (
            "def f(a: qq = rr, *b: ss, c: tt = uu, **d: vv) -> ww: pass",
            &["qq", "rr", "ss", "tt", "uu", "vv", "ww"],
        ),
        ("@dec(qq)\ndef f[T: rr](): pass", &["dec", "qq", "rr"]),
        ("class C(qq, metaclass=rr): pass", &["qq", "rr"]),
        ("@dec\nclass C: x = qq", &["dec", "qq"]),
        ("type X[T: qq] = rr\nX", &["qq", "rr"]),
        (
            "match qq:\n    case rr.ss: pass\n    case [tt, *uu] if vv: pass\n    \
             case {\"k\": ww}: pass\n    case Cls(xx, yy=zz): pass\n    case aa as bb: pass",
            &["Cls", "qq", "rr", "vv"],
        ),
        ("try:\n    pass\nexcept qq as e:\n    pass", &["qq"]),
        ("with qq as (a, b.c): pass", &["b", "qq"]),
        ("for a[i] in qq: pass", &["a", "i", "qq"]),
    ] {
        let dir = fixture(expr);
        let out = cli(
            dir.path(),
            &[
                "validate-spec",
                "--source-schema",
                "schema.yaml",
                "spec.yaml",
            ],
        );
        assert!(out.status.success(), "{expr}: {}", text(&out.stderr));
        if names.is_empty() {
            assert_eq!(text(&out.stderr), "", "{expr}");
            assert_eq!(text(&out.stdout), "spec.yaml: ok\n", "{expr}");
        } else {
            assert_eq!(text(&out.stderr), refs(names), "{expr}");
            assert_eq!(
                text(&out.stdout),
                "spec.yaml: ok (with warnings)\n",
                "{expr}"
            );
        }
    }
}
