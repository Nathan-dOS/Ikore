#[allow(
    clippy::unwrap_used,
    reason = "Integration fixtures fail immediately when isolated setup is invalid"
)]
mod canvas;
#[allow(
    clippy::unwrap_used,
    reason = "Isolated integration fixtures fail immediately"
)]
mod canvas_semantics;
mod orchestration_baseline;
mod workspace_flow;
