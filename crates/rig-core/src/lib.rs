//! Core logic shared by `rigd` and the `rig` CLI: configuration and logging
//! today; projects, sync, jobs and worktrees in later milestones.

pub mod config;
pub mod logging;

pub use config::Config;
