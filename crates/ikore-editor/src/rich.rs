//! Markdown read as a page: the blocks and the inline styles the Workspace reader draws
//! (`N210`). `parse_markdown` keeps its plain form for the chat; this one keeps callouts, task
//! lists, tables, images, links, the diagrams and the line each block starts on.

use std::ops::Range;

use pulldown_cmark::{
    Alignment, BlockQuoteKind, CodeBlockKind, Event, HeadingLevel, LinkType, MetadataBlockKind,
    Options, Parser, Tag, TagEnd,
};

/// How one stretch of a text was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Style {
    pub strong: bool,
    pub emphasis: bool,
    pub code: bool,
    pub strike: bool,
}

/// A link of a text: where it is, and where it goes. `wiki` is a `[[Page]]` link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub range: Range<usize>,
    pub target: String,
    pub wiki: bool,
}

/// A text with its styles and links, in bytes of `text`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Rich {
    pub text: String,
    pub styles: Vec<(Range<usize>, Style)>,
    pub links: Vec<Link>,
}

impl Rich {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListItem {
    /// `- [ ]` and `- [x]` items.
    pub task: Option<bool>,
    /// Where the `[ ]` of a task is, in bytes of the source.
    pub at: usize,
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    FrontMatter(Vec<(String, String)>),
    Heading {
        level: u8,
        text: Rich,
        /// The GitHub-style anchor, for links inside the page.
        anchor: String,
        line: usize,
    },
    Paragraph {
        text: Rich,
        line: usize,
    },
    Code {
        language: String,
        code: String,
        line: usize,
    },
    /// A ```` ```mermaid ```` fence, drawn by the app.
    Diagram {
        source: String,
        line: usize,
    },
    Quote {
        blocks: Vec<Block>,
        line: usize,
    },
    /// `> [!NOTE]` and its family.
    Callout {
        kind: String,
        title: String,
        blocks: Vec<Block>,
        line: usize,
    },
    List {
        start: Option<u64>,
        items: Vec<ListItem>,
        line: usize,
    },
    Table {
        align: Vec<Align>,
        head: Vec<Rich>,
        rows: Vec<Vec<Rich>>,
        line: usize,
    },
    Image {
        alt: String,
        source: String,
        line: usize,
    },
    /// Pictures from the web that follow each other: named, never fetched.
    Badges {
        /// Their words and addresses.
        items: Vec<(String, String)>,
        line: usize,
    },
    Rule {
        line: usize,
    },
}

impl Block {
    pub fn line(&self) -> usize {
        match self {
            Self::FrontMatter(_) => 1,
            Self::Heading { line, .. }
            | Self::Paragraph { line, .. }
            | Self::Code { line, .. }
            | Self::Diagram { line, .. }
            | Self::Quote { line, .. }
            | Self::Callout { line, .. }
            | Self::List { line, .. }
            | Self::Table { line, .. }
            | Self::Image { line, .. }
            | Self::Badges { line, .. }
            | Self::Rule { line } => *line,
        }
    }
}

/// The source with the task whose `[ ]` is at byte `at` ticked, or cleared if it was.
pub fn toggle_task(source: &str, at: usize) -> Option<String> {
    let mark = source.as_bytes().get(at..at + 3)?;
    let next = match mark {
        b"[ ]" => "x",
        b"[x]" | b"[X]" => " ",
        _ => return None,
    };
    let mut out = source.to_owned();
    out.replace_range(at + 1..at + 2, next);
    Some(out)
}

/// The anchor GitHub gives a heading: lower case, spaces as dashes, punctuation left out.
pub fn anchor_of(title: &str) -> String {
    title
        .trim()
        .to_lowercase()
        .chars()
        .filter_map(|character| match character {
            ' ' => Some('-'),
            '-' | '_' => Some(character),
            other if other.is_alphanumeric() => Some(other),
            _ => None,
        })
        .collect()
}

pub fn parse_rich(source: &str) -> Vec<Block> {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_GFM
        | Options::ENABLE_WIKILINKS
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
    let events: Vec<(Event<'_>, Range<usize>)> = Parser::new_ext(source, options)
        .into_offset_iter()
        .collect();
    let lines = LineIndex::new(source);
    let mut reader = Reader {
        events: &events,
        at: 0,
        depth: 0,
        lines,
        source,
    };
    reader.blocks(None)
}

/// The 1-based line of a byte of the source.
struct LineIndex(Vec<usize>);

impl LineIndex {
    fn new(source: &str) -> Self {
        Self(
            std::iter::once(0)
                .chain(source.match_indices('\n').map(|(at, _)| at + 1))
                .collect(),
        )
    }

    fn line(&self, byte: usize) -> usize {
        self.0.partition_point(|start| *start <= byte)
    }
}

/// Quotes, lists and notes inside one another past this are read flat.
const DEEPEST: usize = 32;

struct Reader<'e, 'a> {
    events: &'e [(Event<'a>, Range<usize>)],
    at: usize,
    depth: usize,
    lines: LineIndex,
    source: &'e str,
}

impl<'a> Reader<'_, 'a> {
    fn peek(&self) -> Option<&Event<'a>> {
        self.events.get(self.at).map(|(event, _)| event)
    }

    fn line_here(&self) -> usize {
        self.events
            .get(self.at)
            .map_or(1, |(_, range)| self.lines.line(range.start))
    }

    /// The blocks up to the end of the tag `until` (which it consumes), or to the end.
    fn blocks(&mut self, until: Option<TagEnd>) -> Vec<Block> {
        self.depth += 1;
        let blocks = self.blocks_here(until);
        self.depth -= 1;
        blocks
    }

    fn blocks_here(&mut self, until: Option<TagEnd>) -> Vec<Block> {
        let mut blocks = Vec::new();
        while let Some(event) = self.peek() {
            let line = self.line_here();
            match event {
                Event::End(end) if Some(*end) == until => {
                    self.at += 1;
                    return blocks;
                }
                Event::Start(
                    Tag::BlockQuote(_) | Tag::List(_) | Tag::Item | Tag::FootnoteDefinition(_),
                ) if self.depth > DEEPEST => self.at += 1,
                Event::Start(Tag::Paragraph) => {
                    self.at += 1;
                    let (text, images) = self.inline(Some(TagEnd::Paragraph));
                    push_paragraph(&mut blocks, text, images, line);
                }
                Event::Start(Tag::Heading { level, .. }) => {
                    let level = heading_level(*level);
                    self.at += 1;
                    let (text, _) = self.inline(Some(TagEnd::Heading(match level {
                        1 => HeadingLevel::H1,
                        2 => HeadingLevel::H2,
                        3 => HeadingLevel::H3,
                        4 => HeadingLevel::H4,
                        5 => HeadingLevel::H5,
                        _ => HeadingLevel::H6,
                    })));
                    let anchor = anchor_of(&text.text);
                    blocks.push(Block::Heading {
                        level,
                        text,
                        anchor,
                        line,
                    });
                }
                Event::Start(Tag::BlockQuote(kind)) => {
                    let kind = *kind;
                    self.at += 1;
                    let inner = self.blocks(Some(TagEnd::BlockQuote(kind)));
                    let first = self.source.lines().nth(line - 1).unwrap_or_default();
                    blocks.push(quote_or_callout(kind, inner, first, line));
                }
                Event::Start(Tag::CodeBlock(kind)) => {
                    let language = match kind {
                        CodeBlockKind::Fenced(info) => info
                            .split_whitespace()
                            .next()
                            .unwrap_or_default()
                            .to_owned(),
                        CodeBlockKind::Indented => String::new(),
                    };
                    self.at += 1;
                    let code = self.text_until(TagEnd::CodeBlock);
                    blocks.push(if language.eq_ignore_ascii_case("mermaid") {
                        Block::Diagram { source: code, line }
                    } else {
                        Block::Code {
                            language,
                            code,
                            line,
                        }
                    });
                }
                Event::Start(Tag::List(start)) => {
                    let start = *start;
                    self.at += 1;
                    let items = self.list(start.is_some());
                    blocks.push(Block::List { start, items, line });
                }
                Event::Start(Tag::Table(alignments)) => {
                    let align = alignments
                        .iter()
                        .map(|alignment| match alignment {
                            Alignment::Center => Align::Center,
                            Alignment::Right => Align::Right,
                            Alignment::None | Alignment::Left => Align::Left,
                        })
                        .collect();
                    self.at += 1;
                    let (head, rows) = self.table();
                    blocks.push(Block::Table {
                        align,
                        head,
                        rows,
                        line,
                    });
                }
                Event::Start(Tag::MetadataBlock(MetadataBlockKind::YamlStyle)) => {
                    self.at += 1;
                    let text = self.text_until(TagEnd::MetadataBlock(MetadataBlockKind::YamlStyle));
                    blocks.push(Block::FrontMatter(front_matter(&text)));
                }
                Event::Rule => {
                    self.at += 1;
                    blocks.push(Block::Rule { line });
                }
                Event::Start(Tag::HtmlBlock) => {
                    self.at += 1;
                    self.skip_until(TagEnd::HtmlBlock);
                }
                Event::Start(Tag::FootnoteDefinition(label)) => {
                    let label = label.to_string();
                    self.at += 1;
                    let inner = self.blocks(Some(TagEnd::FootnoteDefinition));
                    blocks.push(Block::Callout {
                        kind: "footnote".into(),
                        title: label,
                        blocks: inner,
                        line,
                    });
                }
                Event::Start(Tag::DefinitionList | Tag::DefinitionListTitle) => {
                    self.at += 1;
                }
                Event::Start(Tag::Item) => {
                    // An item outside a list the walk did not start: read it as one.
                    let items = self.list(false);
                    blocks.push(Block::List {
                        start: None,
                        items,
                        line,
                    });
                }
                Event::Text(_)
                | Event::Code(_)
                | Event::Start(
                    Tag::Emphasis
                    | Tag::Strong
                    | Tag::Strikethrough
                    | Tag::Link { .. }
                    | Tag::Image { .. },
                )
                | Event::FootnoteReference(_)
                | Event::InlineMath(_)
                | Event::DisplayMath(_) => {
                    // The inline text of a tight list item, which has no paragraph.
                    let (text, images) = self.inline(None);
                    push_paragraph(&mut blocks, text, images, line);
                }
                _ => self.at += 1,
            }
        }
        blocks
    }

    fn list(&mut self, ordered: bool) -> Vec<ListItem> {
        let mut items = Vec::new();
        while let Some(event) = self.peek() {
            match event {
                Event::Start(Tag::Item) => {
                    self.at += 1;
                    let mut task = None;
                    let mut at = 0;
                    // A tight item starts with its marker; a loose one has it in a paragraph.
                    let marker_at = self.at
                        + usize::from(matches!(self.peek(), Some(Event::Start(Tag::Paragraph))));
                    if let Some((Event::TaskListMarker(done), range)) = self.events.get(marker_at) {
                        task = Some(*done);
                        at = range.start;
                        if marker_at == self.at {
                            self.at += 1;
                        }
                    }
                    let blocks = self.blocks(Some(TagEnd::Item));
                    items.push(ListItem { task, at, blocks });
                }
                Event::End(TagEnd::List(is_ordered)) if *is_ordered == ordered => {
                    self.at += 1;
                    break;
                }
                Event::End(TagEnd::List(_)) => {
                    self.at += 1;
                    break;
                }
                _ => self.at += 1,
            }
        }
        items
    }

    fn table(&mut self) -> (Vec<Rich>, Vec<Vec<Rich>>) {
        let mut head = Vec::new();
        let mut rows = Vec::new();
        let mut row = Vec::new();
        while let Some(event) = self.peek() {
            match event {
                Event::Start(Tag::TableCell) => {
                    self.at += 1;
                    let (text, _) = self.inline(Some(TagEnd::TableCell));
                    row.push(text);
                }
                Event::End(TagEnd::TableHead) => {
                    self.at += 1;
                    head = std::mem::take(&mut row);
                }
                Event::End(TagEnd::TableRow) => {
                    self.at += 1;
                    rows.push(std::mem::take(&mut row));
                }
                Event::End(TagEnd::Table) => {
                    self.at += 1;
                    break;
                }
                _ => self.at += 1,
            }
        }
        (head, rows)
    }

    /// Inline events up to `until`, or (for a tight item) up to the next block.
    fn inline(&mut self, until: Option<TagEnd>) -> (Rich, Vec<(String, String, usize)>) {
        let mut out = Rich::default();
        let mut images = Vec::new();
        let mut style = Style::default();
        let mut links: Vec<(usize, String, bool)> = Vec::new();
        while let Some(event) = self.peek() {
            match event {
                Event::End(end) if Some(*end) == until => {
                    self.at += 1;
                    break;
                }
                Event::Text(text) => push_styled(&mut out, text, style),
                Event::Code(text) => push_styled(
                    &mut out,
                    text,
                    Style {
                        code: true,
                        ..style
                    },
                ),
                Event::InlineMath(text) | Event::DisplayMath(text) => push_styled(
                    &mut out,
                    text,
                    Style {
                        code: true,
                        ..style
                    },
                ),
                Event::SoftBreak => push_styled(&mut out, " ", style),
                Event::HardBreak => push_styled(&mut out, "\n", style),
                Event::InlineHtml(html) => {
                    let lower = html.to_ascii_lowercase();
                    if lower.starts_with("<br") {
                        push_styled(&mut out, "\n", style);
                    }
                }
                Event::FootnoteReference(label) => {
                    push_styled(&mut out, &format!("[{label}]"), style);
                }
                Event::TaskListMarker(_) => {}
                Event::Start(Tag::Emphasis) => style.emphasis = true,
                Event::End(TagEnd::Emphasis) => style.emphasis = false,
                Event::Start(Tag::Strong) => style.strong = true,
                Event::End(TagEnd::Strong) => style.strong = false,
                Event::Start(Tag::Strikethrough) => style.strike = true,
                Event::End(TagEnd::Strikethrough) => style.strike = false,
                Event::Start(Tag::Link {
                    link_type,
                    dest_url,
                    ..
                }) => {
                    let wiki = matches!(link_type, LinkType::WikiLink { .. });
                    links.push((out.text.len(), dest_url.to_string(), wiki));
                }
                Event::End(TagEnd::Link) => {
                    if let Some((from, target, wiki)) = links.pop()
                        && from < out.text.len()
                    {
                        out.links.push(Link {
                            range: from..out.text.len(),
                            target,
                            wiki,
                        });
                    }
                }
                Event::Start(Tag::Image { dest_url, .. }) => {
                    let source = dest_url.to_string();
                    let line = self.line_here();
                    self.at += 1;
                    let alt = self.text_until(TagEnd::Image);
                    images.push((alt, source, line));
                    continue;
                }
                // A block starts: the tight item's text is over.
                Event::Start(_) | Event::Rule if until.is_none() => break,
                Event::End(_) if until.is_none() => break,
                _ => {}
            }
            self.at += 1;
        }
        (out, images)
    }

    fn text_until(&mut self, until: TagEnd) -> String {
        let mut text = String::new();
        while let Some(event) = self.peek() {
            match event {
                Event::End(end) if *end == until => {
                    self.at += 1;
                    break;
                }
                Event::Text(part) | Event::Code(part) => text.push_str(part),
                Event::SoftBreak | Event::HardBreak => text.push('\n'),
                _ => {}
            }
            self.at += 1;
        }
        text
    }

    fn skip_until(&mut self, until: TagEnd) {
        while let Some(event) = self.peek() {
            let done = matches!(event, Event::End(end) if *end == until);
            self.at += 1;
            if done {
                break;
            }
        }
    }
}

fn heading_level(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn push_styled(out: &mut Rich, text: &str, style: Style) {
    if text.is_empty() {
        return;
    }
    let from = out.text.len();
    out.text.push_str(text);
    if style == Style::default() {
        return;
    }
    if let Some((range, last)) = out.styles.last_mut()
        && *last == style
        && range.end == from
    {
        range.end = out.text.len();
    } else {
        out.styles.push((from..out.text.len(), style));
    }
}

/// A paragraph, with the images it holds after its words (or alone).
fn push_paragraph(
    blocks: &mut Vec<Block>,
    text: Rich,
    images: Vec<(String, String, usize)>,
    line: usize,
) {
    if !text.is_empty() {
        blocks.push(Block::Paragraph { text, line });
    }
    for (alt, source, line) in images {
        if source.starts_with("https://") || source.starts_with("http://") {
            match blocks.last_mut() {
                Some(Block::Badges { items, .. }) => items.push((alt, source)),
                _ => blocks.push(Block::Badges {
                    items: vec![(alt, source)],
                    line,
                }),
            }
        } else {
            blocks.push(Block::Image { alt, source, line });
        }
    }
}

fn quote_or_callout(
    kind: Option<BlockQuoteKind>,
    mut blocks: Vec<Block>,
    first: &str,
    line: usize,
) -> Block {
    if let Some(kind) = kind {
        let name = match kind {
            BlockQuoteKind::Note => "note",
            BlockQuoteKind::Tip => "tip",
            BlockQuoteKind::Important => "important",
            BlockQuoteKind::Warning => "warning",
            BlockQuoteKind::Caution => "caution",
        };
        return Block::Callout {
            kind: name.into(),
            title: String::new(),
            blocks,
            line,
        };
    }
    // `[!info] A title` and the other kinds Obsidian writes: the title ends with its line.
    let written = first
        .trim_start_matches(['>', ' '])
        .strip_prefix("[!")
        .and_then(|rest| rest.split_once(']'));
    match written {
        Some((kind, title)) => {
            let title = title.trim().to_owned();
            if let Some(Block::Paragraph { text, .. }) = blocks.first_mut() {
                // The paragraph carries the marker, the title and, on the next lines, the body.
                let words = text.text.find(']').map_or(0, |at| at + 1);
                let rest = text.text[words..].trim_start();
                let rest = rest
                    .strip_prefix(title.as_str())
                    .unwrap_or(rest)
                    .trim_start();
                let cut = text.text.len() - rest.len();
                cut_front(text, cut);
                if text.is_empty() {
                    blocks.remove(0);
                }
            }
            Block::Callout {
                kind: kind.to_ascii_lowercase(),
                title,
                blocks,
                line,
            }
        }
        None => Block::Quote { blocks, line },
    }
}

/// Takes the first `cut` bytes off a text, moving its styles and links with it.
fn cut_front(text: &mut Rich, cut: usize) {
    text.text.replace_range(..cut, "");
    let shift = |range: &mut Range<usize>| {
        range.start = range.start.saturating_sub(cut);
        range.end = range.end.saturating_sub(cut);
    };
    text.styles.iter_mut().for_each(|(range, _)| shift(range));
    text.links
        .iter_mut()
        .for_each(|link| shift(&mut link.range));
    text.styles.retain(|(range, _)| !range.is_empty());
    text.links.retain(|link| !link.range.is_empty());
}

/// The `key: value` lines of a front matter; a list or a nested value keeps its raw text.
fn front_matter(text: &str) -> Vec<(String, String)> {
    let mut fields: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        if let Some((key, value)) = line.split_once(':')
            && !line.starts_with([' ', '\t', '-'])
        {
            fields.push((
                key.trim().to_owned(),
                value.trim().trim_matches('"').to_owned(),
            ));
        } else if let Some((_, value)) = fields.last_mut() {
            let item = line.trim().trim_start_matches('-').trim();
            if !item.is_empty() {
                if !value.is_empty() {
                    value.push_str(", ");
                }
                value.push_str(item);
            }
        }
    }
    fields
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_task_is_ticked_in_its_own_line() {
        let source = "# Ação\r\n\r\n- [ ] one\r\n  - [x] inner\r\n\r\n> 1. [ ] quoted\r\n\r\n`- [ ] code`\r\n";
        fn tasks(blocks: &[Block], out: &mut Vec<(bool, usize)>) {
            for block in blocks {
                match block {
                    Block::List { items, .. } => {
                        for item in items {
                            out.extend(item.task.map(|done| (done, item.at)));
                            tasks(&item.blocks, out);
                        }
                    }
                    Block::Quote { blocks, .. } => tasks(blocks, out),
                    _ => {}
                }
            }
        }
        let mut found = Vec::new();
        tasks(&parse_rich(source), &mut found);
        assert_eq!(found.len(), 3);
        let mut text = source.to_owned();
        for (_, at) in &found {
            text = toggle_task(&text, *at).expect("a task");
        }
        assert_eq!(
            text,
            source
                .replace("- [ ] one", "- [x] one")
                .replace("[x] inner", "[ ] inner")
                .replace("[ ] quoted", "[x] quoted")
        );
        assert_eq!(toggle_task(source, 0), None);
        assert_eq!(toggle_task(source, source.len()), None);
    }

    #[test]
    fn remote_pictures_of_a_paragraph_become_one_row_of_badges() {
        let blocks = parse_rich(
            "[![License](https://img.shields.io/a)](LICENSE)\n![Rust](http://img.shields.io/b)\n![A shot](assets/shot.png)\n",
        );
        let Block::Badges { items, line: 1 } = &blocks[0] else {
            panic!("{blocks:?}");
        };
        let alts: Vec<_> = items.iter().map(|(alt, _)| alt.as_str()).collect();
        assert_eq!(alts, ["License", "Rust"]);
        assert!(matches!(&blocks[1], Block::Image { source, .. } if source == "assets/shot.png"));
        assert_eq!(blocks.len(), 2, "{blocks:?}");
    }

    #[test]
    fn a_hostile_nesting_stays_shallow() {
        let source = format!("{}deep\n", "> ".repeat(20_000));
        let blocks = parse_rich(&source);
        fn depth(blocks: &[Block]) -> usize {
            blocks
                .iter()
                .map(|block| match block {
                    Block::Quote { blocks, .. } | Block::Callout { blocks, .. } => {
                        1 + depth(blocks)
                    }
                    _ => 0,
                })
                .max()
                .unwrap_or(0)
        }
        assert!(depth(&blocks) <= 40, "{}", depth(&blocks));
    }

    #[test]
    fn a_page_keeps_its_callouts_tasks_tables_images_and_diagrams() {
        let blocks = parse_rich(
            "---\nstatus: accepted\ntags:\n  - a\n  - b\n---\n# Zoom the canvas\n\n> [!NOTE]\n> Native **Rust** with [GPUI](docs/gpui.md).\n\n- [x] done\n- [ ] open\n\n| a | b |\n|:--|--:|\n| 1 | `2` |\n\n![A shot](assets/shot.png)\n\n```mermaid\nflowchart LR\n  A --> B\n```\n\n```rust\nfn main() {}\n```\n",
        );
        assert!(matches!(&blocks[0], Block::FrontMatter(fields)
            if fields == &[("status".to_owned(), "accepted".to_owned()), ("tags".to_owned(), "a, b".to_owned())]));
        assert!(
            matches!(&blocks[1], Block::Heading { level: 1, anchor, line: 7, .. } if anchor == "zoom-the-canvas")
        );
        let Block::Callout {
            kind,
            blocks: inner,
            ..
        } = &blocks[2]
        else {
            panic!("{:?}", blocks[2]);
        };
        assert_eq!(kind, "note");
        let Block::Paragraph { text, .. } = &inner[0] else {
            panic!("{inner:?}");
        };
        assert_eq!(text.text, "Native Rust with GPUI.");
        assert_eq!(text.links[0].target, "docs/gpui.md");
        assert!(
            text.styles
                .iter()
                .any(|(range, style)| style.strong && &text.text[range.clone()] == "Rust")
        );
        let Block::List { items, .. } = &blocks[3] else {
            panic!("{:?}", blocks[3]);
        };
        assert_eq!(
            items.iter().map(|item| item.task).collect::<Vec<_>>(),
            [Some(true), Some(false)]
        );
        assert!(matches!(&blocks[4], Block::Table { align, head, rows, .. }
            if align == &[Align::Left, Align::Right] && head.len() == 2 && rows[0][1].text == "2"));
        assert!(
            matches!(&blocks[5], Block::Image { alt, source, .. } if alt == "A shot" && source == "assets/shot.png")
        );
        assert!(
            matches!(&blocks[6], Block::Diagram { source, .. } if source.starts_with("flowchart LR"))
        );
        assert!(matches!(&blocks[7], Block::Code { language, .. } if language == "rust"));
    }

    #[test]
    fn wiki_links_and_other_callouts_are_read() {
        let blocks = parse_rich("> [!info] Where it lives\n> See [[The canvas|the page]].\n");
        let Block::Callout {
            kind,
            title,
            blocks,
            ..
        } = &blocks[0]
        else {
            panic!("{blocks:?}");
        };
        assert_eq!((kind.as_str(), title.as_str()), ("info", "Where it lives"));
        let Block::Paragraph { text, .. } = &blocks[0] else {
            panic!("{blocks:?}");
        };
        assert_eq!(text.text, "See the page.");
        assert!(text.links[0].wiki);
        assert_eq!(text.links[0].target, "The canvas");
    }
}
