//! Durable plan-note publication, sharing the host's canonical path and hash protocol.
use super::{
    Feature,
    service::{FeatureForgeService, invalid},
};
use crate::{
    orchestration::{ExpectedFileContent, publication},
    persistence_service::PersistenceServiceError as Error,
};
use rusqlite::{Connection, TransactionBehavior, params};

pub(crate) fn queue_plan(db: &Connection, feature: &Feature) -> Result<(), Error> {
    let b = &feature.brief;
    let mut content = format!(
        "---\ntype: feature_plan\nstatus: approved_plan\nfeature-id: {}\nrevision: {}\n---\n\n# Feature plan\n\nThis is approved planning scope, not evidence of implemented behavior.\n\n## Objective\n\n{}\n\n## Audience\n\n{}\n\n## Behavior\n\n{}\n\n## Scope\n\n{}\n\n## Exclusions\n\n{}\n\n",
        feature.id, feature.revision, b.objective, b.audience, b.behavior, b.scope, b.exclusions
    );
    if !b.stories.is_empty() {
        content.push_str("## Stories\n\n");
        for story in &b.stories {
            let mvp = if story.priority == 1 { " (MVP)" } else { "" };
            content.push_str(&format!(
                "### {} · P{}{} · {}\n\n{}\n\nIndependent test: {}\n\n",
                story.id, story.priority, mvp, story.title, story.rationale, story.independent_test
            ));
            for s in &story.scenarios {
                content.push_str(&format!(
                    "- Given {} / When {} / Then {}\n",
                    s.given, s.when, s.then
                ));
            }
            content.push('\n');
        }
        content.push_str("## Edge cases\n\n");
        for e in &b.edge_cases {
            content.push_str(&format!(
                "- {} [{}] {}\n",
                e.id,
                e.story_ids.join(", "),
                e.description
            ));
        }
        content.push_str("\n## Success measures\n\n");
        for m in &b.success_criteria {
            let proof = match m.kind {
                ikore_contracts::forge::SuccessKindV1::Verifiable => {
                    format!("Acceptance criteria {}", m.criterion_ids.join(", "))
                }
                ikore_contracts::forge::SuccessKindV1::PostUse => {
                    "Post-use indicator (outside Integrator verification)".to_owned()
                }
            };
            content.push_str(&format!(
                "- {} [{}] {} — {proof}\n",
                m.id,
                m.story_ids.join(", "),
                m.description
            ));
        }
        if let Some(d) = &b.technical_direction {
            content.push_str(&format!(
                "\n## Technical direction\n\nRecommendation: {}\n\nRationale: {}\n",
                d.recommendation, d.rationale
            ));
            for choice in &d.rejected_alternatives {
                content.push_str(&format!("- Rejected alternative: {choice}\n"));
            }
        }
    }
    content.push_str("## Acceptance criteria\n\n");
    for criterion in &b.criteria {
        if let Some(ids) = b
            .criterion_stories
            .get(&criterion.id)
            .filter(|ids| !ids.is_empty())
        {
            content.push_str(&format!("Stories [{}]\n", ids.join(", ")));
        }
        content.push_str(&format!("- {}: {}\n", criterion.id, criterion.description));
    }
    content.push_str("\n## Task proposals\n\n");
    for (index, task) in b.tasks.iter().enumerate() {
        if let Some(id) = b.task_plan_ids.get(index) {
            let stories = b
                .task_stories
                .get(id)
                .map(|ids| ids.join(", "))
                .unwrap_or_default();
            let links = b
                .task_criterion_links
                .get(id)
                .map(|ids| ids.join(", "))
                .unwrap_or_default();
            content.push_str(&format!(
                "Plan task {id} · Stories [{stories}] · Criteria [{links}]\n\n"
            ));
        }
        content.push_str(&format!("### {}\n\n{}\n\n", task.title, task.description));
        for c in &task.criteria {
            content.push_str(&format!("- {}: {}\n", c.id, c.description));
        }
    }
    content.push_str("\n## Decisions\n\n");
    for decision in &b.decisions {
        content.push_str(&format!("- {decision}\n"));
    }
    if !b.assumptions.is_empty() {
        content.push_str("\n## Assumptions\n\n");
        for assumption in &b.assumptions {
            content.push_str(&format!(
                "- {} ({:?}): {} — {}\n",
                assumption.id, assumption.category, assumption.text, assumption.reason
            ));
        }
    }
    // Validate authored prose before adding opaque source paths.
    crate::agent_output_language::validate_english_prose("feature plan", &content)
        .map_err(invalid)?;
    if let Some(input) = b
        .technical_direction
        .as_ref()
        .and_then(|d| d.developer_input.as_ref())
    {
        content.push_str("\n## Developer input on technical direction\n\n");
        for line in input.lines() {
            content.push_str(&format!("> {line}\n"));
        }
    }
    for item in &b.assumptions {
        if let Some(super::AssumptionReviewAction::Answer { text }) = &item.review {
            content.push_str(&format!("\nDeveloper answer to {}:\n", item.id));
            for line in text.lines() {
                content.push_str(&format!("> {line}\n"));
            }
        }
    }
    content.push_str("\n## Observed sources\n\n");
    for s in &b.sources {
        content.push_str(&format!(
            "- `{}` (`{}`)\n",
            s.relative_path.as_str(),
            s.content_sha256.as_str()
        ));
    }
    let path = format!(
        "knowledge/obsidian/product/features/{}/revision-{}.md",
        feature.id, feature.revision
    );
    db.execute("INSERT OR IGNORE INTO forge_publications(feature_id,revision,relative_path,content,state) VALUES(?1,?2,?3,?4,'pending')",params![feature.id,feature.revision,path,content])?;
    Ok(())
}
impl FeatureForgeService {
    /// Retry the same absent-or-identical publication after the developer resolves a conflict.
    pub fn retry_plan_publications(&self, project: &str) -> Result<(), Error> {
        self.persistence.connection()?.execute("UPDATE forge_publications SET state='pending' WHERE state='conflict' AND feature_id IN (SELECT id FROM forge_features WHERE project_id=?1)",[project])?;
        self.reconcile_plan_publications(project)?;
        let _ = self
            .persistence
            .reconcile_pending_feature_creations(project);
        Ok(())
    }
    pub fn reconcile_plan_publications(&self, project: &str) -> Result<(), Error> {
        let mut db = self.persistence.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Serialize against the host's main publisher and defer during active integration.
        let busy:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM project_pipeline_state WHERE project_id=?1 AND (active_pulsation_id IS NOT NULL OR base_state<>'ready'))",[project],|r|r.get(0))?;
        if busy {
            return Ok(());
        }
        let root: String = tx.query_row(
            "SELECT workspace_path FROM projects WHERE id=?1",
            [project],
            |r| r.get(0),
        )?;
        let pending=tx.prepare("SELECT p.feature_id,p.revision,p.relative_path,p.content FROM forge_publications p JOIN forge_features f ON f.id=p.feature_id WHERE f.project_id=?1 AND p.state='pending' ORDER BY p.feature_id,p.revision LIMIT 10")?.query_map([project],|r|Ok((r.get::<_,String>(0)?,r.get::<_,u64>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?)))?.collect::<Result<Vec<_>,_>>()?;
        let mut applied_any = false;
        for (feature, revision, path, content) in pending {
            use crate::mediated_writes::{Actor, Outcome, Publisher};
            let publisher = Publisher {
                db: &tx,
                project,
                actor: Actor::agent(
                    &format!("forge-{feature}-{revision}"),
                    "forge",
                    "Forge",
                    &revision.to_string(),
                ),
            };
            if self.persistence.host().paused(&publisher.actor.execution)
                || self.persistence.cleaning_project(project)
                || publisher.reserve(std::slice::from_ref(&path))? != Outcome::Applied
            {
                continue;
            }
            let result = publication::publish_mediated(
                Some(&publisher),
                std::path::Path::new(&root),
                &path,
                &ExpectedFileContent::Absent,
                &content,
            );
            if result.as_ref().is_err_and(crate::host::disk::full_failure) {
                self.persistence.pause_volume(
                    &tx,
                    std::path::Path::new(&root),
                    project,
                    &publisher.actor.execution,
                )?;
                break;
            }
            publisher.finish()?;
            match result {
                Ok(()) => {
                    tx.execute("UPDATE forge_publications SET state='applied',error=NULL WHERE feature_id=?1 AND revision=?2",params![feature,revision])?;
                    applied_any = true;
                }
                Err(error) => {
                    tx.execute("UPDATE forge_publications SET state='conflict',error=?3 WHERE feature_id=?1 AND revision=?2",params![feature,revision,error.to_string()])?;
                }
            }
        }
        tx.commit()?;
        if applied_any {
            self.persistence.notify_automation_wakeup();
        }
        Ok(())
    }
    pub fn publication_issues(&self, project: &str) -> Result<Vec<String>, Error> {
        Ok(self.persistence.connection()?.prepare("SELECT p.relative_path||': '||COALESCE(p.error,'Publication pending') FROM forge_publications p JOIN forge_features f ON f.id=p.feature_id WHERE f.project_id=?1 AND p.state<>'applied'")?.query_map([project],|r|r.get(0))?.collect::<Result<Vec<_>,_>>()?)
    }
}
