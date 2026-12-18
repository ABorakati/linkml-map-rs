//! PyYAML's pure-Python parser and composer (`yaml/parser.py`, `yaml/composer.py`,
//! PyYAML 6.0.3), ported line for line on top of [`super::scanner`].
//!
//! The parser's states are an enum instead of bound methods; the composer builds the
//! document's node graph in an arena, so an alias is the index of the node its anchor
//! named (a recursive alias points at a node still being composed, as in Python).

use std::collections::HashMap;

use super::scanner::{Directive, Mark, RawYamlError, Scanner, T, Token, TokenKind, YResult};
use crate::pyfmt::py_repr_str;

fn parser_error(
    context: Option<&str>,
    context_mark: Option<Mark>,
    problem: String,
    problem_mark: Mark,
) -> RawYamlError {
    RawYamlError::marked(
        "yaml.parser.ParserError",
        context,
        context_mark,
        problem,
        Some(problem_mark),
    )
}

/// `events.py`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EventKind {
    StreamStart,
    StreamEnd,
    DocumentStart,
    DocumentEnd,
    Alias(String),
    Scalar {
        anchor: Option<String>,
        tag: Option<String>,
        /// `implicit[0]`: the implicit resolvers apply.
        plain_implicit: bool,
        value: String,
    },
    SequenceStart {
        anchor: Option<String>,
        tag: Option<String>,
    },
    SequenceEnd,
    MappingStart {
        anchor: Option<String>,
        tag: Option<String>,
    },
    MappingEnd,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Event {
    pub(crate) kind: EventKind,
    pub(crate) start_mark: Mark,
}

impl EventKind {
    fn anchor(&self) -> Option<&str> {
        match self {
            EventKind::Scalar { anchor, .. }
            | EventKind::SequenceStart { anchor, .. }
            | EventKind::MappingStart { anchor, .. } => anchor.as_deref(),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    StreamStart,
    ImplicitDocumentStart,
    DocumentStart,
    DocumentEnd,
    DocumentContent,
    BlockNode,
    BlockSequenceFirstEntry,
    BlockSequenceEntry,
    IndentlessSequenceEntry,
    BlockMappingFirstKey,
    BlockMappingKey,
    BlockMappingValue,
    FlowSequenceFirstEntry,
    FlowSequenceEntry,
    FlowSequenceEntryMappingKey,
    FlowSequenceEntryMappingValue,
    FlowSequenceEntryMappingEnd,
    FlowMappingFirstKey,
    FlowMappingKey,
    FlowMappingValue,
    FlowMappingEmptyValue,
}

const DEFAULT_TAGS: [(&str, &str); 2] = [("!", "!"), ("!!", "tag:yaml.org,2002:")];

/// `yaml.parser.Parser`.
pub(crate) struct Parser {
    scanner: Scanner,
    current_event: Option<Event>,
    tag_handles: Vec<(String, String)>,
    states: Vec<State>,
    marks: Vec<Mark>,
    state: Option<State>,
}

impl Parser {
    pub(crate) fn new(scanner: Scanner) -> Self {
        Parser {
            scanner,
            current_event: None,
            tag_handles: Vec::new(),
            states: Vec::new(),
            marks: Vec::new(),
            state: Some(State::StreamStart),
        }
    }

    pub(crate) fn into_scanner(self) -> Scanner {
        self.scanner
    }

    fn fill_event(&mut self) -> YResult<()> {
        if self.current_event.is_none()
            && let Some(state) = self.state
        {
            self.current_event = Some(self.run(state)?);
        }
        Ok(())
    }

    pub(crate) fn check_event(&mut self, pred: impl Fn(&EventKind) -> bool) -> YResult<bool> {
        self.fill_event()?;
        Ok(self.current_event.as_ref().is_some_and(|e| pred(&e.kind)))
    }

    pub(crate) fn peek_event(&mut self) -> YResult<Option<&Event>> {
        self.fill_event()?;
        Ok(self.current_event.as_ref())
    }

    pub(crate) fn get_event(&mut self) -> YResult<Option<Event>> {
        self.fill_event()?;
        Ok(self.current_event.take())
    }

    fn pop_state(&mut self) -> State {
        self.states.pop().expect("parser state stack underflow")
    }

    fn check_token(&mut self, choices: &[T]) -> YResult<bool> {
        self.scanner.check_token(choices)
    }

    fn peek_token(&mut self) -> YResult<Token> {
        self.scanner.peek_token().cloned()
    }

    fn get_token(&mut self) -> YResult<Token> {
        self.scanner.get_token()
    }

    fn run(&mut self, state: State) -> YResult<Event> {
        match state {
            State::StreamStart => self.parse_stream_start(),
            State::ImplicitDocumentStart => self.parse_implicit_document_start(),
            State::DocumentStart => self.parse_document_start(),
            State::DocumentEnd => self.parse_document_end(),
            State::DocumentContent => self.parse_document_content(),
            State::BlockNode => self.parse_node(true, false),
            State::BlockSequenceFirstEntry => {
                let token = self.get_token()?;
                self.marks.push(token.start_mark);
                self.parse_block_sequence_entry()
            }
            State::BlockSequenceEntry => self.parse_block_sequence_entry(),
            State::IndentlessSequenceEntry => self.parse_indentless_sequence_entry(),
            State::BlockMappingFirstKey => {
                let token = self.get_token()?;
                self.marks.push(token.start_mark);
                self.parse_block_mapping_key()
            }
            State::BlockMappingKey => self.parse_block_mapping_key(),
            State::BlockMappingValue => self.parse_block_mapping_value(),
            State::FlowSequenceFirstEntry => {
                let token = self.get_token()?;
                self.marks.push(token.start_mark);
                self.parse_flow_sequence_entry(true)
            }
            State::FlowSequenceEntry => self.parse_flow_sequence_entry(false),
            State::FlowSequenceEntryMappingKey => self.parse_flow_sequence_entry_mapping_key(),
            State::FlowSequenceEntryMappingValue => self.parse_flow_sequence_entry_mapping_value(),
            State::FlowSequenceEntryMappingEnd => {
                self.state = Some(State::FlowSequenceEntry);
                let token = self.peek_token()?;
                Ok(event(EventKind::MappingEnd, token.start_mark))
            }
            State::FlowMappingFirstKey => {
                let token = self.get_token()?;
                self.marks.push(token.start_mark);
                self.parse_flow_mapping_key(true)
            }
            State::FlowMappingKey => self.parse_flow_mapping_key(false),
            State::FlowMappingValue => self.parse_flow_mapping_value(),
            State::FlowMappingEmptyValue => {
                self.state = Some(State::FlowMappingKey);
                let mark = self.peek_token()?.start_mark;
                Ok(process_empty_scalar(mark))
            }
        }
    }

    fn parse_stream_start(&mut self) -> YResult<Event> {
        let token = self.get_token()?;
        self.state = Some(State::ImplicitDocumentStart);
        Ok(event(EventKind::StreamStart, token.start_mark))
    }

    fn parse_implicit_document_start(&mut self) -> YResult<Event> {
        if !self.check_token(&[T::Directive, T::DocumentStart, T::StreamEnd])? {
            self.tag_handles = default_tags();
            let token = self.peek_token()?;
            self.states.push(State::DocumentEnd);
            self.state = Some(State::BlockNode);
            Ok(event(EventKind::DocumentStart, token.start_mark))
        } else {
            self.parse_document_start()
        }
    }

    fn parse_document_start(&mut self) -> YResult<Event> {
        while self.check_token(&[T::DocumentEnd])? {
            self.get_token()?;
        }
        if !self.check_token(&[T::StreamEnd])? {
            let token = self.peek_token()?;
            let start_mark = token.start_mark;
            self.process_directives()?;
            if !self.check_token(&[T::DocumentStart])? {
                let token = self.peek_token()?;
                return Err(parser_error(
                    None,
                    None,
                    format!(
                        "expected '<document start>', but found {}",
                        py_repr_str(token.id())
                    ),
                    token.start_mark,
                ));
            }
            self.get_token()?;
            self.states.push(State::DocumentEnd);
            self.state = Some(State::DocumentContent);
            Ok(event(EventKind::DocumentStart, start_mark))
        } else {
            let token = self.get_token()?;
            self.state = None;
            Ok(event(EventKind::StreamEnd, token.start_mark))
        }
    }

    fn parse_document_end(&mut self) -> YResult<Event> {
        let token = self.peek_token()?;
        let start_mark = token.start_mark;
        if self.check_token(&[T::DocumentEnd])? {
            self.get_token()?;
        }
        self.state = Some(State::DocumentStart);
        Ok(event(EventKind::DocumentEnd, start_mark))
    }

    fn parse_document_content(&mut self) -> YResult<Event> {
        if self.check_token(&[T::Directive, T::DocumentStart, T::DocumentEnd, T::StreamEnd])? {
            let mark = self.peek_token()?.start_mark;
            self.state = Some(self.pop_state());
            Ok(process_empty_scalar(mark))
        } else {
            self.parse_node(true, false)
        }
    }

    fn process_directives(&mut self) -> YResult<()> {
        let mut yaml_version: Option<(u64, u64)> = None;
        self.tag_handles = Vec::new();
        while self.check_token(&[T::Directive])? {
            let token = self.get_token()?;
            match token.directive {
                Some(Directive::Yaml(major, minor)) => {
                    if yaml_version.is_some() {
                        return Err(parser_error(
                            None,
                            None,
                            "found duplicate YAML directive".to_owned(),
                            token.start_mark,
                        ));
                    }
                    if major != 1 {
                        return Err(parser_error(
                            None,
                            None,
                            "found incompatible YAML document (version 1.* is required)".to_owned(),
                            token.start_mark,
                        ));
                    }
                    yaml_version = Some((major, minor));
                }
                Some(Directive::Tag(handle, prefix)) => {
                    if self.tag_handles.iter().any(|(h, _)| *h == handle) {
                        return Err(parser_error(
                            None,
                            None,
                            format!("duplicate tag handle {}", py_repr_str(&handle)),
                            token.start_mark,
                        ));
                    }
                    self.tag_handles.push((handle, prefix));
                }
                _ => {}
            }
        }
        for (key, value) in DEFAULT_TAGS {
            if !self.tag_handles.iter().any(|(h, _)| h == key) {
                self.tag_handles.push((key.to_owned(), value.to_owned()));
            }
        }
        Ok(())
    }

    fn parse_node(&mut self, block: bool, indentless_sequence: bool) -> YResult<Event> {
        if self.check_token(&[T::Alias])? {
            let token = self.get_token()?;
            let TokenKind::Alias(name) = token.kind else {
                unreachable!("checked above")
            };
            self.state = Some(self.pop_state());
            return Ok(event(EventKind::Alias(name), token.start_mark));
        }
        let mut anchor = None;
        let mut tag: Option<(Option<String>, String)> = None;
        let mut start_mark = None;
        let mut tag_mark = None;
        if self.check_token(&[T::Anchor])? {
            let token = self.get_token()?;
            start_mark = Some(token.start_mark);
            if let TokenKind::Anchor(name) = token.kind {
                anchor = Some(name);
            }
            if self.check_token(&[T::Tag])? {
                let token = self.get_token()?;
                tag_mark = Some(token.start_mark);
                if let TokenKind::Tag(handle, suffix) = token.kind {
                    tag = Some((handle, suffix));
                }
            }
        } else if self.check_token(&[T::Tag])? {
            let token = self.get_token()?;
            start_mark = Some(token.start_mark);
            tag_mark = Some(token.start_mark);
            if let TokenKind::Tag(handle, suffix) = token.kind {
                tag = Some((handle, suffix));
            }
            if self.check_token(&[T::Anchor])? {
                let token = self.get_token()?;
                if let TokenKind::Anchor(name) = token.kind {
                    anchor = Some(name);
                }
            }
        }
        let tag: Option<String> = match tag {
            Some((Some(handle), suffix)) => {
                match self.tag_handles.iter().find(|(h, _)| *h == handle) {
                    Some((_, prefix)) => Some(format!("{prefix}{suffix}")),
                    None => {
                        return Err(parser_error(
                            Some("while parsing a node"),
                            start_mark,
                            format!("found undefined tag handle {}", py_repr_str(&handle)),
                            tag_mark.unwrap_or_else(|| start_mark.expect("a tag has a mark")),
                        ));
                    }
                }
            }
            Some((None, suffix)) => Some(suffix),
            None => None,
        };
        let start_mark = match start_mark {
            Some(mark) => mark,
            None => self.peek_token()?.start_mark,
        };
        if indentless_sequence && self.check_token(&[T::BlockEntry])? {
            self.state = Some(State::IndentlessSequenceEntry);
            return Ok(event(EventKind::SequenceStart { anchor, tag }, start_mark));
        }
        if self.check_token(&[T::Scalar])? {
            let token = self.get_token()?;
            let TokenKind::Scalar { value, plain, .. } = token.kind else {
                unreachable!("checked above")
            };
            let plain_implicit = (plain && tag.is_none()) || tag.as_deref() == Some("!");
            self.state = Some(self.pop_state());
            return Ok(event(
                EventKind::Scalar {
                    anchor,
                    tag,
                    plain_implicit,
                    value,
                },
                start_mark,
            ));
        }
        if self.check_token(&[T::FlowSequenceStart])? {
            self.state = Some(State::FlowSequenceFirstEntry);
            return Ok(event(EventKind::SequenceStart { anchor, tag }, start_mark));
        }
        if self.check_token(&[T::FlowMappingStart])? {
            self.state = Some(State::FlowMappingFirstKey);
            return Ok(event(EventKind::MappingStart { anchor, tag }, start_mark));
        }
        if block && self.check_token(&[T::BlockSequenceStart])? {
            self.state = Some(State::BlockSequenceFirstEntry);
            return Ok(event(EventKind::SequenceStart { anchor, tag }, start_mark));
        }
        if block && self.check_token(&[T::BlockMappingStart])? {
            self.state = Some(State::BlockMappingFirstKey);
            return Ok(event(EventKind::MappingStart { anchor, tag }, start_mark));
        }
        if anchor.is_some() || tag.is_some() {
            // `ScalarEvent(anchor, tag, (implicit, False), '')`, `implicit` being
            // `tag is None or tag == '!'`.
            let plain_implicit = tag.is_none() || tag.as_deref() == Some("!");
            self.state = Some(self.pop_state());
            return Ok(event(
                EventKind::Scalar {
                    anchor,
                    tag,
                    plain_implicit,
                    value: String::new(),
                },
                start_mark,
            ));
        }
        let node = if block { "block" } else { "flow" };
        let token = self.peek_token()?;
        Err(parser_error(
            Some(&format!("while parsing a {node} node")),
            Some(start_mark),
            format!(
                "expected the node content, but found {}",
                py_repr_str(token.id())
            ),
            token.start_mark,
        ))
    }

    fn parse_block_sequence_entry(&mut self) -> YResult<Event> {
        if self.check_token(&[T::BlockEntry])? {
            let token = self.get_token()?;
            if !self.check_token(&[T::BlockEntry, T::BlockEnd])? {
                self.states.push(State::BlockSequenceEntry);
                return self.parse_node(true, false);
            }
            self.state = Some(State::BlockSequenceEntry);
            return Ok(process_empty_scalar(token.end_mark));
        }
        if !self.check_token(&[T::BlockEnd])? {
            let token = self.peek_token()?;
            return Err(parser_error(
                Some("while parsing a block collection"),
                self.marks.last().copied(),
                format!(
                    "expected <block end>, but found {}",
                    py_repr_str(token.id())
                ),
                token.start_mark,
            ));
        }
        let token = self.get_token()?;
        self.state = Some(self.pop_state());
        self.marks.pop();
        Ok(event(EventKind::SequenceEnd, token.start_mark))
    }

    fn parse_indentless_sequence_entry(&mut self) -> YResult<Event> {
        if self.check_token(&[T::BlockEntry])? {
            let token = self.get_token()?;
            if !self.check_token(&[T::BlockEntry, T::Key, T::Value, T::BlockEnd])? {
                self.states.push(State::IndentlessSequenceEntry);
                return self.parse_node(true, false);
            }
            self.state = Some(State::IndentlessSequenceEntry);
            return Ok(process_empty_scalar(token.end_mark));
        }
        let token = self.peek_token()?;
        self.state = Some(self.pop_state());
        Ok(event(EventKind::SequenceEnd, token.start_mark))
    }

    fn parse_block_mapping_key(&mut self) -> YResult<Event> {
        if self.check_token(&[T::Key])? {
            let token = self.get_token()?;
            if !self.check_token(&[T::Key, T::Value, T::BlockEnd])? {
                self.states.push(State::BlockMappingValue);
                return self.parse_node(true, true);
            }
            self.state = Some(State::BlockMappingValue);
            return Ok(process_empty_scalar(token.end_mark));
        }
        if !self.check_token(&[T::BlockEnd])? {
            let token = self.peek_token()?;
            return Err(parser_error(
                Some("while parsing a block mapping"),
                self.marks.last().copied(),
                format!(
                    "expected <block end>, but found {}",
                    py_repr_str(token.id())
                ),
                token.start_mark,
            ));
        }
        let token = self.get_token()?;
        self.state = Some(self.pop_state());
        self.marks.pop();
        Ok(event(EventKind::MappingEnd, token.start_mark))
    }

    fn parse_block_mapping_value(&mut self) -> YResult<Event> {
        if self.check_token(&[T::Value])? {
            let token = self.get_token()?;
            if !self.check_token(&[T::Key, T::Value, T::BlockEnd])? {
                self.states.push(State::BlockMappingKey);
                return self.parse_node(true, true);
            }
            self.state = Some(State::BlockMappingKey);
            return Ok(process_empty_scalar(token.end_mark));
        }
        self.state = Some(State::BlockMappingKey);
        let token = self.peek_token()?;
        Ok(process_empty_scalar(token.start_mark))
    }

    fn parse_flow_sequence_entry(&mut self, first: bool) -> YResult<Event> {
        if !self.check_token(&[T::FlowSequenceEnd])? {
            if !first {
                if self.check_token(&[T::FlowEntry])? {
                    self.get_token()?;
                } else {
                    let token = self.peek_token()?;
                    return Err(parser_error(
                        Some("while parsing a flow sequence"),
                        self.marks.last().copied(),
                        format!("expected ',' or ']', but got {}", py_repr_str(token.id())),
                        token.start_mark,
                    ));
                }
            }
            if self.check_token(&[T::Key])? {
                let token = self.peek_token()?;
                self.state = Some(State::FlowSequenceEntryMappingKey);
                return Ok(event(
                    EventKind::MappingStart {
                        anchor: None,
                        tag: None,
                    },
                    token.start_mark,
                ));
            } else if !self.check_token(&[T::FlowSequenceEnd])? {
                self.states.push(State::FlowSequenceEntry);
                return self.parse_node(false, false);
            }
        }
        let token = self.get_token()?;
        self.state = Some(self.pop_state());
        self.marks.pop();
        Ok(event(EventKind::SequenceEnd, token.start_mark))
    }

    fn parse_flow_sequence_entry_mapping_key(&mut self) -> YResult<Event> {
        let token = self.get_token()?;
        if !self.check_token(&[T::Value, T::FlowEntry, T::FlowSequenceEnd])? {
            self.states.push(State::FlowSequenceEntryMappingValue);
            return self.parse_node(false, false);
        }
        self.state = Some(State::FlowSequenceEntryMappingValue);
        Ok(process_empty_scalar(token.end_mark))
    }

    fn parse_flow_sequence_entry_mapping_value(&mut self) -> YResult<Event> {
        if self.check_token(&[T::Value])? {
            let token = self.get_token()?;
            if !self.check_token(&[T::FlowEntry, T::FlowSequenceEnd])? {
                self.states.push(State::FlowSequenceEntryMappingEnd);
                return self.parse_node(false, false);
            }
            self.state = Some(State::FlowSequenceEntryMappingEnd);
            return Ok(process_empty_scalar(token.end_mark));
        }
        self.state = Some(State::FlowSequenceEntryMappingEnd);
        let token = self.peek_token()?;
        Ok(process_empty_scalar(token.start_mark))
    }

    fn parse_flow_mapping_key(&mut self, first: bool) -> YResult<Event> {
        if !self.check_token(&[T::FlowMappingEnd])? {
            if !first {
                if self.check_token(&[T::FlowEntry])? {
                    self.get_token()?;
                } else {
                    let token = self.peek_token()?;
                    return Err(parser_error(
                        Some("while parsing a flow mapping"),
                        self.marks.last().copied(),
                        format!("expected ',' or '}}', but got {}", py_repr_str(token.id())),
                        token.start_mark,
                    ));
                }
            }
            if self.check_token(&[T::Key])? {
                let token = self.get_token()?;
                if !self.check_token(&[T::Value, T::FlowEntry, T::FlowMappingEnd])? {
                    self.states.push(State::FlowMappingValue);
                    return self.parse_node(false, false);
                }
                self.state = Some(State::FlowMappingValue);
                return Ok(process_empty_scalar(token.end_mark));
            } else if !self.check_token(&[T::FlowMappingEnd])? {
                self.states.push(State::FlowMappingEmptyValue);
                return self.parse_node(false, false);
            }
        }
        let token = self.get_token()?;
        self.state = Some(self.pop_state());
        self.marks.pop();
        Ok(event(EventKind::MappingEnd, token.start_mark))
    }

    fn parse_flow_mapping_value(&mut self) -> YResult<Event> {
        if self.check_token(&[T::Value])? {
            let token = self.get_token()?;
            if !self.check_token(&[T::FlowEntry, T::FlowMappingEnd])? {
                self.states.push(State::FlowMappingKey);
                return self.parse_node(false, false);
            }
            self.state = Some(State::FlowMappingKey);
            return Ok(process_empty_scalar(token.end_mark));
        }
        self.state = Some(State::FlowMappingKey);
        let token = self.peek_token()?;
        Ok(process_empty_scalar(token.start_mark))
    }
}

fn default_tags() -> Vec<(String, String)> {
    DEFAULT_TAGS
        .iter()
        .map(|(h, p)| ((*h).to_owned(), (*p).to_owned()))
        .collect()
}

fn event(kind: EventKind, start_mark: Mark) -> Event {
    Event { kind, start_mark }
}

fn process_empty_scalar(mark: Mark) -> Event {
    event(
        EventKind::Scalar {
            anchor: None,
            tag: None,
            plain_implicit: true,
            value: String::new(),
        },
        mark,
    )
}

/// An index into [`Document::nodes`].
pub(crate) type NodeId = usize;

/// `nodes.py`: a composed node. `tag` is the resolved tag (`Composer` + `Resolver`).
#[derive(Debug, Clone)]
pub(crate) struct Node {
    pub(crate) tag: String,
    pub(crate) start_mark: Mark,
    pub(crate) value: NodeValue,
}

#[derive(Debug, Clone)]
pub(crate) enum NodeValue {
    Scalar(String),
    Sequence(Vec<NodeId>),
    Mapping(Vec<(NodeId, NodeId)>),
}

impl Node {
    /// The node class's `id`.
    pub(crate) fn id(&self) -> &'static str {
        match self.value {
            NodeValue::Scalar(_) => "scalar",
            NodeValue::Sequence(_) => "sequence",
            NodeValue::Mapping(_) => "mapping",
        }
    }
}

/// One composed document: its nodes and the root.
#[derive(Debug, Clone)]
pub(crate) struct Document {
    pub(crate) nodes: Vec<Node>,
    pub(crate) root: NodeId,
}

const TAG_PREFIX: &str = "tag:yaml.org,2002:";

/// `yaml.composer.Composer` (with `Resolver.resolve` for untagged nodes).
pub(crate) struct Composer {
    pub(crate) parser: Parser,
    anchors: HashMap<String, NodeId>,
    nodes: Vec<Node>,
}

impl Composer {
    pub(crate) fn new(parser: Parser) -> Self {
        Composer {
            parser,
            anchors: HashMap::new(),
            nodes: Vec::new(),
        }
    }

    /// `check_node`: skip the stream start; is there another document?
    pub(crate) fn check_node(&mut self) -> YResult<bool> {
        if self
            .parser
            .check_event(|e| matches!(e, EventKind::StreamStart))?
        {
            self.parser.get_event()?;
        }
        Ok(!self
            .parser
            .check_event(|e| matches!(e, EventKind::StreamEnd))?)
    }

    /// `get_single_node`.
    pub(crate) fn get_single_node(&mut self) -> YResult<Option<Document>> {
        self.parser.get_event()?;
        let mut document = None;
        if !self
            .parser
            .check_event(|e| matches!(e, EventKind::StreamEnd))?
        {
            document = Some(self.compose_document()?);
        }
        if !self
            .parser
            .check_event(|e| matches!(e, EventKind::StreamEnd))?
        {
            let event = self.parser.get_event()?.expect("checked above");
            let document_mark = document
                .as_ref()
                .map(|d: &Document| d.nodes[d.root].start_mark);
            return Err(RawYamlError::marked(
                "yaml.composer.ComposerError",
                Some("expected a single document in the stream"),
                document_mark,
                "but found another document",
                Some(event.start_mark),
            ));
        }
        self.parser.get_event()?;
        Ok(document)
    }

    /// `compose_document`.
    pub(crate) fn compose_document(&mut self) -> YResult<Document> {
        self.parser.get_event()?;
        self.nodes = Vec::new();
        let root = self.compose_node()?;
        self.parser.get_event()?;
        self.anchors.clear();
        Ok(Document {
            nodes: std::mem::take(&mut self.nodes),
            root,
        })
    }

    fn compose_node(&mut self) -> YResult<NodeId> {
        if self
            .parser
            .check_event(|e| matches!(e, EventKind::Alias(_)))?
        {
            let event = self.parser.get_event()?.expect("checked above");
            let EventKind::Alias(anchor) = event.kind else {
                unreachable!("checked above")
            };
            return match self.anchors.get(&anchor) {
                Some(&node) => Ok(node),
                None => Err(RawYamlError::marked(
                    "yaml.composer.ComposerError",
                    None,
                    None,
                    format!("found undefined alias {}", py_repr_str(&anchor)),
                    Some(event.start_mark),
                )),
            };
        }
        let event = self.parser.peek_event()?.expect("a node event").clone();
        let anchor = event.kind.anchor().map(str::to_owned);
        if let Some(anchor) = &anchor
            && let Some(&first) = self.anchors.get(anchor)
        {
            return Err(RawYamlError::marked(
                "yaml.composer.ComposerError",
                Some(&format!(
                    "found duplicate anchor {}; first occurrence",
                    py_repr_str(anchor)
                )),
                Some(self.nodes[first].start_mark),
                "second occurrence",
                Some(event.start_mark),
            ));
        }
        match event.kind {
            EventKind::Scalar { .. } => self.compose_scalar_node(anchor),
            EventKind::SequenceStart { .. } => self.compose_sequence_node(anchor),
            EventKind::MappingStart { .. } => self.compose_mapping_node(anchor),
            _ => unreachable!("the parser only starts nodes here"),
        }
    }

    fn add(&mut self, anchor: Option<String>, node: Node) -> NodeId {
        let id = self.nodes.len();
        self.nodes.push(node);
        if let Some(anchor) = anchor {
            self.anchors.insert(anchor, id);
        }
        id
    }

    fn compose_scalar_node(&mut self, anchor: Option<String>) -> YResult<NodeId> {
        let event = self.parser.get_event()?.expect("a scalar event");
        let EventKind::Scalar {
            tag,
            plain_implicit,
            value,
            ..
        } = event.kind
        else {
            unreachable!("checked by compose_node")
        };
        let tag = match tag {
            Some(t) if t != "!" => t,
            _ => resolve_scalar(&value, plain_implicit),
        };
        Ok(self.add(
            anchor,
            Node {
                tag,
                start_mark: event.start_mark,
                value: NodeValue::Scalar(value),
            },
        ))
    }

    fn compose_sequence_node(&mut self, anchor: Option<String>) -> YResult<NodeId> {
        let start = self.parser.get_event()?.expect("a sequence start event");
        let EventKind::SequenceStart { tag, .. } = start.kind else {
            unreachable!("checked by compose_node")
        };
        let tag = match tag {
            Some(t) if t != "!" => t,
            _ => format!("{TAG_PREFIX}seq"),
        };
        let id = self.add(
            anchor,
            Node {
                tag,
                start_mark: start.start_mark,
                value: NodeValue::Sequence(Vec::new()),
            },
        );
        let mut items = Vec::new();
        while !self
            .parser
            .check_event(|e| matches!(e, EventKind::SequenceEnd))?
        {
            items.push(self.compose_node()?);
        }
        self.parser.get_event()?;
        self.nodes[id].value = NodeValue::Sequence(items);
        Ok(id)
    }

    fn compose_mapping_node(&mut self, anchor: Option<String>) -> YResult<NodeId> {
        let start = self.parser.get_event()?.expect("a mapping start event");
        let EventKind::MappingStart { tag, .. } = start.kind else {
            unreachable!("checked by compose_node")
        };
        let tag = match tag {
            Some(t) if t != "!" => t,
            _ => format!("{TAG_PREFIX}map"),
        };
        let id = self.add(
            anchor,
            Node {
                tag,
                start_mark: start.start_mark,
                value: NodeValue::Mapping(Vec::new()),
            },
        );
        let mut pairs = Vec::new();
        while !self
            .parser
            .check_event(|e| matches!(e, EventKind::MappingEnd))?
        {
            let key = self.compose_node()?;
            let value = self.compose_node()?;
            pairs.push((key, value));
        }
        self.parser.get_event()?;
        self.nodes[id].value = NodeValue::Mapping(pairs);
        Ok(id)
    }
}

/// `Resolver.resolve(ScalarNode, value, (plain_implicit, ...))`: the tag of an untagged
/// (or `!`-tagged) scalar.
// gate:internal — YAML loading helper, not part of the binding-consumed surface.
pub fn resolve_scalar_tag(value: &str, plain_implicit: bool) -> String {
    resolve_scalar(value, plain_implicit)
}

fn resolve_scalar(value: &str, plain_implicit: bool) -> String {
    use super::Tag;
    let name = if plain_implicit {
        match super::resolve_implicit(value) {
            Tag::Str => "str",
            Tag::Int => "int",
            Tag::Float => "float",
            Tag::Bool => "bool",
            Tag::Null => "null",
            Tag::Merge => "merge",
            Tag::Timestamp => "timestamp",
            Tag::Value => "value",
            Tag::Yaml => "yaml",
            Tag::PythonComplex => "python/complex",
        }
    } else {
        "str"
    };
    format!("{TAG_PREFIX}{name}")
}
