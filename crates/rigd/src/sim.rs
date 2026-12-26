//! Simulators and runs, from both ends.
//!
//! `sim.*` finds the machine whose simulator (or Android device) is meant
//! (`machines.rs`) and passes the call on, as `simctl.*` or `android.*`
//! over the node link, or straight to the same functions when it is this
//! machine. `run.start` makes a job whose machine builds, installs and
//! launches. Screen streams come back from a node as binary frames, which
//! are re-tagged with the local client's stream id.
//!
//! The machine a run is on builds for the simulator while it boots, then
//! launches the app and sends its output as the job's log until it exits or
//! is stopped; its screen is screenshots taken in a loop. The Android half
//! of both is in `android.rs`, with the same jobs and screen loop.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use rig_apple::{BuildOutcome, BuildRequest, ImageType, LaunchRequest, sim};
use rig_core::client::Client;
use rig_proto::frame::{FrameHeader, FrameKind, encode_frame};
use rig_proto::methods::{
    AndroidAct, AndroidActParams, AndroidBoot, AndroidDeviceParams, AndroidList, AndroidScreenshot,
    AndroidSnapshot, AndroidStreamParams, AndroidStreamStart, BuildOptions, DuoSimulators, JobInfo,
    JobStatus, NodeParams, PLATFORM_ANDROID, PLATFORM_IOS, RunDisplay, RunStartParams, Screenshot,
    SimActParams, SimParams, SimStream, SimWaitParams, SimctlAct, SimctlActParams, SimctlBoot,
    SimctlDuo, SimctlList, SimctlRunParams, SimctlScreenshot, SimctlSnapshot, SimctlStreamParams,
    SimctlStreamStart, SimctlStreamStop, Simulator, StreamParams, TARGET_IOS_SIM, UdidParams,
    UiActed, UiAction, UiSnapshot, UiTree,
};
use rig_proto::presets::{DEVICE_IPHONE_DUO, DISPLAY_COVER, DISPLAY_INNER, find_preset};
use rig_proto::rpc::RpcError;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::android::Asker;
use crate::build::{self, Folders, JobOut, What, Work};
use crate::machines::{self, Machine, Place, Platform};
use crate::nodes::Nodes;
use crate::principal::{self, Guest};
use crate::queue::{self, Lane};
use crate::{ServerState, android};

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

/// What a run replaces the earlier one of: a project on a machine, for one
/// platform, for one member (their id; empty outside an organization).
pub(crate) type RunKey = (PathBuf, String, Platform, String);

/// Whose run of a project this is: nobody replaces someone else's.
pub(crate) fn run_owner(info: &JobInfo) -> String {
    let by = info.started_by.as_ref();
    by.map(|m| m.id.clone()).unwrap_or_default()
}

/// The running `run` job of each [`RunKey`].
#[derive(Default)]
pub struct Runs(Mutex<HashMap<RunKey, String>>);

impl Runs {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<RunKey, String>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// The simulators or Android devices of a machine.
pub(crate) async fn sims_on(
    state: &ServerState,
    platform: Platform,
    machine: &Machine,
) -> Result<Vec<Simulator>, RpcError> {
    let node = &machine.name;
    let sims = match (platform, machine.link()) {
        (Platform::Ios, None) => node_list(state).await?,
        (Platform::Ios, Some(client)) => machines::call::<SimctlList>(node, client, ()).await?,
        (Platform::Android, None) => android::list(state, Asker::here()).await?,
        (Platform::Android, Some(client)) => {
            machines::call::<AndroidList>(node, client, ()).await?
        }
    };
    Ok(sims.into_iter().map(|s| machine.tag(s)).collect())
}

/// `sim.list`: iOS simulators, then Android devices, of every machine that
/// has some, as `params` allow. A machine that does not answer is left out,
/// unless none does.
pub async fn list(state: &ServerState, params: NodeParams) -> Result<Vec<Simulator>, RpcError> {
    let platform = match params.platform.as_deref() {
        None => None,
        Some(PLATFORM_IOS) => Some(Platform::Ios),
        Some(PLATFORM_ANDROID) => Some(Platform::Android),
        Some(other) => {
            return Err(RpcError::invalid_params(format!(
                "unknown platform {other}; use {PLATFORM_IOS} or {PLATFORM_ANDROID}"
            )));
        }
    };
    let places = machines::all(state, platform, params.node.as_deref()).await?;
    let mut all = Vec::new();
    let mut error = None;
    let mut answered = false;
    for (_, machine, sims) in machines::listings(state, places).await {
        match sims {
            Ok(sims) => {
                answered = true;
                all.extend(sims);
            }
            Err(e) => {
                tracing::warn!("cannot list the simulators of {}: {e}", machine.name);
                error.get_or_insert(e);
            }
        }
    }
    match error {
        Some(error) if !answered => Err(error),
        _ => Ok(all),
    }
}

fn device(wanted: Option<String>) -> AndroidDeviceParams {
    AndroidDeviceParams {
        device: wanted,
        quick: false,
    }
}

/// `sim.boot`: the simulator named, or the one `run.start` would pick.
pub async fn boot(state: &ServerState, params: SimParams) -> Result<Simulator, RpcError> {
    let Place {
        platform,
        machine,
        wanted,
    } = machines::find_to_boot(state, params.node.as_deref(), params.simulator.as_deref()).await?;
    let node = &machine.name;
    if platform == Platform::Android {
        let booted = match machine.link() {
            None => android::boot(state, Asker::here(), wanted.as_deref()).await?,
            Some(client) => machines::call::<AndroidBoot>(node, client, device(wanted)).await?,
        };
        return Ok(machine.tag(booted));
    }
    let sims = sims_on(state, platform, &machine).await?;
    let mut chosen = sim::choose_for_run(&sims, wanted.as_deref()).map_err(failed)?;
    match machine.link() {
        None => node_boot(state, &chosen.udid).await?,
        Some(client) => {
            let udid = chosen.udid.clone();
            machines::call::<SimctlBoot>(node, client, UdidParams { udid }).await?;
        }
    }
    "Booted".clone_into(&mut chosen.state);
    Ok(chosen)
}

/// The iOS simulator to look at on `machine`: the one named, else the
/// booted one. One named may still be booting.
async fn ios_looked_at(
    state: &ServerState,
    machine: &Machine,
    wanted: Option<&str>,
) -> Result<Simulator, RpcError> {
    let sims = sims_on(state, Platform::Ios, machine).await?;
    sim::choose_booted(&sims, wanted).map_err(failed)
}

/// `sim.screenshot`.
pub async fn screenshot(state: &ServerState, params: SimParams) -> Result<Screenshot, RpcError> {
    let Place {
        platform,
        machine,
        wanted,
    } = machines::find(state, params.node.as_deref(), params.simulator.as_deref()).await?;
    let node = &machine.name;
    if platform == Platform::Android {
        let shot = match machine.link() {
            None => android::screenshot(state, Asker::here(), wanted.as_deref()).await?,
            Some(client) => {
                machines::call::<AndroidScreenshot>(node, client, device(wanted)).await?
            }
        };
        return Ok(Screenshot {
            simulator: machine.tag(shot.simulator),
            png: shot.png,
        });
    }
    let simulator = ios_looked_at(state, &machine, wanted.as_deref()).await?;
    let png = match machine.link() {
        None => node_screenshot(state, &simulator.udid).await?,
        Some(client) => {
            let udid = simulator.udid.clone();
            machines::call::<SimctlScreenshot>(node, client, UdidParams { udid }).await?
        }
    };
    Ok(Screenshot { simulator, png })
}

// ------------------------------------------------------------ app UI

/// How often `sim.wait` looks at the screen.
const WAIT_STEP: Duration = Duration::from_millis(300);
/// `sim.wait`'s default and longest wait.
const WAIT_DEFAULT: Duration = Duration::from_secs(10);
const WAIT_MOST: Duration = Duration::from_secs(120);

/// Whose UI a call reads or drives: a simulator or Android device, and the
/// machine it is on.
struct UiOn {
    machine: Machine,
    on: Screen,
}

enum Screen {
    Ios(Simulator),
    /// A device's id or name on its machine; `None`: its booted emulator.
    Android(Option<String>),
}

impl UiOn {
    /// The simulator or Android device named; else the newest run's still
    /// going (on that node, when one is named); else the booted one.
    async fn find(
        state: &ServerState,
        node: Option<&str>,
        simulator: Option<&str>,
    ) -> Result<Self, RpcError> {
        let place = machines::find(state, node, simulator).await?;
        let on = match place.platform {
            Platform::Ios => {
                Screen::Ios(ios_looked_at(state, &place.machine, place.wanted.as_deref()).await?)
            }
            Platform::Android => Screen::Android(place.wanted),
        };
        Ok(Self {
            machine: place.machine,
            on,
        })
    }

    /// The same with the Android device looked up, for a caller that asks
    /// more than once.
    async fn settle(self, state: &ServerState) -> Result<Self, RpcError> {
        let Screen::Android(wanted) = &self.on else {
            return Ok(self);
        };
        let device = match self.machine.link() {
            None => {
                android::ui_device(state, Asker::here(), wanted.as_deref())
                    .await?
                    .1
            }
            Some(_) => {
                let sims = sims_on(state, Platform::Android, &self.machine).await?;
                android::choose_to_look_at(sims, wanted.as_deref())?
            }
        };
        Ok(Self {
            on: Screen::Android(Some(device.udid)),
            machine: self.machine,
        })
    }

    /// The screen's elements. `patient` waits longer for an Android screen
    /// that keeps moving.
    async fn look(&self, state: &ServerState, patient: bool) -> Result<UiSnapshot, RpcError> {
        let node = &self.machine.name;
        match (&self.on, self.machine.link()) {
            (Screen::Ios(simulator), link) => {
                let udid = simulator.udid.clone();
                let tree = match link {
                    None => node_snapshot(state, &udid).await?,
                    Some(client) => {
                        machines::call::<SimctlSnapshot>(node, client, UdidParams { udid }).await?
                    }
                };
                Ok(UiSnapshot {
                    simulator: simulator.clone(),
                    tree,
                })
            }
            (Screen::Android(wanted), link) => {
                let seen = match link {
                    None => {
                        android::snapshot(state, Asker::here(), wanted.as_deref(), patient).await?
                    }
                    Some(client) => {
                        let params = AndroidDeviceParams {
                            device: wanted.clone(),
                            quick: !patient,
                        };
                        machines::call::<AndroidSnapshot>(node, client, params).await?
                    }
                };
                Ok(UiSnapshot {
                    simulator: self.machine.tag(seen.simulator),
                    tree: seen.tree,
                })
            }
        }
    }

    async fn act(self, state: &ServerState, action: UiAction) -> Result<UiActed, RpcError> {
        let node = &self.machine.name;
        match (self.on, self.machine.link()) {
            (Screen::Ios(simulator), link) => {
                let params = SimctlActParams {
                    udid: simulator.udid.clone(),
                    action,
                };
                let done = match link {
                    None => node_act(state, params).await?,
                    Some(client) => machines::call::<SimctlAct>(node, client, params).await?,
                };
                Ok(UiActed { simulator, done })
            }
            (Screen::Android(device), link) => {
                let params = AndroidActParams { device, action };
                let acted = match link {
                    None => android::act(state, Asker::here(), params).await?,
                    Some(client) => machines::call::<AndroidAct>(node, client, params).await?,
                };
                Ok(UiActed {
                    simulator: self.machine.tag(acted.simulator),
                    done: acted.done,
                })
            }
        }
    }
}

/// `sim.snapshot`.
pub async fn ui_snapshot(state: &ServerState, params: SimParams) -> Result<UiSnapshot, RpcError> {
    UiOn::find(state, params.node.as_deref(), params.simulator.as_deref())
        .await?
        .look(state, true)
        .await
}

/// `sim.act`.
pub async fn ui_act(state: &ServerState, params: SimActParams) -> Result<UiActed, RpcError> {
    UiOn::find(state, params.node.as_deref(), params.simulator.as_deref())
        .await?
        .act(state, params.action)
        .await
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
    let node = params.node.as_deref();
    let on = UiOn::find(state, node, params.simulator.as_deref()).await?;
    // Once, not at every look.
    let on = on.settle(state).await?;
    let deadline = Instant::now() + limit;
    loop {
        let looked = on.look(state, false).await;
        if let Ok(seen) = &looked
            && seen.tree.shows(&params.text) != params.gone
        {
            return looked;
        }
        if Instant::now() >= deadline {
            let what = if params.gone {
                "is still on screen"
            } else {
                "did not appear"
            };
            let screen = match looked {
                Ok(seen) => format!("the screen has:\n{}", seen.tree),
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
/// the task sending them; aborting it stops the stream on a node too. The
/// simulator named may still be booting.
pub async fn stream_start(
    state: &ServerState,
    params: SimParams,
    frames: mpsc::Sender<Vec<u8>>,
    local_id: u32,
) -> Result<(SimStream, JoinHandle<()>), RpcError> {
    let Place {
        platform,
        machine,
        wanted,
    } = machines::find(state, params.node.as_deref(), params.simulator.as_deref()).await?;
    let ios = match platform {
        Platform::Ios => Some(ios_looked_at(state, &machine, wanted.as_deref()).await?),
        Platform::Android => None,
    };
    let (simulator, task) = match (machine.link(), ios) {
        (None, Some(simulator)) => {
            let params = SimctlStreamParams {
                udid: simulator.udid.clone(),
                stream: local_id,
            };
            (simulator, node_stream(state, frames, params)?)
        }
        (None, None) => {
            android::stream_start(state, Asker::here(), wanted.as_deref(), frames, local_id).await?
        }
        (Some(client), ios) => {
            let node = &machine.name;
            let stream = NODE_STREAMS.fetch_add(1, Ordering::Relaxed);
            let payloads = state.nodes.route_stream(node, stream);
            let guard = NodeStream {
                nodes: Arc::clone(&state.nodes),
                node: node.clone(),
                client: Arc::clone(client),
                stream,
            };
            let simulator = match ios {
                Some(simulator) => {
                    let udid = simulator.udid.clone();
                    let params = SimctlStreamParams { udid, stream };
                    machines::call::<SimctlStreamStart>(node, client, params).await?;
                    simulator
                }
                None => {
                    let params = AndroidStreamParams {
                        device: wanted,
                        stream,
                    };
                    machines::call::<AndroidStreamStart>(node, client, params).await?
                }
            };
            let task = tokio::spawn(forward(guard, payloads, frames, local_id));
            (simulator, task)
        }
    };
    Ok((
        SimStream {
            stream: local_id,
            simulator: machine.tag(simulator),
        },
        task,
    ))
}

/// Passes a node's frames on, tagged `local_id`, until either end closes.
async fn forward(
    from: NodeStream,
    mut payloads: mpsc::Receiver<Vec<u8>>,
    frames: mpsc::Sender<Vec<u8>>,
    local_id: u32,
) {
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
            () = from.client.closed() => break,
        }
    }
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
    if let (Some(preset), Some(target)) = (&preset, params.target.as_deref())
        && target != TARGET_IOS_SIM
    {
        return Err(RpcError::invalid_params(format!(
            "the {} is emulated with iOS simulators on a Mac; use target {TARGET_IOS_SIM}",
            preset.name
        )));
    }
    let (target, machine) = machines::for_run(state, &params).await?;
    if target != TARGET_IOS_SIM {
        return android::run_start(state, params, target, machine).await;
    }
    let (root, dir) = build::locate_on(state, &machine, &params.path).await?;
    let name = build::job_name(&params.build, &root, &dir);
    let project = root.to_string_lossy().into_owned();
    let node = machine.name.clone();
    let (info, cancel, hello, udid, displays) = if let Some(preset) = preset {
        let duo = match machine.link() {
            None => node_duo(state).await?,
            Some(client) => machines::call::<SimctlDuo>(&node, client, ()).await?,
        };
        let duo = DuoSimulators {
            cover: machine.tag(duo.cover),
            inner: machine.tag(duo.inner),
        };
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
        let hello = format!(
            "rig: running on an emulated iPhone Duo (layout only): cover display = {} ({}, \
             {}), inner display = {} ({}, {})\n",
            duo.cover.name,
            duo.cover.runtime,
            duo.cover.udid,
            duo.inner.name,
            duo.inner.runtime,
            duo.inner.udid
        );
        let udid = duo.cover.udid.clone();
        let title = format!("{name} on {} (emulated)", preset.name);
        let (info, cancel) = state.jobs.create_duo(project, node.clone(), title, duo);
        (info, cancel, hello, udid, displays)
    } else {
        let sims = sims_on(state, Platform::Ios, &machine).await?;
        let simulator = sim::choose_for_run(&sims, params.simulator.as_deref()).map_err(failed)?;
        let hello = format!(
            "rig: running on {} ({}, {})\n",
            simulator.name, simulator.runtime, simulator.udid
        );
        let udid = simulator.udid.clone();
        let title = format!("{name} on {}", simulator.name);
        let (info, cancel) =
            state
                .jobs
                .create("run", project, node.clone(), title, Some(simulator));
        (info, cancel, hello, udid, Vec::new())
    };
    let mut build = params.build;
    build.destination = None;
    let key = (root.clone(), node, Platform::Ios, run_owner(&info));
    let work = Work {
        root,
        dir,
        what: What::RunIos {
            udid,
            displays,
            build,
        },
        hello,
    };
    spawn_run(state, &info, key, machine, work, cancel);
    Ok(info)
}

/// Makes job `info` the run of its `key`, then has `machine` do `work` in a
/// task, once the earlier run of that key has stopped. iOS and Android runs
/// share this.
pub(crate) fn spawn_run(
    state: &Arc<ServerState>,
    info: &JobInfo,
    key: RunKey,
    machine: Machine,
    work: Work,
    cancel: oneshot::Receiver<()>,
) {
    let previous = state.runs.lock().insert(key.clone(), info.id.clone());
    let state = Arc::clone(state);
    let id = info.id.clone();
    tokio::spawn(principal::carry(async move {
        if let Some(previous) = previous {
            replace(&state, &id, &previous).await;
        }
        let result = build::work_on(&state, &id, &machine, work, cancel).await;
        build::finish(&state, &id, result);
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

// ------------------------------------------------- the machine it is on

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
/// Used for iOS simulators and Android devices alike.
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
/// Dropping the handle (the link did) stops it too.
pub fn node_run(
    state: &Arc<ServerState>,
    out: mpsc::UnboundedSender<String>,
    guest: Guest,
    params: SimctlRunParams,
) -> Result<oneshot::Sender<()>, RpcError> {
    let folders = build::synced(state, &guest.name, &params.project, &params.dir)?;
    let out = JobOut::new(state, out, params.job_id);
    let (udid, displays) = (params.udid, params.displays);
    run_in(state, out, &guest, folders, udid, displays, params.build)
}

/// Builds in `folders` when the job's turn comes, then launches on `udid`
/// or on every one of `displays`, telling `out`.
pub(crate) fn run_in(
    state: &Arc<ServerState>,
    out: JobOut,
    guest: &Guest,
    folders: Folders,
    udid: String,
    displays: Vec<RunDisplay>,
    mut options: BuildOptions,
) -> Result<oneshot::Sender<()>, RpcError> {
    let xcode = build::xcode(state)?.clone();
    let limits = queue::limits(state, Lane::Apple);
    let queue = &state.node_builds.queue;
    let mut ticket = queue.take(guest, &out.id, Lane::Apple, limits)?;
    let targets = run_targets(&udid, displays);
    options.destination = Some(sim::destination(&udid));
    let launch = LaunchRequest {
        work: folders.work.clone(),
        scheme: options.scheme.clone(),
        configuration: options.configuration.clone(),
        udid: udid.clone(),
        cpu_preview: state.node_config.cpu_preview,
        ui_control: state.node_config.ui_control,
    };
    let (cancel, mut cancelled_rx) = oneshot::channel();
    tracing::info!(
        job = out.id,
        peer = guest.name,
        root = %folders.root.display(),
        udid,
        simulators = targets.len(),
        "run started"
    );
    let state = Arc::clone(state);
    tokio::spawn(async move {
        let started = Instant::now();
        let mut stopped = false;
        if !out.turn(&mut ticket, &mut cancelled_rx).await {
            out.done(started, JobStatus::Cancelled, (0, 0), None);
            return;
        }
        let guard = match build::claim(&state, &folders.root, Lane::Apple) {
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
        let built = out
            .pump(
                lines,
                step(&mut cancelled_rx, &mut stopped, |stop| {
                    xcode.build(request, log, stop)
                }),
            )
            .await;
        // The next build may start; this app only runs from here on.
        drop(guard);
        drop(ticket);
        let counts = out.diagnostics(built.diagnostics);
        if stopped {
            drop(booting);
            out.done(started, JobStatus::Cancelled, counts, None);
            return;
        }
        if built.status != JobStatus::Succeeded {
            drop(booting);
            out.done(started, built.status, counts, built.error);
            return;
        }

        let (log, lines) = mpsc::unbounded_channel();
        let launched = out
            .pump(lines, async {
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
        out.done(started, launched.status, counts, launched.error);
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
