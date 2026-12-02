//! Host-side Sky interface module inside `ikore-core` (`3-Q1` decision).
//!
//! Contains only the public contract surface for components that write to
//! `ikore.db` (`sky_events`, `domain_trigger_outbox`, batched audit writer),
//! live in `AppCore` (per-`ExecutionId` token/budget/proposal/replay registry),
//! or launch `ikore-mcp` under `ProcessTreeJob`.
//!
//! Layer 3 rule: every body is `todo!("sky:<slice>")`, nothing in production
//! calls this module, and nothing is registered in `AppCore`. Layer 4 fills
//! the implementations without altering `ikore-sky`'s leaf boundary.

pub mod audit;
pub mod events;
pub mod mcp_bridge;
pub mod runtime;
