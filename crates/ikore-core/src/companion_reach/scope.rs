//! Where the Companion looks, from the cheapest layer to the dearest (`N137`, `N138`, `N141`):
//! the attached run, the names the app knows by itself, the current project, the summaries of
//! every project for a general question, and a question back when a name fits two. There is no
//! semantic routing: every step is a comparison of words.

use icu_normalizer::DecomposingNormalizer;
use serde::Serialize;

/// Which layer settled where to look.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScopeLayer {
    Attached,
    Named,
    CurrentProject,
    AllProjects,
    /// A name fits more than one project: the Companion asks before it answers.
    Ambiguous,
}

#[derive(Debug, Clone)]
pub struct ScopeAttachment {
    pub project_id: String,
    pub label: String,
}

#[derive(Debug, Clone)]
pub struct NamedProject {
    pub id: String,
    pub name: String,
}

impl NamedProject {
    pub fn new(id: &str, name: &str) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct NamedPipeline {
    pub project_id: String,
    pub pipeline_id: String,
    pub name: String,
}

impl NamedPipeline {
    pub fn new(project_id: &str, pipeline_id: &str, name: &str) -> Self {
        Self {
            project_id: project_id.into(),
            pipeline_id: pipeline_id.into(),
            name: name.into(),
        }
    }
}

/// An agent by its fixed identity, its current name and the names it had (`N138`).
#[derive(Debug, Clone)]
pub struct NamedAgent {
    pub project_id: String,
    pub agent_id: String,
    pub label: String,
    pub former: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct NamedBranch {
    pub project_id: String,
    pub branch: String,
}

impl NamedBranch {
    pub fn new(project_id: &str, branch: &str) -> Self {
        Self {
            project_id: project_id.into(),
            branch: branch.into(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct NamedRun {
    pub project_id: String,
    pub execution_id: String,
    pub number: u64,
    pub pipeline: String,
}

impl NamedRun {
    pub fn new(project_id: &str, execution_id: &str, number: u64, pipeline: &str) -> Self {
        Self {
            project_id: project_id.into(),
            execution_id: execution_id.into(),
            number,
            pipeline: pipeline.into(),
        }
    }
}

/// Every name the app knows without a model. Excluded projects are only named to say they are out.
#[derive(Debug, Clone, Default)]
pub struct NameIndex {
    pub projects: Vec<NamedProject>,
    pub excluded: Vec<NamedProject>,
    pub pipelines: Vec<NamedPipeline>,
    pub agents: Vec<NamedAgent>,
    pub branches: Vec<NamedBranch>,
    pub runs: Vec<NamedRun>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchKind {
    Project,
    Pipeline,
    Agent,
    Branch,
    Run,
}

/// One name of the question the app recognised.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NameMatch {
    pub kind: MatchKind,
    pub project_id: String,
    pub id: String,
    pub label: String,
}

/// Where to look, in order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopeResolution {
    pub layer: ScopeLayer,
    pub projects: Vec<String>,
    pub matches: Vec<NameMatch>,
    /// What to ask back when the name fits two projects (`N131`).
    pub question: Option<String>,
    /// Excluded projects the question names (`N141`).
    pub excluded: Vec<String>,
}

/// Lower case, without accents, so "Implementação" and "implementacao" are one word.
fn fold(text: &str) -> String {
    DecomposingNormalizer::new_nfd()
        .normalize_iter(text.chars())
        .filter(|character| !matches!(character, '\u{0300}'..='\u{036F}' | '\u{1AB0}'..='\u{1AFF}'))
        .flat_map(char::to_lowercase)
        .collect()
}

/// Whether `name` is in `text` as whole words: `coral` is not in `coralline`.
fn names(text: &str, name: &str) -> bool {
    let name = fold(name);
    let name = name.trim();
    if name.is_empty() {
        return false;
    }
    let part = |character: char| character.is_alphanumeric() || character == '_';
    text.match_indices(name).any(|(start, found)| {
        let before = text[..start].chars().next_back();
        let after = text[start + found.len()..].chars().next();
        !before.is_some_and(part) && !after.is_some_and(part)
    })
}

/// Words of a question about what happens now or lately, in any project (`N137`, layer 4).
const GENERAL_WORDS: &[&str] = &[
    "running",
    "waiting",
    "stopped",
    "right now",
    "today",
    "yesterday",
    "all projects",
    "every project",
    "rodando",
    "agora",
    "esperando",
    "parado",
    "parou",
    "hoje",
    "ontem",
    "todos os projetos",
];

fn general(text: &str) -> bool {
    names(text, "now") || GENERAL_WORDS.iter().any(|word| names(text, word))
}

fn matched(question: &str, index: &NameIndex) -> Vec<NameMatch> {
    let mut found = Vec::new();
    for project in &index.projects {
        if names(question, &project.name) {
            found.push(NameMatch {
                kind: MatchKind::Project,
                project_id: project.id.clone(),
                id: project.id.clone(),
                label: project.name.clone(),
            });
        }
    }
    for agent in &index.agents {
        let former = agent.former.iter().find(|name| names(question, name));
        if former.is_none() && !names(question, &agent.label) {
            continue;
        }
        found.push(NameMatch {
            kind: MatchKind::Agent,
            project_id: agent.project_id.clone(),
            id: agent.agent_id.clone(),
            label: match former {
                Some(former) => format!("{} (before: {former})", agent.label),
                None => agent.label.clone(),
            },
        });
    }
    for branch in &index.branches {
        if names(question, &branch.branch) {
            found.push(NameMatch {
                kind: MatchKind::Branch,
                project_id: branch.project_id.clone(),
                id: branch.branch.clone(),
                label: branch.branch.clone(),
            });
        }
    }
    let mut numbered = false;
    for run in &index.runs {
        if names(question, &format!("#{}", run.number)) {
            numbered = true;
            found.push(NameMatch {
                kind: MatchKind::Run,
                project_id: run.project_id.clone(),
                id: run.execution_id.clone(),
                label: format!("{} #{}", run.pipeline, run.number),
            });
        }
    }
    // A run number says more than the pipeline it belongs to.
    if !numbered {
        for pipeline in &index.pipelines {
            if names(question, &pipeline.name) {
                found.push(NameMatch {
                    kind: MatchKind::Pipeline,
                    project_id: pipeline.project_id.clone(),
                    id: pipeline.pipeline_id.clone(),
                    label: pipeline.name.clone(),
                });
            }
        }
    }
    found
}

fn in_order<'a>(ids: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut seen = Vec::new();
    for id in ids {
        if !seen.iter().any(|known| known == id) {
            seen.push(id.to_owned());
        }
    }
    seen
}

fn project_name<'a>(index: &'a NameIndex, id: &'a str) -> &'a str {
    index
        .projects
        .iter()
        .find(|project| project.id == id)
        .map_or(id, |project| project.name.as_str())
}

/// The layers of `N137`, in order. The current project is only a starting point, and only when it
/// is not excluded.
pub fn resolve_scope(
    question: &str,
    attached: &[ScopeAttachment],
    current: Option<&str>,
    index: &NameIndex,
) -> ScopeResolution {
    let text = fold(question);
    let excluded = index
        .excluded
        .iter()
        .filter(|project| names(&text, &project.name))
        .map(|project| project.name.clone())
        .collect::<Vec<_>>();
    let readable = |id: &str| index.projects.iter().any(|project| project.id == id);
    let current = current.filter(|id| readable(id));
    let mut resolution = ScopeResolution {
        layer: ScopeLayer::CurrentProject,
        projects: in_order(current),
        matches: Vec::new(),
        question: None,
        excluded,
    };
    let attached = in_order(
        attached
            .iter()
            .map(|attachment| attachment.project_id.as_str())
            .filter(|id| readable(id)),
    );
    if !attached.is_empty() {
        resolution.layer = ScopeLayer::Attached;
        resolution.projects = attached;
        return resolution;
    }
    let matches = matched(&text, index);
    let named_projects = in_order(
        matches
            .iter()
            .filter(|found| found.kind == MatchKind::Project)
            .map(|found| found.project_id.as_str()),
    );
    let other = matches
        .iter()
        .filter(|found| found.kind != MatchKind::Project)
        .collect::<Vec<_>>();
    if !matches.is_empty() {
        let mut targets = in_order(other.iter().map(|found| found.project_id.as_str()));
        if !named_projects.is_empty() {
            // The project in the question settles a name that exists in several.
            let settled = targets
                .iter()
                .filter(|id| named_projects.contains(id))
                .cloned()
                .collect::<Vec<_>>();
            targets = if settled.is_empty() {
                named_projects.clone()
            } else {
                settled
            };
        }
        let ambiguous = other.iter().find(|found| {
            named_projects.is_empty()
                && other
                    .iter()
                    .any(|same| same.label == found.label && same.project_id != found.project_id)
        });
        if let Some(found) = ambiguous {
            let places = targets
                .iter()
                .map(|id| format!("in {}", project_name(index, id)))
                .collect::<Vec<_>>()
                .join(" or ");
            resolution.layer = ScopeLayer::Ambiguous;
            resolution.question = Some(format!("Do you mean {} {places}?", found.label));
        } else {
            resolution.layer = ScopeLayer::Named;
        }
        let kept = targets.clone();
        resolution.matches = matches
            .into_iter()
            .filter(|found| kept.contains(&found.project_id))
            .collect();
        resolution.projects = targets;
        return resolution;
    }
    if general(&text) {
        resolution.layer = ScopeLayer::AllProjects;
        resolution.projects = in_order(
            current
                .into_iter()
                .chain(index.projects.iter().map(|project| project.id.as_str())),
        );
    }
    resolution
}

#[cfg(test)]
#[path = "scope_tests.rs"]
mod tests;
