//! Core logic shared by `rigd` and the `rig` CLI: configuration, logging,
//! tokens and the client side of the protocol; projects, sync, jobs and
//! worktrees in later milestones.

pub mod auth;
pub mod client;
pub mod config;
pub mod logging;
pub mod projects;
pub mod worktree;

pub use config::Config;
