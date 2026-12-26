//! Core logic shared by `rigd` and the `rig` CLI: configuration, logging,
//! tokens and the client side of the protocol; projects, sync, jobs and
//! worktrees in later milestones.

pub mod audit;
pub mod auth;
pub mod backup;
pub mod client;
pub mod config;
pub mod diagnostics;
pub mod hub;
pub mod logging;
pub mod pairing;
pub mod projects;
pub mod service;
pub mod sync;
pub mod tls;
pub mod wire;
pub mod worktree;

pub use config::Config;
