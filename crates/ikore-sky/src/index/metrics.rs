use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

use ikore_text_policy::sensitive_paths::{is_sensitive_directory_name, is_sensitive_file_name};

use crate::coordinates::{
    CoordinatesConfig, CoordinatesEventSink, LanguageProfile, check_f5_forbidden_file,
    extract_symbols, profile_for_path,
};
use crate::observatory::{ConstellationId, StarId, is_symlink_or_reparse_point};

use super::database::index_unavailable;
use super::{GenerationIdentity, IndexError, ScaleParameters, SkyMetrics};

pub fn compute_sky_metrics(
    constellations: &[ConstellationId],
    directed_edges: &[(ConstellationId, ConstellationId)],
    searchable_stars: usize,
) -> SkyMetrics {
    let mut neighbors: HashMap<_, HashSet<_>> = constellations
        .iter()
        .map(|id| (id, HashSet::new()))
        .collect();
    let mut unique = HashSet::new();
    for (source, target) in directed_edges {
        if neighbors.contains_key(source) && neighbors.contains_key(target) {
            unique.insert((source, target));
            if source != target {
                neighbors.entry(source).or_default().insert(target);
                neighbors.entry(target).or_default().insert(source);
            }
        }
    }
    let mut degrees: Vec<_> = neighbors.values().map(HashSet::len).collect();
    degrees.sort_unstable();
    let nearest_rank = |percent: usize| {
        degrees
            .get((degrees.len() * percent).div_ceil(100).saturating_sub(1))
            .copied()
            .unwrap_or_default()
    };
    SkyMetrics {
        constellations: degrees.len(),
        searchable_stars,
        unique_lines: unique.len(),
        files_by_language: BTreeMap::new(),
        lines_by_language: BTreeMap::new(),
        public_symbols: 0,
        mean_degree: if degrees.is_empty() {
            0.0
        } else {
            degrees.iter().sum::<usize>() as f64 / degrees.len() as f64
        },
        median_degree: nearest_rank(50usize),
        p95_degree: nearest_rank(95usize),
        max_degree: degrees.last().copied().unwrap_or_default(),
    }
}

pub fn compute_scale_parameters(metrics: &SkyMetrics) -> ScaleParameters {
    ScaleParameters {
        cluster_degree_threshold: metrics.p95_degree.max(20),
        constellation_cap: (8.0 + 4.0 * (metrics.constellations.max(1) as f64).log10())
            .clamp(12.0, 32.0)
            .floor() as usize,
        expansion_depth: if metrics.mean_degree > 15.0 { 1 } else { 2 },
        ordinary_seeds: 3,
        use_hnsw: metrics.searchable_stars > 50_000,
    }
}

/// One public symbol definition measured in the checkout, with inclusive physical lines (`SS-R15`, `4-Q44`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct PublicSymbol {
    pub(super) path: String,
    pub(super) locator: String,
    pub(super) start_line: u32,
    pub(super) end_line: u32,
}

#[derive(Default)]
pub(super) struct CheckoutMetrics {
    pub(super) files: BTreeMap<LanguageProfile, usize>,
    pub(super) lines: BTreeMap<LanguageProfile, usize>,
    pub(super) public_symbols: usize,
    /// Every public definition counted in `public_symbols`, one entry each.
    pub(super) symbols: Vec<PublicSymbol>,
}

pub(super) fn measure_checkout(
    root: &Path,
    config: &CoordinatesConfig,
) -> Result<CheckoutMetrics, IndexError> {
    let mut metrics = CheckoutMetrics::default();
    let mut directories = vec![root.to_owned()];
    while let Some(directory) = directories.pop() {
        for entry in fs::read_dir(&directory).map_err(|_| index_unavailable())? {
            let entry = entry.map_err(|_| index_unavailable())?;
            let path = entry.path();
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if is_sensitive_directory_name(name) || is_sensitive_file_name(name) {
                continue;
            }
            let metadata = fs::symlink_metadata(&path).map_err(|_| index_unavailable())?;
            if is_symlink_or_reparse_point(&metadata) {
                continue;
            }
            if metadata.is_dir() {
                if directory != root || !name.eq_ignore_ascii_case("observatory") {
                    directories.push(path);
                }
                continue;
            }
            let Some(relative_path) = path
                .strip_prefix(root)
                .ok()
                .and_then(Path::to_str)
                .map(|relative| relative.replace('\\', "/"))
            else {
                continue;
            };
            if !metadata.is_file() {
                continue;
            }
            let Some(profile) = profile_for_path(&relative_path) else {
                continue;
            };
            if check_f5_forbidden_file(root, &relative_path).is_err() {
                continue;
            }
            match fs::read_to_string(&path) {
                Ok(source) if !source.contains('\0') => {
                    let (symbols, _) = extract_symbols(
                        root,
                        &relative_path,
                        &source,
                        config,
                        &mut MetricsEventSink,
                    )
                    .map_err(|_| index_unavailable())?;
                    *metrics.files.entry(profile).or_insert(0) += 1;
                    *metrics.lines.entry(profile).or_insert(0) += source.lines().count();
                    metrics.symbols.extend(
                        symbols
                            .into_iter()
                            .filter(|symbol| symbol.is_public)
                            .map(|symbol| PublicSymbol {
                                path: relative_path.clone(),
                                locator: symbol.locator,
                                start_line: symbol.start_line,
                                end_line: symbol.end_line,
                            }),
                    );
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::InvalidData => {}
                Err(_) => return Err(index_unavailable()),
            }
        }
    }
    // The count and the stored definitions come from one list, so they always agree.
    metrics.public_symbols = metrics.symbols.len();
    Ok(metrics)
}

/// Region of a file: the most specific Constellation region that is an ancestor folder of the
/// file, or else the folder of the file itself (`SS-R15`, `4-Q46`).
///
/// A file in the checkout root belongs to the region `.`.
pub(super) fn symbol_region(path: &str, regions: &[String]) -> String {
    let ancestor = regions
        .iter()
        .map(|region| region.trim_end_matches('/'))
        .filter(|region| {
            region.is_empty()
                || *region == "."
                || path
                    .strip_prefix(region)
                    .is_some_and(|rest| rest.starts_with('/'))
        })
        .max_by_key(|region| {
            if region.is_empty() || *region == "." {
                0
            } else {
                region.len()
            }
        });
    match ancestor {
        Some(region) if !region.is_empty() => region.to_owned(),
        Some(_) => ".".to_owned(),
        None => path
            .rsplit_once('/')
            .map_or_else(|| ".".to_owned(), |(folder, _)| folder.to_owned()),
    }
}

/// Stores the public definitions of a generation with the same validity ranges as the other
/// projection tables (`4-Q44`).
///
/// Rows that persist keep their `from_generation`. Rows that vanish close at the new
/// generation, and new rows open at it. Identical definitions are matched one to one.
pub(super) fn write_public_symbols(
    connection: &Connection,
    generation: &GenerationIdentity,
    symbols: &[PublicSymbol],
) -> Result<(), IndexError> {
    let range = params![generation.branch_ref, generation.seq];
    let regions = connection
        .prepare(
            "SELECT DISTINCT region FROM constellations
             WHERE branch_ref = ?1 AND from_generation <= ?2
               AND (to_generation IS NULL OR to_generation > ?2) AND region IS NOT NULL",
        )?
        .query_map(range, |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;

    type Key = (String, String, u32, u32, String);
    let mut open: HashMap<Key, Vec<i64>> = HashMap::new();
    {
        let mut statement = connection.prepare(
            "SELECT row_id, path, locator, start_line, end_line, region FROM sky_public_symbols
             WHERE branch_ref = ?1 AND to_generation IS NULL ORDER BY row_id",
        )?;
        let rows = statement.query_map([&generation.branch_ref], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                (
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ),
            ))
        })?;
        for row in rows {
            let (row_id, key) = row?;
            open.entry(key).or_default().push(row_id);
        }
    }
    let mut insert = connection.prepare_cached(
        "INSERT INTO sky_public_symbols(path, locator, start_line, end_line, region,
                                        branch_ref, from_generation)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?;
    for symbol in symbols {
        let region = symbol_region(&symbol.path, &regions);
        let key: Key = (
            symbol.path.clone(),
            symbol.locator.clone(),
            symbol.start_line,
            symbol.end_line,
            region,
        );
        if open.get_mut(&key).is_some_and(|ids| ids.pop().is_some()) {
            continue;
        }
        insert.execute(params![
            key.0,
            key.1,
            key.2,
            key.3,
            key.4,
            generation.branch_ref,
            generation.seq
        ])?;
    }
    let mut close = connection
        .prepare_cached("UPDATE sky_public_symbols SET to_generation = ?1 WHERE row_id = ?2")?;
    for row_id in open.into_values().flatten() {
        close.execute(params![generation.seq, row_id])?;
    }
    Ok(())
}

/// One public definition stored for a generation, with its Region.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "read by the search snapshot in the next commits")
)]
pub(super) struct PublicSymbolRow {
    pub(super) path: String,
    pub(super) locator: String,
    pub(super) start_line: u32,
    pub(super) end_line: u32,
    pub(super) region: String,
}

/// Public definitions of a generation, or a marker that the index predates the table.
#[derive(Debug, PartialEq, Eq)]
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "read by the search snapshot in the next commits")
)]
pub(super) enum PublicSymbolTable {
    Ready(Vec<PublicSymbolRow>),
    /// The stored rows do not match `sky_metrics.public_symbols`: the index was built before
    /// the table existed. Coverage is then unknown (never zero) and the index needs a rebuild.
    Missing,
}

/// Reads the public definitions live at `generation` and checks them against the metrics row.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "read by the search snapshot in the next commits")
)]
pub(super) fn load_public_symbols(
    connection: &Connection,
    generation: &GenerationIdentity,
) -> Result<PublicSymbolTable, IndexError> {
    let expected: Option<usize> = connection
        .query_row(
            "SELECT public_symbols FROM sky_metrics WHERE generation_seq = ?1",
            [generation.seq],
            |row| row.get(0),
        )
        .optional()?;
    let mut statement = connection.prepare(
        "SELECT path, locator, start_line, end_line, region FROM sky_public_symbols
         WHERE branch_ref = ?1 AND from_generation <= ?2
           AND (to_generation IS NULL OR to_generation > ?2)
         ORDER BY path, start_line, end_line, locator",
    )?;
    let rows = statement
        .query_map(params![generation.branch_ref, generation.seq], |row| {
            Ok(PublicSymbolRow {
                path: row.get(0)?,
                locator: row.get(1)?,
                start_line: row.get(2)?,
                end_line: row.get(3)?,
                region: row.get(4)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(if expected == Some(rows.len()) {
        PublicSymbolTable::Ready(rows)
    } else {
        PublicSymbolTable::Missing
    })
}

struct MetricsEventSink;

impl CoordinatesEventSink for MetricsEventSink {
    fn emit_user_alert(&mut self, _message: &str) {}

    fn emit_star_quarantined(&mut self, _star_id: &StarId, _execution_id: &str) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn degree_uses_distinct_bidirectional_neighbors_and_nearest_rank() {
        for count in [20, 60, 100] {
            let ids: Vec<_> = (0..count).map(|i| ConstellationId(i.to_string())).collect();
            let mut edges = vec![(ids[0].clone(), ids[0].clone())];
            let boundary_group = count / 20 + 1;
            for i in 0..boundary_group {
                for j in i + 1..boundary_group {
                    edges.extend([
                        (ids[i].clone(), ids[j].clone()),
                        (ids[j].clone(), ids[i].clone()),
                        (ids[i].clone(), ids[j].clone()),
                    ]);
                }
            }
            let metrics = compute_sky_metrics(&ids, &edges, 50_000);
            assert_eq!(metrics.constellations, count);
            assert_eq!(metrics.p95_degree, boundary_group - 1);
            assert_eq!(metrics.max_degree, boundary_group - 1);
            assert_eq!(
                metrics.unique_lines,
                1 + boundary_group * (boundary_group - 1)
            );
            assert_eq!(metrics.median_degree, 0);
            assert!(!compute_scale_parameters(&metrics).use_hnsw);
        }
        let mut metrics = compute_sky_metrics(&[], &[], 50_001);
        assert_eq!(metrics.p95_degree, 0);
        metrics.mean_degree = 15.0;
        assert_eq!(compute_scale_parameters(&metrics).expansion_depth, 2);
        metrics.mean_degree = 15.1;
        let dense = compute_scale_parameters(&metrics);
        assert_eq!(dense.expansion_depth, 1);
        assert!(dense.use_hnsw);
    }
}
