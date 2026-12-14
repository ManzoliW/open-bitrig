//! Simulators and runs, from both ends.
//!
//! On the PC, `sim.*` picks a simulator from the node's list and passes the
//! call on as `simctl.*`; `run.start` makes a job that syncs, then asks the
//! node to build, install and launch with `simctl.run`, and relays its
//! `job.*` notifications like a build. Screen streams come back from the
//! node as binary frames, which the PC re-tags with the local client's
//! stream id.
//!
//! On the node, `simctl.run` builds for the simulator while it boots, then
//! launches the app and sends its output as the job's log until it exits or
//! is stopped; `simctl.stream.start` takes screenshots in a loop.
//!
//! When the simulator named is one of this machine's Android devices, or the
//! run's target is Android, the work stays on this machine (`android.rs`),
//! with the same jobs, run bookkeeping and screen loop.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use rig_apple::{BuildOutcome, BuildRequest, ImageType, LaunchRequest, sim};
use rig_core::client::Client;
use rig_proto::frame::{FrameHeader, FrameKind, encode_frame};
use rig_proto::methods::{
    BuildOptions, JobDone, JobDoneParams, JobInfo, JobStatus, NodeParams, PLATFORM_ANDROID,
    PLATFORM_IOS, RunStartParams, Screenshot, SimParams, SimStream, SimctlBoot, SimctlList,
    SimctlRun, SimctlRunParams, SimctlScreenshot, SimctlStreamParams, SimctlStreamStart,
    SimctlStreamStop, Simulator, StreamParams, TARGET_IOS_SIM, UdidParams,
};
use rig_proto::rpc::RpcError;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::build::{self, millis, pump, send_diagnostics};
use crate::nodes::Nodes;
use crate::{ServerState, android, notification};

/// Time between screenshots: 5 frames a second at best.
const FRAME_INTERVAL: Duration = Duration::from_millis(200);
/// An unchanged screen is sent again this often, in case a frame was
/// dropped on the way.
const REFRESH: Duration = Duration::from_secs(2);
/// Wait after a failed screenshot (the simulator may still be booting).
const RETRY: Duration = Duration::from_secs(1);
/// How long a new run waits for the earlier run of its project to stop.
const REPLACE_WAIT: Duration = Duration::from_secs(30);

fn failed(e: impl ToString) -> RpcError {
    RpcError::failed(e.to_string())
}

// ------------------------------------------------------------------- PC

/// The running `run` job of each project on each node.
#[derive(Default)]
pub struct Runs(Mutex<HashMap<(PathBuf, String), String>>);

impl Runs {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<(PathBuf, String), String>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
}

async fn node_sims(node: &str, client: &Client) -> Result<Vec<Simulator>, RpcError> {
    client
        .call::<SimctlList>(())
        .await
        .map_err(|e| failed(format!("node {node}: {e}")))
}

/// `sim.list`: the node's iOS simulators, then this machine's Android
/// devices, as `params.platform` and what is there allow.
pub async fn list(state: &ServerState, params: NodeParams) -> Result<Vec<Simulator>, RpcError> {
    let platform = params.platform.as_deref();
    if let Some(other) = platform.filter(|p| ![PLATFORM_IOS, PLATFORM_ANDROID].contains(p)) {
        return Err(RpcError::invalid_params(format!(
            "unknown platform {other}; use {PLATFORM_IOS} or {PLATFORM_ANDROID}"
        )));
    }
    let this_machine = params.node.as_deref() == Some(state.name());
    let android = platform != Some(PLATFORM_IOS)
        && state.android.is_some()
        && (params.node.is_none() || this_machine);
    let ios = platform != Some(PLATFORM_ANDROID)
        && !(this_machine && state.android.is_some())
        // Without a Mac or an SDK, say how to pair a Mac.
        && (params.node.is_some() || !state.nodes.is_empty() || !android);
    let mut sims = Vec::new();
    if ios {
        let (node, client) = state.nodes.client(params.node.as_deref())?;
        sims = node_sims(&node, &client).await?;
    }
    if android || platform == Some(PLATFORM_ANDROID) {
        sims.extend(android::list(state).await?);
    }
    Ok(sims)
}

/// `sim.boot`: the simulator named, or the one `run.start` would pick.
pub async fn boot(state: &ServerState, params: SimParams) -> Result<Simulator, RpcError> {
    if android::is_local(state, params.node.as_deref(), params.simulator.as_deref()).await {
        return android::boot(state, params.simulator.as_deref()).await;
    }
    let (node, client) = state.nodes.client(params.node.as_deref())?;
    let sims = node_sims(&node, &client).await?;
    let mut chosen = sim::choose_for_run(&sims, params.simulator.as_deref()).map_err(failed)?;
    client
        .call::<SimctlBoot>(UdidParams {
            udid: chosen.udid.clone(),
        })
        .await
        .map_err(|e| failed(format!("node {node}: {e}")))?;
    "Booted".clone_into(&mut chosen.state);
    Ok(chosen)
}

async fn looked_at(
    state: &ServerState,
    params: &SimParams,
) -> Result<(String, Arc<Client>, Simulator), RpcError> {
    let (node, client) = state.nodes.client(params.node.as_deref())?;
    let sims = node_sims(&node, &client).await?;
    let chosen = sim::choose_booted(&sims, params.simulator.as_deref()).map_err(failed)?;
    Ok((node, client, chosen))
}

/// `sim.screenshot`.
pub async fn screenshot(state: &ServerState, params: SimParams) -> Result<Screenshot, RpcError> {
    if android::is_local(state, params.node.as_deref(), params.simulator.as_deref()).await {
        return android::screenshot(state, params.simulator.as_deref()).await;
    }
    let (node, client, simulator) = looked_at(state, &params).await?;
    let png = client
        .call::<SimctlScreenshot>(UdidParams {
            udid: simulator.udid.clone(),
        })
        .await
        .map_err(|e| failed(format!("node {node}: {e}")))?;
    Ok(Screenshot { simulator, png })
}

/// Stream ids this PC gives nodes; unique while `rigd` runs.
static NODE_STREAMS: AtomicU32 = AtomicU32::new(1);

/// Stops a node's stream when the local stream ends, however it ends.
struct NodeStream {
    nodes: Arc<Nodes>,
    node: String,
    client: Arc<Client>,
    stream: u32,
}

impl Drop for NodeStream {
    fn drop(&mut self) {
        self.nodes.unroute_stream(&self.node, self.stream);
        let client = Arc::clone(&self.client);
        let stream = self.stream;
        tokio::spawn(async move {
            let _ = client
                .call::<SimctlStreamStop>(StreamParams { stream })
                .await;
        });
    }
}

/// `sim.stream.start`: frames go to `frames` tagged `local_id`. Returns
/// the task sending them; aborting it stops the stream on the node too.
pub async fn stream_start(
    state: &ServerState,
    params: SimParams,
    frames: mpsc::Sender<Vec<u8>>,
    local_id: u32,
) -> Result<(SimStream, JoinHandle<()>), RpcError> {
    if android::is_local(state, params.node.as_deref(), params.simulator.as_deref()).await {
        return android::stream_start(state, params.simulator.as_deref(), frames, local_id).await;
    }
    let (node, client) = state.nodes.client(params.node.as_deref())?;
    let sims = node_sims(&node, &client).await?;
    // A stream may start while the app's simulator is still booting, so
    // any simulator named is fine.
    let simulator = sim::choose_booted(&sims, params.simulator.as_deref()).map_err(failed)?;
    let stream = NODE_STREAMS.fetch_add(1, Ordering::Relaxed);
    let mut payloads = state.nodes.route_stream(&node, stream);
    let guard = NodeStream {
        nodes: Arc::clone(&state.nodes),
        node: node.clone(),
        client: Arc::clone(&client),
        stream,
    };
    client
        .call::<SimctlStreamStart>(SimctlStreamParams {
            udid: simulator.udid.clone(),
            stream,
        })
        .await
        .map_err(|e| failed(format!("node {node}: {e}")))?;
    let task = tokio::spawn(async move {
        let guard = guard;
        let mut sequence = 0;
        loop {
            tokio::select! {
                payload = payloads.recv() => {
                    let Some(payload) = payload else { break };
                    let header = FrameHeader {
                        kind: FrameKind::SimFrame,
                        stream_id: local_id,
                        sequence,
                    };
                    sequence += 1;
                    match frames.try_send(encode_frame(&header, &payload)) {
                        Ok(()) | Err(mpsc::error::TrySendError::Full(_)) => {}
                        Err(mpsc::error::TrySendError::Closed(_)) => break,
                    }
                }
                () = guard.client.closed() => break,
            }
        }
    });
    Ok((
        SimStream {
            stream: local_id,
            simulator,
        },
        task,
    ))
}

/// `run.start`: returns the job at once; the work goes on in a task.
pub async fn run_start(
    state: &Arc<ServerState>,
    params: RunStartParams,
) -> Result<JobInfo, RpcError> {
    let target = android::run_target(state, &params).await?;
    if target != TARGET_IOS_SIM {
        return android::run_start(state, params, target).await;
    }
    let (node, client) = state.nodes.client(params.node.as_deref())?;
    let (root, dir) = build::locate(state, &params.path).await?;
    let sims = node_sims(&node, &client).await?;
    let simulator = sim::choose_for_run(&sims, params.simulator.as_deref()).map_err(failed)?;
    let title = format!(
        "{} on {}",
        build::job_name(&params.build, &root, &dir),
        simulator.name
    );
    let (info, cancel) = state.jobs.create(
        "run",
        root.to_string_lossy().into_owned(),
        node.clone(),
        title,
        Some(simulator.clone()),
    );
    let key = (root.clone(), node.clone());
    let mut build = params.build;
    build.destination = None;
    spawn_run(
        state,
        &info,
        key,
        cancel,
        move |state, id, cancel| async move {
            run(&state, &id, &node, &root, dir, &simulator, build, cancel).await
        },
    );
    Ok(info)
}

/// Makes job `info` the run of its project on its node (the `key`), then
/// does `work` in a task, once the earlier run of that project has
/// stopped, and finishes the job with what `work` returns. iOS and Android
/// runs share this.
pub(crate) fn spawn_run<W, F>(
    state: &Arc<ServerState>,
    info: &JobInfo,
    key: (PathBuf, String),
    cancel: oneshot::Receiver<()>,
    work: W,
) where
    W: FnOnce(Arc<ServerState>, String, oneshot::Receiver<()>) -> F + Send + 'static,
    F: std::future::Future<Output = Result<JobStatus, String>> + Send + 'static,
{
    let previous = state.runs.lock().insert(key.clone(), info.id.clone());
    let state = Arc::clone(state);
    let id = info.id.clone();
    tokio::spawn(async move {
        if let Some(previous) = previous {
            replace(&state, &id, &previous).await;
        }
        let result = work(Arc::clone(&state), id.clone(), cancel).await;
        let (status, error) = match result {
            Ok(status) => (status, None),
            Err(error) => (JobStatus::Failed, Some(error)),
        };
        state.nodes.unroute(&id);
        state.jobs.finish(&id, status, error);
        let mut runs = state.runs.lock();
        if runs.get(&key) == Some(&id) {
            runs.remove(&key);
        }
    });
}

/// Stops the earlier run of the same project and waits for it to end.
async fn replace(state: &ServerState, id: &str, previous: &str) {
    let running = |job: &str| {
        state
            .jobs
            .get(job)
            .is_ok_and(|d| !d.info.status.is_finished())
    };
    if !running(previous) {
        return;
    }
    state.jobs.log(
        id,
        format!("rig: stopping the earlier run (job {previous})\n"),
    );
    let _ = state.jobs.cancel(previous);
    let started = Instant::now();
    while running(previous) && started.elapsed() < REPLACE_WAIT {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[allow(clippy::too_many_arguments)]
async fn run(
    state: &Arc<ServerState>,
    id: &str,
    node: &str,
    root: &Path,
    dir: String,
    simulator: &Simulator,
    build: BuildOptions,
    mut cancel: oneshot::Receiver<()>,
) -> Result<JobStatus, String> {
    let Some(report) = build::sync_for_job(state, id, node, root, &mut cancel).await? else {
        return Ok(JobStatus::Cancelled);
    };
    let (_, client) = state.nodes.client(Some(node)).map_err(|e| e.message)?;
    state.jobs.log(
        id,
        format!(
            "rig: running on {} ({}, {})\n",
            simulator.name, simulator.runtime, simulator.udid
        ),
    );
    let notes = state.nodes.route(id);
    client
        .call::<SimctlRun>(SimctlRunParams {
            job_id: id.to_owned(),
            project: report.project,
            dir,
            udid: simulator.udid.clone(),
            build,
        })
        .await
        .map_err(|e| format!("node {node}: {e}"))?;
    build::follow(state, id, node, root, &client, notes, cancel).await
}

// ----------------------------------------------------------------- node

/// `simctl.list` on the node.
pub async fn node_list(state: &ServerState) -> Result<Vec<Simulator>, RpcError> {
    build::xcode(state)?.simulators().await.map_err(failed)
}

/// `simctl.boot` on the node.
pub async fn node_boot(state: &ServerState, udid: &str) -> Result<(), RpcError> {
    build::xcode(state)?.boot(udid).await.map_err(failed)
}

/// `simctl.screenshot` on the node: a PNG, base64.
pub async fn node_screenshot(state: &ServerState, udid: &str) -> Result<String, RpcError> {
    let png = build::xcode(state)?
        .screenshot(udid, ImageType::Png)
        .await
        .map_err(failed)?;
    Ok(BASE64.encode(png))
}

/// `simctl.stream.start` on the node: screenshots in a loop, sent to
/// `frames` when the screen changed. Waits for the link to take a frame
/// before taking the next, so a slow link gets fewer frames, not old ones.
pub fn node_stream(
    state: &ServerState,
    frames: mpsc::Sender<Vec<u8>>,
    params: SimctlStreamParams,
) -> Result<JoinHandle<()>, RpcError> {
    let xcode = build::xcode(state)?.clone();
    let udid = params.udid;
    Ok(screen_loop(
        frames,
        params.stream,
        udid.clone(),
        move || {
            let xcode = xcode.clone();
            let udid = udid.clone();
            async move {
                xcode
                    .screenshot(&udid, ImageType::Jpeg)
                    .await
                    .map_err(|e| e.to_string())
            }
        },
    ))
}

/// Takes screenshots with `shoot` in a loop and sends each one whose image
/// changed (or every [`REFRESH`] anyway) to `frames` as a `SimFrame` of
/// `stream`. Waits for `frames` to take a frame before taking the next, so
/// a slow link gets fewer frames, not old ones. Ends when `frames` closes.
/// Used for iOS simulators (on the node) and Android devices (locally).
pub(crate) fn screen_loop<S, F>(
    frames: mpsc::Sender<Vec<u8>>,
    stream: u32,
    what: String,
    mut shoot: S,
) -> JoinHandle<()>
where
    S: FnMut() -> F + Send + 'static,
    F: std::future::Future<Output = Result<Vec<u8>, String>> + Send,
{
    tokio::spawn(async move {
        let mut sequence = 0;
        let mut last: Option<(Vec<u8>, Instant)> = None;
        let mut failing = false;
        loop {
            let started = Instant::now();
            match shoot().await {
                Ok(image) => {
                    failing = false;
                    let fresh = last.as_ref().is_none_or(|(previous, sent)| {
                        *previous != image || sent.elapsed() >= REFRESH
                    });
                    if fresh {
                        let header = FrameHeader {
                            kind: FrameKind::SimFrame,
                            stream_id: stream,
                            sequence,
                        };
                        sequence += 1;
                        if frames.send(encode_frame(&header, &image)).await.is_err() {
                            return;
                        }
                        last = Some((image, Instant::now()));
                    }
                }
                Err(e) => {
                    if !failing {
                        tracing::info!(device = what, "no screenshot yet: {e}");
                        failing = true;
                    }
                    tokio::time::sleep(RETRY).await;
                }
            }
            tokio::time::sleep(FRAME_INTERVAL.saturating_sub(started.elapsed())).await;
        }
    })
}

/// Runs one step of a job with its own cancel, fired when `cancel` does.
/// Once `cancel` has fired, later steps are not started.
async fn step<F>(
    cancel: &mut oneshot::Receiver<()>,
    stopped: &mut bool,
    work: impl FnOnce(oneshot::Receiver<()>) -> F,
) -> BuildOutcome
where
    F: std::future::Future<Output = BuildOutcome>,
{
    if *stopped {
        return cancelled();
    }
    let (stop, stop_rx) = oneshot::channel();
    let work = work(stop_rx);
    tokio::pin!(work);
    tokio::select! {
        outcome = &mut work => outcome,
        _ = &mut *cancel => {
            *stopped = true;
            let _ = stop.send(());
            work.await
        }
    }
}

fn cancelled() -> BuildOutcome {
    BuildOutcome {
        status: JobStatus::Cancelled,
        diagnostics: Vec::new(),
        error: None,
    }
}

/// `simctl.run` on the node: starts the run and returns its cancel handle.
/// Dropping the handle (the PC disconnected) stops it too.
pub fn node_run(
    state: &Arc<ServerState>,
    out: mpsc::UnboundedSender<String>,
    peer: &str,
    params: SimctlRunParams,
) -> Result<oneshot::Sender<()>, RpcError> {
    let xcode = build::xcode(state)?.clone();
    let (dirs, folder) = build::synced(state, peer, &params.project, &params.dir)?;
    let guard = build::claim(state, &dirs.tree, &params.project)?;
    let udid = params.udid;
    let mut options = params.build;
    options.destination = Some(sim::destination(&udid));
    let launch = LaunchRequest {
        work: dirs.work.clone(),
        scheme: options.scheme.clone(),
        configuration: options.configuration.clone(),
        udid: udid.clone(),
    };
    let request = BuildRequest {
        root: dirs.tree,
        dir: folder,
        work: dirs.work,
        options,
    };
    let (cancel, mut cancelled_rx) = oneshot::channel();
    let job_id = params.job_id;
    tracing::info!(
        job = job_id,
        peer,
        project = params.project,
        udid,
        "run started"
    );
    tokio::spawn(async move {
        let started = Instant::now();
        let mut stopped = false;
        let done = |status, (errors, warnings), error| {
            let duration_ms = millis(started);
            tracing::info!(job = job_id, ?status, ms = duration_ms, "run finished");
            let _ = out.send(notification::<JobDone>(JobDoneParams {
                job_id: job_id.clone(),
                status,
                duration_ms,
                errors,
                warnings,
                error,
            }));
        };

        // Boot while building: both take a while.
        let booting = {
            let xcode = xcode.clone();
            let udid = udid.clone();
            tokio::spawn(async move { xcode.boot(&udid).await })
        };
        let (log, lines) = mpsc::unbounded_channel();
        let built = pump(
            &out,
            &job_id,
            lines,
            step(&mut cancelled_rx, &mut stopped, |stop| {
                xcode.build(request, log, stop)
            }),
        )
        .await;
        drop(guard);
        let counts = send_diagnostics(&out, &job_id, built.diagnostics);
        if stopped {
            booting.abort();
            done(JobStatus::Cancelled, counts, None);
            return;
        }
        if built.status != JobStatus::Succeeded {
            booting.abort();
            done(built.status, counts, built.error);
            return;
        }

        let (log, lines) = mpsc::unbounded_channel();
        let launched = pump(&out, &job_id, lines, async {
            if !booting.is_finished() {
                let _ = log.send("rig: waiting for the simulator to boot".to_owned());
            }
            let booted = tokio::select! {
                booted = booting => booted,
                _ = &mut cancelled_rx => return cancelled(),
            };
            match booted {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    return BuildOutcome::failed(format!("cannot boot the simulator: {e}"));
                }
                Err(e) => return BuildOutcome::failed(e),
            }
            step(&mut cancelled_rx, &mut stopped, |stop| {
                xcode.launch(launch, log, stop)
            })
            .await
        })
        .await;
        done(launched.status, counts, launched.error);
    });
    Ok(cancel)
}
