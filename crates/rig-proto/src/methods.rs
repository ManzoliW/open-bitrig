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

// --------------------------------------------------------------- pairing
//
// See docs/decisions/004-pairing-and-sync.md.

/// `pair.start` (on the Mac, local): open the node listener and make a
/// one-time pairing code.
pub struct PairStart;

impl Method for PairStart {
    const NAME: &'static str = "pair.start";
    type Params = ();
    type Result = PairingCode;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PairingCode {
    /// `XXXX-XXXX-XXXX-XXXX`: a secret, then the start of the fingerprint.
    pub code: String,
    /// This node's full certificate fingerprint.
    pub fingerprint: String,
    /// Host name the PC can use, such as `mac.local`.
    pub host: String,
    /// Port of the node listener.
    pub port: u16,
    /// Seconds until the code expires.
    pub expires_in_s: u32,
}

/// `pair.claim` (PC to node, first message on the node listener instead of
/// `auth`): trade the code's secret for a token.
pub struct PairClaim;

impl Method for PairClaim {
    const NAME: &'static str = "pair.claim";
    type Params = PairClaimParams;
    type Result = PairClaimResult;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PairClaimParams {
    /// The code's first half, without the dash.
    pub secret: String,
    /// Name of the machine pairing, such as the PC's host name.
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PairClaimResult {
    /// Token for `auth` on later connections.
    pub token: String,
    /// The node's name.
    pub name: String,
}

// ----------------------------------------------------------------- nodes

/// `node.add` (on the PC, local): pair with a node using its code.
pub struct NodeAdd;

impl Method for NodeAdd {
    const NAME: &'static str = "node.add";
    type Params = NodeAddParams;
    type Result = NodeEntry;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NodeAddParams {
    /// Host name, IP address, or the name of a node found on the LAN.
    pub host: String,
    /// The code `rig pair` printed.
    pub code: String,
    /// Port of the node listener; defaults to 7421.
    #[serde(default)]
    #[ts(optional)]
    pub port: Option<u16>,
}

/// A paired node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NodeEntry {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub fingerprint: String,
}

/// State of the link to a paired node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "state", rename_all = "snake_case")]
#[ts(export)]
pub enum NodeLink {
    Connecting,
    Connected { info: NodeInfo },
    Offline { error: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PairedNode {
    #[serde(flatten)]
    pub entry: NodeEntry,
    pub link: NodeLink,
}

/// A node advertising itself on the LAN.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DiscoveredNode {
    pub name: String,
    pub host: String,
    pub port: u16,
    /// First characters of its fingerprint, from its mDNS record.
    pub fingerprint_prefix: String,
    /// Whether a paired node has this fingerprint.
    pub paired: bool,
}

/// `node.list` (local): paired nodes and nodes seen on the LAN.
pub struct NodeList;

impl Method for NodeList {
    const NAME: &'static str = "node.list";
    type Params = ();
    type Result = NodeListResult;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NodeListResult {
    pub paired: Vec<PairedNode>,
    pub discovered: Vec<DiscoveredNode>,
}

/// `node.remove` (local): forget a paired node.
pub struct NodeRemove;

impl Method for NodeRemove {
    const NAME: &'static str = "node.remove";
    type Params = NodeNameParams;
    type Result = ();
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NodeNameParams {
    pub name: String,
}

// ------------------------------------------------------------------ sync

/// One file in a sync manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct FileEntry {
    /// Relative path with `/` separators.
    pub path: String,
    #[ts(type = "number")]
    pub size: u64,
    /// BLAKE3 hash of the content, hex.
    pub hash: String,
    /// Whether the file is executable.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional, as = "Option<bool>")]
    pub exec: bool,
}

/// `sync.run` (on the PC, local): push a project to a node.
pub struct SyncRun;

impl Method for SyncRun {
    const NAME: &'static str = "sync.run";
    type Params = SyncRunParams;
    type Result = SyncReport;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SyncRunParams {
    /// Any folder inside the project's repository.
    pub path: String,
    /// Node name; may be left out when exactly one node is paired.
    #[serde(default)]
    #[ts(optional)]
    pub node: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SyncReport {
    pub node: String,
    /// The project's id on the node.
    pub project: String,
    /// Files in the project.
    pub files: u32,
    /// Files sent because the node lacked them.
    pub sent: Vec<String>,
    /// Bytes on the wire for those files, compressed.
    #[ts(type = "number")]
    pub sent_bytes: u64,
    /// Files removed on the node.
    pub deleted: Vec<String>,
    #[ts(type = "number")]
    pub duration_ms: u64,
}

/// `sync.manifest` (PC to node): which of these files does the node lack?
pub struct SyncManifest;

impl Method for SyncManifest {
    const NAME: &'static str = "sync.manifest";
    type Params = SyncFilesParams;
    type Result = SyncManifestResult;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SyncFilesParams {
    /// Project id: `<folder name>-<8 hex>`.
    pub project: String,
    pub files: Vec<FileEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SyncManifestResult {
    /// Paths whose content the node does not have.
    pub missing: Vec<String>,
}

/// `sync.begin` (PC to node): open an upload of `files`, in this order.
/// Their bytes follow as `FileChunk` frames on the returned stream: one zstd
/// stream of the files back to back.
pub struct SyncBegin;

impl Method for SyncBegin {
    const NAME: &'static str = "sync.begin";
    type Params = SyncFilesParams;
    type Result = SyncBeginResult;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SyncBeginResult {
    pub stream: u32,
}

/// `sync.commit` (PC to node): finish the upload and make the node's copy
/// match `files` exactly (files it made itself are left alone).
pub struct SyncCommit;

impl Method for SyncCommit {
    const NAME: &'static str = "sync.commit";
    type Params = SyncCommitParams;
    type Result = SyncCommitResult;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SyncCommitParams {
    pub project: String,
    /// The upload from `sync.begin`, if anything was sent.
    #[serde(default)]
    #[ts(optional)]
    pub stream: Option<u32>,
    /// The full manifest.
    pub files: Vec<FileEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SyncCommitResult {
    pub written: u32,
    /// Files removed because the PC no longer has them.
    pub deleted: Vec<String>,
    /// Absolute path of the project's copy on the node.
    pub root: String,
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
