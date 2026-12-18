//! `compile` (upstream `cli.py` L556-590): the `python` and `markdown` compilers over the
//! personinfo example, the `-o` file, and the errors upstream raises before compiling.
//!
//! Every expectation was produced by upstream `linkml-map` v0.6.0 (the frozen-lock venv) on
//! the same files.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn example() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/examples/personinfo_basic")
}

fn run(cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
        .current_dir(cwd)
        .args(args)
        .output()
        .unwrap()
}

fn compile(target: &str) -> Output {
    run(
        &example(),
        &[
            "compile",
            "-T",
            "transform/personinfo-to-agent.transform.yaml",
            "-s",
            "source/personinfo.yaml",
            "--target",
            target,
        ],
    )
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn last_line(out: &Output) -> String {
    stderr(out)
        .lines()
        .rfind(|l| !l.trim().is_empty())
        .unwrap_or("")
        .to_owned()
}

/// `PythonCompiler` renders upstream's template; the example's own output file is upstream's.
#[test]
fn python_target_is_upstreams() {
    let out = compile("python");
    assert!(out.status.success(), "{}", stderr(&out));
    let expected = std::fs::read(example().join("output/personinfo_compiled.py")).unwrap();
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(expected).unwrap()
    );
}

/// `MarkdownCompiler` renders the vendored `markdown.j2` with Jinja2's HTML auto-escaping.
/// (The example's `personinfo_compiled.md` predates upstream's current template.)
#[test]
fn markdown_target_is_upstreams() {
    let out = compile("markdown");
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(String::from_utf8(out.stdout).unwrap(), MARKDOWN);
}

/// `-o` writes the same text to the file and nothing to stdout.
#[test]
fn output_option_writes_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("out.md");
    let out = run(
        &example(),
        &[
            "compile",
            "-T",
            "transform/personinfo-to-agent.transform.yaml",
            "-s",
            "source/personinfo.yaml",
            "--target",
            "markdown",
            "-o",
            path.to_str().unwrap(),
        ],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(out.stdout.is_empty());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), MARKDOWN);
}

/// The order upstream fails in: `SchemaView(schema)` (no `-s` is `None.name`), the compiler
/// choice, then the specs.
#[test]
fn errors_are_upstreams() {
    let ex = example();
    let spec = "transform/personinfo-to-agent.transform.yaml";
    let schema = "source/personinfo.yaml";
    // `os.path.abspath` against `os.getcwd()`, which has no `..` or symbolic link.
    let cwd = ex.canonicalize().unwrap();
    let abs = |rel: &str| cwd.join(rel).to_str().unwrap().to_owned();
    for (args, line) in [
        (
            vec!["compile", "-T", spec],
            "Error: AttributeError: 'NoneType' object has no attribute 'name'".to_owned(),
        ),
        (
            vec!["compile", "-T", spec, "-s", schema, "--target", "sql"],
            "Error: NotImplementedError: Compiler sql not implemented".to_owned(),
        ),
        (
            vec!["compile", "-T", spec, "-s", schema, "--target", "graphviz"],
            "Error: NotImplementedError: Compiler graphviz not implemented".to_owned(),
        ),
        // The schema is read before the compiler is chosen.
        (
            vec!["compile", "-T", spec, "-s", "nope.yaml", "--target", "sql"],
            format!(
                "Error: FileNotFoundError: [Errno 2] No such file or directory: '{}'",
                abs("nope.yaml")
            ),
        ),
        (
            vec!["compile", "-T", spec, "-s", "source"],
            format!(
                "Error: IsADirectoryError: [Errno 21] Is a directory: '{}'",
                abs("source")
            ),
        ),
        (
            vec!["compile", "-T", "nope.yaml", "-s", schema],
            "Error: FileNotFoundError: Spec path does not exist: nope.yaml".to_owned(),
        ),
    ] {
        let out = run(&ex, &args);
        assert_eq!(out.status.code(), Some(1), "{args:?}: {}", stderr(&out));
        assert_eq!(last_line(&out), line, "{args:?}");
        assert!(out.stdout.is_empty());
    }
}

const MARKDOWN: &str = "\
# PersonInfo to Agent example transformation

## Class Mappings


### Container `<-` Container

| Target | Target Range | Source | Source Range | Info |
| ------ | ------ | ---- | ---- | ---- |
| agents | | Agent |  persons  | . | . |

### Entity

| Target | Target Range | Source | Source Range | Info |
| ------ | ------ | ---- | ---- | ---- |

### Agent `<-` Person

| Target | Target Range | Source | Source Range | Info |
| ------ | ------ | ---- | ---- | ---- |
| id | | None |  id  | . | . |
| label | | None |  name  | . | . |
| age | | None |  [expression]  | . | . |
| primary_email | | None |  primary_email  | . | . |
| secondary_email | | None |  [expression]  | . | . |
| gender | | None |  [expression]  | . | . |
| driving_since | | None |  [expression]  | . | . |
| first_known_event | | None |  [expression]  | . | . |
| death_date | | None |  [expression]  | . | . |
| current_address | | Address |  current_address  | . | . |
| has_familial_relationships | | FamilialRelationship |  has_familial_relationships  | . | . |

### Address `<-` Address

| Target | Target Range | Source | Source Range | Info |
| ------ | ------ | ---- | ---- | ---- |
| address_of | | None |  [expression]  | . | . |
| street | | None |  street  | . | . |
| city | | None |  city  | . | . |

### FamilialRelationship `<-` FamilialRelationship

| Target | Target Range | Source | Source Range | Info |
| ------ | ------ | ---- | ---- | ---- |
| type | | None |  type  | . | . |
| related_to | | Agent |  related_to  | . | . |

## Enum Mappings


### Target enum FamilialRelationshipType

| Target | Source | Info |
| ------ | ------ | ---- |
| SIBLING_OF | SIBLING_OF | . |
| CHILD_OF | CHILD_OF | . |";
