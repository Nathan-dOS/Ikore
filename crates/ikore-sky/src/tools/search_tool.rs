//! `search` and `read_star` over the explicit host (`ST-R01`–`ST-R06`, `ST-R13`, `E5`, `E7`, `FD1`).
//!
//! Admission order: identity → schema (with sanitization) → grants → projects → context →
//! replay → balance → query embeddings (outside the pool) → pool slot → atomic debit →
//! search over the pinned generations. A refusal before the debit never spends queries; a
//! failure after it gives them back.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::grants::{capability_id, check_capability};
use super::host::{SkyToolHost, ToolUseOutcome, ToolUseRecord};
use super::{
    ExecutionId, ExecutorSkyPolicy, ReadStarRequest, ReadStarResponse, ReplayEntry, SkyCapability,
    TOOL_READ_STAR, TOOL_SEARCH, ToolErrorCode, ToolErrorEnvelope, canonical_digest,
};
use crate::search::{
    HostSearchContext, SearchAblations, SearchInputs, SearchQuery, SearchQueryType, SearchRequest,
    SearchResponse, embed_search_queries, execute_search, project_star_hit,
};

/// The transport form of a search: the domain queries plus the optional project list (`FD1`, `4-Q52`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SearchToolRequest {
    pub queries: Vec<SearchQuery>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projects: Option<Vec<String>>,
}

impl From<&SearchRequest> for SearchToolRequest {
    fn from(request: &SearchRequest) -> Self {
        Self {
            queries: request.queries.clone(),
            projects: None,
        }
    }
}

fn error(code: ToolErrorCode) -> ToolErrorEnvelope {
    ToolErrorEnvelope::of(code)
}

/// The step of `context` must be open for the same project (`E2`, `E3`, `ST-R04`).
pub(crate) fn check_identity(
    host: &SkyToolHost,
    context: &HostSearchContext,
) -> Result<ExecutionId, ToolErrorEnvelope> {
    let execution = ExecutionId(context.execution_id.clone());
    let project = host.states().project_of(&execution)?;
    if project != context.project_id {
        return Err(error(ToolErrorCode::InvalidExecution));
    }
    Ok(execution)
}

fn sanitized_text(text: &str) -> Result<String, ToolErrorEnvelope> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(error(ToolErrorCode::InvalidQuery));
    }
    ikore_text_policy::secret_redactor::redact_secrets(trimmed)
        .map(|redaction| redaction.text)
        .map_err(|_| error(ToolErrorCode::InvalidQuery))
}

/// A canonical relative path: no root, drive, `..`, glob, or empty component (`ST-R02`).
fn valid_path(path: &str) -> bool {
    let path = path.trim();
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.contains(['*', '?', '[', ']', ':'])
        && path
            .trim_end_matches('/')
            .split('/')
            .all(|component| !component.is_empty() && component != "." && component != "..")
}

/// Validates every query of the batch and sanitizes its free text (`ST-R01`).
pub(crate) fn validate_queries(
    queries: &[SearchQuery],
) -> Result<SearchRequest, ToolErrorEnvelope> {
    if queries.is_empty() {
        return Err(error(ToolErrorCode::InvalidQuery));
    }
    let mut sanitized = Vec::with_capacity(queries.len());
    for query in queries {
        let checked = match query {
            SearchQuery::Project { query } => SearchQuery::Project {
                query: sanitized_text(query)?,
            },
            SearchQuery::Feature { query } => SearchQuery::Feature {
                query: sanitized_text(query)?,
            },
            SearchQuery::Stage { query } => SearchQuery::Stage {
                query: sanitized_text(query)?,
            },
            SearchQuery::Kind { kinds, query } => {
                let unique: BTreeSet<_> = kinds.iter().map(|kind| format!("{kind:?}")).collect();
                if kinds.is_empty() || unique.len() != kinds.len() {
                    return Err(error(ToolErrorCode::InvalidQuery));
                }
                SearchQuery::Kind {
                    kinds: kinds.clone(),
                    query: sanitized_text(query)?,
                }
            }
            SearchQuery::Language { language, query } => SearchQuery::Language {
                language: *language,
                query: sanitized_text(query)?,
            },
            SearchQuery::Docs { query } => SearchQuery::Docs {
                query: sanitized_text(query)?,
            },
            SearchQuery::Symbol { symbol } => {
                let symbol = symbol.trim();
                if symbol.is_empty() || symbol.chars().any(char::is_whitespace) {
                    return Err(error(ToolErrorCode::InvalidQuery));
                }
                SearchQuery::Symbol {
                    symbol: symbol.to_owned(),
                }
            }
            SearchQuery::Path { path } => {
                if !valid_path(path) {
                    return Err(error(ToolErrorCode::InvalidQuery));
                }
                SearchQuery::Path {
                    path: path.trim().trim_end_matches('/').to_owned(),
                }
            }
            SearchQuery::Recent { pulsations, query } => {
                if *pulsations == 0 {
                    return Err(error(ToolErrorCode::InvalidQuery));
                }
                SearchQuery::Recent {
                    pulsations: *pulsations,
                    query: sanitized_text(query)?,
                }
            }
        };
        sanitized.push(checked);
    }
    Ok(SearchRequest { queries: sanitized })
}

/// The projects the batch reads: the token's project by default, otherwise the list, each
/// granted to the step and attached; the same answer for unknown and not granted (`4-Q52`).
fn resolve_projects(
    host: &SkyToolHost,
    execution: &ExecutionId,
    context: &HostSearchContext,
    projects: Option<&[String]>,
) -> Result<Vec<String>, ToolErrorEnvelope> {
    let Some(projects) = projects else {
        return Ok(vec![context.project_id.clone()]);
    };
    let unique: BTreeSet<&str> = projects.iter().map(String::as_str).collect();
    if projects.is_empty()
        || unique.len() != projects.len()
        || projects.iter().any(|project| project.trim().is_empty())
    {
        return Err(error(ToolErrorCode::InvalidQuery));
    }
    for project in projects {
        if !host.states().may_read_project(execution, project)? || !host.is_attached(project) {
            return Err(error(ToolErrorCode::ProjectNotGranted));
        }
    }
    Ok(projects.to_vec())
}

fn check_context(
    context: &HostSearchContext,
    request: &SearchRequest,
) -> Result<(), ToolErrorEnvelope> {
    for query in &request.queries {
        let missing = match query.query_type() {
            SearchQueryType::Feature => context.active_feature_constellation.is_none(),
            SearchQueryType::Stage => context.active_stage_role.is_none(),
            _ => false,
        };
        if missing {
            return Err(error(ToolErrorCode::ContextUnavailable));
        }
    }
    Ok(())
}

fn record(
    host: &SkyToolHost,
    context: &HostSearchContext,
    policy: &ExecutorSkyPolicy,
    tool: &str,
    capabilities: Vec<String>,
    outcome: ToolUseOutcome,
    traces: Vec<crate::search::SearchTraceRecord>,
) {
    host.submit(ToolUseRecord {
        project_id: context.project_id.clone(),
        execution_id: context.execution_id.clone(),
        executor_id: policy.executor_id.clone(),
        tool: tool.to_owned(),
        capabilities,
        outcome,
        traces,
    });
}

/// Runs one `search` call (`ST-R01`–`ST-R05`, `ST-R13`, `E5`).
pub(crate) fn search(
    host: &SkyToolHost,
    context: &HostSearchContext,
    policy: &ExecutorSkyPolicy,
    request: &SearchToolRequest,
    call_key: &str,
) -> Result<SearchResponse, ToolErrorEnvelope> {
    let result = search_admitted(host, context, policy, request, call_key);
    if let Err(refusal) = &result {
        record(
            host,
            context,
            policy,
            TOOL_SEARCH,
            search_capabilities(&request.queries),
            ToolUseOutcome::Refused(refusal.error.code),
            Vec::new(),
        );
    }
    result
}

fn search_admitted(
    host: &SkyToolHost,
    context: &HostSearchContext,
    policy: &ExecutorSkyPolicy,
    request: &SearchToolRequest,
    call_key: &str,
) -> Result<SearchResponse, ToolErrorEnvelope> {
    let execution = check_identity(host, context)?;
    let sanitized = validate_queries(&request.queries)?;
    for query in &sanitized.queries {
        check_capability(policy, &SkyCapability::Search(query.query_type()))?;
    }
    let projects = resolve_projects(host, &execution, context, request.projects.as_deref())?;
    check_context(context, &sanitized)?;

    let digest = canonical_digest(request);
    let states = host.states();
    if let Some(delivered) =
        states.replay(&execution, call_key, &digest, ToolErrorCode::InvalidQuery)?
    {
        return serde_json::from_str(&delivered)
            .map_err(|_| error(ToolErrorCode::IndexUnavailable));
    }
    let count = sanitized.queries.len() as u32;
    let balance = states.budget(&execution, policy.query_limit)?;
    if count > balance.limit.saturating_sub(balance.used) {
        return Err(error(ToolErrorCode::BudgetExhausted));
    }

    let vectors = host.with_provider(|provider| embed_search_queries(&sanitized, provider))?;
    let _slot = host.pool().acquire()?;
    host.notify_pool_slot_held(&context.execution_id);
    let budget = states.reserve_queries(&execution, count, policy.query_limit)?;
    let outcome = projects
        .iter()
        .map(|project| host.binding(project).map(|binding| binding.source()))
        .collect::<Result<Vec<_>, _>>()
        .and_then(|sources| {
            execute_search(&SearchInputs {
                context,
                request: &sanitized,
                config: host.search_config(),
                ablations: SearchAblations::default(),
                sources: &sources,
                query_vectors: &vectors,
                budget,
            })
        });
    let outcome = match outcome {
        Ok(outcome) => outcome,
        Err(failure) => {
            states.refund_queries(&execution, count)?;
            return Err(failure);
        }
    };
    let delivered = serde_json::to_string(&outcome.response)
        .map_err(|_| error(ToolErrorCode::IndexUnavailable))?;
    states.record_replay(
        &execution,
        ReplayEntry {
            call_key: call_key.to_owned(),
            arguments_digest: digest,
            response_json: delivered,
        },
    )?;
    record(
        host,
        context,
        policy,
        TOOL_SEARCH,
        search_capabilities(&request.queries),
        ToolUseOutcome::Allowed,
        outcome.traces,
    );
    Ok(outcome.response)
}

/// Runs one `read_star` call: own grant, same project, current revision, eligible Star; the
/// same `unknown_star` for unknown, retired, quarantined, or foreign IDs (`ST-R06`).
pub(crate) fn read_star(
    host: &SkyToolHost,
    context: &HostSearchContext,
    policy: &ExecutorSkyPolicy,
    request: &ReadStarRequest,
) -> Result<ReadStarResponse, ToolErrorEnvelope> {
    let result = (|| {
        check_identity(host, context)?;
        check_capability(policy, &SkyCapability::ReadStar)?;
        let binding = host.binding(&context.project_id)?;
        let source = binding.source();
        project_star_hit(context, host.search_config(), &source, &request.id)
            .map(|star| ReadStarResponse { star })
            .ok_or_else(|| error(ToolErrorCode::UnknownStar))
    })();
    let outcome = match &result {
        Ok(_) => ToolUseOutcome::Allowed,
        Err(refusal) => ToolUseOutcome::Refused(refusal.error.code),
    };
    record(
        host,
        context,
        policy,
        TOOL_READ_STAR,
        vec![capability_id(&SkyCapability::ReadStar)],
        outcome,
        Vec::new(),
    );
    result
}

/// The grant identifiers a search batch needs, for `capability_uses` (`ADR-043`).
pub(crate) fn search_capabilities(queries: &[SearchQuery]) -> Vec<String> {
    let mut ids: Vec<String> = queries
        .iter()
        .map(|query| capability_id(&SkyCapability::Search(query.query_type())))
        .collect();
    ids.sort();
    ids.dedup();
    ids
}
