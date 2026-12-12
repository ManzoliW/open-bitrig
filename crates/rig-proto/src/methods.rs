//! Method names with their parameter and result types.
//!
//! Each method is a unit struct implementing [`Method`], so callers and the
//! server agree on the name and the types in one place.

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use ts_rs::TS;

/// A JSON-RPC method: its wire name and the shapes of its params and result.
pub trait Method {
    const NAME: &'static str;
    type Params: Serialize + DeserializeOwned;
    type Result: Serialize + DeserializeOwned;
}

/// `auth`: must be the first message on every connection. Anything else, or a
/// wrong token, closes the socket.
pub struct Auth;

impl Method for Auth {
    const NAME: &'static str = "auth";
    type Params = AuthParams;
    type Result = AuthResult;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AuthParams {
    /// The client's token: 64 hex characters (256 bits).
    pub token: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AuthResult {
    /// The server's [`crate::PROTOCOL_VERSION`].
    pub protocol_version: u32,
}

/// `node.info`: who this `rigd` is and what it runs on.
pub struct NodeInfoMethod;

impl Method for NodeInfoMethod {
    const NAME: &'static str = "node.info";
    type Params = ();
    type Result = NodeInfo;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NodeInfo {
    /// Host name of the machine.
    pub name: String,
    /// `rigd` version, such as `0.1.0`.
    pub version: String,
    pub protocol_version: u32,
    /// Operating system: `windows`, `linux` or `macos`.
    pub os: String,
    /// CPU architecture, such as `x86_64` or `aarch64`.
    pub arch: String,
    /// Milliseconds since this `rigd` started.
    #[ts(type = "number")]
    pub uptime_ms: u64,
}

/// A message `rigd` pushes without being asked: its name and payload.
pub trait NotificationMethod {
    const NAME: &'static str;
    type Params: Serialize + DeserializeOwned;
}

// ---------------------------------------------------------------- agents
//
// Terminal bytes are not always valid UTF-8 (a read can end mid-character),
// so input and output travel as base64 strings.

/// Whether an agent's process is still running.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "state", rename_all = "snake_case")]
#[ts(export)]
pub enum AgentStatus {
    Running,
    /// `code` is `null` when the process was killed (`agent.kill` or a signal).
    Exited {
        code: Option<i32>,
    },
}

/// An agent session: a command running in a terminal inside a git worktree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentInfo {
    /// Short id, unique while `rigd` runs, such as `1`.
    pub id: String,
    pub cmd: String,
    pub args: Vec<String>,
    /// Branch checked out in the worktree.
    pub branch: String,
    /// Absolute path of the worktree the agent runs in.
    pub worktree: String,
    /// The repository the worktree belongs to.
    pub repo: String,
    pub status: AgentStatus,
}

/// `agent.spawn`: create a worktree and start a command in it.
pub struct AgentSpawn;

impl Method for AgentSpawn {
    const NAME: &'static str = "agent.spawn";
    type Params = AgentSpawnParams;
    type Result = AgentInfo;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentSpawnParams {
    /// Program to run, such as `claude` or `codex`, found on `PATH`.
    pub cmd: String,
    #[serde(default)]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub args: Vec<String>,
    /// Any folder inside the git repository to work on.
    pub repo: String,
    /// Branch for the worktree: created if missing, checked out if it exists.
    /// Defaults to `rig/<cmd>-<id>`.
    #[serde(default)]
    #[ts(optional)]
    pub branch: Option<String>,
    /// Commit a new branch starts from. Defaults to the repository's `HEAD`.
    #[serde(default)]
    #[ts(optional)]
    pub base: Option<String>,
    #[serde(default = "default_cols")]
    #[ts(as = "Option<u16>", optional)]
    pub cols: u16,
    #[serde(default = "default_rows")]
    #[ts(as = "Option<u16>", optional)]
    pub rows: u16,
}

fn default_cols() -> u16 {
    120
}
fn default_rows() -> u16 {
    32
}

/// `agent.list`: every session this `rigd` has started, running or exited.
pub struct AgentList;

impl Method for AgentList {
    const NAME: &'static str = "agent.list";
    type Params = ();
    type Result = Vec<AgentInfo>;
}

/// Params naming one session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentIdParams {
    pub id: String,
}

/// `agent.attach`: start receiving `agent.output` and `agent.exit` for a
/// session on this connection. The result holds the recent output so the
/// screen can be redrawn.
pub struct AgentAttach;

impl Method for AgentAttach {
    const NAME: &'static str = "agent.attach";
    type Params = AgentIdParams;
    type Result = AgentAttachResult;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentAttachResult {
    pub info: AgentInfo,
    /// Recent output, base64. Notifications continue right after it.
    pub scrollback: String,
}

/// `agent.detach`: stop receiving a session's output on this connection.
pub struct AgentDetach;

impl Method for AgentDetach {
    const NAME: &'static str = "agent.detach";
    type Params = AgentIdParams;
    type Result = ();
}

/// `agent.input`: type into a session's terminal.
pub struct AgentInput;

impl Method for AgentInput {
    const NAME: &'static str = "agent.input";
    type Params = AgentInputParams;
    type Result = ();
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentInputParams {
    pub id: String,
    /// Bytes to send, base64.
    pub data: String,
}

/// `agent.resize`: change a session's terminal size.
pub struct AgentResize;

impl Method for AgentResize {
    const NAME: &'static str = "agent.resize";
    type Params = AgentResizeParams;
    type Result = ();
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentResizeParams {
    pub id: String,
    pub cols: u16,
    pub rows: u16,
}

/// `agent.kill`: stop a session's process. Its worktree is kept.
pub struct AgentKill;

impl Method for AgentKill {
    const NAME: &'static str = "agent.kill";
    type Params = AgentIdParams;
    type Result = ();
}

/// `agent.output` (pushed): new terminal output from an attached session.
pub struct AgentOutput;

impl NotificationMethod for AgentOutput {
    const NAME: &'static str = "agent.output";
    type Params = AgentOutputParams;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentOutputParams {
    pub id: String,
    /// Output bytes, base64.
    pub data: String,
}

/// `agent.exit` (pushed): an attached session's process ended. Sent after
/// the last `agent.output`.
pub struct AgentExit;

impl NotificationMethod for AgentExit {
    const NAME: &'static str = "agent.exit";
    type Params = AgentExitParams;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentExitParams {
    pub id: String,
    pub code: Option<i32>,
}

// -------------------------------------------------------------- projects
//
// A project is a git repository the user works on. Agents run in worktrees
// of a project; in M5 a project also gets its Xcode schemes.

/// A repository in the project list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Project {
    /// Display name: the repository folder's name.
    pub name: String,
    /// Absolute path of the repository's main folder. Agents' `repo` field
    /// holds the same path.
    pub path: String,
}

/// `project.open`: add a repository to the project list. Opening one that is
/// already listed returns it unchanged.
pub struct ProjectOpen;

impl Method for ProjectOpen {
    const NAME: &'static str = "project.open";
    type Params = ProjectPathParams;
    type Result = Project;
}

/// Params naming a project by any folder inside its repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectPathParams {
    pub path: String,
}

/// `project.list`: the project list, in the order projects were opened.
pub struct ProjectList;

impl Method for ProjectList {
    const NAME: &'static str = "project.list";
    type Params = ();
    type Result = Vec<Project>;
}

/// `project.close`: remove a project from the list. Its worktrees and
/// running agents are kept.
pub struct ProjectClose;

impl Method for ProjectClose {
    const NAME: &'static str = "project.close";
    type Params = ProjectPathParams;
    type Result = ();
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn agent_status_is_tagged() {
        assert_eq!(
            serde_json::to_value(AgentStatus::Running).unwrap(),
            json!({"state": "running"})
        );
        assert_eq!(
            serde_json::to_value(AgentStatus::Exited { code: Some(1) }).unwrap(),
            json!({"state": "exited", "code": 1})
        );
    }

    #[test]
    fn spawn_params_fill_defaults() {
        let params: AgentSpawnParams =
            serde_json::from_value(json!({"cmd": "claude", "repo": "/src/app"})).unwrap();
        assert_eq!(params.args, Vec::<String>::new());
        assert_eq!(params.branch, None);
        assert_eq!((params.cols, params.rows), (120, 32));
    }
}
