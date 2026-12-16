//! Preparation of agent proposals: `propose_stars` and `propose_constellation` (`ST-R07`,
//! `ST-R08`, `ST-R14`–`ST-R16`, `CO-R13`, `4-Q53`, `4-Q56`).
//!
//! A call is admitted or refused as a whole on identity, schema, grants, references, and the
//! proposal limit. Each admitted item is then validated against the current files, outside any
//! guard: `F1`–`F5` and `F8` for its Coordinates and the `OF` rules on the note it would
//! produce. Valid items are kept in the step, invisible to `search` until the stage publishes.

use std::collections::BTreeSet;

use super::grants::{capability_id, check_capability};
use super::host::{SkyToolHost, ToolUseOutcome, ToolUseRecord};
use super::search_tool::check_identity;
use super::{
    AcceptedStarProposal, ExecutionId, ExecutorSkyPolicy, PreparedProposal, ProposalItemError,
    ProposalTool, ProposeConstellationRequest, ProposeConstellationResponse, ProposeStarItem,
    ProposeStarsRequest, ProposeStarsResponse, RejectedStarProposal, ReplayEntry, SkyCapability,
    TOOL_PROPOSE_CONSTELLATION, TOOL_PROPOSE_STARS, ToolErrorCode, ToolErrorEnvelope,
    canonical_digest,
};
use crate::coordinates::{
    CoordinateSpec, StarState, default_coordinates_config, record_fp_validation_attempt,
    validate_coordinate_f1_f5,
};
use crate::observatory::agent_stage::{
    LocatedStar, ObservatoryView, StarLookup, describe_note, plan_new_constellation,
    plan_section_prose, plan_star_mutations,
};
use crate::observatory::{
    ConstellationId, ConstellationType, EnsureConstellationInput, ObservatoryError,
    ObservatoryErrorCode, ReplaceSectionProseInput, StarAuthor, StarId, StarLine,
    StarPublishMutation, issue_star_id,
};
use crate::search::{HostSearchContext, StarLineProjection};

fn error(code: ToolErrorCode) -> ToolErrorEnvelope {
    ToolErrorEnvelope::of(code)
}

fn wire<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

pub(crate) fn observatory_tool_error(failure: &ObservatoryError) -> ToolErrorEnvelope {
    match failure.code {
        ObservatoryErrorCode::UnsupportedObservatoryFormat => {
            error(ToolErrorCode::UnsupportedObservatoryFormat)
        }
        ObservatoryErrorCode::StarConflict => error(ToolErrorCode::StarConflict),
        ObservatoryErrorCode::SectionConflict => error(ToolErrorCode::SectionConflict),
        ObservatoryErrorCode::ConstellationConflict => error(ToolErrorCode::ConstellationConflict),
        ObservatoryErrorCode::RetiredStar => error(ToolErrorCode::RetiredStar),
        ObservatoryErrorCode::UnknownStar => error(ToolErrorCode::UnknownStar),
        _ => error(ToolErrorCode::InvalidProposal),
    }
}

fn item_error(code: String, message: &str) -> ProposalItemError {
    ProposalItemError {
        code,
        message: message.to_owned(),
    }
}

fn rejected(key: &str, errors: Vec<ProposalItemError>, state: StarState) -> RejectedStarProposal {
    RejectedStarProposal {
        key: key.to_owned(),
        errors,
        state: wire(&state),
    }
}

/// The Observatory of the step's project, read outside any guard.
fn view_of(
    host: &SkyToolHost,
    context: &HostSearchContext,
) -> Result<ObservatoryView, ToolErrorEnvelope> {
    let binding = host.binding(&context.project_id)?;
    ObservatoryView::read(binding.checkout_root()).map_err(|failure| {
        if failure.code == ObservatoryErrorCode::UnsupportedObservatoryFormat {
            error(ToolErrorCode::UnsupportedObservatoryFormat)
        } else {
            error(ToolErrorCode::IndexUnavailable)
        }
    })
}

/// A note the step may write to: published, or prepared by `ensure` in this step.
#[derive(Debug, Clone)]
pub(crate) struct TargetNote {
    pub(crate) id: ConstellationId,
    pub(crate) relative_path: String,
    pub(crate) constellation_type: ConstellationType,
    /// The text of a note prepared in this step, not on disk yet.
    pub(crate) prepared_text: Option<String>,
}

/// Notes prepared by `ensure` in this step, with their rendered skeletons (`ST-R14`).
pub(crate) fn prepared_notes(
    host: &SkyToolHost,
    execution: &ExecutionId,
) -> Result<Vec<TargetNote>, ToolErrorEnvelope> {
    let mut notes = Vec::new();
    for proposal in host.states().prepared(execution)? {
        if let PreparedProposal::ProposeConstellation {
            request:
                ProposeConstellationRequest::Ensure {
                    path,
                    constellation_type,
                    title,
                    region,
                    ..
                },
            constellation,
            ..
        } = proposal
        {
            let input = EnsureConstellationInput {
                relative_path: path.clone(),
                constellation_type,
                title,
                region,
            };
            let text = plan_new_constellation(&input, &constellation)
                .map_err(|failure| observatory_tool_error(&failure))?;
            notes.push(TargetNote {
                id: constellation,
                relative_path: path,
                constellation_type,
                prepared_text: Some(text),
            });
        }
    }
    Ok(notes)
}

pub(crate) fn find_target(
    view: &ObservatoryView,
    prepared: &[TargetNote],
    id: &ConstellationId,
) -> Option<TargetNote> {
    view.note_by_id(id)
        .map(|note| TargetNote {
            id: note.id.clone(),
            relative_path: note.relative_path.clone(),
            constellation_type: note.constellation_type,
            prepared_text: None,
        })
        .or_else(|| prepared.iter().find(|note| &note.id == id).cloned())
}

/// The current text of a target note.
pub(crate) fn target_text(
    view: &ObservatoryView,
    target: &TargetNote,
) -> Result<String, ObservatoryError> {
    match &target.prepared_text {
        Some(text) => Ok(text.clone()),
        None => view.read_note(&target.relative_path).map(|(_, text)| text),
    }
}

/// Converts proposal Lines (target IDs) to the note syntax (target paths without `.md`).
pub(crate) fn star_lines(
    view: &ObservatoryView,
    prepared: &[TargetNote],
    lines: &[StarLineProjection],
) -> Option<Vec<StarLine>> {
    lines
        .iter()
        .map(|line| {
            let target = find_target(view, prepared, &line.target)?;
            Some(StarLine {
                line_type: line.line_type,
                target_raw: target
                    .relative_path
                    .strip_suffix(".md")
                    .unwrap_or(&target.relative_path)
                    .to_owned(),
                target_constellation: Some(target.id),
            })
        })
        .collect()
}

/// Everything resolved for one admitted item before its content is validated.
enum Admitted {
    Upsert {
        key: String,
        item: ProposeStarItem,
        target: TargetNote,
        existing: Option<LocatedStar>,
        reserved: StarId,
    },
    Delete {
        key: String,
        item: ProposeStarItem,
        star: LocatedStar,
    },
}

fn locate(view: &ObservatoryView, id: &StarId) -> Result<LocatedStar, ToolErrorEnvelope> {
    match view
        .locate_star(id)
        .map_err(|failure| observatory_tool_error(&failure))?
    {
        StarLookup::Live(star) => Ok(star),
        StarLookup::Retired => Err(error(ToolErrorCode::RetiredStar)),
        StarLookup::Unknown => Err(error(ToolErrorCode::UnknownStar)),
    }
}

fn check_schema(request: &ProposeStarsRequest) -> Result<(), ToolErrorEnvelope> {
    let invalid = || error(ToolErrorCode::InvalidProposal);
    if request.items.is_empty() {
        return Err(invalid());
    }
    let mut keys = BTreeSet::new();
    for item in &request.items {
        let key = match item {
            ProposeStarItem::Upsert {
                key,
                heading,
                text,
                id,
                base,
                ..
            } => {
                if heading.trim().is_empty()
                    || text.trim().is_empty()
                    || id.is_some() != base.is_some()
                {
                    return Err(invalid());
                }
                key
            }
            ProposeStarItem::Delete { key, .. } => key,
        };
        if key.trim().is_empty() || !keys.insert(key.clone()) {
            return Err(invalid());
        }
    }
    Ok(())
}

/// Runs one `propose_stars` call (`ST-R07`, `ST-R08`, `ST-R16`).
pub(crate) fn propose_stars(
    host: &SkyToolHost,
    context: &HostSearchContext,
    policy: &ExecutorSkyPolicy,
    request: &ProposeStarsRequest,
    call_key: &str,
) -> Result<ProposeStarsResponse, ToolErrorEnvelope> {
    let mut capabilities = Vec::new();
    let result =
        propose_stars_admitted(host, context, policy, request, call_key, &mut capabilities);
    let outcome = match &result {
        Ok(_) => ToolUseOutcome::Allowed,
        Err(refusal) => ToolUseOutcome::Refused(refusal.error.code),
    };
    host.submit(ToolUseRecord {
        project_id: context.project_id.clone(),
        execution_id: context.execution_id.clone(),
        executor_id: policy.executor_id.clone(),
        tool: TOOL_PROPOSE_STARS.to_owned(),
        capabilities,
        outcome,
        traces: Vec::new(),
    });
    result
}

fn propose_stars_admitted(
    host: &SkyToolHost,
    context: &HostSearchContext,
    policy: &ExecutorSkyPolicy,
    request: &ProposeStarsRequest,
    call_key: &str,
    capabilities: &mut Vec<String>,
) -> Result<ProposeStarsResponse, ToolErrorEnvelope> {
    let execution = check_identity(host, context)?;
    check_schema(request)?;
    let states = host.states();
    let digest = canonical_digest(request);
    if let Some(delivered) = states.replay(
        &execution,
        call_key,
        &digest,
        ToolErrorCode::InvalidProposal,
    )? {
        return serde_json::from_str(&delivered).map_err(|_| error(ToolErrorCode::InvalidProposal));
    }

    let view = view_of(host, context)?;
    let prepared = prepared_notes(host, &execution)?;
    let mut admitted = Vec::with_capacity(request.items.len());
    for item in &request.items {
        match item {
            ProposeStarItem::Upsert {
                key,
                constellation,
                kind,
                id,
                ..
            } => {
                let grant = SkyCapability::ProposeStarsUpsert(*kind);
                capabilities.push(capability_id(&grant));
                check_capability(policy, &grant)?;
                let target = find_target(&view, &prepared, constellation)
                    .ok_or_else(|| error(ToolErrorCode::UnknownConstellation))?;
                let existing = match id {
                    Some(id) => {
                        let star = locate(&view, id)?;
                        if &star.constellation_id != constellation {
                            return Err(error(ToolErrorCode::UnknownStar));
                        }
                        let stored = SkyCapability::ProposeStarsUpsert(star.kind);
                        capabilities.push(capability_id(&stored));
                        check_capability(policy, &stored)?;
                        Some(star)
                    }
                    None => None,
                };
                let reserved = match (
                    states.find_prepared(&execution, ProposalTool::ProposeStars, key)?,
                    &existing,
                ) {
                    (Some(PreparedProposal::ProposeStars { star_id, .. }), _) => star_id,
                    (_, Some(star)) => star.star_id.clone(),
                    (_, None) => issue_star_id(),
                };
                admitted.push(Admitted::Upsert {
                    key: key.clone(),
                    item: item.clone(),
                    target,
                    existing,
                    reserved,
                });
            }
            ProposeStarItem::Delete {
                key,
                constellation,
                id,
                ..
            } => {
                let star = locate(&view, id)?;
                if &star.constellation_id != constellation {
                    return Err(error(ToolErrorCode::UnknownStar));
                }
                let grant = SkyCapability::ProposeStarsDelete(star.kind);
                capabilities.push(capability_id(&grant));
                check_capability(policy, &grant)?;
                admitted.push(Admitted::Delete {
                    key: key.clone(),
                    item: item.clone(),
                    star,
                });
            }
        }
    }
    capabilities.sort();
    capabilities.dedup();

    let keys: Vec<String> = request
        .items
        .iter()
        .map(|item| match item {
            ProposeStarItem::Upsert { key, .. } | ProposeStarItem::Delete { key, .. } => {
                key.clone()
            }
        })
        .collect();
    if !states.fits_new_keys(
        &execution,
        ProposalTool::ProposeStars,
        &keys,
        policy.proposal_limit,
    )? {
        return Err(error(ToolErrorCode::ProposalLimitExceeded));
    }

    let mut accepted = Vec::new();
    let mut rejections = Vec::new();
    let mut to_prepare = Vec::new();
    let pulse = states.pulse_of(&execution)?;
    for entry in admitted {
        match entry {
            Admitted::Upsert {
                key,
                item,
                target,
                existing,
                reserved,
            } => match validate_upsert(
                host,
                &execution,
                &view,
                &prepared,
                &key,
                &item,
                &target,
                existing.as_ref(),
                &reserved,
                pulse.clone(),
            )? {
                Ok(()) => {
                    accepted.push(AcceptedStarProposal {
                        key: key.clone(),
                        id: reserved.clone(),
                    });
                    to_prepare.push(PreparedProposal::ProposeStars {
                        digest: canonical_digest(&item),
                        key,
                        item,
                        star_id: reserved,
                    });
                }
                Err(rejection) => rejections.push(rejection),
            },
            Admitted::Delete { key, item, star } => {
                let ProposeStarItem::Delete { base, .. } = &item else {
                    unreachable!("a delete entry holds a delete item");
                };
                if &star.base != base {
                    rejections.push(rejected(
                        &key,
                        vec![item_error(
                            ToolErrorCode::StarConflict.as_str().to_owned(),
                            ToolErrorCode::StarConflict.message(),
                        )],
                        StarState::Unverified,
                    ));
                    continue;
                }
                accepted.push(AcceptedStarProposal {
                    key: key.clone(),
                    id: star.star_id.clone(),
                });
                to_prepare.push(PreparedProposal::ProposeStars {
                    digest: canonical_digest(&item),
                    key,
                    item,
                    star_id: star.star_id,
                });
            }
        }
    }
    states.prepare_all(&execution, policy.proposal_limit, to_prepare)?;
    let response = ProposeStarsResponse {
        accepted,
        rejected: rejections,
    };
    let delivered =
        serde_json::to_string(&response).map_err(|_| error(ToolErrorCode::InvalidProposal))?;
    states.record_replay(
        &execution,
        ReplayEntry {
            call_key: call_key.to_owned(),
            arguments_digest: digest,
            response_json: delivered,
        },
    )?;
    Ok(response)
}

/// Builds the format mutation of an upsert item (`OF-R12`, `ST-R07`).
pub(crate) fn upsert_mutation(
    view: &ObservatoryView,
    prepared: &[TargetNote],
    item: &ProposeStarItem,
    pulse: Option<String>,
) -> Option<StarPublishMutation> {
    let ProposeStarItem::Upsert {
        heading,
        kind,
        text,
        coordinates,
        also,
        lines,
        id,
        base,
        ..
    } = item
    else {
        return None;
    };
    Some(StarPublishMutation {
        star_id: id.clone(),
        expected_base: base.clone(),
        heading: heading.clone(),
        kind: *kind,
        text: text.clone(),
        primary_coordinate: coordinates.clone(),
        also: also.clone(),
        lines: star_lines(view, prepared, lines)?,
        author: StarAuthor::Agent,
        pulse_id: pulse,
    })
}

/// `F1`–`F5` on every concrete Coordinate, then `F8`, then the `OF` rules on the resulting note.
/// The outer error refuses the call; the inner one rejects only this item.
#[allow(clippy::too_many_arguments)]
fn validate_upsert(
    host: &SkyToolHost,
    execution: &ExecutionId,
    view: &ObservatoryView,
    prepared: &[TargetNote],
    key: &str,
    item: &ProposeStarItem,
    target: &TargetNote,
    existing: Option<&LocatedStar>,
    reserved: &StarId,
    pulse: Option<String>,
) -> Result<Result<(), RejectedStarProposal>, ToolErrorEnvelope> {
    let ProposeStarItem::Upsert {
        kind,
        coordinates,
        also,
        id,
        ..
    } = item
    else {
        return Ok(Ok(()));
    };
    if let Some(PreparedProposal::ProposeStars {
        item: earlier,
        star_id,
        ..
    }) = host
        .states()
        .find_prepared(execution, ProposalTool::ProposeStars, key)?
    {
        let earlier_kind = match &earlier {
            ProposeStarItem::Upsert { kind, .. } => Some(*kind),
            ProposeStarItem::Delete { .. } => None,
        };
        if earlier_kind != Some(*kind) || id.as_ref().is_some_and(|id| id != &star_id) {
            return Ok(Err(rejected(
                key,
                vec![item_error(
                    ToolErrorCode::InvalidProposal.as_str().to_owned(),
                    ToolErrorCode::InvalidProposal.message(),
                )],
                StarState::Unverified,
            )));
        }
    }

    let binding = host.binding(&target_project(host, execution)?)?;
    let config = default_coordinates_config();
    let mut coordinate_result = Ok(());
    for spec in coordinates.iter().chain(also.iter()) {
        if let CoordinateSpec::Concrete { .. } = spec
            && let Err(failure) = validate_coordinate_f1_f5(binding.checkout_root(), spec, &config)
        {
            coordinate_result = Err(failure);
            break;
        }
    }
    let mut sink = super::publication::QuarantineEvents::default();
    let attempt = record_fp_validation_attempt(
        &execution.0,
        reserved,
        key,
        coordinate_result,
        &config,
        &mut sink,
    );
    if let Some(failure) = &attempt.error {
        return Ok(Err(rejected(
            key,
            vec![item_error(wire(&failure.code), &failure.message)],
            attempt.state,
        )));
    }
    if attempt.state == StarState::Quarantined {
        return Ok(Err(rejected(
            key,
            vec![item_error(
                ToolErrorCode::InvalidProposal.as_str().to_owned(),
                ToolErrorCode::InvalidProposal.message(),
            )],
            StarState::Quarantined,
        )));
    }

    let Some(mutation) = upsert_mutation(view, prepared, item, pulse) else {
        return Ok(Err(rejected(
            key,
            vec![item_error(
                wire(&ObservatoryErrorCode::InvalidLineTarget),
                "Invalid line target.",
            )],
            StarState::Unverified,
        )));
    };
    let text = target_text(view, target).map_err(|failure| observatory_tool_error(&failure))?;
    let extra: Vec<String> = prepared
        .iter()
        .map(|note| note.relative_path.clone())
        .collect();
    let reserved_slot = if existing.is_some() {
        Vec::new()
    } else {
        vec![Some(reserved.clone())]
    };
    match plan_star_mutations(
        view,
        &target.relative_path,
        &text,
        std::slice::from_ref(&mutation),
        &reserved_slot,
        &extra,
    ) {
        Ok(plan) if plan.conflicts.is_empty() => Ok(Ok(())),
        Ok(plan) => {
            let failure = &plan.conflicts[0].1;
            Ok(Err(rejected(
                key,
                vec![item_error(wire(&failure.code), &failure.message)],
                StarState::Unverified,
            )))
        }
        Err(failure) => Ok(Err(rejected(
            key,
            vec![item_error(wire(&failure.code), &failure.message)],
            StarState::Unverified,
        ))),
    }
}

fn target_project(
    host: &SkyToolHost,
    execution: &ExecutionId,
) -> Result<String, ToolErrorEnvelope> {
    host.states().project_of(execution)
}

/// Runs one `propose_constellation` call (`ST-R14`, `ST-R15`).
pub(crate) fn propose_constellation(
    host: &SkyToolHost,
    context: &HostSearchContext,
    policy: &ExecutorSkyPolicy,
    request: &ProposeConstellationRequest,
    call_key: &str,
) -> Result<ProposeConstellationResponse, ToolErrorEnvelope> {
    host.notify_pool_slot_held(&context.execution_id);
    let mut capabilities = Vec::new();
    let result =
        propose_constellation_admitted(host, context, policy, request, call_key, &mut capabilities);
    let outcome = match &result {
        Ok(_) => ToolUseOutcome::Allowed,
        Err(refusal) => ToolUseOutcome::Refused(refusal.error.code),
    };
    host.submit(ToolUseRecord {
        project_id: context.project_id.clone(),
        execution_id: context.execution_id.clone(),
        executor_id: policy.executor_id.clone(),
        tool: TOOL_PROPOSE_CONSTELLATION.to_owned(),
        capabilities,
        outcome,
        traces: Vec::new(),
    });
    result
}

fn propose_constellation_admitted(
    host: &SkyToolHost,
    context: &HostSearchContext,
    policy: &ExecutorSkyPolicy,
    request: &ProposeConstellationRequest,
    call_key: &str,
    capabilities: &mut Vec<String>,
) -> Result<ProposeConstellationResponse, ToolErrorEnvelope> {
    let execution = check_identity(host, context)?;
    let states = host.states();
    let digest = canonical_digest(request);
    if let Some(delivered) = states.replay(
        &execution,
        call_key,
        &digest,
        ToolErrorCode::InvalidProposal,
    )? {
        return serde_json::from_str(&delivered).map_err(|_| error(ToolErrorCode::InvalidProposal));
    }
    let view = view_of(host, context)?;
    let prepared = prepared_notes(host, &execution)?;
    let response = match request {
        ProposeConstellationRequest::Ensure {
            key,
            path,
            constellation_type,
            title,
            region,
        } => {
            let grant = SkyCapability::ProposeConstellationEnsure(*constellation_type);
            capabilities.push(capability_id(&grant));
            check_capability(policy, &grant)?;
            if key.trim().is_empty() {
                return Err(error(ToolErrorCode::InvalidProposal));
            }
            if let Some(earlier) =
                states.find_prepared(&execution, ProposalTool::ProposeConstellation, key)?
                && earlier.digest() != canonical_digest(request)
            {
                return Err(error(ToolErrorCode::InvalidProposal));
            }
            let input = EnsureConstellationInput {
                relative_path: path.clone(),
                constellation_type: *constellation_type,
                title: title.clone(),
                region: region.clone(),
            };
            if let Some(note) = view.note_by_path(path) {
                if note.constellation_type != *constellation_type || &note.region != region {
                    return Err(error(ToolErrorCode::ConstellationConflict));
                }
                ProposeConstellationResponse {
                    key: None,
                    constellation: note.id.clone(),
                    path: Some(path.clone()),
                    status: Some("published".to_owned()),
                    headings: None,
                    heading: None,
                    text: None,
                    section_base: None,
                }
            } else {
                if !states.fits_new_keys(
                    &execution,
                    ProposalTool::ProposeConstellation,
                    std::slice::from_ref(key),
                    policy.proposal_limit,
                )? {
                    return Err(error(ToolErrorCode::ProposalLimitExceeded));
                }
                let id = host.reserve_path(
                    &context.project_id,
                    path,
                    *constellation_type,
                    region.as_deref(),
                    &execution,
                )?;
                if let Err(failure) = plan_new_constellation(&input, &id) {
                    return Err(observatory_tool_error(&failure));
                }
                states.prepare_all(
                    &execution,
                    policy.proposal_limit,
                    vec![PreparedProposal::ProposeConstellation {
                        key: key.clone(),
                        request: request.clone(),
                        constellation: id.clone(),
                        digest: canonical_digest(request),
                    }],
                )?;
                ProposeConstellationResponse {
                    key: None,
                    constellation: id,
                    path: Some(path.clone()),
                    status: Some("prepared".to_owned()),
                    headings: None,
                    heading: None,
                    text: None,
                    section_base: None,
                }
            }
        }
        ProposeConstellationRequest::Inspect { path, heading } => {
            let target = view
                .note_by_path(path)
                .map(|note| TargetNote {
                    id: note.id.clone(),
                    relative_path: note.relative_path.clone(),
                    constellation_type: note.constellation_type,
                    prepared_text: None,
                })
                .or_else(|| {
                    prepared
                        .iter()
                        .find(|note| &note.relative_path == path)
                        .cloned()
                })
                .ok_or_else(|| error(ToolErrorCode::UnknownConstellation))?;
            let grant = SkyCapability::ProposeConstellationInspect(target.constellation_type);
            capabilities.push(capability_id(&grant));
            if check_capability(policy, &grant).is_err() {
                return Err(error(ToolErrorCode::UnknownConstellation));
            }
            let text =
                target_text(&view, &target).map_err(|failure| observatory_tool_error(&failure))?;
            let inspection = describe_note(&text, heading.as_deref())
                .map_err(|failure| observatory_tool_error(&failure))?;
            states.reserve_queries(&execution, 1, policy.query_limit)?;
            let (heading, section_text, section_base) = match inspection.section {
                Some((heading, text, base)) => (Some(heading), Some(text), Some(base)),
                None => (None, None, None),
            };
            ProposeConstellationResponse {
                key: None,
                constellation: inspection.id,
                path: Some(target.relative_path),
                status: None,
                headings: Some(inspection.headings),
                heading,
                text: section_text,
                section_base,
            }
        }
        ProposeConstellationRequest::SetProse {
            key,
            constellation,
            heading,
            section_base,
            text,
        } => {
            if key.trim().is_empty() {
                return Err(error(ToolErrorCode::InvalidProposal));
            }
            let target = find_target(&view, &prepared, constellation)
                .ok_or_else(|| error(ToolErrorCode::UnknownConstellation))?;
            let grant = SkyCapability::ProposeConstellationSetProse(target.constellation_type);
            capabilities.push(capability_id(&grant));
            check_capability(policy, &grant)?;
            if let Some(earlier) =
                states.find_prepared(&execution, ProposalTool::ProposeConstellation, key)?
                && let PreparedProposal::ProposeConstellation {
                    request:
                        ProposeConstellationRequest::SetProse {
                            constellation: earlier_target,
                            heading: earlier_heading,
                            ..
                        },
                    ..
                } = &earlier
                && (earlier_target != constellation || earlier_heading != heading)
            {
                return Err(error(ToolErrorCode::InvalidProposal));
            }
            let current =
                target_text(&view, &target).map_err(|failure| observatory_tool_error(&failure))?;
            plan_section_prose(
                &current,
                &ReplaceSectionProseInput {
                    constellation_id: constellation.clone(),
                    heading: heading.clone(),
                    section_base: section_base.clone(),
                    new_text: text.clone(),
                },
            )
            .map_err(|failure| observatory_tool_error(&failure))?;
            states.prepare_all(
                &execution,
                policy.proposal_limit,
                vec![PreparedProposal::ProposeConstellation {
                    key: key.clone(),
                    request: request.clone(),
                    constellation: constellation.clone(),
                    digest: canonical_digest(request),
                }],
            )?;
            ProposeConstellationResponse {
                key: Some(key.clone()),
                constellation: constellation.clone(),
                path: None,
                status: Some("prepared".to_owned()),
                headings: None,
                heading: Some(heading.clone()),
                text: None,
                section_base: None,
            }
        }
    };
    let delivered =
        serde_json::to_string(&response).map_err(|_| error(ToolErrorCode::InvalidProposal))?;
    states.record_replay(
        &execution,
        ReplayEntry {
            call_key: call_key.to_owned(),
            arguments_digest: digest,
            response_json: delivered,
        },
    )?;
    Ok(response)
}
