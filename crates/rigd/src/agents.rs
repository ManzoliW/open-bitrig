//! The agent sessions this `rigd` runs.

use std::path::PathBuf;
use std::sync::Mutex;

use rig_agent::{Session, SpawnOptions, Status};
use rig_core::worktree;
use rig_proto::methods::{
    AGENT_DIFF_MAX_PATCH, AgentCommitResult, AgentDiffResult, AgentInfo, AgentMergeResult,
    AgentPrResult, AgentShipInfoResult, AgentSpawnParams, AgentStatus,
};
use rig_proto::rpc::RpcError;

fn failed(e: worktree::WorktreeError) -> RpcError {
    RpcError::failed(e.to_string())
}

/// Every session started since `rigd` began, running or exited.
pub struct Agents {
    worktrees_root: PathBuf,
    /// Variables of rigd's own that agents do not get.
    remove_env: Vec<String>,
    sessions: Mutex<Vec<(AgentInfo, Session)>>,
    /// The commit each session's worktree was at when it started, by id:
    /// what `agent.diff` compares against.
    bases: Mutex<std::collections::HashMap<String, String>>,
    next_id: Mutex<u32>,
}

impl Agents {
    /// New worktrees go under `worktrees_root`.
    pub fn new(worktrees_root: PathBuf) -> Self {
        Self {
            worktrees_root,
            remove_env: crate::env::agent_env_denylist(),
            sessions: Mutex::new(Vec::new()),
            bases: Mutex::new(Default::default()),
            next_id: Mutex::new(1),
        }
    }

    fn sessions(&self) -> std::sync::MutexGuard<'_, Vec<(AgentInfo, Session)>> {
        self.sessions.lock().unwrap_or_else(|p| p.into_inner())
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

        let tree = worktree::create(
            params.repo.as_ref(),
            &branch,
            params.base.as_deref(),
            &self.worktrees_root,
        )
        .await
        .map_err(|e| RpcError::failed(e.to_string()))?;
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
            cmd: params.cmd.clone(),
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
            started_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .ok()
                .map(|d| d.as_millis() as u64),
        };
        tracing::info!(
            id = info.id,
            cmd = info.cmd,
            branch = info.branch,
            "agent started"
        );
        self.bases
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(info.id.clone(), base);
        self.sessions().push((info.clone(), session));
        Ok(info)
    }

    /// What session `id` changed in its worktree since it started.
    pub async fn diff(&self, id: &str) -> Result<AgentDiffResult, RpcError> {
        let (info, _) = self.get(id)?;
        let base = self
            .bases
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(id)
            .cloned()
            .ok_or_else(|| RpcError::not_found(format!("no agent session `{id}`")))?;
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
        self.sessions().retain(|(i, _)| i.id != id);
        self.bases
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(id);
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
        self.sessions()
            .iter()
            .map(|(info, session)| with_status(info, session))
            .collect()
    }

    /// Every session's worktree, running or exited: the folders `build.start`
    /// and `run.start` build as their own checkout.
    pub fn worktrees(&self) -> Vec<PathBuf> {
        self.sessions()
            .iter()
            .map(|(info, _)| PathBuf::from(&info.worktree))
            .collect()
    }

    /// The session called `id`, with its current info.
    pub fn get(&self, id: &str) -> Result<(AgentInfo, Session), RpcError> {
        self.sessions()
            .iter()
            .find(|(info, _)| info.id == id)
            .map(|(info, session)| (with_status(info, session), session.clone()))
            .ok_or_else(|| RpcError::not_found(format!("no agent session `{id}`")))
    }

    /// Ends every running session (when `rigd` stops).
    pub fn kill_all(&self) {
        for (info, session) in self.sessions().iter() {
            if let Err(e) = session.kill() {
                tracing::warn!(id = info.id, "cannot stop agent: {e}");
            }
        }
    }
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
