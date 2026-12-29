//! What the host tells the Companion with a message: where to look, in the layers of `N137`,
//! and what the conversation is about. Names are resolved here, without a model.

use serde_json::json;

use super::scope::{ScopeAttachment, ScopeLayer, resolve_scope};
use super::{AttachmentKind, Evidence, EvidenceKind};
use crate::persistence_service::{PersistenceService, PersistenceServiceError as Error};

/// The notice of one message and the places it already cites: the runs the conversation is
/// attached to.
#[derive(Debug, Default)]
pub struct TurnReach {
    pub notice: Option<String>,
    pub evidence: Vec<Evidence>,
}

impl PersistenceService {
    pub fn companion_turn_reach(
        &self,
        conversation_id: &str,
        current_project: Option<&str>,
        content: &str,
    ) -> Result<TurnReach, Error> {
        let attachments = self.conversation_attachments(conversation_id)?;
        let index = self.companion_name_index()?;
        let projects = self.reach_projects()?;
        let name = |id: &str| {
            projects
                .iter()
                .find(|project| project.id == id)
                .map_or_else(|| "?".to_owned(), |project| project.name.clone())
        };
        let scoped = attachments
            .iter()
            .map(|attachment| ScopeAttachment {
                project_id: attachment.project_id.clone(),
                label: attachment.label.clone(),
            })
            .collect::<Vec<_>>();
        let resolved = resolve_scope(content, &scoped, current_project, &index);
        let mut evidence = Vec::new();
        let mut attached = Vec::new();
        for attachment in &attachments {
            let readable = index
                .projects
                .iter()
                .any(|project| project.id == attachment.project_id);
            if !readable {
                continue;
            }
            let run = attachment.kind != AttachmentKind::Agent;
            let summary = run
                .then(|| self.summarize_execution_deterministic(&attachment.subject_id))
                .transpose()?
                .map(|summary| summary.summary_line);
            if run {
                evidence.push(Evidence {
                    kind: EvidenceKind::Logs,
                    project_id: attachment.project_id.clone(),
                    subject_id: attachment.subject_id.clone(),
                    label: format!(
                        "Logs · {} · {}",
                        name(&attachment.project_id),
                        attachment.label
                    ),
                    at: None,
                });
            }
            attached.push(json!({
                "about": attachment.kind,
                "name": attachment.label,
                "project": name(&attachment.project_id),
                "runId": run.then_some(&attachment.subject_id),
                "summary": summary,
            }));
        }
        let advice = match resolved.layer {
            ScopeLayer::Attached => "Start with the attached subject.",
            ScopeLayer::Named => "The names in the question point to these projects.",
            ScopeLayer::CurrentProject => "Start with the current project.",
            ScopeLayer::AllProjects => {
                "A general question: call list_runs without a project first; its summaries cost little."
            }
            ScopeLayer::Ambiguous => "Ask the question in ask before answering.",
        };
        let notice = json!({
            "trust": "host",
            "source": "companion/reach",
            "kind": "scope",
            "layer": resolved.layer,
            "advice": advice,
            "lookIn": resolved.projects.iter().map(|id| name(id)).collect::<Vec<_>>(),
            "recognised": resolved.matches,
            "ask": resolved.question,
            "notRead": resolved.excluded,
            "attached": attached,
            "projects": index.projects.iter().map(|project| &project.name).collect::<Vec<_>>(),
        })
        .to_string();
        let notice = crate::llm::adapter::sanitize_model_text(&notice)
            .map_err(|_| Error::Validation("Scope unavailable after sanitization.".into()))?;
        Ok(TurnReach {
            notice: Some(notice),
            evidence,
        })
    }
}
