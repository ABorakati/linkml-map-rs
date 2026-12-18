//! `yaml.safe_load` / `yaml.safe_load_all`: [`super::scanner`] and [`super::parser`]
//! compose each document, and `SafeConstructor` (`yaml/constructor.py`) builds its value.
//!
//! Construction runs in two passes. The first replays `BaseConstructor.construct_document`
//! to raise the error Python raises first: a scalar is constructed when it is reached, but
//! a sequence or mapping (`construct_yaml_seq` / `construct_yaml_map` are generators) only
//! yields an empty container and finishes later, level by level, so a bad scalar nested
//! one level deeper is reported after a bad sibling. The second pass builds the
//! [`Value`], which cannot fail any more.
//!
//! What a Python value becomes is described in `linkml_map_io::yaml_load`.

use std::collections::HashSet;

use indexmap::IndexMap;

use super::constructor::{LoadError, construct_scalar};
use super::parser::{Composer, Document, NodeId, NodeValue, Parser};
use super::scanner::{RawYamlError, Reader, Scanner, YamlSource};
use crate::pyfmt::{py_float_repr, py_repr_str};
use crate::value::{PyObject, Value};

const TAG_PREFIX: &str = "tag:yaml.org,2002:";

/// A failure while loading, before it is rendered with the input's name.
enum Failure {
    Yaml(RawYamlError),
    /// A plain Python exception (`ValueError: ...`, `KeyError: ...`), already as
    /// `Type: message`.
    Value(String),
}

impl From<RawYamlError> for Failure {
    fn from(e: RawYamlError) -> Self {
        // The scanner's `chr()` overflow is a plain `ValueError`.
        match e {
            RawYamlError::Marked(m) if m.class == "ValueError" => {
                Failure::Value(format!("ValueError: {}", m.problem.unwrap_or_default()))
            }
            e => Failure::Yaml(e),
        }
    }
}

impl From<LoadError> for Failure {
    fn from(e: LoadError) -> Self {
        match e {
            LoadError::Yaml(m) | LoadError::Value(m) => Failure::Value(m),
        }
    }
}

type FResult<T> = Result<T, Failure>;

fn constructor_error(
    context: Option<&str>,
    context_mark: Option<super::scanner::Mark>,
    problem: String,
    problem_mark: super::scanner::Mark,
) -> Failure {
    Failure::Yaml(RawYamlError::marked(
        "yaml.constructor.ConstructorError",
        context,
        context_mark,
        problem,
        Some(problem_mark),
    ))
}

/// Run `f` over a composer reading `text`, and render a failure with the input's name.
fn with_composer<R>(
    text: &str,
    source: YamlSource<'_>,
    f: impl FnOnce(&mut Composer) -> FResult<R>,
) -> Result<R, LoadError> {
    let chars: Vec<char> = text.chars().collect();
    let render = |e: RawYamlError, chars: &[char]| {
        LoadError::Yaml(format!("{}: {}", e.class(), e.render(source, chars)))
    };
    let reader = match Reader::new(chars, source) {
        Ok(reader) => reader,
        Err(e) => {
            let chars: Vec<char> = text.chars().collect();
            return Err(render(e, &chars));
        }
    };
    let mut composer = Composer::new(Parser::new(Scanner::new(reader)));
    let result = f(&mut composer);
    result.map_err(|failure| match failure {
        Failure::Value(m) => LoadError::Value(m),
        Failure::Yaml(e) => {
            let chars = composer.parser.into_scanner().reader.into_text();
            render(e, &chars)
        }
    })
}

/// `yaml.safe_load`: the one document of `text`, `None` ([`Value::Null`]) when it has
/// none.
///
/// PyYAML composes the first document, then requires the end of the stream
/// (`ComposerError: expected a single document in the stream`, or whatever error the
/// next document raises first), and only then constructs the document.
///
/// # Errors
/// [`LoadError::Yaml`] (`Type: str(exc)`) for a `yaml.YAMLError`, [`LoadError::Value`] for
/// the plain Python exceptions the constructors raise.
pub fn safe_load(text: &str, source: YamlSource<'_>) -> Result<Value, LoadError> {
    with_composer(text, source, |composer| {
        match composer.get_single_node()? {
            Some(mut document) => construct_document(&mut document),
            None => Ok(Value::Null),
        }
    })
}

/// `list(yaml.safe_load_all(text))`: each document is composed and constructed before
/// the next one is read.
///
/// # Errors
/// As [`safe_load`], for the first document that fails.
pub fn safe_load_all(text: &str, source: YamlSource<'_>) -> Result<Vec<Value>, LoadError> {
    with_composer(text, source, |composer| {
        let mut documents = Vec::new();
        while composer.check_node()? {
            let mut document = composer.compose_document()?;
            documents.push(construct_document(&mut document)?);
        }
        Ok(documents)
    })
}

/// A constructed document as a graph of Python objects: one node per object, so that a
/// collection reached through several aliases (`*a`) is one node, as it is one object in
/// Python, and a mapping keeps the typed keys PyYAML gives it (`1`, `None`, a `date`).
///
/// [`safe_load`]'s [`Value`] copies an aliased collection at each use and turns keys
/// into text; callers that mutate the loaded dict in place, or validate its key types,
/// as upstream's spec normaliser and validator do, need the graph.
#[derive(Debug, Clone)]
pub struct Graph {
    /// The objects, indexed by [`GraphNode`] references; `root` is the document's.
    pub nodes: Vec<GraphNode>,
    /// The document's object; `None` for an empty stream (`safe_load` gives `None`).
    pub root: Option<usize>,
    /// Where each object's node starts, as `(line, column)` from 0 (`node.start_mark`),
    /// parallel to `nodes`.
    // gate:internal — read by the schema loader's `SchemaDefinition` checks.
    pub marks: Vec<(usize, usize)>,
}

/// One object of a [`Graph`].
#[derive(Debug, Clone)]
pub enum GraphNode {
    /// A scalar (`str`, `int`, `float`, `bool`, `None`, `date`, `datetime`).
    Scalar(Value),
    /// A `list`: the indices of its items.
    Seq(Vec<usize>),
    /// A `dict`: its `(key, value)` pairs in order, merge keys (`<<`) already flattened.
    /// A key may repeat; `dict` assignment keeps the first key and the last value.
    Map(Vec<(usize, usize)>),
    /// A `set` (`!!set`): its elements, the keys of the mapping node in order.
    Set(Vec<usize>),
    /// A `bytes` (`!!binary`): the decoded data.
    Bytes(Box<[u8]>),
}

/// `yaml.safe_load` as a [`Graph`]: the same document, errors and values as [`safe_load`].
///
/// # Errors
/// As [`safe_load`].
pub fn safe_load_graph(text: &str, source: YamlSource<'_>) -> Result<Graph, LoadError> {
    with_composer(text, source, |composer| {
        match composer.get_single_node()? {
            Some(mut document) => {
                // The first pass and the build raise what `safe_load` raises.
                construct_document(&mut document)?;
                let mut graph = Graph {
                    nodes: Vec::new(),
                    root: None,
                    marks: Vec::new(),
                };
                let mut index = std::collections::HashMap::new();
                let root = export(&document, document.root, &mut graph, &mut index)?;
                graph.root = Some(root);
                Ok(graph)
            }
            None => Ok(Graph {
                nodes: Vec::new(),
                root: None,
                marks: Vec::new(),
            }),
        }
    })
}

/// The graph node of document node `id`, exported once (an alias reuses it).
fn export(
    document: &Document,
    id: NodeId,
    graph: &mut Graph,
    index: &mut std::collections::HashMap<NodeId, usize>,
) -> FResult<usize> {
    if let Some(&at) = index.get(&id) {
        return Ok(at);
    }
    let node = &document.nodes[id];
    let at = graph.nodes.len();
    graph.nodes.push(GraphNode::Seq(Vec::new()));
    graph
        .marks
        .push((node.start_mark.line, node.start_mark.column));
    index.insert(id, at);
    let exported = match (constructor_for(&node.tag), &node.value) {
        (Constructor::Seq, NodeValue::Sequence(items)) => GraphNode::Seq(
            items
                .iter()
                .map(|&item| export(document, item, graph, index))
                .collect::<FResult<_>>()?,
        ),
        (Constructor::Map, NodeValue::Mapping(pairs)) => GraphNode::Map(
            pairs
                .iter()
                .map(|&(k, v)| {
                    Ok((
                        export(document, k, graph, index)?,
                        export(document, v, graph, index)?,
                    ))
                })
                .collect::<FResult<_>>()?,
        ),
        (Constructor::Set, NodeValue::Mapping(pairs)) => GraphNode::Set(
            pairs
                .iter()
                .map(|&(k, _)| export(document, k, graph, index))
                .collect::<FResult<_>>()?,
        ),
        (Constructor::Binary, _) => {
            let text = construct_scalar_text(document, id)?;
            GraphNode::Bytes(construct_binary(&text, node.start_mark)?.into_boxed_slice())
        }
        _ => {
            let text = construct_scalar_text(document, id)?;
            GraphNode::Scalar(construct_scalar(Some(&node.tag), &text, false)?)
        }
    };
    graph.nodes[at] = exported;
    Ok(at)
}

/// What `SafeConstructor` registers for a tag.
enum Constructor {
    /// `construct_yaml_null` / `_bool` / `_int` / `_float` / `_timestamp` / `_str`.
    Scalar,
    /// `construct_yaml_seq` (a generator).
    Seq,
    /// `construct_yaml_map` (a generator).
    Map,
    /// `construct_yaml_set` (a generator): the mapping's keys, as a [`Value::Set`].
    /// PARITY (divergence): a spec holds a `set` as a JSON array, so where a value is shown
    /// again (`value:` warnings, `--emit-spec`) it is not rendered as Python's `{'a'}` or
    /// written as `!!set`.
    Set,
    /// `construct_yaml_binary`: the base64-decoded scalar, as `bytes` ([`PyObject::bytes`]).
    Binary,
    /// A generator of an unhashable container that a [`Value`] cannot hold: `!!omap` and
    /// `!!pairs`.
    /// PARITY (divergence): they fail here with `construct_undefined`'s error, where
    /// PyYAML builds the value; they are only told apart so that one used as a mapping
    /// key fails as it does upstream (`found unhashable key`).
    Unsupported,
    /// `construct_undefined`.
    Undefined,
}

fn constructor_for(tag: &str) -> Constructor {
    match tag.strip_prefix(TAG_PREFIX) {
        Some("null" | "bool" | "int" | "float" | "timestamp" | "str") => Constructor::Scalar,
        Some("seq") => Constructor::Seq,
        Some("map") => Constructor::Map,
        Some("set") => Constructor::Set,
        Some("omap" | "pairs") => Constructor::Unsupported,
        Some("binary") => Constructor::Binary,
        _ => Constructor::Undefined,
    }
}

/// `construct_document`: first replay Python's construction order for its errors, then
/// build the value.
fn construct_document(document: &mut Document) -> FResult<Value> {
    let mut checker = Checker {
        document,
        constructed: HashSet::new(),
        generators: Vec::new(),
    };
    checker.construct_object(checker.document.root)?;
    while !checker.generators.is_empty() {
        for generator in std::mem::take(&mut checker.generators) {
            checker.resume_generator(generator)?;
        }
    }
    let mut building = HashSet::new();
    build(document, document.root, &mut building)
}

/// The first construction pass.
struct Checker<'d> {
    document: &'d mut Document,
    /// `constructed_objects`: nodes already constructed (an alias is constructed once).
    constructed: HashSet<NodeId>,
    /// `state_generators`: collections whose contents are still to be constructed.
    generators: Vec<NodeId>,
}

impl Checker<'_> {
    /// `construct_object(node)`: whether the result is hashable (only collections are not).
    fn construct_object(&mut self, id: NodeId) -> FResult<bool> {
        let node = &self.document.nodes[id];
        let hashable = !matches!(
            constructor_for(&node.tag),
            Constructor::Seq | Constructor::Map | Constructor::Set | Constructor::Unsupported
        );
        if !self.constructed.insert(id) {
            return Ok(hashable);
        }
        match constructor_for(&node.tag) {
            Constructor::Scalar => {
                let text = construct_scalar_text(self.document, id)?;
                let tag = self.document.nodes[id].tag.clone();
                construct_scalar(Some(&tag), &text, false)?;
            }
            Constructor::Seq | Constructor::Map | Constructor::Set | Constructor::Unsupported => {
                self.generators.push(id)
            }
            Constructor::Binary => {
                let text = construct_scalar_text(self.document, id)?;
                construct_binary(&text, node.start_mark)?;
            }
            Constructor::Undefined => return Err(undefined(node)),
        }
        Ok(hashable)
    }

    /// The rest of `construct_yaml_seq` / `construct_yaml_map` after its `yield`.
    fn resume_generator(&mut self, id: NodeId) -> FResult<()> {
        let node = &self.document.nodes[id];
        match constructor_for(&node.tag) {
            Constructor::Unsupported => return Err(undefined(node)),
            Constructor::Seq => {
                let NodeValue::Sequence(items) = &node.value else {
                    return Err(constructor_error(
                        None,
                        None,
                        format!("expected a sequence node, but found {}", node.id()),
                        node.start_mark,
                    ));
                };
                for item in items.clone() {
                    self.construct_object(item)?;
                }
            }
            _ => {
                if !matches!(node.value, NodeValue::Mapping(_)) {
                    return Err(constructor_error(
                        None,
                        None,
                        format!("expected a mapping node, but found {}", node.id()),
                        node.start_mark,
                    ));
                }
                flatten_mapping(self.document, id)?;
                let NodeValue::Mapping(pairs) = self.document.nodes[id].value.clone() else {
                    unreachable!("checked above")
                };
                for (key, value) in pairs {
                    if !self.construct_object(key)? {
                        let node = &self.document.nodes[id];
                        return Err(constructor_error(
                            Some("while constructing a mapping"),
                            Some(node.start_mark),
                            "found unhashable key".to_owned(),
                            self.document.nodes[key].start_mark,
                        ));
                    }
                    self.construct_object(value)?;
                }
            }
        }
        Ok(())
    }
}

/// `construct_undefined`.
fn undefined(node: &super::parser::Node) -> Failure {
    constructor_error(
        None,
        None,
        format!(
            "could not determine a constructor for the tag {}",
            py_repr_str(&node.tag)
        ),
        node.start_mark,
    )
}

/// `SafeConstructor.construct_scalar`: a scalar node's text, or the value of the `=` key
/// of a mapping node.
fn construct_scalar_text(document: &Document, id: NodeId) -> FResult<String> {
    let node = &document.nodes[id];
    match &node.value {
        NodeValue::Scalar(text) => Ok(text.clone()),
        NodeValue::Mapping(pairs) => {
            for &(key, value) in pairs {
                if document.nodes[key].tag == format!("{TAG_PREFIX}value") {
                    return construct_scalar_text(document, value);
                }
            }
            Err(constructor_error(
                None,
                None,
                format!("expected a scalar node, but found {}", node.id()),
                node.start_mark,
            ))
        }
        NodeValue::Sequence(_) => Err(constructor_error(
            None,
            None,
            format!("expected a scalar node, but found {}", node.id()),
            node.start_mark,
        )),
    }
}

/// `construct_yaml_binary`: `base64.decodebytes` of the scalar's text, or the
/// `ConstructorError` it raises.
fn construct_binary(text: &str, mark: super::scanner::Mark) -> FResult<Vec<u8>> {
    if !text.is_ascii() {
        // `text.encode('ascii')`: the first character that is not ASCII.
        let (position, c) = text
            .chars()
            .enumerate()
            .find(|(_, c)| !c.is_ascii())
            .expect("checked above");
        return Err(constructor_error(
            None,
            None,
            format!(
                "failed to convert base64 data into ascii: 'ascii' codec can't encode character {} in position {position}: ordinal not in range(128)",
                py_char_repr(c)
            ),
            mark,
        ));
    }
    a2b_base64(text.as_bytes()).map_err(|message| {
        constructor_error(
            None,
            None,
            format!("failed to decode base64 data: {message}"),
            mark,
        )
    })
}

/// `repr(c)` of one character.
fn py_char_repr(c: char) -> String {
    let code = u32::from(c);
    if code < 0x100 {
        format!("'\\x{code:02x}'")
    } else if code < 0x1_0000 {
        format!("'\\u{code:04x}'")
    } else {
        format!("'\\U{code:08x}'")
    }
}

/// `binascii.a2b_base64` in its default, non-strict mode: characters outside the alphabet
/// are skipped, and a `=` ends the data once it completes a quad.
///
/// PARITY: the messages are the ones `binascii` raises (`base64.decodebytes` passes them
/// on unchanged).
fn a2b_base64(text: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let mut quad_pos = 0_usize;
    let mut pads = 0_usize;
    let mut leftchar = 0_u32;
    let mut leftbits = 0_u32;
    let mut data_chars = 0_usize;
    for &c in text {
        if c > 0x7f || c == b'\r' || c == b'\n' || c == b' ' {
            continue;
        }
        if c == b'=' {
            if quad_pos >= 2 {
                pads += 1;
                if quad_pos + pads >= 4 {
                    quad_pos = 0;
                    break;
                }
            }
            continue;
        }
        let Some(value) = base64_value(c) else {
            continue;
        };
        data_chars += 1;
        quad_pos = (quad_pos + 1) & 3;
        leftchar = (leftchar << 6) | u32::from(value);
        leftbits += 6;
        if leftbits >= 8 {
            leftbits -= 8;
            // The low eight bits of `leftchar` after the shift; the truncation is the point.
            #[allow(clippy::cast_possible_truncation)]
            out.push((leftchar >> leftbits) as u8);
        }
    }
    match quad_pos {
        0 => Ok(out),
        1 => Err(format!(
            "Invalid base64-encoded string: number of data characters ({data_chars}) cannot be 1 more than a multiple of 4"
        )),
        _ => Err("Incorrect padding".to_owned()),
    }
}

/// The value of a base64 alphabet character.
fn base64_value(c: u8) -> Option<u8> {
    Some(match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => return None,
    })
}

/// `SafeConstructor.flatten_mapping`: replace the `<<` merge keys of a mapping node by the
/// pairs they merge (the node is changed in place, as in Python).
fn flatten_mapping(document: &mut Document, id: NodeId) -> FResult<()> {
    let NodeValue::Mapping(pairs) = document.nodes[id].value.clone() else {
        return Ok(());
    };
    let start_mark = document.nodes[id].start_mark;
    let mut merge = Vec::new();
    let mut own = Vec::with_capacity(pairs.len());
    for (key, value) in pairs {
        let key_tag = document.nodes[key].tag.clone();
        if key_tag == format!("{TAG_PREFIX}merge") {
            match document.nodes[value].value.clone() {
                NodeValue::Mapping(_) => {
                    flatten_mapping(document, value)?;
                    if let NodeValue::Mapping(merged) = &document.nodes[value].value {
                        merge.extend(merged.iter().copied());
                    }
                }
                NodeValue::Sequence(subnodes) => {
                    let mut submerge = Vec::new();
                    for subnode in subnodes {
                        if !matches!(document.nodes[subnode].value, NodeValue::Mapping(_)) {
                            let sub = &document.nodes[subnode];
                            return Err(constructor_error(
                                Some("while constructing a mapping"),
                                Some(start_mark),
                                format!("expected a mapping for merging, but found {}", sub.id()),
                                sub.start_mark,
                            ));
                        }
                        flatten_mapping(document, subnode)?;
                        if let NodeValue::Mapping(merged) = &document.nodes[subnode].value {
                            submerge.push(merged.clone());
                        }
                    }
                    for value in submerge.into_iter().rev() {
                        merge.extend(value);
                    }
                }
                NodeValue::Scalar(_) => {
                    let node = &document.nodes[value];
                    return Err(constructor_error(
                        Some("while constructing a mapping"),
                        Some(start_mark),
                        format!(
                            "expected a mapping or list of mappings for merging, but found {}",
                            node.id()
                        ),
                        node.start_mark,
                    ));
                }
            }
        } else {
            if key_tag == format!("{TAG_PREFIX}value") {
                document.nodes[key].tag = format!("{TAG_PREFIX}str");
            }
            own.push((key, value));
        }
    }
    merge.extend(own);
    document.nodes[id].value = NodeValue::Mapping(merge);
    Ok(())
}

/// The second pass: the node's value. `building` holds the collections on the path from
/// the root, which a recursive alias would revisit.
fn build(document: &Document, id: NodeId, building: &mut HashSet<NodeId>) -> FResult<Value> {
    let node = &document.nodes[id];
    match constructor_for(&node.tag) {
        Constructor::Scalar => {
            let text = construct_scalar_text(document, id)?;
            Ok(construct_scalar(Some(&node.tag), &text, false)?)
        }
        Constructor::Seq | Constructor::Map => {
            if !building.insert(id) {
                // PARITY (divergence): PyYAML builds a self-referencing container, which a
                // `Value` tree cannot hold.
                return Err(constructor_error(
                    None,
                    None,
                    "found unconstructable recursive node".to_owned(),
                    node.start_mark,
                ));
            }
            let value = match &node.value {
                NodeValue::Sequence(items) => Value::List(
                    items
                        .iter()
                        .map(|&item| build(document, item, building))
                        .collect::<FResult<_>>()?,
                ),
                NodeValue::Mapping(pairs) => {
                    let mut map = IndexMap::with_capacity(pairs.len());
                    for &(key, value) in pairs {
                        let key = key_text(&build(document, key, building)?);
                        map.insert(key, build(document, value, building)?);
                    }
                    Value::Map(map)
                }
                NodeValue::Scalar(_) => unreachable!("the first pass rejects it"),
            };
            building.remove(&id);
            Ok(value)
        }
        Constructor::Set => {
            let NodeValue::Mapping(pairs) = &node.value else {
                unreachable!("the first pass rejects it")
            };
            // `construct_yaml_set`: `data.update(mapping)`, so the keys are the elements and
            // a key equal to an earlier one (`1` and `1.0`) adds nothing.
            let items = pairs
                .iter()
                .map(|&(key, _)| build(document, key, building))
                .collect::<FResult<Vec<_>>>()?;
            let set = crate::pyset::PySet::from_items(items)
                .map_err(|m| constructor_error(None, None, m, node.start_mark))?;
            Ok(Value::Set(Box::new(set)))
        }
        Constructor::Binary => {
            let text = construct_scalar_text(document, id)?;
            Ok(Value::Opaque(PyObject::bytes(&construct_binary(
                &text,
                node.start_mark,
            )?)))
        }
        Constructor::Undefined | Constructor::Unsupported => {
            unreachable!("the first pass rejects it")
        }
    }
}

/// A (hashable) mapping key as the text a JSON/YAML writer prints for it.
///
/// PARITY: upstream keeps the key's type, so PyYAML writes `1: a` where this port writes
/// `'1': a`; `simplejson` converts the key to text just as here.
fn key_text(value: &Value) -> String {
    match value {
        Value::Str(s) => s.clone(),
        Value::Null => "null".to_owned(),
        Value::Bool(b) => b.to_string(),
        Value::Int(i) => i.to_string(),
        Value::BigInt(n) => n.to_string(),
        Value::Float(f) if f.is_nan() => "NaN".to_owned(),
        Value::Float(f) if f.is_infinite() => {
            if *f > 0.0 { "Infinity" } else { "-Infinity" }.to_owned()
        }
        Value::Float(f) => py_float_repr(*f),
        Value::Temporal(t) => t.to_string(),
        other => format!("{other:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `f"{type(e).__name__}: {e}"` of what `yaml.safe_load` raises.
    fn error(text: &str, source: YamlSource<'_>) -> String {
        match safe_load(text, source) {
            Err(LoadError::Yaml(m) | LoadError::Value(m)) => m,
            Ok(v) => panic!("{text:?} loaded as {v:?}"),
        }
    }

    // Every expected string below is PyYAML 6.0.3's (`yaml.safe_load` of a `str`, or of a
    // `StringIO` with a `name`, which reads like an open file).

    #[test]
    fn a_second_document_names_the_file_without_snippets() {
        assert_eq!(
            error("a: 1\n---\nb: 2\n", YamlSource::Stream("data/P.yaml")),
            "yaml.composer.ComposerError: expected a single document in the stream\n  in \"data/P.yaml\", \
             line 1, column 1\nbut found another document\n  in \"data/P.yaml\", line 2, column 1"
        );
    }

    #[test]
    fn a_str_input_shows_snippets_cut_to_75_characters() {
        assert_eq!(
            error("k: [1, 2\n", YamlSource::Str),
            "yaml.parser.ParserError: while parsing a flow sequence\n  in \"<unicode string>\", line 1, \
             column 4:\n    k: [1, 2\n       ^\nexpected ',' or ']', but got '<stream end>'\n  \
             in \"<unicode string>\", line 2, column 1:\n    \n    ^"
        );
        let long = format!("k: {}: y\n", "x".repeat(60));
        assert_eq!(
            error(&long, YamlSource::Str),
            format!(
                "yaml.scanner.ScannerError: mapping values are not allowed here\n  in \"<unicode string>\", \
                 line 1, column 64:\n     ... {}: y\n{}^",
                "x".repeat(32),
                " ".repeat(41)
            )
        );
    }

    /// `construct_yaml_set` (`yaml/constructor.py`): the mapping's keys become the elements
    /// of a `set`, their values (`null`) are dropped, and `1`, `1.0` and `True` are one element.
    #[test]
    fn a_set_loads_as_a_python_set_of_its_keys() {
        let Value::Map(map) = safe_load(
            "a: !!set {x: null, x: null, 1: null, 1.0: null, true: null}\n",
            YamlSource::Str,
        )
        .unwrap() else {
            panic!("a mapping")
        };
        let Value::Set(set) = &map["a"] else {
            panic!("{:?}", map["a"])
        };
        assert_eq!(set.len(), 2);
        assert!(set.contains(&Value::Str("x".to_owned())).unwrap());
        assert!(set.contains(&Value::Int(1)).unwrap());
    }

    #[test]
    fn a_set_needs_a_mapping_and_is_unhashable() {
        assert_eq!(
            error("a: !!set [x, y]\n", YamlSource::Str),
            "yaml.constructor.ConstructorError: expected a mapping node, but found sequence\n  in \"<unicode string>\", \
             line 1, column 4:\n    a: !!set [x, y]\n       ^"
        );
        assert_eq!(
            error("? !!set {a: null}\n: 1\n", YamlSource::Str),
            "yaml.constructor.ConstructorError: while constructing a mapping\n  in \"<unicode string>\", line 1, \
             column 1:\n    ? !!set {a: null}\n    ^\nfound unhashable key\n  in \"<unicode string>\", \
             line 1, column 3:\n    ? !!set {a: null}\n      ^"
        );
    }

    /// `construct_yaml_map` is a generator: a mapping's contents are constructed after
    /// its siblings, so the deeper bad scalar is not the one reported.
    #[test]
    fn construction_errors_come_level_by_level() {
        assert_eq!(
            error("a: {b: !!int x}\nc: !!int y\n", YamlSource::Str),
            "ValueError: invalid literal for int() with base 10: 'y'"
        );
        assert_eq!(
            error("a: !!int x\nb: [!!int y]\n", YamlSource::Str),
            "ValueError: invalid literal for int() with base 10: 'x'"
        );
    }

    #[test]
    fn constructor_errors_carry_the_node_marks() {
        assert_eq!(
            error("m: {<<: [{a: 1}, 2]}\n", YamlSource::Str),
            "yaml.constructor.ConstructorError: while constructing a mapping\n  in \"<unicode string>\", line \
             1, column 4:\n    m: {<<: [{a: 1}, 2]}\n       ^\nexpected a mapping for merging, \
             but found scalar\n  in \"<unicode string>\", line 1, column 18:\n    m: {<<: [{a: \
             1}, 2]}\n                     ^"
        );
        assert_eq!(
            error("? [a]\n: b\n", YamlSource::Str),
            "yaml.constructor.ConstructorError: while constructing a mapping\n  in \"<unicode string>\", line \
             1, column 1:\n    ? [a]\n    ^\nfound unhashable key\n  in \"<unicode string>\", \
             line 1, column 3:\n    ? [a]\n      ^"
        );
        assert_eq!(
            error("a: !!map [x]\n", YamlSource::Str),
            "yaml.constructor.ConstructorError: expected a mapping node, but found sequence\n  in \"<unicode \
             string>\", line 1, column 4:\n    a: !!map [x]\n       ^"
        );
        // `construct_scalar` takes the `=` key of a mapping.
        assert_eq!(
            safe_load("a: !!int {=: 5}\n", YamlSource::Str).unwrap(),
            safe_load("a: 5\n", YamlSource::Str).unwrap()
        );
    }

    /// A file is read 4096 characters at a time (8192 the first time), each read checked
    /// when the scanner first needs it: an earlier syntax error wins over a later
    /// unprintable character, which a `str` reports first.
    #[test]
    fn a_file_reports_an_unprintable_character_when_its_read_is_reached() {
        let text = format!("k: v\n{}x: \u{1}\n", "k: v\n".repeat(1999));
        assert_eq!(
            error(&text, YamlSource::Stream("big.yaml")),
            "yaml.reader.ReaderError: unacceptable character #x0001: special characters are not allowed\n  \
             in \"big.yaml\", position 10003"
        );
        let early = format!("k: [\n{text}");
        assert_eq!(
            error(&early, YamlSource::Stream("big.yaml")),
            "yaml.parser.ParserError: while parsing a flow sequence\n  in \"big.yaml\", line 1, column 4\n\
             expected ',' or ']', but got ':'\n  in \"big.yaml\", line 3, column 2"
        );
        assert!(error(&early, YamlSource::Str).starts_with("yaml.reader.ReaderError: "));
    }

    #[test]
    fn scanner_errors_quote_the_character_with_repr() {
        assert_eq!(
            error("a: '\\x'\nb: \"\\q\"\n", YamlSource::Str),
            "yaml.scanner.ScannerError: while scanning a double-quoted scalar\n  in \"<unicode string>\", \
             line 2, column 4:\n    b: \"\\q\"\n       ^\nfound unknown escape character 'q'\n  \
             in \"<unicode string>\", line 2, column 6:\n    b: \"\\q\"\n         ^"
        );
        assert_eq!(
            error("!<%ff> a\n", YamlSource::Str),
            "yaml.scanner.ScannerError: while scanning a tag\n  in \"<unicode string>\", line 1, column 1:\n    \
             !<%ff> a\n    ^\n'utf-8' codec can't decode byte 0xff in position 0: invalid \
             start byte\n  in \"<unicode string>\", line 1, column 3:\n    !<%ff> a\n      ^"
        );
        assert_eq!(
            error("%YAML 2.0\n--- a\n", YamlSource::Str),
            "yaml.parser.ParserError: found incompatible YAML document (version 1.* is required)\n  in \
             \"<unicode string>\", line 1, column 1:\n    %YAML 2.0\n    ^"
        );
    }

    /// `base64.decodebytes` of each text, as CPython 3.12 gives it (the messages are
    /// `binascii`'s).
    #[test]
    fn binary_decodes_as_base64_decodebytes_does() {
        let decode = |text: &str| a2b_base64(text.as_bytes());
        assert_eq!(decode("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(decode("aA==").unwrap(), b"h");
        assert_eq!(decode("aG Vs\nbG8=").unwrap(), b"hello");
        assert_eq!(decode("aGVsbG8=AAAA").unwrap(), b"hello");
        assert_eq!(decode("").unwrap(), b"");
        assert_eq!(decode("aGVsbG8").unwrap_err(), "Incorrect padding");
        assert_eq!(
            decode("aGVsb").unwrap_err(),
            "Invalid base64-encoded string: number of data characters (5) cannot be 1 more than a multiple of 4"
        );
    }

    #[test]
    fn binary_is_bytes_and_its_errors_are_constructor_errors() {
        let graph = safe_load_graph("x: !!binary aGk=", YamlSource::Str).unwrap();
        assert!(
            graph
                .nodes
                .iter()
                .any(|n| matches!(n, GraphNode::Bytes(data) if &**data == b"hi"))
        );
        let Value::Map(map) = safe_load("x: !!binary aGk=", YamlSource::Str).unwrap() else {
            panic!("a mapping")
        };
        match &map["x"] {
            Value::Opaque(object) => assert_eq!(object.as_bytes(), Some(&b"hi"[..])),
            other => panic!("bytes expected, got {other:?}"),
        }
        assert_eq!(
            error("x: !!binary aGVsbG8", YamlSource::Stream("spec.yaml")),
            "yaml.constructor.ConstructorError: failed to decode base64 data: Incorrect padding\n  \
             in \"spec.yaml\", line 1, column 4"
        );
    }
}
