//! In-memory planning of agent proposals and their guarded commit (`ST-R07`, `ST-R08`,
//! `ST-R14`–`ST-R16`, `E11`, `1b-Q3`).
//!
//! The planners compute a note's next text from its current text with the 4a validators and
//! renderers, and never write. The commit runs inside the checkout guard: it rechecks that every
//! note still holds the bytes the plan read, then writes notes and Star metadata through the
//! recovery journal, so validation, `F1`–`F8`, and embeddings all stay outside the guard.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use super::{
    ConstellationId, ConstellationType, EnsureConstellationInput, KnownConstellationIndex,
    ObservatoryError, ObservatoryErrorCode, ParsedFrontmatter, RecoverableWrite,
    RecoveryOperationKind, RecoveryTarget, ReplaceSectionProseInput, SectionRevisionBase,
    StagedRecoverableBatch, StarId, StarKind, StarMetadataRecord, StarMutationIdentities,
    StarPublishMutation, StarRevisionBase, check_no_secrets, collect_constellation_markdown_paths,
    commit_staged_recoverable_writes, compute_section_base, default_observatory_config,
    detect_secret_spans, ensure_no_symlinks_under_observatory, ensure_sky_stars_dir_safe,
    execute_recoverable_writes, init_manifest_unlocked, load_star_metadata_records,
    locate_section_intro_span, observatory_error, observatory_io_error,
    parse_constellation_frontmatter, plan_section_prose_text, plan_star_mutation_batch_with_index,
    plan_star_tombstone_text, read_valid_manifest_only, render_constellation_skeleton,
    render_star_metadata_file, required_sections_for_type, scan_star_callout_spans,
    stage_recoverable_writes_outside_guard, validate_constellation_relative_path,
    validate_english_prose, validate_region_path,
};

/// Star metadata files to write: `observatory/.sky/stars/<id>.md` and their bytes (`OF-R13`).
pub type MetadataWrites = Vec<(StarId, Vec<u8>)>;

/// Frontmatter of one note as the planners see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteSummary {
    pub id: ConstellationId,
    pub relative_path: String,
    pub constellation_type: ConstellationType,
    pub title: String,
    pub region: Option<String>,
}

/// A live Star found in a note, with what authorization and conflict checks need (`ST-R16`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocatedStar {
    pub star_id: StarId,
    pub constellation_id: ConstellationId,
    pub relative_path: String,
    pub kind: StarKind,
    pub heading: String,
    pub base: StarRevisionBase,
}

/// Whether a Star ID names a live Star, a retired one, or nothing (`ST-R06`, `ST-R16`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StarLookup {
    Live(LocatedStar),
    Retired,
    Unknown,
}

/// The Observatory as read once, outside the guard, for planning proposals.
#[derive(Debug, Clone)]
pub struct ObservatoryView {
    galaxy_root: PathBuf,
    known: Vec<String>,
    retired: HashSet<StarId>,
    metadata: HashMap<StarId, StarMetadataRecord>,
    notes: Vec<NoteSummary>,
    star_ids_by_path: HashMap<String, Vec<StarId>>,
}

fn invalid_constellation() -> ObservatoryError {
    observatory_error(
        ObservatoryErrorCode::InvalidConstellation,
        "Invalid constellation metadata.",
    )
}

fn star_kind_of_header(span_text: &str) -> Option<StarKind> {
    let header = span_text.lines().next()?;
    let kind = header.rsplit('·').next()?.trim();
    serde_json::from_value(serde_json::Value::String(kind.to_owned())).ok()
}

impl ObservatoryView {
    /// Reads manifest, Star metadata, and every note's frontmatter. A checkout without an
    /// Observatory is an empty view; an unsupported format is refused (`OF-R14`, `BS-R12`).
    pub fn read(galaxy_root: &Path) -> Result<Self, ObservatoryError> {
        let observatory_dir = galaxy_root.join("observatory");
        let mut view = Self {
            galaxy_root: galaxy_root.to_path_buf(),
            known: Vec::new(),
            retired: HashSet::new(),
            metadata: HashMap::new(),
            notes: Vec::new(),
            star_ids_by_path: HashMap::new(),
        };
        if !observatory_dir.is_dir() {
            return Ok(view);
        }
        if observatory_dir.join("sky.toml").exists() {
            read_valid_manifest_only(galaxy_root)?;
        }
        ensure_sky_stars_dir_safe(&observatory_dir)?;
        for record in load_star_metadata_records(&observatory_dir)? {
            let id = match &record {
                StarMetadataRecord::Live { star_id, .. } => star_id.clone(),
                StarMetadataRecord::Tombstone { star_id, .. } => {
                    view.retired.insert(star_id.clone());
                    star_id.clone()
                }
            };
            view.metadata.insert(id, record);
        }
        collect_constellation_markdown_paths(&observatory_dir, "", &mut view.known)?;
        view.known.sort();
        for path in &view.known {
            let Ok((_, text)) = view.read_note(path) else {
                continue;
            };
            if let Ok((front, _)) = parse_constellation_frontmatter(&text) {
                if let Ok(spans) = scan_star_callout_spans(&text, &front.id) {
                    view.star_ids_by_path.insert(
                        path.clone(),
                        spans.into_iter().map(|span| span.star_id).collect(),
                    );
                }
                view.notes.push(NoteSummary {
                    id: front.id,
                    relative_path: path.clone(),
                    constellation_type: front.constellation_type,
                    title: front.title,
                    region: front.region,
                });
            }
        }
        Ok(view)
    }

    pub fn galaxy_root(&self) -> &Path {
        &self.galaxy_root
    }

    pub fn notes(&self) -> &[NoteSummary] {
        &self.notes
    }

    pub fn note_by_path(&self, relative_path: &str) -> Option<&NoteSummary> {
        self.notes
            .iter()
            .find(|note| note.relative_path == relative_path)
    }

    pub fn note_by_id(&self, id: &ConstellationId) -> Option<&NoteSummary> {
        self.notes.iter().find(|note| &note.id == id)
    }

    pub fn is_retired(&self, star_id: &StarId) -> bool {
        self.retired.contains(star_id)
    }

    /// The bytes and text of a note, refusing links and paths outside the Observatory.
    pub fn read_note(&self, relative_path: &str) -> Result<(Vec<u8>, String), ObservatoryError> {
        validate_constellation_relative_path(relative_path)?;
        let observatory_dir = self.galaxy_root.join("observatory");
        ensure_no_symlinks_under_observatory(&observatory_dir, relative_path)?;
        let bytes = match fs::read(observatory_dir.join(relative_path)) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == ErrorKind::NotFound => return Err(invalid_constellation()),
            Err(_) => return Err(observatory_io_error()),
        };
        let text = String::from_utf8(bytes.clone()).map_err(|_| invalid_constellation())?;
        Ok((bytes, text))
    }

    /// Finds a Star by ID in the notes of this Observatory (`ST-R06`, `ST-R16`).
    pub fn locate_star(&self, star_id: &StarId) -> Result<StarLookup, ObservatoryError> {
        if self.retired.contains(star_id) {
            return Ok(StarLookup::Retired);
        }
        let hinted = match self.metadata.get(star_id) {
            Some(StarMetadataRecord::Live {
                constellation_id, ..
            }) => self.note_by_id(constellation_id).cloned(),
            _ => None,
        };
        let candidates: Vec<NoteSummary> = hinted
            .into_iter()
            .chain(self.notes.iter().cloned())
            .collect();
        for note in candidates {
            let Ok((_, text)) = self.read_note(&note.relative_path) else {
                continue;
            };
            let Ok(spans) = scan_star_callout_spans(&text, &note.id) else {
                continue;
            };
            if let Some(span) = spans.iter().find(|span| &span.star_id == star_id) {
                let kind = star_kind_of_header(&text[span.start_byte..span.end_byte])
                    .ok_or_else(invalid_constellation)?;
                return Ok(StarLookup::Live(LocatedStar {
                    star_id: star_id.clone(),
                    constellation_id: note.id.clone(),
                    relative_path: note.relative_path.clone(),
                    kind,
                    heading: span
                        .enclosing_h2
                        .clone()
                        .unwrap_or_else(|| span.heading_path.clone()),
                    base: span.base.clone(),
                }));
            }
        }
        Ok(StarLookup::Unknown)
    }
}

/// Renders a new note for `ensure` with the reserved ID, after the checks of `OF-R15` (`ST-R14`).
pub fn plan_new_constellation(
    input: &EnsureConstellationInput,
    id: &ConstellationId,
) -> Result<String, ObservatoryError> {
    validate_constellation_relative_path(&input.relative_path)?;
    if let Some(region) = &input.region {
        validate_region_path(region)?;
    }
    if input.title.trim().is_empty() || input.title.contains(['\r', '\n']) {
        return Err(invalid_constellation());
    }
    check_no_secrets(&input.title)?;
    let spans = detect_secret_spans(&input.title).map_err(|_| {
        observatory_error(
            ObservatoryErrorCode::SanitizationFailed,
            "Content could not be checked safely.",
        )
    })?;
    if !spans.is_empty() {
        return Err(observatory_error(
            ObservatoryErrorCode::StarSecret,
            "Star contains protected content.",
        ));
    }
    if validate_english_prose("constellation title", &input.title).is_err() {
        return Err(observatory_error(
            ObservatoryErrorCode::EnglishRequired,
            "Observatory content must be in English.",
        ));
    }
    Ok(render_constellation_skeleton(
        id,
        input.constellation_type,
        &input.title,
        input.region.as_deref(),
    ))
}

/// A note after Star mutations, with the metadata files to write (`OF-R12`, `OF-R13`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedStars {
    pub text: String,
    pub published: Vec<(StarId, StarRevisionBase)>,
    pub conflicts: Vec<(StarId, ObservatoryError)>,
    pub metadata: MetadataWrites,
}

/// Applies Star upserts to `text` in memory; a new Star takes its reserved ID (`ST-R07`, `ST-R08`).
///
/// `extra_known` lists notes prepared in the same stage, so Lines toward them validate.
pub fn plan_star_mutations(
    view: &ObservatoryView,
    relative_path: &str,
    text: &str,
    mutations: &[StarPublishMutation],
    reserved: &[Option<StarId>],
    extra_known: &[String],
) -> Result<PlannedStars, ObservatoryError> {
    check_no_secrets(text)?;
    let (frontmatter, _): (ParsedFrontmatter, String) = parse_constellation_frontmatter(text)?;
    let mut known = view.known.clone();
    for path in extra_known
        .iter()
        .chain(std::iter::once(&relative_path.to_owned()))
    {
        if !known.contains(path) {
            known.push(path.clone());
        }
    }
    known.sort();
    let mut other_active: HashSet<StarId> = HashSet::new();
    for (path, ids) in &view.star_ids_by_path {
        if path != relative_path {
            other_active.extend(ids.iter().cloned());
        }
    }
    let mut ids_by_path: HashMap<String, ConstellationId> =
        HashMap::with_capacity(view.notes.len() + 1);
    for note in &view.notes {
        ids_by_path.insert(note.relative_path.clone(), note.id.clone());
    }
    ids_by_path.insert(relative_path.to_owned(), frontmatter.id.clone());
    let known_index = KnownConstellationIndex::from_known_and_ids(&known, &ids_by_path);
    let plan = plan_star_mutation_batch_with_index(
        &view.galaxy_root,
        relative_path,
        text,
        &frontmatter,
        mutations,
        reserved,
        &StarMutationIdentities {
            retired: &view.retired,
            other_active: &other_active,
            existing_metadata: &view.metadata,
        },
        &known_index,
        &default_observatory_config(),
    )?;
    Ok(PlannedStars {
        text: plan.text,
        published: plan.published_stars,
        conflicts: plan.conflicts,
        metadata: plan
            .meta_records
            .into_iter()
            .map(|(id, record)| (StarId(id), render_star_metadata_file(&record).into_bytes()))
            .collect(),
    })
}

/// Replaces the intro prose of an eligible section in memory, checking `sectionBase` (`OF-R17`, `ST-R15`).
pub fn plan_section_prose(
    text: &str,
    input: &ReplaceSectionProseInput,
) -> Result<(String, SectionRevisionBase), ObservatoryError> {
    plan_section_prose_text(text, input)
}

/// Removes a Star from `text` and renders its tombstone, checking its base (`OF-R11`, `ST-R16`).
pub fn plan_star_deletion(
    text: &str,
    star_id: &StarId,
    expected_base: &StarRevisionBase,
) -> Result<(String, MetadataWrites), ObservatoryError> {
    let (updated, tombstone) = plan_star_tombstone_text(text, star_id, expected_base)?;
    Ok((updated, vec![(star_id.clone(), tombstone.into_bytes())]))
}

/// What `inspect` reveals of a note: its ID, its H2 headings, and, for an eligible heading,
/// the intro prose and its `sectionBase` (`ST-R14`, `OF-R17`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteInspection {
    pub id: ConstellationId,
    pub constellation_type: ConstellationType,
    pub headings: Vec<String>,
    pub section: Option<(String, String, SectionRevisionBase)>,
}

pub fn describe_note(
    text: &str,
    heading: Option<&str>,
) -> Result<NoteInspection, ObservatoryError> {
    let (front, body) = parse_constellation_frontmatter(text)?;
    let headings: Vec<String> = body
        .lines()
        .filter_map(|line| line.strip_prefix("## "))
        .map(|title| title.trim().to_owned())
        .collect();
    let section = match heading.map(str::trim) {
        Some(wanted)
            if wanted != "Human notes"
                && required_sections_for_type(front.constellation_type).contains(&wanted) =>
        {
            let span = locate_section_intro_span(text, wanted)?;
            let base = compute_section_base(&front.id, wanted, &span.current_trimmed_prose);
            Some((wanted.to_owned(), span.current_trimmed_prose, base))
        }
        _ => None,
    };
    Ok(NoteInspection {
        id: front.id,
        constellation_type: front.constellation_type,
        headings,
        section,
    })
}

/// One note to write in a stage commit: `expected` is the text the plan read, or `None` for a
/// note created in the stage, which must not exist yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteWrite {
    pub relative_path: String,
    pub expected: Option<Vec<u8>>,
    pub bytes: Vec<u8>,
}

/// Whether every note still holds the bytes its plan read (`E11`). Call inside the guard.
pub fn notes_unchanged(galaxy_root: &Path, writes: &[NoteWrite]) -> Result<bool, ObservatoryError> {
    let observatory_dir = galaxy_root.join("observatory");
    for write in writes {
        let current = match fs::read(observatory_dir.join(&write.relative_path)) {
            Ok(bytes) => Some(bytes),
            Err(err) if err.kind() == ErrorKind::NotFound => None,
            Err(_) => return Err(observatory_io_error()),
        };
        if current != write.expected {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Pre-stages fsynced note/metadata temp files and `Preparing` recovery journal OUTSIDE
/// `checkout_guard` (`E11`, `p95 <= 50 ms`).
pub(crate) fn stage_stage_writes_outside_guard(
    galaxy_root: &Path,
    notes: &[NoteWrite],
    metadata: &[(StarId, Vec<u8>)],
) -> Result<Option<StagedRecoverableBatch>, ObservatoryError> {
    if notes.is_empty() && metadata.is_empty() {
        return Ok(None);
    }
    let observatory_dir = galaxy_root.join("observatory");
    if !observatory_dir.join("sky.toml").is_file() {
        // Defer manifest creation to the guarded commit path on first Observatory bootstrap.
        return Ok(None);
    }
    let mut writes = Vec::with_capacity(notes.len() + metadata.len());
    for note in notes {
        ensure_no_symlinks_under_observatory(&observatory_dir, &note.relative_path)?;
        if let Some(parent) = observatory_dir.join(&note.relative_path).parent() {
            fs::create_dir_all(parent).map_err(|_| observatory_io_error())?;
        }
        writes.push(RecoverableWrite {
            target: RecoveryTarget::ConstellationNote {
                relative_path: note.relative_path.clone(),
            },
            expected_bytes: note.expected.clone(),
            target_bytes: note.bytes.clone(),
        });
    }
    if !metadata.is_empty() {
        fs::create_dir_all(observatory_dir.join(".sky").join("stars"))
            .map_err(|_| observatory_io_error())?;
    }
    for (star_id, bytes) in metadata {
        writes.push(RecoverableWrite {
            target: RecoveryTarget::StarMetadata {
                star_id: star_id.clone(),
            },
            expected_bytes: None,
            target_bytes: bytes.clone(),
        });
    }
    stage_recoverable_writes_outside_guard(
        &observatory_dir,
        RecoveryOperationKind::ObservatoryPublish,
        &writes,
    )
    .map(Some)
}

/// Commits either a pre-staged batch (atomic renames only inside the guard, `E11`) or falls back
/// to [`commit_stage_writes`] during first-time Observatory bootstrap when `sky.toml` did not exist.
pub(crate) fn commit_staged_or_bootstrap_writes(
    galaxy_root: &Path,
    notes: &[NoteWrite],
    metadata: &[(StarId, Vec<u8>)],
    staged: Option<StagedRecoverableBatch>,
) -> Result<(), ObservatoryError> {
    match staged {
        Some(batch) => commit_staged_recoverable_writes(batch),
        None => commit_stage_writes(galaxy_root, notes, metadata),
    }
}

/// Writes notes and Star metadata through the recovery journal (`E11`, `1b-Q3`). Call inside
/// the checkout guard after [`notes_unchanged`].
pub fn commit_stage_writes(
    galaxy_root: &Path,
    notes: &[NoteWrite],
    metadata: &[(StarId, Vec<u8>)],
) -> Result<(), ObservatoryError> {
    init_manifest_unlocked(galaxy_root)?;
    let observatory_dir = galaxy_root.join("observatory");
    let mut writes = Vec::with_capacity(notes.len() + metadata.len());
    for note in notes {
        ensure_no_symlinks_under_observatory(&observatory_dir, &note.relative_path)?;
        if let Some(parent) = observatory_dir.join(&note.relative_path).parent() {
            fs::create_dir_all(parent).map_err(|_| observatory_io_error())?;
        }
        writes.push(RecoverableWrite {
            target: RecoveryTarget::ConstellationNote {
                relative_path: note.relative_path.clone(),
            },
            expected_bytes: note.expected.clone(),
            target_bytes: note.bytes.clone(),
        });
    }
    if !metadata.is_empty() {
        fs::create_dir_all(observatory_dir.join(".sky").join("stars"))
            .map_err(|_| observatory_io_error())?;
    }
    for (star_id, bytes) in metadata {
        writes.push(RecoverableWrite {
            target: RecoveryTarget::StarMetadata {
                star_id: star_id.clone(),
            },
            expected_bytes: None,
            target_bytes: bytes.clone(),
        });
    }
    execute_recoverable_writes(
        &observatory_dir,
        RecoveryOperationKind::ObservatoryPublish,
        None,
        &writes,
    )
}
