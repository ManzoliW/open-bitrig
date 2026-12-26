//! Threads that several members share with one coding agent (decision 025).
//!
//! This crate knows nothing of sockets. The host makes one [`Chat`], gives it
//! a [`Host`] for what only it can know, and one [`Connection`] for every
//! client. See the crate's README for how `rigd` plugs it in.

mod chat;
mod credentials;
mod process;
pub mod provider;
mod redact;
mod store;
mod turn;

pub use chat::{Chat, Connection};
pub use credentials::{CredentialHomes, Credentials, ENV_DENYLIST, Home, LoginCommand, Programs};
pub use provider::{Ask, Tools};
pub use store::{Store, StoreError};

use std::path::PathBuf;

use futures_util::future::BoxFuture;
use rig_proto::chat::{ChatMember, ChatThread};
use rig_proto::rpc::RpcError;

/// What a member wants to do with the threads of a project.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// See its threads and follow them.
    Read,
    /// Make threads, send, stop and answer approval requests. On the hub that
    /// amounts to running commands as `rigd`'s user.
    Write,
}

/// A thread's own checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    pub branch: String,
}

/// A turn, for the host.
#[derive(Debug, Clone)]
pub struct TurnInfo {
    pub id: String,
    pub thread: ChatThread,
    /// Whose message it answers.
    pub author: ChatMember,
}

/// What the host decides and does for the chat.
pub trait Host: Send + Sync + 'static {
    /// Asked on every call, and again before each batch of events goes out,
    /// so taking access away works at once. Must not block for long.
    fn allows(&self, member: &ChatMember, project: &str, access: Access) -> bool;

    /// Makes the worktree of a new thread, on a branch of its own. Only
    /// called when `member` may write to `project`. The error is shown.
    fn create_worktree<'a>(
        &'a self,
        member: &'a ChatMember,
        project: &'a str,
    ) -> BoxFuture<'a, Result<Worktree, RpcError>>;

    /// Tools the agent gets for this turn, besides its own. They act for the
    /// turn's author, and must stop working at [`Host::turn_ended`].
    fn tools(&self, _turn: &TurnInfo) -> Option<Tools> {
        None
    }

    /// Called once for each turn that `tools` was asked for, however it
    /// ended.
    fn turn_ended(&self, _turn: &str) {}
}
