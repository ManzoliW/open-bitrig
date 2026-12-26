//! The Android emulators and devices of the machine this `rigd` runs on,
//! shown as simulators (platform `android`), their screens, and runs.
//!
//! The same functions serve this machine's own clients and, through the
//! `android.*` methods, paired machines. `rig-android` builds with the
//! project's Gradle wrapper, in place or in the synced copy, installs and
//! launches with `adb`, and the app's logcat becomes the job's log, after
//! the same launch mark as an iOS run. The job, its cancel, its place in
//! the queue and "running again replaces the earlier run" are shared with
//! iOS (`sim.rs`, `build.rs`). See docs/decisions/008-android-emulator.md
//! and 026-android-on-other-machines.md.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use rig_android::{Android, BuildRequest, Device, DeviceKind};
use rig_proto::methods::{
    AndroidActParams, AndroidRunParams, BuildOptions, Diagnostic, JobInfo, JobStatus, LAUNCH_MARK,
    PLATFORM_ANDROID, RunStartParams, Screenshot, Simulator, TARGET_ANDROID_DEVICE,
    TARGET_ANDROID_EMU, TARGET_IOS_SIM, UiActed, UiSnapshot,
};
use rig_proto::rpc::RpcError;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::build::{self, Folders, JobOut, What, Work};
use crate::machines::{Machine, Platform};
use crate::principal::{self, Caller, Guest};
use crate::queue::{self, Lane};
use crate::{ServerState, sim};

/// How long an emulator may take to boot.
const BOOT_TIMEOUT: Duration = Duration::from_secs(300);
/// App output lines put in one `job.log` at most.
const LINES_PER_LOG: usize = 200;

fn failed(e: impl ToString) -> RpcError {
    RpcError::failed(e.to_string())
}

/// This machine's Android SDK, or why there is none.
pub(crate) fn sdk(state: &ServerState) -> Result<Arc<Android>, RpcError> {
    state.android.clone().ok_or_else(|| {
        RpcError::failed(
            "this machine has no Android SDK: install Android Studio, or set ANDROID_HOME to \
             the SDK's folder, then restart rigd",
        )
    })
}

/// What this machine's `rigd` can run apps on, for `node.info`.
pub(crate) fn targets(state: &ServerState) -> Vec<String> {
    let mut targets = Vec::new();
    if build::xcode(state).is_ok() {
        targets.push(TARGET_IOS_SIM.to_owned());
    }
    if state.android.is_some() {
        targets.push(TARGET_ANDROID_EMU.to_owned());
        targets.push(TARGET_ANDROID_DEVICE.to_owned());
    }
    targets
}

/// Whether `id` can only be an Android device's: an emulator's serial or
/// an AVD that is not running.
pub fn looks_android(id: &str) -> bool {
    id.starts_with("emulator-") || is_avd_id(id)
}

fn is_avd_id(id: &str) -> bool {
    id.starts_with("avd:")
}

/// An AVD that is not running has no serial yet.
fn has_serial(device: &Device) -> bool {
    !is_avd_id(&device.id)
}

pub fn to_simulator(device: Device) -> Simulator {
    Simulator {
        udid: device.id,
        name: device.name,
        runtime: device.runtime,
        state: device.state,
        platform: PLATFORM_ANDROID.to_owned(),
        physical: device.kind == DeviceKind::Physical,
        node: None,
    }
}

/// Back from [`to_simulator`], for a list another machine sent.
fn to_device(simulator: Simulator) -> Device {
    Device {
        kind: if simulator.physical {
            DeviceKind::Physical
        } else {
            DeviceKind::Emulator
        },
        id: simulator.udid,
        name: simulator.name,
        runtime: simulator.runtime,
        state: simulator.state,
    }
}

/// Whom a call is for. A phone is somebody's own, so other machines get to
/// see and use this one's only with `share_phones`; every way to a device
/// goes through [`Known`] or [`named`], which see to that.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Asker {
    /// A client of this machine: the app, the CLI, an agent.
    Client,
    /// Another machine, through the `android.*` methods, or a member of the
    /// organization using the hub from elsewhere, its owner included.
    Peer,
}

impl Asker {
    pub(crate) fn of(caller: &Caller) -> Self {
        if caller.local {
            Asker::Client
        } else {
            Asker::Peer
        }
    }

    /// Whom the current request is for. Outside one it is another machine,
    /// so that a forgotten `principal::carry` hides a phone, not shows it.
    pub(crate) fn here() -> Self {
        Self::of(&principal::caller())
    }

    fn may_use(self, state: &ServerState, device: &Device) -> bool {
        self == Asker::Client
            || state.node_config.share_phones
            || device.kind != DeviceKind::Physical
    }
}

/// This machine's devices, as far as the asker may know of them.
struct Known {
    devices: Vec<Device>,
    /// Phones that are not for the asker.
    private: Vec<Device>,
}

impl Known {
    async fn ask(state: &ServerState, android: &Android, asker: Asker) -> Result<Self, RpcError> {
        let all = android.devices().await.map_err(failed)?;
        let (devices, private) = all.into_iter().partition(|d| asker.may_use(state, d));
        Ok(Self { devices, private })
    }

    /// The device `wanted` names; says so when it is a private one.
    fn find(&self, wanted: &str) -> Result<Device, RpcError> {
        let name = wanted.strip_prefix("avd:").unwrap_or(wanted);
        find(&self.devices, wanted).map_err(|e| {
            let meant =
                |d: &Device| d.id.eq_ignore_ascii_case(wanted) || d.name.eq_ignore_ascii_case(name);
            if self.private.iter().any(meant) {
                private_phone(wanted)
            } else {
                e
            }
        })
    }
}

fn private_phone(wanted: &str) -> RpcError {
    RpcError::failed(format!(
        "{wanted} is a phone that its machine keeps to itself; its owner can share it with \
         `share_phones = true` under [node] in that machine's rig config, then restart rigd"
    ))
}

/// Added when a phone was looked for on another machine and not found.
pub(crate) const PHONES_ARE_PRIVATE: &str = "another machine's phones show up only with \
     `share_phones = true` under [node] in its rig config";

/// The device `wanted` names. `avd:<name>` also finds that emulator once
/// it runs, under its serial.
fn find(devices: &[Device], wanted: &str) -> Result<Device, RpcError> {
    if let Some(name) = wanted.strip_prefix("avd:")
        && let Some(running) = devices.iter().find(|d| d.name == name && has_serial(d))
    {
        return Ok(running.clone());
    }
    Android::choose(devices, Some(wanted)).map_err(failed)
}

/// [`find`], asking only that device when `wanted` is its serial, as it is
/// for a click on the preview: listing them all takes a second or more.
async fn named(
    state: &ServerState,
    android: &Android,
    asker: Asker,
    wanted: &str,
) -> Result<Device, RpcError> {
    if !is_avd_id(wanted)
        && let Ok(Some(device)) = android.device(wanted).await
    {
        return if asker.may_use(state, &device) {
            Ok(device)
        } else {
            Err(private_phone(wanted))
        };
    }
    Known::ask(state, android, asker).await?.find(wanted)
}

/// This machine's emulators and devices.
pub(crate) async fn list(state: &ServerState, asker: Asker) -> Result<Vec<Simulator>, RpcError> {
    let android = sdk(state)?;
    Ok(Known::ask(state, &android, asker)
        .await?
        .devices
        .into_iter()
        .map(to_simulator)
        .collect())
}

/// Starts the emulator named, else the one a run would use, and waits
/// until it is ready.
pub(crate) async fn boot(
    state: &ServerState,
    asker: Asker,
    wanted: Option<&str>,
) -> Result<Simulator, RpcError> {
    let android = sdk(state)?;
    let known = Known::ask(state, &android, asker).await?;
    let device = match wanted {
        Some(wanted) => known.find(wanted)?,
        None => choose_for_run(&known.devices, None, TARGET_ANDROID_EMU)?,
    };
    if has_serial(&device) && device.state == "Booted" {
        return Ok(to_simulator(device));
    }
    let (log, mut lines) = mpsc::unbounded_channel::<String>();
    let logging = tokio::spawn(async move {
        while let Some(line) = lines.recv().await {
            tracing::info!("{line}");
        }
    });
    let booted = android.boot(&device, BOOT_TIMEOUT, log).await;
    let _ = logging.await;
    Ok(to_simulator(booted.map_err(failed)?))
}

/// The device to look at: the one named, else a booted emulator.
async fn looked_at(
    state: &ServerState,
    android: &Android,
    asker: Asker,
    wanted: Option<&str>,
) -> Result<Device, RpcError> {
    let device = match wanted {
        Some(wanted) => named(state, android, asker, wanted).await?,
        None => choose_booted(&Known::ask(state, android, asker).await?.devices)?,
    };
    match device.trouble() {
        Some(trouble) => Err(RpcError::failed(trouble)),
        None => Ok(device),
    }
}

/// [`looked_at`] in a machine's list, for a device that has to run.
pub(crate) fn choose_to_look_at(
    simulators: Vec<Simulator>,
    wanted: Option<&str>,
) -> Result<Simulator, RpcError> {
    let devices: Vec<Device> = simulators.into_iter().map(to_device).collect();
    let device = match wanted {
        Some(wanted) => find(&devices, wanted)?,
        None => choose_booted(&devices)?,
    };
    if let Some(trouble) = device.trouble() {
        return Err(RpcError::failed(trouble));
    }
    if !has_serial(&device) {
        return Err(not_running(&device));
    }
    Ok(to_simulator(device))
}

/// The emulator that runs. A phone is somebody's own, with all their apps
/// on it, so it is never picked unasked.
fn choose_booted(devices: &[Device]) -> Result<Device, RpcError> {
    let booted = |kind| {
        devices
            .iter()
            .find(|d| d.kind == kind && d.state == "Booted" && has_serial(d))
    };
    if let Some(emulator) = booted(DeviceKind::Emulator) {
        return Ok(emulator.clone());
    }
    Err(RpcError::failed(
        if let Some(phone) = booted(DeviceKind::Physical) {
            format!(
                "no run is going and no emulator is running; to use the phone {} ({}), start \
                 the app on it with `rig run`, or name it",
                phone.name, phone.id
            )
        } else {
            devices.iter().find_map(Device::trouble).unwrap_or_else(|| {
                "no Android emulator or device is running; start the app with `rig run`, or \
                     name a device"
                    .to_owned()
            })
        },
    ))
}

fn not_running(device: &Device) -> RpcError {
    RpcError::failed(format!(
        "{} is not running; `rig sim boot {}` or `rig run` starts it",
        device.name, device.name
    ))
}

/// The device whose UI to read or drive: the one named, else a booted
/// emulator.
pub(crate) async fn ui_device(
    state: &ServerState,
    asker: Asker,
    wanted: Option<&str>,
) -> Result<(Arc<Android>, Simulator), RpcError> {
    if !state.node_config.ui_control {
        return Err(RpcError::failed(
            "UI control is off on this machine: set `ui_control = true` under [node] in its rig \
             config and restart rigd",
        ));
    }
    let android = sdk(state)?;
    let device = looked_at(state, &android, asker, wanted).await?;
    if !has_serial(&device) {
        return Err(not_running(&device));
    }
    Ok((android, to_simulator(device)))
}

/// The elements on a device's screen. `patient` waits longer for a screen
/// that keeps moving.
pub(crate) async fn snapshot(
    state: &ServerState,
    asker: Asker,
    wanted: Option<&str>,
    patient: bool,
) -> Result<UiSnapshot, RpcError> {
    let (android, simulator) = ui_device(state, asker, wanted).await?;
    let tree = android
        .ui_snapshot(&simulator.udid, patient)
        .await
        .map_err(failed)?;
    Ok(UiSnapshot { simulator, tree })
}

pub(crate) async fn act(
    state: &ServerState,
    asker: Asker,
    params: AndroidActParams,
) -> Result<UiActed, RpcError> {
    let (android, simulator) = ui_device(state, asker, params.device.as_deref()).await?;
    let done = android
        .ui_act(&simulator.udid, &params.action)
        .await
        .map_err(failed)?;
    Ok(UiActed { simulator, done })
}

/// A device's screen: a PNG, base64.
pub(crate) async fn screenshot(
    state: &ServerState,
    asker: Asker,
    wanted: Option<&str>,
) -> Result<Screenshot, RpcError> {
    let android = sdk(state)?;
    let device = looked_at(state, &android, asker, wanted).await?;
    if !has_serial(&device) {
        return Err(not_running(&device));
    }
    let png = android.screenshot(&device.id).await.map_err(failed)?;
    Ok(Screenshot {
        simulator: to_simulator(device),
        png: BASE64.encode(png),
    })
}

/// A device's screen as PNG frames, tagged `stream`, while the returned
/// task runs. An emulator still starting is fine: the stream waits for it.
pub(crate) async fn stream_start(
    state: &ServerState,
    asker: Asker,
    wanted: Option<&str>,
    frames: mpsc::Sender<Vec<u8>>,
    stream: u32,
) -> Result<(Simulator, JoinHandle<()>), RpcError> {
    let android = sdk(state)?;
    let device = looked_at(state, &android, asker, wanted).await?;
    let name = device.name.clone();
    let serial = Arc::new(Mutex::new(has_serial(&device).then(|| device.id.clone())));
    let task = sim::screen_loop(frames, stream, device.id.clone(), move || {
        let android = Arc::clone(&android);
        let serial = Arc::clone(&serial);
        let name = name.clone();
        async move {
            let known = serial.lock().unwrap_or_else(|p| p.into_inner()).clone();
            let id = match known {
                Some(id) => id,
                // Started from its AVD: find its serial once it runs. A
                // phone may go by the same name.
                None => {
                    let devices = android.devices().await.map_err(|e| e.to_string())?;
                    let running = devices
                        .into_iter()
                        .find(|d| d.kind == DeviceKind::Emulator && d.name == name && has_serial(d))
                        .ok_or_else(|| format!("{name} is not running yet"))?;
                    *serial.lock().unwrap_or_else(|p| p.into_inner()) = Some(running.id.clone());
                    running.id
                }
            };
            android.screenshot(&id).await.map_err(|e| e.to_string())
        }
    });
    Ok((to_simulator(device), task))
}

/// The device for a run: the one named, else (by `target`) an emulator or
/// a physical device as [`Android::choose`] prefers.
fn choose_for_run(
    devices: &[Device],
    wanted: Option<&str>,
    target: &str,
) -> Result<Device, RpcError> {
    if let Some(wanted) = wanted {
        return find(devices, wanted);
    }
    let kind = if target == TARGET_ANDROID_DEVICE {
        DeviceKind::Physical
    } else {
        DeviceKind::Emulator
    };
    let pool: Vec<Device> = devices.iter().filter(|d| d.kind == kind).cloned().collect();
    if pool.is_empty() {
        return Err(RpcError::failed(match kind {
            DeviceKind::Emulator => {
                "no Android emulator there; create one in Android Studio › Device Manager"
            }
            DeviceKind::Physical => {
                "no Android device is connected; plug one in with USB debugging on, or pair \
                 one with `adb pair`"
            }
        }));
    }
    Android::choose(&pool, None).map_err(failed)
}

/// `run.start` with an Android target, on `machine`: returns the job at
/// once; the work goes on in a task.
pub(crate) async fn run_start(
    state: &Arc<ServerState>,
    params: RunStartParams,
    target: &str,
    machine: Machine,
) -> Result<JobInfo, RpcError> {
    let folder =
        std::path::absolute(&params.path).map_err(|e| RpcError::invalid_params(e.to_string()))?;
    if !folder.is_dir() {
        return Err(RpcError::failed(format!(
            "{} is not a folder",
            folder.display()
        )));
    }
    // The job's project is the repository, as for iOS, and `dir` the Gradle
    // project's folder in it.
    let (root, dir) = build::locate_on(state, &machine, &params.path).await?;
    let devices: Vec<Device> = sim::sims_on(state, Platform::Android, &machine)
        .await?
        .into_iter()
        .map(to_device)
        .collect();
    let device =
        choose_for_run(&devices, params.simulator.as_deref(), target).map_err(|mut e| {
            let phone = params.simulator.is_some() || target == TARGET_ANDROID_DEVICE;
            if phone && (machine.link().is_some() || Asker::here() == Asker::Peer) {
                e.message = format!("{} ({PHONES_ARE_PRIVATE})", e.message);
            }
            e
        })?;
    // Now, not after minutes of Gradle.
    if let Some(trouble) = device.trouble() {
        return Err(RpcError::failed(trouble));
    }
    let app = params.build.scheme.clone().unwrap_or_else(|| {
        folder.file_name().map_or_else(
            || "project".to_owned(),
            |f| f.to_string_lossy().into_owned(),
        )
    });
    let (info, cancel) = state.jobs.create(
        "run",
        root.to_string_lossy().into_owned(),
        machine.name.clone(),
        format!("{app} on {}", device.name),
        Some(machine.tag(to_simulator(device.clone()))),
    );
    let key = (
        root.clone(),
        machine.name.clone(),
        Platform::Android,
        sim::run_owner(&info),
    );
    let work = Work {
        root,
        dir,
        what: What::RunAndroid {
            device: device.id,
            build: params.build,
        },
        hello: String::new(),
    };
    sim::spawn_run(state, &info, key, machine, work, cancel);
    Ok(info)
}

/// `android.run` on the node: starts the run and returns its cancel handle.
/// Dropping the handle (the link did) stops it too.
pub(crate) fn node_run(
    state: &Arc<ServerState>,
    out: mpsc::UnboundedSender<String>,
    guest: Guest,
    params: AndroidRunParams,
) -> Result<oneshot::Sender<()>, RpcError> {
    let folders = build::synced(state, &guest.name, &params.project, &params.dir)?;
    let out = JobOut::new(state, out, params.job_id);
    let (device, build) = (params.device, params.build);
    run_in(state, out, Asker::Peer, &guest, folders, device, build)
}

/// Builds in `folders` when the job's turn comes, then launches on
/// `device`, telling `out`.
pub(crate) fn run_in(
    state: &Arc<ServerState>,
    out: JobOut,
    asker: Asker,
    guest: &Guest,
    folders: Folders,
    device: String,
    options: BuildOptions,
) -> Result<oneshot::Sender<()>, RpcError> {
    let android = sdk(state)?;
    let limits = queue::limits(state, Lane::Android);
    let queue = &state.node_builds.queue;
    let mut ticket = queue.take(guest, &out.id, Lane::Android, limits)?;
    let (cancel, mut cancelled) = oneshot::channel();
    tracing::info!(job = out.id, peer = guest.name, root = %folders.root.display(), device, "run started");
    let state = Arc::clone(state);
    tokio::spawn(async move {
        let started = Instant::now();
        if !out.turn(&mut ticket, &mut cancelled).await {
            out.done(started, JobStatus::Cancelled, (0, 0), None);
            return;
        }
        let mut counts = (0, 0);
        let result = async {
            let guard = build::claim(&state, &folders.root, Lane::Android)?;
            let device = named(&state, &android, asker, &device)
                .await
                .map_err(|e| e.message)?;
            let built = build_and_boot(
                &android,
                &out,
                device,
                &folders,
                options,
                &mut counts,
                &mut cancelled,
            )
            .await;
            // The next build may start; this app only runs from here on.
            drop(guard);
            drop(ticket);
            match built? {
                Built::Ended(status) => Ok(status),
                Built::Ready { apk, name, booting } => {
                    launch(&android, &out, &apk, &name, booting, &mut cancelled).await
                }
            }
        }
        .await;
        match result {
            Ok(status) => out.done(started, status, counts, None),
            Err(error) => out.done(started, JobStatus::Failed, counts, Some(error)),
        }
    });
    Ok(cancel)
}

enum Built {
    /// It failed or was cancelled.
    Ended(JobStatus),
    Ready {
        apk: std::path::PathBuf,
        /// The device's name.
        name: String,
        booting: Boot,
    },
}

/// Builds, booting the device meanwhile: both take a while.
async fn build_and_boot(
    android: &Arc<Android>,
    out: &JobOut,
    device: Device,
    folders: &Folders,
    options: BuildOptions,
    counts: &mut (u32, u32),
    cancel: &mut oneshot::Receiver<()>,
) -> Result<Built, String> {
    let runtime = if device.runtime.is_empty() {
        String::new()
    } else {
        format!("{}, ", device.runtime)
    };
    out.log(format!(
        "rig: running on {} ({runtime}{})\n",
        device.name, device.id
    ));
    let name = device.name.clone();
    let booting = if has_serial(&device) && device.state == "Booted" {
        Boot::Ready(device.id)
    } else {
        let (android, out) = (Arc::clone(android), out.clone());
        let (log, lines) = mpsc::unbounded_channel();
        Boot::Pending(tokio::spawn(async move {
            out.pump(lines, android.boot(&device, BOOT_TIMEOUT, log))
                .await
        }))
    };

    let request = BuildRequest {
        dir: folders.dir.clone(),
        configuration: options.configuration.unwrap_or_else(|| "Debug".to_owned()),
        module: options.scheme,
    };
    let (log, lines) = mpsc::unbounded_channel();
    let (stop, stopped) = oneshot::channel();
    let mut cancelled = false;
    let built = out
        .pump(lines, async {
            let build = android.build(&request, log, stopped);
            tokio::pin!(build);
            tokio::select! {
                outcome = &mut build => outcome,
                _ = &mut *cancel => {
                    cancelled = true;
                    let _ = stop.send(());
                    build.await
                }
            }
        })
        .await;
    let built = match built {
        Ok(built) => built,
        Err(e) => {
            booting.abort();
            return Err(e.to_string());
        }
    };
    let local = |d| from_root(d, &folders.dir, &folders.inside);
    *counts = out.diagnostics(built.diagnostics.into_iter().map(local).collect());
    if cancelled || built.status != JobStatus::Succeeded {
        booting.abort();
        return Ok(Built::Ended(if cancelled {
            JobStatus::Cancelled
        } else {
            built.status
        }));
    }
    let Some(apk) = built.apk else {
        booting.abort();
        return Err("the build succeeded but made no APK".to_owned());
    };
    Ok(Built::Ready { apk, name, booting })
}

/// Installs and launches once the device has booted, then follows the
/// app's output until it ends or the job is cancelled.
async fn launch(
    android: &Android,
    out: &JobOut,
    apk: &Path,
    name: &str,
    booting: Boot,
    cancel: &mut oneshot::Receiver<()>,
) -> Result<JobStatus, String> {
    let app = match android.app_id(apk).await {
        Ok(app) => app,
        Err(e) => {
            booting.abort();
            return Err(e.to_string());
        }
    };
    let serial = match booting {
        Boot::Ready(serial) => serial,
        Boot::Pending(mut task) => {
            if !task.is_finished() {
                out.log(format!("rig: waiting for {name} to boot\n"));
            }
            tokio::select! {
                booted = &mut task => match booted {
                    Ok(Ok(device)) => device.id,
                    Ok(Err(e)) => return Err(format!("cannot boot {name}: {e}")),
                    Err(e) => return Err(e.to_string()),
                },
                _ = &mut *cancel => {
                    task.abort();
                    return Ok(JobStatus::Cancelled);
                }
            }
        }
    };

    let apk_name = apk.file_name().map_or_else(
        || apk.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    out.log(format!("rig: installing {apk_name}\n"));
    let launched = tokio::select! {
        launched = android.install_and_launch(&serial, apk) => {
            launched.map_err(|e| e.to_string())?
        }
        _ = &mut *cancel => {
            stop_app(android, out, &serial, &app.package).await;
            return Ok(JobStatus::Cancelled);
        }
    };
    // After the install and `am start`, as iOS logs it just before
    // `simctl launch`: clients (`rig run --detach`, MCP `run`) give the app
    // a few seconds from this line to print, and installing can take that
    // long by itself. Output already read waits in the channel, after it.
    out.log(format!("{LAUNCH_MARK}{}\n", app.package));
    let mut output = launched.output;
    loop {
        tokio::select! {
            line = output.recv() => {
                let Some(line) = line else {
                    return Ok(JobStatus::Succeeded);
                };
                let mut text = String::new();
                push_line(&mut text, &line);
                for _ in 1..LINES_PER_LOG {
                    match output.try_recv() {
                        Ok(line) => push_line(&mut text, &line),
                        Err(_) => break,
                    }
                }
                out.log(text);
            }
            _ = &mut *cancel => {
                stop_app(android, out, &serial, &app.package).await;
                return Ok(JobStatus::Cancelled);
            }
        }
    }
}

/// The run's device: booted already, or booting in a task.
enum Boot {
    Ready(String),
    Pending(JoinHandle<Result<Device, rig_android::AndroidError>>),
}

impl Boot {
    /// Stops waiting for the boot. An emulator rig started keeps going: it
    /// is detached, so the next run finds it booted.
    fn abort(self) {
        if let Boot::Pending(task) = self {
            task.abort();
        }
    }
}

async fn stop_app(android: &Android, out: &JobOut, serial: &str, package: &str) {
    out.log(format!("rig: stopping {package}\n"));
    if let Err(e) = android.stop(serial, package).await {
        out.log(format!("rig: cannot stop {package}: {e}\n"));
    }
}

fn push_line(text: &mut String, line: &str) {
    text.push_str(line.trim_end_matches(['\r', '\n']));
    text.push('\n');
}

/// A diagnostic's file relative to the Gradle project `dir` (with this
/// OS's separators) becomes relative to the job's project, as for iOS:
/// `prefix` (the Gradle project's folder in it, `/`-joined) then the file,
/// with `/` separators. Its `path` is the file on this machine.
fn from_root(mut diagnostic: Diagnostic, dir: &Path, prefix: &str) -> Diagnostic {
    let Some(file) = diagnostic.file.as_deref().map(Path::new) else {
        return diagnostic;
    };
    let inside = if file.is_absolute() {
        // Gradle names real paths; `dir` may lead there through a symlink.
        std::fs::canonicalize(dir)
            .ok()
            .and_then(|real| Some(file.strip_prefix(real).ok()?.to_owned()))
    } else {
        Some(file.to_owned())
    };
    let Some(inside) = inside else {
        diagnostic.path = Some(file.to_string_lossy().into_owned());
        return diagnostic;
    };
    let parts = inside
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned());
    let relative: Vec<String> = (!prefix.is_empty())
        .then(|| prefix.to_owned())
        .into_iter()
        .chain(parts)
        .collect();
    diagnostic.path = Some(dir.join(&inside).to_string_lossy().into_owned());
    diagnostic.file = Some(relative.join("/"));
    diagnostic
}

#[cfg(test)]
mod tests {
    use super::*;
    use rig_proto::methods::Severity;

    fn device(id: &str, name: &str, kind: DeviceKind, state: &str) -> Device {
        Device {
            id: id.into(),
            name: name.into(),
            runtime: String::new(),
            kind,
            state: state.into(),
        }
    }

    #[test]
    fn android_ids_are_recognised() {
        assert!(looks_android("emulator-5554"));
        assert!(looks_android("avd:Medium_Phone"));
        assert!(!looks_android("iPhone 17"));
        assert!(!looks_android("0D6C1C1B-1A3E-4C2B-9F3B-0F4E3C3F6E21"));
    }

    #[test]
    fn an_avd_is_found_under_its_serial_once_running() {
        let devices = [
            device("emulator-5556", "Tablet", DeviceKind::Emulator, "Booting"),
            device("avd:Tablet", "Tablet", DeviceKind::Emulator, "Shutdown"),
        ];
        assert_eq!(find(&devices, "avd:Tablet").unwrap().id, "emulator-5556");
        let stopped = [device(
            "avd:Tablet",
            "Tablet",
            DeviceKind::Emulator,
            "Shutdown",
        )];
        let error = choose_booted(&stopped).unwrap_err();
        assert!(error.message.contains("no Android emulator"), "{error}");
    }

    #[test]
    fn a_locked_phone_says_so_when_nothing_else_runs() {
        let phone = device("R58M", "Galaxy", DeviceKind::Physical, "Unauthorized");
        let error = choose_booted(std::slice::from_ref(&phone)).unwrap_err();
        assert!(error.message.contains("has not allowed"), "{error}");
        // One that is ready is named, not picked.
        let ready = device("R58N", "Pixel", DeviceKind::Physical, "Booted");
        let error = choose_booted(&[phone.clone(), ready]).unwrap_err();
        assert!(error.message.contains("Pixel (R58N)"), "{error}");
        let error = choose_for_run(&[phone], None, TARGET_ANDROID_DEVICE).unwrap_err();
        assert!(error.message.contains("has not allowed"), "{error}");
    }

    #[test]
    fn runs_without_a_candidate_say_what_to_do() {
        let emulators = [device(
            "emulator-5554",
            "Phone",
            DeviceKind::Emulator,
            "Booted",
        )];
        let error = choose_for_run(&emulators, None, TARGET_ANDROID_DEVICE).unwrap_err();
        assert!(error.message.contains("USB debugging"), "{error}");
        let error = choose_for_run(&[], None, TARGET_ANDROID_EMU).unwrap_err();
        assert!(error.message.contains("Device Manager"), "{error}");
    }

    /// The link to the machine that asked is what holds the handle.
    #[tokio::test]
    async fn an_app_stops_when_nobody_holds_its_handle() {
        let home = tempfile::tempdir().unwrap();
        let tokens = rig_core::auth::ensure_local_token(home.path()).unwrap();
        let state = ServerState::new(tokens, home.path().to_owned())
            .unwrap()
            .with_android(Some(Android::replay()));
        let (state, project) = (Arc::new(state), tempfile::tempdir().unwrap());
        let folders = Folders::here(&state, project.path(), "").unwrap();
        let (tx, mut notes) = mpsc::unbounded_channel();
        let out = JobOut::new(&state, tx, "1".into());
        let device = "emulator-5554".to_owned();
        let handle = run_in(
            &state,
            out,
            Asker::Peer,
            &Guest::default(),
            folders,
            device,
            BuildOptions::default(),
        );
        let mut handle = Some(handle.unwrap());
        let mut heard = String::new();
        while let Some(note) = notes.recv().await {
            heard.push_str(&note);
            if note.contains("HelloRig started") {
                handle.take();
            }
        }
        assert!(heard.contains("rig: stopping dev.rig.hellorig"), "{heard}");
        assert!(heard.contains("\"status\":\"cancelled\""), "{heard}");
    }

    #[test]
    fn diagnostics_become_project_relative() {
        let dir = Path::new("work").join("repo").join("android");
        let file = Path::new("app").join("src").join("Main.kt");
        let d = Diagnostic {
            severity: Severity::Error,
            message: "x".into(),
            file: Some(file.to_string_lossy().into_owned()),
            path: None,
            line: Some(8),
            column: Some(13),
            category: None,
        };
        let local = from_root(d.clone(), &dir, "android");
        assert_eq!(local.file.as_deref(), Some("android/app/src/Main.kt"));
        assert_eq!(
            local.path.as_deref(),
            Some(&*dir.join(&file).to_string_lossy())
        );
        let at_root = from_root(d, &dir, "");
        assert_eq!(at_root.file.as_deref(), Some("app/src/Main.kt"));
    }
}
