//! One file read into what a reader draws. Everything here is work that runs away from the
//! thread that draws: parsing, coloring, laying diagrams out.

use std::collections::HashMap;
use std::sync::Arc;

use ikore_core::workspace_reading::ProjectFile;
use ikore_editor::data::{DataError, DataFormat, Value, parse_data};
use ikore_editor::decode::{Encoding, decode};
use ikore_editor::highlight::{Language, Lines, highlight};
use ikore_editor::mermaid::{Diagram, layout};
use ikore_editor::outline::{Symbol, outline};
use ikore_editor::rich::{Block, parse_rich};
use ikore_editor::tables::{
    EnvLine, LogLevel, Table, delimiter_of, log_level, log_parts, parse_env, parse_table,
};
use ikore_editor::{archive, office, tables};

use super::{FileKey, Mode, Root};
use crate::icons::Icon;

/// Lines of a file colored at most; past it the text is plain.
const COLORED_LINES: usize = 60_000;
/// Rows of a table read at most.
const TABLE_ROWS: usize = 50_000;
/// Pages longer than this are read as their source.
const PAGE_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CardKind {
    Office,
    Font,
    Program,
}

/// Sheets of a workbook, or tables of a database, by name.
pub(crate) type Sheets = Arc<Vec<(String, Arc<Table>)>>;

impl CardKind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Office => "Office document",
            Self::Font => "Font",
            Self::Program => "Program",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Markdown,
    /// A Constellation of the Observatory.
    Note,
    Wiki,
    Code(Language),
    Data(DataFormat),
    OpenApi(DataFormat),
    Schema,
    /// A drawing the app keeps in the repository.
    Drawing,
    Csv,
    Env,
    Notebook,
    Log,
    Html,
    Svg,
    Image,
    Audio,
    Video,
    Pdf,
    /// A Word document, read as a page.
    Document,
    Slides,
    Workbook,
    Database,
    Font,
    Zip,
    Card(CardKind),
    Binary,
    Text,
}

impl Kind {
    /// The preference the chosen mode is kept under.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Markdown => "markdown",
            Self::Note => "note",
            Self::Wiki => "wiki",
            Self::Code(_) => "code",
            Self::Data(_) => "data",
            Self::OpenApi(_) => "openapi",
            Self::Schema => "schema",
            Self::Drawing => "drawing",
            Self::Csv => "csv",
            Self::Env => "env",
            Self::Notebook => "notebook",
            Self::Log => "log",
            Self::Html => "html",
            Self::Svg => "svg",
            Self::Image => "image",
            Self::Audio => "audio",
            Self::Video => "video",
            Self::Pdf => "pdf",
            Self::Document => "document",
            Self::Slides => "slides",
            Self::Workbook => "workbook",
            Self::Database => "database",
            Self::Font => "font",
            Self::Zip => "zip",
            Self::Card(_) => "card",
            Self::Binary => "binary",
            Self::Text => "text",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Markdown => "Markdown",
            Self::Note => "Observatory note",
            Self::Wiki => "Wiki page",
            Self::Code(Language::Rust) => "Rust",
            Self::Code(Language::Toml) => "TOML",
            Self::Code(Language::Python) => "Python",
            Self::Code(Language::Shell) => "Script",
            Self::Code(_) => "Code",
            Self::Data(DataFormat::Json) => "JSON",
            Self::Data(DataFormat::Yaml) => "YAML",
            Self::Data(DataFormat::Toml) => "TOML",
            Self::OpenApi(_) => "OpenAPI",
            Self::Schema => "JSON Schema",
            Self::Drawing => "Drawing",
            Self::Csv => "CSV",
            Self::Env => "Environment",
            Self::Notebook => "Notebook",
            Self::Log => "Log",
            Self::Html => "HTML",
            Self::Svg => "SVG",
            Self::Image => "Image",
            Self::Audio => "Audio",
            Self::Video => "Video",
            Self::Pdf => "PDF",
            Self::Document => "Word document",
            Self::Slides => "Presentation",
            Self::Workbook => "Workbook",
            Self::Database => "Database",
            Self::Font => "Font",
            Self::Zip => "ZIP",
            Self::Card(card) => card.label(),
            Self::Binary => "Binary",
            Self::Text => "Text",
        }
    }

    pub(crate) fn icon(self) -> Icon {
        match self {
            Self::Markdown => Icon::FileText,
            Self::Wiki => Icon::BookOpen,
            Self::Note => Icon::Star,
            Self::Code(Language::Toml) => Icon::Braces,
            Self::Code(_) | Self::Html | Self::Svg => Icon::CodeFile,
            Self::Data(_) | Self::OpenApi(_) | Self::Schema => Icon::Braces,
            Self::Csv | Self::Workbook => Icon::TableView,
            Self::Database => Icon::Database,
            Self::Slides => Icon::Picture,
            Self::Env => Icon::Key,
            Self::Drawing => Icon::Workflow,
            Self::Image => Icon::Picture,
            Self::Log => Icon::ScrollText,
            Self::Audio => Icon::Music,
            Self::Video => Icon::Film,
            Self::Zip => Icon::Package,
            Self::Font | Self::Card(CardKind::Font) => Icon::Letters,
            Self::Card(CardKind::Program) => Icon::Cpu,
            _ => Icon::FileText,
        }
    }

    /// The ways to look at this type, the formatted one first.
    pub(crate) fn modes(self) -> &'static [(Mode, &'static str)] {
        match self {
            Self::Markdown | Self::Note | Self::Wiki => {
                &[(Mode::Formatted, "Reading"), (Mode::Source, "Source")]
            }
            Self::Data(_) => &[(Mode::Formatted, "Tree"), (Mode::Source, "Source")],
            Self::OpenApi(_) => &[
                (Mode::Formatted, "Endpoints"),
                (Mode::Tree, "Tree"),
                (Mode::Source, "Source"),
            ],
            Self::Schema => &[
                (Mode::Formatted, "Schema"),
                (Mode::Tree, "Tree"),
                (Mode::Source, "Source"),
            ],
            Self::Drawing => &[
                (Mode::Formatted, "Drawing"),
                (Mode::Tree, "Tree"),
                (Mode::Source, "Source"),
            ],
            Self::Csv => &[(Mode::Formatted, "Table"), (Mode::Source, "Source")],
            Self::Notebook => &[(Mode::Formatted, "Cells"), (Mode::Source, "Source")],
            Self::Svg => &[(Mode::Formatted, "Picture"), (Mode::Source, "Source")],
            Self::Log => &[(Mode::Formatted, "Log"), (Mode::Source, "Source")],
            Self::Image => &[(Mode::Formatted, "View"), (Mode::Compare, "Compare")],
            _ => &[],
        }
    }

    pub(crate) fn editable(self) -> bool {
        !self.binary()
    }

    /// Its bytes are not text.
    pub(crate) fn binary(self) -> bool {
        matches!(
            self,
            Self::Image
                | Self::Audio
                | Self::Video
                | Self::Pdf
                | Self::Document
                | Self::Slides
                | Self::Workbook
                | Self::Database
                | Self::Font
                | Self::Zip
                | Self::Card(_)
                | Self::Binary
        )
    }
}

/// A Star of a note, as its callout writes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NoteStar {
    pub(crate) id: String,
    pub(crate) kind: String,
    pub(crate) text: String,
    /// `path::symbol` or `path:line`, the first one primary.
    pub(crate) coordinates: Vec<String>,
    /// `tested-by:: [[…]]` and the other lines, as written.
    pub(crate) lines: Vec<(String, String)>,
    /// The line of the callout, from 1.
    pub(crate) line: usize,
}

/// A coordinate split into its file and its symbol or line.
pub(crate) fn split_coordinate(coordinate: &str) -> (&str, Option<&str>) {
    let coordinate = coordinate.trim();
    let quoted = coordinate
        .find('"')
        .map_or(coordinate, |at| coordinate[..at].trim());
    match quoted.split_once("::") {
        Some((path, symbol)) => (path, Some(symbol)),
        None => match quoted.rsplit_once(':') {
            Some((path, line)) if line.parse::<usize>().is_ok() => (path, Some(line)),
            _ => (quoted, None),
        },
    }
}

/// The literal a coordinate looks for, when it says one.
pub(crate) fn literal_of(coordinate: &str) -> Option<&str> {
    let start = coordinate.find('"')?;
    let end = coordinate.rfind('"')?;
    (end > start).then(|| &coordinate[start + 1..end])
}

pub(crate) fn parse_stars(text: &str) -> Vec<NoteStar> {
    let mut stars: Vec<NoteStar> = Vec::new();
    let mut open = false;
    for (at, line) in text.lines().enumerate() {
        if let Some(rest) = line.strip_prefix("> [!star] ") {
            let (id, kind) = rest.split_once('·').unwrap_or((rest, ""));
            stars.push(NoteStar {
                id: id.trim().to_owned(),
                kind: kind.trim().to_owned(),
                text: String::new(),
                coordinates: Vec::new(),
                lines: Vec::new(),
                line: at + 1,
            });
            open = true;
            continue;
        }
        let Some(body) = line.strip_prefix('>') else {
            open = false;
            continue;
        };
        if !open {
            continue;
        }
        let body = body.trim();
        let Some(star) = stars.last_mut() else {
            continue;
        };
        if let Some(value) = body.strip_prefix("coordinates:") {
            star.coordinates.extend(
                value
                    .split(',')
                    .map(|c| c.trim().to_owned())
                    .filter(|c| !c.is_empty()),
            );
        } else if let Some(value) = body.strip_prefix("also:") {
            star.coordinates.extend(
                value
                    .split(',')
                    .map(|c| c.trim().to_owned())
                    .filter(|c| !c.is_empty()),
            );
        } else if let Some((kind, target)) = body.split_once("::") {
            if target.trim_start().starts_with("[[") {
                star.lines.push((
                    kind.trim().to_owned(),
                    target
                        .trim()
                        .trim_start_matches("[[")
                        .trim_end_matches("]]")
                        .to_owned(),
                ));
            } else if !body.is_empty() {
                push_word(&mut star.text, body);
            }
        } else if !body.is_empty() {
            push_word(&mut star.text, body);
        }
    }
    stars
}

fn push_word(text: &mut String, line: &str) {
    if !text.is_empty() {
        text.push(' ');
    }
    text.push_str(line);
}

pub(crate) struct Doc {
    pub(crate) key: FileKey,
    pub(crate) kind: Kind,
    pub(crate) size: u64,
    pub(crate) modified_ms: i64,
    pub(crate) revision: String,
    pub(crate) truncated: bool,
    pub(crate) bytes: Arc<Vec<u8>>,
    /// The text of a text file; empty for the rest.
    pub(crate) text: Arc<String>,
    pub(crate) encoding: Encoding,
    /// Where each line starts, in bytes of `text`.
    pub(crate) starts: Vec<usize>,
    /// The longest line, which measures the width of a long source.
    longest: usize,
    pub(crate) colors: Arc<Lines>,
    pub(crate) symbols: Arc<Vec<Symbol>>,
    pub(crate) blocks: Arc<Vec<Block>>,
    pub(crate) stars: Vec<NoteStar>,
    /// The diagrams of a page, by the line of their fence.
    pub(crate) diagrams: HashMap<usize, Arc<Diagram>>,
    pub(crate) value: Option<Arc<Value>>,
    pub(crate) broken: Option<DataError>,
    pub(crate) table: Option<Arc<Table>>,
    pub(crate) sheets: Sheets,
    pub(crate) font: Option<ikore_editor::font::About>,
    pub(crate) env: Vec<EnvLine>,
    pub(crate) zip: Arc<Vec<archive::Entry>>,
    /// Reason a best-effort preview (Office, font, archive) fell back to the card.
    pub(crate) preview_error: Option<&'static str>,
    pub(crate) image: Option<Arc<gpui::Image>>,
    pub(crate) pixels: Option<(u32, u32)>,
    /// What a card says of a file the app does not read.
    pub(crate) facts: Vec<String>,
    /// The lines of a log and the room its columns take, in letters.
    pub(crate) log: Arc<LogShape>,
}

/// The longest time and the longest name of a module that have a column. A line with a longer one
/// is drawn as it is written, or part of it would be out of sight.
const LOG_TIME: usize = 32;
const LOG_TARGET: usize = 40;

#[derive(Debug, Default)]
pub(crate) struct LogShape {
    pub(crate) lines: Vec<LogLine>,
    /// How many lines there are of each level.
    pub(crate) counts: [usize; 5],
    pub(crate) time: usize,
    pub(crate) target: usize,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct LogLine {
    pub(crate) level: LogLevel,
    /// Whether it is drawn in columns.
    pub(crate) columns: bool,
    /// Letters of its message, or of all of it when it has no columns.
    pub(crate) letters: usize,
}

impl LogShape {
    fn of<'a>(lines: impl Iterator<Item = &'a str>) -> Self {
        let mut shape = Self::default();
        for line in lines {
            let level = log_level(line);
            shape.counts[level as usize] += 1;
            let parts = log_parts(line).and_then(|parts| {
                let time = parts.time.len();
                let target = line[parts.target.clone()].chars().count();
                (time <= LOG_TIME && target <= LOG_TARGET).then_some((time, target, parts.message))
            });
            let (columns, letters) = match parts {
                Some((time, target, message)) => {
                    shape.time = shape.time.max(time);
                    shape.target = shape.target.max(target);
                    (true, line[message].chars().count())
                }
                None => (false, line.chars().count()),
            };
            shape.lines.push(LogLine {
                level,
                columns,
                letters,
            });
        }
        shape
    }
}

impl Doc {
    pub(crate) fn line_count(&self) -> usize {
        self.starts.len()
    }

    /// Line `at`, from 0, without its end.
    pub(crate) fn line(&self, at: usize) -> &str {
        let Some(&start) = self.starts.get(at) else {
            return "";
        };
        let end = self.starts.get(at + 1).map_or_else(
            || self.text.len() - usize::from(self.text.ends_with('\n')),
            |next| next - 1,
        );
        self.text[start..end.max(start)].trim_end_matches('\r')
    }

    pub(crate) fn longest_line(&self) -> usize {
        self.longest
    }
}

fn line_starts(text: &str) -> Vec<usize> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut starts = vec![0];
    starts.extend(
        text.match_indices('\n')
            .map(|(at, _)| at + 1)
            .filter(|&at| at < text.len()),
    );
    starts
}

fn extension(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    if name.starts_with('.') && !name[1..].contains('.') {
        return name[1..].to_ascii_lowercase();
    }
    name.rsplit_once('.')
        .map_or_else(String::new, |(_, ext)| ext.to_ascii_lowercase())
}

/// The type of a file, by its name and, for data, by what it says it is.
pub(crate) fn kind_of(key: &FileKey, bytes: &[u8]) -> Kind {
    let path = key.path.as_str();
    let ext = extension(path);
    if super::backend::is_environment(path) {
        return Kind::Env;
    }
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "tif" | "tiff" => {
            return Kind::Image;
        }
        "zip" | "vsix" | "jar" | "nupkg" => return Kind::Zip,
        "pdf" => return Kind::Pdf,
        "docx" | "docm" => return Kind::Document,
        "pptx" | "pptm" => return Kind::Slides,
        "xlsx" | "xlsm" => return Kind::Workbook,
        "db" | "sqlite" | "sqlite3" | "db3" => return Kind::Database,
        "doc" | "xls" | "ppt" | "odt" | "ods" | "odp" => {
            return Kind::Card(CardKind::Office);
        }
        "mp4" | "m4v" | "mov" | "webm" | "mkv" | "avi" | "wmv" => return Kind::Video,
        "mp3" | "wav" | "ogg" | "oga" | "opus" | "flac" | "m4a" | "aac" | "wma" => {
            return Kind::Audio;
        }
        "ttf" | "otf" => return Kind::Font,
        "woff" | "woff2" => return Kind::Card(CardKind::Font),
        "exe" | "dll" | "msi" | "so" | "dylib" => return Kind::Card(CardKind::Program),
        _ => {}
    }
    // Text in UTF-16 is full of zeros and says what it is.
    let wide = matches!(
        Encoding::of_mark(bytes),
        Some(Encoding::Utf16Le | Encoding::Utf16Be)
    );
    if !wide && bytes.iter().take(8_000).any(|&byte| byte == 0) {
        return Kind::Binary;
    }
    match ext.as_str() {
        "md" | "markdown" => match key.root {
            Root::Wiki => Kind::Wiki,
            _ if path.starts_with("observatory/") && !path.starts_with("observatory/.") => {
                Kind::Note
            }
            _ => Kind::Markdown,
        },
        "csv" | "tsv" => Kind::Csv,
        "html" | "htm" => Kind::Html,
        "svg" => Kind::Svg,
        "ipynb" => Kind::Notebook,
        "log" => Kind::Log,
        "txt" => Kind::Text,
        "jsonl" | "ndjson" => Kind::Data(DataFormat::Json),
        _ if DataFormat::of(path).is_some() => {
            let format = DataFormat::of(path).unwrap_or(DataFormat::Json);
            let head = String::from_utf8_lossy(&bytes[..bytes.len().min(4_000)]);
            // The drawings the app keeps in the repository.
            if path.ends_with(".ikore-canvas.json")
                || path.ends_with(".hvc-canvas.json")
                || path.starts_with(".hvc/drawings/")
            {
                Kind::Drawing
            } else if head.contains("\"openapi\"")
                || head.contains("\"swagger\"")
                || head
                    .lines()
                    .any(|line| line.starts_with("openapi:") || line.starts_with("swagger:"))
            {
                Kind::OpenApi(format)
            } else if head.contains("\"$schema\"") && head.contains("\"properties\"") {
                Kind::Schema
            } else if ext == "toml" {
                Kind::Code(Language::Toml)
            } else {
                Kind::Data(format)
            }
        }
        _ => match Language::of(path) {
            Language::Plain => Kind::Text,
            language => Kind::Code(language),
        },
    }
}

/// Reads a file into everything its reader needs.
pub(crate) fn read(key: FileKey, file: ProjectFile) -> Doc {
    let kind = kind_of(&key, &file.bytes);
    let truncated = file.truncated();
    let ProjectFile {
        bytes,
        size,
        modified_ms,
        revision,
    } = file;
    let binary = kind.binary();
    let (text, encoding) = if binary {
        (String::new(), Encoding::default())
    } else {
        decode(&bytes)
    };
    // What is read of the text does not see the mark of its encoding: spaces of its size for a
    // page, whose places count, and nothing for the others.
    let plain = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let starts = line_starts(&text);
    let language = match kind {
        Kind::Code(language) => language,
        Kind::Markdown | Kind::Note | Kind::Wiki => Language::Markdown,
        Kind::Html | Kind::Svg => Language::Html,
        Kind::Log => Language::Log,
        _ => Language::of(&key.path),
    };
    let colors = if starts.len() <= COLORED_LINES && !binary {
        highlight(language, &text)
    } else {
        Vec::new()
    };
    let symbols = if starts.len() <= COLORED_LINES && !binary {
        outline(language, &text)
    } else {
        Vec::new()
    };
    let page = matches!(kind, Kind::Markdown | Kind::Note | Kind::Wiki) && text.len() <= PAGE_BYTES;
    let mut preview_error = None;
    let blocks = match kind {
        _ if page && encoding == Encoding::Utf8Bom => parse_rich(&format!("   {plain}")),
        _ if page => parse_rich(&text),
        Kind::Document | Kind::Slides if truncated => {
            preview_error = Some("it is too large to preview here");
            Vec::new()
        }
        Kind::Document => match office::document(&bytes) {
            Some(blocks) if !blocks.is_empty() => blocks,
            Some(_) => {
                preview_error = Some("it has no readable text content to preview");
                Vec::new()
            }
            None => {
                preview_error =
                    Some("it is password-protected, damaged, or outside the basic preview limits");
                Vec::new()
            }
        },
        Kind::Slides => match office::slides(&bytes) {
            Some(blocks) if !blocks.is_empty() => blocks,
            Some(_) => {
                preview_error = Some("it has no readable text content to preview");
                Vec::new()
            }
            None => {
                preview_error =
                    Some("it is password-protected, damaged, or outside the basic preview limits");
                Vec::new()
            }
        },
        _ => Vec::new(),
    };
    let sheets: Sheets = Arc::new(match kind {
        Kind::Workbook if truncated => {
            preview_error = Some("it is too large to preview here");
            Vec::new()
        }
        Kind::Workbook => match office::sheets(&bytes, TABLE_ROWS) {
            Some(sheets) if !sheets.is_empty() => sheets
                .into_iter()
                .map(|(name, table)| (name, Arc::new(table)))
                .collect(),
            Some(_) => {
                preview_error = Some("it has no readable sheets to preview");
                Vec::new()
            }
            None => {
                preview_error =
                    Some("it is password-protected, damaged, or outside the basic preview limits");
                Vec::new()
            }
        },
        _ => Vec::new(),
    });
    let font = match kind {
        Kind::Font if truncated => {
            preview_error = Some("it is too large to preview here");
            None
        }
        Kind::Font => match ikore_editor::font::about(&bytes) {
            Some(about) => Some(about),
            None => {
                preview_error = Some("its letters could not be read");
                None
            }
        },
        _ => None,
    };
    let mut diagrams = HashMap::new();
    for block in &blocks {
        if let Block::Diagram { source, line } = block
            && let Some(diagram) = layout(source)
        {
            diagrams.insert(*line, Arc::new(diagram));
        }
    }
    let stars = if kind == Kind::Note {
        parse_stars(&text)
    } else {
        Vec::new()
    };
    let (value, broken) = match kind {
        Kind::Data(_) if key.path.ends_with(".jsonl") || key.path.ends_with(".ndjson") => {
            (Some(ikore_editor::data::parse_json_lines(plain)), None)
        }
        Kind::Data(format) | Kind::OpenApi(format) => match parse_data(format, plain) {
            Ok(value) => (Some(value), None),
            Err(error) => (None, Some(error)),
        },
        Kind::Schema | Kind::Drawing | Kind::Notebook => {
            match parse_data(DataFormat::Json, plain) {
                Ok(value) => (Some(value), None),
                Err(error) => (None, Some(error)),
            }
        }
        _ => (None, None),
    };
    let table = (kind == Kind::Csv).then(|| {
        let delimiter = if key.path.ends_with(".tsv") {
            '\t'
        } else {
            delimiter_of(plain)
        };
        Arc::new(parse_table(plain, delimiter, TABLE_ROWS))
    });
    let env: Vec<tables::EnvLine> = if kind == Kind::Env {
        parse_env(plain)
    } else {
        Vec::new()
    };
    let zip = match kind {
        Kind::Zip if truncated => {
            preview_error = Some("it is too large to list here");
            Vec::new()
        }
        Kind::Zip => match archive::entries(&bytes) {
            Some(entries) if !entries.is_empty() => entries,
            Some(_) => {
                preview_error = Some("this archive has no entries");
                Vec::new()
            }
            None => {
                preview_error = Some("it is damaged, ZIP64, or could not be listed");
                Vec::new()
            }
        },
        _ => Vec::new(),
    };
    let (image, pixels) = match kind {
        Kind::Image => picture(&bytes),
        Kind::Svg => svg_picture(&bytes),
        _ => (None, None),
    };
    let facts = match kind {
        Kind::Pdf => pdf_facts(&bytes),
        _ => Vec::new(),
    };
    let log = match kind {
        Kind::Log => LogShape::of(text.lines()),
        _ => LogShape::default(),
    };
    let longest = (0..starts.len())
        .max_by_key(|&at| starts.get(at + 1).copied().unwrap_or(text.len()) - starts[at])
        .unwrap_or(0);
    Doc {
        longest,
        key,
        kind,
        size,
        modified_ms,
        revision,
        truncated,
        bytes: Arc::new(bytes),
        text: Arc::new(text),
        encoding,
        starts,
        colors: Arc::new(colors),
        symbols: Arc::new(symbols),
        blocks: Arc::new(blocks),
        stars,
        diagrams,
        value: value.map(Arc::new),
        broken,
        table,
        sheets,
        font,
        env,
        zip: Arc::new(zip),
        preview_error,
        image,
        pixels,
        facts,
        log: Arc::new(log),
    }
}

/// Whether an SVG draws by itself. The renderer reads whatever file or address an SVG names,
/// a share of another machine included, so one that names any is only shown as its source.
pub(crate) fn svg_is_self_contained(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if lower.contains("<!doctype") || lower.contains("<!entity") {
        return false;
    }
    let mut rest = lower.as_str();
    while let Some(at) = rest.find("href") {
        rest = &rest[at + 4..];
        let Some(value) = rest.trim_start().strip_prefix('=') else {
            continue;
        };
        let Some(value) = value.trim_start().strip_prefix(['"', '\'']) else {
            return false;
        };
        let value = value.trim_start();
        let inline = [
            "#",
            "data:image/png",
            "data:image/jpeg",
            "data:image/gif",
            "data:image/webp",
        ];
        if !inline.iter().any(|start| value.starts_with(start)) {
            return false;
        }
    }
    true
}

/// A self-contained SVG GPUI paints, and the size of its view box.
fn svg_picture(bytes: &[u8]) -> (Option<Arc<gpui::Image>>, Option<(u32, u32)>) {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return (None, None);
    };
    if !svg_is_self_contained(text) || !ikore_editor::office::shallow(text) {
        return (None, None);
    }
    let size = text
        .split_once("viewBox=")
        .and_then(|(_, rest)| {
            let quote = rest.chars().next()?;
            rest[quote.len_utf8()..].split(quote).next()
        })
        .and_then(|view| {
            let mut sides = view
                .split([' ', ','])
                .filter(|part| !part.is_empty())
                .skip(2)
                .map(|side| side.parse::<f32>().ok().filter(|side| *side >= 1.0));
            Some((sides.next()??.ceil() as u32, sides.next()??.ceil() as u32))
        });
    let image = gpui::Image::from_bytes(gpui::ImageFormat::Svg, bytes.to_vec());
    (Some(Arc::new(image)), size)
}

/// A picture GPUI paints, and its size.
pub(crate) fn picture(bytes: &[u8]) -> (Option<Arc<gpui::Image>>, Option<(u32, u32)>) {
    let Ok(format) = image::guess_format(bytes) else {
        return (None, None);
    };
    let kind = match format {
        image::ImageFormat::Png => gpui::ImageFormat::Png,
        image::ImageFormat::Jpeg => gpui::ImageFormat::Jpeg,
        image::ImageFormat::Gif => gpui::ImageFormat::Gif,
        image::ImageFormat::WebP => gpui::ImageFormat::Webp,
        image::ImageFormat::Bmp => gpui::ImageFormat::Bmp,
        image::ImageFormat::Tiff => gpui::ImageFormat::Tiff,
        // The largest drawing of an icon, as the picture it is.
        image::ImageFormat::Ico => return icon_picture(bytes),
        _ => return (None, None),
    };
    let size = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()
        .and_then(|reader| reader.into_dimensions().ok());
    if size.is_none_or(too_large_a_picture) {
        return (None, size);
    }
    (
        Some(Arc::new(gpui::Image::from_bytes(kind, bytes.to_vec()))),
        size,
    )
}

/// Whether a picture is more than the graphics card takes, or than it is worth in memory: a
/// small file can hold a picture of gigabytes.
pub(crate) fn too_large_a_picture((width, height): (u32, u32)) -> bool {
    const SIDE: u32 = 16_384;
    const PIXELS: u64 = 120_000_000;
    width.max(height) > SIDE || u64::from(width) * u64::from(height) > PIXELS
}

/// The largest of the drawings an icon file holds.
fn icon_picture(bytes: &[u8]) -> (Option<Arc<gpui::Image>>, Option<(u32, u32)>) {
    let Ok(drawn) = image::load_from_memory_with_format(bytes, image::ImageFormat::Ico) else {
        return (None, None);
    };
    let size = (drawn.width(), drawn.height());
    let mut png = std::io::Cursor::new(Vec::new());
    if drawn.write_to(&mut png, image::ImageFormat::Png).is_err() {
        return (None, None);
    }
    let picture = gpui::Image::from_bytes(gpui::ImageFormat::Png, png.into_inner());
    (Some(Arc::new(picture)), Some(size))
}

/// The pages of a PDF, counted from its page objects.
fn pdf_facts(bytes: &[u8]) -> Vec<String> {
    let needle = b"/Type /Page";
    let compact = b"/Type/Page";
    let count = |needle: &[u8]| {
        bytes
            .windows(needle.len() + 1)
            .filter(|window| window.starts_with(needle) && window[needle.len()] != b's')
            .count()
    };
    let pages = count(needle) + count(compact);
    match pages {
        0 => Vec::new(),
        1 => vec!["1 page".to_owned()],
        pages => vec![format!("{pages} pages")],
    }
}

/// `1.6 KB`, `184 KB`, `2.4 MB`.
pub(crate) fn size_words(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        let kb = bytes as f64 / 1024.0;
        if kb < 10.0 {
            format!("{kb:.1} KB")
        } else {
            format!("{kb:.0} KB")
        }
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(text: &str) -> ProjectFile {
        ProjectFile {
            size: text.len() as u64,
            modified_ms: 0,
            revision: "r".into(),
            bytes: text.as_bytes().to_vec(),
        }
    }

    #[test]
    fn the_last_line_stops_before_the_final_newline() {
        for text in ["one\ntwo\n", "one\r\ntwo\r\n", "one\ntwo"] {
            let doc = read(FileKey::project("a.log"), file(text));
            assert_eq!(
                (doc.line_count(), doc.line(0), doc.line(1)),
                (2, "one", "two"),
                "{text:?}"
            );
        }
    }

    #[test]
    fn a_log_is_measured_whole_and_what_does_not_fit_has_no_columns() {
        let long = "ikore_core::pipeline_files::legacy_tests::kept";
        let mut text = "INFO ready\n".repeat(3_000);
        text.push_str("2026-12-03 09:14:02 WARN ikore::app slow\n");
        text.push_str(&format!("09:14:02 ERROR {long} failed\n"));
        text.push_str("    at main.rs:12\n");
        let doc = read(FileKey::project("a.log"), file(&text));
        assert_eq!(doc.log.lines.len(), doc.line_count());
        assert_eq!((doc.log.time, doc.log.target), (19, "ikore::app".len()));
        assert_eq!(
            doc.log.lines[3_000..]
                .iter()
                .map(|line| (line.columns, line.level))
                .collect::<Vec<_>>(),
            [
                (true, LogLevel::Warn),
                (false, LogLevel::Error),
                (false, LogLevel::Other)
            ]
        );
        assert_eq!(doc.log.counts, [1, 1, 3_000, 0, 1]);
        assert!(
            read(FileKey::project("a.rs"), file("fn a() {}"))
                .log
                .lines
                .is_empty()
        );
    }

    #[test]
    fn each_type_is_told_by_name_and_by_what_it_says() {
        let kind = |path: &str, text: &str| kind_of(&FileKey::project(path), text.as_bytes());
        assert_eq!(kind("README.md", ""), Kind::Markdown);
        assert_eq!(kind("observatory/components/a.md", ""), Kind::Note);
        assert_eq!(
            kind("api.yaml", "openapi: 3.0.0\n"),
            Kind::OpenApi(DataFormat::Yaml)
        );
        assert_eq!(
            kind("a.schema.json", "{\"$schema\":\"x\",\"properties\":{}}"),
            Kind::Schema
        );
        assert_eq!(kind(".hvc/drawings/a.json", "{}"), Kind::Drawing);
        assert_eq!(kind(".env", "A=1"), Kind::Env);
        assert_eq!(kind("a.bin", "a\0b"), Kind::Binary);
        assert_eq!(kind("src/lib.rs", "fn a() {}"), Kind::Code(Language::Rust));
    }

    #[test]
    fn an_svg_that_names_a_file_or_an_address_is_not_drawn() {
        let drawn = |body: &str| svg_is_self_contained(&format!("<svg>{body}</svg>"));
        assert!(drawn(
            "<use href=\"#a\"/><image href=\"data:image/png;base64,AA\"/>"
        ));
        for bad in [
            "<image href=\"\\\\host\\share\\x.png\"/>",
            "<image xlink:href='photo.png'/>",
            "<image HREF = \"https://x/y.png\"/>",
            "<image href=\"data:image/svg+xml;base64,AA\"/>",
            "<image href=photo.png/>",
        ] {
            assert!(!drawn(bad), "{bad}");
        }
        assert!(!svg_is_self_contained(
            "<!DOCTYPE svg [<!ENTITY a \"b\">]><svg/>"
        ));
    }

    #[test]
    fn a_note_keeps_its_stars_with_their_coordinates_and_lines() {
        let doc = read(
            FileKey::project("observatory/components/zoom.md"),
            file(
                "## Stars\n\n> [!star] star_01JE · behavior\n> Wheel zoom keeps the point under the cursor fixed.\n> coordinates: src/zoom.rs::zoom::zoom_at_cursor \"screen_to_world\"\n> tested-by:: [[canvas-zoom-tests]]\n",
            ),
        );
        let star = &doc.stars[0];
        assert_eq!(
            (star.id.as_str(), star.kind.as_str()),
            ("star_01JE", "behavior")
        );
        assert_eq!(
            star.text,
            "Wheel zoom keeps the point under the cursor fixed."
        );
        assert_eq!(
            split_coordinate(&star.coordinates[0]),
            ("src/zoom.rs", Some("zoom::zoom_at_cursor"))
        );
        assert_eq!(literal_of(&star.coordinates[0]), Some("screen_to_world"));
        assert_eq!(
            star.lines,
            [("tested-by".to_owned(), "canvas-zoom-tests".to_owned())]
        );
    }

    #[test]
    fn lines_are_read_without_their_ends() {
        let doc = read(FileKey::project("a.txt"), file("one\r\ntwo\n\nfour"));
        assert_eq!(doc.line_count(), 4);
        assert_eq!(doc.line(0), "one");
        assert_eq!(doc.line(2), "");
        assert_eq!(doc.line(3), "four");
        assert_eq!(size_words(1_700), "1.7 KB");
    }

    #[test]
    fn broken_or_oversized_tier2_files_report_explicit_preview_errors() {
        let truncated_file = |bytes: &[u8]| ProjectFile {
            size: (bytes.len() as u64) + 1024,
            modified_ms: 0,
            revision: "r".into(),
            bytes: bytes.to_vec(),
        };

        for (path, expected_kind) in [
            ("doc.docx", Kind::Document),
            ("deck.pptx", Kind::Slides),
            ("book.xlsx", Kind::Workbook),
            ("pack.zip", Kind::Zip),
            ("face.ttf", Kind::Font),
        ] {
            let broken = read(FileKey::project(path), file("not valid bytes"));
            assert_eq!(broken.kind, expected_kind);
            assert!(
                broken.preview_error.is_some(),
                "{path} must surface a preview fallback reason instead of failing silently"
            );

            let too_large = read(FileKey::project(path), truncated_file(b"PK\x03\x04"));
            assert_eq!(too_large.kind, expected_kind);
            assert!(
                too_large
                    .preview_error
                    .is_some_and(|why| why.contains("too large")),
                "{path} truncated file must explain it is too large"
            );
        }

        // Valid empty ZIP explicitly distinguishes empty from damaged.
        let empty_zip = ikore_editor::archive::pack(&[]);
        let doc = read(
            FileKey::project("empty.zip"),
            ProjectFile {
                size: empty_zip.len() as u64,
                modified_ms: 0,
                revision: "r".into(),
                bytes: empty_zip,
            },
        );
        assert_eq!(doc.preview_error, Some("this archive has no entries"));
    }
}
