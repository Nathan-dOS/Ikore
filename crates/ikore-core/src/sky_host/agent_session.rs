//! Feature context and free package shared by both pipeline engines (SS-R17).

use super::app::{initial_package_prompt, sky_app};
use crate::persistence_service::PersistenceService;
use ikore_contracts::custom_pipeline::{AgentSkyGrantV1, AgentSkyRole};
use ikore_contracts::stages::PulsationStage;
use ikore_sky::tools::ExecutionId;
use std::path::Path;

pub(crate) fn custom_step_key(run_id: &str, index: u32) -> ExecutionId {
    ExecutionId(format!("pipeline:{run_id}:{index}"))
}

pub(crate) fn stage_unit_key(stage_execution: &str, unit: &str) -> ExecutionId {
    ExecutionId(format!("pulsation:{stage_execution}:{unit}"))
}

pub(crate) fn pulsation_grant(stage: PulsationStage) -> AgentSkyGrantV1 {
    let role = match stage {
        PulsationStage::Intake => AgentSkyRole::Intake,
        PulsationStage::Specification => AgentSkyRole::Specification,
        PulsationStage::Contract => AgentSkyRole::Contract,
        PulsationStage::Code => AgentSkyRole::Code,
        PulsationStage::Test => AgentSkyRole::Test,
        PulsationStage::Integrator => AgentSkyRole::Integrator,
    };
    AgentSkyGrantV1::template(role)
}

impl PersistenceService {
    pub(crate) fn prepare_pipeline_feature_prompt(
        &self,
        project: &str,
        root: &Path,
        execution: &ExecutionId,
        grant: &AgentSkyGrantV1,
        pulse: Option<&str>,
    ) -> Option<String> {
        let prepare = || {
            let feature = self
                .active_sky_feature(project, pulse)
                .map_err(|error| error.to_string())?;
            let Some(feature) = feature else {
                return Ok(None);
            };
            let app = sky_app(self.database_path());
            let step = app
                .prepare_pipeline_context(project, root, execution, grant, Some(&feature))
                .map_err(|error| error.error.message)?;
            let package = app
                .initial_feature_package(&step)
                .map_err(|error| error.error.message)?;
            Ok::<_, String>(package.as_ref().map(initial_package_prompt))
        };
        prepare().unwrap_or_else(|error| {
            eprintln!("Sky initial feature package is unavailable: {error}");
            None
        })
    }
}
