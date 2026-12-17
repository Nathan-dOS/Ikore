//! The positioned YAML tree of one pipeline file and the `N98` limits applied while it is built.
//!
//! Every node keeps the mark where it starts, so a duplicate key is reported on the line of its
//! second occurrence and a semantic error found later still has its line (`I20`). The limits are
//! checked as the events arrive, before anything is allocated for an oversized text, list, alias
//! expansion or nesting.

use std::collections::HashMap;

use ikore_contracts::validation::{MAX_LIST_ITEMS, MAX_PIPELINE_FILE_BYTES, MAX_TEXT_BYTES};

use super::libyaml::{Event, Mark, ParseError, Parser, ScalarStyle};

/// Alias references one file may use (`N98`, `I20`: more than 100 refuses the file).
pub const MAX_ALIAS_EXPANSIONS: usize = 100;
/// Nesting depth of collections; deeper documents are refused before recursion grows (`F28-Q51`).
pub const MAX_NESTING_DEPTH: usize = 64;
/// Nodes the expanded document may hold, counting every alias copy (`F28-Q51`).
pub const MAX_EXPANDED_NODES: usize = 131_072;
/// Text bytes the expanded document may hold: aliases never exceed the file ceiling (`F28-Q51`).
pub const MAX_EXPANDED_TEXT_BYTES: usize = MAX_PIPELINE_FILE_BYTES;

const CORE_TAG_PREFIX: &str = "tag:yaml.org,2002:";

/// One problem found while reading the YAML itself, before the contract is checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TreeProblem {
    pub(crate) code: &'static str,
    pub(crate) mark: Mark,
    pub(crate) path: String,
    pub(crate) message: String,
}

impl TreeProblem {
    fn new(code: &'static str, mark: Mark, path: &str, message: impl Into<String>) -> Self {
        Self {
            code,
            mark,
            path: path.to_owned(),
            message: message.into(),
        }
    }
}

/// The explicit YAML core tag of a node, if any (`!!str`, `!!int`, ...).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CoreTag {
    Str,
    Int,
    Float,
    Bool,
    Null,
    Seq,
    Map,
    /// The non-specific tag `!`: a scalar is read as text.
    NonSpecific,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Scalar {
    pub(crate) text: String,
    pub(crate) style: ScalarStyle,
    pub(crate) tag: Option<CoreTag>,
}

/// What a scalar means under the YAML 1.2 core schema.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Resolved {
    Null,
    Bool(bool),
    Int(i64),
    UInt(u64),
    Float(f64),
    Text,
}

impl Scalar {
    /// Plain scalars follow the core schema; quoted and block scalars are always text.
    pub(crate) fn resolve(&self) -> Resolved {
        match self.tag {
            Some(CoreTag::Str | CoreTag::NonSpecific) => return Resolved::Text,
            Some(CoreTag::Null) => return Resolved::Null,
            _ => {}
        }
        if self.style != ScalarStyle::Plain {
            return Resolved::Text;
        }
        resolve_plain(&self.text)
    }
}

pub(crate) fn resolve_plain(text: &str) -> Resolved {
    match text {
        "" | "~" | "null" | "Null" | "NULL" => return Resolved::Null,
        "true" | "True" | "TRUE" => return Resolved::Bool(true),
        "false" | "False" | "FALSE" => return Resolved::Bool(false),
        ".inf" | ".Inf" | ".INF" | "+.inf" | "+.Inf" | "+.INF" => {
            return Resolved::Float(f64::INFINITY);
        }
        "-.inf" | "-.Inf" | "-.INF" => return Resolved::Float(f64::NEG_INFINITY),
        ".nan" | ".NaN" | ".NAN" => return Resolved::Float(f64::NAN),
        _ => {}
    }
    if let Some(int) = resolve_int(text) {
        return int;
    }
    if is_core_float(text)
        && let Ok(value) = text.parse::<f64>()
    {
        return Resolved::Float(value);
    }
    Resolved::Text
}

fn resolve_int(text: &str) -> Option<Resolved> {
    let (digits, radix) = if let Some(hex) = text.strip_prefix("0x") {
        (hex, 16)
    } else if let Some(octal) = text.strip_prefix("0o") {
        (octal, 8)
    } else {
        let unsigned = text.strip_prefix(['-', '+']).unwrap_or(text);
        if unsigned.is_empty() || !unsigned.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        return Some(match text.parse::<i64>() {
            Ok(value) => Resolved::Int(value),
            Err(_) => match text.strip_prefix('+').unwrap_or(text).parse::<u64>() {
                Ok(value) => Resolved::UInt(value),
                // Out of range: still an integer, never text (the field then refuses it).
                Err(_) => Resolved::Float(text.parse::<f64>().unwrap_or(f64::INFINITY)),
            },
        });
    };
    if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
        return None;
    }
    Some(match u64::from_str_radix(digits, radix) {
        Ok(value) => match i64::try_from(value) {
            Ok(value) => Resolved::Int(value),
            Err(_) => Resolved::UInt(value),
        },
        Err(_) => Resolved::Float(f64::INFINITY),
    })
}

/// `[-+]?(\.[0-9]+|[0-9]+(\.[0-9]*)?)([eE][-+]?[0-9]+)?` from the YAML 1.2 core schema.
fn is_core_float(text: &str) -> bool {
    let body = text.strip_prefix(['-', '+']).unwrap_or(text);
    let (mantissa, exponent) = match body.find(['e', 'E']) {
        Some(at) => (&body[..at], Some(&body[at + 1..])),
        None => (body, None),
    };
    let mantissa_ok = match mantissa.split_once('.') {
        Some((whole, fraction)) => {
            whole.bytes().all(|b| b.is_ascii_digit())
                && fraction.bytes().all(|b| b.is_ascii_digit())
                && !(whole.is_empty() && fraction.is_empty())
        }
        None => !mantissa.is_empty() && mantissa.bytes().all(|b| b.is_ascii_digit()),
    };
    let exponent_ok = exponent.is_none_or(|exp| {
        let digits = exp.strip_prefix(['-', '+']).unwrap_or(exp);
        !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
    });
    mantissa_ok && exponent_ok
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Entry {
    pub(crate) key: String,
    pub(crate) key_mark: Mark,
    pub(crate) value: Node,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum NodeValue {
    Scalar(Scalar),
    Sequence(Vec<Node>),
    Mapping(Vec<Entry>),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Node {
    pub(crate) mark: Mark,
    pub(crate) value: NodeValue,
}

/// One path segment of a contract violation path (`agents[2].permissions`).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Segment<'a> {
    Key(&'a str),
    Index(usize),
}

fn segments(path: &str) -> Vec<Segment<'_>> {
    let mut out = Vec::new();
    for part in path.split('.').filter(|part| !part.is_empty()) {
        let (key, mut rest) = match part.find('[') {
            Some(at) => (&part[..at], &part[at..]),
            None => (part, ""),
        };
        if !key.is_empty() {
            out.push(Segment::Key(key));
        }
        while let Some(stripped) = rest.strip_prefix('[') {
            let Some(end) = stripped.find(']') else {
                break;
            };
            if let Ok(index) = stripped[..end].parse() {
                out.push(Segment::Index(index));
            }
            rest = &stripped[end + 1..];
        }
    }
    out
}

impl Node {
    /// The node a contract path points to, or the deepest written ancestor when the path names
    /// a field the file left out (its default applies). Keys are matched exactly as written.
    pub(crate) fn locate(&self, path: &str) -> &Node {
        let mut node = self;
        for segment in segments(path) {
            let next = match (&node.value, segment) {
                (NodeValue::Mapping(entries), Segment::Key(key)) => entries
                    .iter()
                    .find(|entry| entry.key == key)
                    .map(|entry| &entry.value),
                (NodeValue::Sequence(items), Segment::Index(index)) => items.get(index),
                _ => None,
            };
            match next {
                Some(found) => node = found,
                None => break,
            }
        }
        node
    }

    fn weight(&self) -> (usize, usize) {
        match &self.value {
            NodeValue::Scalar(scalar) => (1, scalar.text.len()),
            NodeValue::Sequence(items) => items.iter().fold((1, 0), |(nodes, bytes), item| {
                let (n, b) = item.weight();
                (nodes.saturating_add(n), bytes.saturating_add(b))
            }),
            NodeValue::Mapping(entries) => entries.iter().fold((1, 0), |(nodes, bytes), entry| {
                let (n, b) = entry.value.weight();
                (
                    nodes.saturating_add(n).saturating_add(1),
                    bytes.saturating_add(b).saturating_add(entry.key.len()),
                )
            }),
        }
    }
}

struct Anchored {
    node: Node,
    nodes: usize,
    bytes: usize,
}

struct Builder<'input> {
    parser: Parser<'input>,
    anchors: HashMap<String, Anchored>,
    aliases: usize,
    nodes: usize,
    bytes: usize,
}

pub(crate) fn child_key(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_owned()
    } else {
        format!("{path}.{key}")
    }
}

fn syntax(error: ParseError, path: &str) -> TreeProblem {
    TreeProblem::new(
        "pipeline_file.yaml_invalid",
        error.mark,
        path,
        format!(
            "The YAML is invalid: {}.",
            error.problem.trim_end_matches('.')
        ),
    )
}

fn core_tag(tag: Option<&str>, mark: Mark, path: &str) -> Result<Option<CoreTag>, TreeProblem> {
    let Some(tag) = tag else {
        return Ok(None);
    };
    if tag == "!" {
        return Ok(Some(CoreTag::NonSpecific));
    }
    let resolved = tag
        .strip_prefix(CORE_TAG_PREFIX)
        .and_then(|name| match name {
            "str" => Some(CoreTag::Str),
            "int" => Some(CoreTag::Int),
            "float" => Some(CoreTag::Float),
            "bool" => Some(CoreTag::Bool),
            "null" => Some(CoreTag::Null),
            "seq" => Some(CoreTag::Seq),
            "map" => Some(CoreTag::Map),
            _ => None,
        });
    resolved.map(Some).ok_or_else(|| {
        TreeProblem::new(
            "pipeline_file.yaml_tag_unsupported",
            mark,
            path,
            format!("The YAML tag `{tag}` is not supported; use plain values."),
        )
    })
}

impl<'input> Builder<'input> {
    fn next(&mut self, path: &str) -> Result<(Event, Mark), TreeProblem> {
        self.parser.next().map_err(|error| syntax(error, path))
    }

    fn count(
        &mut self,
        mark: Mark,
        path: &str,
        nodes: usize,
        bytes: usize,
    ) -> Result<(), TreeProblem> {
        self.nodes = self.nodes.saturating_add(nodes);
        self.bytes = self.bytes.saturating_add(bytes);
        if self.nodes > MAX_EXPANDED_NODES || self.bytes > MAX_EXPANDED_TEXT_BYTES {
            return Err(TreeProblem::new(
                "pipeline_file.yaml_expansion_too_large",
                mark,
                path,
                format!(
                    "Aliases expand this file beyond {MAX_EXPANDED_NODES} values or {MAX_EXPANDED_TEXT_BYTES} bytes of text."
                ),
            ));
        }
        Ok(())
    }

    fn remember(&mut self, anchor: Option<String>, node: &Node) {
        if let Some(anchor) = anchor {
            let (nodes, bytes) = node.weight();
            self.anchors.insert(
                anchor,
                Anchored {
                    node: node.clone(),
                    nodes,
                    bytes,
                },
            );
        }
    }

    fn node(
        &mut self,
        event: Event,
        mark: Mark,
        path: &str,
        depth: usize,
    ) -> Result<Node, TreeProblem> {
        match event {
            Event::Alias { anchor } => {
                self.aliases += 1;
                if self.aliases > MAX_ALIAS_EXPANSIONS {
                    return Err(TreeProblem::new(
                        "pipeline_file.yaml_alias_limit",
                        mark,
                        path,
                        format!("The file expands more than {MAX_ALIAS_EXPANSIONS} aliases."),
                    ));
                }
                let Some(anchored) = self.anchors.get(&anchor) else {
                    return Err(TreeProblem::new(
                        "pipeline_file.yaml_unknown_anchor",
                        mark,
                        path,
                        format!("The alias `*{anchor}` names no earlier anchor."),
                    ));
                };
                let (nodes, bytes) = (anchored.nodes, anchored.bytes);
                // The budget is checked before the copy is allocated.
                self.count(mark, path, nodes, bytes)?;
                let mut copy = self.anchors[&anchor].node.clone();
                copy.mark = mark;
                Ok(copy)
            }
            Event::Scalar {
                anchor,
                tag,
                value,
                style,
            } => {
                if value.len() > MAX_TEXT_BYTES {
                    return Err(TreeProblem::new(
                        "pipeline_file.text_too_long",
                        mark,
                        path,
                        format!("A text cannot exceed {MAX_TEXT_BYTES} bytes."),
                    ));
                }
                let tag = core_tag(tag.as_deref(), mark, path)?;
                if matches!(tag, Some(CoreTag::Seq | CoreTag::Map)) {
                    return Err(TreeProblem::new(
                        "pipeline_file.yaml_tag_mismatch",
                        mark,
                        path,
                        "A plain value cannot carry a list or mapping tag.",
                    ));
                }
                let scalar = Scalar {
                    text: value,
                    style,
                    tag,
                };
                check_scalar_tag(&scalar, mark, path)?;
                self.count(mark, path, 1, scalar.text.len())?;
                let node = Node {
                    mark,
                    value: NodeValue::Scalar(scalar),
                };
                self.remember(anchor, &node);
                Ok(node)
            }
            Event::SequenceStart { anchor, tag } => {
                if depth >= MAX_NESTING_DEPTH {
                    return Err(too_deep(mark, path));
                }
                if let Some(tag) = core_tag(tag.as_deref(), mark, path)?
                    && !matches!(tag, CoreTag::Seq | CoreTag::NonSpecific)
                {
                    return Err(tag_mismatch(mark, path));
                }
                self.count(mark, path, 1, 0)?;
                let mut items = Vec::new();
                loop {
                    let item_path = format!("{path}[{}]", items.len());
                    let (event, item_mark) = self.next(&item_path)?;
                    if event == Event::SequenceEnd {
                        break;
                    }
                    if items.len() == MAX_LIST_ITEMS {
                        return Err(TreeProblem::new(
                            "pipeline_file.list_too_large",
                            item_mark,
                            &item_path,
                            format!("A list cannot have more than {MAX_LIST_ITEMS} items."),
                        ));
                    }
                    items.push(self.node(event, item_mark, &item_path, depth + 1)?);
                }
                let node = Node {
                    mark,
                    value: NodeValue::Sequence(items),
                };
                self.remember(anchor, &node);
                Ok(node)
            }
            Event::MappingStart { anchor, tag } => {
                if depth >= MAX_NESTING_DEPTH {
                    return Err(too_deep(mark, path));
                }
                if let Some(tag) = core_tag(tag.as_deref(), mark, path)?
                    && !matches!(tag, CoreTag::Map | CoreTag::NonSpecific)
                {
                    return Err(tag_mismatch(mark, path));
                }
                self.count(mark, path, 1, 0)?;
                let mut entries: Vec<Entry> = Vec::new();
                let mut seen: HashMap<String, Mark> = HashMap::new();
                loop {
                    let (event, key_mark) = self.next(path)?;
                    let key = match event {
                        Event::MappingEnd => break,
                        Event::Scalar {
                            anchor: _,
                            tag,
                            value,
                            style,
                        } => {
                            let scalar = Scalar {
                                tag: core_tag(tag.as_deref(), key_mark, path)?,
                                text: value,
                                style,
                            };
                            key_text(scalar, key_mark, path)?
                        }
                        _ => {
                            return Err(TreeProblem::new(
                                "pipeline_file.yaml_key_not_text",
                                key_mark,
                                path,
                                "A mapping key must be plain text, not a list, mapping or alias.",
                            ));
                        }
                    };
                    let key_path = child_key(path, &key);
                    if let Some(first) = seen.get(&key) {
                        return Err(TreeProblem::new(
                            "pipeline_file.duplicate_key",
                            key_mark,
                            &key_path,
                            format!("`{key}` appears twice (first on line {}).", first.line),
                        ));
                    }
                    self.count(key_mark, &key_path, 1, key.len())?;
                    seen.insert(key.clone(), key_mark);
                    let (event, value_mark) = self.next(&key_path)?;
                    let value = self.node(event, value_mark, &key_path, depth + 1)?;
                    entries.push(Entry {
                        key,
                        key_mark,
                        value,
                    });
                }
                let node = Node {
                    mark,
                    value: NodeValue::Mapping(entries),
                };
                self.remember(anchor, &node);
                Ok(node)
            }
            Event::StreamStart
            | Event::StreamEnd
            | Event::DocumentStart
            | Event::DocumentEnd
            | Event::SequenceEnd
            | Event::MappingEnd => Err(TreeProblem::new(
                "pipeline_file.yaml_invalid",
                mark,
                path,
                "The YAML structure is incomplete.",
            )),
        }
    }
}

fn too_deep(mark: Mark, path: &str) -> TreeProblem {
    TreeProblem::new(
        "pipeline_file.yaml_too_deep",
        mark,
        path,
        format!("Lists and mappings cannot nest deeper than {MAX_NESTING_DEPTH} levels."),
    )
}

fn tag_mismatch(mark: Mark, path: &str) -> TreeProblem {
    TreeProblem::new(
        "pipeline_file.yaml_tag_mismatch",
        mark,
        path,
        "The YAML tag does not match the value it is on.",
    )
}

fn check_scalar_tag(scalar: &Scalar, mark: Mark, path: &str) -> Result<(), TreeProblem> {
    let plain = resolve_plain(&scalar.text);
    let fits = match scalar.tag {
        None | Some(CoreTag::Str | CoreTag::NonSpecific) => true,
        Some(CoreTag::Null) => matches!(plain, Resolved::Null),
        Some(CoreTag::Bool) => matches!(plain, Resolved::Bool(_)),
        Some(CoreTag::Int) => matches!(plain, Resolved::Int(_) | Resolved::UInt(_)),
        Some(CoreTag::Float) => matches!(
            plain,
            Resolved::Float(_) | Resolved::Int(_) | Resolved::UInt(_)
        ),
        Some(CoreTag::Seq | CoreTag::Map) => false,
    };
    if fits {
        Ok(())
    } else {
        Err(tag_mismatch(mark, path))
    }
}

fn key_text(scalar: Scalar, mark: Mark, path: &str) -> Result<String, TreeProblem> {
    if scalar.text.len() > MAX_TEXT_BYTES {
        return Err(TreeProblem::new(
            "pipeline_file.text_too_long",
            mark,
            path,
            format!("A key cannot exceed {MAX_TEXT_BYTES} bytes."),
        ));
    }
    check_scalar_tag(&scalar, mark, path)?;
    if matches!(scalar.resolve(), Resolved::Null) {
        return Err(TreeProblem::new(
            "pipeline_file.yaml_key_not_text",
            mark,
            path,
            "A mapping key cannot be empty or null.",
        ));
    }
    if scalar.style == ScalarStyle::Plain && scalar.tag.is_none() && scalar.text == "<<" {
        return Err(TreeProblem::new(
            "pipeline_file.yaml_merge_key",
            mark,
            path,
            "YAML merge keys (`<<`) are not supported; write the values out.",
        ));
    }
    Ok(scalar.text)
}

/// Reads one YAML document into a positioned tree, applying every `N98` structural limit.
/// The root must be a mapping.
pub(crate) fn build(input: &[u8]) -> Result<Node, TreeProblem> {
    let mut builder = Builder {
        parser: Parser::new(input),
        anchors: HashMap::new(),
        aliases: 0,
        nodes: 0,
        bytes: 0,
    };
    let start = Mark {
        index: 0,
        line: 1,
        column: 1,
    };
    let not_mapping = |mark: Mark| {
        TreeProblem::new(
            "pipeline_file.root_not_mapping",
            mark,
            "",
            "A pipeline file must be a YAML mapping at its top level.",
        )
    };
    let (event, _) = builder.next("")?;
    if event != Event::StreamStart {
        return Err(not_mapping(start));
    }
    let (event, mark) = builder.next("")?;
    if event != Event::DocumentStart {
        // An empty stream has no document at all.
        return Err(not_mapping(mark));
    }
    let (event, mark) = builder.next("")?;
    if !matches!(event, Event::MappingStart { .. }) {
        // The root kind is reported before any problem inside it.
        return Err(not_mapping(mark));
    }
    let root = builder.node(event, mark, "", 0)?;
    let (event, mark) = builder.next("")?;
    if event != Event::DocumentEnd {
        return Err(TreeProblem::new(
            "pipeline_file.yaml_invalid",
            mark,
            "",
            "The YAML document did not end where expected.",
        ));
    }
    let (event, mark) = builder.next("")?;
    match event {
        Event::StreamEnd => Ok(root),
        _ => Err(TreeProblem::new(
            "pipeline_file.yaml_multiple_documents",
            mark,
            "",
            "A pipeline file must hold exactly one YAML document.",
        )),
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    reason = "Tree unit tests feed fixed inputs and assert exact problems."
)]
mod tests {
    use super::*;

    fn problem(input: &str) -> TreeProblem {
        build(input.as_bytes()).unwrap_err()
    }

    #[test]
    fn plain_scalars_follow_the_core_schema() {
        assert_eq!(resolve_plain("~"), Resolved::Null);
        assert_eq!(resolve_plain(""), Resolved::Null);
        assert_eq!(resolve_plain("TRUE"), Resolved::Bool(true));
        assert_eq!(resolve_plain("yes"), Resolved::Text);
        assert_eq!(resolve_plain("12"), Resolved::Int(12));
        assert_eq!(resolve_plain("-12"), Resolved::Int(-12));
        assert_eq!(resolve_plain("0x1F"), Resolved::Int(31));
        assert_eq!(resolve_plain("0o17"), Resolved::Int(15));
        assert_eq!(
            resolve_plain("18446744073709551615"),
            Resolved::UInt(u64::MAX)
        );
        assert_eq!(resolve_plain("1.5e3"), Resolved::Float(1500.0));
        assert_eq!(resolve_plain(".5"), Resolved::Float(0.5));
        assert_eq!(resolve_plain("inf"), Resolved::Text);
        assert_eq!(resolve_plain("1_000"), Resolved::Text);
        assert_eq!(resolve_plain("rs"), Resolved::Text);
    }

    #[test]
    fn a_duplicate_key_at_any_depth_reports_its_second_line() {
        let input = "a:\n  b:\n    permissions: 1\n    other: 2\n    permissions: 3\n";
        let found = problem(input);
        assert_eq!(found.code, "pipeline_file.duplicate_key");
        assert_eq!(found.mark.line, 5);
        assert_eq!(found.path, "a.b.permissions");
        assert!(
            found.message.contains("first on line 3"),
            "{}",
            found.message
        );

        // Quoting does not make a different key.
        let found = problem("x: 1\n'x': 2\n");
        assert_eq!(
            (found.code, found.mark.line),
            ("pipeline_file.duplicate_key", 2)
        );
    }

    #[test]
    fn the_root_must_be_one_mapping_document() {
        assert_eq!(problem("").code, "pipeline_file.root_not_mapping");
        assert_eq!(problem("- a\n").code, "pipeline_file.root_not_mapping");
        assert_eq!(
            problem("just text\n").code,
            "pipeline_file.root_not_mapping"
        );
        let found = problem("a: 1\n---\nb: 2\n");
        assert_eq!(found.code, "pipeline_file.yaml_multiple_documents");
        assert_eq!(found.mark.line, 2);
    }

    #[test]
    fn lists_texts_and_depth_stop_at_their_ceilings() {
        let items = |count: usize| {
            let mut text = String::from("list:\n");
            for index in 0..count {
                text.push_str(&format!("  - {index}\n"));
            }
            text
        };
        assert!(build(items(MAX_LIST_ITEMS).as_bytes()).is_ok());
        let found = problem(&items(MAX_LIST_ITEMS + 1));
        assert_eq!(found.code, "pipeline_file.list_too_large");
        assert_eq!(found.mark.line, MAX_LIST_ITEMS + 2);

        let exact = format!("text: {}\n", "a".repeat(MAX_TEXT_BYTES));
        assert!(build(exact.as_bytes()).is_ok());
        let over = format!("a: 1\ntext: {}\n", "a".repeat(MAX_TEXT_BYTES + 1));
        let found = problem(&over);
        assert_eq!(
            (found.code, found.mark.line),
            ("pipeline_file.text_too_long", 2)
        );

        let deep = format!(
            "a: {}{}\n",
            "[".repeat(MAX_NESTING_DEPTH),
            "]".repeat(MAX_NESTING_DEPTH)
        );
        assert_eq!(problem(&deep).code, "pipeline_file.yaml_too_deep");
    }

    #[test]
    fn aliases_are_counted_and_bounded_before_they_are_copied() {
        let mut ok = String::from("base: &b x\nlist:\n");
        for _ in 0..MAX_ALIAS_EXPANSIONS {
            ok.push_str("  - *b\n");
        }
        assert!(build(ok.as_bytes()).is_ok());
        let mut over = String::from("base: &b x\nlist:\n");
        for _ in 0..=MAX_ALIAS_EXPANSIONS {
            over.push_str("  - *b\n");
        }
        let found = problem(&over);
        assert_eq!(found.code, "pipeline_file.yaml_alias_limit");
        // Line 1 holds the anchor, line 2 the key, and the 101st alias sits on line 103.
        assert_eq!(found.mark.line, 2 + MAX_ALIAS_EXPANSIONS + 1);

        // A billion-laughs chain stops on the size budget long before 100 aliases.
        let mut bomb =
            String::from("a: &a [\"xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\"]\n");
        let mut previous = 'a';
        for name in ['b', 'c', 'd', 'e', 'f', 'g', 'h', 'i', 'j'] {
            bomb.push_str(&format!(
                "{name}: &{name} [{}]\n",
                vec![format!("*{previous}"); 9].join(", ")
            ));
            previous = name;
        }
        assert_eq!(
            problem(&bomb).code,
            "pipeline_file.yaml_expansion_too_large"
        );

        assert_eq!(
            problem("a: *nope\n").code,
            "pipeline_file.yaml_unknown_anchor"
        );
        assert_eq!(
            problem("a: &x [*x]\n").code,
            "pipeline_file.yaml_unknown_anchor"
        );
    }

    #[test]
    fn keys_tags_and_merge_keys_are_strict() {
        assert_eq!(
            problem("? [a]\n: 1\n").code,
            "pipeline_file.yaml_key_not_text"
        );
        assert_eq!(problem("~: 1\n").code, "pipeline_file.yaml_key_not_text");
        assert_eq!(
            problem("base: &b {x: 1}\nc:\n  <<: *b\n").code,
            "pipeline_file.yaml_merge_key"
        );
        assert_eq!(
            problem("a: !custom 1\n").code,
            "pipeline_file.yaml_tag_unsupported"
        );
        assert_eq!(
            problem("a: !!binary aGk=\n").code,
            "pipeline_file.yaml_tag_unsupported"
        );
        assert_eq!(
            problem("a: !!int x\n").code,
            "pipeline_file.yaml_tag_mismatch"
        );
        assert!(build(b"a: !!str 12\nb: !!int 12\nc: !!map {x: 1}\n").is_ok());
    }

    #[test]
    fn locate_follows_paths_and_stops_at_the_deepest_written_node() {
        let root = build(b"agents:\n  - id: a\n    permissions:\n      readFiles: {}\n").unwrap();
        assert_eq!(root.locate("agents[0].permissions").mark.line, 4);
        assert_eq!(root.locate("agents[0].permissions.writeFiles").mark.line, 4);
        assert_eq!(root.locate("agents[0].id").mark.line, 2);
        assert_eq!(root.locate("").mark.line, 1);
    }
}
