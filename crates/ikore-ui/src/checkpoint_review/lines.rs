//! The diff of an execution as lines to read: each with its numbers, its author (`N122`) and the
//! notes the developer left on it (`N121`). Pure, and worked out off the interface thread.

use ikore_core::mediated_writes::{Author, ExecutionFile};
use ikore_core::persistence_service::CheckpointNoteView;
use ikore_editor::{DiffMark, DiffRow, build_diff_rows};

/// Unchanged lines kept around a change.
const CONTEXT: usize = 3;
/// A file that changed more lines than this is read only when the developer asks (`OV11`).
pub(crate) const GUARD_LINES: usize = 1_000;
/// The same for a file this long, whatever changed in it.
const GUARD_BYTES: usize = 400 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Side {
    Context,
    Added,
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Line {
    Code {
        side: Side,
        /// The number in the file before, for a removed line; in the file after, for the rest.
        number: u32,
        text: String,
        /// Who wrote it last, as an index of [`FileDiff::authors`].
        author: usize,
        /// The first line in a row of the same author: the one that names them.
        names: bool,
    },
    /// Unchanged lines left out.
    Gap(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Body {
    Ready(Vec<Line>),
    /// Too large to open by itself; the number of changed lines, when it is known.
    Guarded(Option<usize>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileDiff {
    pub(crate) path: String,
    pub(crate) added: usize,
    pub(crate) removed: usize,
    pub(crate) created: bool,
    pub(crate) deleted: bool,
    /// Everyone in this file, in order of appearance.
    pub(crate) authors: Vec<Author>,
    /// The record could not tell who wrote what.
    pub(crate) unknown_authors: bool,
    pub(crate) body: Body,
    source: ExecutionFile,
}

impl FileDiff {
    pub(crate) fn new(source: ExecutionFile) -> Self {
        let before = source.before.as_deref().unwrap_or("");
        let after = source.after.as_deref().unwrap_or("");
        let counts = ikore_contracts::line_diff::line_counts(before, after);
        let (added, removed) = counts.unwrap_or_default();
        let large = counts.is_none_or(|(added, removed)| added + removed > GUARD_LINES)
            || before.len().max(after.len()) > GUARD_BYTES;
        let mut file = Self {
            path: source.path.clone(),
            added,
            removed,
            created: source.before.is_none(),
            deleted: source.after.is_none(),
            authors: Vec::new(),
            unknown_authors: false,
            body: Body::Guarded(counts.map(|(added, removed)| added + removed)),
            source,
        };
        if !large {
            file.open();
        }
        file
    }

    /// Works out the lines, also of a file that was held back.
    pub(crate) fn open(&mut self) {
        let before = self.source.before.as_deref().unwrap_or("");
        let after = self.source.after.as_deref().unwrap_or("");
        let rows = build_diff_rows(before, after);
        self.unknown_authors = self.source.authors.is_none();
        let (lines, authors) = lines(&rows, self.source.authors.as_deref());
        self.authors = authors;
        self.body = Body::Ready(lines);
    }

    pub(crate) fn lines(&self) -> &[Line] {
        match &self.body {
            Body::Ready(lines) => lines,
            Body::Guarded(_) => &[],
        }
    }
}

/// One column of lines from the side by side rows: in each change, what left and then what came.
fn lines(rows: &[DiffRow], authors: Option<&[Author]>) -> (Vec<Line>, Vec<Author>) {
    let mut people: Vec<Author> = Vec::new();
    let mut person = |author: &Author| {
        people
            .iter()
            .position(|known| known == author)
            .unwrap_or_else(|| {
                people.push(author.clone());
                people.len() - 1
            })
    };
    let mut flat: Vec<(Side, u32, &str, usize)> = Vec::with_capacity(rows.len());
    let (mut left, mut right) = (Vec::new(), Vec::new());
    let number = |line: Option<usize>| line.and_then(|line| u32::try_from(line).ok()).unwrap_or(0);
    for row in rows {
        if row.left.mark == DiffMark::Neutral {
            flat.append(&mut left);
            flat.append(&mut right);
            let line = number(row.right.line);
            let author = person(&Author::Before);
            flat.push((Side::Context, line, &row.right.text, author));
            continue;
        }
        if row.left.line.is_some() {
            // What was there before the run is what a removed line was.
            let author = person(&Author::Before);
            left.push((
                Side::Removed,
                number(row.left.line),
                row.left.text.as_str(),
                author,
            ));
        }
        if let Some(line) = row.right.line {
            let author = authors
                .and_then(|authors| authors.get(line.saturating_sub(1)))
                .unwrap_or(&Author::Before);
            let author = person(author);
            right.push((
                Side::Added,
                number(row.right.line),
                row.right.text.as_str(),
                author,
            ));
        }
    }
    flat.append(&mut left);
    flat.append(&mut right);

    let mut near = vec![false; flat.len()];
    for (index, (side, ..)) in flat.iter().enumerate() {
        if *side != Side::Context {
            let end = (index + CONTEXT).min(flat.len() - 1);
            near[index.saturating_sub(CONTEXT)..=end].fill(true);
        }
    }
    let mut out = Vec::new();
    let mut skipped = 0;
    let mut last = None;
    for ((side, number, text, author), near) in flat.into_iter().zip(near) {
        if !near {
            skipped += 1;
            continue;
        }
        if skipped > 0 {
            out.push(Line::Gap(std::mem::take(&mut skipped)));
            last = None;
        }
        out.push(Line::Code {
            side,
            number,
            text: text.to_owned(),
            author,
            names: last != Some(author),
        });
        last = Some(author);
    }
    if skipped > 0 {
        out.push(Line::Gap(skipped));
    }
    (out, people)
}

/// What the list of the page draws, from top to bottom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Row {
    /// An index of [`FileDiff::lines`].
    Line(usize),
    /// An index of the notes, under the last line it is about.
    Note(usize),
    /// The note being written.
    Draft,
}

/// Where a note is about: lines of the file after the run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Target {
    pub(crate) path: String,
    pub(crate) start: u32,
    pub(crate) end: u32,
}

/// The line of `file` a note stands under, if the lines it was about are still there. A note
/// about an older version whose text changed goes to the history instead.
pub(crate) fn line_of_note(file: &FileDiff, note: &CheckpointNoteView) -> Option<usize> {
    if note.path != file.path {
        return None;
    }
    let lines = file.lines();
    let at = lines.iter().position(|line| {
        matches!(line, Line::Code { side, number, .. }
            if *side != Side::Removed && *number == note.line_end)
    })?;
    if !note.sent || note.excerpt.trim().is_empty() {
        return Some(at);
    }
    let last = note.excerpt.lines().last().unwrap_or_default();
    matches!(&lines[at], Line::Code { text, .. } if text.trim() == last.trim()).then_some(at)
}

pub(crate) fn rows(
    file: &FileDiff,
    notes: &[CheckpointNoteView],
    editing: Option<&str>,
    draft: Option<&Target>,
) -> Vec<Row> {
    let places: Vec<(usize, usize)> = notes
        .iter()
        .enumerate()
        .filter(|(_, note)| Some(note.id.as_str()) != editing)
        .filter_map(|(index, note)| Some((line_of_note(file, note)?, index)))
        .collect();
    let mut out = Vec::with_capacity(file.lines().len() + places.len() + 1);
    for (index, line) in file.lines().iter().enumerate() {
        out.push(Row::Line(index));
        out.extend(
            places
                .iter()
                .filter(|(at, _)| *at == index)
                .map(|(_, note)| Row::Note(*note)),
        );
        if let (Some(draft), Line::Code { side, number, .. }) = (draft, line)
            && draft.path == file.path
            && *side != Side::Removed
            && *number == draft.end
        {
            out.push(Row::Draft);
        }
    }
    out
}

/// The text of the lines a note is about, kept with it so the agent and the history can read it.
pub(crate) fn excerpt(file: &FileDiff, target: &Target) -> String {
    file.lines()
        .iter()
        .filter_map(|line| match line {
            Line::Code {
                side, number, text, ..
            } if *side != Side::Removed && (target.start..=target.end).contains(number) => {
                Some(text.as_str())
            }
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn author_name(author: &Author) -> String {
    match author {
        Author::Before => "before the run".into(),
        Author::Developer => "you".into(),
        Author::Agent { name, .. } => name.clone(),
    }
}

/// The name with the version, for who wants to know exactly.
pub(crate) fn author_detail(author: &Author) -> String {
    match author {
        Author::Before => "It was there before the run".into(),
        Author::Developer => "You wrote it last".into(),
        Author::Agent { name, version, .. } if version.is_empty() => {
            format!("{name} wrote it last")
        }
        Author::Agent { name, version, .. } => {
            let short: String = version.chars().take(8).collect();
            format!("{name} wrote it last · version {short}")
        }
    }
}
