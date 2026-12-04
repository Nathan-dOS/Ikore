use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::Path;

use ikore_text_policy::sensitive_paths::{is_sensitive_directory_name, is_sensitive_file_name};

use crate::coordinates::{
    CoordinatesConfig, CoordinatesEventSink, LanguageProfile, check_f5_forbidden_file,
    extract_symbols, profile_for_path,
};
use crate::observatory::{ConstellationId, StarId, is_symlink_or_reparse_point};

use super::database::index_unavailable;
use super::{IndexError, ScaleParameters, SkyMetrics};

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

#[derive(Default)]
pub(super) struct CheckoutMetrics {
    pub(super) files: BTreeMap<LanguageProfile, usize>,
    pub(super) lines: BTreeMap<LanguageProfile, usize>,
    pub(super) public_symbols: usize,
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
                    metrics.public_symbols +=
                        symbols.iter().filter(|symbol| symbol.is_public).count();
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::InvalidData => {}
                Err(_) => return Err(index_unavailable()),
            }
        }
    }
    Ok(metrics)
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
