//! The agent sessions this `rigd` runs, and when each needs the user.
//!
//! Every session has a watcher task reading its output: bells and
//! notification sequences, and quiet after a burst (see [`crate::attention`]),
//! set its `attention` to `waiting`; its exit sets `done` or `failed`. Each
//! change, and every spawn, exit and discard, is pushed to local clients as
//! `agent.changed` or `agent.removed`.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use rig_agent::{Event, Session, SpawnOptions, Status};
use rig_core::worktree;
use rig_proto::methods::{
    AGENT_DIFF_MAX_PATCH, AgentAttention, AgentChanged, AgentCommitResult, AgentDiffResult,
    AgentIdParams, AgentInfo, AgentMergeResult, AgentPrResult, AgentRemoved, AgentShipInfoResult,
    AgentSpawnParams, AgentStatus,
};
use rig_proto::rpc::RpcError;
use tokio::sync::broadcast;

use crate::attention::{Activity, Scanner, Signal};
use crate::events::Events;

fn failed(e: worktree::WorktreeError) -> RpcError {
    RpcError::failed(e.to_string())
}

fn not_found(id: &str) -> RpcError {
    RpcError::not_found(format!("no agent session `{id}`"))
}

fn now_ms() -> Option<u64> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Finder-launched apps do not inherit a user's shell PATH. Anthropic's
/// native installer uses ~/.local/bin; prefer that exact binary when asked
/// for Claude Code, without altering PATH or resolving arbitrary commands.
fn agent_program(cmd: &str) -> String {
    if cmd == "claude"
        && let Some(path) = std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|home| home.join(".local").join("bin").join("claude"))
        && path.is_file()
        && let Some(path) = path.to_str()
    {
        return path.to_owned();
    }
    cmd.to_owned()
}

/// One session and what `rigd` knows about it.
struct Entry {
    info: AgentInfo,
    session: Session,
    /// The commit the worktree was at when the session started: what
    /// `agent.diff` compares against.
    base: String,
    activity: Activity,
}

impl Entry {
    fn snapshot(&self) -> AgentInfo {
        with_status(&self.info, &self.session)
    }

    /// Sets the attention; true if that changed anything.
    fn set_attention(&mut self, attention: AgentAttention, message: Option<String>) -> bool {
        if self.info.attention == attention && self.info.attention_message == message {
            return false;
        }
        self.info.attention = attention;
        self.info.attention_message = message;
        true
    }
}

/// What the watcher tasks and the request handlers share.
struct Shared {
    entries: Mutex<Vec<Entry>>,
    events: Events,
}

impl Shared {
    fn entries(&self) -> std::sync::MutexGuard<'_, Vec<Entry>> {
        self.entries.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Runs `f` on session `id` and pushes `agent.changed` when it returns
    /// true. `None` if there is no such session.
    fn update<T>(&self, id: &str, f: impl FnOnce(&mut Entry) -> (T, bool)) -> Option<T> {
        let mut entries = self.entries();
        let entry = entries.iter_mut().find(|e| e.info.id == id)?;
        let (value, changed) = f(entry);
        if changed {
            self.events.push::<AgentChanged>(entry.snapshot());
        }
        Some(value)
    }
}

/// Every session started since `rigd` began, running or exited.
pub struct Agents {
    worktrees_root: PathBuf,
    /// Variables of rigd's own that agents do not get.
    remove_env: Vec<String>,
    shared: Arc<Shared>,
    next_id: Mutex<u32>,
}

impl Agents {
    /// New worktrees go under `worktrees_root`; changes are pushed on `events`.
    pub fn new(worktrees_root: PathBuf, events: Events) -> Self {
        Self {
            worktrees_root,
            remove_env: crate::env::agent_env_denylist(),
            shared: Arc::new(Shared {
                entries: Mutex::new(Vec::new()),
                events,
            }),
            next_id: Mutex::new(1),
        }
    }

    /// Creates a worktree and starts the command in it.
    pub async fn spawn(&self, params: AgentSpawnParams) -> Result<AgentInfo, RpcError> {
        if params.cmd.trim().is_empty() {
            return Err(RpcError::invalid_params("cmd is empty"));
        }
        let branch = match &params.branch {
            Some(branch) => branch.clone(),
            None => {
                let prefix = format!("rig/{}-", program_name(&params.cmd));
                worktree::free_branch(params.repo.as_ref(), &prefix, &self.worktrees_root)
                    .await
                    .map_err(|e| RpcError::failed(e.to_string()))?
            }
        };

        // An explicit checkout must never be silently replaced by the HEAD of
        // an existing branch with the requested name.
        let tree = if params.branch.is_none() || params.checkout.is_some() {
            let base = match &params.base {
                Some(base) => base.clone(),
                None => worktree::head(params.repo.as_ref()).await.map_err(failed)?,
            };
            worktree::create_new(params.repo.as_ref(), &branch, &base, &self.worktrees_root).await
        } else {
            worktree::create(
                params.repo.as_ref(),
                &branch,
                params.base.as_deref(),
                &self.worktrees_root,
            )
            .await
        }
        .map_err(failed)?;
        let base = worktree::head(&tree.path)
            .await
            .map_err(|e| RpcError::failed(e.to_string()))?;

        // Taken only now, so a failed spawn does not use up an id.
        let id = {
            let mut next = self.next_id.lock().unwrap_or_else(|p| p.into_inner());
            let id = *next;
            *next += 1;
            id.to_string()
        };

        let session = Session::spawn(SpawnOptions {
            cmd: agent_program(&params.cmd),
            args: params.args.clone(),
            cwd: tree.path.clone(),
            env: vec![
                ("RIG_AGENT_ID".into(), id.clone()),
                (
                    "RIG_WORKTREE".into(),
                    tree.path.to_string_lossy().into_owned(),
                ),
            ],
            remove_env: self.remove_env.clone(),
            cols: params.cols,
            rows: params.rows,
        })
        .map_err(|e| RpcError::failed(e.to_string()))?;

        let info = AgentInfo {
            id,
            cmd: params.cmd,
            args: params.args,
            branch: tree.branch,
            worktree: tree.path.to_string_lossy().into_owned(),
            repo: tree.repo.to_string_lossy().into_owned(),
            status: AgentStatus::Running,
            started_ms: now_ms(),
            attention: AgentAttention::None,
            attention_message: None,
            last_output_ms: None,
        };
        tracing::info!(
            id = info.id,
            cmd = info.cmd,
            branch = info.branch,
            "agent started"
        );
        let (scrollback, _, events) = session.attach();
        let snapshot = {
            let entry = Entry {
                info,
                session,
                base,
                activity: Activity::default(),
            };
            let snapshot = entry.snapshot();
            self.shared.entries().push(entry);
            snapshot
        };
        self.shared.events.push::<AgentChanged>(snapshot.clone());
        tokio::spawn(watch(
            Arc::clone(&self.shared),
            snapshot.id.clone(),
            scrollback,
            events,
        ));
        Ok(snapshot)
    }

    /// Types `data` into session `id`. Clears a `waiting` attention: the
    /// user is answering.
    pub fn input(&self, id: &str, data: &[u8]) -> Result<(), RpcError> {
        let (_, session) = self.get(id)?;
        session
            .write(data)
            .map_err(|e| RpcError::failed(e.to_string()))?;
        self.shared.update(id, |entry| {
            entry.activity.user_action(Instant::now());
            let waiting = entry.info.attention == AgentAttention::Waiting;
            (
                (),
                waiting && entry.set_attention(AgentAttention::None, None),
            )
        });
        Ok(())
    }

    /// Resizes session `id`'s terminal. The redraw that follows is not work.
    pub fn resize(&self, id: &str, cols: u16, rows: u16) -> Result<(), RpcError> {
        let (_, session) = self.get(id)?;
        session
            .resize(cols, rows)
            .map_err(|e| RpcError::failed(e.to_string()))?;
        self.shared.update(id, |entry| {
            entry.activity.user_action(Instant::now());
            ((), false)
        });
        Ok(())
    }

    /// The user has looked at session `id`: its attention clears.
    pub fn seen(&self, id: &str) -> Result<(), RpcError> {
        self.shared
            .update(id, |entry| {
                ((), entry.set_attention(AgentAttention::None, None))
            })
            .ok_or_else(|| not_found(id))
    }

    /// What session `id` changed in its worktree since it started.
    pub async fn diff(&self, id: &str) -> Result<AgentDiffResult, RpcError> {
        let (info, _) = self.get(id)?;
        let base = self
            .shared
            .entries()
            .iter()
            .find(|e| e.info.id == id)
            .map(|e| e.base.clone())
            .ok_or_else(|| not_found(id))?;
        let dir = PathBuf::from(&info.worktree);
        if !dir.is_dir() {
            return Err(RpcError::failed(format!(
                "the worktree {} is gone",
                dir.display()
            )));
        }
        worktree::diff(&dir, &base, AGENT_DIFF_MAX_PATCH)
            .await
            .map_err(|e| RpcError::failed(e.to_string()))
    }

    /// The worktree of session `id`, which must still exist.
    fn worktree_of(&self, id: &str) -> Result<(AgentInfo, Session, PathBuf), RpcError> {
        let (info, session) = self.get(id)?;
        let dir = PathBuf::from(&info.worktree);
        if !dir.is_dir() {
            return Err(RpcError::failed(format!(
                "the worktree {} is gone",
                dir.display()
            )));
        }
        Ok((info, session, dir))
    }

    /// What commit, merge and PR would work with for session `id`.
    pub async fn ship_info(&self, id: &str) -> Result<AgentShipInfoResult, RpcError> {
        let (info, _, dir) = self.worktree_of(id)?;
        let repo = PathBuf::from(&info.repo);
        let into = worktree::current_branch(&repo).await.map_err(failed)?;
        let uncommitted = worktree::uncommitted(&dir, true).await.map_err(failed)?;
        let ahead = match &into {
            Some(into) if *into != info.branch => worktree::ahead(&repo, into, &info.branch)
                .await
                .map_err(failed)?,
            _ => 0,
        };
        Ok(AgentShipInfoResult {
            into,
            uncommitted: uncommitted.len() as u32,
            ahead,
            gh: worktree::find_on_path("gh").is_some(),
        })
    }

    /// Commits everything in session `id`'s worktree; it may be running.
    pub async fn commit(&self, id: &str, message: &str) -> Result<AgentCommitResult, RpcError> {
        let (_, _, dir) = self.worktree_of(id)?;
        let commit = worktree::commit_all(&dir, message).await.map_err(failed)?;
        tracing::info!(id, commit, "agent work committed");
        Ok(AgentCommitResult { commit })
    }

    /// Merges session `id`'s branch into the main checkout's branch.
    pub async fn merge(&self, id: &str) -> Result<AgentMergeResult, RpcError> {
        let (info, _, dir) = self.worktree_of(id)?;
        let result = worktree::merge(info.repo.as_ref(), &dir, &info.branch)
            .await
            .map_err(failed)?;
        tracing::info!(id, ?result, "agent branch merged");
        Ok(result)
    }

    /// Throws session `id`'s work away: its worktree and branch go, and so
    /// does the session. A running agent is stopped only when `kill` is set.
    pub async fn discard(&self, id: &str, kill: bool) -> Result<(), RpcError> {
        let (info, session) = self.get(id)?;
        if info.status == AgentStatus::Running {
            if !kill {
                return Err(RpcError::failed(
                    "the agent is still running; stop it first",
                ));
            }
            session
                .kill()
                .map_err(|e| RpcError::failed(e.to_string()))?;
            // Its folder stays busy until the process has gone.
            for _ in 0..100 {
                if session.status() != Status::Running {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        }
        worktree::remove(info.repo.as_ref(), info.worktree.as_ref(), &info.branch)
            .await
            .map_err(failed)?;
        self.shared.entries().retain(|e| e.info.id != id);
        self.shared
            .events
            .push::<AgentRemoved>(AgentIdParams { id: id.to_owned() });
        tracing::info!(id, branch = info.branch, "agent discarded");
        Ok(())
    }

    /// Pushes session `id`'s branch and opens a pull request with `gh`.
    pub async fn pr(&self, id: &str, title: Option<&str>) -> Result<AgentPrResult, RpcError> {
        let (info, _, dir) = self.worktree_of(id)?;
        let url = worktree::open_pr(&dir, &info.branch, title)
            .await
            .map_err(failed)?;
        Ok(AgentPrResult { url })
    }

    pub fn list(&self) -> Vec<AgentInfo> {
        self.shared.entries().iter().map(Entry::snapshot).collect()
    }

    /// Every session's worktree, running or exited: the folders `build.start`
    /// and `run.start` build as their own checkout.
    pub fn worktrees(&self) -> Vec<PathBuf> {
        self.shared
            .entries()
            .iter()
            .map(|e| PathBuf::from(&e.info.worktree))
            .collect()
    }

    /// The session called `id`, with its current info.
    pub fn get(&self, id: &str) -> Result<(AgentInfo, Session), RpcError> {
        self.shared
            .entries()
            .iter()
            .find(|e| e.info.id == id)
            .map(|e| (e.snapshot(), e.session.clone()))
            .ok_or_else(|| not_found(id))
    }

    /// Ends every running session (when `rigd` stops).
    pub fn kill_all(&self) {
        for entry in self.shared.entries().iter() {
            if let Err(e) = entry.session.kill() {
                tracing::warn!(id = entry.info.id, "cannot stop agent: {e}");
            }
        }
    }
}

/// Follows session `id`'s output until it exits (or is discarded), setting
/// its attention. `scrollback` is what it wrote before `events` began.
async fn watch(
    shared: Arc<Shared>,
    id: String,
    scrollback: Vec<u8>,
    mut events: broadcast::Receiver<Event>,
) {
    let mut scanner = Scanner::default();
    if !scrollback.is_empty() {
        let signals = scanner.feed(&scrollback);
        if shared.update(&id, |entry| output(entry, signals)).is_none() {
            return;
        }
    }
    loop {
        let deadline = match shared.update(&id, |entry| (entry.activity.deadline(), false)) {
            Some(deadline) => deadline,
            None => return, // Discarded.
        };
        let event = match deadline {
            Some(deadline) => tokio::select! {
                event = events.recv() => Some(event),
                () = tokio::time::sleep_until(deadline.into()) => None,
            },
            None => Some(events.recv().await),
        };
        let found = match event {
            // Quiet since the deadline was taken (unless output moved it).
            None => shared.update(&id, |entry| {
                let quiet = entry.activity.went_quiet(Instant::now());
                let changed = quiet && entry.info.attention == AgentAttention::None && {
                    entry.set_attention(AgentAttention::Waiting, None)
                };
                ((), changed)
            }),
            Some(Ok(Event::Output(chunk))) => {
                let signals = scanner.feed(&chunk);
                shared.update(&id, |entry| output(entry, signals))
            }
            // Missed output is still output.
            Some(Err(broadcast::error::RecvError::Lagged(_))) => {
                shared.update(&id, |entry| output(entry, Vec::new()))
            }
            Some(Ok(Event::Exit(code))) => {
                let attention = match code {
                    Some(0) => AgentAttention::Done,
                    Some(_) => AgentAttention::Failed,
                    // Killed: whoever killed it knows.
                    None => AgentAttention::None,
                };
                shared.update(&id, |entry| {
                    entry.set_attention(attention, None);
                    ((), true)
                });
                return;
            }
            Some(Err(broadcast::error::RecvError::Closed)) => return,
        };
        if found.is_none() {
            return;
        }
    }
}

/// The session wrote output with these signals in it.
fn output(entry: &mut Entry, signals: Vec<Signal>) -> ((), bool) {
    let now = Instant::now();
    // A bell right after a key press answers the key (a shell's bell at an
    // empty prompt); a notification sequence is always meant.
    let typing = entry.activity.user_recent(now);
    entry.activity.output(now);
    entry.info.last_output_ms = now_ms();
    let mut changed = false;
    for signal in signals {
        changed |= match signal {
            Signal::Bell if typing => false,
            Signal::Bell => entry.set_attention(AgentAttention::Waiting, None),
            Signal::Notify(text) => {
                let message = (!text.is_empty()).then_some(text);
                entry.set_attention(AgentAttention::Waiting, message)
            }
        };
    }
    ((), changed)
}

pub fn to_proto_status(status: Status) -> AgentStatus {
    match status {
        Status::Running => AgentStatus::Running,
        Status::Exited(code) => AgentStatus::Exited { code },
    }
}

fn with_status(info: &AgentInfo, session: &Session) -> AgentInfo {
    AgentInfo {
        status: to_proto_status(session.status()),
        ..info.clone()
    }
}

/// `claude` for `claude`, `/usr/bin/claude` or `C:\tools\claude.exe`.
fn program_name(cmd: &str) -> String {
    let base = cmd.rsplit(['/', '\\']).next().unwrap_or(cmd);
    let base = base.strip_suffix(".exe").unwrap_or(base);
    let clean: String = base
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    if clean.is_empty() {
        "agent".into()
    } else {
        clean
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn program_names_make_branch_parts() {
        assert_eq!(program_name("claude"), "claude");
        assert_eq!(program_name("/usr/local/bin/codex"), "codex");
        assert_eq!(program_name(r"C:\tools\claude.exe"), "claude");
        assert_eq!(program_name("???"), "agent");
    }
}
