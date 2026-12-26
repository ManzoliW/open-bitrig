//! What runs a turn: Codex, Claude Code, or a script in tests.

mod claude;
mod codex;
pub mod fake;

pub use claude::ClaudeCode;
pub use codex::Codex;

use std::path::{Path, PathBuf};

use futures_util::future::BoxFuture;
use rig_proto::chat::{ChatToolStatus, ChatTurnError};
use serde_json::Value;
use tokio::sync::{mpsc, oneshot, watch};

use crate::credentials::Home;

/// Runs turns. It holds no state between them: the conversation is found
/// again through [`Turn::session`], so a restart of the hub loses nothing.
pub trait Provider: Send + Sync + 'static {
    /// Runs one turn to its end. When [`TurnIo::stop`] turns true it should
    /// interrupt the agent and return [`End::Stopped`]; if it takes too long,
    /// the future is dropped, which must end the agent's processes.
    fn run(&self, turn: Turn, io: TurnIo) -> BoxFuture<'static, End>;
}

/// One message for the agent, and where it works.
#[derive(Debug, Clone)]
pub struct Turn {
    /// The thread's worktree.
    pub cwd: PathBuf,
    /// The message, with its author's name in front.
    pub prompt: String,
    pub model: Option<String>,
    /// From an earlier [`Update::Session`]; `None` starts a conversation.
    pub session: Option<String>,
    /// The login of the thread's owner.
    pub home: Home,
    pub tools: Option<Tools>,
}

/// An MCP server for the agent, on its stdio. It is called `rig`, and the
/// agent may use it without asking: the server asks when it has to.
#[derive(Clone)]
pub struct Tools {
    pub program: PathBuf,
    pub args: Vec<String>,
    /// Reaches the server through the agent's environment, never through a
    /// command line, which other users of the machine can read.
    pub env: Vec<(String, String)>,
    /// Values of `env` that must not show up in a thread.
    pub secrets: Vec<String>,
}

impl std::fmt::Debug for Tools {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tools")
            .field("program", &self.program)
            .field("args", &self.args)
            .finish_non_exhaustive()
    }
}

impl Turn {
    /// The agent's command: the owner's login, and what the tools need.
    fn command(&self, program: &Path) -> tokio::process::Command {
        let mut cmd = self.home.command(program);
        if let Some(tools) = &self.tools {
            cmd.envs(tools.env.iter().map(|(name, value)| (name, value)));
        }
        cmd
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Completed,
    Stopped,
    Failed(ChatTurnError),
}

/// News of a turn. Ids are the provider's own and need only be unique
/// within the turn.
#[derive(Debug)]
pub enum Update {
    /// The conversation's id, to continue it in the next turn.
    Session(String),
    /// More text of a message.
    Text {
        id: String,
        text: String,
    },
    /// A complete message, which replaces its [`Update::Text`]s.
    Message {
        id: String,
        text: String,
    },
    Tool(ToolUpdate),
    /// A question for the members. The answer comes through `answer`; it is
    /// dropped without one when the turn ends first.
    Ask {
        id: String,
        ask: Ask,
        answer: oneshot::Sender<bool>,
    },
    /// The agent no longer waits for an answer to this question.
    Withdrawn {
        id: String,
    },
}

/// The whole state of one tool use; a later one replaces it.
#[derive(Debug, Clone)]
pub struct ToolUpdate {
    pub id: String,
    pub name: String,
    pub title: String,
    pub status: ChatToolStatus,
    pub output: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Ask {
    pub title: String,
    /// Everything that would be done: members decide by this.
    pub detail: String,
    pub reason: Option<String>,
}

/// A provider's line to the thread.
pub struct TurnIo {
    pub updates: mpsc::Sender<Update>,
    pub stop: watch::Receiver<bool>,
}

impl TurnIo {
    pub async fn send(&self, update: Update) {
        // The other side is only gone when the turn is being dropped.
        let _ = self.updates.send(update).await;
    }

    pub async fn ask(&self, id: String, ask: Ask) -> oneshot::Receiver<bool> {
        let (answer, receiver) = oneshot::channel();
        self.send(Update::Ask { id, ask, answer }).await;
        receiver
    }

    /// Returns once the turn is to stop.
    pub async fn stopped(&mut self) {
        if self.stop.wait_for(|stop| *stop).await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default()
}
