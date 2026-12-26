//! Method names with their parameter and result types.
//!
//! Each method is a unit struct implementing [`Method`], so callers and the
//! server agree on the name and the types in one place.

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use ts_rs::TS;

pub use crate::audit::{AuditApp, AuditFinding, AuditReport, AuditSeverity, ProjectAudit};
use crate::hub::{MemberRef, NodeMachine};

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

/// Executable presence in the daemon's environment, independent of sign-in.
/// Versions are hints from recognized install layouts. Omitted when unknown.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProviderDetectResult {
    pub codex: bool,
    pub claude: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub codex_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub claude_version: Option<String>,
}

pub struct ProviderDetect;
impl Method for ProviderDetect {
    const NAME: &'static str = "provider.detect";
    type Params = ();
    type Result = ProviderDetectResult;
}

/// `node.info`: who this `rigd` is and what it runs on.
pub struct NodeInfoMethod;

// The Codex app-server bridge is available only on an authenticated,
// loopback-only local connection. It never passes raw account objects.
macro_rules! codex_method {
    ($name:ident, $wire:literal, $params:ty, $result:ty) => {
        pub struct $name;
        impl Method for $name {
            const NAME: &'static str = $wire;
            type Params = $params;
            type Result = $result;
        }
    };
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CodexAccountResult {
    pub authenticated: bool,
    pub auth_mode: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CodexLoginResult {
    pub auth_url: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CodexModel {
    pub id: String,
    pub display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub supported_reasoning_efforts: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub default_reasoning_effort: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CodexModelsResult {
    pub models: Vec<CodexModel>,
    pub default_model: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CodexThreadParams {
    pub cwd: String,
    pub model: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CodexThreadResult {
    pub thread_id: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CodexTurnParams {
    pub thread_id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub plan: Option<bool>,
}
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CodexCapabilitiesResult {
    pub plan: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CodexInputOption {
    pub label: String,
    pub description: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CodexInputQuestion {
    pub id: String,
    pub header: String,
    pub question: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub options: Option<Vec<CodexInputOption>>,
    pub is_other: bool,
    pub is_secret: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CodexUserInput {
    pub request_id: String,
    pub questions: Vec<CodexInputQuestion>,
}
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CodexUserInputResponse {
    pub request_id: String,
    pub thread_id: String,
    pub turn_id: String,
    pub answers: std::collections::HashMap<String, Vec<String>>,
}
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CodexTurnResult {
    pub turn_id: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CodexCancelParams {
    pub thread_id: String,
    pub turn_id: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CodexWorktreeParams {
    pub repo: String,
    #[serde(default)]
    #[ts(optional)]
    pub checkout: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CodexWorktreeResult {
    pub path: String,
    pub branch: String,
    pub source_checkout: String,
    pub base_commit: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CodexEventParams {
    pub kind: String,
    pub thread_id: Option<String>,
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub item_id: Option<String>,
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub user_input: Option<CodexUserInput>,
}

codex_method!(CodexStart, "codex.start", (), ());
codex_method!(CodexStop, "codex.stop", (), ());
codex_method!(CodexAccount, "codex.account", (), CodexAccountResult);
codex_method!(CodexLoginStart, "codex.login.start", (), CodexLoginResult);
codex_method!(CodexModels, "codex.models", (), CodexModelsResult);
codex_method!(
    CodexCapabilities,
    "codex.capabilities",
    (),
    CodexCapabilitiesResult
);
codex_method!(
    CodexUserInputRespond,
    "codex.user_input.respond",
    CodexUserInputResponse,
    ()
);
codex_method!(
    CodexThreadStart,
    "codex.thread.start",
    CodexThreadParams,
    CodexThreadResult
);
codex_method!(
    CodexTurnStart,
    "codex.turn.start",
    CodexTurnParams,
    CodexTurnResult
);
codex_method!(CodexTurnCancel, "codex.turn.cancel", CodexCancelParams, ());
codex_method!(
    CodexWorktreeCreate,
    "codex.worktree.create",
    CodexWorktreeParams,
    CodexWorktreeResult
);
pub struct CodexEvent;
impl NotificationMethod for CodexEvent {
    const NAME: &'static str = "codex.event";
    type Params = CodexEventParams;
}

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
    /// What this `rigd` can run apps on: `ios-sim` (a Mac with Xcode),
    /// `android-emu` and `android-device` (an Android SDK is installed).
    #[serde(default)]
    pub targets: Vec<String>,
}

/// Run target: an iOS simulator on a Mac.
pub const TARGET_IOS_SIM: &str = "ios-sim";
/// Run target: an Android emulator on the machine whose `rigd` runs it.
pub const TARGET_ANDROID_EMU: &str = "android-emu";
/// Run target: an Android device `adb` sees on that machine.
pub const TARGET_ANDROID_DEVICE: &str = "android-device";
/// Every run target, in the order a client should offer them.
pub const TARGETS: [&str; 3] = [TARGET_IOS_SIM, TARGET_ANDROID_EMU, TARGET_ANDROID_DEVICE];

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
    /// When the session started, in milliseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(type = "number", optional)]
    pub started_ms: Option<u64>,
    /// Whether the agent needs the user. Cleared by `agent.input` and
    /// `agent.seen`. See docs/decisions/010-ui-overhaul.md » Agent attention
    /// and push.
    #[serde(default)]
    pub attention: AgentAttention,
    /// The text of the notification the agent sent (OSC 9, OSC 777 or
    /// OSC 99), when that is what asked for attention.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub attention_message: Option<String>,
    /// When the agent last wrote to its terminal, in milliseconds since the
    /// Unix epoch. Up to date in `agent.list`; `agent.changed` is not sent
    /// for output alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(type = "number", optional)]
    pub last_output_ms: Option<u64>,
}

/// Whether an agent needs the user, as `rigd` sees it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum AgentAttention {
    /// Nothing to look at.
    #[default]
    None,
    /// Running and waiting for the user: it rang the bell, sent a terminal
    /// notification, or went quiet after a burst of output.
    Waiting,
    /// The process exited with code 0.
    Done,
    /// The process exited with another code (not when it was killed).
    Failed,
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
    /// Optional checkout to use as the starting point for a new branch.
    /// Must belong to `repo`; older clients can omit this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub checkout: Option<String>,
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

/// `agent.diff`: what an agent changed in its worktree, compared with the
/// commit its branch was at when the session started. Includes commits made
/// since, uncommitted edits and untracked files (not ignored ones).
pub struct AgentDiff;

impl Method for AgentDiff {
    const NAME: &'static str = "agent.diff";
    type Params = AgentIdParams;
    type Result = AgentDiffResult;
}

/// How a file changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum DiffStatus {
    Added,
    Modified,
    Deleted,
    Renamed,
}

/// One changed file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DiffFile {
    /// Path relative to the worktree, with `/` separators (as git prints it).
    pub path: String,
    /// The path before a rename.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub old_path: Option<String>,
    pub status: DiffStatus,
    pub additions: u32,
    pub deletions: u32,
    /// Binary files have no line counts and no text in the patch.
    #[serde(default)]
    pub binary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentDiffResult {
    /// The commit compared against.
    pub base: String,
    pub files: Vec<DiffFile>,
    /// Unified diff of every file, cut at a line boundary when `truncated`.
    pub patch: String,
    /// The patch was longer than [`AGENT_DIFF_MAX_PATCH`] bytes.
    pub truncated: bool,
}

/// The most patch text `agent.diff` returns, in bytes.
pub const AGENT_DIFF_MAX_PATCH: usize = 2 * 1024 * 1024;

/// Read-only access to a folder of an open project: its own checkout (or
/// another checkout of its repository), or a chat's or agent's worktree.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorktreeFilesParams {
    pub repo: String,
    pub worktree: String,
    #[serde(default)]
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agent_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorktreeFileEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorktreeListResult {
    pub entries: Vec<WorktreeFileEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorktreeReadResult {
    pub path: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorktreeDiffParams {
    pub repo: String,
    pub worktree: String,
}

codex_method!(
    WorktreeList,
    "worktree.list",
    WorktreeFilesParams,
    WorktreeListResult
);
codex_method!(
    WorktreeRead,
    "worktree.read",
    WorktreeFilesParams,
    WorktreeReadResult
);
/// `worktree.files`: every file that is not ignored by git, to find one by
/// name. `path` must be empty.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorktreeFilesResult {
    /// Relative, with `/` on every OS, sorted.
    pub paths: Vec<String>,
    /// There are more files than were listed.
    pub truncated: bool,
}

/// `worktree.search`: finds text in the files that git does not ignore. A
/// newer search on the same connection ends an older one.
#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorktreeSearchParams {
    pub repo: String,
    pub worktree: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agent_id: Option<String>,
    /// Looked for within one line.
    pub query: String,
    #[serde(default)]
    pub match_case: bool,
    /// `query` is a regular expression (Rust's `regex` syntax).
    #[serde(default)]
    pub regex: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorktreeLineMatch {
    /// From 1.
    pub line: u32,
    /// The line without its indentation; a long one is cut around the match.
    pub text: String,
    /// Start and end of each match in `text`, in UTF-16 units as JavaScript
    /// counts them.
    pub ranges: Vec<(u32, u32)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorktreeFileMatches {
    pub path: String,
    pub lines: Vec<WorktreeLineMatch>,
    /// This file has more matching lines than `lines`.
    pub more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorktreeSearchResult {
    pub files: Vec<WorktreeFileMatches>,
    /// The search stopped early: too many matches, too many files, or out
    /// of time.
    pub truncated: bool,
}

codex_method!(
    WorktreeFiles,
    "worktree.files",
    WorktreeFilesParams,
    WorktreeFilesResult
);
codex_method!(
    WorktreeSearch,
    "worktree.search",
    WorktreeSearchParams,
    WorktreeSearchResult
);
codex_method!(
    WorktreeDiff,
    "worktree.diff",
    WorktreeDiffParams,
    AgentDiffResult
);

/// `agent.ship_info`: what the ship actions (commit, merge, PR) would work
/// with, so the UI can label and enable them.
pub struct AgentShipInfo;

impl Method for AgentShipInfo {
    const NAME: &'static str = "agent.ship_info";
    type Params = AgentIdParams;
    type Result = AgentShipInfoResult;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentShipInfoResult {
    /// The branch checked out in the repository's main checkout, which
    /// `agent.merge` merges into; `null` when it is not on a branch.
    pub into: Option<String>,
    /// Files with uncommitted changes in the agent's worktree, untracked
    /// files included: what `agent.commit` would commit.
    pub uncommitted: u32,
    /// Commits on the agent's branch that `into` does not have yet.
    pub ahead: u32,
    /// The GitHub CLI (`gh`) is on `PATH`, so `agent.pr` can work.
    pub gh: bool,
}

/// `agent.commit`: stage everything in the agent's worktree (`git add -A`)
/// and commit it with the user's git identity. Works while the agent runs.
pub struct AgentCommit;

impl Method for AgentCommit {
    const NAME: &'static str = "agent.commit";
    type Params = AgentCommitParams;
    type Result = AgentCommitResult;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentCommitParams {
    pub id: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentCommitResult {
    /// The new commit's hash.
    pub commit: String,
}

/// `agent.merge`: merge the agent's branch into the branch checked out in
/// the repository's main checkout. Refuses when either checkout has
/// uncommitted changes; never forces. A conflicting merge is aborted, which
/// leaves the main checkout as it was, and reported as `conflict`.
pub struct AgentMerge;

impl Method for AgentMerge {
    const NAME: &'static str = "agent.merge";
    type Params = AgentIdParams;
    type Result = AgentMergeResult;
}

/// What `agent.merge` did. `into` is the branch merged into.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "outcome", rename_all = "snake_case")]
#[ts(export)]
pub enum AgentMergeResult {
    /// `into` already had every commit of the agent's branch.
    UpToDate { into: String },
    /// `into` moved forward to the agent's last commit.
    FastForward { into: String, commit: String },
    /// A merge commit joined the two branches.
    MergeCommit { into: String, commit: String },
    /// Both changed the same lines; the merge was aborted.
    Conflict { into: String, paths: Vec<String> },
}

/// `agent.discard`: throw an agent's work away. Removes its worktree and
/// deletes its branch, then drops it from `agent.list`.
pub struct AgentDiscard;

impl Method for AgentDiscard {
    const NAME: &'static str = "agent.discard";
    type Params = AgentDiscardParams;
    type Result = ();
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentDiscardParams {
    pub id: String,
    /// Stop the agent first if it is running; otherwise a running agent is
    /// refused.
    #[serde(default)]
    #[ts(optional)]
    pub kill: Option<bool>,
}

/// `agent.pr`: push the agent's branch to `origin` and open a pull request
/// with the GitHub CLI (`gh pr create`).
pub struct AgentPr;

impl Method for AgentPr {
    const NAME: &'static str = "agent.pr";
    type Params = AgentPrParams;
    type Result = AgentPrResult;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentPrParams {
    pub id: String,
    /// Title of the pull request; by default `gh` takes it from the commits.
    #[serde(default)]
    #[ts(optional)]
    pub title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentPrResult {
    /// The pull request's web address.
    pub url: String,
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

/// `agent.seen`: the user has looked at the agent; clears its attention.
pub struct AgentSeen;

impl Method for AgentSeen {
    const NAME: &'static str = "agent.seen";
    type Params = AgentIdParams;
    type Result = ();
}

// Workspace notifications. Every authenticated local client receives them,
// unasked, like `job.*`: a client fetches the lists once, then applies these.

/// `agent.changed` (pushed): a session started, or its status or attention
/// changed. Carries the whole, current [`AgentInfo`].
pub struct AgentChanged;

impl NotificationMethod for AgentChanged {
    const NAME: &'static str = "agent.changed";
    type Params = AgentInfo;
}

/// `agent.removed` (pushed): a session left `agent.list` (`agent.discard`).
pub struct AgentRemoved;

impl NotificationMethod for AgentRemoved {
    const NAME: &'static str = "agent.removed";
    type Params = AgentIdParams;
}

/// `project.changed` (pushed): the project list after an open or a close.
pub struct ProjectChanged;

impl NotificationMethod for ProjectChanged {
    const NAME: &'static str = "project.changed";
    type Params = ProjectChangedParams;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectChangedParams {
    pub projects: Vec<Project>,
}

/// `node.changed` (pushed): what `node.list` returns, after a node was
/// paired or removed, a link went up or down, or discovery saw a change.
pub struct NodeChanged;

impl NotificationMethod for NodeChanged {
    const NAME: &'static str = "node.changed";
    type Params = NodeListResult;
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
    /// Checkout selected when this project was opened; older records omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub selected_checkout: Option<String>,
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
    /// Name of the machine pairing, such as the PC's host name. The node
    /// adds a number when another machine paired under it.
    pub name: String,
    /// The token this machine got when it last paired with this very node
    /// (same certificate), which the new one takes the place of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub replaces: Option<String>,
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
    /// Set for a machine of the organization, reached through the hub: its
    /// entry has no address or fingerprint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub machine: Option<NodeMachine>,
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

// ----------------------------------------------------------- jobs, build
//
// Long work returns a job at once, then pushes `job.log`, `job.diagnostic`
// and finally `job.done`, all carrying the job's id. On the PC every local
// client hears about every job (`job.started` first), so the app shows
// builds an agent or the CLI started.

/// Where a job is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum JobStatus {
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

impl JobStatus {
    pub fn is_finished(self) -> bool {
        self != JobStatus::Running
    }
}

/// A job as listed by `job.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct JobInfo {
    /// Short id, unique while `rigd` runs, such as `3`.
    pub id: String,
    /// What the job does: `build` or `run`.
    pub kind: String,
    /// The project's folder on this machine.
    pub project: String,
    /// The node doing the work.
    pub node: String,
    /// One line for people, such as `HelloRig (Debug)`.
    pub title: String,
    /// The member who started it, on a hub or a joined machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub started_by: Option<MemberRef>,
    pub status: JobStatus,
    /// Unix time in milliseconds.
    #[ts(type = "number")]
    pub started_ms: u64,
    /// Set once the job is finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub duration_ms: Option<u64>,
    pub errors: u32,
    pub warnings: u32,
    /// The simulator a `run` job uses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub simulator: Option<Simulator>,
    /// An emulated iPhone Duo run (`device: "iphone-duo"`): the simulators
    /// standing in for its two displays. `simulator` is then the cover's,
    /// for clients that show one screen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub duo: Option<DuoSimulators>,
    /// Set while the job waits for its turn on `node`: how many builds are
    /// ahead of it there. Its `status` is `running` meanwhile, so clients
    /// that do not know the queue still read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub queued: Option<u32>,
}

/// The two simulators of an emulated iPhone Duo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DuoSimulators {
    /// Stands in for the cover display (compact width): a small iPhone.
    pub cover: Simulator,
    /// Stands in for the inner display (regular width): an iPad mini.
    pub inner: Simulator,
}

impl DuoSimulators {
    /// The simulator for display `cover` or `inner` (any case).
    pub fn display(&self, id: &str) -> Option<&Simulator> {
        match id.trim().to_ascii_lowercase().as_str() {
            crate::presets::DISPLAY_COVER => Some(&self.cover),
            crate::presets::DISPLAY_INNER => Some(&self.inner),
            _ => None,
        }
    }
}

/// How bad a diagnostic is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Severity {
    Error,
    Warning,
}

/// An error or warning from a build, read from the result bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Diagnostic {
    pub severity: Severity,
    pub message: String,
    /// Where: relative to the project's root with `/` separators when the
    /// file is in the project, else the node's absolute path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub file: Option<String>,
    /// The file's absolute path on this machine, when it is in the project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub path: Option<String>,
    /// 1-based.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub line: Option<u32>,
    /// 1-based.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub column: Option<u32>,
    /// The tool's category, such as `Swift Compiler Error`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub category: Option<String>,
}

/// `job.list`: recent jobs, newest first.
pub struct JobList;

impl Method for JobList {
    const NAME: &'static str = "job.list";
    type Params = ();
    type Result = Vec<JobInfo>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct JobIdParams {
    pub job_id: String,
}

/// `job.get`: one job with its log (the tail, if long) and diagnostics.
pub struct JobGet;

impl Method for JobGet {
    const NAME: &'static str = "job.get";
    type Params = JobIdParams;
    type Result = JobDetail;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct JobDetail {
    pub info: JobInfo,
    pub log: String,
    pub diagnostics: Vec<Diagnostic>,
}

/// `job.started`: a job began.
pub struct JobStarted;

impl NotificationMethod for JobStarted {
    const NAME: &'static str = "job.started";
    type Params = JobInfo;
}

/// `job.queued`: a job waits for its turn on its machine, or moved up. A
/// node sends it to the machine whose job it is, and `rigd` to its clients.
pub struct JobQueued;

impl NotificationMethod for JobQueued {
    const NAME: &'static str = "job.queued";
    type Params = JobQueuedParams;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct JobQueuedParams {
    pub job_id: String,
    /// Builds ahead of it; 0 when its turn has come.
    pub ahead: u32,
}

/// `queue.enter` (PC to node): a place in the node's queue for a job, taken
/// before syncing so that nobody's files change under a build. Answers at
/// once; `job.queued` with `ahead: 0` says the turn has come. The job's
/// `xcode.build`, `simctl.run` or `android.run` then uses the place, and
/// `xcode.cancel` (or a dropped link) gives it up. A build that comes
/// without one (an older `rigd` asked) waits on the node.
pub struct QueueEnter;

impl Method for QueueEnter {
    const NAME: &'static str = "queue.enter";
    type Params = QueueEnterParams;
    type Result = ();
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct QueueEnterParams {
    pub job_id: String,
    /// `ios` (every Apple build) or `android`: each has its own queue.
    pub platform: String,
}

/// `job.log`: more of a job's log, whole lines.
pub struct JobLog;

impl NotificationMethod for JobLog {
    const NAME: &'static str = "job.log";
    type Params = JobLogParams;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct JobLogParams {
    pub job_id: String,
    /// One or more lines, each ending in `\n`.
    pub text: String,
}

/// `job.diagnostic`: an error or warning a job found.
pub struct JobDiagnostic;

impl NotificationMethod for JobDiagnostic {
    const NAME: &'static str = "job.diagnostic";
    type Params = JobDiagnosticParams;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct JobDiagnosticParams {
    pub job_id: String,
    pub diagnostic: Diagnostic,
}

/// `job.done`: the job finished; nothing more is sent for it.
pub struct JobDone;

impl NotificationMethod for JobDone {
    const NAME: &'static str = "job.done";
    type Params = JobDoneParams;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct JobDoneParams {
    pub job_id: String,
    pub status: JobStatus,
    #[ts(type = "number")]
    pub duration_ms: u64,
    pub errors: u32,
    pub warnings: u32,
    /// Why the job failed when no diagnostic says so, such as a lost link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<String>,
}

/// `build.start` (on the PC, local): sync a project to a node and build it
/// there. Returns the job at once; follow it with the `job.*` notifications.
pub struct BuildStart;

impl Method for BuildStart {
    const NAME: &'static str = "build.start";
    type Params = BuildStartParams;
    type Result = JobInfo;
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BuildStartParams {
    /// The folder holding the Xcode project or `Package.swift`, inside a
    /// git repository.
    pub path: String,
    /// Machine name; may be left out when only one has Xcode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub node: Option<String>,
    #[serde(flatten)]
    pub build: BuildOptions,
}

/// What to build; the node picks what is left out.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BuildOptions {
    /// Default: the only scheme, or the one named like the project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub scheme: Option<String>,
    /// An `xcodebuild -destination` value, or `ios` (any iOS simulator) or
    /// `macos`. Default: an iOS simulator if one is installed, else the Mac.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub destination: Option<String>,
    /// Default: `Debug`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub configuration: Option<String>,
}

/// `build.cancel` (local): stop a running build.
pub struct BuildCancel;

impl Method for BuildCancel {
    const NAME: &'static str = "build.cancel";
    type Params = JobIdParams;
    type Result = ();
}

/// `project.schemes` (local): sync a project to a node and list its schemes
/// there with `xcodebuild -list`.
pub struct ProjectSchemes;

impl Method for ProjectSchemes {
    const NAME: &'static str = "project.schemes";
    type Params = ProjectSchemesParams;
    type Result = XcodeList;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectSchemesParams {
    /// The folder holding the Xcode project or `Package.swift`.
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub node: Option<String>,
}

/// What `xcodebuild -list` found.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct XcodeList {
    /// The workspace, project or `Package.swift` used, relative to the
    /// folder asked about.
    pub container: String,
    pub schemes: Vec<String>,
    /// Empty for Swift packages.
    pub configurations: Vec<String>,
}

/// `xcode.list` (PC to node): `xcodebuild -list` in a synced project.
pub struct XcodeListMethod;

impl Method for XcodeListMethod {
    const NAME: &'static str = "xcode.list";
    type Params = XcodeListParams;
    type Result = XcodeList;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct XcodeListParams {
    /// Project id, as in `sync.*`.
    pub project: String,
    /// Folder inside the project, `/` separators; empty for its root.
    #[serde(default)]
    pub dir: String,
}

/// `xcode.build` (PC to node): build in a synced project. The node answers
/// once the build has started, then pushes `job.log`, `job.diagnostic` and
/// `job.done` with the PC's `job_id`, and diagnostic paths relative to the
/// project.
pub struct XcodeBuild;

impl Method for XcodeBuild {
    const NAME: &'static str = "xcode.build";
    type Params = XcodeBuildParams;
    type Result = ();
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct XcodeBuildParams {
    /// Chosen by the PC; the node tags its notifications with it.
    pub job_id: String,
    pub project: String,
    #[serde(default)]
    pub dir: String,
    #[serde(flatten)]
    pub build: BuildOptions,
}

/// `xcode.cancel` (PC to node): stop a build or run this connection
/// started.
pub struct XcodeCancel;

impl Method for XcodeCancel {
    const NAME: &'static str = "xcode.cancel";
    type Params = JobIdParams;
    type Result = ();
}

// ------------------------------------------------------- simulators, run
//
// On the PC, `sim.*` and `run.*` take an optional node, like `build.start`;
// rigd passes them on as `simctl.*` (iOS) or `android.*` over the node link,
// or does the work itself when it is the machine: a Mac with Xcode, any
// machine with an Android SDK. Android emulators and devices are reported
// as simulators too (platform `android`). Screen frames are binary
// frames (`FrameKind::SimFrame`) tagged with the stream's id, each one a
// whole image: a JPEG (iOS simulators) or a PNG (Android). Read the
// payload's first bytes to tell which.

/// An iOS simulator, from `simctl list devices`, or an Android emulator or
/// device, on this machine or a node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Simulator {
    /// The simulator's UDID. For Android, the device's id: its adb serial
    /// (`emulator-5554`), or `avd:<name>` for an emulator not running yet.
    pub udid: String,
    /// Such as `iPhone 17` or `Medium_Phone_API_37.0`.
    pub name: String,
    /// Such as `iOS 26.2` or `Android 17 (API 37)`; may be empty for an
    /// Android emulator that is not running.
    pub runtime: String,
    /// simctl's word for it: `Booted`, `Shutdown`, `Booting`... (Android
    /// uses the same words, and `Offline` or `Unauthorized` as adb does.)
    pub state: String,
    /// `ios` or `android`.
    #[serde(default = "ios_platform")]
    pub platform: String,
    /// An Android phone or tablet somebody owns, not an emulator. rig never
    /// picks one unasked.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub physical: bool,
    /// The machine it is on. Android serials repeat (`emulator-5554` is the
    /// first emulator of every machine), so name both.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub node: Option<String>,
}

/// [`Simulator::platform`] of an iOS simulator.
pub const PLATFORM_IOS: &str = "ios";
/// [`Simulator::platform`] of an Android emulator or device.
pub const PLATFORM_ANDROID: &str = "android";

fn ios_platform() -> String {
    PLATFORM_IOS.to_owned()
}

impl Simulator {
    pub fn is_booted(&self) -> bool {
        self.state == "Booted"
    }

    pub fn is_android(&self) -> bool {
        self.platform == PLATFORM_ANDROID
    }
}

/// Params naming only a node.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NodeParams {
    /// Machine name. Default: every machine that has some.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub node: Option<String>,
    /// For `sim.list`: only `ios` or only `android`. Default: both, from
    /// every machine that has Xcode or an Android SDK.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub platform: Option<String>,
}

/// Params naming a simulator on a machine.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SimParams {
    /// Machine name, this one's included. Default: the machine of the run
    /// going on `simulator`, else the only one that has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub node: Option<String>,
    /// A simulator's UDID or name. Default: the newest run's, else the one
    /// that is booted (never a phone).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub simulator: Option<String>,
}

/// `sim.list` (local): the iOS simulators, then the Android emulators and
/// devices, of this machine and the connected nodes.
pub struct SimList;

impl Method for SimList {
    const NAME: &'static str = "sim.list";
    type Params = NodeParams;
    type Result = Vec<Simulator>;
}

/// `sim.boot` (local): boot a simulator and wait until it is ready.
pub struct SimBoot;

impl Method for SimBoot {
    const NAME: &'static str = "sim.boot";
    type Params = SimParams;
    type Result = Simulator;
}

/// `sim.screenshot` (local): one PNG of a simulator's screen.
pub struct SimScreenshot;

impl Method for SimScreenshot {
    const NAME: &'static str = "sim.screenshot";
    type Params = SimParams;
    type Result = Screenshot;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Screenshot {
    pub simulator: Simulator,
    /// The PNG file, base64.
    pub png: String,
}

/// `sim.stream.start` (local): send this connection the simulator's screen
/// as binary frames, a few a second, until `sim.stream.stop` or the
/// connection closes. A frame comes only when the screen changed.
pub struct SimStreamStart;

impl Method for SimStreamStart {
    const NAME: &'static str = "sim.stream.start";
    type Params = SimParams;
    type Result = SimStream;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SimStream {
    /// The stream id in the frames' headers.
    pub stream: u32,
    pub simulator: Simulator,
}

/// `sim.stream.stop` (local): stop a stream this connection started.
pub struct SimStreamStop;

impl Method for SimStreamStop {
    const NAME: &'static str = "sim.stream.stop";
    type Params = StreamParams;
    type Result = ();
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct StreamParams {
    pub stream: u32,
}

/// `run.start` (local): sync, build for a simulator, install and launch the
/// app there. Returns the job at once; its log carries the build and then
/// the app's output. The job ends when the app exits or with `run.stop`.
/// Starting a project again stops its earlier run first.
///
/// The work happens on the machine named, or the only one that can do it:
/// this one, with no sync, or a node. For Android, Gradle builds, `adb`
/// installs and launches, and the app's logcat is the job's output.
pub struct RunStart;

impl Method for RunStart {
    const NAME: &'static str = "run.start";
    type Params = RunStartParams;
    type Result = JobInfo;
}

/// A run's log line that starts with this comes just before the app is
/// launched (the rest of the line is its bundle id or Android package): the
/// build and install
/// are done, and the app's own output follows.
pub const LAUNCH_MARK: &str = "rig: launching ";

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RunStartParams {
    /// The folder holding the Xcode project, inside a git repository; for
    /// Android, the folder holding the Gradle project (`gradlew`).
    pub path: String,
    /// Machine name, this one's included; may be left out when only one can
    /// run the app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub node: Option<String>,
    /// A simulator's UDID or name, or an Android device's id
    /// (`emulator-5554`, `avd:<name>`) or name. Default: a booted iPhone,
    /// else the newest iPhone; for Android, a booted emulator, else the
    /// first one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub simulator: Option<String>,
    /// `ios-sim`, `android-emu` or `android-device`. Default: what
    /// `simulator` is, when named; else what the folder holds (an Xcode or
    /// a Gradle project); else `ios-sim` when a machine can run it; else
    /// `android-emu`.
    /// For Android, `scheme` names the Gradle module (default: the app's).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub target: Option<String>,
    /// A device rig emulates: `iphone-duo` runs the app on two iOS
    /// simulators at once, a small iPhone for the Duo's cover display and an
    /// iPad mini for its inner one (layout only; see
    /// docs/decisions/012-duo-emulation.md). The node picks them, or creates
    /// them, and `simulator` is ignored. iOS only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub device: Option<String>,
    /// `destination` is ignored: the simulator decides it.
    #[serde(flatten)]
    pub build: BuildOptions,
}

/// `run.stop` (local): stop a run (or a build): the app is terminated.
pub struct RunStop;

impl Method for RunStop {
    const NAME: &'static str = "run.stop";
    type Params = JobIdParams;
    type Result = ();
}

/// `simctl.list` (PC to node).
pub struct SimctlList;

impl Method for SimctlList {
    const NAME: &'static str = "simctl.list";
    type Params = ();
    type Result = Vec<Simulator>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UdidParams {
    pub udid: String,
}

/// `simctl.boot` (PC to node): boot and wait until ready.
pub struct SimctlBoot;

impl Method for SimctlBoot {
    const NAME: &'static str = "simctl.boot";
    type Params = UdidParams;
    type Result = ();
}

/// `simctl.screenshot` (PC to node): one PNG, base64.
pub struct SimctlScreenshot;

impl Method for SimctlScreenshot {
    const NAME: &'static str = "simctl.screenshot";
    type Params = UdidParams;
    type Result = String;
}

/// `simctl.stream.start` (PC to node): frames come back over the link,
/// tagged with the stream id the PC chose.
pub struct SimctlStreamStart;

impl Method for SimctlStreamStart {
    const NAME: &'static str = "simctl.stream.start";
    type Params = SimctlStreamParams;
    type Result = ();
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SimctlStreamParams {
    pub udid: String,
    pub stream: u32,
}

/// `simctl.stream.stop` (PC to node).
pub struct SimctlStreamStop;

impl Method for SimctlStreamStop {
    const NAME: &'static str = "simctl.stream.stop";
    type Params = StreamParams;
    type Result = ();
}

/// `simctl.run` (PC to node): build in a synced project for simulator
/// `udid`, then install and launch. Answers once started, then pushes
/// `job.*` like `xcode.build`; `xcode.cancel` stops it.
pub struct SimctlRun;

impl Method for SimctlRun {
    const NAME: &'static str = "simctl.run";
    type Params = SimctlRunParams;
    type Result = ();
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SimctlRunParams {
    pub job_id: String,
    pub project: String,
    #[serde(default)]
    pub dir: String,
    pub udid: String,
    /// More than one simulator (an emulated iPhone Duo): the app is built
    /// once for `udid`, then installed and launched on each of these at
    /// once, its output prefixed `[label]`. `udid` should be among them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<RunDisplay>>", optional)]
    pub displays: Vec<RunDisplay>,
    #[serde(flatten)]
    pub build: BuildOptions,
}

/// One simulator of a run on several, and its label in the log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RunDisplay {
    /// Such as `cover` or `inner`.
    pub label: String,
    pub udid: String,
}

/// `simctl.duo` (PC to node): the two simulators that stand in for an
/// iPhone Duo's displays, picked from the node's simulators, or created
/// (`rig Duo cover`, `rig Duo inner`) when none fits.
pub struct SimctlDuo;

impl Method for SimctlDuo {
    const NAME: &'static str = "simctl.duo";
    type Params = ();
    type Result = DuoSimulators;
}

// Android on a node, asked for by another machine. `device` is an adb
// serial, `avd:<name>` or a device's name; left out, the node's booted
// emulator (never a phone). `simctl.stream.stop` stops a stream and
// `xcode.cancel` a run, as for iOS.

/// `android.list` (PC to node): its emulators and devices.
pub struct AndroidList;

impl Method for AndroidList {
    const NAME: &'static str = "android.list";
    type Params = ();
    type Result = Vec<Simulator>;
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AndroidDeviceParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub device: Option<String>,
    /// For `android.snapshot`: one try, without waiting for a screen that
    /// keeps moving.
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub quick: bool,
}

/// `android.boot` (PC to node): start an emulator and wait until ready.
pub struct AndroidBoot;

impl Method for AndroidBoot {
    const NAME: &'static str = "android.boot";
    type Params = AndroidDeviceParams;
    type Result = Simulator;
}

/// `android.screenshot` (PC to node).
pub struct AndroidScreenshot;

impl Method for AndroidScreenshot {
    const NAME: &'static str = "android.screenshot";
    type Params = AndroidDeviceParams;
    type Result = Screenshot;
}

/// `android.stream.start` (PC to node): frames come back over the link,
/// tagged with the stream id the PC chose.
pub struct AndroidStreamStart;

impl Method for AndroidStreamStart {
    const NAME: &'static str = "android.stream.start";
    type Params = AndroidStreamParams;
    type Result = Simulator;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AndroidStreamParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub device: Option<String>,
    pub stream: u32,
}

/// `android.snapshot` (PC to node): the elements on a device's screen.
pub struct AndroidSnapshot;

impl Method for AndroidSnapshot {
    const NAME: &'static str = "android.snapshot";
    type Params = AndroidDeviceParams;
    type Result = UiSnapshot;
}

/// `android.act` (PC to node): what was done, and where.
pub struct AndroidAct;

impl Method for AndroidAct {
    const NAME: &'static str = "android.act";
    type Params = AndroidActParams;
    type Result = UiActed;
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AndroidActParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub device: Option<String>,
    pub action: UiAction,
}

/// `android.run` (PC to node): build in a synced project with its Gradle
/// wrapper, then install and launch on `device`. Answers once started, then
/// pushes `job.*` like `xcode.build`; `xcode.cancel` stops it.
pub struct AndroidRun;

impl Method for AndroidRun {
    const NAME: &'static str = "android.run";
    type Params = AndroidRunParams;
    type Result = ();
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AndroidRunParams {
    pub job_id: String,
    pub project: String,
    /// The Gradle project's folder in the synced project, `/`-joined.
    #[serde(default)]
    pub dir: String,
    pub device: String,
    /// `scheme` names the Gradle module; `destination` is ignored.
    #[serde(flatten)]
    pub build: BuildOptions,
}

// ------------------------------------------------------------ app UI
//
// Reading and driving the running app's screen through its accessibility
// elements, for agents and for clicks on the preview. On iOS the app must
// have been started by `run.start` (its helper answers these; see
// docs/decisions/014-sim-input.md), and the PC passes them on as
// `simctl.snapshot` and `simctl.act`. On Android, rigd asks the device with
// adb, for whichever app is in front
// (docs/decisions/020-android-ui-control.md).

/// The element an action is for: give one way of naming it. `ref` comes
/// from the newest `sim.snapshot`; `text` matches an element's label or
/// value (whole, then in part, ignoring case); `id` is its accessibility
/// identifier; `x` and `y` are a point on the screen.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UiTarget {
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    #[ts(rename = "ref", optional)]
    pub reference: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub id: Option<String>,
    /// Points (Android: pixels) from the screen's top left, as in
    /// [`UiElement::frame`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub x: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub y: Option<f64>,
    /// `x` and `y` are fractions of the screen's width and height (0 to 1),
    /// as from a click on a screenshot.
    #[serde(default, skip_serializing_if = "is_false")]
    #[ts(as = "Option<bool>", optional)]
    pub relative: bool,
}

fn is_false(b: &bool) -> bool {
    !b
}

impl UiTarget {
    pub fn by_ref(reference: impl Into<String>) -> Self {
        Self {
            reference: Some(reference.into()),
            ..Self::default()
        }
    }

    pub fn by_text(text: impl Into<String>) -> Self {
        Self {
            text: Some(text.into()),
            ..Self::default()
        }
    }

    /// Reads `e4` as a ref and anything else as text.
    pub fn parse(said: &str) -> Self {
        let is_ref = said.len() > 1
            && said.starts_with('e')
            && said[1..].bytes().all(|b| b.is_ascii_digit());
        if is_ref {
            Self::by_ref(said)
        } else {
            Self::by_text(said)
        }
    }

    /// Whether it names an element at all.
    pub fn is_set(&self) -> bool {
        self.reference.is_some()
            || self.text.is_some()
            || self.id.is_some()
            || (self.x.is_some() && self.y.is_some())
    }
}

impl std::fmt::Display for UiTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (&self.reference, &self.id, &self.text, self.x, self.y) {
            (Some(r), ..) => write!(f, "{r}"),
            (_, Some(id), ..) => write!(f, "id {id:?}"),
            (_, _, Some(text), ..) => write!(f, "{text:?}"),
            (_, _, _, Some(x), Some(y)) if self.relative => {
                write!(f, "{:.0}%, {:.0}%", x * 100.0, y * 100.0)
            }
            (_, _, _, Some(x), Some(y)) => write!(f, "{x:.0}, {y:.0}"),
            _ => write!(f, "nothing"),
        }
    }
}

/// Something to do in the app.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum UiAction {
    /// Its default action: a button's, a row's, a switch's; a text field
    /// takes the keyboard focus.
    Tap { target: UiTarget },
    /// Replaces a text field's text, as typing over it would.
    Fill { target: UiTarget, text: String },
    /// Types into the field that has the keyboard focus.
    Type { text: String },
    /// `return`, `delete`, `tab`, `space`, or `escape` (hides the
    /// keyboard), in the focused field. Android also has `back`.
    Press { key: String },
    /// Most of a page `up`, `down`, `left` or `right`, in the target's
    /// scroll view, or the largest one on screen.
    Scroll {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        target: Option<UiTarget>,
        direction: String,
    },
}

/// A rectangle in points (Android: pixels), from the screen's top left.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UiRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// One accessibility element on the app's screen.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UiElement {
    /// `e1`, `e2`...: names it in actions until the next snapshot.
    #[serde(rename = "ref")]
    #[ts(rename = "ref")]
    pub reference: String,
    /// `button`, `text`, `textfield`, `switch`, `link`, `heading`,
    /// `image`, `adjustable`, `tabbar`, `key`, `control` or `element`.
    pub role: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub value: String,
    /// The accessibility identifier, if the app set one. Android: the
    /// view's resource id (`save` for the app's `R.id.save`).
    #[serde(default)]
    pub id: String,
    pub frame: UiRect,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub selected: bool,
    /// Has the keyboard focus.
    #[serde(default)]
    pub focused: bool,
}

fn yes() -> bool {
    true
}

impl UiElement {
    /// Whether it shows `text` (case ignored), in its label or value.
    pub fn shows(&self, text: &str) -> bool {
        let text = text.to_lowercase();
        self.label.to_lowercase().contains(&text) || self.value.to_lowercase().contains(&text)
    }
}

/// The screen's size in points (Android: pixels, as it is rotated now).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UiScreen {
    pub width: f64,
    pub height: f64,
    /// Pixels per point; 1 on Android.
    pub scale: f64,
}

/// The app's screen as accessibility elements, front-most window last.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UiTree {
    /// The app's bundle id or Android package.
    pub app: String,
    pub screen: UiScreen,
    pub elements: Vec<UiElement>,
}

impl UiTree {
    /// Whether some element shows `text`.
    pub fn shows(&self, text: &str) -> bool {
        self.elements.iter().any(|e| e.shows(text))
    }
}

/// One line per element, for agents and the CLI:
/// `button "Tapped 0 times" [ref=e3]`.
impl std::fmt::Display for UiTree {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.elements.is_empty() {
            return write!(
                f,
                "{}: no accessibility elements on screen",
                if self.app.is_empty() {
                    "the app"
                } else {
                    &self.app
                }
            );
        }
        for (i, e) in self.elements.iter().enumerate() {
            if i > 0 {
                writeln!(f)?;
            }
            write!(f, "{}", e.role)?;
            if !e.label.is_empty() {
                write!(f, " {:?}", e.label)?;
            }
            if !e.value.is_empty() && e.value != e.label {
                write!(f, " value={:?}", e.value)?;
            }
            if !e.id.is_empty() {
                write!(f, " id={:?}", e.id)?;
            }
            write!(f, " [ref={}]", e.reference)?;
            if !e.enabled {
                write!(f, " disabled")?;
            }
            if e.selected {
                write!(f, " selected")?;
            }
            if e.focused {
                write!(f, " focused")?;
            }
        }
        Ok(())
    }
}

/// `sim.snapshot` (local): the running app's accessibility elements.
/// Default simulator: the newest run's, else the booted one.
pub struct SimSnapshot;

impl Method for SimSnapshot {
    const NAME: &'static str = "sim.snapshot";
    type Params = SimParams;
    type Result = UiSnapshot;
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UiSnapshot {
    pub simulator: Simulator,
    pub tree: UiTree,
}

/// `sim.act` (local): do something in the running app. Returns at once,
/// saying what was done; the screen changes after.
pub struct SimAct;

impl Method for SimAct {
    const NAME: &'static str = "sim.act";
    type Params = SimActParams;
    type Result = UiActed;
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SimActParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub node: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub simulator: Option<String>,
    pub action: UiAction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UiActed {
    pub simulator: Simulator,
    /// Such as `tapped button "Save"`.
    pub done: String,
}

/// `sim.wait` (local): wait until the running app shows `text` (or, with
/// `gone`, no longer does); returns the screen then.
pub struct SimWait;

impl Method for SimWait {
    const NAME: &'static str = "sim.wait";
    type Params = SimWaitParams;
    type Result = UiSnapshot;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SimWaitParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub node: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub simulator: Option<String>,
    /// Text in an element's label or value, case ignored.
    pub text: String,
    #[serde(default, skip_serializing_if = "is_false")]
    #[ts(as = "Option<bool>", optional)]
    pub gone: bool,
    /// Default 10 000; at most 120 000.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub timeout_ms: Option<u64>,
}

/// `simctl.snapshot` (PC to node): the app's elements on simulator `udid`.
pub struct SimctlSnapshot;

impl Method for SimctlSnapshot {
    const NAME: &'static str = "simctl.snapshot";
    type Params = UdidParams;
    type Result = UiTree;
}

/// `simctl.act` (PC to node): what was done.
pub struct SimctlAct;

impl Method for SimctlAct {
    const NAME: &'static str = "simctl.act";
    type Params = SimctlActParams;
    type Result = String;
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SimctlActParams {
    pub udid: String,
    pub action: UiAction,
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
    fn build_options_are_flat() {
        let params: BuildStartParams =
            serde_json::from_value(json!({"path": "/src/app", "scheme": "App"})).unwrap();
        assert_eq!(params.build.scheme.as_deref(), Some("App"));
        assert_eq!(params.build.destination, None);
        assert_eq!(
            serde_json::to_value(&params).unwrap(),
            json!({"path": "/src/app", "scheme": "App"})
        );
    }

    #[test]
    fn older_json_still_reads() {
        let sim: Simulator = serde_json::from_value(
            json!({"udid": "A", "name": "iPhone 17", "runtime": "iOS 26.2", "state": "Booted"}),
        )
        .unwrap();
        assert_eq!(sim.platform, PLATFORM_IOS);
        assert!(!sim.is_android());
        let written = serde_json::to_value(&sim).unwrap();
        assert_eq!(written["platform"], "ios");
        assert!(!sim.physical && sim.node.is_none());
        assert_eq!(written.as_object().unwrap().len(), 5, "{written}");
        let job: JobInfo = serde_json::from_value(json!({
            "id": "1", "kind": "build", "project": "/p", "node": "mac", "title": "App",
            "status": "running", "started_ms": 1, "errors": 0, "warnings": 0
        }))
        .unwrap();
        assert_eq!(job.queued, None);
        let info: NodeInfo = serde_json::from_value(json!({
            "name": "mac", "version": "0.1.0", "protocol_version": 1,
            "os": "macos", "arch": "aarch64", "uptime_ms": 5
        }))
        .unwrap();
        assert!(info.targets.is_empty());
        let run: RunStartParams = serde_json::from_value(json!({"path": "/src/app"})).unwrap();
        assert_eq!(run.target, None);
        assert_eq!(run.device, None);
        let node_run: SimctlRunParams = serde_json::from_value(
            json!({"job_id": "1", "project": "p", "udid": "A", "scheme": "App"}),
        )
        .unwrap();
        assert!(node_run.displays.is_empty());
        assert!(
            !serde_json::to_value(&node_run)
                .unwrap()
                .as_object()
                .unwrap()
                .contains_key("displays")
        );
    }

    #[test]
    fn ui_actions_on_the_wire() {
        let tap = UiAction::Tap {
            target: UiTarget::parse("e4"),
        };
        assert_eq!(
            serde_json::to_value(&tap).unwrap(),
            json!({"action": "tap", "target": {"ref": "e4"}})
        );
        let fill: UiAction = serde_json::from_value(
            json!({"action": "fill", "target": {"text": "Name"}, "text": "Ada"}),
        )
        .unwrap();
        assert_eq!(
            fill,
            UiAction::Fill {
                target: UiTarget::by_text("Name"),
                text: "Ada".into()
            }
        );
        let click: UiTarget =
            serde_json::from_value(json!({"x": 0.5, "y": 0.25, "relative": true})).unwrap();
        assert!(click.is_set());
        assert_eq!(click.to_string(), "50%, 25%");
        let scroll: UiAction =
            serde_json::from_value(json!({"action": "scroll", "direction": "down"})).unwrap();
        assert_eq!(
            scroll,
            UiAction::Scroll {
                target: None,
                direction: "down".into()
            }
        );
        // Anything but e<digits> is text.
        assert_eq!(UiTarget::parse("e"), UiTarget::by_text("e"));
        assert_eq!(UiTarget::parse("edit"), UiTarget::by_text("edit"));
        assert!(!UiTarget::default().is_set());
    }

    #[test]
    fn ui_trees_read_as_lines() {
        let tree: UiTree = serde_json::from_value(json!({
            "app": "dev.rig.HelloRig",
            "screen": {"width": 390.0, "height": 844.0, "scale": 3.0},
            "elements": [
                {"ref": "e1", "role": "text", "label": "Hello, rig!", "value": "", "id": "",
                 "frame": {"x": 100.0, "y": 300.0, "width": 190.0, "height": 40.0}},
                {"ref": "e2", "role": "textfield", "label": "Your name", "value": "Ada",
                 "id": "name", "frame": {"x": 20.0, "y": 400.0, "width": 350.0, "height": 34.0},
                 "focused": true},
                {"ref": "e3", "role": "button", "label": "Send", "value": "", "id": "",
                 "frame": {"x": 20.0, "y": 450.0, "width": 80.0, "height": 44.0},
                 "enabled": false}
            ]
        }))
        .unwrap();
        assert_eq!(
            tree.to_string(),
            "text \"Hello, rig!\" [ref=e1]\n\
             textfield \"Your name\" value=\"Ada\" id=\"name\" [ref=e2] focused\n\
             button \"Send\" [ref=e3] disabled"
        );
        assert!(tree.shows("hello, RIG"));
        assert!(tree.shows("ada"));
        assert!(!tree.shows("Bob"));
        assert!(
            UiTree::default()
                .to_string()
                .contains("no accessibility elements")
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
