use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use ikore_text_policy::lower_hex;
use ikore_text_policy::secret_redactor::SANITIZATION_POLICY_VERSION;
use rusqlite::{Connection, params};
use sha2::{Digest, Sha256};

use crate::coordinates::{
    CoordinateErrorCode, CoordinateResolution, CoordinateSpec, CoordinateState, CoordinatesConfig,
    StarState, aggregate_star_state, resolve_coordinate, validate_coordinate_source_safety,
};
use crate::observatory::{
    Constellation, ConstellationId, Star, StarAuthor, StarId, StarLine, StarMetadataRecord,
    compute_section_base, locate_section_intro_span,
};

use super::database::{index_unavailable, observatory_error};
use super::embeddings::clean_star_fields;
use super::metrics::{CheckoutMetrics, compute_sky_metrics};
use super::{
    EmbeddingModelPin, EmbeddingProjection, GenerationIdentity, IndexError, IndexErrorCode,
    build_constellation_embedding_input_from_markdown, build_star_embedding_input,
};

pub(super) struct ProjectionContext<'a> {
    pub(super) root: &'a Path,
    pub(super) project_id: &'a str,
    pub(super) pin: &'a EmbeddingModelPin,
    pub(super) coordinates: &'a CoordinatesConfig,
    pub(super) metadata: HashMap<&'a StarId, &'a StarMetadataRecord>,
}

pub(super) fn metadata_by_id(
    records: &[StarMetadataRecord],
) -> HashMap<&StarId, &StarMetadataRecord> {
    records
        .iter()
        .map(|record| {
            let id = match record {
                StarMetadataRecord::Live { star_id, .. }
                | StarMetadataRecord::Tombstone { star_id, .. } => star_id,
            };
            (id, record)
        })
        .collect()
}

pub(super) struct PreparedConstellation {
    constellation: Constellation,
    hash: String,
    section_bases: String,
    embedding: Option<EmbeddingProjection>,
    stars: Vec<PreparedStar>,
}

struct PreparedStar {
    star: Star,
    title: String,
    heading: String,
    text: String,
    text_hash: String,
    embedding: EmbeddingProjection,
    state: StarState,
    author: StarAuthor,
    origin_pulse: Option<String>,
    last_pulse: Option<String>,
    resolutions: Vec<CoordinateResolution>,
}

pub(super) fn prepare_constellation(
    context: &ProjectionContext<'_>,
    constellation: Constellation,
    markdown: &str,
) -> Result<PreparedConstellation, IndexError> {
    let embedding = build_constellation_embedding_input_from_markdown(
        markdown,
        context.project_id,
        context.pin,
        SANITIZATION_POLICY_VERSION,
    )?;
    let mut section_bases = BTreeMap::new();
    for heading in &constellation.headings {
        let span = locate_section_intro_span(markdown, heading).map_err(observatory_error)?;
        let base = compute_section_base(&constellation.id, heading, &span.current_trimmed_prose);
        section_bases.insert(heading, base.0);
    }
    let section_bases = serde_json::to_string(&section_bases).map_err(|_| index_unavailable())?;
    let stars = constellation
        .stars
        .iter()
        .map(|star| prepare_star(context, &constellation.title, star))
        .collect::<Result<_, _>>()?;
    Ok(PreparedConstellation {
        constellation,
        hash: sha256(markdown),
        section_bases,
        embedding,
        stars,
    })
}

fn prepare_star(
    context: &ProjectionContext<'_>,
    constellation_title: &str,
    star: &Star,
) -> Result<PreparedStar, IndexError> {
    let embedding = build_star_embedding_input(
        constellation_title,
        star,
        context.project_id,
        context.pin,
        SANITIZATION_POLICY_VERSION,
    )?;
    let (title, heading, text) = clean_star_fields(constellation_title, star)?;
    let (author, origin_pulse, last_pulse) = match context.metadata.get(&star.id) {
        Some(StarMetadataRecord::Live {
            constellation_id,
            base,
            author,
            origin_pulse,
            last_pulse,
            ..
        }) if constellation_id == &star.constellation_id => {
            if base == &star.base {
                (*author, origin_pulse.clone(), last_pulse.clone())
            } else {
                (StarAuthor::Human, origin_pulse.clone(), None)
            }
        }
        Some(StarMetadataRecord::Tombstone { .. }) => return Err(index_unavailable()),
        _ => (StarAuthor::Human, None, None),
    };
    let resolutions = star
        .primary_coordinate
        .iter()
        .chain(&star.also)
        .map(|spec| {
            validate_coordinate_source_safety(context.root, spec, context.coordinates)
                .map_err(coordinate_error)?;
            resolve_coordinate(context.root, spec, context.coordinates).map_err(coordinate_error)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let states: Vec<_> = resolutions
        .iter()
        .map(|resolution| resolution.state)
        .collect();
    Ok(PreparedStar {
        star: star.clone(),
        title,
        heading,
        text_hash: sha256(&text),
        text,
        embedding,
        state: aggregate_star_state(false, false, &states),
        author,
        origin_pulse,
        last_pulse,
        resolutions,
    })
}

fn coordinate_error(error: crate::coordinates::CoordinateError) -> IndexError {
    match error.code {
        CoordinateErrorCode::FpSecret => IndexError {
            code: IndexErrorCode::StarSecret,
            message: "Star contains protected content.".to_owned(),
        },
        CoordinateErrorCode::SanitizationFailed => IndexError {
            code: IndexErrorCode::SanitizationFailed,
            message: "Content could not be checked safely.".to_owned(),
        },
        _ => index_unavailable(),
    }
}

fn sha256(text: &str) -> String {
    lower_hex(&Sha256::digest(text.as_bytes()))
}

fn enum_name(value: impl serde::Serialize) -> Result<String, IndexError> {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(name)) => Ok(name),
        _ => Err(index_unavailable()),
    }
}

pub(super) fn write_constellation(
    connection: &Connection,
    generation: &GenerationIdentity,
    projection: &PreparedConstellation,
) -> Result<(), IndexError> {
    let con = &projection.constellation;
    let (embedding_text, cache_key) = projection
        .embedding
        .as_ref()
        .map(|embedding| {
            (
                Some(embedding.normalized_text.as_str()),
                Some(embedding.cache_key_sha256.as_str()),
            )
        })
        .unwrap_or_default();
    connection.execute(
        "INSERT INTO constellations(id, path, type, title, hash, region, section_bases_json,
                                    embedding_text, cache_key_sha256, branch_ref, from_generation)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            con.id.0,
            con.relative_path,
            enum_name(con.constellation_type)?,
            con.title,
            projection.hash,
            con.region,
            projection.section_bases,
            embedding_text,
            cache_key,
            generation.branch_ref,
            generation.seq
        ],
    )?;
    write_lines(connection, generation, &con.id, None, &con.lines)?;
    for star in &projection.stars {
        write_star(connection, generation, star)?;
    }
    Ok(())
}

fn write_star(
    connection: &Connection,
    generation: &GenerationIdentity,
    projection: &PreparedStar,
) -> Result<(), IndexError> {
    let star = &projection.star;
    let row_id: i64 = connection.query_row(
        "INSERT INTO stars(id, constellation_id, heading, kind, text, text_hash, state, author,
                           origin_pulse, last_pulse, embedding_text, cache_key_sha256,
                           branch_ref, from_generation, base)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
         RETURNING row_id",
        params![
            star.id.0,
            star.constellation_id.0,
            projection.heading,
            enum_name(star.kind)?,
            projection.text,
            projection.text_hash,
            enum_name(projection.state)?,
            enum_name(projection.author)?,
            projection.origin_pulse,
            projection.last_pulse,
            projection.embedding.normalized_text,
            projection.embedding.cache_key_sha256,
            generation.branch_ref,
            generation.seq,
            star.base.0
        ],
        |row| row.get(0),
    )?;
    connection.execute(
        "INSERT INTO stars_fts(rowid, title, heading, text) VALUES (?1, ?2, ?3, ?4)",
        params![
            row_id,
            projection.title,
            projection.heading,
            projection.text
        ],
    )?;
    let coordinates = star
        .primary_coordinate
        .iter()
        .map(|spec| ("primary", 0, spec))
        .chain(
            star.also
                .iter()
                .enumerate()
                .map(|(ordinal, spec)| ("also", ordinal, spec)),
        );
    for ((role, ordinal, spec), resolution) in coordinates.zip(&projection.resolutions) {
        let (path, symbol, fp) = match spec {
            CoordinateSpec::Pending => (None, None, None),
            CoordinateSpec::Concrete { path, symbol, fp } => {
                (Some(path.as_str()), symbol.as_deref(), Some(fp.as_str()))
            }
        };
        let verified_at =
            (resolution.state == CoordinateState::Verified).then_some(generation.head_oid.as_str());
        connection.execute(
            "INSERT INTO star_coordinates(star_row_id, star_id, role, ordinal, path, symbol,
                                           resolved_symbol, pending_symbol_update, fp, state,
                                           line, verified_at_commit, from_generation)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                row_id,
                star.id.0,
                role,
                ordinal,
                path,
                symbol,
                resolution.resolved_symbol,
                resolution.pending_symbol_update,
                fp,
                enum_name(resolution.state)?,
                resolution.line,
                verified_at,
                generation.seq
            ],
        )?;
    }
    write_lines(
        connection,
        generation,
        &star.constellation_id,
        Some(&star.id),
        &star.lines,
    )
}

fn write_lines(
    connection: &Connection,
    generation: &GenerationIdentity,
    source: &ConstellationId,
    star: Option<&StarId>,
    lines: &[StarLine],
) -> Result<(), IndexError> {
    let mut statement = connection.prepare_cached(
        "INSERT INTO lines(source_constellation, source_star, target_constellation, type,
                           branch_ref, from_generation) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?;
    for line in lines {
        let target = line
            .target_constellation
            .as_ref()
            .ok_or_else(index_unavailable)?;
        statement.execute(params![
            source.0,
            star.map(|star| &star.0),
            target.0,
            enum_name(line.line_type)?,
            generation.branch_ref,
            generation.seq
        ])?;
    }
    Ok(())
}

pub(super) fn write_tombstone(
    connection: &Connection,
    generation: &GenerationIdentity,
    star: &StarId,
    constellation: &ConstellationId,
) -> Result<(), IndexError> {
    connection.execute(
        "INSERT INTO stars(id, constellation_id, state, branch_ref, from_generation)
         VALUES (?1, ?2, 'tombstone', ?3, ?4)",
        params![
            star.0,
            constellation.0,
            generation.branch_ref,
            generation.seq
        ],
    )?;
    Ok(())
}

pub(super) fn write_quarantined_star(
    connection: &Connection,
    generation: &GenerationIdentity,
    star: &StarId,
    constellation: &ConstellationId,
) -> Result<(), IndexError> {
    connection.execute(
        "INSERT INTO stars(id, constellation_id, state, branch_ref, from_generation)
         VALUES (?1, ?2, 'quarantined', ?3, ?4)",
        params![
            star.0,
            constellation.0,
            generation.branch_ref,
            generation.seq
        ],
    )?;
    Ok(())
}

pub(super) fn write_metrics(
    connection: &Connection,
    generation: &GenerationIdentity,
    checkout: &CheckoutMetrics,
) -> Result<(), IndexError> {
    let range = params![generation.branch_ref, generation.seq];
    let constellations = connection
        .prepare(
            "SELECT id FROM constellations WHERE branch_ref = ?1 AND from_generation <= ?2
           AND (to_generation IS NULL OR to_generation > ?2)",
        )?
        .query_map(range, |row| row.get(0).map(ConstellationId))?
        .collect::<Result<Vec<_>, _>>()?;
    let edges = connection
        .prepare(
            "SELECT source_constellation, target_constellation FROM lines
         WHERE branch_ref = ?1 AND from_generation <= ?2
           AND (to_generation IS NULL OR to_generation > ?2)",
        )?
        .query_map(range, |row| {
            Ok((ConstellationId(row.get(0)?), ConstellationId(row.get(1)?)))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let searchable = connection.query_row(
        "SELECT count(*) FROM stars WHERE branch_ref = ?1 AND from_generation <= ?2
           AND (to_generation IS NULL OR to_generation > ?2)
           AND state IN ('verified','unverified','pending','stale')",
        range,
        |row| row.get(0),
    )?;
    let metrics = compute_sky_metrics(&constellations, &edges, searchable);
    let files = serde_json::to_string(&checkout.files).map_err(|_| index_unavailable())?;
    let lines = serde_json::to_string(&checkout.lines).map_err(|_| index_unavailable())?;
    connection.execute(
        "INSERT INTO sky_metrics(generation_seq, constellations, searchable_stars, unique_lines,
                                 files_by_language, lines_by_language, public_symbols, mean_degree,
                                 median_degree, p95_degree, max_degree)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            generation.seq,
            metrics.constellations,
            metrics.searchable_stars,
            edges.len(),
            files,
            lines,
            checkout.public_symbols,
            metrics.mean_degree,
            metrics.median_degree,
            metrics.p95_degree,
            metrics.max_degree
        ],
    )?;
    Ok(())
}
