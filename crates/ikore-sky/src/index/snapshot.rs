//! Consistent read of one generation of the Sky index for the search (`SS-R05`–`SS-R15`, `E9`).
//!
//! The reader runs inside one read transaction, so the rows always belong to the requested
//! generation even while a writer publishes a newer one.

use std::collections::{BTreeMap, HashMap};

use rusqlite::{Connection, OptionalExtension, params};
use serde::de::DeserializeOwned;

use crate::coordinates::{CoordinateSpec, CoordinateState, LanguageProfile, StarState};
use crate::observatory::{
    ConstellationId, ConstellationType, LineType, StarId, StarKind, StarRevisionBase,
};

use super::database::{connect, index_unavailable, project_id, require_generation};
use super::metrics::{PublicSymbolTable, load_public_symbols};
use super::{GenerationIdentity, IndexError, SkyIndexHandle, SkyMetrics};

/// Document order inside the requested feature's immutable generation. The index
/// inserts each note's Stars in their Markdown order.
pub fn feature_star_ids_in_document_order(
    handle: &SkyIndexHandle,
    generation: &GenerationIdentity,
    feature: &ConstellationId,
    limit: usize,
) -> Result<Vec<StarId>, IndexError> {
    let mut connection = connect(handle, false)?;
    let tx = connection.transaction()?;
    require_generation(&tx, project_id(handle)?, generation)?;
    let mut statement = tx.prepare(
        "SELECT id FROM stars WHERE branch_ref = ?1 AND constellation_id = ?2
         AND from_generation <= ?3 AND (to_generation IS NULL OR to_generation > ?3)
         AND state IN ('verified','unverified','pending','stale')
         ORDER BY row_id LIMIT ?4",
    )?;
    let rows = statement.query_map(
        params![generation.branch_ref, feature.0, generation.seq, limit],
        |row| row.get(0).map(StarId),
    )?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// A single Star included in a host-internal pre-flight decision unit (`1b-Q4`, `4-Q120`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecisionStarRecord {
    pub id: StarId,
    pub kind: StarKind,
    pub text: String,
    pub stale: bool,
}

/// Deterministic decision unit returned by the host-internal M6 pre-flight reader (`1b-Q4`, `4-Q120`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkyDecisionUnit {
    pub constellation_id: ConstellationId,
    /// Path relative to `observatory/` (for example `decisions/storage.md`).
    pub relative_path: String,
    /// Constellation title for `type: decision`, or `"Decisions in <title>"` for other Constellations.
    pub title: String,
    pub is_decision_constellation: bool,
    /// Eligible Stars in document order (`ORDER BY row_id`), excluding `quarantined` and `tombstone`.
    pub stars: Vec<DecisionStarRecord>,
    /// True when reachable via outgoing Lines from the active feature Constellation.
    pub linked_to_feature: bool,
}

/// Host-internal read of decision Constellations and `kind: decision` Stars from `generation`
/// without grants, budget debits, or search traces (`1b-Q4`, `4-Q120`).
pub fn read_host_internal_decisions(
    handle: &SkyIndexHandle,
    generation: &GenerationIdentity,
    feature_constellation_path: Option<&str>,
) -> Result<Vec<SkyDecisionUnit>, IndexError> {
    use std::collections::{BTreeSet, VecDeque};

    let mut connection = connect(handle, false)?;
    let tx = connection.transaction()?;
    require_generation(&tx, project_id(handle)?, generation)?;

    let mut con_stmt = tx.prepare(
        "SELECT id, path, type, title
         FROM constellations
         WHERE branch_ref = ?1 AND from_generation <= ?2
           AND (to_generation IS NULL OR to_generation > ?2)
         ORDER BY path",
    )?;
    let constellations: Vec<(ConstellationId, String, ConstellationType, String)> = con_stmt
        .query_map(params![generation.branch_ref, generation.seq], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .map(|(id, path, kind, title)| Ok((ConstellationId(id), path, parse_enum(&kind)?, title)))
        .collect::<Result<Vec<_>, IndexError>>()?;

    let mut linked_ids: BTreeSet<ConstellationId> = BTreeSet::new();
    if let Some(feature_path) = feature_constellation_path
        && let Some((feature_id, _, _, _)) = constellations
            .iter()
            .find(|(_, path, _, _)| path.eq_ignore_ascii_case(feature_path))
    {
        let mut adj: HashMap<ConstellationId, Vec<ConstellationId>> = HashMap::new();
        let mut line_stmt = tx.prepare(
            "SELECT source_constellation, target_constellation
             FROM lines
             WHERE branch_ref = ?1 AND from_generation <= ?2
               AND (to_generation IS NULL OR to_generation > ?2)
             ORDER BY row_id",
        )?;
        let line_rows = line_stmt
            .query_map(params![generation.branch_ref, generation.seq], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        for (source, target) in line_rows {
            adj.entry(ConstellationId(source))
                .or_default()
                .push(ConstellationId(target));
        }
        let mut queue = VecDeque::new();
        linked_ids.insert(feature_id.clone());
        queue.push_back(feature_id.clone());
        while let Some(current) = queue.pop_front() {
            if let Some(targets) = adj.get(&current) {
                for target in targets {
                    if linked_ids.insert(target.clone()) {
                        queue.push_back(target.clone());
                    }
                }
            }
        }
    }

    let mut star_stmt = tx.prepare(
        "SELECT id, constellation_id, kind, text, state
         FROM stars
         WHERE branch_ref = ?1 AND from_generation <= ?2
           AND (to_generation IS NULL OR to_generation > ?2)
           AND state IN ('verified','unverified','pending','stale')
         ORDER BY row_id",
    )?;
    let mut stars_by_con: HashMap<ConstellationId, Vec<DecisionStarRecord>> = HashMap::new();
    let star_rows = star_stmt
        .query_map(params![generation.branch_ref, generation.seq], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (id, constellation_id, kind, text, state) in star_rows {
        let kind: StarKind = parse_enum(&kind.ok_or_else(index_unavailable)?)?;
        let state: StarState = parse_enum(&state)?;
        stars_by_con
            .entry(ConstellationId(constellation_id))
            .or_default()
            .push(DecisionStarRecord {
                id: StarId(id),
                kind,
                text: text.unwrap_or_default(),
                stale: state == StarState::Stale,
            });
    }

    let mut units = Vec::new();
    for (id, path, constellation_type, title) in constellations {
        let is_decision = constellation_type == ConstellationType::Decision;
        let all_stars = stars_by_con.remove(&id).unwrap_or_default();
        let stars: Vec<DecisionStarRecord> = if is_decision {
            all_stars
        } else {
            all_stars
                .into_iter()
                .filter(|star| star.kind == StarKind::Decision)
                .collect()
        };
        if stars.is_empty() {
            continue;
        }
        let unit_title = if is_decision {
            title
        } else {
            format!("Decisions in {title}")
        };
        let linked = linked_ids.contains(&id);
        units.push(SkyDecisionUnit {
            constellation_id: id,
            relative_path: path,
            title: unit_title,
            is_decision_constellation: is_decision,
            stars,
            linked_to_feature: linked,
        });
    }
    units.sort_by(|left, right| {
        (
            !left.linked_to_feature,
            left.relative_path.to_ascii_lowercase(),
        )
            .cmp(&(
                !right.linked_to_feature,
                right.relative_path.to_ascii_lowercase(),
            ))
    });
    Ok(units)
}

/// A Constellation row with its embedding, when the index holds a valid one.
#[derive(Debug, Clone, PartialEq)]
pub struct SnapshotConstellation {
    pub id: ConstellationId,
    pub path: String,
    pub constellation_type: ConstellationType,
    pub title: String,
    pub region: Option<String>,
    pub vector: Option<Vec<f32>>,
}

/// A Coordinate row. The `fp` stays inside the crate and never reaches a projection (`C6`).
#[derive(Clone, PartialEq)]
pub struct SnapshotCoordinate {
    pub is_primary: bool,
    pub path: Option<String>,
    pub symbol: Option<String>,
    pub resolved_symbol: Option<String>,
    pub state: CoordinateState,
    pub line: Option<u32>,
    pub(crate) fp: Option<String>,
}

impl std::fmt::Debug for SnapshotCoordinate {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SnapshotCoordinate")
            .field("is_primary", &self.is_primary)
            .field("path", &self.path)
            .field("symbol", &self.symbol)
            .field("resolved_symbol", &self.resolved_symbol)
            .field("state", &self.state)
            .field("line", &self.line)
            .field("fp", &self.fp.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

impl SnapshotCoordinate {
    /// The Coordinate as a specification, or `None` when it has no fingerprint to resolve.
    pub(crate) fn spec(&self) -> Option<CoordinateSpec> {
        match (&self.path, &self.fp) {
            (None, _) => Some(CoordinateSpec::Pending),
            (Some(path), Some(fp)) => Some(CoordinateSpec::Concrete {
                path: path.clone(),
                symbol: self.symbol.clone(),
                fp: fp.clone(),
            }),
            (Some(_), None) => None,
        }
    }
}

/// A searchable Star row (`verified`, `unverified`, `pending`, or `stale`).
#[derive(Debug, Clone, PartialEq)]
pub struct SnapshotStar {
    pub id: StarId,
    pub constellation_id: ConstellationId,
    pub heading: String,
    pub kind: StarKind,
    pub text: String,
    pub state: StarState,
    pub origin_pulse: Option<String>,
    pub last_pulse: Option<String>,
    /// Revision token of the callout. Absent in rows written before `4-Q47`.
    pub base: Option<StarRevisionBase>,
    pub vector: Option<Vec<f32>>,
    pub coordinates: Vec<SnapshotCoordinate>,
    /// Lines declared in this Star, in document order, as `(type, target Constellation)`.
    pub lines: Vec<(LineType, ConstellationId)>,
}

/// A Line row between Constellations, declared in the note or in one of its Stars.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotLine {
    pub source: ConstellationId,
    pub source_star: Option<StarId>,
    pub target: ConstellationId,
    pub line_type: LineType,
}

/// Every row the search needs from one generation.
#[derive(Debug)]
pub struct GenerationRows {
    pub generation: GenerationIdentity,
    pub model_digest: String,
    pub source_root: Option<String>,
    pub constellations: Vec<SnapshotConstellation>,
    pub stars: Vec<SnapshotStar>,
    pub lines: Vec<SnapshotLine>,
    pub metrics: SkyMetrics,
    pub public_symbols: PublicSymbolTable,
}

fn parse_enum<T: DeserializeOwned>(name: &str) -> Result<T, IndexError> {
    serde_json::from_value(serde_json::Value::String(name.to_owned()))
        .map_err(|_| index_unavailable())
}

/// Decodes a stored `f32` little-endian vector and normalizes it to a unit vector.
///
/// A blob of the wrong shape, a non-finite value, or a zero norm yields `None`.
fn decode_vector(blob: Option<Vec<u8>>) -> Option<Vec<f32>> {
    let bytes = blob?;
    if bytes.is_empty() || bytes.len() % 4 != 0 {
        return None;
    }
    let (chunks, rest) = bytes.as_chunks::<4>();
    if !rest.is_empty() {
        return None;
    }
    let mut vector = Vec::with_capacity(chunks.len());
    for chunk in chunks {
        let value = f32::from_le_bytes(*chunk);
        if !value.is_finite() {
            return None;
        }
        vector.push(value);
    }
    let norm = vector
        .iter()
        .map(|value| f64::from(*value).powi(2))
        .sum::<f64>()
        .sqrt();
    if !norm.is_finite() || norm <= 0.0 {
        return None;
    }
    Some(
        vector
            .into_iter()
            .map(|value| (f64::from(value) / norm) as f32)
            .collect(),
    )
}

/// A quarantined Star row present in a generation for UI visibility (`4-Q98`), kept strictly
/// out of search snapshots (`HE-R04`, `BS-R09`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuarantinedStarRow {
    pub id: StarId,
    pub constellation_id: ConstellationId,
    pub heading: String,
    pub kind: Option<StarKind>,
    pub text: String,
}

/// Reads quarantined Stars in `generation` for UI status display without exposing them to search.
pub fn read_quarantined_stars(
    handle: &SkyIndexHandle,
    generation: &GenerationIdentity,
) -> Result<Vec<QuarantinedStarRow>, IndexError> {
    let mut connection = connect(handle, false)?;
    let transaction = connection.transaction()?;
    require_generation(&transaction, project_id(handle)?, generation)?;
    let mut statement = transaction.prepare(
        "SELECT id, constellation_id, heading, kind, text
         FROM stars
         WHERE branch_ref = ?1 AND from_generation <= ?2
           AND (to_generation IS NULL OR to_generation > ?2)
           AND state = 'quarantined'
         ORDER BY id",
    )?;
    let rows = statement.query_map(params![generation.branch_ref, generation.seq], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, Option<String>>(3)?,
            row.get::<_, Option<String>>(4)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (id, constellation_id, heading, kind, text) = row?;
        out.push(QuarantinedStarRow {
            id: StarId(id),
            constellation_id: ConstellationId(constellation_id),
            heading: heading.unwrap_or_default(),
            kind: kind.as_deref().and_then(|value| parse_enum(value).ok()),
            text: text.unwrap_or_default(),
        });
    }
    Ok(out)
}

/// Reads the rows of `generation` in one consistent transaction.
pub fn read_generation_rows(
    handle: &SkyIndexHandle,
    generation: &GenerationIdentity,
) -> Result<GenerationRows, IndexError> {
    let mut connection = connect(handle, false)?;
    let transaction = connection.transaction()?;
    require_generation(&transaction, project_id(handle)?, generation)?;
    let (model_digest, source_root): (String, Option<String>) = transaction.query_row(
        "SELECT model_digest, source_root FROM sky_generations WHERE generation_seq = ?1",
        [generation.seq],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let constellations = read_constellations(&transaction, generation, &model_digest)?;
    let mut stars = read_stars(&transaction, generation, &model_digest)?;
    let lines = read_lines(&transaction, generation)?;
    attach_star_lines(&mut stars, &lines);
    let metrics = read_metrics(&transaction, generation)?;
    let public_symbols = load_public_symbols(&transaction, generation)?;
    Ok(GenerationRows {
        generation: generation.clone(),
        model_digest,
        source_root,
        constellations,
        stars,
        lines,
        metrics,
        public_symbols,
    })
}

/// Copies each Star's declared Lines, in document order, onto the Star.
fn attach_star_lines(stars: &mut [SnapshotStar], lines: &[SnapshotLine]) {
    let positions: HashMap<StarId, usize> = stars
        .iter()
        .enumerate()
        .map(|(index, star)| (star.id.clone(), index))
        .collect();
    for line in lines {
        let position = line
            .source_star
            .as_ref()
            .and_then(|star| positions.get(star));
        if let Some(star) = position.and_then(|index| stars.get_mut(*index)) {
            star.lines.push((line.line_type, line.target.clone()));
        }
    }
}

fn read_constellations(
    connection: &Connection,
    generation: &GenerationIdentity,
    model_digest: &str,
) -> Result<Vec<SnapshotConstellation>, IndexError> {
    let mut statement = connection.prepare(
        "SELECT c.id, c.path, c.type, c.title, c.region, e.vector
         FROM constellations c
         LEFT JOIN constellation_embeddings e
           ON e.id = c.id AND e.cache_key_sha256 = c.cache_key_sha256 AND e.model_digest = ?3
         WHERE c.branch_ref = ?1 AND c.from_generation <= ?2
           AND (c.to_generation IS NULL OR c.to_generation > ?2)
         ORDER BY c.id",
    )?;
    let rows = statement.query_map(
        params![generation.branch_ref, generation.seq, model_digest],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<Vec<u8>>>(5)?,
            ))
        },
    )?;
    let mut constellations = Vec::new();
    for row in rows {
        let (id, path, kind, title, region, vector) = row?;
        constellations.push(SnapshotConstellation {
            id: ConstellationId(id),
            path,
            constellation_type: parse_enum(&kind)?,
            title,
            region,
            vector: decode_vector(vector),
        });
    }
    Ok(constellations)
}

fn read_stars(
    connection: &Connection,
    generation: &GenerationIdentity,
    model_digest: &str,
) -> Result<Vec<SnapshotStar>, IndexError> {
    let mut statement = connection.prepare(
        "SELECT s.row_id, s.id, s.constellation_id, s.heading, s.kind, s.text, s.state,
                s.origin_pulse, s.last_pulse, s.base, e.vector
         FROM stars s
         LEFT JOIN star_embeddings e
           ON e.id = s.id AND e.cache_key_sha256 = s.cache_key_sha256 AND e.model_digest = ?3
         WHERE s.branch_ref = ?1 AND s.from_generation <= ?2
           AND (s.to_generation IS NULL OR s.to_generation > ?2)
           AND s.state IN ('verified','unverified','pending','stale')
         ORDER BY s.id",
    )?;
    let rows = statement.query_map(
        params![generation.branch_ref, generation.seq, model_digest],
        |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, Option<String>>(7)?,
                row.get::<_, Option<String>>(8)?,
                row.get::<_, Option<String>>(9)?,
                row.get::<_, Option<Vec<u8>>>(10)?,
            ))
        },
    )?;
    let mut stars = Vec::new();
    let mut by_row: HashMap<i64, usize> = HashMap::new();
    for row in rows {
        let (row_id, id, constellation, heading, kind, text, state, origin, last, base, vector) =
            row?;
        by_row.insert(row_id, stars.len());
        stars.push(SnapshotStar {
            id: StarId(id),
            constellation_id: ConstellationId(constellation),
            heading: heading.unwrap_or_default(),
            kind: parse_enum(&kind.ok_or_else(index_unavailable)?)?,
            text: text.unwrap_or_default(),
            state: parse_enum(&state)?,
            origin_pulse: origin,
            last_pulse: last,
            base: base.map(StarRevisionBase),
            vector: decode_vector(vector),
            coordinates: Vec::new(),
            lines: Vec::new(),
        });
    }
    read_coordinates(connection, generation, &by_row, &mut stars)?;
    Ok(stars)
}

fn read_coordinates(
    connection: &Connection,
    generation: &GenerationIdentity,
    by_row: &HashMap<i64, usize>,
    stars: &mut [SnapshotStar],
) -> Result<(), IndexError> {
    let mut statement = connection.prepare(
        "SELECT sc.star_row_id, sc.role, sc.path, sc.symbol, sc.resolved_symbol, sc.state,
                sc.line, sc.fp
         FROM star_coordinates sc JOIN stars s ON s.row_id = sc.star_row_id
         WHERE s.branch_ref = ?1 AND s.from_generation <= ?2
           AND (s.to_generation IS NULL OR s.to_generation > ?2)
           AND sc.from_generation <= ?2 AND (sc.to_generation IS NULL OR sc.to_generation > ?2)
         ORDER BY sc.star_row_id, CASE sc.role WHEN 'primary' THEN 0 ELSE 1 END, sc.ordinal",
    )?;
    let rows = statement.query_map(params![generation.branch_ref, generation.seq], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, Option<String>>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, String>(5)?,
            row.get::<_, Option<u32>>(6)?,
            row.get::<_, Option<String>>(7)?,
        ))
    })?;
    for row in rows {
        let (star_row, role, path, symbol, resolved_symbol, state, line, fp) = row?;
        let Some(&index) = by_row.get(&star_row) else {
            continue;
        };
        if let Some(star) = stars.get_mut(index) {
            star.coordinates.push(SnapshotCoordinate {
                is_primary: role == "primary",
                path,
                symbol,
                resolved_symbol,
                state: parse_enum(&state)?,
                line,
                fp,
            });
        }
    }
    Ok(())
}

fn read_lines(
    connection: &Connection,
    generation: &GenerationIdentity,
) -> Result<Vec<SnapshotLine>, IndexError> {
    let mut statement = connection.prepare(
        "SELECT source_constellation, source_star, target_constellation, type FROM lines
         WHERE branch_ref = ?1 AND from_generation <= ?2
           AND (to_generation IS NULL OR to_generation > ?2)
         ORDER BY row_id",
    )?;
    let rows = statement.query_map(params![generation.branch_ref, generation.seq], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<String>>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
        ))
    })?;
    let mut lines = Vec::new();
    for row in rows {
        let (source, source_star, target, line_type) = row?;
        lines.push(SnapshotLine {
            source: ConstellationId(source),
            source_star: source_star.map(StarId),
            target: ConstellationId(target),
            line_type: parse_enum(&line_type)?,
        });
    }
    Ok(lines)
}

/// The `sky_metrics` row of a generation, as stored.
struct MetricsRow {
    constellations: usize,
    searchable_stars: usize,
    unique_lines: usize,
    files_by_language: String,
    lines_by_language: String,
    public_symbols: usize,
    mean_degree: f64,
    median_degree: usize,
    p95_degree: usize,
    max_degree: usize,
}

fn read_metrics(
    connection: &Connection,
    generation: &GenerationIdentity,
) -> Result<SkyMetrics, IndexError> {
    let stored = connection
        .query_row(
            "SELECT constellations, searchable_stars, unique_lines, files_by_language,
                    lines_by_language, public_symbols, mean_degree, median_degree,
                    p95_degree, max_degree
             FROM sky_metrics WHERE generation_seq = ?1",
            [generation.seq],
            |row| {
                Ok(MetricsRow {
                    constellations: row.get(0)?,
                    searchable_stars: row.get(1)?,
                    unique_lines: row.get(2)?,
                    files_by_language: row.get(3)?,
                    lines_by_language: row.get(4)?,
                    public_symbols: row.get(5)?,
                    mean_degree: row.get(6)?,
                    median_degree: row.get(7)?,
                    p95_degree: row.get(8)?,
                    max_degree: row.get(9)?,
                })
            },
        )
        .optional()?
        .ok_or_else(index_unavailable)?;
    let files_by_language: BTreeMap<LanguageProfile, usize> =
        serde_json::from_str(&stored.files_by_language).map_err(|_| index_unavailable())?;
    let lines_by_language: BTreeMap<LanguageProfile, usize> =
        serde_json::from_str(&stored.lines_by_language).map_err(|_| index_unavailable())?;
    Ok(SkyMetrics {
        constellations: stored.constellations,
        searchable_stars: stored.searchable_stars,
        unique_lines: stored.unique_lines,
        files_by_language,
        lines_by_language,
        public_symbols: stored.public_symbols,
        mean_degree: stored.mean_degree,
        median_degree: stored.median_degree,
        p95_degree: stored.p95_degree,
        max_degree: stored.max_degree,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blob(values: &[f32]) -> Vec<u8> {
        values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect()
    }

    #[test]
    fn a_stored_vector_is_normalized_and_a_malformed_one_is_rejected() {
        let decoded = decode_vector(Some(blob(&[3.0, 4.0]))).expect("valid vector");
        assert!((decoded[0] - 0.6).abs() < 1e-6 && (decoded[1] - 0.8).abs() < 1e-6);
        assert_eq!(decode_vector(None), None);
        assert_eq!(decode_vector(Some(Vec::new())), None);
        assert_eq!(decode_vector(Some(vec![0, 0, 0])), None);
        assert_eq!(decode_vector(Some(blob(&[0.0, 0.0]))), None);
        assert_eq!(decode_vector(Some(blob(&[1.0, f32::NAN]))), None);
        assert_eq!(decode_vector(Some(blob(&[f32::INFINITY, 1.0]))), None);
    }

    #[test]
    fn the_debug_output_of_a_coordinate_hides_the_fingerprint() {
        let coordinate = SnapshotCoordinate {
            is_primary: true,
            path: Some("src/a.rs".to_owned()),
            symbol: None,
            resolved_symbol: None,
            state: CoordinateState::Verified,
            line: Some(3),
            fp: Some("let secret_shape = 1".to_owned()),
        };
        let printed = format!("{coordinate:?}");
        assert!(!printed.contains("secret_shape") && printed.contains("<redacted>"));
        assert!(matches!(
            coordinate.spec(),
            Some(CoordinateSpec::Concrete { .. })
        ));
    }
}
