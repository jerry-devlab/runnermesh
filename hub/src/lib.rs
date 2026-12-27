//! Pure headless observation Hub for RunnerMesh (v0.4-A).
//!
//! Architecture & security boundaries (ADR 0008):
//! - Standalone HTTP JSON service + SQLite storage; zero HTML/Web Console/GUI/Windows deps.
//! - Explicit local admin provisioning of single-node one-time expiring bootstrap tokens.
//! - Strict separation of `node-write` (bound to one `node_id`) and `viewer-read` scopes.
//! - Hub stores ONLY SHA-256 verification hashes of credentials; raw tokens never hit DB or logs.
//! - Hub receipt clock exclusively drives `Online`/`Stale`/`Offline` presence and fleet capacity.
//! - Strictly observation-only in v0.4-A (zero remote mode/command/drain/upgrade endpoints).

pub mod api;
pub mod coordinator;
pub mod db;
pub mod webhook;

pub const HUB_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const HUB_COMMIT: &str = env!("RUNNERMESH_HUB_BUILD_COMMIT");
pub const HUB_CHANNEL: &str = env!("RUNNERMESH_HUB_BUILD_CHANNEL");
pub const HUB_TARGET: &str = env!("RUNNERMESH_HUB_BUILD_TARGET");
