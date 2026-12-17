//! Event reader over libyaml (`unsafe-libyaml` 0.2, the engine `serde_yaml` already uses).
//!
//! `serde_yaml` hides two things the strict pipeline reader needs (`N98`, `I20`): the position
//! of every node (a duplicate key is reported on the line of its second occurrence, and every
//! semantic error keeps its line) and the aliases themselves (their expansions are counted and
//! bounded before any copy is allocated). This wrapper exposes libyaml's events with their start
//! marks. Every byte is copied out of libyaml before the event is freed, so no pointer into the
//! C structures escapes this module.
//!
//! The parser keeps a pointer to itself (libyaml's string reader passes the parser as its own
//! handler data), so it lives in a heap allocation that never moves until `Drop`.

use std::ffi::CStr;
use std::marker::PhantomData;
use std::mem::MaybeUninit;
use std::ptr::NonNull;

use unsafe_libyaml as unsafe_sys;

/// A position in the source, 1-based like the editor shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Mark {
    /// Byte offset of the position in the input.
    pub(crate) index: usize,
    pub(crate) line: usize,
    pub(crate) column: usize,
}

impl Mark {
    fn from_sys(mark: unsafe_sys::yaml_mark_t) -> Self {
        let to_usize = |value: u64| usize::try_from(value).unwrap_or(usize::MAX);
        Self {
            index: to_usize(mark.index),
            line: to_usize(mark.line).saturating_add(1),
            column: to_usize(mark.column).saturating_add(1),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScalarStyle {
    Plain,
    SingleQuoted,
    DoubleQuoted,
    Literal,
    Folded,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Event {
    StreamStart,
    StreamEnd,
    DocumentStart,
    DocumentEnd,
    Alias {
        anchor: String,
    },
    Scalar {
        anchor: Option<String>,
        tag: Option<String>,
        value: String,
        style: ScalarStyle,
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

/// A syntax error reported by libyaml, or bytes that are not UTF-8 text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParseError {
    pub(crate) problem: String,
    pub(crate) mark: Mark,
}

pub(crate) struct Parser<'input> {
    raw: NonNull<unsafe_sys::yaml_parser_t>,
    failed: bool,
    _input: PhantomData<&'input [u8]>,
}

impl<'input> Parser<'input> {
    /// Opens a parser over `input`, which must outlive the parser (the lifetime enforces it).
    pub(crate) fn new(input: &'input [u8]) -> Self {
        let boxed: Box<MaybeUninit<unsafe_sys::yaml_parser_t>> = Box::new(MaybeUninit::uninit());
        let raw = Box::into_raw(boxed).cast::<unsafe_sys::yaml_parser_t>();
        // SAFETY: `raw` comes from `Box::into_raw`, so it is non-null, aligned and sized for one
        // parser. `yaml_parser_initialize` writes every field before anything reads one.
        let initialized = unsafe { unsafe_sys::yaml_parser_initialize(raw) }.ok;
        assert!(initialized, "libyaml could not allocate its parser buffers");
        // SAFETY: the parser was initialized just above. libyaml stores a pointer to `input`,
        // which the `'input` lifetime keeps alive for as long as this `Parser`, and a pointer to
        // the parser itself, which never moves because it stays in its own heap allocation.
        unsafe {
            unsafe_sys::yaml_parser_set_encoding(raw, unsafe_sys::YAML_UTF8_ENCODING);
            unsafe_sys::yaml_parser_set_input_string(raw, input.as_ptr(), input.len() as u64);
        }
        Self {
            // SAFETY: `Box::into_raw` never returns null.
            raw: unsafe { NonNull::new_unchecked(raw) },
            failed: false,
            _input: PhantomData,
        }
    }

    /// The next event and the mark where it starts. After the first error every call repeats it.
    pub(crate) fn next(&mut self) -> Result<(Event, Mark), ParseError> {
        let parser = self.raw.as_ptr();
        if self.failed {
            // SAFETY: the parser is alive and initialized; reading its error fields is sound.
            return Err(unsafe { parse_error(parser) });
        }
        let mut event = MaybeUninit::<unsafe_sys::yaml_event_t>::uninit();
        let event_ptr = event.as_mut_ptr();
        // SAFETY: `parser` is the live parser owned by `self`; `event_ptr` points to writable
        // storage for one event, which libyaml fills (or zeroes) before returning.
        let parsed = unsafe { unsafe_sys::yaml_parser_parse(parser, event_ptr) }.ok;
        if !parsed {
            self.failed = true;
            // SAFETY: as above; libyaml leaves its error description in the parser.
            return Err(unsafe { parse_error(parser) });
        }
        // SAFETY: on success libyaml initialized the event; `convert` copies what it needs and
        // only reads the union member that matches `type_`.
        let converted = unsafe { convert(&*event_ptr) };
        // SAFETY: the event is initialized and still owned here.
        let mark = Mark::from_sys(unsafe { (*event_ptr).start_mark });
        // SAFETY: the event was produced by `yaml_parser_parse` and is deleted exactly once.
        unsafe { unsafe_sys::yaml_event_delete(event_ptr) };
        match converted {
            Ok(event) => Ok((event, mark)),
            Err(problem) => {
                self.failed = true;
                Err(ParseError { problem, mark })
            }
        }
    }
}

impl Drop for Parser<'_> {
    fn drop(&mut self) {
        let raw = self.raw.as_ptr();
        // SAFETY: the parser was initialized in `new` and is deleted exactly once, then its
        // allocation is returned to the `Box` it came from.
        unsafe {
            unsafe_sys::yaml_parser_delete(raw);
            drop(Box::from_raw(
                raw.cast::<MaybeUninit<unsafe_sys::yaml_parser_t>>(),
            ));
        }
    }
}

/// Copies a NUL-terminated libyaml string, `None` for a null pointer.
///
/// # Safety
/// `ptr` must be null or point to a NUL-terminated string that stays alive during the call.
unsafe fn c_string(ptr: *const u8) -> Option<Result<String, String>> {
    let ptr = NonNull::new(ptr.cast_mut())?;
    // SAFETY: the caller guarantees a live NUL-terminated string.
    let bytes = unsafe { CStr::from_ptr(ptr.as_ptr().cast()) }.to_bytes();
    Some(
        String::from_utf8(bytes.to_vec())
            .map_err(|_| "The YAML file is not valid UTF-8 text.".to_owned()),
    )
}

/// # Safety
/// `ptr` must be null or point to a NUL-terminated string that stays alive during the call.
unsafe fn optional_text(ptr: *const u8) -> Result<Option<String>, String> {
    // SAFETY: forwarded from the caller.
    unsafe { c_string(ptr) }.transpose()
}

/// # Safety
/// `parser` must point to a live, initialized parser.
unsafe fn parse_error(parser: *const unsafe_sys::yaml_parser_t) -> ParseError {
    // SAFETY: the caller guarantees a live parser; the prefix view only reads its error fields.
    let prefix: &unsafe_sys::yaml_parser_t = unsafe { &*parser };
    // SAFETY: libyaml's problem and context are static NUL-terminated strings or null.
    let problem = unsafe { c_string(prefix.problem.cast()) }
        .and_then(Result::ok)
        .unwrap_or_else(|| "The YAML parser failed.".to_owned());
    // SAFETY: as above.
    let context = unsafe { c_string(prefix.context.cast()) }.and_then(Result::ok);
    let mut mark = Mark::from_sys(prefix.problem_mark);
    if prefix.problem_mark.line == 0 && prefix.problem_mark.column == 0 {
        mark.index = usize::try_from(prefix.problem_offset).unwrap_or(usize::MAX);
    }
    let problem = match context {
        Some(context) => format!("{problem} ({context})"),
        None => problem,
    };
    ParseError { problem, mark }
}

/// # Safety
/// `event` must be an initialized event returned by `yaml_parser_parse` and not yet deleted.
unsafe fn convert(event: &unsafe_sys::yaml_event_t) -> Result<Event, String> {
    Ok(match event.type_ {
        unsafe_sys::YAML_STREAM_START_EVENT => Event::StreamStart,
        unsafe_sys::YAML_STREAM_END_EVENT | unsafe_sys::YAML_NO_EVENT => Event::StreamEnd,
        unsafe_sys::YAML_DOCUMENT_START_EVENT => Event::DocumentStart,
        unsafe_sys::YAML_DOCUMENT_END_EVENT => Event::DocumentEnd,
        unsafe_sys::YAML_ALIAS_EVENT => {
            // SAFETY: `type_` says the alias member is the active one.
            let alias = unsafe { event.data.alias };
            // SAFETY: libyaml owns the anchor string until the event is deleted.
            let anchor = unsafe { optional_text(alias.anchor) }?
                .ok_or_else(|| "An alias has no anchor name.".to_owned())?;
            Event::Alias { anchor }
        }
        unsafe_sys::YAML_SCALAR_EVENT => {
            // SAFETY: `type_` says the scalar member is the active one.
            let scalar = unsafe { event.data.scalar };
            let length = usize::try_from(scalar.length)
                .map_err(|_| "A YAML text is too long.".to_owned())?;
            let bytes = if length == 0 || scalar.value.is_null() {
                &[][..]
            } else {
                // SAFETY: libyaml owns `length` bytes at `value` until the event is deleted.
                unsafe { std::slice::from_raw_parts(scalar.value, length) }
            };
            let value = String::from_utf8(bytes.to_vec())
                .map_err(|_| "The YAML file is not valid UTF-8 text.".to_owned())?;
            let style = match scalar.style {
                unsafe_sys::YAML_SINGLE_QUOTED_SCALAR_STYLE => ScalarStyle::SingleQuoted,
                unsafe_sys::YAML_DOUBLE_QUOTED_SCALAR_STYLE => ScalarStyle::DoubleQuoted,
                unsafe_sys::YAML_LITERAL_SCALAR_STYLE => ScalarStyle::Literal,
                unsafe_sys::YAML_FOLDED_SCALAR_STYLE => ScalarStyle::Folded,
                _ => ScalarStyle::Plain,
            };
            Event::Scalar {
                // SAFETY: libyaml owns these strings until the event is deleted.
                anchor: unsafe { optional_text(scalar.anchor) }?,
                // SAFETY: as above.
                tag: unsafe { optional_text(scalar.tag) }?,
                value,
                style,
            }
        }
        unsafe_sys::YAML_SEQUENCE_START_EVENT => {
            // SAFETY: `type_` says the sequence-start member is the active one.
            let start = unsafe { event.data.sequence_start };
            Event::SequenceStart {
                // SAFETY: libyaml owns these strings until the event is deleted.
                anchor: unsafe { optional_text(start.anchor) }?,
                // SAFETY: as above.
                tag: unsafe { optional_text(start.tag) }?,
            }
        }
        unsafe_sys::YAML_SEQUENCE_END_EVENT => Event::SequenceEnd,
        unsafe_sys::YAML_MAPPING_START_EVENT => {
            // SAFETY: `type_` says the mapping-start member is the active one.
            let start = unsafe { event.data.mapping_start };
            Event::MappingStart {
                // SAFETY: libyaml owns these strings until the event is deleted.
                anchor: unsafe { optional_text(start.anchor) }?,
                // SAFETY: as above.
                tag: unsafe { optional_text(start.tag) }?,
            }
        }
        unsafe_sys::YAML_MAPPING_END_EVENT => Event::MappingEnd,
        _ => return Err("The YAML parser produced an unknown event.".to_owned()),
    })
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    reason = "Parser unit tests feed fixed inputs and assert exact events."
)]
mod tests {
    use super::*;

    fn events(input: &str) -> Vec<(Event, Mark)> {
        let mut parser = Parser::new(input.as_bytes());
        let mut out = Vec::new();
        loop {
            let (event, mark) = parser.next().unwrap();
            let end = event == Event::StreamEnd;
            out.push((event, mark));
            if end {
                return out;
            }
        }
    }

    #[test]
    fn events_carry_one_based_lines_anchors_tags_and_styles() {
        let found = events("a: &x 1\nb: *x\nc: !!str 'q'\n");
        let scalars: Vec<_> = found
            .iter()
            .filter_map(|(event, mark)| match event {
                Event::Scalar {
                    value,
                    anchor,
                    tag,
                    style,
                } => Some((
                    value.as_str(),
                    anchor.clone(),
                    tag.clone(),
                    *style,
                    mark.line,
                )),
                _ => None,
            })
            .collect();
        assert_eq!(
            scalars,
            vec![
                ("a", None, None, ScalarStyle::Plain, 1),
                ("1", Some("x".into()), None, ScalarStyle::Plain, 1),
                ("b", None, None, ScalarStyle::Plain, 2),
                ("c", None, None, ScalarStyle::Plain, 3),
                (
                    "q",
                    None,
                    Some("tag:yaml.org,2002:str".into()),
                    ScalarStyle::SingleQuoted,
                    3
                ),
            ]
        );
        assert!(found.iter().any(|(event, mark)| {
            *event == Event::Alias { anchor: "x".into() } && mark.line == 2
        }));
    }

    #[test]
    fn syntax_errors_and_invalid_utf8_report_a_position_and_repeat() {
        let mut parser = Parser::new(b"a: [1, 2\nb: 3\n");
        let error = loop {
            match parser.next() {
                Ok((Event::StreamEnd, _)) => panic!("the unclosed flow sequence must fail"),
                Ok(_) => {}
                Err(error) => break error,
            }
        };
        assert!(error.mark.line >= 1, "{error:?}");
        assert_eq!(parser.next().unwrap_err(), error);

        let mut parser = Parser::new(b"a: \xff\xfe\n");
        let error = loop {
            match parser.next() {
                Ok((Event::StreamEnd, _)) => panic!("invalid UTF-8 must fail"),
                Ok(_) => {}
                Err(error) => break error,
            }
        };
        assert!(!error.problem.is_empty());
    }
}
