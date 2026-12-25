//! What the `Observatory` screen draws of a project (Feature 28 `4D1`, `N192`, `N197`): the
//! Constellations with their Stars, the Lines between them, and how much of each folder of the
//! code has Stars.
//!
//! Strictly read-only, like [`crate::sky_ui`]: it reads the generation the index already has and
//! never builds one. The Sky of another branch (`R18`, `N187`) comes from its own generation when
//! the index has one at the tip of the branch, and otherwise from the notes Git keeps there; what
//! nobody checked on that branch says so instead of guessing.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use ikore_sky::coordinates::{CoordinateSpec, CoordinateState};
use ikore_sky::git_branch::{GitRunner, read_git_objects_batch};
use ikore_sky::index::{
    GenerationIdentity, GenerationRows, PublicSymbolTable, SkyIndexHandle,
    active_branch_generations, active_generation_for_branch, open_sky_index, read_generation_rows,
    read_quarantined_stars, sky_index_artifact_paths,
};
use ikore_sky::observatory::{
    LineType, StarAuthor, StarMetadataRecord, load_observatory_snapshot, parse_star_metadata_file,
};
use ikore_sky::search::coverage_report_for_generation;
use serde::{Deserialize, Serialize};

use crate::app_core::AppCore;
use crate::persistence_service::sky_chart::symbol_counts;
use crate::sky_host::app::sky_app;
use crate::sky_ui::{
    SkyStarState, SkyUiError, constellation_type_label, map_star_state, read_git_head_branch_fast,
    star_kind_label,
};

/// Lines of code shown around a Star, on each side of it.
const CODE_AROUND: usize = 2;
/// The largest file an excerpt is taken from.
const MAX_CODE_BYTES: u64 = 4 * 1024 * 1024;
/// Commits of a note listed in its history.
const NOTE_COMMITS: usize = 5;

/// Where a survey came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SurveySource {
    /// The project has no Sky yet, or its index was not built.
    #[default]
    Nothing,
    /// A generation of the index: every state was checked against the code.
    Index,
    /// The notes as Git keeps them on another branch: nobody checked them against its code.
    Git,
}

/// How a note of another branch stands beside the one of the current branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteChange {
    #[default]
    Same,
    New,
    Changed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SurveyStar {
    pub id: String,
    pub kind: String,
    pub text: String,
    pub heading: String,
    pub state: SkyStarState,
    /// The revision of its callout, to know it again on another branch.
    pub base: Option<String>,
    /// Where it points in the code, when it does.
    pub path: Option<String>,
    pub symbol: Option<String>,
    /// Found by the host in the file as it is now, never written in the note.
    pub line: Option<u32>,
    /// The symbol was renamed in the code: the new name, to accept.
    pub renamed_to: Option<String>,
    /// The Lines declared in it, as `(type, place of the note in the survey)`.
    pub lines: Vec<(String, u32)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SurveyNote {
    pub id: String,
    pub title: String,
    /// `feature`, `component`, `contract`, `test-suite`, `decision`, `hub` or `glossary`.
    pub kind: String,
    /// Under `observatory/`.
    pub path: String,
    /// The folder of the code it documents, as its frontmatter says.
    pub region: Option<String>,
    pub stars: Vec<SurveyStar>,
    pub change: NoteChange,
}

/// A Line between two notes, once whatever the number of Stars that declare it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SurveyLine {
    pub from: u32,
    pub to: u32,
    pub kind: String,
}

/// A folder of the code, and how many of its public symbols have a verified Star.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SurveyFolder {
    pub path: String,
    pub symbols: u32,
    pub charted: u32,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SkySurvey {
    pub project_id: String,
    pub branch: Option<String>,
    pub source: SurveySource,
    pub revision: u64,
    pub indexing: bool,
    /// The part of the code with Stars, from 0 to 1. `None` when nothing was measured.
    pub coverage: Option<f64>,
    pub notes: Vec<SurveyNote>,
    pub lines: Vec<SurveyLine>,
    pub folders: Vec<SurveyFolder>,
    /// Notes of the current branch that this one does not have.
    pub gone: u32,
}

/// What a note keeps beside what the index reads, asked for when the note is opened.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct NoteRecord {
    pub sections: Vec<String>,
    /// What each Star says as it was written. The index keeps it without its inline code.
    pub words: HashMap<String, String>,
    /// The literal each Star looks for in the code, by the id of the Star.
    pub fingerprints: HashMap<String, String>,
    /// The Stars a person wrote last.
    pub by_hand: HashSet<String>,
    pub commits: Vec<NoteCommit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteCommit {
    pub at_ms: i64,
    pub author: String,
    pub subject: String,
}

/// The code around a Star.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CodeExcerpt {
    /// The number of the first line.
    pub first: u32,
    pub lines: Vec<String>,
    /// The line the Star is about, when it was found.
    pub hit: Option<u32>,
}

fn line_label(kind: LineType) -> &'static str {
    match kind {
        LineType::Contracts => "contracts",
        LineType::TestedBy => "tested-by",
        LineType::Affects => "affects",
        LineType::Link => "link",
    }
}

fn folder_of(path: &str) -> &str {
    path.rsplit_once('/').map_or(".", |(folder, _)| folder)
}

/// The public symbols of the checkout by the folder of their file, and which have a Star.
fn folders_of(rows: &GenerationRows) -> Vec<SurveyFolder> {
    let PublicSymbolTable::Ready(symbols) = &rows.public_symbols else {
        return Vec::new();
    };
    let mut folders: BTreeMap<String, (u32, u32)> = BTreeMap::new();
    for symbol in symbols {
        folders
            .entry(folder_of(&symbol.path).to_owned())
            .or_default()
            .0 += 1;
    }
    let (_, without) = symbol_counts(rows).unwrap_or_default();
    for symbol in without {
        if let Some(folder) = folders.get_mut(folder_of(&symbol.path)) {
            folder.1 += 1;
        }
    }
    folders
        .into_iter()
        .map(|(path, (symbols, without))| SurveyFolder {
            path,
            symbols,
            charted: symbols.saturating_sub(without),
        })
        .collect()
}

/// The notes and the Lines of a generation, in the order of their paths.
fn notes_of_index(
    handle: &SkyIndexHandle,
    rows: &GenerationRows,
) -> (Vec<SurveyNote>, Vec<SurveyLine>) {
    let mut order: Vec<usize> = (0..rows.constellations.len()).collect();
    order.sort_by(|a, b| {
        rows.constellations[*a]
            .path
            .cmp(&rows.constellations[*b].path)
    });
    let mut notes: Vec<SurveyNote> = Vec::with_capacity(order.len());
    let mut places: HashMap<&str, u32> = HashMap::with_capacity(order.len());
    for index in order {
        let note = &rows.constellations[index];
        places.insert(&note.id.0, notes.len() as u32);
        notes.push(SurveyNote {
            id: note.id.0.clone(),
            title: note.title.clone(),
            kind: constellation_type_label(note.constellation_type).to_owned(),
            path: note.path.clone(),
            region: note.region.clone(),
            stars: Vec::new(),
            change: NoteChange::Same,
        });
    }
    for star in &rows.stars {
        let Some(place) = places.get(star.constellation_id.0.as_str()) else {
            continue;
        };
        let primary = star
            .coordinates
            .iter()
            .find(|coordinate| coordinate.is_primary);
        notes[*place as usize].stars.push(SurveyStar {
            id: star.id.0.clone(),
            kind: star_kind_label(star.kind).to_owned(),
            text: star.text.clone(),
            heading: star.heading.clone(),
            state: map_star_state(star.state),
            base: star.base.as_ref().map(|base| base.0.clone()),
            path: primary.and_then(|coordinate| coordinate.path.clone()),
            symbol: primary.and_then(|coordinate| coordinate.symbol.clone()),
            line: primary.and_then(|coordinate| coordinate.line),
            renamed_to: primary
                .filter(|coordinate| {
                    coordinate.state == CoordinateState::Verified
                        && coordinate.symbol != coordinate.resolved_symbol
                })
                .and_then(|coordinate| coordinate.resolved_symbol.clone()),
            lines: star
                .lines
                .iter()
                .filter_map(|(kind, target)| {
                    let place = places.get(target.0.as_str())?;
                    Some((line_label(*kind).to_owned(), *place))
                })
                .collect(),
        });
    }
    for star in read_quarantined_stars(handle, &rows.generation).unwrap_or_default() {
        if let Some(place) = places.get(star.constellation_id.0.as_str()) {
            notes[*place as usize].stars.push(SurveyStar {
                id: star.id.0,
                kind: star
                    .kind
                    .map_or("unknown", |kind| star_kind_label(kind))
                    .to_owned(),
                text: star.text,
                heading: star.heading,
                state: SkyStarState::Quarantined,
                base: None,
                path: None,
                symbol: None,
                line: None,
                renamed_to: None,
                lines: Vec::new(),
            });
        }
    }
    for note in &mut notes {
        note.stars.sort_by(|a, b| a.id.cmp(&b.id));
    }
    let mut seen = HashSet::new();
    let lines = rows
        .lines
        .iter()
        .filter_map(|line| {
            let line = SurveyLine {
                from: *places.get(line.source.0.as_str())?,
                to: *places.get(line.target.0.as_str())?,
                kind: line_label(line.line_type).to_owned(),
            };
            (line.from != line.to && seen.insert(line.clone())).then_some(line)
        })
        .collect();
    (notes, lines)
}

/// The notes Git keeps at `revision`, read through a folder of their own that goes away at the
/// end: the checkout is never touched.
fn notes_of_git(
    git: &dyn GitRunner,
    root: &Path,
    revision: &str,
) -> Result<(Vec<SurveyNote>, Vec<SurveyLine>), SkyUiError> {
    let failed = || {
        SkyUiError::new(
            "branch_unreadable",
            "Git could not read the notes of this branch.",
        )
    };
    let listed = git
        .run(
            root,
            &[
                "ls-tree",
                "-r",
                "-z",
                "--name-only",
                revision,
                "--",
                "observatory",
            ],
            None,
            true,
        )
        .ok()
        .filter(|output| output.success)
        .ok_or_else(failed)?;
    let paths: Vec<&str> = listed
        .stdout
        .split(|byte| *byte == 0)
        .filter_map(|path| std::str::from_utf8(path).ok())
        .filter(|path| stays_inside(path))
        .collect();
    if paths.is_empty() {
        return Ok(Default::default());
    }
    let specs: Vec<String> = paths
        .iter()
        // The project may be a folder of a larger repository: its paths start at the project.
        .map(|path| format!("{revision}:./{path}"))
        .collect();
    let specs: Vec<&str> = specs.iter().map(String::as_str).collect();
    let objects = read_git_objects_batch(git, root, &specs).map_err(|_| failed())?;
    let copy = tempfile::tempdir().map_err(|_| failed())?;
    for (path, object) in paths.iter().zip(objects) {
        let Some(object) = object.filter(|object| object.kind == "blob") else {
            continue;
        };
        let target = copy.path().join(path);
        if let Some(folder) = target.parent() {
            fs::create_dir_all(folder).map_err(|_| failed())?;
        }
        fs::write(target, object.bytes).map_err(|_| failed())?;
    }
    let snapshot = load_observatory_snapshot(copy.path()).map_err(|error| {
        SkyUiError::new(
            "branch_unreadable",
            format!(
                "The notes of this branch do not follow the format: {}",
                error.message
            ),
        )
    })?;
    let mut constellations = snapshot.constellations;
    constellations.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    let places: HashMap<String, u32> = constellations
        .iter()
        .enumerate()
        .map(|(place, note)| (note.id.0.clone(), place as u32))
        .collect();
    let mut seen = HashSet::new();
    let mut lines = Vec::new();
    let mut notes = Vec::with_capacity(constellations.len());
    for (from, note) in constellations.into_iter().enumerate() {
        let ends = |declared: &[ikore_sky::observatory::StarLine]| -> Vec<(String, u32)> {
            declared
                .iter()
                .filter_map(|line| {
                    let place = places.get(&line.target_constellation.as_ref()?.0)?;
                    Some((line_label(line.line_type).to_owned(), *place))
                })
                .collect()
        };
        let mut stars = Vec::with_capacity(note.stars.len());
        let mut every = ends(&note.lines);
        for star in note.stars {
            let declared = ends(&star.lines);
            every.extend(declared.iter().cloned());
            let (state, path, symbol) = match star.primary_coordinate {
                Some(CoordinateSpec::Pending) => (SkyStarState::Pending, None, None),
                Some(CoordinateSpec::Concrete { path, symbol, .. }) => {
                    (SkyStarState::Unverified, Some(path), symbol)
                }
                // A decision or a word of the glossary has no code to be checked against.
                None => (SkyStarState::Verified, None, None),
            };
            stars.push(SurveyStar {
                id: star.id.0,
                kind: star_kind_label(star.kind).to_owned(),
                text: star.text,
                heading: star.heading,
                state,
                base: Some(star.base.0),
                path,
                symbol,
                line: None,
                renamed_to: None,
                lines: declared,
            });
        }
        stars.sort_by(|a, b| a.id.cmp(&b.id));
        for (kind, to) in every {
            let line = SurveyLine {
                from: from as u32,
                to,
                kind,
            };
            if line.from != line.to && seen.insert(line.clone()) {
                lines.push(line);
            }
        }
        notes.push(SurveyNote {
            id: note.id.0,
            title: note.title,
            kind: constellation_type_label(note.constellation_type).to_owned(),
            path: note.relative_path,
            region: note.region,
            stars,
            change: NoteChange::Same,
        });
    }
    Ok((notes, lines))
}

/// Marks what is new or different from the current branch, and counts what is not there.
///
/// A Star that is the same on both branches, over a file that is the same on both, keeps what the
/// host found on the current one: checking it again would find the same.
fn compare(
    notes: &mut [SurveyNote],
    current: &[SurveyNote],
    moved: Option<&HashSet<String>>,
) -> u32 {
    let known: HashMap<&str, &SurveyNote> = current
        .iter()
        .map(|note| (note.id.as_str(), note))
        .collect();
    let mut here = HashSet::new();
    for note in notes {
        here.insert(note.id.clone());
        let Some(before) = known.get(note.id.as_str()) else {
            note.change = NoteChange::New;
            continue;
        };
        let stars: HashMap<&str, &SurveyStar> = before
            .stars
            .iter()
            .map(|star| (star.id.as_str(), star))
            .collect();
        let mut same = note.title == before.title
            && note.path == before.path
            && note.region == before.region
            && note.stars.len() == before.stars.len();
        for star in &mut note.stars {
            let Some(before) = stars.get(star.id.as_str()) else {
                same = false;
                continue;
            };
            // A quarantined Star has no revision in the index: its words tell.
            let unchanged = match (&star.base, &before.base) {
                (Some(here), Some(there)) => here == there,
                _ => star.text == before.text,
            };
            if !unchanged {
                same = false;
            } else if let Some(moved) = moved
                && star.state == SkyStarState::Unverified
                && star.path.as_ref().is_some_and(|path| !moved.contains(path))
            {
                star.state = before.state;
                star.line = before.line;
            }
        }
        if !same {
            note.change = NoteChange::Changed;
        }
    }
    current
        .iter()
        .filter(|note| !here.contains(&note.id))
        .count() as u32
}

/// The files that differ between two revisions, all of them or the ones of a folder, or `None`
/// when Git cannot say.
fn files_between(
    git: &dyn GitRunner,
    root: &Path,
    from: &str,
    to: &str,
    folder: &str,
) -> Option<HashSet<String>> {
    let output = git
        .run(
            root,
            &[
                "diff",
                "--name-only",
                "-z",
                "--no-renames",
                "--relative",
                from,
                to,
                "--",
                folder,
            ],
            None,
            true,
        )
        .ok()
        .filter(|output| output.success)?;
    Some(
        output
            .stdout
            .split(|byte| *byte == 0)
            .filter_map(|path| std::str::from_utf8(path).ok())
            .filter(|path| !path.is_empty())
            .map(str::to_owned)
            .collect(),
    )
}

fn revision_of(git: &dyn GitRunner, root: &Path, name: &str) -> Option<String> {
    // The name comes from Git's own list; one that looks like an option is never passed on.
    if name.starts_with('-') {
        return None;
    }
    // A tag of the same name would win over the branch if only the name was given.
    ["refs/heads/", "refs/remotes/"].iter().find_map(|kind| {
        let output = git
            .run(
                root,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &format!("{kind}{name}^{{commit}}"),
                ],
                None,
                true,
            )
            .ok()
            .filter(|output| output.success)?;
        let oid = String::from_utf8(output.stdout).ok()?.trim().to_owned();
        (!oid.is_empty()).then_some(oid)
    })
}

/// Whether a path only goes down from where it starts. Git keeps names that mean something else
/// to Windows: `..\\` goes up, and `C:` or `name:stream` lead elsewhere.
fn stays_inside(path: &str) -> bool {
    !path.is_empty()
        && !path.contains(['\\', ':'])
        && Path::new(path)
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
}

/// A file of the project, or `None` when the path leads out of it.
fn inside(root: &Path, relative: &str) -> Option<PathBuf> {
    let root = fs::canonicalize(root).ok()?;
    let path = fs::canonicalize(root.join(relative)).ok()?;
    path.starts_with(&root).then_some(path)
}

/// How the Sky of a project stands in a list of projects.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SkyStanding {
    /// The generation `coverage` was taken from: the same one is not read twice.
    generation: Option<GenerationIdentity>,
    /// How much of the public code has a verified Star, when this branch was measured.
    pub coverage: Option<f64>,
    /// How many notes differ on each of the other branches that Git knows.
    pub branches: BTreeMap<String, u32>,
}

impl SkyStanding {
    /// One that was not read from a project, for what stands in the place of the core.
    pub fn of(coverage: Option<f64>, branches: BTreeMap<String, u32>) -> Self {
        Self {
            generation: None,
            coverage,
            branches,
        }
    }
}

/// Whether a file of the project is a note, and not what the app keeps beside the notes.
fn is_note(path: &str) -> bool {
    path.starts_with("observatory/") && !path.starts_with("observatory/.") && path.ends_with(".md")
}

impl AppCore {
    /// How charted a project is and how many notes each of `branches` changed, without reading
    /// its Sky. `known` is what was read before.
    pub fn sky_standing(
        &self,
        project_id: &str,
        branches: &[String],
        known: Option<&SkyStanding>,
    ) -> Result<SkyStanding, SkyUiError> {
        let root = self.resolve_sky_project_root(project_id)?;
        let current = read_git_head_branch_fast(&root);
        let sky_dir = self.paths().data_dir().join("sky");
        let measured = sky_index_artifact_paths(&sky_dir, project_id)
            .is_ok_and(|paths| paths[0].is_file())
            .then(|| open_sky_index(&sky_dir, project_id).ok())
            .flatten()
            .and_then(|handle| {
                let branch = current.as_deref().unwrap_or("HEAD");
                let generation = active_generation_for_branch(&handle, branch)
                    .ok()
                    .flatten()?;
                Some((handle, generation))
            });
        let mut standing = SkyStanding::default();
        if let Some((handle, generation)) = measured {
            let same = known.filter(|known| known.generation.as_ref() == Some(&generation));
            standing.coverage = match same {
                Some(known) => known.coverage,
                None => read_generation_rows(&handle, &generation)
                    .ok()
                    .and_then(|rows| coverage_report_for_generation(&rows).overall),
            };
            standing.generation = Some(generation);
        }
        let Some(current) = current.filter(|_| !branches.is_empty()) else {
            return Ok(standing);
        };
        let sky = sky_app(self.persistence().database_path());
        let Ok(git) = sky.shared_git_runner() else {
            return Ok(standing);
        };
        if let Some(own) = revision_of(git, &root, &current) {
            for branch in branches {
                let changed = revision_of(git, &root, branch)
                    .and_then(|tip| files_between(git, &root, &own, &tip, "observatory"));
                if let Some(files) = changed {
                    let notes = files.iter().filter(|path| is_note(path)).count();
                    standing.branches.insert(branch.clone(), notes as u32);
                }
            }
        }
        Ok(standing)
    }

    /// The Sky of a project on its current branch, or on `branch` to look at it without going
    /// there.
    pub fn sky_survey(
        &self,
        project_id: &str,
        branch: Option<&str>,
    ) -> Result<SkySurvey, SkyUiError> {
        let root = self.resolve_sky_project_root(project_id)?;
        let sky = sky_app(self.persistence().database_path());
        let current = read_git_head_branch_fast(&root);
        let mut survey = SkySurvey {
            project_id: project_id.to_owned(),
            branch: current.clone(),
            revision: sky.project_revision(project_id),
            indexing: sky.is_project_indexing(project_id),
            ..Default::default()
        };
        let sky_dir = self.paths().data_dir().join("sky");
        let handle = sky_index_artifact_paths(&sky_dir, project_id)
            .is_ok_and(|paths| paths[0].is_file())
            .then(|| open_sky_index(&sky_dir, project_id).ok())
            .flatten();
        let mut head = None;
        if let Some(handle) = &handle {
            let own = active_generation_for_branch(handle, current.as_deref().unwrap_or("HEAD"))
                .ok()
                .flatten();
            // Right after a checkout only the branch that was left has an index.
            let borrowed = own.is_none();
            let generation = own
                .or_else(|| handle.active_generation.clone())
                .or_else(|| active_branch_generations(handle).ok()?.into_iter().last());
            if let Some(rows) =
                generation.and_then(|generation| read_generation_rows(handle, &generation).ok())
            {
                let (notes, lines) = notes_of_index(handle, &rows);
                survey.source = SurveySource::Index;
                survey.coverage = coverage_report_for_generation(&rows).overall;
                survey.folders = folders_of(&rows);
                survey.notes = notes;
                survey.lines = lines;
                head = Some(rows.generation.head_oid.clone());
                if borrowed {
                    // It shows where things are, and claims nothing about this code.
                    survey.source = SurveySource::Git;
                    survey.coverage = None;
                    for star in survey.notes.iter_mut().flat_map(|note| &mut note.stars) {
                        if star.state != SkyStarState::Pending && star.path.is_some() {
                            star.state = SkyStarState::Unverified;
                            star.line = None;
                            star.renamed_to = None;
                        }
                    }
                }
            }
        }
        let Some(other) = branch.filter(|branch| Some(*branch) != current.as_deref()) else {
            return Ok(survey);
        };

        let unreadable = |message: &str| SkyUiError::new("branch_unreadable", message);
        let git = sky
            .shared_git_runner()
            .map_err(|error| unreadable(&error.message))?;
        let tip = revision_of(git, &root, other)
            .ok_or_else(|| unreadable("Git does not know this branch any more."))?;
        // Its own generation counts only while it is about the tip of the branch.
        let indexed = handle.as_ref().and_then(|handle| {
            let generation = active_generation_for_branch(handle, other).ok().flatten()?;
            let rows = (generation.head_oid == tip)
                .then(|| read_generation_rows(handle, &generation).ok())
                .flatten()?;
            Some((notes_of_index(handle, &rows), rows))
        });
        let mut there = SkySurvey {
            branch: Some(other.to_owned()),
            notes: Vec::new(),
            lines: Vec::new(),
            ..survey.clone()
        };
        let moved = match indexed {
            Some(((notes, lines), rows)) => {
                there.source = SurveySource::Index;
                there.coverage = coverage_report_for_generation(&rows).overall;
                there.folders = folders_of(&rows);
                (there.notes, there.lines) = (notes, lines);
                None
            }
            None => {
                there.source = SurveySource::Git;
                // The folders stay the ones of the current branch, so the Sky keeps its shape;
                // how much of them has Stars there, nobody measured.
                there.coverage = None;
                (there.notes, there.lines) = notes_of_git(git, &root, &tip)?;
                head.as_deref()
                    .and_then(|head| files_between(git, &root, head, &tip, "."))
            }
        };
        there.gone = compare(&mut there.notes, &survey.notes, moved.as_ref());
        Ok(there)
    }

    /// What a note says of itself and its last commits. `branch` reads the note there.
    pub fn sky_note_record(
        &self,
        project_id: &str,
        note: &str,
        branch: Option<&str>,
    ) -> Result<NoteRecord, SkyUiError> {
        let missing = || SkyUiError::new("note_missing", "This note is not there any more.");
        let root = self.resolve_sky_project_root(project_id)?;
        let sky = sky_app(self.persistence().database_path());
        let git = sky.shared_git_runner().ok();
        if !stays_inside(note) {
            return Err(missing());
        }
        let relative = format!("observatory/{note}");
        // Without the branch there is no note: the one of the checkout would be another.
        let there = match branch {
            Some(branch) => Some(
                git.and_then(|git| Some((git, revision_of(git, &root, branch)?)))
                    .ok_or_else(missing)?,
            ),
            None => None,
        };
        let read = |paths: &[String]| -> Vec<Option<String>> {
            match &there {
                Some((git, tip)) => {
                    let specs: Vec<String> =
                        paths.iter().map(|path| format!("{tip}:./{path}")).collect();
                    let specs: Vec<&str> = specs.iter().map(String::as_str).collect();
                    read_git_objects_batch(*git, &root, &specs)
                        .unwrap_or_default()
                        .into_iter()
                        .map(|object| String::from_utf8(object?.bytes).ok())
                        .collect()
                }
                None => paths
                    .iter()
                    .map(|path| fs::read_to_string(inside(&root, path)?).ok())
                    .collect(),
            }
        };
        let text = read(std::slice::from_ref(&relative))
            .pop()
            .flatten()
            .ok_or_else(missing)?;
        let mut record = NoteRecord {
            sections: text
                .lines()
                .filter_map(|line| line.strip_prefix("## "))
                .map(|heading| heading.trim().to_owned())
                .collect(),
            ..Default::default()
        };
        let mut star: Option<String> = None;
        for line in text.lines() {
            let Some(line) = line.trim_start().strip_prefix('>').map(str::trim) else {
                star = None;
                continue;
            };
            if let Some(head) = line.strip_prefix("[!star]") {
                star = head.split_whitespace().next().map(str::to_owned);
                continue;
            }
            let Some(id) = &star else {
                continue;
            };
            if !is_star_field(line) {
                let words = record.words.entry(id.clone()).or_default();
                if !words.is_empty() && !line.is_empty() {
                    words.push(' ');
                }
                words.extend(line.chars().filter(|letter| *letter != '`'));
            } else if line.starts_with("coordinates:")
                && let Some(literal) = line.split_once("fp:").and_then(|(_, rest)| code_span(rest))
            {
                record
                    .fingerprints
                    .entry(id.clone())
                    .or_insert_with(|| literal.to_owned());
            }
        }
        let ids = ikore_sky::observatory::list_constellation_star_callout_ids(&text);
        let kept: Vec<String> = ids
            .iter()
            .map(|id| format!("observatory/.sky/stars/{}.md", id.0))
            .collect();
        for (id, kept) in ids.into_iter().zip(read(&kept)) {
            let known = kept.and_then(|text| parse_star_metadata_file(&id, &text).ok());
            if let Some(StarMetadataRecord::Live {
                author: StarAuthor::Human,
                ..
            }) = known
            {
                record.by_hand.insert(id.0);
            }
        }
        if let Some(git) = git {
            let revision = there.as_ref().map_or("HEAD", |(_, tip)| tip.as_str());
            let count = format!("-n{NOTE_COMMITS}");
            let output = git.run(
                &root,
                &[
                    "log",
                    &count,
                    "--format=%ct%x1f%an%x1f%s%x1e",
                    revision,
                    "--",
                    &relative,
                ],
                None,
                true,
            );
            if let Ok(output) = output
                && output.success
            {
                record.commits = String::from_utf8_lossy(&output.stdout)
                    .split('\u{1e}')
                    .filter_map(|commit| {
                        let mut fields = commit.trim().split('\u{1f}');
                        Some(NoteCommit {
                            at_ms: fields.next()?.parse::<i64>().ok()? * 1_000,
                            author: fields.next()?.to_owned(),
                            subject: fields.next()?.to_owned(),
                        })
                    })
                    .collect();
            }
        }
        Ok(record)
    }

    /// The code around `line`, or around the first place `near` is written when the line is not
    /// known. A file that is out of the project, too large or not text has no excerpt.
    pub fn sky_code(
        &self,
        project_id: &str,
        path: &str,
        line: Option<u32>,
        near: Option<&str>,
    ) -> Result<Option<CodeExcerpt>, SkyUiError> {
        let root = self.resolve_sky_project_root(project_id)?;
        let Some(file) = inside(&root, path) else {
            return Ok(None);
        };
        if fs::metadata(&file).map_or(true, |known| known.len() > MAX_CODE_BYTES) {
            return Ok(None);
        }
        let Ok(text) = fs::read_to_string(&file) else {
            return Ok(None);
        };
        let lines: Vec<&str> = text.lines().collect();
        let hit = line
            .and_then(|line| (line as usize).checked_sub(1))
            .filter(|at| *at < lines.len());
        let at = hit.or_else(|| {
            // The name alone: a locator has the way to it, which no line of the file spells.
            let name = near?.rsplit([':', '.']).next()?;
            lines
                .iter()
                .position(|line| !name.is_empty() && line.contains(name))
        });
        let Some(at) = at else {
            return Ok(None);
        };
        let first = at.saturating_sub(CODE_AROUND);
        let last = (at + CODE_AROUND + 1).min(lines.len());
        Ok(Some(CodeExcerpt {
            first: first as u32 + 1,
            lines: lines[first..last]
                .iter()
                .map(|line| line.replace('\t', "    "))
                .collect(),
            hit: hit.map(|at| at as u32 + 1),
        }))
    }
}

/// What is between the backticks that come next, whatever their number.
/// Whether a line of a Star says something to the app, as `coordinates:` or `tested-by::`.
fn is_star_field(line: &str) -> bool {
    line.split_once(':').is_some_and(|(name, rest)| {
        matches!(name, "coordinates" | "also")
            || (rest.starts_with(':')
                && !name.is_empty()
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte == b'-'))
    })
}

fn code_span(text: &str) -> Option<&str> {
    let text = text.trim_start();
    let ticks = text.len() - text.trim_start_matches('`').len();
    if ticks == 0 {
        return None;
    }
    let fence = &text[..ticks];
    let rest = &text[ticks..];
    let end = rest.find(fence)?;
    Some(rest[..end].trim())
}

#[cfg(test)]
#[path = "sky_survey_tests.rs"]
mod tests;
