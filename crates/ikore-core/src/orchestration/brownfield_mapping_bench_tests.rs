//! Opt-in measurement of the brownfield map over a real repository copy. It reports the time
//! per batch, the files mapped and how long another writer waits for the database, which is
//! what the app feels while the map runs.
//!
//! `IKORE_BENCH_CORPUS=<folder> [IKORE_BENCH_MINUTES=15] cargo nextest run --release
//! --workspace --run-ignored only -E 'test(map_a_real_repository)' --no-capture`

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use tokio_util::sync::CancellationToken;

use super::*;
use crate::persistence_service::CreateProjectRequest;

fn pending(service: &PersistenceService, project: &str) -> (i64, i64) {
    let db = service.connection().unwrap();
    let pending = db
        .query_row(
            "SELECT COUNT(*) FROM brownfield_refresh_queue WHERE project_id=?1 AND state='pending'",
            [project],
            |row| row.get(0),
        )
        .unwrap();
    let mapped = db
        .query_row(
            "SELECT COUNT(*) FROM brownfield_source_cache WHERE project_id=?1",
            [project],
            |row| row.get(0),
        )
        .unwrap();
    (pending, mapped)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "opt-in measurement: set IKORE_BENCH_CORPUS"]
async fn map_a_real_repository_and_report_the_time() {
    let Ok(corpus) = std::env::var("IKORE_BENCH_CORPUS") else {
        return;
    };
    let minutes: u64 = std::env::var("IKORE_BENCH_MINUTES")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(15);
    let data = tempfile::tempdir().unwrap();
    let service = PersistenceService::initialize(data.path()).unwrap();
    let project = service
        .create_project(CreateProjectRequest {
            workspace_path: corpus,
            name: Some("Brownfield bench".into()),
        })
        .unwrap()
        .project
        .id;
    service
        .set_brownfield_onboarding_consent(&project, true)
        .unwrap();
    service.enqueue_brownfield_mapping(&project).unwrap();

    // Another writer of the same database, like any action of the app.
    let stop = Arc::new(AtomicBool::new(false));
    let worst_ms = Arc::new(AtomicU64::new(0));
    let failures = Arc::new(AtomicU64::new(0));
    let probe = {
        let (stop, worst, failures) = (stop.clone(), worst_ms.clone(), failures.clone());
        let service = service.clone();
        std::thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                let waited = Instant::now();
                let written = service.connection().map(|db| {
                    db.execute(
                        "INSERT INTO runtime_settings(key,value,updated_at) VALUES('bench.probe','1','now') ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                        [],
                    )
                });
                if !matches!(written, Ok(Ok(_))) {
                    failures.fetch_add(1, Ordering::SeqCst);
                }
                worst.fetch_max(
                    u64::try_from(waited.elapsed().as_millis()).unwrap_or(u64::MAX),
                    Ordering::SeqCst,
                );
                std::thread::sleep(Duration::from_millis(200));
            }
        })
    };

    let started = Instant::now();
    let mut batches = 0_u32;
    let mut last_report = Instant::now();
    let mut error = None;
    while started.elapsed() < Duration::from_secs(minutes * 60) {
        match service
            .process_brownfield_mapping(&CancellationToken::new())
            .await
        {
            Ok(true) => batches += 1,
            Ok(false) => break,
            Err(failed) => {
                error = Some(failed.to_string());
                break;
            }
        }
        if last_report.elapsed() >= Duration::from_secs(20) || batches == 1 {
            last_report = Instant::now();
            let (queued, mapped) = pending(&service, &project);
            println!(
                "BENCH batch={batches} elapsed_s={:.1} mapped={mapped} queued={queued} worst_writer_wait_ms={}",
                started.elapsed().as_secs_f64(),
                worst_ms.load(Ordering::SeqCst)
            );
        }
    }
    stop.store(true, Ordering::SeqCst);
    probe.join().unwrap();
    let (queued, mapped) = pending(&service, &project);
    println!(
        "BENCH end batches={batches} elapsed_s={:.1} mapped={mapped} queued={queued} worst_writer_wait_ms={} writer_failures={} error={error:?}",
        started.elapsed().as_secs_f64(),
        worst_ms.load(Ordering::SeqCst),
        failures.load(Ordering::SeqCst)
    );
}
