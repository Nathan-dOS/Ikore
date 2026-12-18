//! Feature 27 (Camada A): built-in default global agent pipelines seeded on
//! initialization. They do not consume user global quotas and are immutable on
//! their own, though each project can activate, set its own trigger, archive,
//! run, or create an editable child pipeline from them.
//!
//! Feature 28 3E (`N230`, `I61`) keeps the mechanism (`template_key`, domain triggers, the
//! `V79` outbox) and replaces three templates with the app's default pipelines
//! (`pipeline_files/defaults.rs`): `builtin:companion-notes` by `Notes`,
//! `builtin:checkpoint-visualizer` by the Visualizer of each checkpoint (3C), and
//! `builtin:post-pulsation-learning` is retired while Learning is on hold (`N224`). An
//! installation that seeded them keeps their rows and history; they no longer run nor listen,
//! and say what replaced them. `builtin:feature-handoff` stays until 3F (`N254`).

use rusqlite::{Connection, TransactionBehavior, params};

use super::{PersistenceService, PersistenceServiceError};
use crate::custom_pipelines::{
    CUSTOM_PIPELINE_SCHEMA_VERSION, CanonicalPipelineRole, CanonicalStep,
    CustomPipelineDefinitionV1, DomainEvent, GateStep, PipelineStep, PipelineTrigger,
};

struct BuiltinTemplateSpec {
    id: &'static str,
    template_key: &'static str,
    name: &'static str,
    description: &'static str,
}

fn builtin_specs() -> Vec<(BuiltinTemplateSpec, CustomPipelineDefinitionV1)> {
    vec![(
        BuiltinTemplateSpec {
            id: "builtin-feature-handoff",
            template_key: "builtin:feature-handoff",
            name: "Feature handoff review",
            description: "Prepares an implementation readiness checklist after a feature is approved.",
        },
        CustomPipelineDefinitionV1 {
            schema_version: CUSTOM_PIPELINE_SCHEMA_VERSION,
            trigger: PipelineTrigger::DomainEvent {
                event: DomainEvent::FeatureApproved,
                stage: None,
            },
            steps: vec![
                PipelineStep::Canonical(CanonicalStep {
                    id: "feature-readiness".into(),
                    label: "Feature agent".into(),
                    role: CanonicalPipelineRole::FeatureAgent,
                    instructions_append: String::new(),
                }),
                PipelineStep::Gate(GateStep {
                    id: "confirm-handoff".into(),
                    label: "Confirm handoff notes".into(),
                    prompt: "Review the readiness checklist and approve to complete handoff."
                        .into(),
                }),
            ],
        },
    )]
}

const SEED_TIMESTAMP: &str = "2026-11-26T00:00:00Z";

/// True when `template_key` matches one of the active built-in templates.
pub(super) fn is_known_builtin_template(template_key: &str) -> bool {
    builtin_specs()
        .iter()
        .any(|(spec, _)| spec.template_key == template_key)
}

impl PersistenceService {
    /// Seeds the active built-in default global pipelines idempotently.
    pub(super) fn ensure_builtin_templates(
        db: &mut Connection,
    ) -> Result<(), PersistenceServiceError> {
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for (spec, definition) in builtin_specs() {
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM custom_pipelines WHERE template_key=?1)",
                [spec.template_key],
                |row| row.get(0),
            )?;
            if exists {
                continue;
            }
            let json = serde_json::to_string(&definition)
                .map_err(|error| PersistenceServiceError::Runtime(error.to_string()))?;
            let sha = crate::exchange::render::sha256_hex(&json);
            tx.execute(
                "INSERT INTO custom_pipelines(
                   id, scope, project_id, name, description, current_version,
                   archived, created_at, updated_at, parent_pipeline_id, template_key
                 ) VALUES(?1, 'global', NULL, ?2, ?3, 1, 0, ?4, ?4, NULL, ?5)",
                params![
                    spec.id,
                    spec.name,
                    spec.description,
                    SEED_TIMESTAMP,
                    spec.template_key,
                ],
            )?;
            tx.execute(
                "INSERT INTO custom_pipeline_versions(
                   pipeline_id, version, definition_json, definition_sha256, created_at
                 ) VALUES(?1, 1, ?2, ?3, ?4)",
                params![spec.id, json, sha, SEED_TIMESTAMP],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}
