//! Builds, from both ends.
//!
//! On the PC, `build.start` makes a job, syncs the project to a node and
//! asks it to build with `xcode.build`; the node's `job.*` notifications come
//! back over the node link and are relayed to local clients, with
//! diagnostic paths turned into this machine's paths.
//!
//! On the node (the Mac), `xcode.build` runs [`rig_apple::Xcode`] in the
//! synced copy and pushes the log as it comes, then the diagnostics, then
//! `job.done`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rig_apple::BuildRequest;
use rig_core::worktree;
use rig_proto::methods::{
    BuildStartParams, Diagnostic, JobDiagnostic, JobDiagnosticParams, JobDone, JobDoneParams,
    JobIdParams, JobInfo, JobLog, JobLogParams, JobStatus, NotificationMethod,
    ProjectSchemesParams, Severity, SyncRunParams, XcodeBuild, XcodeBuildParams, XcodeCancel,
    XcodeList, XcodeListMethod, XcodeListParams,
};
use rig_proto::rpc::{Notification, RpcError};
use tokio::sync::{mpsc, oneshot};

use crate::{ServerState, notification, sync};

/// How long to wait for a node to confirm a cancelled build ended.
const CANCEL_WAIT: Duration = Duration::from_secs(20);
/// Log lines sent in one `job.log` at most.
const LINES_PER_NOTE: usize = 200;

// ------------------------------------------------------------------- PC

/// The repository holding `path`, and `path` relative to it (`/`-joined,
/// empty for the root).
async fn locate(path: &str) -> Result<(PathBuf, String), RpcError> {
    let dir = std::path::absolute(path).map_err(|e| RpcError::invalid_params(e.to_string()))?;
    let root = worktree::repo_root(&dir)
        .await
        .map_err(|e| RpcError::failed(e.to_string()))?;
    let relative = dir.strip_prefix(&root).map(Path::to_owned).or_else(|_| {
        // Spelled differently (a symlink, a drive letter's case): compare
        // the real paths.
        let real = |p: &Path| std::fs::canonicalize(p).map_err(|e| e.to_string());
        real(&dir)?
            .strip_prefix(real(&root)?)
            .map(Path::to_owned)
            .map_err(|_| format!("{} is not inside {}", dir.display(), root.display()))
    });
    let relative = relative.map_err(RpcError::failed)?;
    let parts: Vec<String> = relative
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    Ok((root, parts.join("/")))
}

async fn sync_to(
    state: &Arc<ServerState>,
    root: &Path,
    node: &str,
) -> Result<rig_proto::methods::SyncReport, RpcError> {
    sync::run(
        state,
        SyncRunParams {
            path: root.to_string_lossy().into_owned(),
            node: Some(node.to_owned()),
        },
    )
    .await
}

/// `project.schemes`: sync, then `xcodebuild -list` on the node.
pub async fn schemes(
    state: &Arc<ServerState>,
    params: ProjectSchemesParams,
) -> Result<XcodeList, RpcError> {
    let (node, client) = state.nodes.client(params.node.as_deref())?;
    let (root, dir) = locate(&params.path).await?;
    let report = sync_to(state, &root, &node).await?;
    client
        .call::<XcodeListMethod>(XcodeListParams {
            project: report.project,
            dir,
        })
        .await
        .map_err(|e| RpcError::failed(format!("node {node}: {e}")))
}

/// `build.start`: returns the job at once; the work goes on in a task.
pub async fn start(
    state: &Arc<ServerState>,
    params: BuildStartParams,
) -> Result<JobInfo, RpcError> {
    // Fail now, not in the job, when there is no node or no repository.
    let (node, _) = state.nodes.client(params.node.as_deref())?;
    let (root, dir) = locate(&params.path).await?;
    let name = params.build.scheme.clone().unwrap_or_else(|| {
        let folder = if dir.is_empty() {
            root.file_name()
        } else {
            Path::new(&dir).file_name()
        };
        folder.map_or_else(|| "project".into(), |f| f.to_string_lossy().into_owned())
    });
    let title = format!(
        "{name} ({})",
        params.build.configuration.as_deref().unwrap_or("Debug")
    );
    let (info, cancel) = state.jobs.create(
        "build",
        root.to_string_lossy().into_owned(),
        node.clone(),
        title,
    );
    let state = Arc::clone(state);
    let id = info.id.clone();
    tokio::spawn(async move {
        let (status, error) = match run(&state, &id, &node, &root, dir, params, cancel).await {
            Ok(status) => (status, None),
            Err(error) => (JobStatus::Failed, Some(error)),
        };
        state.nodes.unroute(&id);
        state.jobs.finish(&id, status, error);
    });
    Ok(info)
}

async fn run(
    state: &Arc<ServerState>,
    id: &str,
    node: &str,
    root: &Path,
    dir: String,
    params: BuildStartParams,
    mut cancel: oneshot::Receiver<()>,
) -> Result<JobStatus, String> {
    let jobs = &state.jobs;
    jobs.log(id, format!("rig: syncing {} to {node}\n", root.display()));
    let report = tokio::select! {
        report = sync_to(state, root, node) => report.map_err(|e| e.message)?,
        _ = &mut cancel => return Ok(JobStatus::Cancelled),
    };
    jobs.log(
        id,
        format!(
            "rig: synced in {} ms: {} sent, {} deleted, {} files in all\n",
            report.duration_ms,
            report.sent.len(),
            report.deleted.len(),
            report.files
        ),
    );

    let (_, client) = state.nodes.client(Some(node)).map_err(|e| e.message)?;
    let mut notes = state.nodes.route(id);
    client
        .call::<XcodeBuild>(XcodeBuildParams {
            job_id: id.to_owned(),
            project: report.project,
            dir,
            build: params.build,
        })
        .await
        .map_err(|e| format!("node {node}: {e}"))?;

    let mut cancelled_at: Option<Instant> = None;
    loop {
        let wait =
            cancelled_at.map_or(Duration::MAX, |at| CANCEL_WAIT.saturating_sub(at.elapsed()));
        tokio::select! {
            note = notes.recv() => {
                let Some(note) = note else {
                    return Err("lost track of the build".to_owned());
                };
                if let Some(done) = relay(state, id, root, note) {
                    return Ok(done);
                }
            }
            () = client.closed() => {
                return Err(format!("lost the link to {node} during the build"));
            }
            _ = &mut cancel, if cancelled_at.is_none() => {
                cancelled_at = Some(Instant::now());
                jobs.log(id, "rig: cancelling\n".to_owned());
                if let Err(e) = client.call::<XcodeCancel>(JobIdParams { job_id: id.to_owned() }).await {
                    tracing::warn!(job = id, "cancel on {node} failed: {e}");
                }
            }
            () = tokio::time::sleep(wait), if cancelled_at.is_some() => {
                return Ok(JobStatus::Cancelled);
            }
        }
    }
}

/// Passes one node notification on; returns the status at `job.done`.
fn relay(state: &ServerState, id: &str, root: &Path, note: Notification) -> Option<JobStatus> {
    fn parse<N: NotificationMethod>(note: Notification) -> Option<N::Params> {
        serde_json::from_value(note.params)
            .map_err(|e| tracing::warn!(method = N::NAME, "unreadable from node: {e}"))
            .ok()
    }
    match note.method.as_str() {
        JobLog::NAME => {
            let p = parse::<JobLog>(note)?;
            state.jobs.log(id, p.text);
        }
        JobDiagnostic::NAME => {
            let p = parse::<JobDiagnostic>(note)?;
            state.jobs.diagnostic(id, to_local(p.diagnostic, root));
        }
        JobDone::NAME => {
            let p = parse::<JobDone>(note)?;
            if let Some(error) = p.error {
                state.jobs.log(id, format!("rig: {error}\n"));
            }
            return Some(p.status);
        }
        other => tracing::debug!(method = other, "ignoring a node notification"),
    }
    None
}

/// A path relative to the project becomes this machine's path too.
fn to_local(mut diagnostic: Diagnostic, root: &Path) -> Diagnostic {
    if let Some(file) = &diagnostic.file
        && rig_core::sync::validate_path(file).is_ok()
    {
        let path = file
            .split('/')
            .fold(root.to_owned(), |p, part| p.join(part));
        diagnostic.path = Some(path.to_string_lossy().into_owned());
    }
    diagnostic
}

// ----------------------------------------------------------------- node

/// Projects being built on this node, so two builds never share one copy.
#[derive(Default)]
pub struct Busy(Mutex<HashSet<PathBuf>>);

struct BusyGuard {
    state: Arc<ServerState>,
    tree: PathBuf,
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.state
            .node_builds
            .0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.tree);
    }
}

fn xcode(state: &ServerState) -> Result<&rig_apple::Xcode, RpcError> {
    state
        .xcode
        .as_ref()
        .ok_or_else(|| RpcError::failed("this machine cannot build Apple apps: it is not a Mac"))
}

/// The synced copy of `project` and the folder `dir` inside it.
fn synced(
    state: &ServerState,
    peer: &str,
    project: &str,
    dir: &str,
) -> Result<(rig_core::sync::ProjectDirs, PathBuf), RpcError> {
    let peer = rig_core::sync::peer_folder(peer);
    let dirs = state
        .sync_store
        .dirs(&peer, project)
        .map_err(|e| RpcError::invalid_params(e.to_string()))?;
    if !dirs.tree.is_dir() {
        return Err(RpcError::failed(format!(
            "{project} has not been synced to this node"
        )));
    }
    let folder = if dir.is_empty() {
        dirs.tree.clone()
    } else {
        rig_core::sync::validate_path(dir).map_err(|e| RpcError::invalid_params(e.to_string()))?;
        dir.split('/')
            .fold(dirs.tree.clone(), |p, part| p.join(part))
    };
    Ok((dirs, folder))
}

/// `xcode.list` on the node.
pub async fn node_list(
    state: &ServerState,
    peer: &str,
    params: XcodeListParams,
) -> Result<XcodeList, RpcError> {
    let xcode = xcode(state)?;
    let (_, folder) = synced(state, peer, &params.project, &params.dir)?;
    xcode
        .list(&folder)
        .await
        .map_err(|e| RpcError::failed(e.to_string()))
}

/// `xcode.build` on the node: starts the build and returns its cancel
/// handle. Dropping the handle (the PC disconnected) cancels too.
pub fn node_build(
    state: &Arc<ServerState>,
    out: mpsc::UnboundedSender<String>,
    peer: &str,
    params: XcodeBuildParams,
) -> Result<oneshot::Sender<()>, RpcError> {
    let xcode = xcode(state)?.clone();
    let (dirs, folder) = synced(state, peer, &params.project, &params.dir)?;
    {
        let mut busy = state
            .node_builds
            .0
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if !busy.insert(dirs.tree.clone()) {
            return Err(RpcError::failed(format!(
                "{} is already being built",
                params.project
            )));
        }
    }
    let guard = BusyGuard {
        state: Arc::clone(state),
        tree: dirs.tree.clone(),
    };
    let request = BuildRequest {
        root: dirs.tree,
        dir: folder,
        work: dirs.work,
        options: params.build,
    };
    let (cancel, cancelled) = oneshot::channel();
    let job_id = params.job_id;
    tracing::info!(
        job = job_id,
        peer,
        project = params.project,
        "build started"
    );
    tokio::spawn(async move {
        let _guard = guard;
        let started = Instant::now();
        let (log, mut lines) = mpsc::unbounded_channel::<String>();
        let build = xcode.build(request, log, cancelled);
        tokio::pin!(build);
        let send = |text: String| {
            let _ = out.send(text);
        };
        let flush = |batch: &mut Vec<String>| {
            if batch.is_empty() {
                return;
            }
            let mut text = batch.join("\n");
            text.push('\n');
            batch.clear();
            send(notification::<JobLog>(JobLogParams {
                job_id: job_id.clone(),
                text,
            }));
        };
        let mut batch = Vec::new();
        let mut open = true;
        let outcome = loop {
            tokio::select! {
                // Log lines first, so none arrive after `job.done`.
                biased;
                line = lines.recv(), if open => {
                    if let Some(line) = line {
                        batch.push(line);
                        while batch.len() < LINES_PER_NOTE {
                            match lines.try_recv() {
                                Ok(line) => batch.push(line),
                                Err(_) => break,
                            }
                        }
                        flush(&mut batch);
                    } else {
                        open = false;
                    }
                }
                outcome = &mut build => break outcome,
            }
        };
        while let Ok(line) = lines.try_recv() {
            batch.push(line);
            if batch.len() >= LINES_PER_NOTE {
                flush(&mut batch);
            }
        }
        flush(&mut batch);

        let errors = count(&outcome.diagnostics, Severity::Error);
        let warnings = count(&outcome.diagnostics, Severity::Warning);
        for diagnostic in outcome.diagnostics {
            send(notification::<JobDiagnostic>(JobDiagnosticParams {
                job_id: job_id.clone(),
                diagnostic,
            }));
        }
        let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        tracing::info!(job = job_id, status = ?outcome.status, errors, warnings, ms = duration_ms, "build finished");
        send(notification::<JobDone>(JobDoneParams {
            job_id,
            status: outcome.status,
            duration_ms,
            errors,
            warnings,
            error: outcome.error,
        }));
    });
    Ok(cancel)
}

fn count(diagnostics: &[Diagnostic], severity: Severity) -> u32 {
    let n = diagnostics
        .iter()
        .filter(|d| d.severity == severity)
        .count();
    u32::try_from(n).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_paths_become_local_paths() {
        let root = Path::new("projects").join("app");
        let d = Diagnostic {
            severity: Severity::Error,
            message: "x".into(),
            file: Some("Sources/App/View.swift".into()),
            path: None,
            line: Some(12),
            column: Some(5),
            category: None,
        };
        let local = to_local(d.clone(), &root);
        let expected = root.join("Sources").join("App").join("View.swift");
        assert_eq!(local.path.as_deref(), Some(&*expected.to_string_lossy()));
        let outside = Diagnostic {
            file: Some("/Applications/Xcode.app/x.h".into()),
            ..d
        };
        assert_eq!(to_local(outside, &root).path, None);
    }
}
