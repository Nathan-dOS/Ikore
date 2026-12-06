//! A searchable source: one generation of one project's Sky index plus host-supplied state (`FD1`, `4-Q40`, `E9`).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use crate::coordinates::StarState;
use crate::index::{
    GenerationIdentity, GenerationRows, IndexError, IndexErrorCode, PublicSymbolTable,
    SkyIndexHandle, read_generation_rows,
};
use crate::observatory::{ConstellationId, ConstellationType, StarId};
use crate::tools::{ToolErrorBody, ToolErrorCode, ToolErrorEnvelope};

use super::ann::{HnswIndex, HnswParams};
use super::expansion::constellation_degrees;
use super::{DirectedLineEdge, ResultOrigin};

pub(super) fn tool_error(code: ToolErrorCode, message: &str) -> ToolErrorEnvelope {
    ToolErrorEnvelope {
        error: ToolErrorBody {
            code,
            message: message.to_owned(),
        },
    }
}

pub(super) fn index_error(error: &IndexError) -> ToolErrorEnvelope {
    match error.code {
        IndexErrorCode::UnsupportedObservatoryFormat => tool_error(
            ToolErrorCode::UnsupportedObservatoryFormat,
            "This Observatory format is not supported.",
        ),
        _ => index_not_ready(),
    }
}

pub(super) fn index_not_ready() -> ToolErrorEnvelope {
    tool_error(
        ToolErrorCode::IndexUnavailable,
        "The Sky index is not ready.",
    )
}

/// One public definition of the checkout with its Region and verification state (`SS-R15`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SymbolDefinition {
    pub(super) region: String,
    pub(super) locator: String,
    pub(super) lines: usize,
    pub(super) documented: bool,
}

/// An immutable view of one generation, shared by every search that pins it (`E9`).
///
/// It holds the rows, the Star vectors in one row-major matrix in Star ID order, the
/// Constellation graph, the public symbols, and the approximate index built on first use.
pub struct GenerationSnapshot {
    pub(super) rows: GenerationRows,
    pub(super) dimension: usize,
    pub(super) constellation_pos: HashMap<ConstellationId, usize>,
    pub(super) star_pos: HashMap<StarId, usize>,
    pub(super) matrix: Arc<Vec<f32>>,
    /// Row of each Star in `matrix`, or `None` when the Star has no valid vector.
    pub(super) star_row: Vec<Option<usize>>,
    /// Star of each row of `matrix`.
    pub(super) row_star: Vec<usize>,
    pub(super) edges: Vec<DirectedLineEdge>,
    pub(super) degrees: HashMap<ConstellationId, usize>,
    pub(super) hubs: HashSet<ConstellationId>,
    /// Distinct Constellation regions, used to place a file in a Region.
    pub(super) regions: Vec<String>,
    /// Public definitions, or `None` when the index predates the table (`4-Q44`).
    pub(super) symbols: Option<Vec<SymbolDefinition>>,
    bases_complete: bool,
    ann: Mutex<Option<(HnswParams, Arc<HnswIndex>)>>,
}

impl std::fmt::Debug for GenerationSnapshot {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GenerationSnapshot")
            .field("generation", &self.rows.generation)
            .field("stars", &self.rows.stars.len())
            .field("constellations", &self.rows.constellations.len())
            .finish()
    }
}

impl GenerationSnapshot {
    /// Reads the rows of `generation` and derives the search structures.
    pub fn load(
        handle: &SkyIndexHandle,
        generation: &GenerationIdentity,
    ) -> Result<Arc<Self>, ToolErrorEnvelope> {
        let rows = read_generation_rows(handle, generation).map_err(|error| index_error(&error))?;
        Ok(Arc::new(Self::from_rows(rows)))
    }

    fn from_rows(mut rows: GenerationRows) -> Self {
        let dimension = rows
            .stars
            .iter()
            .find_map(|star| star.vector.as_ref().map(Vec::len))
            .or_else(|| {
                rows.constellations
                    .iter()
                    .find_map(|constellation| constellation.vector.as_ref().map(Vec::len))
            })
            .unwrap_or(0);
        for constellation in &mut rows.constellations {
            if constellation
                .vector
                .as_ref()
                .is_some_and(|vector| vector.len() != dimension)
            {
                constellation.vector = None;
            }
        }
        let mut matrix = Vec::new();
        let mut star_row = Vec::with_capacity(rows.stars.len());
        let mut row_star = Vec::new();
        for (index, star) in rows.stars.iter_mut().enumerate() {
            match star
                .vector
                .take()
                .filter(|vector| vector.len() == dimension)
            {
                Some(vector) => {
                    star_row.push(Some(row_star.len()));
                    row_star.push(index);
                    matrix.extend(vector);
                }
                None => star_row.push(None),
            }
        }
        let constellation_pos: HashMap<_, _> = rows
            .constellations
            .iter()
            .enumerate()
            .map(|(index, constellation)| (constellation.id.clone(), index))
            .collect();
        let star_pos: HashMap<_, _> = rows
            .stars
            .iter()
            .enumerate()
            .map(|(index, star)| (star.id.clone(), index))
            .collect();
        let edges: Vec<DirectedLineEdge> = rows
            .lines
            .iter()
            .filter(|line| {
                constellation_pos.contains_key(&line.source)
                    && constellation_pos.contains_key(&line.target)
            })
            .map(|line| DirectedLineEdge {
                source: line.source.clone(),
                target: line.target.clone(),
                line_type: line.line_type,
            })
            .collect();
        let degrees = constellation_degrees(
            rows.constellations
                .iter()
                .map(|constellation| &constellation.id),
            &edges,
        );
        let hubs = rows
            .constellations
            .iter()
            .filter(|constellation| constellation.constellation_type == ConstellationType::Hub)
            .map(|constellation| constellation.id.clone())
            .collect();
        let regions: Vec<String> = rows
            .constellations
            .iter()
            .filter_map(|constellation| constellation.region.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let symbols = symbol_definitions(&rows);
        let bases_complete = rows.stars.iter().all(|star| star.base.is_some());
        Self {
            rows,
            dimension,
            constellation_pos,
            star_pos,
            matrix: Arc::new(matrix),
            star_row,
            row_star,
            edges,
            degrees,
            hubs,
            regions,
            symbols,
            bases_complete,
            ann: Mutex::new(None),
        }
    }

    pub fn generation(&self) -> &GenerationIdentity {
        &self.rows.generation
    }

    pub fn model_digest(&self) -> &str {
        &self.rows.model_digest
    }

    /// True when the index predates a table or column the search needs (`4-Q44`, `4-Q47`).
    /// Coverage is then unknown, never zero, and the project needs a rebuild.
    pub fn needs_rebuild(&self) -> bool {
        !self.bases_complete || self.symbols.is_none()
    }

    /// Unit vector of the Star at `index`, when it has a valid one.
    pub(super) fn star_vector(&self, index: usize) -> Option<&[f32]> {
        let row = (*self.star_row.get(index)?)?;
        self.matrix
            .get(row * self.dimension..(row + 1) * self.dimension)
    }

    /// The approximate index over every Star vector, built on the first search that needs it.
    pub(super) fn ann_index(&self, params: HnswParams) -> Option<Arc<HnswIndex>> {
        let mut cached = self.ann.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((known, index)) = cached.as_ref()
            && *known == params
        {
            return Some(Arc::clone(index));
        }
        let index = Arc::new(HnswIndex::build(
            self.dimension,
            Arc::clone(&self.matrix),
            params,
        )?);
        *cached = Some((params, Arc::clone(&index)));
        Some(index)
    }
}

/// Public definitions with the verification state derived from the generation's Stars.
///
/// A definition is documented when a verified Star holds a verified Coordinate on the same
/// path whose resolved symbol is the definition's locator (`SS-R15`).
fn symbol_definitions(rows: &GenerationRows) -> Option<Vec<SymbolDefinition>> {
    let PublicSymbolTable::Ready(stored) = &rows.public_symbols else {
        return None;
    };
    let mut verified: HashSet<(&str, &str)> = HashSet::new();
    for star in rows
        .stars
        .iter()
        .filter(|star| star.state == StarState::Verified)
    {
        for coordinate in &star.coordinates {
            if coordinate.state == crate::coordinates::CoordinateState::Verified
                && let (Some(path), Some(symbol)) = (
                    coordinate.path.as_deref(),
                    coordinate.resolved_symbol.as_deref(),
                )
            {
                verified.insert((path, symbol));
            }
        }
    }
    Some(
        stored
            .iter()
            .map(|row| SymbolDefinition {
                region: row.region.clone(),
                locator: row.locator.clone(),
                lines: row.end_line.saturating_sub(row.start_line) as usize + 1,
                documented: verified.contains(&(row.path.as_str(), row.locator.as_str())),
            })
            .collect(),
    )
}

/// Computes the project's [`CoverageReport`] directly from an active generation's index rows
/// (`SS-R15`, `4-Q46`, `4-Q98`).
///
/// When the denominator is absent (`public_symbols` is unavailable or empty), returns an empty
/// [`CoverageReport`] with `overall == None` and `ui_label == ""`.
pub fn coverage_report_for_generation(rows: &GenerationRows) -> super::CoverageReport {
    let Some(definitions) = symbol_definitions(rows) else {
        return super::coverage::compute_sky_coverage(&[]);
    };
    let spans: Vec<super::PublicSymbolSpan> = definitions
        .into_iter()
        .map(|def| super::PublicSymbolSpan {
            region: def.region,
            symbol_locator: def.locator,
            physical_lines: def.lines,
            has_verified_star: def.documented,
        })
        .collect();
    super::coverage::compute_sky_coverage(&spans)
}

/// One project's index, pinned to a generation, with the state the host supplies per request (`4-Q40`).
///
/// `checkout_root` is optional: a source without code (a future Nebula) is not revalidated
/// against files and does not count toward the code coverage.
#[derive(Debug, Clone)]
pub struct SearchSource {
    pub(super) origin: ResultOrigin,
    pub(super) handle: SkyIndexHandle,
    pub(super) snapshot: Arc<GenerationSnapshot>,
    pub(super) checkout_root: Option<PathBuf>,
    pub(super) changed_files: Vec<String>,
    pub(super) recent_pulses: Vec<String>,
}

impl SearchSource {
    /// Reads `generation` and pins it for the searches that use this source.
    pub fn load(
        handle: &SkyIndexHandle,
        generation: &GenerationIdentity,
        checkout_root: Option<PathBuf>,
        changed_files: Vec<String>,
        recent_pulses: Vec<String>,
    ) -> Result<Self, ToolErrorEnvelope> {
        let snapshot = GenerationSnapshot::load(handle, generation)?;
        Ok(Self::with_snapshot(
            handle,
            snapshot,
            checkout_root,
            changed_files,
            recent_pulses,
        ))
    }

    /// Reuses a snapshot a caller already holds for this generation.
    pub fn with_snapshot(
        handle: &SkyIndexHandle,
        snapshot: Arc<GenerationSnapshot>,
        checkout_root: Option<PathBuf>,
        changed_files: Vec<String>,
        recent_pulses: Vec<String>,
    ) -> Self {
        Self {
            origin: ResultOrigin::project(snapshot.generation().project_id.clone()),
            handle: handle.clone(),
            snapshot,
            checkout_root,
            changed_files,
            recent_pulses,
        }
    }

    pub fn origin(&self) -> &ResultOrigin {
        &self.origin
    }

    pub fn snapshot(&self) -> &Arc<GenerationSnapshot> {
        &self.snapshot
    }
}
