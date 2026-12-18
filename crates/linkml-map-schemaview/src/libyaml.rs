//! A minimal safe wrapper around `unsafe-libyaml`'s event parser.
//!
//! linkml-runtime loads schemas with `yaml.CSafeLoader` (`DupCheckYamlLoader`), whose
//! scanner and parser are libyaml. `unsafe-libyaml` is libyaml itself (a mechanical Rust
//! translation, already in the dependency tree through `serde_yaml`), so its errors are
//! the ones upstream reports for a malformed schema ([`crate::cyaml`]).
//!
//! This is the only `unsafe` in the crate. The unsafe surface is the three calls
//! below (`yaml_parser_initialize` / `yaml_parser_parse` / `yaml_parser_delete`)
//! plus reading the fields of an event that the parser has just produced and
//! that is deleted straight after.

#![allow(unsafe_code)]

use std::ffi::CStr;
use std::marker::PhantomData;
use std::mem::MaybeUninit;

#[allow(clippy::unsafe_removed_from_name)] // `sys` is the libyaml C API; every use is below
use unsafe_libyaml as sys;

/// A parser event (libyaml's `yaml_event_t`, copied out).
#[derive(Debug)]
pub(crate) struct Event {
    pub(crate) kind: EventKind,
    pub(crate) start_mark: Mark,
}

/// A position (libyaml's `yaml_mark_t`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Mark {
    pub(crate) line: usize,
    pub(crate) column: usize,
}

/// A failed parse: libyaml's `error`, `problem*` and `context*` fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParseError {
    /// `YAML_READER_ERROR` (else a scanner or parser error).
    pub(crate) reader: bool,
    pub(crate) scanner: bool,
    pub(crate) problem: String,
    pub(crate) problem_offset: usize,
    pub(crate) problem_value: i32,
    pub(crate) problem_mark: Mark,
    pub(crate) context: Option<(String, Mark)>,
}

#[derive(Debug)]
pub(crate) enum EventKind {
    StreamStart,
    StreamEnd,
    DocumentStart,
    DocumentEnd,
    Alias {
        anchor: String,
    },
    Scalar {
        anchor: Option<String>,
        /// The resolved tag (`!!int` is `tag:yaml.org,2002:int`), or `!`.
        tag: Option<String>,
        value: String,
        /// libyaml's `plain_implicit`: the implicit resolvers apply (a plain
        /// untagged scalar, or one tagged with the non-specific `!`).
        plain_implicit: bool,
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

/// An event stream over a borrowed UTF-8 string.
pub(crate) struct Parser<'input> {
    /// Boxed: the parser keeps pointers into itself, so it must not move.
    parser: Box<MaybeUninit<sys::yaml_parser_t>>,
    finished: bool,
    _input: PhantomData<&'input str>,
}

impl<'input> Parser<'input> {
    pub(crate) fn new(input: &'input str) -> Self {
        let mut parser = Box::new(MaybeUninit::<sys::yaml_parser_t>::uninit());
        // SAFETY: `parser` points to writable memory of the right size.
        // `yaml_parser_initialize` fully initialises it (or fails on
        // allocation, which aborts below). The input pointer stays valid for
        // `'input`, which the returned parser borrows; it is only read while
        // parsing, and `Drop` deletes the parser before the borrow ends.
        unsafe {
            if sys::yaml_parser_initialize(parser.as_mut_ptr()).fail {
                panic!("libyaml: out of memory initialising the parser");
            }
            sys::yaml_parser_set_encoding(parser.as_mut_ptr(), sys::YAML_UTF8_ENCODING);
            sys::yaml_parser_set_input_string(
                parser.as_mut_ptr(),
                input.as_ptr(),
                input.len() as u64,
            );
        }
        Parser {
            parser,
            finished: false,
            _input: PhantomData,
        }
    }

    /// The next event; `Ok(None)` after `StreamEnd`.
    pub(crate) fn next_event(&mut self) -> Result<Option<Event>, ParseError> {
        if self.finished {
            return Ok(None);
        }
        let mut event = MaybeUninit::<sys::yaml_event_t>::uninit();
        // SAFETY: the parser is initialised (see `new`); `event` is written by
        // a successful `yaml_parser_parse`, read once by `convert`, and then
        // released with `yaml_event_delete`, which is exactly libyaml's
        // contract. After a failure the event is uninitialised and untouched.
        unsafe {
            let parser = self.parser.as_mut_ptr();
            if sys::yaml_parser_parse(parser, event.as_mut_ptr()).fail {
                self.finished = true;
                return Err(describe_error(parser));
            }
            let converted = convert(&*event.as_ptr());
            sys::yaml_event_delete(event.as_mut_ptr());
            if matches!(converted.kind, EventKind::StreamEnd) {
                self.finished = true;
            }
            Ok(Some(converted))
        }
    }
}

impl Drop for Parser<'_> {
    fn drop(&mut self) {
        // SAFETY: initialised in `new`, deleted exactly once.
        unsafe { sys::yaml_parser_delete(self.parser.as_mut_ptr()) }
    }
}

/// The error fields of a failed parse.
///
/// # Safety
/// `parser` must be an initialised parser whose last call failed.
unsafe fn describe_error(parser: *mut sys::yaml_parser_t) -> ParseError {
    // SAFETY: per the contract, `problem` and `context` are null or valid
    // NUL-terminated strings owned by libyaml's static data.
    unsafe {
        let parser: &sys::yaml_parser_t = &*parser;
        let text = |p: *const std::ffi::c_char| {
            (!p.is_null()).then(|| CStr::from_ptr(p).to_string_lossy().into_owned())
        };
        ParseError {
            reader: parser.error == sys::YAML_READER_ERROR,
            scanner: parser.error == sys::YAML_SCANNER_ERROR,
            problem: text(parser.problem).unwrap_or_default(),
            problem_offset: parser.problem_offset as usize,
            problem_value: parser.problem_value,
            problem_mark: mark(parser.problem_mark),
            context: text(parser.context).map(|c| (c, mark(parser.context_mark))),
        }
    }
}

fn mark(m: sys::yaml_mark_t) -> Mark {
    Mark {
        line: m.line as usize,
        column: m.column as usize,
    }
}

/// An optional NUL-terminated string (anchor or tag).
///
/// # Safety
/// `p` is null or a valid NUL-terminated string.
unsafe fn optional(p: *const u8) -> Option<String> {
    // SAFETY: per the contract.
    (!p.is_null()).then(|| {
        unsafe { CStr::from_ptr(p.cast()) }
            .to_string_lossy()
            .into_owned()
    })
}

/// Copy a live event into owned Rust data.
///
/// # Safety
/// `event` must have been produced by a successful `yaml_parser_parse` and not
/// yet deleted.
unsafe fn convert(event: &sys::yaml_event_t) -> Event {
    // SAFETY: the union member read matches `event.type_`.
    let kind = unsafe { convert_kind(event) };
    Event {
        kind,
        start_mark: mark(event.start_mark),
    }
}

/// # Safety
/// As [`convert`].
unsafe fn convert_kind(event: &sys::yaml_event_t) -> EventKind {
    // SAFETY: the union member read matches `event.type_`.
    unsafe {
        match event.type_ {
            sys::YAML_STREAM_START_EVENT => EventKind::StreamStart,
            sys::YAML_STREAM_END_EVENT => EventKind::StreamEnd,
            sys::YAML_DOCUMENT_START_EVENT => EventKind::DocumentStart,
            sys::YAML_DOCUMENT_END_EVENT => EventKind::DocumentEnd,
            sys::YAML_ALIAS_EVENT => EventKind::Alias {
                anchor: optional(event.data.alias.anchor).unwrap_or_default(),
            },
            sys::YAML_SCALAR_EVENT => {
                let scalar = &event.data.scalar;
                let bytes = if scalar.length == 0 {
                    &[][..]
                } else {
                    std::slice::from_raw_parts(scalar.value, scalar.length as usize)
                };
                EventKind::Scalar {
                    anchor: optional(scalar.anchor),
                    tag: optional(scalar.tag),
                    value: String::from_utf8_lossy(bytes).into_owned(),
                    plain_implicit: scalar.plain_implicit,
                }
            }
            sys::YAML_SEQUENCE_START_EVENT => EventKind::SequenceStart {
                anchor: optional(event.data.sequence_start.anchor),
                tag: optional(event.data.sequence_start.tag),
            },
            sys::YAML_SEQUENCE_END_EVENT => EventKind::SequenceEnd,
            sys::YAML_MAPPING_START_EVENT => EventKind::MappingStart {
                anchor: optional(event.data.mapping_start.anchor),
                tag: optional(event.data.mapping_start.tag),
            },
            sys::YAML_MAPPING_END_EVENT => EventKind::MappingEnd,
            // `YAML_NO_EVENT` is never returned by a successful parse.
            _ => EventKind::StreamEnd,
        }
    }
}
