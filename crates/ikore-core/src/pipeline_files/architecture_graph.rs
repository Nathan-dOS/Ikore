//! The facts of the architecture portrait, computed by the app at zero tokens (`N269`, F28 3G
//! cut 2). A module of `persistence_service`.
//!
//! The graph is the import graph the brownfield resolution keeps (`ADR-009`): only Rust,
//! TypeScript and TSX have one, so a part written in another language says its dependencies were
//! not measured, never a guess. Parts are the packages the workspace's manifests declare; Regions
//! are Sky's. Every fact a decision cites is counted here again, the same way for the Teodolito
//! and for the rule engine.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use ikore_contracts::architecture::{
    ARCHITECTURE_SCHEMA_VERSION, ArchitectureFactsV1, DocumentFactV1, EdgeFactV1, EntryPointV1,
    FactCitationV1, GraphScope, NOT_MEASURED, PartFactV1, RegionFactV1, TechnologyV1, UnmeasuredV1,
};
use ikore_sky::index::{GenerationRows, PublicSymbolTable};
use rusqlite::{Connection, OptionalExtension};

use super::PersistenceServiceError as Error;

/// Manifests the portrait reads at most; more than the resolver, which needs fewer.
const MAX_MANIFESTS: usize = 64;
/// Dependencies of one part the facts list at most.
const MAX_TECHNOLOGIES_PER_PART: usize = 30;
/// Documents of the repository the facts list at most.
const MAX_DOCUMENTS: usize = 40;
/// The name of the part that holds what no package of the workspace holds.
pub(crate) const ROOT_PART: &str = ".";

/// The documents of the repository the Teodolito reads (`N272`), at the root.
const ROOT_DOCUMENTS: [&str; 7] = [
    "README.md",
    "README",
    "ARCHITECTURE.md",
    "CONTRIBUTING.md",
    "AGENTS.md",
    "CLAUDE.md",
    "docs/architecture.md",
];

/// A file of the project, with the units it belongs to.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct FileNode {
    pub(crate) part: String,
    pub(crate) region: String,
    /// The graph reads its language.
    pub(crate) measured: bool,
}

/// A package of the workspace.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct PartNode {
    pub(crate) name: String,
    pub(crate) dir: String,
    pub(crate) manifest: Option<String>,
    pub(crate) dependencies: Vec<String>,
}

/// The project's import graph by file, with its parts and Regions.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ProjectGraph {
    pub(crate) head: String,
    pub(crate) files: BTreeMap<String, FileNode>,
    /// `(source, destination)`, files of the project, never a file to itself.
    pub(crate) edges: BTreeSet<(String, String)>,
    pub(crate) parts: Vec<PartNode>,
    pub(crate) regions: BTreeSet<String>,
    /// Imports of measured files the resolution could not place.
    pub(crate) unresolved: u32,
    pub(crate) partial: bool,
    /// Regular files touched by a delivery outside any existing part/region, checked by
    /// `Location` rules without introducing synthetic unmeasured units into `AllowedDependencies`.
    #[serde(skip)]
    pub(crate) unindexed_locations: BTreeSet<String>,
    /// Touched files with a measured source extension whose on-disk bytes are missing from or
    /// differ from `brownfield_source_cache` (so import-based rules emit a gap, never a silent pass).
    #[serde(skip)]
    pub(crate) stale_measured_files: BTreeSet<String>,
}

/// What a fact counts: its cases and the units or files that break it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Count {
    pub(crate) cases: u32,
    pub(crate) exceptions: BTreeSet<String>,
}

fn measured_extension(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [".rs", ".ts", ".tsx", ".mts", ".cts"]
        .iter()
        .any(|extension| lower.ends_with(extension))
}

fn under(path: &str, dir: &str) -> bool {
    dir.is_empty() || dir == "." || path == dir || path.starts_with(&format!("{dir}/"))
}

/// Validates and normalizes a relative path under `root`, rejecting absolute paths, `..`, and any
/// symlink component along the path. Returns `(normalized_relative_path, exists_as_regular_file)`.
fn safe_touched_file(root: &Path, raw: &str) -> Option<(String, bool)> {
    use std::io::ErrorKind;
    use std::path::Component;
    let slash = raw.replace('\\', "/");
    let mut parts: Vec<String> = Vec::new();
    for component in Path::new(&slash).components() {
        match component {
            Component::Normal(segment) => {
                let text = segment.to_str()?;
                if text.is_empty() {
                    return None;
                }
                parts.push(text.to_owned());
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if parts.is_empty() {
        return None;
    }
    let normalized = parts.join("/");
    let mut cursor = root.to_path_buf();
    for (idx, segment) in parts.iter().enumerate() {
        cursor.push(segment);
        match std::fs::symlink_metadata(&cursor) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return None;
                }
                if idx + 1 == parts.len() {
                    return Some((normalized, meta.file_type().is_file()));
                }
                if !meta.file_type().is_dir() {
                    return Some((normalized, false));
                }
            }
            Err(err) if err.kind() == ErrorKind::NotFound => return Some((normalized, false)),
            Err(_) => return None,
        }
    }
    None
}

/// A file name matches a pattern with at most one `*`.
pub(crate) fn name_matches(path: &str, pattern: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    match pattern.split_once('*') {
        None => name == pattern,
        Some((prefix, suffix)) => {
            name.len() >= prefix.len() + suffix.len()
                && name.starts_with(prefix)
                && name.ends_with(suffix)
        }
    }
}

fn count(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

impl ProjectGraph {
    /// Builds the graph from the brownfield tables, the manifests and Sky's rows.
    pub(crate) fn read(
        db: &Connection,
        project_id: &str,
        root: &Path,
        rows: &GenerationRows,
    ) -> Result<Self, Error> {
        let mut parts: Vec<PartNode> =
            super::brownfield_resolution::manifest_packages(root, MAX_MANIFESTS)?
                .into_iter()
                .map(|package| PartNode {
                    name: package.name,
                    dir: package.dir,
                    manifest: Some(package.manifest),
                    dependencies: package.dependencies,
                })
                .collect();
        // A package at the root of a workspace only holds what its members do not.
        parts.sort_by(|left, right| {
            right
                .dir
                .len()
                .cmp(&left.dir.len())
                .then(left.name.cmp(&right.name))
        });
        let mut files: BTreeMap<String, FileNode> = BTreeMap::new();
        let mut cached: Vec<(String, String)> = db
            .prepare(
                "SELECT cache.relative_path, cache.language FROM brownfield_source_cache cache
                   LEFT JOIN brownfield_frontier frontier
                     ON frontier.project_id=cache.project_id
                    AND frontier.relative_path=cache.relative_path
                  WHERE cache.project_id=?1 AND COALESCE(frontier.status, 'mapped')<>'ignored'",
            )?
            .query_map([project_id], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let region_of: BTreeMap<String, String> = match &rows.public_symbols {
            PublicSymbolTable::Ready(symbols) => symbols
                .iter()
                .map(|row| (row.path.replace('\\', "/"), row.region.clone()))
                .collect(),
            _ => BTreeMap::new(),
        };
        let mut regions: BTreeSet<String> = region_of.values().cloned().collect();
        regions.extend(
            rows.constellations
                .iter()
                .filter_map(|constellation| constellation.region.clone()),
        );
        // Files Sky indexed but the brownfield map has not read yet count as not measured.
        for path in region_of.keys() {
            if !cached.iter().any(|(cached, _)| cached == path) {
                cached.push((path.clone(), String::new()));
            }
        }
        for (path, language) in cached {
            let path = path.replace('\\', "/");
            let part = parts
                .iter()
                .find(|part| under(&path, &part.dir))
                .map_or_else(|| ROOT_PART.to_owned(), |part| part.name.clone());
            let region = region_of.get(&path).cloned().unwrap_or_else(|| {
                regions
                    .iter()
                    .filter(|region| under(&path, region))
                    .max_by_key(|region| region.len())
                    .cloned()
                    .unwrap_or_else(|| part.clone())
            });
            let measured = matches!(language.as_str(), "rust" | "typescript" | "tsx")
                && measured_extension(&path);
            files.insert(
                path,
                FileNode {
                    part,
                    region,
                    measured,
                },
            );
        }
        if files.values().any(|file| file.part == ROOT_PART)
            && !parts.iter().any(|part| part.name == ROOT_PART)
        {
            parts.push(PartNode {
                name: ROOT_PART.to_owned(),
                dir: String::new(),
                manifest: None,
                dependencies: Vec::new(),
            });
        }
        parts.sort_by(|left, right| left.name.cmp(&right.name));
        let edges: BTreeSet<(String, String)> = db
            .prepare(
                "SELECT source_path, destination_path FROM brownfield_edges
                  WHERE project_id=?1 AND resolution='resolved' AND destination_path IS NOT NULL",
            )?
            .query_map([project_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .map(|(from, to)| (from.replace('\\', "/"), to.replace('\\', "/")))
            .filter(|(from, to)| from != to && files.contains_key(from) && files.contains_key(to))
            .collect();
        let resolution: Option<String> = db
            .query_row(
                "SELECT state FROM brownfield_resolution_state WHERE project_id=?1",
                [project_id],
                |row| row.get(0),
            )
            .optional()?;
        let unread = files
            .iter()
            .any(|(path, file)| !file.measured && measured_extension(path));
        // A file outside every Region counts in its part's name: that unit is a Region too.
        regions.extend(files.values().map(|file| file.region.clone()));
        let unresolved: u32 = db.query_row(
            "SELECT count(*) FROM brownfield_edges
              WHERE project_id=?1 AND relation IN ('import', 'reexport')
                AND resolution IN ('unresolved', 'ambiguous')",
            [project_id],
            |row| row.get(0),
        )?;
        Ok(Self {
            head: rows.generation.head_oid.clone(),
            files,
            edges,
            parts,
            regions,
            unresolved,
            partial: resolution.as_deref() != Some("complete") || unread,
            unindexed_locations: BTreeSet::new(),
            stale_measured_files: BTreeSet::new(),
        })
    }

    fn unit<'a>(&self, file: &'a FileNode, scope: GraphScope) -> &'a str {
        match scope {
            GraphScope::Parts => &file.part,
            GraphScope::Regions => &file.region,
        }
    }

    /// The units of a scope, each with its files and measured files.
    fn units(&self, scope: GraphScope) -> BTreeMap<String, (u32, u32)> {
        let mut units: BTreeMap<String, (u32, u32)> = BTreeMap::new();
        for file in self.files.values() {
            let entry = units.entry(self.unit(file, scope).to_owned()).or_default();
            entry.0 += 1;
            if file.measured {
                entry.1 += 1;
            }
        }
        units
    }

    /// Units made only of files that no package of the repository holds: its README, scripts and
    /// tooling. Nothing can declare a dependency on them. In a repository without packages every
    /// file is like that, so none is set apart.
    fn units_outside_packages(&self, scope: GraphScope) -> BTreeSet<&str> {
        if !self.parts.iter().any(|part| part.manifest.is_some()) {
            return BTreeSet::new();
        }
        let mut outside = BTreeSet::new();
        let mut packaged = BTreeSet::new();
        for file in self.files.values() {
            if file.part == ROOT_PART {
                outside.insert(self.unit(file, scope));
            } else {
                packaged.insert(self.unit(file, scope));
            }
        }
        outside.retain(|unit| !packaged.contains(unit));
        outside
    }

    /// The units each measured file imports, other than its own.
    fn imports(&self, scope: GraphScope) -> BTreeMap<&str, BTreeSet<&str>> {
        let mut imports: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for (from, to) in &self.edges {
            let (Some(source), Some(target)) = (self.files.get(from), self.files.get(to)) else {
                continue;
            };
            if !source.measured {
                continue;
            }
            let (own, other) = (self.unit(source, scope), self.unit(target, scope));
            if own != other {
                imports.entry(from.as_str()).or_default().insert(other);
            }
        }
        imports
    }

    /// Edges between units, counted by source file.
    fn unit_edges(&self, scope: GraphScope) -> Vec<EdgeFactV1> {
        let mut counted: BTreeMap<(String, String), BTreeSet<&str>> = BTreeMap::new();
        for (file, targets) in self.imports(scope) {
            let own = self.unit(&self.files[file], scope).to_owned();
            for target in targets {
                counted
                    .entry((own.clone(), target.to_owned()))
                    .or_default()
                    .insert(file);
            }
        }
        counted
            .into_iter()
            .map(|((from, to), files)| EdgeFactV1 {
                from,
                to,
                files: count(files.len()),
            })
            .collect()
    }

    /// Reconciles `self` with files created, modified, or deleted by a delivery before close
    /// evaluation (`architecture_close_findings`):
    /// - strictly normalizes relative paths and rejects absolute paths, `..`, and symlinks;
    /// - removes already-indexed files that were deleted on disk and prunes incident edges;
    /// - records new/modified measured source files whose on-disk SHA-256 differs from
    ///   `cached_hashes` (`brownfield_source_cache`) in `stale_measured_files` (never silent pass);
    /// - adds new files under an already-known part to `self.files` without inventing unmeasured
    ///   units that would poison unrelated `AllowedDependencies` rules (files outside all existing
    ///   parts go into `unindexed_locations` for `Location` checks only).
    pub(crate) fn include_touched(
        &mut self,
        root: &Path,
        touched: &BTreeSet<String>,
        cached_hashes: &BTreeMap<String, String>,
    ) {
        for raw in touched {
            let Some((normalized, is_file)) = safe_touched_file(root, raw) else {
                continue;
            };
            if !is_file {
                self.files.remove(&normalized);
                self.unindexed_locations.remove(&normalized);
                self.edges
                    .retain(|(from, to)| from != &normalized && to != &normalized);
                continue;
            }
            if measured_extension(&normalized) {
                let stale = match std::fs::read(root.join(&normalized)) {
                    Ok(bytes) => {
                        let disk_sha = crate::orchestration::ContentSha256::of(&bytes);
                        cached_hashes.get(&normalized).map(String::as_str)
                            != Some(disk_sha.as_str())
                    }
                    Err(_) => true,
                };
                if stale {
                    self.stale_measured_files.insert(normalized.clone());
                    self.partial = true;
                }
            }
            if self.files.contains_key(&normalized) {
                continue;
            }
            let matched_part = self
                .parts
                .iter()
                .filter(|part| under(&normalized, &part.dir))
                .max_by_key(|part| part.dir.len())
                .map(|part| part.name.clone());
            if let Some(part) = matched_part
                && self.files.values().any(|file| file.part == part)
            {
                let region = self
                    .regions
                    .iter()
                    .filter(|region| under(&normalized, region))
                    .max_by_key(|region| region.len())
                    .cloned()
                    .unwrap_or_else(|| part.clone());
                if self.files.values().any(|file| file.region == region) {
                    self.files.insert(
                        normalized,
                        FileNode {
                            part,
                            region,
                            measured: false,
                        },
                    );
                } else {
                    self.unindexed_locations.insert(normalized);
                }
            } else {
                self.unindexed_locations.insert(normalized);
            }
        }
    }

    /// Groups of units that import one another in a circle (Tarjan's strongly connected
    /// components of more than one unit).
    pub(crate) fn cycles(&self, scope: GraphScope) -> Vec<Vec<String>> {
        let edges = self.unit_edges(scope);
        let mut nodes: BTreeSet<&str> = BTreeSet::new();
        let mut next: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for edge in &edges {
            nodes.insert(&edge.from);
            nodes.insert(&edge.to);
            next.entry(&edge.from).or_default().push(&edge.to);
        }
        struct Tarjan<'a> {
            next: &'a BTreeMap<&'a str, Vec<&'a str>>,
            index: BTreeMap<&'a str, usize>,
            low: BTreeMap<&'a str, usize>,
            stack: Vec<&'a str>,
            on_stack: BTreeSet<&'a str>,
            counter: usize,
            found: Vec<Vec<String>>,
        }
        impl<'a> Tarjan<'a> {
            fn visit(&mut self, node: &'a str) {
                self.index.insert(node, self.counter);
                self.low.insert(node, self.counter);
                self.counter += 1;
                self.stack.push(node);
                self.on_stack.insert(node);
                for &target in self.next.get(node).map(Vec::as_slice).unwrap_or_default() {
                    if !self.index.contains_key(target) {
                        self.visit(target);
                        let low = self.low[node].min(self.low[target]);
                        self.low.insert(node, low);
                    } else if self.on_stack.contains(target) {
                        let low = self.low[node].min(self.index[target]);
                        self.low.insert(node, low);
                    }
                }
                if self.low[node] == self.index[node] {
                    let mut group = Vec::new();
                    while let Some(top) = self.stack.pop() {
                        self.on_stack.remove(top);
                        group.push(top.to_owned());
                        if top == node {
                            break;
                        }
                    }
                    if group.len() > 1 {
                        group.sort();
                        self.found.push(group);
                    }
                }
            }
        }
        let mut tarjan = Tarjan {
            next: &next,
            index: BTreeMap::new(),
            low: BTreeMap::new(),
            stack: Vec::new(),
            on_stack: BTreeSet::new(),
            counter: 0,
            found: Vec::new(),
        };
        for node in nodes {
            if !tarjan.index.contains_key(node) {
                tarjan.visit(node);
            }
        }
        tarjan.found.sort();
        tarjan.found
    }

    fn known(&self, scope: GraphScope, unit: &str) -> bool {
        match scope {
            GraphScope::Parts => self.parts.iter().any(|part| part.name == unit),
            GraphScope::Regions => self.regions.contains(unit),
        }
    }

    fn measured_files_of(&self, scope: GraphScope, unit: &str) -> Vec<&str> {
        self.files
            .iter()
            .filter(|(_, file)| file.measured && self.unit(file, scope) == unit)
            .map(|(path, _)| path.as_str())
            .collect()
    }

    /// Counts a fact again: its cases and exceptions, or why it cannot be counted.
    pub(crate) fn evaluate(&self, citation: &FactCitationV1) -> Result<Count, String> {
        match citation {
            FactCitationV1::NoDependency { scope, from, to } => {
                self.require(*scope, from)?;
                self.require(*scope, to)?;
                // An import into a unit without a graph is never seen: no claim about it holds.
                self.measured(*scope, to)?;
                let sources = self.measured(*scope, from)?;
                if self.has_stale_in_unit(*scope, from) || self.has_stale_in_unit(*scope, to) {
                    return Err(
                        "The delivery modified source files whose import graph has not been refreshed yet."
                            .to_owned(),
                    );
                }
                let imports = self.imports(*scope);
                Ok(Count {
                    cases: count(sources.len()),
                    exceptions: sources
                        .into_iter()
                        .filter(|file| {
                            imports
                                .get(file)
                                .is_some_and(|targets| targets.contains(to.as_str()))
                        })
                        .map(str::to_owned)
                        .collect(),
                })
            }
            FactCitationV1::AllowedDependencies {
                scope,
                from,
                allowed,
            } => {
                self.require(*scope, from)?;
                for unit in allowed {
                    self.require(*scope, unit)?;
                }
                // Every other unit must have a graph, or an import into it would go unseen.
                let outside = self.units_outside_packages(*scope);
                for (unit, (_, measured)) in self.units(*scope) {
                    if measured == 0
                        && unit != *from
                        && !allowed.contains(&unit)
                        && !outside.contains(unit.as_str())
                    {
                        return Err(format!(
                            "`{unit}`: {NOT_MEASURED} An import into it could not be seen."
                        ));
                    }
                }
                let sources = self.measured(*scope, from)?;
                if !self.stale_measured_files.is_empty() {
                    return Err(
                        "The delivery modified source files whose import graph has not been refreshed yet."
                            .to_owned(),
                    );
                }
                let imports = self.imports(*scope);
                Ok(Count {
                    cases: count(sources.len()),
                    exceptions: sources
                        .into_iter()
                        .filter(|file| {
                            imports.get(file).is_some_and(|targets| {
                                targets
                                    .iter()
                                    .any(|target| !allowed.iter().any(|unit| unit == target))
                            })
                        })
                        .map(str::to_owned)
                        .collect(),
                })
            }
            FactCitationV1::NoCycle { scope } => {
                let units: Vec<String> = self
                    .units(*scope)
                    .into_iter()
                    .filter(|(_, (_, measured))| *measured > 0)
                    .map(|(unit, _)| unit)
                    .collect();
                if units.is_empty() {
                    return Err(NOT_MEASURED.to_owned());
                }
                if !self.stale_measured_files.is_empty() {
                    return Err(
                        "The delivery modified source files whose import graph has not been refreshed yet."
                            .to_owned(),
                    );
                }
                Ok(Count {
                    cases: count(units.len()),
                    exceptions: self.cycles(*scope).into_iter().flatten().collect(),
                })
            }
            FactCitationV1::Location { pattern, within } => {
                if pattern.matches('*').count() > 1 || pattern.contains('/') {
                    return Err(format!(
                        "The pattern `{pattern}` is a file name with at most one `*`."
                    ));
                }
                let matching: BTreeSet<&String> = self
                    .files
                    .keys()
                    .chain(self.unindexed_locations.iter())
                    .filter(|path| name_matches(path, pattern))
                    .collect();
                Ok(Count {
                    cases: count(matching.len()),
                    exceptions: matching
                        .into_iter()
                        .filter(|path| {
                            !within
                                .iter()
                                .any(|dir| under(path, dir.trim_end_matches('/')))
                        })
                        .cloned()
                        .collect(),
                })
            }
            FactCitationV1::DependencyOnlyIn { dependency, parts } => {
                for part in parts {
                    self.require(GraphScope::Parts, part)?;
                }
                let normalized = |name: &str| name.replace('-', "_").to_ascii_lowercase();
                let wanted = normalized(dependency);
                let declared: Vec<&PartNode> = self
                    .parts
                    .iter()
                    .filter(|part| part.manifest.is_some())
                    .collect();
                Ok(Count {
                    cases: count(declared.len()),
                    exceptions: declared
                        .into_iter()
                        .filter(|part| !parts.contains(&part.name))
                        .filter(|part| {
                            part.dependencies
                                .iter()
                                .any(|name| normalized(name) == wanted)
                        })
                        .map(|part| part.name.clone())
                        .collect(),
                })
            }
        }
    }

    fn has_stale_in_unit(&self, scope: GraphScope, unit: &str) -> bool {
        self.stale_measured_files.iter().any(|path| {
            self.files
                .get(path)
                .is_none_or(|file| self.unit(file, scope) == unit)
        })
    }

    fn require(&self, scope: GraphScope, unit: &str) -> Result<(), String> {
        if self.known(scope, unit) {
            Ok(())
        } else {
            Err(format!(
                "`{unit}` is not one of the {}.",
                match scope {
                    GraphScope::Parts => "project's parts",
                    GraphScope::Regions => "project's Regions",
                }
            ))
        }
    }

    fn measured(&self, scope: GraphScope, unit: &str) -> Result<Vec<&str>, String> {
        let files = self.measured_files_of(scope, unit);
        if files.is_empty() {
            Err(format!("`{unit}`: {NOT_MEASURED}"))
        } else {
            Ok(files)
        }
    }

    /// The facts the Teodolito receives.
    pub(crate) fn facts(&self, root: &Path) -> ArchitectureFactsV1 {
        let parts_units = self.units(GraphScope::Parts);
        let parts: Vec<PartFactV1> = self
            .parts
            .iter()
            .map(|part| {
                let (files, measured) = parts_units.get(&part.name).copied().unwrap_or_default();
                PartFactV1 {
                    name: part.name.clone(),
                    path: if part.dir.is_empty() {
                        ".".to_owned()
                    } else {
                        part.dir.clone()
                    },
                    manifest: part.manifest.clone(),
                    files,
                    measured_files: measured,
                }
            })
            .collect();
        let region_units = self.units(GraphScope::Regions);
        let regions: Vec<RegionFactV1> = region_units
            .iter()
            .map(|(region, (files, measured))| RegionFactV1 {
                region: region.clone(),
                part: self
                    .files
                    .values()
                    .find(|file| &file.region == region)
                    .map_or_else(|| ROOT_PART.to_owned(), |file| file.part.clone()),
                files: *files,
                measured_files: *measured,
            })
            .collect();
        let unmeasured = parts
            .iter()
            .filter(|part| part.measured_files < part.files)
            .map(|part| UnmeasuredV1 {
                part: part.name.clone(),
                reason: if part.measured_files == 0 {
                    NOT_MEASURED.to_owned()
                } else {
                    format!(
                        "Dependencies of {} of its {} files not measured: no graph for their language.",
                        part.files - part.measured_files,
                        part.files
                    )
                },
            })
            .collect();
        let entry_points = self
            .files
            .iter()
            .filter_map(|(path, file)| {
                let name = path.rsplit('/').next().unwrap_or(path);
                let kind = if name == "main.rs"
                    || name == "__main__.py"
                    || path.contains("/bin/") && name.ends_with(".rs")
                {
                    "binary"
                } else if name == "lib.rs" || name == "index.ts" || name == "index.tsx" {
                    "library"
                } else {
                    return None;
                };
                Some(EntryPointV1 {
                    part: file.part.clone(),
                    path: path.clone(),
                    kind: kind.to_owned(),
                })
            })
            .collect();
        let technologies = self
            .parts
            .iter()
            .flat_map(|part| {
                part.dependencies
                    .iter()
                    .take(MAX_TECHNOLOGIES_PER_PART)
                    .map(|name| TechnologyV1 {
                        part: part.name.clone(),
                        name: name.clone(),
                    })
            })
            .collect();
        ArchitectureFactsV1 {
            schema_version: ARCHITECTURE_SCHEMA_VERSION,
            head_oid: self.head.clone(),
            parts,
            regions,
            part_edges: self.unit_edges(GraphScope::Parts),
            region_edges: self.unit_edges(GraphScope::Regions),
            part_cycles: self.cycles(GraphScope::Parts),
            region_cycles: self.cycles(GraphScope::Regions),
            entry_points,
            technologies,
            documents: repository_documents(root),
            unmeasured,
            unresolved_imports: self.unresolved,
            partial: self.partial,
        }
    }
}

/// The repository's documents the Teodolito reads (`N272`): read only, never written.
pub(crate) fn repository_documents(root: &Path) -> Vec<DocumentFactV1> {
    let mut paths: Vec<String> = ROOT_DOCUMENTS
        .iter()
        .map(|path| (*path).to_owned())
        .collect();
    for dir in ["docs/adr", "doc/adr", "docs/decisions"] {
        if let Ok(entries) = std::fs::read_dir(root.join(dir)) {
            let mut names: Vec<String> = entries
                .filter_map(Result::ok)
                .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| name.to_ascii_lowercase().ends_with(".md"))
                .collect();
            names.sort();
            paths.extend(names.into_iter().map(|name| format!("{dir}/{name}")));
        }
    }
    paths
        .into_iter()
        .filter_map(|path| {
            let full = root.join(&path);
            let metadata = std::fs::symlink_metadata(&full).ok()?;
            if !metadata.is_file() || metadata.file_type().is_symlink() {
                return None;
            }
            let bytes = std::fs::read(&full).ok()?;
            Some(DocumentFactV1 {
                path,
                sha256: crate::orchestration::ContentSha256::of(&bytes)
                    .as_str()
                    .to_owned(),
                bytes: metadata.len(),
            })
        })
        .take(MAX_DOCUMENTS)
        .collect()
}

#[cfg(test)]
#[path = "architecture_graph_tests.rs"]
mod tests;
