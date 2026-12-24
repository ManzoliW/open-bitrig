//! Android on this machine: its emulators and devices, shown as simulators
//! (platform `android`), their screens, and runs.
//!
//! An Android run needs no node and no sync: `rig-android` builds with the
//! project's Gradle wrapper here, installs and launches with `adb`, and the
//! app's logcat becomes the job's log, after the same launch mark as an iOS
//! run. The job, its cancel and "running again replaces the earlier run"
//! are the iOS run's (see `sim.rs`). See docs/decisions/008-android-emulator.md.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use rig_android::{Android, BuildRequest, Device, DeviceKind};
use rig_proto::methods::{
    Diagnostic, JobInfo, JobStatus, LAUNCH_MARK, PLATFORM_ANDROID, RunStartParams, Screenshot,
    SimStream, Simulator, TARGET_ANDROID_DEVICE, TARGET_ANDROID_EMU, TARGET_IOS_SIM, TARGETS,
};
use rig_proto::rpc::RpcError;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::build::{self, pump_into};
use crate::{ServerState, sim};

/// How long an emulator may take to boot.
const BOOT_TIMEOUT: Duration = Duration::from_secs(300);
/// App output lines put in one `job.log` at most.
const LINES_PER_LOG: usize = 200;

fn failed(e: impl ToString) -> RpcError {
    RpcError::failed(e.to_string())
}

/// This machine's Android SDK, or why there is none.
fn sdk(state: &ServerState) -> Result<Arc<Android>, RpcError> {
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
    if state.xcode.is_some() {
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
    }
}

async fn devices(android: &Android) -> Result<Vec<Device>, RpcError> {
    android.devices().await.map_err(failed)
}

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
async fn named(android: &Android, wanted: &str) -> Result<Device, RpcError> {
    if !is_avd_id(wanted)
        && let Ok(Some(device)) = android.device(wanted).await
    {
        return Ok(device);
    }
    find(&devices(android).await?, wanted)
}

/// Whether `wanted` names one of this machine's Android devices.
async fn names_device(android: &Android, wanted: &str) -> bool {
    looks_android(wanted)
        || matches!(android.device(wanted).await, Ok(Some(_)))
        || android.devices().await.is_ok_and(|devices| {
            devices
                .iter()
                .any(|d| d.id == wanted || d.name.eq_ignore_ascii_case(wanted))
        })
}

/// Whether a `sim.*` call (naming `node` and `simulator`) is about this
/// machine's Android devices rather than a node's iOS simulators: it names
/// this machine or an Android device, or no Mac is paired.
pub(crate) async fn is_local(
    state: &ServerState,
    node: Option<&str>,
    simulator: Option<&str>,
) -> bool {
    let Some(android) = &state.android else {
        return false;
    };
    if let Some(node) = node {
        return node == state.name();
    }
    match simulator {
        Some(wanted) => names_device(android, wanted).await || state.nodes.is_empty(),
        None => state.nodes.is_empty(),
    }
}

/// The target of a `run.start`: the one asked for; else Android when the
/// simulator named is an Android device or this machine is the node named;
/// else iOS when a Mac is paired; else the Android emulator when there is
/// an SDK.
pub(crate) async fn run_target(
    state: &ServerState,
    params: &RunStartParams,
) -> Result<&'static str, RpcError> {
    if let Some(target) = &params.target {
        let target = TARGETS.into_iter().find(|t| t == target).ok_or_else(|| {
            RpcError::invalid_params(format!(
                "unknown target {target}; use {}",
                TARGETS.join(", ")
            ))
        })?;
        if target != TARGET_IOS_SIM
            && let Some(node) = &params.node
            && node != state.name()
        {
            return Err(RpcError::invalid_params(format!(
                "{target} runs on this machine ({}), not on {node}; leave the node out",
                state.name()
            )));
        }
        return Ok(target);
    }
    if is_local(state, params.node.as_deref(), params.simulator.as_deref()).await {
        return Ok(TARGET_ANDROID_EMU);
    }
    if params.node.is_some() || !state.nodes.is_empty() {
        return Ok(TARGET_IOS_SIM);
    }
    Err(RpcError::failed(
        "nothing to run on: pair a Mac for iOS (`rig pair` on the Mac, then `rig node add`), \
         or install the Android SDK (or set ANDROID_HOME) for Android",
    ))
}

/// `sim.list`, Android half.
pub(crate) async fn list(state: &ServerState) -> Result<Vec<Simulator>, RpcError> {
    let android = sdk(state)?;
    Ok(devices(&android)
        .await?
        .into_iter()
        .map(to_simulator)
        .collect())
}

/// `sim.boot` for an Android device: the one named, else the one a run
/// would use.
pub(crate) async fn boot(state: &ServerState, wanted: Option<&str>) -> Result<Simulator, RpcError> {
    let android = sdk(state)?;
    let devices = devices(&android).await?;
    let device = match wanted {
        Some(wanted) => find(&devices, wanted)?,
        None => Android::choose(&devices, None).map_err(failed)?,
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

/// The device to look at: the one named, else a booted emulator, else a
/// booted device.
async fn looked_at(android: &Android, wanted: Option<&str>) -> Result<Device, RpcError> {
    let device = match wanted {
        Some(wanted) => named(android, wanted).await?,
        None => choose_booted(&devices(android).await?)?,
    };
    match device.trouble() {
        Some(trouble) => Err(RpcError::failed(trouble)),
        None => Ok(device),
    }
}

fn choose_booted(devices: &[Device]) -> Result<Device, RpcError> {
    let booted = |kind| {
        devices
            .iter()
            .find(|d| d.kind == kind && d.state == "Booted" && has_serial(d))
    };
    booted(DeviceKind::Emulator)
        .or_else(|| booted(DeviceKind::Physical))
        .cloned()
        .ok_or_else(|| {
            let trouble = devices.iter().find_map(Device::trouble);
            RpcError::failed(trouble.unwrap_or_else(|| {
                "no Android emulator or device is running; start the app with `rig run`, or \
                 name a device"
                    .to_owned()
            }))
        })
}

fn not_running(device: &Device) -> RpcError {
    RpcError::failed(format!(
        "{} is not running; `rig sim boot {}` or `rig run` starts it",
        device.name, device.name
    ))
}

/// The device whose UI to read or drive: the one named (or the run's),
/// else a booted emulator. A phone is somebody's own, with all their apps
/// on it, so it is never picked unasked.
pub(crate) async fn ui_device(
    state: &ServerState,
    wanted: Option<&str>,
) -> Result<(Arc<Android>, Simulator), RpcError> {
    let android = sdk(state)?;
    let device = looked_at(&android, wanted).await?;
    if !has_serial(&device) {
        return Err(not_running(&device));
    }
    if wanted.is_none() && device.kind == DeviceKind::Physical {
        return Err(RpcError::failed(format!(
            "no run is going and no emulator is running; to read or drive the phone {}, start \
             the app on it with `rig run`, or name it: {}",
            device.name, device.id
        )));
    }
    Ok((android, to_simulator(device)))
}

/// `sim.screenshot` for an Android device: a PNG, base64.
pub(crate) async fn screenshot(
    state: &ServerState,
    wanted: Option<&str>,
) -> Result<Screenshot, RpcError> {
    let android = sdk(state)?;
    let device = looked_at(&android, wanted).await?;
    if !has_serial(&device) {
        return Err(not_running(&device));
    }
    let png = android.screenshot(&device.id).await.map_err(failed)?;
    Ok(Screenshot {
        simulator: to_simulator(device),
        png: BASE64.encode(png),
    })
}

/// `sim.stream.start` for an Android device: its screen as PNG frames,
/// tagged `local_id`, while the returned task runs. An emulator still
/// starting is fine: the stream waits for it.
pub(crate) async fn stream_start(
    state: &ServerState,
    wanted: Option<&str>,
    frames: mpsc::Sender<Vec<u8>>,
    local_id: u32,
) -> Result<(SimStream, JoinHandle<()>), RpcError> {
    let android = sdk(state)?;
    let device = looked_at(&android, wanted).await?;
    let name = device.name.clone();
    let serial = Arc::new(Mutex::new(has_serial(&device).then(|| device.id.clone())));
    let task = sim::screen_loop(frames, local_id, device.id.clone(), move || {
        let android = Arc::clone(&android);
        let serial = Arc::clone(&serial);
        let name = name.clone();
        async move {
            let known = serial.lock().unwrap_or_else(|p| p.into_inner()).clone();
            let id = match known {
                Some(id) => id,
                // Started from its AVD: find its serial once it runs.
                None => {
                    let devices = android.devices().await.map_err(|e| e.to_string())?;
                    let running = devices
                        .into_iter()
                        .find(|d| d.name == name && has_serial(d))
                        .ok_or_else(|| format!("{name} is not running yet"))?;
                    *serial.lock().unwrap_or_else(|p| p.into_inner()) = Some(running.id.clone());
                    running.id
                }
            };
            android.screenshot(&id).await.map_err(|e| e.to_string())
        }
    });
    Ok((
        SimStream {
            stream: local_id,
            simulator: to_simulator(device),
        },
        task,
    ))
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
                "no Android emulator on this machine; create one in Android Studio › Device \
                 Manager"
            }
            DeviceKind::Physical => {
                "no Android device is connected; plug one in with USB debugging on, or pair \
                 one with `adb pair`"
            }
        }));
    }
    Android::choose(&pool, None).map_err(failed)
}

/// `run.start` with an Android target: returns the job at once; the work
/// goes on in a task.
pub(crate) async fn run_start(
    state: &Arc<ServerState>,
    params: RunStartParams,
    target: &str,
) -> Result<JobInfo, RpcError> {
    let android = sdk(state)?;
    let dir =
        std::path::absolute(&params.path).map_err(|e| RpcError::invalid_params(e.to_string()))?;
    if !dir.is_dir() {
        return Err(RpcError::failed(format!(
            "{} is not a folder",
            dir.display()
        )));
    }
    // The job's project is the repository, as for iOS, and `prefix` the
    // Gradle project's folder in it; a Gradle project outside one is fine
    // too.
    let (root, prefix) = build::locate(state, &params.path)
        .await
        .unwrap_or_else(|_| (dir.clone(), String::new()));
    let device = choose_for_run(
        &devices(&android).await?,
        params.simulator.as_deref(),
        target,
    )?;
    // Now, not after minutes of Gradle.
    if let Some(trouble) = device.trouble() {
        return Err(RpcError::failed(trouble));
    }
    let app = params.build.scheme.clone().unwrap_or_else(|| {
        dir.file_name().map_or_else(
            || "project".to_owned(),
            |f| f.to_string_lossy().into_owned(),
        )
    });
    let node = state.name().to_owned();
    let (info, cancel) = state.jobs.create(
        "run",
        root.to_string_lossy().into_owned(),
        node.clone(),
        format!("{app} on {}", device.name),
        Some(to_simulator(device.clone())),
    );
    let request = BuildRequest {
        dir,
        configuration: params
            .build
            .configuration
            .unwrap_or_else(|| "Debug".to_owned()),
        module: params.build.scheme,
    };
    sim::spawn_run(
        state,
        &info,
        (root.clone(), node),
        cancel,
        move |state, id, cancel| async move {
            run(&state, &android, &id, device, request, &prefix, cancel).await
        },
    );
    Ok(info)
}

/// Boots (while building), builds, installs, launches, then follows the
/// app's output until it ends or the job is cancelled.
async fn run(
    state: &Arc<ServerState>,
    android: &Arc<Android>,
    id: &str,
    device: Device,
    request: BuildRequest,
    prefix: &str,
    mut cancel: oneshot::Receiver<()>,
) -> Result<JobStatus, String> {
    let jobs = &state.jobs;
    let runtime = if device.runtime.is_empty() {
        String::new()
    } else {
        format!("{}, ", device.runtime)
    };
    jobs.log(
        id,
        format!("rig: running on {} ({runtime}{})\n", device.name, device.id),
    );

    // Boot while building: both take a while.
    let name = device.name.clone();
    let booting = if has_serial(&device) && device.state == "Booted" {
        Boot::Ready(device.id)
    } else {
        let (state, android, id) = (Arc::clone(state), Arc::clone(android), id.to_owned());
        let (log, lines) = mpsc::unbounded_channel();
        Boot::Pending(tokio::spawn(async move {
            pump_into(
                |text| state.jobs.log(&id, text),
                lines,
                android.boot(&device, BOOT_TIMEOUT, log),
            )
            .await
        }))
    };

    let (log, lines) = mpsc::unbounded_channel();
    let (stop, stopped) = oneshot::channel();
    let mut cancelled = false;
    let built = pump_into(|text| jobs.log(id, text), lines, async {
        let build = android.build(&request, log, stopped);
        tokio::pin!(build);
        tokio::select! {
            outcome = &mut build => outcome,
            _ = &mut cancel => {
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
    for diagnostic in built.diagnostics {
        jobs.diagnostic(id, to_local(diagnostic, &request.dir, prefix));
    }
    if cancelled || built.status != JobStatus::Succeeded {
        booting.abort();
        return Ok(if cancelled {
            JobStatus::Cancelled
        } else {
            built.status
        });
    }
    let Some(apk) = built.apk else {
        booting.abort();
        return Err("the build succeeded but made no APK".to_owned());
    };
    let app = match android.app_id(&apk).await {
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
                jobs.log(id, format!("rig: waiting for {name} to boot\n"));
            }
            tokio::select! {
                booted = &mut task => match booted {
                    Ok(Ok(device)) => device.id,
                    Ok(Err(e)) => return Err(format!("cannot boot {name}: {e}")),
                    Err(e) => return Err(e.to_string()),
                },
                _ = &mut cancel => {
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
    jobs.log(id, format!("rig: installing {apk_name}\n"));
    let launched = tokio::select! {
        launched = android.install_and_launch(&serial, &apk) => launched.map_err(|e| e.to_string())?,
        _ = &mut cancel => {
            stop_app(state, android, id, &serial, &app.package).await;
            return Ok(JobStatus::Cancelled);
        }
    };
    // After the install and `am start`, as iOS logs it just before
    // `simctl launch`: clients (`rig run --detach`, MCP `run`) give the app
    // a few seconds from this line to print, and installing can take that
    // long by itself. Output already read waits in the channel, after it.
    jobs.log(id, format!("{LAUNCH_MARK}{}\n", app.package));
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
                jobs.log(id, text);
            }
            _ = &mut cancel => {
                stop_app(state, android, id, &serial, &app.package).await;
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

async fn stop_app(state: &ServerState, android: &Android, id: &str, serial: &str, package: &str) {
    state.jobs.log(id, format!("rig: stopping {package}\n"));
    if let Err(e) = android.stop(serial, package).await {
        state
            .jobs
            .log(id, format!("rig: cannot stop {package}: {e}\n"));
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
fn to_local(mut diagnostic: Diagnostic, dir: &Path, prefix: &str) -> Diagnostic {
    if let Some(file) = &diagnostic.file {
        let file = Path::new(file);
        if file.is_absolute() {
            diagnostic.path = Some(file.to_string_lossy().into_owned());
        } else {
            let parts = file
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned());
            let relative: Vec<String> = (!prefix.is_empty())
                .then(|| prefix.to_owned())
                .into_iter()
                .chain(parts)
                .collect();
            diagnostic.path = Some(dir.join(file).to_string_lossy().into_owned());
            diagnostic.file = Some(relative.join("/"));
        }
    }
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
        let local = to_local(d.clone(), &dir, "android");
        assert_eq!(local.file.as_deref(), Some("android/app/src/Main.kt"));
        assert_eq!(
            local.path.as_deref(),
            Some(&*dir.join(&file).to_string_lossy())
        );
        let at_root = to_local(d, &dir, "");
        assert_eq!(at_root.file.as_deref(), Some("app/src/Main.kt"));
    }
}
