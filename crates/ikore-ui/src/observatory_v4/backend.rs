//! What the Observatory asks of the core, away from the thread that draws. Tests answer in its
//! place, without a database, Git or an agent.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use ikore_contracts::architecture::ChargeEstimateV1;
use ikore_core::AppCore;
use ikore_core::orchestration::brownfield::BrownfieldConsentState;
use ikore_core::persistence_service::{
    ChargeStartOutcome, ChartStart, LogsQuery, OnboardingChoice, PersistenceServiceError,
    ProjectChargeView, SkyReader,
};
use ikore_core::sky_survey::{CodeExcerpt, NoteRecord, SkyStanding, SkySurvey};
use ikore_core::sky_ui::SkyUiError;

pub(crate) type Reply<T> = Pin<Box<dyn Future<Output = Result<T, String>> + Send + 'static>>;

/// What the developer does with a charge that is under way (`N263`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ChargeAct {
    Confirm,
    Pause,
    Resume,
    Stop,
    Limits {
        may_exceed_quota: bool,
        token_ceiling: Option<u64>,
    },
}

/// How a project with code stands before its Sky (`N260`): whether it may be read, what a charge
/// would read, and the last one.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ChargeReading {
    /// Whether the developer said that the project may be read.
    pub(crate) consent: BrownfieldConsentState,
    pub(crate) count: Option<ChargeEstimateV1>,
    pub(crate) charge: Option<ProjectChargeView>,
}

pub(crate) trait ObservatoryBackend: Send + Sync {
    fn survey(&self, project: String, branch: Option<String>) -> Reply<SkySurvey>;
    /// How charted a project is and how many notes its other branches changed.
    fn standing(
        &self,
        project: String,
        branches: Vec<String>,
        known: Option<SkyStanding>,
    ) -> Reply<SkyStanding>;
    /// What the agents read since a moment (RFC 3339).
    fn reading(&self, project: String, since: String) -> Reply<Vec<SkyReader>>;
    fn record(&self, project: String, note: String, branch: Option<String>) -> Reply<NoteRecord>;
    fn code(
        &self,
        project: String,
        path: String,
        line: Option<u32>,
        near: Option<String>,
    ) -> Reply<Option<CodeExcerpt>>;
    fn charge(&self, project: String) -> Reply<ChargeReading>;
    fn start_charge(&self, project: String, accept_branch: bool) -> Reply<ChargeStartOutcome>;
    fn choose(
        &self,
        project: String,
        choice: OnboardingChoice,
        accept_branch: bool,
    ) -> Reply<Option<ChargeStartOutcome>>;
    fn act_on_charge(&self, charge: String, act: ChargeAct) -> Reply<()>;
    /// One batch of the Sky chart, on request (`N225`).
    fn chart(&self, project: String) -> Reply<ChartStart>;
    /// The Stars that went stale or were set aside, again (`N222`). The execution that started,
    /// if one could.
    fn repair(&self, project: String, branch: String) -> Reply<Option<String>>;
}

/// Runs of the agents read at most.
const MOST_RUNS: usize = 400;

pub(crate) struct CoreObservatoryBackend {
    core: Arc<AppCore>,
}

impl CoreObservatoryBackend {
    pub(crate) fn new(core: Arc<AppCore>) -> Self {
        Self { core }
    }

    fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&AppCore) -> Result<T, String> + Send + 'static,
    ) -> Reply<T> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || work(&core))
                .await
                .map_err(|error| format!("The reading was interrupted: {error}"))?
        })
    }
}

fn plain(error: PersistenceServiceError) -> String {
    error.to_string()
}

fn sky(error: SkyUiError) -> String {
    error.message
}

impl ObservatoryBackend for CoreObservatoryBackend {
    fn survey(&self, project: String, branch: Option<String>) -> Reply<SkySurvey> {
        self.run(move |core| core.sky_survey(&project, branch.as_deref()).map_err(sky))
    }

    fn standing(
        &self,
        project: String,
        branches: Vec<String>,
        known: Option<SkyStanding>,
    ) -> Reply<SkyStanding> {
        self.run(move |core| {
            core.sky_standing(&project, &branches, known.as_ref())
                .map_err(sky)
        })
    }

    fn reading(&self, project: String, since: String) -> Reply<Vec<SkyReader>> {
        self.run(move |core| {
            let query = LogsQuery {
                since,
                most_runs: MOST_RUNS,
            };
            core.persistence()
                .sky_reading(&project, &query)
                .map_err(plain)
        })
    }

    fn record(&self, project: String, note: String, branch: Option<String>) -> Reply<NoteRecord> {
        self.run(move |core| {
            core.sky_note_record(&project, &note, branch.as_deref())
                .map_err(sky)
        })
    }

    fn code(
        &self,
        project: String,
        path: String,
        line: Option<u32>,
        near: Option<String>,
    ) -> Reply<Option<CodeExcerpt>> {
        self.run(move |core| {
            core.sky_code(&project, &path, line, near.as_deref())
                .map_err(sky)
        })
    }

    fn charge(&self, project: String) -> Reply<ChargeReading> {
        self.run(move |core| {
            let service = core.persistence();
            let charge = service.project_charge(&project).map_err(plain)?;
            let live = charge
                .as_ref()
                .is_some_and(|charge| super::charge::is_live(charge.state));
            Ok(ChargeReading {
                // What a charge under way counted is its own; counting again reads every file.
                count: if live {
                    None
                } else {
                    service.count_project_charge(&project).map_err(plain)?
                },
                consent: core
                    .get_brownfield_onboarding(&project)
                    .map_err(|error| error.message)?
                    .consent,
                charge,
            })
        })
    }

    fn start_charge(&self, project: String, accept_branch: bool) -> Reply<ChargeStartOutcome> {
        self.run(move |core| {
            core.persistence()
                .load_the_rest(&project, accept_branch)
                .map_err(plain)
        })
    }

    fn choose(
        &self,
        project: String,
        choice: OnboardingChoice,
        accept_branch: bool,
    ) -> Reply<Option<ChargeStartOutcome>> {
        self.run(move |core| {
            core.persistence()
                .set_brownfield_onboarding_choice(&project, choice, accept_branch)
                .map_err(plain)
        })
    }

    fn act_on_charge(&self, charge: String, act: ChargeAct) -> Reply<()> {
        self.run(move |core| {
            let service = core.persistence();
            match act {
                ChargeAct::Confirm => service.confirm_project_charge(&charge),
                ChargeAct::Pause => service.pause_project_charge(&charge),
                ChargeAct::Resume => service.resume_project_charge(&charge),
                ChargeAct::Stop => service.stop_project_charge(&charge),
                ChargeAct::Limits {
                    may_exceed_quota,
                    token_ceiling,
                } => service.set_project_charge_limits(&charge, may_exceed_quota, token_ceiling),
            }
            .map_err(plain)
        })
    }

    fn chart(&self, project: String) -> Reply<ChartStart> {
        self.run(move |core| {
            core.persistence()
                .request_sky_chart(&project)
                .map_err(plain)
        })
    }

    fn repair(&self, project: String, branch: String) -> Reply<Option<String>> {
        self.run(move |core| {
            core.persistence()
                .request_star_repair(&project, &branch)
                .map_err(plain)
        })
    }
}
