//! Harness support shared by the 0B measurements: a synthetic foreground event probe and the
//! launcher of `cli_fixture --mode f28-load` workers.

use std::hint::black_box;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use super::win;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Path of a sibling binary (`cli_fixture`, `ikore-mcp`) next to the running executable.
///
/// # Errors
/// Text error when the binary is not next to the running one.
pub fn sibling_binary(name: &str) -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let directory = exe.parent().ok_or("executable has no parent directory")?;
    let candidate = directory.join(format!("{name}.exe"));
    candidate
        .exists()
        .then_some(candidate.clone())
        .ok_or_else(|| format!("missing {}; build it first", candidate.display()))
}

/// Starts one synthetic worker (`cli_fixture --mode f28-load`): it touches `rss_mb` MiB and
/// burns CPU for `duty_pct` percent of every 100 ms slice. It never reads stdin and never
/// calls a provider.
///
/// # Errors
/// Text error when the process cannot start.
pub fn spawn_load(fixture: &Path, rss_mb: u64, duty_pct: u64) -> Result<Child, String> {
    Command::new(fixture)
        .args([
            "--mode",
            "f28-load",
            "--rss-mb",
            &rss_mb.to_string(),
            "--duty-pct",
            &duty_pct.to_string(),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|error| format!("cannot start {}: {error}", fixture.display()))
}

/// Polls until the child has touched about `rss_mb` MiB (setup, not a measurement).
///
/// # Errors
/// Text error on timeout.
pub fn wait_ready(child: &Child, rss_mb: u64, timeout: Duration) -> Result<(), String> {
    let wanted = (rss_mb as usize * 1024 * 1024) * 9 / 10;
    let deadline = Instant::now() + timeout;
    loop {
        let memory = win::memory_of_handle(child.as_raw_handle());
        if memory.is_ok_and(|m| m.private_bytes >= wanted && m.working_set > 0) {
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err("a load worker did not become ready in time".to_owned());
        }
        thread::sleep(Duration::from_millis(5));
    }
}

/// Kills and reaps every child.
pub fn stop_all(children: &mut Vec<Child>) {
    for child in children.iter_mut() {
        let _ = child.kill();
    }
    for child in children.iter_mut() {
        let _ = child.wait();
    }
    children.clear();
}

/// A fixed amount of arithmetic; the probe times how long it takes under contention.
fn work_unit(iterations: u64) -> u64 {
    let mut value = 0x1234_5678_9ABC_DEF0_u64;
    for step in 0..iterations {
        value = value.rotate_left(5) ^ black_box(step).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
    black_box(value)
}

/// Iterations of [`work_unit`] that take about `target_ms` on an idle machine.
#[must_use]
pub fn calibrate_work(target_ms: f64) -> u64 {
    let mut iterations = 100_000_u64;
    for _ in 0..6 {
        let started = Instant::now();
        black_box(work_unit(iterations));
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        if ms <= 0.0 {
            iterations *= 10;
            continue;
        }
        iterations = ((iterations as f64) * target_ms / ms).max(1_000.0) as u64;
    }
    iterations
}

/// Samples of the synthetic UI event (a fixed work unit and the lateness of its wake-up).
#[derive(Debug, Default)]
pub struct ProbeSamples {
    pub event_ms: Vec<f64>,
    pub lateness_ms: Vec<f64>,
}

/// Runs the synthetic foreground event on the calling thread (normal priority): every
/// `period` it executes one work unit, records its wall time and how late the thread woke up.
#[must_use]
pub fn run_probe(duration: Duration, period: Duration, iterations: u64) -> ProbeSamples {
    let mut samples = ProbeSamples::default();
    let end = Instant::now() + duration;
    let mut tick = Instant::now();
    while Instant::now() < end {
        let started = Instant::now();
        black_box(work_unit(iterations));
        samples
            .event_ms
            .push(started.elapsed().as_secs_f64() * 1000.0);
        tick += period;
        let now = Instant::now();
        if tick > now {
            thread::sleep(tick - now);
        }
        samples
            .lateness_ms
            .push(Instant::now().saturating_duration_since(tick).as_secs_f64() * 1000.0);
    }
    samples
}

#[cfg(test)]
mod f28_bench_probe_tests {
    use super::*;

    #[test]
    fn f28_bench_probe_records_one_sample_pair_per_tick() {
        let iterations = calibrate_work(1.0);
        assert!(iterations >= 1_000);
        let samples = run_probe(
            Duration::from_millis(120),
            Duration::from_millis(20),
            iterations,
        );
        assert!(!samples.event_ms.is_empty());
        assert_eq!(samples.event_ms.len(), samples.lateness_ms.len());
        assert!(samples.event_ms.iter().all(|ms| *ms > 0.0));
    }

    #[test]
    fn f28_bench_probe_a_missing_sibling_binary_is_a_clear_error() {
        assert!(sibling_binary("definitely-not-a-binary").is_err());
    }
}
