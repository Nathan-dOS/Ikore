//! Host-side Sky interface module inside `ikore-core` (`3-Q1` decision).
//!
//! Contains only the public contract surface for components that write to
//! `ikore.db` (`sky_events`, `domain_trigger_outbox`, batched audit writer),
//! live in `AppCore` (per-`ExecutionId` token/budget/proposal/replay registry),
//! or launch `ikore-mcp` under `ProcessTreeJob`.
//!
//! Layer 3 defined interface-only modules (`audit`, `events`, `mcp_bridge`,
//! `runtime`) with `todo!("sky:<slice>")` bodies. In Layer `4.0`, only the
//! provisional `skeleton` module holds an active IPC listener gated behind
//! `IKORE_SKY_SKELETON=1`; every `4a`–`4i` body stays untouched until its slice.

pub mod audit;
pub mod events;
pub mod mcp_bridge;
pub mod runtime;
/// Provisional Layer `4.0` single-connection IPC listener gated behind
/// `IKORE_SKY_SKELETON=1`. Replaced and deleted by slice `4e`.
pub mod skeleton;
