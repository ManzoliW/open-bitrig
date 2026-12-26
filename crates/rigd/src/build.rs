//! Builds, from both ends, and what every job on a machine shares.
//!
//! `build.start` makes a job and picks its machine. When that is a node, it
//! takes a place in the node's queue, syncs the project and asks the node
//! to build with `xcode.build`; the node's `job.*` notifications come back
//! over the link and are relayed to local clients, with diagnostic paths
//! turned into this machine's paths. When it is this machine, the same
//! notifications come from a task here, and the project is built in place.
//!
//! `xcode.build` on a node runs [`rig_apple::Xcode`] in the synced copy and
//! pushes the log as it comes, then the diagnostics, then `job.done`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rig_apple::BuildRequest;
use rig_core::client::Client;
use rig_core::worktree;
use rig_proto::methods::{
    AndroidRun, AndroidRunParams, BuildOptions, BuildStartParams, Diagnostic, JobDiagnostic,
    JobDiagnosticParams, JobDone, JobDoneParams, JobIdParams, JobInfo, JobLog, JobLogParams,
    JobQueued, JobQueuedParams, JobStatus, NotificationMethod, ProjectSchemesParams, QueueEnter,
    QueueEnterParams, RunDisplay, Severity, SimctlRun, SimctlRunParams, SyncRunParams, XcodeBuild,
    XcodeBuildParams, XcodeCancel, XcodeList, XcodeListMethod, XcodeListParams,
};
use rig_proto::rpc::{Notification, RpcError};
use tokio::sync::{mpsc, oneshot};

use crate::android::Asker;
use crate::machines::{self, Machine, Platform};
use crate::principal::{self, Guest};
use crate::queue::{self, Lane, Queue, Ticket};
use crate::{ServerState, android, notification, sim, sync};

/// How long to wait for a machine to confirm a cancelled job ended.
const CANCEL_WAIT: Duration = Duration::from_secs(20);
/// Log lines sent in one `job.log` at most.
const LINES_PER_NOTE: usize = 200;

// ------------------------------------------------------------------- PC

/// The checkout a job uses for `dir`: the agent's or chat's worktree holding it, so an
/// agent's edits are what gets built, else the repository (its main
/// checkout, as `project.open` lists it).
pub(crate) async fn checkout_root(state: &ServerState, dir: &Path) -> Result<PathBuf, RpcError> {
    let mut trees = state.agents.worktrees();
    trees.extend(crate::chat::worktrees(state));
    if let Some(tree) = worktree_holding(&trees, dir) {
        return Ok(tree);
    }
    worktree::repo_root(dir)
        .await
        .map_err(|e| RpcError::failed(e.to_string()))
}

/// The worktree in `trees` that `dir` is in (or is), comparing real paths
/// when the spelling differs.
fn worktree_holding(trees: &[PathBuf], dir: &Path) -> Option<PathBuf> {
    if let Some(tree) = trees.iter().find(|t| dir.starts_with(t)) {
        return Some(tree.clone());
    }
    let real_dir = std::fs::canonicalize(dir).ok()?;
    trees
        .iter()
        .find(|t| std::fs::canonicalize(t).is_ok_and(|real| real_dir.starts_with(real)))
        .cloned()
}

/// The checkout holding `path` (see [`checkout_root`]), and `path` relative
/// to it (`/`-joined, empty for the root).
pub(crate) async fn locate(state: &ServerState, path: &str) -> Result<(PathBuf, String), RpcError> {
    let dir = std::path::absolute(path).map_err(|e| RpcError::invalid_params(e.to_string()))?;
    let root = checkout_root(state, &dir).await?;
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

/// What people call the thing built: the scheme, else the folder's name.
pub(crate) fn job_name(build: &BuildOptions, root: &Path, dir: &str) -> String {
    build.scheme.clone().unwrap_or_else(|| {
        let folder = if dir.is_empty() {
            root.file_name()
        } else {
            Path::new(dir).file_name()
        };
        folder.map_or_else(|| "project".into(), |f| f.to_string_lossy().into_owned())
    })
}

/// [`locate`] for work done on this machine, where a folder outside any
/// repository is fine too: it is its own root.
pub(crate) async fn locate_on(
    state: &ServerState,
    machine: &Machine,
    path: &str,
) -> Result<(PathBuf, String), RpcError> {
    match locate(state, path).await {
        Err(_) if machine.link().is_none() => {
            let dir =
                std::path::absolute(path).map_err(|e| RpcError::invalid_params(e.to_string()))?;
            if dir.is_dir() {
                Ok((dir, String::new()))
            } else {
                Err(RpcError::failed(format!(
                    "{} is not a folder",
                    dir.display()
                )))
            }
        }
        located => located,
    }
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

/// `project.schemes`: `xcodebuild -list` here, or on the node after a sync.
pub async fn schemes(
    state: &Arc<ServerState>,
    params: ProjectSchemesParams,
) -> Result<XcodeList, RpcError> {
    let machine = machines::pick(state, Platform::Ios, params.node.as_deref()).await?;
    let (root, dir) = locate_on(state, &machine, &params.path).await?;
    let Some(client) = machine.link() else {
        return list_schemes(state, &Folders::here(state, &root, &dir)?).await;
    };
    let report = sync_to(state, &root, &machine.name).await?;
    let params = XcodeListParams {
        project: report.project,
        dir,
    };
    machines::call::<XcodeListMethod>(&machine.name, client, params).await
}

/// `build.start`: returns the job at once; the work goes on in a task.
pub async fn start(
    state: &Arc<ServerState>,
    params: BuildStartParams,
) -> Result<JobInfo, RpcError> {
    // Fail now, not in the job, when no machine fits or there is nothing
    // to build.
    let machine = machines::pick(state, Platform::Ios, params.node.as_deref()).await?;
    let (root, dir) = locate_on(state, &machine, &params.path).await?;
    let title = format!(
        "{} ({})",
        job_name(&params.build, &root, &dir),
        params.build.configuration.as_deref().unwrap_or("Debug")
    );
    let (info, cancel) = state.jobs.create(
        "build",
        root.to_string_lossy().into_owned(),
        machine.name.clone(),
        title,
        None,
    );
    let state = Arc::clone(state);
    let id = info.id.clone();
    tokio::spawn(principal::carry(async move {
        let work = Work {
            root,
            dir,
            what: What::Build(params.build),
            hello: String::new(),
        };
        let result = work_on(&state, &id, &machine, work, cancel).await;
        finish(&state, &id, result);
    }));
    Ok(info)
}

/// Ends a job with what its work came to.
pub(crate) fn finish(state: &ServerState, id: &str, result: Result<JobStatus, String>) {
    let (status, error) = match result {
        Ok(status) => (status, None),
        Err(error) => (JobStatus::Failed, Some(error)),
    };
    state.nodes.unroute(id);
    state.jobs.finish(id, status, error);
}

/// What a job asks of its machine.
pub(crate) enum What {
    Build(BuildOptions),
    /// Build, then launch on a simulator (or on every one of `displays`).
    RunIos {
        udid: String,
        displays: Vec<RunDisplay>,
        build: BuildOptions,
    },
    /// Build, then launch on an Android device.
    RunAndroid {
        device: String,
        build: BuildOptions,
    },
}

impl What {
    fn platform(&self) -> Platform {
        match self {
            What::Build(_) | What::RunIos { .. } => Platform::Ios,
            What::RunAndroid { .. } => Platform::Android,
        }
    }
}

pub(crate) struct Work {
    /// The checkout, on this machine.
    pub(crate) root: PathBuf,
    /// The folder to build in it, `/`-joined.
    pub(crate) dir: String,
    pub(crate) what: What,
    /// Said in the log before the machine's own lines.
    pub(crate) hello: String,
}

/// Has `machine` do a job's work, and follows it to its end.
pub(crate) async fn work_on(
    state: &Arc<ServerState>,
    id: &str,
    machine: &Machine,
    work: Work,
    mut cancel: oneshot::Receiver<()>,
) -> Result<JobStatus, String> {
    let node = &machine.name;
    if machine.link().is_none() {
        return work_here(state, id, machine, work, cancel).await;
    }
    // The link may have been renewed since the job was made.
    let (_, client) = state
        .nodes
        .client(Some(node))
        .await
        .map_err(|e| e.message)?;
    let mut notes = state.nodes.route(node, id);
    let mut place = NodePlace::new(&client, id);
    let platform = work.what.platform();
    if !wait_turn(state, id, node, &client, platform, &mut notes, &mut cancel).await? {
        return Ok(JobStatus::Cancelled);
    }
    let Some(report) = sync_for_job(state, id, node, &work.root, &mut cancel).await? else {
        return Ok(JobStatus::Cancelled);
    };
    state.jobs.log(id, work.hello);
    let (job_id, project, dir) = (id.to_owned(), report.project, work.dir);
    match work.what {
        What::Build(build) => {
            let params = XcodeBuildParams {
                job_id,
                project,
                dir,
                build,
            };
            machines::call::<XcodeBuild>(node, &client, params).await
        }
        What::RunIos {
            udid,
            displays,
            build,
        } => {
            let params = SimctlRunParams {
                job_id,
                project,
                dir,
                udid,
                displays,
                build,
            };
            machines::call::<SimctlRun>(node, &client, params).await
        }
        What::RunAndroid { device, build } => {
            let params = AndroidRunParams {
                job_id,
                project,
                dir,
                device,
                build,
            };
            machines::call::<AndroidRun>(node, &client, params).await
        }
    }
    .map_err(|e| e.message)?;
    // The build has the place now; `follow` stops it when asked.
    place.used = true;
    let by = Doer::Node { node, client };
    follow(state, id, &work.root, by, notes, cancel).await
}

async fn work_here(
    state: &Arc<ServerState>,
    id: &str,
    machine: &Machine,
    work: Work,
    cancel: oneshot::Receiver<()>,
) -> Result<JobStatus, String> {
    let folders = Folders::here(state, &work.root, &work.dir).map_err(|e| e.message)?;
    state.jobs.log(id, work.hello);
    let (out, mut sent) = mpsc::unbounded_channel::<String>();
    let out = JobOut {
        out,
        id: id.to_owned(),
        machine: machine.name.clone(),
    };
    let caller = principal::caller();
    let guest = caller.guest();
    let stop = match work.what {
        What::Build(build) => build_in(state, out, &guest, folders, build),
        What::RunIos {
            udid,
            displays,
            build,
        } => sim::run_in(state, out, &guest, folders, udid, displays, build),
        What::RunAndroid { device, build } => {
            let asker = Asker::of(&caller);
            android::run_in(state, out, asker, &guest, folders, device, build)
        }
    }
    .map_err(|e| e.message)?;
    // The same notifications a node would send.
    let (tx, notes) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Some(text) = sent.recv().await {
            let Ok(note) = serde_json::from_str::<Notification>(&text) else {
                continue;
            };
            if tx.send(note).is_err() {
                break;
            }
        }
    });
    let by = Doer::Here { stop: Some(stop) };
    follow(state, id, &work.root, by, notes, cancel).await
}

/// A job's place in a node's queue, given up when the job ends before the
/// node has its build.
struct NodePlace {
    client: Arc<Client>,
    id: String,
    used: bool,
}

impl NodePlace {
    fn new(client: &Arc<Client>, id: &str) -> Self {
        Self {
            client: Arc::clone(client),
            id: id.to_owned(),
            used: false,
        }
    }
}

impl Drop for NodePlace {
    fn drop(&mut self) {
        if self.used || self.client.is_closed() {
            return;
        }
        let client = Arc::clone(&self.client);
        let job_id = std::mem::take(&mut self.id);
        tokio::spawn(async move {
            let _ = client.call::<XcodeCancel>(JobIdParams { job_id }).await;
        });
    }
}

/// Waits for the job's turn on `node`; `false` when it was cancelled
/// meanwhile. An older `rigd` has no queue: its turn is now.
async fn wait_turn(
    state: &ServerState,
    id: &str,
    node: &str,
    client: &Client,
    platform: Platform,
    notes: &mut mpsc::UnboundedReceiver<Notification>,
    cancel: &mut oneshot::Receiver<()>,
) -> Result<bool, String> {
    let enter = client.call::<QueueEnter>(QueueEnterParams {
        job_id: id.to_owned(),
        platform: platform.name().to_owned(),
    });
    // Removing a member cancels their jobs, then cuts their links: the
    // cancel is what the job ends with.
    let entered = tokio::select! {
        biased;
        _ = &mut *cancel => return Ok(false),
        entered = enter => entered,
    };
    match entered {
        Ok(()) => {}
        Err(e) if machines::is_too_old(&e) => return Ok(true),
        Err(e) => return Err(format!("node {node}: {e}")),
    }
    loop {
        tokio::select! {
            biased;
            _ = &mut *cancel => return Ok(false),
            note = notes.recv() => {
                let note = note.ok_or("lost track of the job")?;
                let Some(ahead) = queued(&note) else { continue };
                state.jobs.queued(id, ahead);
                if ahead == 0 {
                    return Ok(true);
                }
                state.jobs.log(id, queue::waiting_line(ahead, node));
            }
            () = client.closed() => return Err(format!("lost the link to {node}")),
        }
    }
}

fn queued(note: &Notification) -> Option<u32> {
    (note.method == JobQueued::NAME)
        .then(|| serde_json::from_value::<JobQueuedParams>(note.params.clone()).ok())
        .flatten()
        .map(|p| p.ahead)
}

/// Syncs `root` to `node` as a job's first step, logging it; `None` when
/// the job was cancelled meanwhile.
pub(crate) async fn sync_for_job(
    state: &Arc<ServerState>,
    id: &str,
    node: &str,
    root: &Path,
    cancel: &mut oneshot::Receiver<()>,
) -> Result<Option<rig_proto::methods::SyncReport>, String> {
    let jobs = &state.jobs;
    jobs.log(id, format!("rig: syncing {} to {node}\n", root.display()));
    let report = tokio::select! {
        biased;
        _ = cancel => return Ok(None),
        report = sync_to(state, root, node) => report.map_err(|e| e.message)?,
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
    Ok(Some(report))
}

/// Who does a job's work, for [`follow`].
enum Doer<'a> {
    Here { stop: Option<oneshot::Sender<()>> },
    Node { node: &'a str, client: Arc<Client> },
}

impl Doer<'_> {
    /// Returns when the link to it drops, which this machine's never does.
    async fn lost(&self) {
        match self {
            Doer::Here { .. } => std::future::pending().await,
            Doer::Node { client, .. } => client.closed().await,
        }
    }

    async fn stop(&mut self, id: &str) {
        match self {
            Doer::Here { stop } => {
                if let Some(stop) = stop.take() {
                    let _ = stop.send(());
                }
            }
            Doer::Node { node, client } => {
                let job_id = id.to_owned();
                if let Err(e) = client.call::<XcodeCancel>(JobIdParams { job_id }).await {
                    tracing::warn!(job = id, "cancel on {node} failed: {e}");
                }
            }
        }
    }
}

/// Relays a job's notifications until `job.done`, passing a cancel on.
async fn follow(
    state: &Arc<ServerState>,
    id: &str,
    root: &Path,
    mut by: Doer<'_>,
    mut notes: mpsc::UnboundedReceiver<Notification>,
    mut cancel: oneshot::Receiver<()>,
) -> Result<JobStatus, String> {
    let from_node = matches!(by, Doer::Node { .. });
    let mut cancelled_at: Option<Instant> = None;
    loop {
        let wait =
            cancelled_at.map_or(Duration::MAX, |at| CANCEL_WAIT.saturating_sub(at.elapsed()));
        tokio::select! {
            biased;
            note = notes.recv() => {
                let Some(note) = note else {
                    return Err("lost track of the job".to_owned());
                };
                if let Some(done) = relay(state, id, root, from_node, note) {
                    return done;
                }
            }
            _ = &mut cancel, if cancelled_at.is_none() => {
                cancelled_at = Some(Instant::now());
                state.jobs.log(id, "rig: cancelling\n".to_owned());
                by.stop(id).await;
            }
            () = by.lost() => {
                let Doer::Node { node, .. } = by else { continue };
                if cancelled_at.is_some() {
                    return Ok(JobStatus::Cancelled);
                }
                return Err(format!("lost the link to {node}"));
            }
            () = tokio::time::sleep(wait), if cancelled_at.is_some() => {
                return Ok(JobStatus::Cancelled);
            }
        }
    }
}

/// Passes one notification on; returns how the job ended at `job.done`.
fn relay(
    state: &ServerState,
    id: &str,
    root: &Path,
    from_node: bool,
    note: Notification,
) -> Option<Result<JobStatus, String>> {
    fn parse<N: NotificationMethod>(note: Notification) -> Option<N::Params> {
        serde_json::from_value(note.params)
            .map_err(|e| tracing::warn!(method = N::NAME, "unreadable job note: {e}"))
            .ok()
    }
    match note.method.as_str() {
        JobLog::NAME => {
            let p = parse::<JobLog>(note)?;
            state.jobs.log(id, p.text);
        }
        JobQueued::NAME => {
            let p = parse::<JobQueued>(note)?;
            state.jobs.queued(id, p.ahead);
        }
        JobDiagnostic::NAME => {
            let mut diagnostic = parse::<JobDiagnostic>(note)?.diagnostic;
            if from_node {
                // Its path is no use here.
                diagnostic.path = None;
            }
            if diagnostic.path.is_none() {
                diagnostic = to_local(diagnostic, root);
            }
            state.jobs.diagnostic(id, diagnostic);
        }
        JobDone::NAME => {
            let p = parse::<JobDone>(note)?;
            return Some(match p.error {
                Some(error) if p.status == JobStatus::Failed => Err(error),
                _ => Ok(p.status),
            });
        }
        other => tracing::debug!(method = other, "ignoring a job note"),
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

// ------------------------------------------------- the machine that builds

/// What this machine is building: its queue, and the folders in use, so
/// two builds of one platform never share one.
#[derive(Default)]
pub struct Busy {
    pub(crate) queue: Queue,
    trees: Mutex<HashSet<(PathBuf, Lane)>>,
}

pub(crate) struct BusyGuard {
    state: Arc<ServerState>,
    key: (PathBuf, Lane),
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.state
            .node_builds
            .trees
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.key);
    }
}

pub(crate) fn xcode(state: &ServerState) -> Result<&rig_apple::Xcode, RpcError> {
    let xcode = state
        .xcode
        .as_ref()
        .ok_or_else(|| RpcError::failed("this machine cannot build Apple apps: it is not a Mac"))?;
    if xcode.is_installed() {
        Ok(xcode)
    } else {
        Err(RpcError::failed(
            "this Mac has no Xcode: install it from the App Store and open it once (if it is \
             installed, choose it with `sudo xcode-select -s /Applications/Xcode.app`)",
        ))
    }
}

/// Where a job's files are on the machine that does it.
pub(crate) struct Folders {
    /// The checkout, or its synced copy.
    pub(crate) root: PathBuf,
    /// The folder to build in `root`, `/`-joined.
    pub(crate) inside: String,
    /// The same, as a path.
    pub(crate) dir: PathBuf,
    /// For derived data and results, outside `root`.
    pub(crate) work: PathBuf,
}

impl Folders {
    /// This machine's own checkout, built in place.
    pub(crate) fn here(state: &ServerState, root: &Path, inside: &str) -> Result<Self, RpcError> {
        let work = state
            .home
            .join("builds")
            .join(rig_core::sync::project_id(root));
        std::fs::create_dir_all(&work)
            .map_err(|e| RpcError::failed(format!("cannot make {}: {e}", work.display())))?;
        Ok(Self {
            root: root.to_owned(),
            inside: inside.to_owned(),
            dir: join(root, inside),
            work,
        })
    }
}

/// `root` with a `/`-joined path below it.
fn join(root: &Path, inside: &str) -> PathBuf {
    inside
        .split('/')
        .filter(|part| !part.is_empty())
        .fold(root.to_owned(), |p, part| p.join(part))
}

/// The synced copy of `project` and the folder `dir` inside it.
pub(crate) fn synced(
    state: &ServerState,
    peer: &str,
    project: &str,
    dir: &str,
) -> Result<Folders, RpcError> {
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
    if !dir.is_empty() {
        rig_core::sync::validate_path(dir).map_err(|e| RpcError::invalid_params(e.to_string()))?;
    }
    Ok(Folders {
        dir: join(&dirs.tree, dir),
        inside: dir.to_owned(),
        root: dirs.tree,
        work: dirs.work,
    })
}

/// `xcode.list` on the node.
pub async fn node_list(
    state: &ServerState,
    peer: &str,
    params: XcodeListParams,
) -> Result<XcodeList, RpcError> {
    list_schemes(state, &synced(state, peer, &params.project, &params.dir)?).await
}

async fn list_schemes(state: &ServerState, folders: &Folders) -> Result<XcodeList, RpcError> {
    xcode(state)?
        .list(&folders.dir)
        .await
        .map_err(|e| RpcError::failed(e.to_string()))
}

/// Marks a folder as being built, until the guard drops.
pub(crate) fn claim(
    state: &Arc<ServerState>,
    root: &Path,
    lane: Lane,
) -> Result<BusyGuard, String> {
    let key = (root.to_owned(), lane);
    let mut trees = state
        .node_builds
        .trees
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    if !trees.insert(key.clone()) {
        return Err(format!("{} is already being built", root.display()));
    }
    Ok(BusyGuard {
        state: Arc::clone(state),
        key,
    })
}

/// What a job says as it goes: `job.*` notifications, to the machine that
/// asked for it, or to [`follow`] on this one.
#[derive(Clone)]
pub(crate) struct JobOut {
    pub(crate) out: mpsc::UnboundedSender<String>,
    pub(crate) id: String,
    /// This machine's name.
    pub(crate) machine: String,
}

impl JobOut {
    pub(crate) fn new(
        state: &ServerState,
        out: mpsc::UnboundedSender<String>,
        job_id: String,
    ) -> Self {
        Self {
            out,
            id: job_id,
            machine: state.name().to_owned(),
        }
    }

    fn send<N: NotificationMethod>(&self, params: N::Params) {
        // Nobody listening any more: the job is being stopped.
        let _ = self.out.send(notification::<N>(params));
    }

    /// `text` is whole lines, each ending in `\n`.
    pub(crate) fn log(&self, text: String) {
        self.send::<JobLog>(JobLogParams {
            job_id: self.id.clone(),
            text,
        });
    }

    /// Runs `work` while sending the lines it logs as `job.log`, in
    /// batches; every line is sent before this returns.
    pub(crate) async fn pump<T>(
        &self,
        lines: mpsc::UnboundedReceiver<String>,
        work: impl std::future::Future<Output = T>,
    ) -> T {
        pump_into(|text| self.log(text), lines, work).await
    }

    /// Sends each diagnostic; returns the error and warning counts.
    pub(crate) fn diagnostics(&self, diagnostics: Vec<Diagnostic>) -> (u32, u32) {
        let errors = count(&diagnostics, Severity::Error);
        let warnings = count(&diagnostics, Severity::Warning);
        for diagnostic in diagnostics {
            self.send::<JobDiagnostic>(JobDiagnosticParams {
                job_id: self.id.clone(),
                diagnostic,
            });
        }
        (errors, warnings)
    }

    pub(crate) fn done(
        &self,
        started: Instant,
        status: JobStatus,
        (errors, warnings): (u32, u32),
        error: Option<String>,
    ) {
        let duration_ms = millis(started);
        tracing::info!(
            job = self.id,
            ?status,
            errors,
            warnings,
            ms = duration_ms,
            error = error.as_deref(),
            "job finished"
        );
        self.send::<JobDone>(JobDoneParams {
            job_id: self.id.clone(),
            status,
            duration_ms,
            errors,
            warnings,
            error,
        });
    }

    /// Waits for `ticket`'s turn, saying so; `false` when the job was
    /// cancelled meanwhile.
    pub(crate) async fn turn(
        &self,
        ticket: &mut Ticket,
        cancel: &mut oneshot::Receiver<()>,
    ) -> bool {
        let turn = ticket.turn(|ahead| {
            self.send::<JobQueued>(JobQueuedParams {
                job_id: self.id.clone(),
                ahead,
            });
            if ahead > 0 {
                self.log(queue::waiting_line(ahead, &self.machine));
            }
        });
        tokio::select! {
            // A cancel wins over a turn that comes with it.
            biased;
            _ = cancel => false,
            () = turn => true,
        }
    }
}

/// `xcode.build` on the node: starts the build and returns its cancel
/// handle. Dropping the handle (the link did) cancels too.
pub fn node_build(
    state: &Arc<ServerState>,
    out: mpsc::UnboundedSender<String>,
    guest: Guest,
    params: XcodeBuildParams,
) -> Result<oneshot::Sender<()>, RpcError> {
    let folders = synced(state, &guest.name, &params.project, &params.dir)?;
    let out = JobOut::new(state, out, params.job_id);
    build_in(state, out, &guest, folders, params.build)
}

/// Builds in `folders` when the job's turn comes, telling `out`.
fn build_in(
    state: &Arc<ServerState>,
    out: JobOut,
    guest: &Guest,
    folders: Folders,
    options: BuildOptions,
) -> Result<oneshot::Sender<()>, RpcError> {
    let xcode = xcode(state)?.clone();
    let limits = queue::limits(state, Lane::Apple);
    let queue = &state.node_builds.queue;
    let mut ticket = queue.take(guest, &out.id, Lane::Apple, limits)?;
    let (cancel, mut cancelled) = oneshot::channel();
    tracing::info!(job = out.id, peer = guest.name, root = %folders.root.display(), "build started");
    let state = Arc::clone(state);
    tokio::spawn(async move {
        let started = Instant::now();
        if !out.turn(&mut ticket, &mut cancelled).await {
            out.done(started, JobStatus::Cancelled, (0, 0), None);
            return;
        }
        let guard = match claim(&state, &folders.root, Lane::Apple) {
            Ok(guard) => guard,
            Err(e) => {
                out.done(started, JobStatus::Failed, (0, 0), Some(e));
                return;
            }
        };
        let request = BuildRequest {
            root: folders.root,
            dir: folders.dir,
            work: folders.work,
            options,
        };
        let (log, lines) = mpsc::unbounded_channel::<String>();
        let outcome = out.pump(lines, xcode.build(request, log, cancelled)).await;
        drop(guard);
        drop(ticket);
        let counts = out.diagnostics(outcome.diagnostics);
        out.done(started, outcome.status, counts, outcome.error);
    });
    Ok(cancel)
}

pub(crate) fn millis(since: Instant) -> u64 {
    u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// Runs `work` while passing the lines it logs to `sink`, in batches of
/// whole lines (each ending in `\n`); every line is passed on before this
/// returns.
pub(crate) async fn pump_into<T>(
    sink: impl Fn(String),
    mut lines: mpsc::UnboundedReceiver<String>,
    work: impl std::future::Future<Output = T>,
) -> T {
    let flush = |batch: &mut Vec<String>| {
        if batch.is_empty() {
            return;
        }
        let mut text = batch.join("\n");
        text.push('\n');
        batch.clear();
        sink(text);
    };
    tokio::pin!(work);
    let mut batch = Vec::new();
    let mut open = true;
    let result = loop {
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
            result = &mut work => break result,
        }
    };
    while let Ok(line) = lines.try_recv() {
        batch.push(line);
        if batch.len() >= LINES_PER_NOTE {
            flush(&mut batch);
        }
    }
    flush(&mut batch);
    result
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
    fn a_folder_in_an_agent_worktree_builds_that_worktree() {
        let base = tempfile::tempdir().unwrap();
        let a = base.path().join("repo-1").join("rig").join("claude-1");
        let b = base.path().join("repo-1").join("rig").join("claude-10");
        std::fs::create_dir_all(a.join("ios")).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let trees = [a.clone(), b.clone()];
        assert_eq!(worktree_holding(&trees, &a.join("ios")), Some(a.clone()));
        assert_eq!(worktree_holding(&trees, &a), Some(a.clone()));
        // Whole components only: `claude-10` is not inside `claude-1`.
        assert_eq!(worktree_holding(&trees, &b), Some(b.clone()));
        assert_eq!(worktree_holding(&trees, base.path()), None);
        // The same folder spelled with `..` still matches.
        let spelled = a.join("ios").join("..").join("ios");
        assert_eq!(worktree_holding(&trees, &spelled), Some(a));
    }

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
