//! What linkml-runtime raises for a schema file that is not valid YAML.
//!
//! `YAMLLoader.load_as_dict` reads the file into a `StringIO` named after the file
//! (`os.path.relpath(source_file, base_path)`, the file's own name) and calls
//! `yaml.load(data, DupCheckYamlLoader)`. That loader is `yaml.CSafeLoader` (libyaml's
//! scanner and parser, `_yaml.pyx`'s composer) with linkml-runtime's own mapping and
//! sequence constructors, which reject a repeated key (`ValueError: Duplicate key: "x"`)
//! and an empty list element (`ConstructorError: Empty list elements are not allowed`).
//!
//! [`check`] replays that load on the text and returns the last line of the traceback,
//! `Type: str(exc)`, for the first error, in the order upstream meets them: a libyaml
//! error or a composer error (undefined alias, repeated anchor) in the first document,
//! then whatever the next event raises (a second document is `ComposerError: expected a
//! single document in the stream`), then the constructors, depth first.

use std::collections::HashMap;

use linkml_map_core::pyfmt::{py_float_repr, py_repr_str};
use linkml_map_core::pyyaml::{LoadError, construct_scalar, resolve_scalar_tag};
use linkml_map_core::value::Value;

use crate::libyaml::{Event, EventKind, Mark, ParseError, Parser};

const TAG_PREFIX: &str = "tag:yaml.org,2002:";

/// `Mark.__str__` without a snippet (CParser marks carry no buffer).
fn mark(name: &str, m: Mark) -> String {
    format!(
        "  in \"{name}\", line {}, column {}",
        m.line + 1,
        m.column + 1
    )
}

/// `MarkedYAMLError.__str__`, with its class.
fn marked(
    class: &str,
    name: &str,
    context: Option<(&str, Mark)>,
    problem: &str,
    problem_mark: Mark,
) -> String {
    let mut lines = Vec::new();
    if let Some((context, context_mark)) = context {
        lines.push(context.to_owned());
        if context_mark != problem_mark {
            lines.push(mark(name, context_mark));
        }
    }
    lines.push(problem.to_owned());
    lines.push(mark(name, problem_mark));
    format!("{class}: {}", lines.join("\n"))
}

/// `CParser._parser_error`.
fn parser_error(e: &ParseError, name: &str) -> String {
    if e.reader {
        return format!(
            "ReaderError: unacceptable character #x{:04x}: {}\n  in \"{name}\", position {}",
            e.problem_value, e.problem, e.problem_offset
        );
    }
    let class = if e.scanner {
        "ScannerError"
    } else {
        "ParserError"
    };
    // PARITY: C libyaml's scanner misspells this problem; `unsafe-libyaml` corrected it.
    let problem = if e.problem == "did not find expected hexadecimal number" {
        "did not find expected hexdecimal number".to_owned()
    } else {
        e.problem.clone()
    };
    let mut lines = Vec::new();
    if let Some((context, context_mark)) = &e.context {
        lines.push(context.clone());
        if *context_mark != e.problem_mark {
            lines.push(mark(name, *context_mark));
        }
    }
    lines.push(problem);
    lines.push(mark(name, e.problem_mark));
    format!("{class}: {}", lines.join("\n"))
}

enum NodeValue {
    Scalar(String),
    Sequence(Vec<usize>),
    Mapping(Vec<(usize, usize)>),
}

struct Node {
    tag: String,
    start_mark: Mark,
    value: NodeValue,
}

impl Node {
    fn id(&self) -> &'static str {
        match self.value {
            NodeValue::Scalar(_) => "scalar",
            NodeValue::Sequence(_) => "sequence",
            NodeValue::Mapping(_) => "mapping",
        }
    }

    /// `not node.value`.
    fn is_empty(&self) -> bool {
        match &self.value {
            NodeValue::Scalar(s) => s.is_empty(),
            NodeValue::Sequence(items) => items.is_empty(),
            NodeValue::Mapping(pairs) => pairs.is_empty(),
        }
    }
}

struct Composer<'a> {
    parser: Parser<'a>,
    name: &'a str,
    nodes: Vec<Node>,
    anchors: HashMap<String, usize>,
}

impl Composer<'_> {
    fn next(&mut self) -> Result<Event, String> {
        match self.parser.next_event() {
            Ok(Some(event)) => Ok(event),
            Ok(None) => Ok(Event {
                kind: EventKind::StreamEnd,
                start_mark: Mark { line: 0, column: 0 },
            }),
            Err(e) => Err(parser_error(&e, self.name)),
        }
    }

    /// `_compose_node`, `event` being the node's first event.
    fn compose_node(&mut self, event: Event) -> Result<usize, String> {
        let (anchor, tag) = match &event.kind {
            EventKind::Alias { anchor } => {
                return self.anchors.get(anchor).copied().ok_or_else(|| {
                    marked(
                        "ComposerError",
                        self.name,
                        None,
                        "found undefined alias",
                        event.start_mark,
                    )
                });
            }
            EventKind::Scalar { anchor, tag, .. }
            | EventKind::SequenceStart { anchor, tag }
            | EventKind::MappingStart { anchor, tag } => (anchor.clone(), tag.clone()),
            _ => unreachable!("libyaml only starts a node here"),
        };
        if let Some(anchor) = &anchor
            && let Some(&first) = self.anchors.get(anchor)
        {
            return Err(marked(
                "ComposerError",
                self.name,
                Some((
                    "found duplicate anchor; first occurrence",
                    self.nodes[first].start_mark,
                )),
                "second occurrence",
                event.start_mark,
            ));
        }
        let tag = tag.filter(|t| t != "!");
        let id = self.nodes.len();
        let value = match event.kind {
            EventKind::Scalar {
                value,
                plain_implicit,
                ..
            } => {
                let tag = tag.unwrap_or_else(|| resolve_scalar_tag(&value, plain_implicit));
                self.nodes.push(Node {
                    tag,
                    start_mark: event.start_mark,
                    value: NodeValue::Scalar(value),
                });
                if let Some(anchor) = anchor {
                    self.anchors.insert(anchor, id);
                }
                return Ok(id);
            }
            EventKind::SequenceStart { .. } => {
                self.nodes.push(Node {
                    tag: tag.unwrap_or_else(|| format!("{TAG_PREFIX}seq")),
                    start_mark: event.start_mark,
                    value: NodeValue::Sequence(Vec::new()),
                });
                if let Some(anchor) = anchor {
                    self.anchors.insert(anchor, id);
                }
                let mut items = Vec::new();
                loop {
                    let event = self.next()?;
                    if matches!(event.kind, EventKind::SequenceEnd) {
                        break;
                    }
                    items.push(self.compose_node(event)?);
                }
                NodeValue::Sequence(items)
            }
            _ => {
                self.nodes.push(Node {
                    tag: tag.unwrap_or_else(|| format!("{TAG_PREFIX}map")),
                    start_mark: event.start_mark,
                    value: NodeValue::Mapping(Vec::new()),
                });
                if let Some(anchor) = anchor {
                    self.anchors.insert(anchor, id);
                }
                let mut pairs = Vec::new();
                loop {
                    let event = self.next()?;
                    if matches!(event.kind, EventKind::MappingEnd) {
                        break;
                    }
                    let key = self.compose_node(event)?;
                    let event = self.next()?;
                    let value = self.compose_node(event)?;
                    pairs.push((key, value));
                }
                NodeValue::Mapping(pairs)
            }
        };
        self.nodes[id].value = value;
        Ok(id)
    }
}

/// `yaml.load(StringIO(text), DupCheckYamlLoader)` with the stream named `name`: the
/// error upstream raises, as `Type: str(exc)`, or `None` when the text loads.
// gate:internal — schema loading helper.
pub fn check(text: &str, name: &str) -> Option<String> {
    // libyaml skips a leading byte-order mark before it counts columns.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut composer = Composer {
        parser: Parser::new(text),
        name,
        nodes: Vec::new(),
        anchors: HashMap::new(),
    };
    let root = match compose_single(&mut composer) {
        Ok(Some(root)) => root,
        Ok(None) => return None,
        Err(e) => return Some(e),
    };
    let mut constructor = Constructor {
        nodes: &composer.nodes,
        name,
        constructed: HashMap::new(),
        building: Vec::new(),
    };
    constructor.construct_object(root).err()
}

/// `CParser.get_single_node`.
fn compose_single(composer: &mut Composer<'_>) -> Result<Option<usize>, String> {
    composer.next()?; // StreamStart
    let mut event = composer.next()?;
    let mut document = None;
    if !matches!(event.kind, EventKind::StreamEnd) {
        // `_compose_document`: DocumentStart, the node, DocumentEnd.
        let first = composer.next()?;
        document = Some(composer.compose_node(first)?);
        composer.next()?;
        event = composer.next()?;
    }
    if !matches!(event.kind, EventKind::StreamEnd) {
        let root = document.expect("a document was composed");
        return Err(marked(
            "ComposerError",
            composer.name,
            Some((
                "expected a single document in the stream",
                composer.nodes[root].start_mark,
            )),
            "but found another document",
            event.start_mark,
        ));
    }
    Ok(document)
}

struct Constructor<'n> {
    nodes: &'n [Node],
    name: &'n str,
    /// `constructed_objects`.
    constructed: HashMap<usize, Value>,
    /// `recursive_objects`.
    building: Vec<usize>,
}

impl Constructor<'_> {
    fn constructor_error(&self, problem: String, node: usize) -> String {
        format!(
            "ConstructorError: {problem}\n{}",
            mark(self.name, self.nodes[node].start_mark)
        )
    }

    /// `construct_object(node)`.
    fn construct_object(&mut self, id: usize) -> Result<Value, String> {
        if let Some(value) = self.constructed.get(&id) {
            return Ok(value.clone());
        }
        if self.building.contains(&id) {
            return Err(
                self.constructor_error("found unconstructable recursive node".to_owned(), id)
            );
        }
        self.building.push(id);
        let value = self.construct(id)?;
        self.building.pop();
        self.constructed.insert(id, value.clone());
        Ok(value)
    }

    fn construct(&mut self, id: usize) -> Result<Value, String> {
        let node = &self.nodes[id];
        let suffix = node.tag.strip_prefix(TAG_PREFIX);
        match suffix {
            Some("map") => self.map_constructor(id),
            Some("seq") => self.seq_constructor(id),
            Some("null" | "bool" | "int" | "float" | "timestamp" | "str") => {
                let NodeValue::Scalar(text) = &node.value else {
                    // `construct_scalar` (no `=` key in a schema).
                    return Err(self.constructor_error(
                        format!("expected a scalar node, but found {}", node.id()),
                        id,
                    ));
                };
                construct_scalar(Some(&node.tag), text, false).map_err(|e| match e {
                    LoadError::Yaml(m) | LoadError::Value(m) => m,
                })
            }
            // `bytes`, a `set` and lists of pairs: what they hold cannot fail here, and
            // only their hashability matters (as a key).
            Some("binary") => Ok(Value::Str(String::new())),
            Some("set") => Ok(Value::Set(Default::default())),
            Some("omap" | "pairs") => Ok(Value::List(Vec::new())),
            _ => Err(self.constructor_error(
                format!(
                    "could not determine a constructor for the tag {}",
                    py_repr_str(&node.tag)
                ),
                id,
            )),
        }
    }

    /// `DupCheckYamlLoader.map_constructor`.
    fn map_constructor(&mut self, id: usize) -> Result<Value, String> {
        let node = &self.nodes[id];
        let NodeValue::Mapping(pairs) = &node.value else {
            return Err(self.constructor_error(
                format!("expected a mapping node, but found {}", node.id()),
                id,
            ));
        };
        let mut seen: Vec<Value> = Vec::new();
        for &(key_node, value_node) in pairs {
            let key = self.construct_object(key_node)?;
            self.construct_object(value_node)?;
            // `key in mapping`: a list or dict key is unhashable.
            match &key {
                Value::List(_) => return Err("TypeError: unhashable type: 'list'".to_owned()),
                Value::Map(_) => return Err("TypeError: unhashable type: 'dict'".to_owned()),
                Value::Set(_) => return Err("TypeError: unhashable type: 'set'".to_owned()),
                _ => {}
            }
            if seen.iter().any(|k| k.py_eq(&key)) {
                return Err(format!("ValueError: Duplicate key: \"{}\"", py_str(&key)));
            }
            seen.push(key);
        }
        // The mapping's contents do not matter: only the first error is wanted.
        Ok(Value::Map(Default::default()))
    }

    /// `DupCheckYamlLoader.seq_constructor`.
    fn seq_constructor(&mut self, id: usize) -> Result<Value, String> {
        let node = &self.nodes[id];
        let NodeValue::Sequence(items) = &node.value else {
            return Err(self.constructor_error(
                format!("expected a sequence node, but found {}", node.id()),
                id,
            ));
        };
        if items.iter().any(|&item| self.nodes[item].is_empty()) {
            return Err(
                self.constructor_error("Empty list elements are not allowed".to_owned(), id)
            );
        }
        for &item in items {
            self.construct_object(item)?;
        }
        Ok(Value::List(Vec::new()))
    }
}

/// `str(key)`.
fn py_str(key: &Value) -> String {
    match key {
        Value::Str(s) => s.clone(),
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::Int(i) => i.to_string(),
        Value::BigInt(n) => n.to_string(),
        Value::Float(f) => py_float_repr(*f),
        Value::Temporal(t) => t.to_string(),
        other => format!("{other:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::check;

    // Expected strings: `yaml.load(StringIO(text), DupCheckYamlLoader)` with the stream
    // named `s.yaml` (PyYAML 6.0.3 with libyaml, linkml-runtime 1.12.1).
    #[test]
    fn libyaml_and_composer_errors() {
        assert_eq!(
            check("a: 1\nb: [x,\n", "s.yaml").unwrap(),
            "ParserError: while parsing a flow node\ndid not find expected node content\n  in \
             \"s.yaml\", line 3, column 1"
        );
        assert_eq!(
            check("a: \"\\x4\"\n", "s.yaml").unwrap(),
            "ScannerError: while parsing a quoted scalar\n  in \"s.yaml\", line 1, column 4\n\
             did not find expected hexdecimal number\n  in \"s.yaml\", line 1, column 7"
        );
        assert_eq!(
            check("a: &x 1\nb: &x 2\n", "s.yaml").unwrap(),
            "ComposerError: found duplicate anchor; first occurrence\n  in \"s.yaml\", line 1, \
             column 4\nsecond occurrence\n  in \"s.yaml\", line 2, column 4"
        );
        assert_eq!(
            check("a: *y\n", "s.yaml").unwrap(),
            "ComposerError: found undefined alias\n  in \"s.yaml\", line 1, column 4"
        );
        assert_eq!(
            check("a: 1\n--- \nb: 2\n", "s.yaml").unwrap(),
            "ComposerError: expected a single document in the stream\n  in \"s.yaml\", line 1, \
             column 1\nbut found another document\n  in \"s.yaml\", line 2, column 1"
        );
    }

    #[test]
    fn dup_check_loader_errors() {
        assert_eq!(
            check("a: 1\na: 2\n", "s.yaml").unwrap(),
            "ValueError: Duplicate key: \"a\""
        );
        assert_eq!(
            check("1: a\n1.0: b\n", "s.yaml").unwrap(),
            "ValueError: Duplicate key: \"1.0\""
        );
        assert_eq!(
            check("a: [x, '']\n", "s.yaml").unwrap(),
            "ConstructorError: Empty list elements are not allowed\n  in \"s.yaml\", line 1, \
             column 4"
        );
        assert_eq!(check("a: !!binary aGk=\n", "s.yaml"), None);
    }
}
