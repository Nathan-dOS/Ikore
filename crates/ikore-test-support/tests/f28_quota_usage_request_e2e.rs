//! Feature 28 4F: the usage request of Claude Code from end to end, with the fixture CLI in place
//! of the real one (no account, no network). The process answers, the meter reads it, and the
//! queue of the host decides with it before the first run of the day (`I26`, `N106`).

#![allow(
    clippy::unwrap_used,
    reason = "Test-only harnesses fail immediately when fixture setup is invalid"
)]

use std::sync::Arc;

use chrono::Utc;
use ikore_core::host::admission::{
    AdmissionDecision, AdmissionPriority, AdmissionWarning, WaitReason,
};
use ikore_core::host::quota_runtime::Adr028QuotaUsageProvider;
use ikore_core::persistence_service::{CreateProjectRequest, PersistenceService};
use ikore_core::quota::{QuotaMeter, QuotaOverview, QuotaSource, QuotaState, UnavailableReason};
use ikore_core::terminals::{
    CliAvailability, CliAvailabilityState, CliBackend, CliCapabilities, CliOutputFormat,
};

struct Fixture {
    data: tempfile::TempDir,
    binaries: tempfile::TempDir,
    service: PersistenceService,
    meter: Arc<QuotaMeter>,
    project: String,
}

/// The fixture as `claude`, answering with `usage` when there is one, in `state`.
fn fixture(state: &str, usage: Option<serde_json::Value>) -> Fixture {
    let binaries = tempfile::tempdir().unwrap();
    let name = format!("claude{}", std::env::consts::EXE_SUFFIX);
    std::fs::copy(
        env!("CARGO_BIN_EXE_cli_fixture"),
        binaries.path().join(name),
    )
    .unwrap();
    std::fs::write(binaries.path().join("claude.fixture-state"), state).unwrap();
    if let Some(usage) = usage {
        std::fs::write(
            binaries.path().join("claude.fixture-usage.json"),
            usage.to_string(),
        )
        .unwrap();
    }
    let data = tempfile::tempdir().unwrap();
    let service = PersistenceService::initialize(data.path()).unwrap();
    let repository = data.path().join("repo");
    std::fs::create_dir_all(&repository).unwrap();
    let project = service
        .create_project(CreateProjectRequest {
            workspace_path: repository.to_string_lossy().into_owned(),
            name: Some("Quota".into()),
        })
        .unwrap()
        .project
        .id;
    let meter = Arc::new(QuotaMeter::new(service.database_path()));
    meter.set_foreground(true);
    // This build has the sign-in readers. After a request that fails, they would read the account
    // of whoever runs the test, over the network.
    meter
        .set_endpoint_switch(CliBackend::Claude, false)
        .unwrap();
    service.set_quota_usage_provider(Some(Arc::new(Adr028QuotaUsageProvider::new(meter.clone()))));
    Fixture {
        data,
        binaries,
        service,
        meter,
        project,
    }
}

impl Fixture {
    /// Only Claude is there, so no other CLI of this machine is looked at.
    async fn read(&self) -> QuotaOverview {
        let name = format!("claude{}", std::env::consts::EXE_SUFFIX);
        let claude = CliAvailability {
            backend: CliBackend::Claude,
            state: CliAvailabilityState::Available,
            executable_path: Some(self.binaries.path().join(name)),
            version: Some("2.1.353".into()),
            diagnostic: None,
            install_url: "",
            install_command: "",
            capabilities: CliCapabilities {
                output_format: CliOutputFormat::JsonLines,
                structured_output: true,
                native_resume: true,
                thinking_levels: Vec::new(),
                auth_probe: true,
                read_only: true,
                model_catalog: false,
                action_frames: true,
                reasoning_blocks: false,
            },
            quota: Vec::new(),
        };
        self.meter.refresh(&[claude], Utc::now(), false).await
    }

    fn admission(&self, priority: AdmissionPriority) -> AdmissionDecision {
        self.service
            .evaluate_execution_admission(
                &self.project,
                "execution",
                priority,
                Some(CliBackend::Claude),
            )
            .unwrap()
    }
}

fn usage(five_hour: f64, opus: f64) -> serde_json::Value {
    serde_json::json!({
        "subscription_type": "max",
        "rate_limits_available": true,
        "rate_limits": {
            "five_hour": {"utilization": five_hour, "resets_at": "2099-12-31T23:59:59Z"},
            "seven_day": {"utilization": 20, "resets_at": "2099-12-31T23:59:59Z"},
            "seven_day_opus": {"utilization": opus, "resets_at": "2099-12-31T23:59:59Z"},
            "seven_day_sonnet": null,
            "model_scoped": []
        }
    })
}

#[tokio::test]
async fn an_account_near_its_limit_holds_the_background_before_the_first_run_of_the_day() {
    let fixture = fixture("", Some(usage(95.0, 10.0)));
    // Nothing is known yet, and an unknown quota never blocks.
    assert!(
        fixture
            .admission(AdmissionPriority::Background)
            .is_admitted()
    );
    let overview = fixture.read().await;
    let claude = overview.backend(CliBackend::Claude).unwrap();
    assert_eq!(claude.state, QuotaState::Fresh);
    assert_eq!(
        claude.snapshot.as_ref().unwrap().source,
        QuotaSource::ClaudeUsageRequest
    );

    assert_eq!(
        fixture.admission(AdmissionPriority::Background),
        AdmissionDecision::Wait {
            reason: WaitReason::QuotaLimit {
                account: "Primary".into(),
                used_percent: 95,
            }
        }
    );
    let AdmissionDecision::Admit { warnings } = fixture.admission(AdmissionPriority::Developer)
    else {
        panic!("what the developer starts is only warned about");
    };
    assert!(warnings.iter().any(|warning| matches!(
        warning,
        AdmissionWarning::QuotaLimitApproaching {
            used_percent: 95,
            ..
        }
    )));
    let warned = fixture.meter.preflight(CliBackend::Claude, None).unwrap();
    assert!(
        warned.message().contains("5h window has 5% left"),
        "{}",
        warned.message()
    );
    drop(fixture.data);
}

#[tokio::test]
async fn a_model_at_its_limit_holds_no_run_and_raises_no_warning() {
    let fixture = fixture("", Some(usage(40.0, 100.0)));
    let overview = fixture.read().await;
    let claude = overview.backend(CliBackend::Claude).unwrap();
    assert!(claude.model_limits[0].is_exhausted());
    let decision = fixture.admission(AdmissionPriority::Background);
    assert_eq!(decision, AdmissionDecision::Admit { warnings: vec![] });
    assert!(fixture.meter.preflight(CliBackend::Claude, None).is_none());
}

#[tokio::test]
async fn a_cli_that_fails_the_request_says_nothing_and_the_run_events_take_over() {
    for state in ["usage_error", "usage_cut", "usage_old"] {
        let fixture = fixture(state, None);
        let overview = fixture.read().await;
        let claude = overview.backend(CliBackend::Claude).unwrap();
        // The old CLI may be gone before the request reaches it, or after.
        assert!(
            matches!(
                claude.state,
                QuotaState::Unavailable(
                    UnavailableReason::UnexpectedResponse | UnavailableReason::SourceFailed
                )
            ),
            "{state}: {:?}",
            claude.state
        );
        assert!(claude.snapshot.is_none(), "{state}: never a guessed number");
        assert!(
            fixture
                .admission(AdmissionPriority::Background)
                .is_admitted()
        );
        let reset = Utc::now().timestamp() + 3_600;
        let event = format!(
            r#"{{"type":"rate_limit_event","rate_limit_info":{{"unifiedWindows":{{"five_hour":{{"utilization":0.4,"resetsAt":{reset}}}}}}}}}"#
        );
        assert!(fixture.meter.observe_claude_frame(event.as_bytes()));
        let overview = fixture.meter.overview();
        let claude = overview.backend(CliBackend::Claude).unwrap();
        assert_eq!(
            claude.tightest(Utc::now()).unwrap().left_percent(),
            60.0,
            "{state}"
        );
    }
}

/// Claude Code renews its own sign-in when it needs to, and keeps the new one in a file. Ended in
/// between, it would be left with one that no longer works, and the developer signed out.
#[test]
fn a_cli_that_renews_its_sign_in_is_never_ended_in_the_middle() {
    let there = |fixture: &Fixture, name: &str| fixture.binaries.path().join(name).exists();
    let kept = |fixture: &Fixture| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !there(fixture, "claude.fixture-sign-in") && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        there(fixture, "claude.fixture-sign-in")
    };
    let runtime = || tokio::runtime::Runtime::new().unwrap();

    // It answered, and still has something to write.
    let answered = fixture("usage_renewing", Some(usage(40.0, 10.0)));
    let app = runtime();
    let overview = app.block_on(answered.read());
    let claude = overview.backend(CliBackend::Claude).unwrap();
    assert_eq!(claude.state, QuotaState::Fresh);
    assert!(kept(&answered), "ended right after its answer");
    drop(app);

    // The app closes once the CLI was asked, before the answer comes.
    let closing = fixture("usage_renewing_first", None);
    let app = runtime();
    app.block_on(async {
        let asked = async {
            while !there(&closing, "claude.fixture-asked") {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        };
        tokio::select! {
            _ = closing.read() => panic!("the fixture answered, or was never asked"),
            () = asked => {}
        }
    });
    app.shutdown_background();
    assert!(kept(&closing), "ended because the app closed");
}
