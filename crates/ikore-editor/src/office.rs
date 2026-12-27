//! Office documents (`docx`, `xlsx`, `pptx`) read for their words: headings, paragraphs, lists, tables and
//! sheets, in the same blocks a Markdown page is drawn from. The look of the document stays in
//! the app that made it.

use std::collections::HashMap;

use roxmltree::{Document, Node};

use crate::archive::{self, Entry};
use crate::rich::{Align, Block, Link, ListItem, Rich, Style, anchor_of};
use crate::tables::{Table, table_of};

/// The largest part of a document that is opened.
const PART: u64 = 16 * 1024 * 1024;
/// Blocks, rows and slides read at most.
const MOST_BLOCKS: usize = 20_000;
const MOST_TABLE_ROWS: usize = 2_000;
const MOST_COLUMNS: usize = 400;
const MOST_SLIDES: usize = 300;
const MOST_PARAGRAPHS_PER_SLIDE: usize = 500;
const MOST_SHEETS: usize = 64;
const MOST_SHARED_STRINGS: usize = 200_000;
/// Text accumulated inside a single paragraph or table cell at most.
const MOST_TEXT_BYTES: usize = 2 * 1024 * 1024;
/// Parts inside one another past this are left out.
const DEEPEST: usize = 32;

/// Whether the parts of an XML text are few enough inside one another to be read. The parser
/// goes one call deeper for each, and a text made for it would end the whole app.
#[must_use]
pub fn shallow(text: &str) -> bool {
    // Entities open inside one another, up to ten.
    let most = if text.contains("<!ENTITY") { 24 } else { 192 };
    let mut deep = 0_usize;
    let mut rest = text;
    while let Some(at) = rest.find('<') {
        rest = &rest[at + 1..];
        let skipped = [("!--", "-->"), ("![CDATA[", "]]>"), ("?", "?>")]
            .into_iter()
            .find(|(start, _)| rest.starts_with(start));
        if let Some((_, end)) = skipped {
            let Some(at) = rest.find(end) else {
                return true;
            };
            rest = &rest[at + end.len()..];
        } else if rest.starts_with('/') {
            deep = deep.saturating_sub(1);
        } else if !rest.starts_with('!') {
            let mut quote = None;
            let end = rest.bytes().position(|c| match quote {
                Some(open) => {
                    if c == open {
                        quote = None;
                    }
                    false
                }
                None if c == b'"' || c == b'\'' => {
                    quote = Some(c);
                    false
                }
                None => c == b'>',
            });
            let Some(end) = end else {
                return true;
            };
            if !rest[..end].ends_with('/') {
                deep += 1;
                if deep > most {
                    return false;
                }
            }
            rest = &rest[end..];
        }
    }
    true
}

fn parsed(text: &str) -> Option<Document<'_>> {
    if !shallow(text) {
        return None;
    }
    Document::parse(text).ok()
}

struct Package<'b> {
    bytes: &'b [u8],
    entries: Vec<Entry>,
}

impl<'b> Package<'b> {
    fn open(bytes: &'b [u8]) -> Option<Self> {
        Some(Self {
            bytes,
            entries: archive::entries(bytes)?,
        })
    }

    fn part(&self, name: &str) -> Option<String> {
        let entry = self.entries.iter().find(|entry| entry.name == name)?;
        String::from_utf8(archive::read(self.bytes, entry, PART)?).ok()
    }

    /// Where each `r:id` of a part goes.
    fn relations(&self, name: &str) -> HashMap<String, String> {
        let Some(text) = self.part(name) else {
            return HashMap::new();
        };
        let Some(xml) = parsed(&text) else {
            return HashMap::new();
        };
        xml.root_element()
            .children()
            .filter_map(|node| {
                Some((
                    node.attribute("Id")?.to_owned(),
                    node.attribute("Target")?.to_owned(),
                ))
            })
            .collect()
    }
}

fn child<'a, 'i>(node: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    node.children()
        .find(|child| child.tag_name().name() == name)
}

/// An attribute by its local name, whatever its namespace.
fn attribute<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.attributes()
        .find(|attribute| attribute.name() == name)
        .map(|attribute| attribute.value())
}

fn on(node: Option<Node<'_, '_>>) -> bool {
    node.is_some_and(|node| !matches!(attribute(node, "val"), Some("0" | "false" | "none")))
}

// ------------------------------------------------------------------ Word

struct Word {
    relations: HashMap<String, String>,
    /// The heading level of each paragraph style.
    levels: HashMap<String, u8>,
    /// Whether a list numbers its items, by list and depth.
    numbered: HashMap<(String, String), bool>,
}

pub fn document(bytes: &[u8]) -> Option<Vec<Block>> {
    let package = Package::open(bytes)?;
    let text = package.part("word/document.xml")?;
    let xml = parsed(&text)?;
    let word = Word {
        relations: package.relations("word/_rels/document.xml.rels"),
        levels: styles(&package),
        numbered: numbering(&package),
    };
    let body = xml
        .descendants()
        .find(|node| node.tag_name().name() == "body")?;
    let mut blocks = Vec::new();
    word.blocks(body, 0, &mut blocks);
    Some(blocks)
}

fn styles(package: &Package<'_>) -> HashMap<String, u8> {
    let mut levels = HashMap::new();
    let Some(text) = package.part("word/styles.xml") else {
        return levels;
    };
    let Some(xml) = parsed(&text) else {
        return levels;
    };
    for style in xml
        .descendants()
        .filter(|node| node.tag_name().name() == "style")
    {
        let Some(id) = attribute(style, "styleId") else {
            continue;
        };
        let outline = child(style, "pPr")
            .and_then(|p| child(p, "outlineLvl"))
            .and_then(|level| attribute(level, "val")?.parse::<u8>().ok())
            .filter(|level| *level < 6)
            .map(|level| level + 1);
        let named = child(style, "name")
            .and_then(|name| attribute(name, "val"))
            .and_then(|name| match name.to_ascii_lowercase().as_str() {
                "title" => Some(1),
                name => name.strip_prefix("heading ")?.parse::<u8>().ok(),
            });
        if let Some(level) = named.or(outline) {
            levels.insert(id.to_owned(), level.clamp(1, 6));
        }
    }
    levels
}

fn numbering(package: &Package<'_>) -> HashMap<(String, String), bool> {
    let mut numbered = HashMap::new();
    let Some(text) = package.part("word/numbering.xml") else {
        return numbered;
    };
    let Some(xml) = parsed(&text) else {
        return numbered;
    };
    let mut kinds: HashMap<(&str, &str), bool> = HashMap::new();
    for list in xml
        .descendants()
        .filter(|node| node.tag_name().name() == "abstractNum")
    {
        let Some(id) = attribute(list, "abstractNumId") else {
            continue;
        };
        for level in list
            .children()
            .filter(|node| node.tag_name().name() == "lvl")
        {
            if let (Some(depth), Some(format)) = (
                attribute(level, "ilvl"),
                child(level, "numFmt").and_then(|format| attribute(format, "val")),
            ) {
                kinds.insert((id, depth), format != "bullet");
            }
        }
    }
    for number in xml
        .descendants()
        .filter(|node| node.tag_name().name() == "num")
    {
        let (Some(id), Some(of)) = (
            attribute(number, "numId"),
            child(number, "abstractNumId").and_then(|of| attribute(of, "val")),
        ) else {
            continue;
        };
        for ((list, depth), kind) in &kinds {
            if *list == of {
                numbered.insert((id.to_owned(), (*depth).to_owned()), *kind);
            }
        }
    }
    numbered
}

impl Word {
    fn blocks(&self, body: Node<'_, '_>, deep: usize, blocks: &mut Vec<Block>) {
        for node in body.children() {
            if blocks.len() >= MOST_BLOCKS {
                return;
            }
            match node.tag_name().name() {
                "p" => self.paragraph(node, blocks),
                "tbl" => blocks.push(self.table(node)),
                // Content controls hold paragraphs of their own.
                "sdt" => {
                    if deep < DEEPEST
                        && let Some(content) = child(node, "sdtContent")
                    {
                        self.blocks(content, deep + 1, blocks);
                    }
                }
                _ => {}
            }
        }
    }

    fn paragraph(&self, node: Node<'_, '_>, blocks: &mut Vec<Block>) {
        let text = self.text(node);
        if text.is_empty() {
            return;
        }
        let about = child(node, "pPr");
        let level = about
            .and_then(|p| child(p, "pStyle"))
            .and_then(|style| self.levels.get(attribute(style, "val")?).copied());
        if let Some(level) = level {
            blocks.push(Block::Heading {
                level,
                anchor: anchor_of(&text.text),
                text,
                line: 0,
            });
            return;
        }
        let list = about.and_then(|p| child(p, "numPr")).and_then(|list| {
            Some((
                attribute(child(list, "numId")?, "val")?.to_owned(),
                child(list, "ilvl")
                    .and_then(|depth| attribute(depth, "val"))
                    .unwrap_or("0")
                    .to_owned(),
            ))
        });
        let Some((id, depth)) = list else {
            blocks.push(Block::Paragraph { text, line: 0 });
            return;
        };
        let deep = depth.parse::<usize>().unwrap_or(0).min(8);
        let numbered = self.numbered.get(&(id, depth)).copied().unwrap_or(false);
        push_item(blocks, text, deep, numbered);
    }

    fn text(&self, paragraph: Node<'_, '_>) -> Rich {
        let mut out = Rich::default();
        self.runs(paragraph, 0, &mut out);
        out
    }

    fn runs(&self, node: Node<'_, '_>, deep: usize, out: &mut Rich) {
        if deep > DEEPEST || out.text.len() >= MOST_TEXT_BYTES {
            return;
        }
        for part in node.children() {
            if out.text.len() >= MOST_TEXT_BYTES {
                return;
            }
            match part.tag_name().name() {
                "r" => {
                    let about = child(part, "rPr");
                    let has = |name| on(about.and_then(|about| child(about, name)));
                    let from = out.text.len();
                    for piece in part.children() {
                        if out.text.len() >= MOST_TEXT_BYTES {
                            break;
                        }
                        match piece.tag_name().name() {
                            "t" => out.text.push_str(piece.text().unwrap_or_default()),
                            "tab" => out.text.push(' '),
                            "br" | "cr" => out.text.push('\n'),
                            "noBreakHyphen" => out.text.push('-'),
                            _ => {}
                        }
                    }
                    let style = Style {
                        strong: has("b"),
                        emphasis: has("i"),
                        strike: has("strike"),
                        code: false,
                    };
                    if style != Style::default() && from < out.text.len() {
                        out.styles.push((from..out.text.len(), style));
                    }
                }
                "hyperlink" => {
                    let from = out.text.len();
                    self.runs(part, deep + 1, out);
                    let target = attribute(part, "id")
                        .and_then(|id| self.relations.get(id))
                        .cloned();
                    if let Some(target) = target
                        && from < out.text.len()
                    {
                        out.links.push(Link {
                            range: from..out.text.len(),
                            target,
                            wiki: false,
                        });
                    }
                }
                // Deleted text is not in the document any more.
                "del" | "pPr" => {}
                "ins" | "smartTag" | "sdt" | "sdtContent" => self.runs(part, deep + 1, out),
                _ => {}
            }
        }
    }

    fn table(&self, node: Node<'_, '_>) -> Block {
        let mut rows: Vec<Vec<Rich>> = node
            .children()
            .filter(|row| row.tag_name().name() == "tr")
            .take(MOST_TABLE_ROWS)
            .map(|row| {
                row.children()
                    .filter(|cell| cell.tag_name().name() == "tc")
                    .take(MOST_COLUMNS)
                    .map(|cell| self.cell(cell))
                    .collect()
            })
            .collect();
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
        rows.iter_mut()
            .for_each(|row| row.resize_with(columns, Rich::default));
        let head = if rows.is_empty() {
            Vec::new()
        } else {
            rows.remove(0)
        };
        Block::Table {
            align: vec![Align::Left; columns],
            head,
            rows,
            line: 0,
        }
    }

    fn cell(&self, cell: Node<'_, '_>) -> Rich {
        let mut out = Rich::default();
        for paragraph in cell
            .descendants()
            .filter(|node| node.tag_name().name() == "p")
        {
            if !out.text.is_empty() {
                out.text.push('\n');
            }
            self.runs(paragraph, 0, &mut out);
        }
        out
    }
}

/// Adds an item to the list that is open, as deep as it says.
fn push_item(blocks: &mut Vec<Block>, text: Rich, deep: usize, numbered: bool) {
    if deep > 0
        && let Some(Block::List { items, .. }) = blocks.last_mut()
        && let Some(last) = items.last_mut()
    {
        push_item(&mut last.blocks, text, deep - 1, numbered);
        return;
    }
    let item = ListItem {
        task: None,
        at: 0,
        blocks: vec![Block::Paragraph { text, line: 0 }],
    };
    match blocks.last_mut() {
        Some(Block::List { items, start, .. }) if start.is_some() == numbered => items.push(item),
        _ => blocks.push(Block::List {
            start: numbered.then_some(1),
            items: vec![item],
            line: 0,
        }),
    }
}

// ------------------------------------------------------------------ PowerPoint

/// The words of each slide, its first text as its title, and its notes.
pub fn slides(bytes: &[u8]) -> Option<Vec<Block>> {
    let package = Package::open(bytes)?;
    let number = |name: &str| -> Option<usize> {
        name.strip_prefix("ppt/slides/slide")?
            .strip_suffix(".xml")?
            .parse()
            .ok()
    };
    let mut names: Vec<(usize, String)> = package
        .entries
        .iter()
        .filter_map(|entry| Some((number(&entry.name)?, entry.name.clone())))
        .collect();
    names.sort_unstable();
    let mut blocks = Vec::new();
    for (at, (number, name)) in names.iter().take(MOST_SLIDES).enumerate() {
        let text = package.part(name)?;
        let xml = parsed(&text)?;
        let mut lines = paragraphs(&xml).into_iter();
        let title = lines
            .next()
            .map_or_else(|| "No text".to_owned(), |(_, title)| title);
        if at > 0 {
            blocks.push(Block::Rule { line: 0 });
        }
        blocks.push(Block::Heading {
            level: 2,
            anchor: anchor_of(&title),
            text: Rich::plain(format!("{}. {title}", at + 1)),
            line: 0,
        });
        for (deep, line) in lines {
            push_item(&mut blocks, Rich::plain(line), deep, false);
        }
        let notes = package.part(&format!("ppt/notesSlides/notesSlide{number}.xml"));
        if let Some(notes) = notes
            && let Some(xml) = parsed(&notes)
        {
            let said: Vec<String> = paragraphs(&xml)
                .into_iter()
                .map(|(_, line)| line)
                // The number of the slide is a text of the notes too.
                .filter(|line| line.parse::<usize>().is_err())
                .collect();
            if !said.is_empty() {
                blocks.push(Block::Callout {
                    kind: "info".into(),
                    title: "Speaker notes".into(),
                    blocks: said
                        .into_iter()
                        .map(|line| Block::Paragraph {
                            text: Rich::plain(line),
                            line: 0,
                        })
                        .collect(),
                    line: 0,
                });
            }
        }
        if blocks.len() >= MOST_BLOCKS {
            break;
        }
    }
    (!blocks.is_empty()).then_some(blocks)
}

/// The paragraphs of a slide that say something, and how deep each is.
fn paragraphs(xml: &Document<'_>) -> Vec<(usize, String)> {
    xml.descendants()
        .filter(|node| node.tag_name().name() == "p")
        .filter_map(|node| {
            let deep = child(node, "pPr")
                .and_then(|about| attribute(about, "lvl")?.parse::<usize>().ok())
                .unwrap_or(0)
                .min(8);
            let words: String = node
                .descendants()
                .filter(|node| node.tag_name().name() == "t")
                .filter_map(|node| node.text())
                .collect();
            let words = words.trim();
            (!words.is_empty()).then(|| (deep, words.to_owned()))
        })
        .take(MOST_PARAGRAPHS_PER_SLIDE)
        .collect()
}

// ------------------------------------------------------------------ Excel

/// The sheets of a workbook in their order: the values, as they were last calculated.
pub fn sheets(bytes: &[u8], limit: usize) -> Option<Vec<(String, Table)>> {
    let package = Package::open(bytes)?;
    let book = package.part("xl/workbook.xml")?;
    let book = parsed(&book)?;
    let relations = package.relations("xl/_rels/workbook.xml.rels");
    let shared = shared_words(&package);
    let dates = date_styles(&package);
    let mut out = Vec::new();
    for sheet in book
        .descendants()
        .filter(|node| node.tag_name().name() == "sheet")
        .take(MOST_SHEETS)
    {
        let name = attribute(sheet, "name").unwrap_or("Sheet").to_owned();
        let Some(target) = attribute(sheet, "id").and_then(|id| relations.get(id)) else {
            continue;
        };
        let part = match target.strip_prefix('/') {
            Some(whole) => whole.to_owned(),
            None => format!("xl/{target}"),
        };
        let Some(text) = package.part(&part) else {
            continue;
        };
        let Some(xml) = parsed(&text) else {
            continue;
        };
        out.push((name, sheet_table(&xml, &shared, &dates, limit)));
    }
    (!out.is_empty()).then_some(out)
}

fn shared_words(package: &Package<'_>) -> Vec<String> {
    let Some(text) = package.part("xl/sharedStrings.xml") else {
        return Vec::new();
    };
    let Some(xml) = parsed(&text) else {
        return Vec::new();
    };
    xml.root_element()
        .children()
        .filter(|node| node.tag_name().name() == "si")
        .take(MOST_SHARED_STRINGS)
        .map(|node| {
            node.descendants()
                // How a word is read aloud is not in the cell.
                .filter(|node| {
                    node.tag_name().name() == "t"
                        && !node.ancestors().any(|up| up.tag_name().name() == "rPh")
                })
                .filter_map(|node| node.text())
                .collect()
        })
        .collect()
}

/// Whether each cell style shows a number as a date.
fn date_styles(package: &Package<'_>) -> Vec<bool> {
    let Some(text) = package.part("xl/styles.xml") else {
        return Vec::new();
    };
    let Some(xml) = parsed(&text) else {
        return Vec::new();
    };
    let own: HashMap<&str, bool> = xml
        .descendants()
        .filter(|node| node.tag_name().name() == "numFmt")
        .filter_map(|node| {
            let code = attribute(node, "formatCode")?.to_ascii_lowercase();
            // Colours and words in a format are not dates.
            let mut bare = String::new();
            let mut inside = None;
            for c in code.chars() {
                match (inside, c) {
                    (None, '"') => inside = Some('"'),
                    (None, '[') => inside = Some(']'),
                    (Some(end), c) if c == end => inside = None,
                    (None, c) => bare.push(c),
                    _ => {}
                }
            }
            let date = bare.contains('y') || bare.contains('d') || bare.contains("mm");
            Some((attribute(node, "numFmtId")?, date))
        })
        .collect();
    xml.descendants()
        .find(|node| node.tag_name().name() == "cellXfs")
        .map(|styles| {
            styles
                .children()
                .filter(|node| node.tag_name().name() == "xf")
                .map(|node| {
                    let id = attribute(node, "numFmtId").unwrap_or("0");
                    own.get(id).copied().unwrap_or_else(|| {
                        matches!(id.parse::<u32>(), Ok(14..=17 | 22 | 27..=36 | 50..=58))
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// `2026-12-25` from the days Excel counts.
fn date_words(serial: f64) -> Option<String> {
    if !(1.0..2_958_466.0).contains(&serial) {
        return None;
    }
    // Days since 1970, by the calendar that has the 29 February 1900 Excel believes in.
    let days = serial.floor() as i64 - 25_569;
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let of_era = shifted.rem_euclid(146_097);
    let year_of_era = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_part = (5 * of_year + 2) / 153;
    let day = of_year - (153 * month_part + 2) / 5 + 1;
    let month = if month_part < 10 {
        month_part + 3
    } else {
        month_part - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    let minutes = ((serial.fract() * 1_440.0).round() as i64).clamp(0, 1_439);
    Some(if minutes == 0 {
        format!("{year:04}-{month:02}-{day:02}")
    } else {
        format!(
            "{year:04}-{month:02}-{day:02} {:02}:{:02}",
            minutes / 60,
            minutes % 60
        )
    })
}

/// The column of `BC12`, from 0.
fn column_of(place: &str) -> Option<usize> {
    let letters = place.bytes().take_while(u8::is_ascii_alphabetic);
    let mut column = 0_usize;
    for letter in letters {
        column = column
            .saturating_mul(26)
            .saturating_add(usize::from(letter.to_ascii_uppercase() - b'A'))
            .saturating_add(1);
        if column > MOST_COLUMNS {
            return Some(MOST_COLUMNS);
        }
    }
    column.checked_sub(1)
}

fn sheet_table(xml: &Document<'_>, shared: &[String], dates: &[bool], limit: usize) -> Table {
    let mut rows: Vec<Vec<String>> = Vec::new();
    for row in xml
        .descendants()
        .filter(|node| node.tag_name().name() == "row")
        .take(limit.saturating_add(1))
    {
        let mut cells: Vec<String> = Vec::new();
        for cell in row.children().filter(|node| node.tag_name().name() == "c") {
            let at = attribute(cell, "r")
                .and_then(column_of)
                .unwrap_or(cells.len());
            if at >= MOST_COLUMNS {
                break;
            }
            let value = child(cell, "v")
                .and_then(|value| value.text())
                .unwrap_or("");
            let words = match attribute(cell, "t") {
                Some("s") => value
                    .parse::<usize>()
                    .ok()
                    .and_then(|at| shared.get(at).cloned())
                    .unwrap_or_default(),
                Some("inlineStr") => cell
                    .descendants()
                    .filter(|node| node.tag_name().name() == "t")
                    .filter_map(|node| node.text())
                    .collect(),
                Some("b") => if value == "1" { "TRUE" } else { "FALSE" }.to_owned(),
                _ => attribute(cell, "s")
                    .and_then(|style| dates.get(style.parse::<usize>().ok()?).copied())
                    .filter(|date| *date)
                    .and_then(|_| date_words(value.parse().ok()?))
                    .unwrap_or_else(|| value.to_owned()),
            };
            if cells.len() <= at {
                cells.resize(at + 1, String::new());
            }
            cells[at] = words;
        }
        rows.push(cells);
    }
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    rows.iter_mut()
        .for_each(|row| row.resize(columns, String::new()));
    table_of(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::pack;

    const W: &str = "xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" \
                     xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"";

    #[test]
    fn a_word_document_keeps_its_structure() {
        let body = format!(
            "<w:document {W}><w:body>\
             <w:p><w:pPr><w:pStyle w:val=\"Ttulo1\"/></w:pPr><w:r><w:t>Visão geral</w:t></w:r></w:p>\
             <w:p><w:r><w:t xml:space=\"preserve\">Um </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>texto</w:t></w:r>\
             <w:hyperlink r:id=\"r1\"><w:r><w:t> com link</w:t></w:r></w:hyperlink>\
             <w:del><w:r><w:delText>fora</w:delText></w:r></w:del></w:p>\
             <w:p><w:pPr><w:numPr><w:ilvl w:val=\"0\"/><w:numId w:val=\"3\"/></w:numPr></w:pPr><w:r><w:t>um</w:t></w:r></w:p>\
             <w:p><w:pPr><w:numPr><w:ilvl w:val=\"1\"/><w:numId w:val=\"3\"/></w:numPr></w:pPr><w:r><w:t>dentro</w:t></w:r></w:p>\
             <w:p><w:pPr><w:numPr><w:ilvl w:val=\"0\"/><w:numId w:val=\"3\"/></w:numPr></w:pPr><w:r><w:t>dois</w:t></w:r></w:p>\
             <w:tbl><w:tr><w:tc><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc></w:tr>\
             <w:tr><w:tc><w:p><w:r><w:t>1</w:t></w:r></w:p></w:tc></w:tr></w:tbl>\
             </w:body></w:document>"
        );
        let bytes = pack(&[
            ("word/document.xml", body.as_bytes()),
            (
                "word/_rels/document.xml.rels",
                b"<Relationships><Relationship Id=\"r1\" Target=\"https://ikore.dev\"/></Relationships>",
            ),
            (
                "word/styles.xml",
                format!("<w:styles {W}><w:style w:styleId=\"Ttulo1\"><w:name w:val=\"heading 1\"/></w:style></w:styles>").as_bytes(),
            ),
            (
                "word/numbering.xml",
                format!("<w:numbering {W}><w:abstractNum w:abstractNumId=\"7\"><w:lvl w:ilvl=\"0\"><w:numFmt w:val=\"decimal\"/></w:lvl><w:lvl w:ilvl=\"1\"><w:numFmt w:val=\"bullet\"/></w:lvl></w:abstractNum><w:num w:numId=\"3\"><w:abstractNumId w:val=\"7\"/></w:num></w:numbering>").as_bytes(),
            ),
        ]);
        let blocks = document(&bytes).expect("a document");
        assert!(
            matches!(&blocks[0], Block::Heading { level: 1, text, .. } if text.text == "Visão geral")
        );
        let Block::Paragraph { text, .. } = &blocks[1] else {
            panic!("{:?}", blocks[1]);
        };
        assert_eq!(text.text, "Um texto com link");
        assert!(text.styles[0].1.strong);
        assert_eq!(text.links[0].target, "https://ikore.dev");
        let Block::List { start, items, .. } = &blocks[2] else {
            panic!("{:?}", blocks[2]);
        };
        assert_eq!((*start, items.len()), (Some(1), 2));
        assert!(matches!(
            &items[0].blocks[1],
            Block::List { start: None, .. }
        ));
        assert!(matches!(&blocks[3], Block::Table { head, rows, .. }
            if head[1].text == "B" && rows[0].len() == 2));
        assert_eq!(document(b"not a zip"), None);
        // One made to be endless is refused, and a deep one is read as far as it makes sense.
        let nested = |times: usize| {
            let text = format!(
                "<w:document {W}><w:body>{}<w:p><w:r><w:t>deep</w:t></w:r></w:p>{}</w:body></w:document>",
                "<w:sdt><w:sdtContent>".repeat(times),
                "</w:sdtContent></w:sdt>".repeat(times)
            );
            document(&pack(&[("word/document.xml", text.as_bytes())]))
        };
        assert_eq!(nested(30_000), None);
        assert_eq!(nested(60), Some(Vec::new()));
        assert_eq!(nested(4).map(|blocks| blocks.len()), Some(1));
    }

    #[test]
    fn only_what_is_open_counts_as_deep() {
        let wide = "<a b='>'><!-- <c> --><c/><![CDATA[<c>]]></a>".repeat(400);
        assert!(shallow(&format!("<?xml version='1.0'?><r>{wide}</r>")));
        assert!(!shallow(&"<g>".repeat(193)));
        assert!(!shallow(&format!(
            "<!DOCTYPE s [<!ENTITY a \"{}\">]><s/>",
            "<g>".repeat(30)
        )));
        assert!(shallow("<a <b \"no end"));
    }

    #[test]
    fn a_workbook_gives_its_sheets_with_their_values() {
        let bytes = pack(&[
            (
                "xl/workbook.xml",
                b"<workbook xmlns:r=\"r\"><sheets><sheet name=\"Budget\" r:id=\"a\"/><sheet name=\"Empty\" r:id=\"b\"/></sheets></workbook>",
            ),
            (
                "xl/_rels/workbook.xml.rels",
                b"<Relationships><Relationship Id=\"a\" Target=\"worksheets/sheet1.xml\"/><Relationship Id=\"b\" Target=\"/xl/worksheets/sheet2.xml\"/></Relationships>",
            ),
            (
                "xl/sharedStrings.xml",
                b"<sst><si><t>Screen</t></si><si><r><t>Work</t></r><r><t>space</t></r></si></sst>",
            ),
            (
                "xl/styles.xml",
                b"<styleSheet><cellXfs><xf numFmtId=\"0\"/><xf numFmtId=\"14\"/></cellXfs></styleSheet>",
            ),
            (
                "xl/worksheets/sheet1.xml",
                b"<worksheet><sheetData><row><c r=\"A1\" t=\"s\"><v>0</v></c><c r=\"C1\" t=\"inlineStr\"><is><t>When</t></is></c></row><row><c r=\"A2\" t=\"s\"><v>1</v></c><c r=\"B2\"><f>1+1</f><v>10.83</v></c><c r=\"C2\" s=\"1\"><v>46381</v></c></row></sheetData></worksheet>",
            ),
            ("xl/worksheets/sheet2.xml", b"<worksheet><sheetData/></worksheet>"),
        ]);
        let sheets = sheets(&bytes, 100).expect("a workbook");
        assert_eq!(sheets.len(), 2);
        let (name, table) = &sheets[0];
        assert_eq!(name, "Budget");
        assert_eq!(table.head, ["Screen", "", "When"]);
        assert_eq!(table.rows[0], ["Workspace", "10.83", "2026-12-25"]);
        assert_eq!(table.numbers, [false, true, false]);
        assert!(sheets[1].1.rows.is_empty());
        assert_eq!(date_words(36_526.5).as_deref(), Some("2000-01-01 12:00"));
    }

    #[test]
    fn slides_come_in_their_order_with_their_notes() {
        let slide = |words: &[(&str, &str)]| {
            let lines: String = words
                .iter()
                .map(|(deep, text)| {
                    format!("<a:p><a:pPr lvl=\"{deep}\"/><a:r><a:t>{text}</a:t></a:r></a:p>")
                })
                .collect();
            format!("<p:sld xmlns:p=\"p\" xmlns:a=\"a\">{lines}</p:sld>")
        };
        let (ten, two) = (
            slide(&[("0", "Last")]),
            slide(&[("0", "First"), ("0", "one"), ("1", "inside")]),
        );
        let notes = slide(&[("0", "Say hello"), ("0", "2")]);
        let bytes = pack(&[
            ("ppt/slides/slide10.xml", ten.as_bytes()),
            ("ppt/slides/slide2.xml", two.as_bytes()),
            ("ppt/notesSlides/notesSlide2.xml", notes.as_bytes()),
        ]);
        let blocks = slides(&bytes).expect("slides");
        let titles: Vec<&str> = blocks
            .iter()
            .filter_map(|block| match block {
                Block::Heading { text, .. } => Some(text.text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(titles, ["1. First", "2. Last"]);
        assert!(blocks.iter().any(|block| matches!(block,
            Block::Callout { blocks, .. } if blocks.len() == 1)));
    }

    #[test]
    fn malformed_or_pathological_office_files_fail_or_cap_safely() {
        // Corrupt or missing XML parts return None cleanly.
        assert!(document(&pack(&[("word/document.xml", b"<w:document><unclosed")])).is_none());
        assert!(document(&pack(&[("other.xml", b"<x/>")])).is_none());
        assert!(slides(&pack(&[("ppt/slides/slide1.xml", b"<p:sld><broken")])).is_none());
        assert!(sheets(&pack(&[("xl/workbook.xml", b"<workbook><broken")]), 100).is_none());

        // DTD / entity expansion payloads are rejected.
        let dtd = b"<!DOCTYPE x [<!ENTITY a \"boom\">]><w:document xmlns:w=\"w\"><w:body><w:p><w:r><w:t>&a;</w:t></w:r></w:p></w:body></w:document>";
        assert!(document(&pack(&[("word/document.xml", dtd)])).is_none());

        // Extreme Excel cell coordinates and usize::MAX row limit never overflow.
        let huge_col_sheet = pack(&[
            (
                "xl/workbook.xml",
                b"<workbook xmlns:r=\"r\"><sheets><sheet name=\"S\" r:id=\"a\"/></sheets></workbook>",
            ),
            (
                "xl/_rels/workbook.xml.rels",
                b"<Relationships><Relationship Id=\"a\" Target=\"worksheets/sheet1.xml\"/></Relationships>",
            ),
            (
                "xl/worksheets/sheet1.xml",
                b"<worksheet><sheetData><row><c r=\"A1\" t=\"inlineStr\"><is><t>ok</t></is></c><c r=\"ZZZZZZZZZZZZZZZZZZZZZZZZZZZ1\"><v>99</v></c></row></sheetData></worksheet>",
            ),
        ]);
        let parsed_sheets = sheets(&huge_col_sheet, usize::MAX).expect("valid sheet");
        assert_eq!(parsed_sheets.len(), 1);
        assert_eq!(parsed_sheets[0].1.head, ["ok"]);

        // Many duplicate sheet references are bounded to MOST_SHEETS.
        let sheet_tags: String = (0..MOST_SHEETS + 20)
            .map(|i| format!("<sheet name=\"S{i}\" r:id=\"a\"/>"))
            .collect();
        let many_sheets = pack(&[
            (
                "xl/workbook.xml",
                format!("<workbook xmlns:r=\"r\"><sheets>{sheet_tags}</sheets></workbook>")
                    .as_bytes(),
            ),
            (
                "xl/_rels/workbook.xml.rels",
                b"<Relationships><Relationship Id=\"a\" Target=\"worksheets/sheet1.xml\"/></Relationships>",
            ),
            (
                "xl/worksheets/sheet1.xml",
                b"<worksheet><sheetData><row><c r=\"A1\"><v>1</v></c></row></sheetData></worksheet>",
            ),
        ]);
        assert_eq!(
            sheets(&many_sheets, 10).expect("capped sheets").len(),
            MOST_SHEETS
        );

        // Huge Word tables are capped to MOST_TABLE_ROWS.
        let rows = "<w:tr><w:tc><w:p><w:r><w:t>x</w:t></w:r></w:p></w:tc></w:tr>"
            .repeat(MOST_TABLE_ROWS + 25);
        let big_table =
            format!("<w:document {W}><w:body><w:tbl>{rows}</w:tbl></w:body></w:document>");
        let blocks =
            document(&pack(&[("word/document.xml", big_table.as_bytes())])).expect("capped table");
        assert!(matches!(
            &blocks[0],
            Block::Table { rows, .. } if rows.len() == MOST_TABLE_ROWS - 1
        ));

        // Near-midnight Excel serial dates clamp cleanly to 23:59 instead of 24:00.
        assert_eq!(
            date_words(36_526.999_99).as_deref(),
            Some("2000-01-01 23:59")
        );
        assert_eq!(date_words(f64::NAN), None);
        assert_eq!(date_words(f64::INFINITY), None);
    }
}
