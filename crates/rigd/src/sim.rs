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
use rig_android::Android;
use rig_apple::{BuildOutcome, BuildRequest, ImageType, LaunchRequest, sim};
use rig_core::client::Client;
use rig_proto::frame::{FrameHeader, FrameKind, encode_frame};
use rig_proto::methods::{
    BuildOptions, DuoSimulators, JobDone, JobDoneParams, JobInfo, JobStatus, NodeParams,
    PLATFORM_ANDROID, PLATFORM_IOS, RunDisplay, RunStartParams, Screenshot, SimActParams,
    SimParams, SimStream, SimWaitParams, SimctlAct, SimctlActParams, SimctlBoot, SimctlDuo,
    SimctlList, SimctlRun, SimctlRunParams, SimctlScreenshot, SimctlSnapshot, SimctlStreamParams,
    SimctlStreamStart, SimctlStreamStop, Simulator, StreamParams, TARGET_IOS_SIM, UdidParams,
    UiActed, UiAction, UiSnapshot, UiTree,
};
use rig_proto::presets::{DEVICE_IPHONE_DUO, DISPLAY_COVER, DISPLAY_INNER, find_preset};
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
        let (node, client) = state.nodes.client(params.node.as_deref()).await?;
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
    let (node, client) = state.nodes.client(params.node.as_deref()).await?;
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
    let (node, client) = state.nodes.client(params.node.as_deref()).await?;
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

// ------------------------------------------------------------ app UI

/// How often `sim.wait` looks at the screen.
const WAIT_STEP: Duration = Duration::from_millis(300);
/// `sim.wait`'s default and longest wait.
const WAIT_DEFAULT: Duration = Duration::from_secs(10);
const WAIT_MOST: Duration = Duration::from_secs(120);

/// Whose UI a call reads or drives: a simulator on a node, or an Android
/// device here.
enum UiOn {
    Node {
        node: String,
        client: Arc<Client>,
        simulator: Simulator,
    },
    Here {
        android: Arc<Android>,
        simulator: Simulator,
    },
}

impl UiOn {
    fn simulator(self) -> Simulator {
        match self {
            UiOn::Node { simulator, .. } | UiOn::Here { simulator, .. } => simulator,
        }
    }

    /// The screen's elements. `patient` waits longer for an Android screen
    /// that keeps moving.
    async fn tree(&self, patient: bool) -> Result<UiTree, RpcError> {
        match self {
            UiOn::Node {
                node,
                client,
                simulator,
            } => node_tree(node, client, &simulator.udid).await,
            UiOn::Here { android, simulator } => android
                .ui_snapshot(&simulator.udid, patient)
                .await
                .map_err(failed),
        }
    }

    async fn act(&self, action: UiAction) -> Result<String, RpcError> {
        match self {
            UiOn::Node {
                node,
                client,
                simulator,
            } => client
                .call::<SimctlAct>(SimctlActParams {
                    udid: simulator.udid.clone(),
                    action,
                })
                .await
                .map_err(|e| failed(format!("node {node}: {e}"))),
            UiOn::Here { android, simulator } => android
                .ui_act(&simulator.udid, &action)
                .await
                .map_err(failed),
        }
    }
}

/// The simulator or Android device a UI call is for: the one named; else
/// the newest run's still going (on that node, when one is named); else the
/// booted one.
async fn ui_sim(
    state: &ServerState,
    node: Option<&str>,
    simulator: Option<&str>,
) -> Result<UiOn, RpcError> {
    let newest_run = || {
        state
            .jobs
            .list()
            .into_iter()
            .filter(|job| job.kind == "run" && job.status == JobStatus::Running)
            .filter(|job| node.is_none_or(|node| node == job.node))
            .find_map(|job| job.simulator)
    };
    let run = simulator.map_or_else(newest_run, |_| None);
    let wanted = simulator.or(run.as_ref().map(|s| s.udid.as_str()));
    let here = match &run {
        Some(run) => run.is_android(),
        None => android::is_local(state, node, wanted).await,
    };
    if here {
        if !state.node_config.ui_control {
            return Err(failed(
                "UI control is off on this machine: set `ui_control = true` under [node] in its \
                 rig config and restart rigd",
            ));
        }
        let (android, simulator) = android::ui_device(state, wanted).await?;
        return Ok(UiOn::Here { android, simulator });
    }
    let params = SimParams {
        node: node.map(str::to_owned),
        simulator: wanted.map(str::to_owned),
    };
    let (node, client, simulator) = looked_at(state, &params).await?;
    Ok(UiOn::Node {
        node,
        client,
        simulator,
    })
}

async fn node_tree(node: &str, client: &Client, udid: &str) -> Result<UiTree, RpcError> {
    client
        .call::<SimctlSnapshot>(UdidParams {
            udid: udid.to_owned(),
        })
        .await
        .map_err(|e| failed(format!("node {node}: {e}")))
}

/// `sim.snapshot`.
pub async fn ui_snapshot(state: &ServerState, params: SimParams) -> Result<UiSnapshot, RpcError> {
    let on = ui_sim(state, params.node.as_deref(), params.simulator.as_deref()).await?;
    let tree = on.tree(true).await?;
    Ok(UiSnapshot {
        simulator: on.simulator(),
        tree,
    })
}

/// `sim.act`.
pub async fn ui_act(state: &ServerState, params: SimActParams) -> Result<UiActed, RpcError> {
    let on = ui_sim(state, params.node.as_deref(), params.simulator.as_deref()).await?;
    let done = on.act(params.action).await?;
    Ok(UiActed {
        simulator: on.simulator(),
        done,
    })
}

/// `sim.wait`: looks at the screen until it shows the text (or, with
/// `gone`, stops showing it). An app still starting is waited for too.
pub async fn ui_wait(state: &ServerState, params: SimWaitParams) -> Result<UiSnapshot, RpcError> {
    if params.text.trim().is_empty() {
        return Err(RpcError::invalid_params("say what text to wait for"));
    }
    let limit = params
        .timeout_ms
        .map_or(WAIT_DEFAULT, Duration::from_millis)
        .min(WAIT_MOST);
    let on = ui_sim(state, params.node.as_deref(), params.simulator.as_deref()).await?;
    let deadline = Instant::now() + limit;
    loop {
        let looked = on.tree(false).await;
        if let Ok(tree) = &looked
            && tree.shows(&params.text) != params.gone
        {
            let tree = looked.expect("checked");
            return Ok(UiSnapshot {
                simulator: on.simulator(),
                tree,
            });
        }
        if Instant::now() >= deadline {
            let what = if params.gone {
                "is still on screen"
            } else {
                "did not appear"
            };
            let screen = match looked {
                Ok(tree) => format!("the screen has:\n{tree}"),
                Err(e) => e.message,
            };
            return Err(failed(format!(
                "{:?} {what} in {} s; {screen}",
                params.text,
                limit.as_secs_f64()
            )));
        }
        tokio::time::sleep(WAIT_STEP).await;
    }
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
    let (node, client) = state.nodes.client(params.node.as_deref()).await?;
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
    let preset = match params.device.as_deref() {
        Some(device) => Some(find_preset(device).ok_or_else(|| {
            RpcError::invalid_params(format!(
                "unknown device {device}; rig emulates: {DEVICE_IPHONE_DUO}"
            ))
        })?),
        None => None,
    };
    let target = android::run_target(state, &params).await?;
    if target != TARGET_IOS_SIM {
        if let Some(preset) = preset {
            return Err(RpcError::invalid_params(format!(
                "the {} is emulated with iOS simulators on a Mac; use target {TARGET_IOS_SIM}",
                preset.name
            )));
        }
        return android::run_start(state, params, target).await;
    }
    let (node, client) = state.nodes.client(params.node.as_deref()).await?;
    let (root, dir) = build::locate(state, &params.path).await?;
    let name = build::job_name(&params.build, &root, &dir);
    let project = root.to_string_lossy().into_owned();
    let (info, cancel, simulator, displays) = if let Some(preset) = preset {
        let duo = client
            .call::<SimctlDuo>(())
            .await
            .map_err(|e| failed(format!("node {node}: {e}")))?;
        let displays = vec![
            RunDisplay {
                label: DISPLAY_COVER.to_owned(),
                udid: duo.cover.udid.clone(),
            },
            RunDisplay {
                label: DISPLAY_INNER.to_owned(),
                udid: duo.inner.udid.clone(),
            },
        ];
        let cover = duo.cover.clone();
        let title = format!("{name} on {} (emulated)", preset.name);
        let (info, cancel) = state.jobs.create_duo(project, node.clone(), title, duo);
        (info, cancel, cover, displays)
    } else {
        let sims = node_sims(&node, &client).await?;
        let simulator = sim::choose_for_run(&sims, params.simulator.as_deref()).map_err(failed)?;
        let title = format!("{name} on {}", simulator.name);
        let (info, cancel) =
            state
                .jobs
                .create("run", project, node.clone(), title, Some(simulator.clone()));
        (info, cancel, simulator, Vec::new())
    };
    let key = (root.clone(), node.clone());
    let mut build = params.build;
    build.destination = None;
    spawn_run(
        state,
        &info,
        key,
        cancel,
        move |state, id, cancel| async move {
            let on = RunOn {
                simulator: &simulator,
                displays,
            };
            run(&state, &id, &node, &root, dir, on, build, cancel).await
        },
    );
    Ok(info)
}

/// Where a run goes: one simulator, or several (an emulated iPhone Duo),
/// built for the first.
struct RunOn<'a> {
    simulator: &'a Simulator,
    displays: Vec<RunDisplay>,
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
    tokio::spawn(crate::principal::carry(async move {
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
    }));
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
    on: RunOn<'_>,
    build: BuildOptions,
    mut cancel: oneshot::Receiver<()>,
) -> Result<JobStatus, String> {
    let Some(report) = build::sync_for_job(state, id, node, root, &mut cancel).await? else {
        return Ok(JobStatus::Cancelled);
    };
    let (_, client) = state
        .nodes
        .client(Some(node))
        .await
        .map_err(|e| e.message)?;
    let simulator = on.simulator;
    if on.displays.is_empty() {
        state.jobs.log(
            id,
            format!(
                "rig: running on {} ({}, {})\n",
                simulator.name, simulator.runtime, simulator.udid
            ),
        );
    } else if let Ok(detail) = state.jobs.get(id)
        && let Some(duo) = detail.info.duo
    {
        state.jobs.log(
            id,
            format!(
                "rig: running on an emulated iPhone Duo (layout only): cover display = {} ({}, \
                 {}), inner display = {} ({}, {})\n",
                duo.cover.name,
                duo.cover.runtime,
                duo.cover.udid,
                duo.inner.name,
                duo.inner.runtime,
                duo.inner.udid
            ),
        );
    }
    let notes = state.nodes.route(node, id);
    client
        .call::<SimctlRun>(SimctlRunParams {
            job_id: id.to_owned(),
            project: report.project,
            dir,
            udid: simulator.udid.clone(),
            displays: on.displays,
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

/// The simulators a node run launches on: one, unlabelled, or several (an
/// emulated iPhone Duo) whose output is prefixed with their label.
fn run_targets(udid: &str, displays: Vec<RunDisplay>) -> Vec<(Option<String>, String)> {
    if displays.is_empty() {
        vec![(None, udid.to_owned())]
    } else {
        displays
            .into_iter()
            .map(|d| (Some(d.label), d.udid))
            .collect()
    }
}

/// A line of a labelled simulator's log: `[cover] <app output>`, and
/// `rig: [cover] installing ...` for rig's own. The launch mark stays as it
/// is, since clients look for it.
fn prefixed(label: &str, line: &str) -> String {
    if line.starts_with(rig_proto::methods::LAUNCH_MARK) {
        line.to_owned()
    } else if let Some(rest) = line.strip_prefix("rig: ") {
        format!("rig: [{label}] {rest}")
    } else {
        format!("[{label}] {line}")
    }
}

/// Tasks aborted when this drops, so a stopped or failed run leaves no
/// `simctl bootstatus` behind (its process is killed with the task).
struct Tasks<T>(Vec<JoinHandle<T>>);

impl<T> Drop for Tasks<T> {
    fn drop(&mut self) {
        for task in &self.0 {
            task.abort();
        }
    }
}

fn ui_control_on(state: &ServerState) -> Result<(), RpcError> {
    if state.node_config.ui_control {
        Ok(())
    } else {
        Err(failed(
            "UI control is off on this Mac: set `ui_control = true` under [node] in its rig \
             config, restart rigd and run the app again",
        ))
    }
}

/// `simctl.snapshot` on the node.
pub async fn node_snapshot(state: &ServerState, udid: &str) -> Result<UiTree, RpcError> {
    ui_control_on(state)?;
    build::xcode(state)?.ui_snapshot(udid).await.map_err(failed)
}

/// `simctl.act` on the node.
pub async fn node_act(state: &ServerState, params: SimctlActParams) -> Result<String, RpcError> {
    ui_control_on(state)?;
    build::xcode(state)?
        .ui_act(&params.udid, &params.action)
        .await
        .map_err(failed)
}

/// `simctl.duo` on the node: the iPhone Duo's stand-ins.
pub async fn node_duo(state: &ServerState) -> Result<DuoSimulators, RpcError> {
    build::xcode(state)?.duo_stand_ins().await.map_err(failed)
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
    let targets = run_targets(&udid, params.displays);
    let mut options = params.build;
    options.destination = Some(sim::destination(&udid));
    let launch = LaunchRequest {
        work: dirs.work.clone(),
        scheme: options.scheme.clone(),
        configuration: options.configuration.clone(),
        udid: udid.clone(),
        cpu_preview: state.node_config.cpu_preview,
        ui_control: state.node_config.ui_control,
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
        simulators = targets.len(),
        "run started"
    );
    tokio::spawn(async move {
        let started = Instant::now();
        let mut stopped = false;
        let done = |status, (errors, warnings), error: Option<String>| {
            let duration_ms = millis(started);
            tracing::info!(job = job_id, ?status, ms = duration_ms, "run finished");
            if let Some(error) = &error {
                tracing::warn!(job = job_id, error = error.as_str(), "run failed");
            }
            let _ = out.send(notification::<JobDone>(JobDoneParams {
                job_id: job_id.clone(),
                status,
                duration_ms,
                errors,
                warnings,
                error,
            }));
        };

        // Boot while building: both take a while. Several simulators (the
        // iPhone Duo's two) boot one after the other: at once, two cold
        // boots overloaded an old Intel Mac past the boot limit.
        let mut booted_rx = Vec::new();
        let mut booted_tx = Vec::new();
        for _ in &targets {
            let (tx, rx) = oneshot::channel();
            booted_tx.push(tx);
            booted_rx.push(rx);
        }
        let booting = Tasks(vec![{
            let xcode = xcode.clone();
            let udids: Vec<String> = targets.iter().map(|(_, udid)| udid.clone()).collect();
            tokio::spawn(async move {
                for (udid, tx) in udids.iter().zip(booted_tx) {
                    let booted = xcode.boot(udid).await;
                    let failed = booted.is_err();
                    let _ = tx.send(booted);
                    if failed {
                        break;
                    }
                }
            })
        }]);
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
            drop(booting);
            done(JobStatus::Cancelled, counts, None);
            return;
        }
        if built.status != JobStatus::Succeeded {
            drop(booting);
            done(built.status, counts, built.error);
            return;
        }

        let (log, lines) = mpsc::unbounded_channel();
        let launched = pump(&out, &job_id, lines, async {
            for (mut rx, (label, _)) in booted_rx.into_iter().zip(&targets) {
                let say = |text: &str| match label {
                    Some(label) => prefixed(label, text),
                    None => text.to_owned(),
                };
                let booted = match rx.try_recv() {
                    Ok(booted) => Ok(booted),
                    Err(oneshot::error::TryRecvError::Closed) => Err(()),
                    Err(oneshot::error::TryRecvError::Empty) => {
                        let _ = log.send(say("rig: waiting for the simulator to boot"));
                        tokio::select! {
                            booted = &mut rx => booted.map_err(drop),
                            _ = &mut cancelled_rx => {
                                stopped = true;
                                return cancelled();
                            }
                        }
                    }
                };
                match booted {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => {
                        return BuildOutcome::failed(say(&format!(
                            "cannot boot the simulator: {e}"
                        )));
                    }
                    Err(()) => {
                        return BuildOutcome::failed(say("the simulator's boot was stopped"));
                    }
                }
            }
            if let [(None, _)] = targets.as_slice() {
                return step(&mut cancelled_rx, &mut stopped, |stop| {
                    xcode.launch(launch, log, stop)
                })
                .await;
            }
            launch_all(
                &xcode,
                &targets,
                launch,
                log,
                &mut cancelled_rx,
                &mut stopped,
            )
            .await
        })
        .await;
        drop(booting);
        done(launched.status, counts, launched.error);
    });
    Ok(cancel)
}

/// Installs and launches on every labelled simulator at once; their output
/// goes to `log`, prefixed. Ends when every app has ended; a cancel stops
/// them all, and one that fails stops the others.
async fn launch_all(
    xcode: &rig_apple::Xcode,
    targets: &[(Option<String>, String)],
    template: LaunchRequest,
    log: rig_apple::LogSender,
    cancel: &mut oneshot::Receiver<()>,
    stopped: &mut bool,
) -> BuildOutcome {
    let mut stops = Vec::new();
    let mut forwarders = Vec::new();
    let mut launches = tokio::task::JoinSet::new();
    for (label, udid) in targets {
        let label = label.clone().unwrap_or_else(|| udid.clone());
        let (stop, stop_rx) = oneshot::channel();
        stops.push(stop);
        let (tx, mut rx) = mpsc::unbounded_channel::<String>();
        let out = log.clone();
        let prefix = label.clone();
        forwarders.push(tokio::spawn(async move {
            while let Some(line) = rx.recv().await {
                let _ = out.send(prefixed(&prefix, &line));
            }
        }));
        let request = LaunchRequest {
            udid: udid.clone(),
            ..template.clone()
        };
        let xcode = xcode.clone();
        launches.spawn(async move { (label, xcode.launch(request, tx, stop_rx).await) });
    }
    let stop_all = |stops: &mut Vec<oneshot::Sender<()>>| {
        for stop in stops.drain(..) {
            let _ = stop.send(());
        }
    };
    let mut failure: Option<BuildOutcome> = None;
    loop {
        tokio::select! {
            joined = launches.join_next() => {
                let (label, outcome) = match joined {
                    None => break,
                    Some(Ok(joined)) => joined,
                    Some(Err(e)) => ("?".to_owned(), BuildOutcome::failed(e)),
                };
                if outcome.status == JobStatus::Failed && failure.is_none() && !*stopped {
                    let error = outcome.error.unwrap_or_else(|| "failed".to_owned());
                    let _ = log.send(format!("rig: [{label}] {error}; stopping the others"));
                    failure = Some(BuildOutcome::failed(format!("[{label}] {error}")));
                    stop_all(&mut stops);
                }
            }
            _ = &mut *cancel, if !*stopped => {
                *stopped = true;
                stop_all(&mut stops);
            }
        }
    }
    // Every line is passed on before the outcome.
    for forwarder in forwarders {
        let _ = forwarder.await;
    }
    if *stopped {
        cancelled()
    } else if let Some(failure) = failure {
        failure
    } else {
        let _ = log.send("rig: every app exited".to_owned());
        BuildOutcome {
            status: JobStatus::Succeeded,
            diagnostics: Vec::new(),
            error: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labelled_lines() {
        assert_eq!(
            prefixed("cover", "layout: one pane"),
            "[cover] layout: one pane"
        );
        assert_eq!(
            prefixed("inner", "rig: installing App.app"),
            "rig: [inner] installing App.app"
        );
        let mark = format!("{}dev.rig.App", rig_proto::methods::LAUNCH_MARK);
        assert_eq!(prefixed("cover", &mark), mark);
        assert_eq!(run_targets("A", Vec::new()), [(None, "A".to_owned())]);
        let two = run_targets(
            "A",
            vec![
                RunDisplay {
                    label: "cover".into(),
                    udid: "A".into(),
                },
                RunDisplay {
                    label: "inner".into(),
                    udid: "B".into(),
                },
            ],
        );
        assert_eq!(two[1], (Some("inner".to_owned()), "B".to_owned()));
    }
}
