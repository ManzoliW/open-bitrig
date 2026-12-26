//! [`Android::Real`](crate::Android::Real): the user's SDK.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant, SystemTime};

use rig_proto::methods::{Diagnostic, JobStatus, Severity};
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::sync::{mpsc, oneshot};

use crate::detach::Detached;
use crate::parse::{self, AdbDevice};
use crate::sdk::{self, LONG, SHORT};
use crate::shell::{self, Shell};
use crate::{AndroidError, AppId, BuildOutcome, BuildRequest, Device, DeviceKind, Launched};

const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";

pub(crate) struct Sdk<'a> {
    root: &'a Path,
}

impl<'a> Sdk<'a> {
    pub(crate) fn new(root: &'a Path) -> Self {
        Self { root }
    }

    fn adb_path(&self) -> PathBuf {
        sdk::adb_in(self.root)
    }

    fn emulator_path(&self) -> PathBuf {
        self.root.join("emulator").join(sdk::exe("emulator"))
    }

    /// `adb [-s serial] args...`, stdout as text.
    async fn adb(
        &self,
        serial: Option<&str>,
        args: &[&str],
        limit: Duration,
    ) -> Result<String, AndroidError> {
        self.start_server().await?;
        let mut cmd = sdk::command(self.adb_path());
        if let Some(s) = serial {
            cmd.args(["-s", s]);
        }
        cmd.args(args);
        let out = sdk::run("adb", cmd, limit)
            .await
            .map_err(|e| explained(serial, e))?;
        Ok(String::from_utf8_lossy(&out).into_owned())
    }

    /// Starts the adb server, unless it is already listening, so that no
    /// `adb` call of ours starts it implicitly: the server would keep the
    /// pipes of that call open (it never ends) and, on Windows, rigd's own
    /// stdio (see `detach`).
    async fn start_server(&self) -> Result<(), AndroidError> {
        let port: u16 = std::env::var("ANDROID_ADB_SERVER_PORT")
            .ok()
            .and_then(|p| p.parse().ok())
            .unwrap_or(5037);
        let listening = tokio::time::timeout(
            Duration::from_secs(1),
            tokio::net::TcpStream::connect(("127.0.0.1", port)),
        )
        .await
        .is_ok_and(|c| c.is_ok());
        if listening {
            return Ok(());
        }
        #[cfg(windows)]
        {
            crate::detach::run_clean("adb", &self.adb_path(), &["start-server"]).await
        }
        #[cfg(not(windows))]
        {
            self.start_server_unix().await
        }
    }

    #[cfg(not(windows))]
    async fn start_server_unix(&self) -> Result<(), AndroidError> {
        let mut cmd = sdk::command(self.adb_path());
        cmd.arg("start-server")
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = cmd.spawn().map_err(|source| AndroidError::Spawn {
            tool: "adb",
            source,
        })?;
        match tokio::time::timeout(SHORT, child.wait()).await {
            Ok(Ok(status)) if status.success() => Ok(()),
            Ok(Err(e)) => Err(e.into()),
            Ok(Ok(_)) => Err(AndroidError::Tool {
                tool: "adb",
                message: "could not start the adb server".into(),
            }),
            Err(_) => Err(AndroidError::Tool {
                tool: "adb",
                message: "the adb server did not start".into(),
            }),
        }
    }

    async fn listed(&self) -> Result<Vec<AdbDevice>, AndroidError> {
        let out = self.adb(None, &["devices", "-l"], SHORT).await?;
        Ok(parse::adb_devices(&out))
    }

    async fn avd_name(&self, serial: &str) -> Option<String> {
        let out = self
            .adb(
                Some(serial),
                &["emu", "avd", "name"],
                Duration::from_secs(10),
            )
            .await
            .ok()?;
        parse::avd_name(&out)
    }

    async fn props(&self, serial: &str) -> Result<HashMap<String, String>, AndroidError> {
        let out = self.adb(Some(serial), &["shell", "getprop"], SHORT).await?;
        Ok(parse::getprops(&out))
    }

    /// A device seen by adb, as rig shows it.
    async fn describe(&self, d: &AdbDevice) -> (Device, Option<String>) {
        let kind = if d.is_emulator() {
            DeviceKind::Emulator
        } else {
            DeviceKind::Physical
        };
        let avd = if d.is_emulator() {
            self.avd_name(&d.serial).await
        } else {
            None
        };
        let mut device = Device {
            id: d.serial.clone(),
            name: avd
                .clone()
                .or_else(|| d.model.as_ref().map(|m| m.replace('_', " ")))
                .unwrap_or_else(|| d.serial.clone()),
            runtime: String::new(),
            kind,
            state: parse::state_label(&d.state),
        };
        if d.is_emulator() && d.state == "offline" {
            // As adb shows an emulator until its Android is up.
            device.state = "Booting".into();
        }
        if d.online() {
            match self.props(&d.serial).await {
                Ok(props) => {
                    device.runtime = parse::runtime(&props);
                    if !parse::boot_completed(&props) {
                        device.state = "Booting".into();
                    }
                    if avd.is_none()
                        && let Some(model) = props.get("ro.product.model").filter(|m| !m.is_empty())
                    {
                        device.name = model.clone();
                    }
                }
                Err(_) => device.state = "Booting".into(),
            }
        }
        (device, avd)
    }

    /// The device with this serial, if adb lists it.
    pub(crate) async fn device(&self, serial: &str) -> Result<Option<Device>, AndroidError> {
        match self.listed().await?.iter().find(|d| d.serial == serial) {
            Some(d) => Ok(Some(self.describe(d).await.0)),
            None => Ok(None),
        }
    }

    pub(crate) async fn devices(&self) -> Result<Vec<Device>, AndroidError> {
        self.start_server().await?;
        let mut emulators = Vec::new();
        let mut physical = Vec::new();
        let mut running: HashSet<String> = HashSet::new();
        for d in self.listed().await? {
            let (device, avd) = self.describe(&d).await;
            running.extend(avd);
            match device.kind {
                DeviceKind::Emulator => emulators.push(device),
                DeviceKind::Physical => physical.push(device),
            }
        }
        for name in self.avds().await {
            if !running.contains(&name) {
                emulators.push(Device {
                    id: format!("avd:{name}"),
                    name,
                    runtime: String::new(),
                    kind: DeviceKind::Emulator,
                    state: "Shutdown".into(),
                });
            }
        }
        emulators.extend(physical);
        Ok(emulators)
    }

    /// `emulator -list-avds`; empty when the emulator is not installed.
    async fn avds(&self) -> Vec<String> {
        let emulator = self.emulator_path();
        if !emulator.is_file() {
            return Vec::new();
        }
        let mut cmd = sdk::command(&emulator);
        cmd.arg("-list-avds");
        match sdk::run("emulator", cmd, SHORT).await {
            Ok(out) => parse::avd_list(&String::from_utf8_lossy(&out)),
            Err(e) => {
                tracing::warn!("emulator -list-avds: {e}");
                Vec::new()
            }
        }
    }

    /// The serial of the running emulator for this AVD.
    async fn find_emulator(&self, avd: &str) -> Option<String> {
        for d in self.listed().await.ok()? {
            if d.is_emulator() && self.avd_name(&d.serial).await.as_deref() == Some(avd) {
                return Some(d.serial);
            }
        }
        None
    }

    pub(crate) async fn boot(
        &self,
        device: &Device,
        timeout: Duration,
        log: mpsc::UnboundedSender<String>,
    ) -> Result<Device, AndroidError> {
        let started = Instant::now();
        let deadline = started + timeout;
        self.start_server().await?;
        if let Some(trouble) = device.trouble() {
            return Err(AndroidError::Choice(trouble));
        }
        let Some(avd) = device.id.strip_prefix("avd:") else {
            return match device.state.as_str() {
                "Booted" => Ok(device.clone()),
                _ => {
                    let _ = log.send(format!("rig: waiting for {} to boot", device.name));
                    let booted = self
                        .wait_booted(&device.id, &device.name, device.kind, deadline)
                        .await?;
                    Ok(booted)
                }
            };
        };
        let serial = match self.find_emulator(avd).await {
            Some(serial) => serial,
            None => {
                let _ = log.send(format!("rig: starting the {avd} emulator"));
                self.start_emulator(avd, deadline).await?
            }
        };
        let _ = log.send(format!(
            "rig: the {avd} emulator is {serial}; waiting for Android to boot"
        ));
        let booted = self
            .wait_booted(&serial, avd, DeviceKind::Emulator, deadline)
            .await?;
        let _ = log.send(format!(
            "rig: {avd} booted in {} s",
            started.elapsed().as_secs()
        ));
        Ok(booted)
    }

    /// Starts `emulator -avd <name>` detached and returns its adb serial
    /// once adb sees it.
    async fn start_emulator(&self, avd: &str, deadline: Instant) -> Result<String, AndroidError> {
        let emulator = self.emulator_path();
        if !emulator.is_file() {
            return Err(AndroidError::NoSdk(format!(
                "no emulator at {}; install \"Android Emulator\" with the SDK Manager",
                emulator.display()
            )));
        }
        let log_path = std::env::temp_dir().join(format!("rig-emulator-{avd}.log"));
        let mut emu = Detached::start("emulator", &emulator, &["-avd", avd], &log_path).await?;
        let serial = loop {
            if let Some(serial) = self.find_emulator(avd).await {
                break serial;
            }
            if let Some(how) = emu.exited().await {
                let tail = std::fs::read_to_string(&log_path)
                    .map(|t| last_lines(&t, 5))
                    .unwrap_or_default();
                return Err(AndroidError::Tool {
                    tool: "emulator",
                    message: format!(
                        "the {avd} emulator stopped ({how}) before it came up{}{tail}",
                        if tail.is_empty() { "" } else { ": " }
                    ),
                });
            }
            if Instant::now() >= deadline {
                emu.release();
                return Err(AndroidError::Tool {
                    tool: "emulator",
                    message: format!("the {avd} emulator did not show up in adb in time"),
                });
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        };
        emu.release();
        Ok(serial)
    }

    async fn wait_booted(
        &self,
        serial: &str,
        name: &str,
        kind: DeviceKind,
        deadline: Instant,
    ) -> Result<Device, AndroidError> {
        loop {
            if let Ok(props) = self.props(serial).await
                && parse::boot_completed(&props)
            {
                let name = match kind {
                    DeviceKind::Emulator => name.to_owned(),
                    DeviceKind::Physical => props
                        .get("ro.product.model")
                        .filter(|m| !m.is_empty())
                        .cloned()
                        .unwrap_or_else(|| name.to_owned()),
                };
                return Ok(Device {
                    id: serial.to_owned(),
                    name,
                    runtime: parse::runtime(&props),
                    kind,
                    state: "Booted".into(),
                });
            }
            if Instant::now() >= deadline {
                return Err(AndroidError::Tool {
                    tool: "adb",
                    message: format!("{serial} did not finish booting in time"),
                });
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }

    pub(crate) async fn app_id(&self, apk: &Path) -> Result<AppId, AndroidError> {
        let (tool, path) = match sdk::newest_build_tool(self.root, "aapt2") {
            Some(p) => ("aapt2", p),
            None => match sdk::newest_build_tool(self.root, "aapt") {
                Some(p) => ("aapt", p),
                None => {
                    return Err(AndroidError::NoSdk(format!(
                        "no aapt2 in {}; install \"Android SDK Build-Tools\" with the SDK Manager",
                        self.root.join("build-tools").display()
                    )));
                }
            },
        };
        let mut cmd = sdk::command(path);
        cmd.args(["dump", "badging"]).arg(apk);
        let out = sdk::run(tool, cmd, SHORT).await?;
        parse::badging(&String::from_utf8_lossy(&out)).ok_or_else(|| AndroidError::Parse {
            tool,
            message: format!("no package name for {}", apk.display()),
        })
    }

    /// Runs a command in the device's shell, each argument one word there.
    async fn shell(&self, serial: &str, args: &[&str]) -> Result<String, AndroidError> {
        self.sh(serial, &shell::line(args), SHORT).await
    }

    async fn pidof(&self, serial: &str, package: &str) -> Option<u32> {
        let out = self.shell(serial, &["pidof", package]).await.ok()?;
        out.split_whitespace().next()?.parse().ok()
    }

    pub(crate) async fn install_and_launch(
        &self,
        serial: &str,
        apk: &Path,
    ) -> Result<Launched, AndroidError> {
        self.start_server().await?;
        let app = self.app_id(apk).await?;
        let apk_text = apk.to_string_lossy();
        let out = self
            .adb(Some(serial), &["install", "-r", &apk_text], LONG)
            .await
            .map_err(|e| match e {
                AndroidError::Tool { tool, message } => AndroidError::Tool {
                    tool,
                    message: parse::install_failure(&message, &app.package),
                },
                e => e,
            })?;
        if !out.contains("Success") {
            return Err(AndroidError::Tool {
                tool: "adb",
                message: parse::install_failure(&out, &app.package),
            });
        }
        // A phone's screen goes dark while Gradle builds. This key only
        // turns it on (and a lock screen stays locked).
        let _ = self
            .shell(serial, &["input", "keyevent", "KEYCODE_WAKEUP"])
            .await;
        self.stop(serial, &app.package).await?;
        // Device time before the launch, so logcat shows this run only.
        let since = self
            .shell(serial, &["date", "+%s"])
            .await
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok());
        match &app.activity {
            Some(activity) => {
                let component = format!("{}/{}", app.package, activity);
                let out = match self
                    .shell(serial, &["am", "start", "-W", "-n", &component])
                    .await
                {
                    // It waits for the app to draw, which a locked phone
                    // never does; the app may run all the same.
                    Err(AndroidError::Timeout { .. }) => String::new(),
                    out => out?,
                };
                if out.contains("Error:") || out.contains("Exception") {
                    return Err(AndroidError::Tool {
                        tool: "adb",
                        message: format!("am start: {}", out.trim()),
                    });
                }
            }
            None => {
                self.shell(
                    serial,
                    &[
                        "monkey",
                        "-p",
                        &app.package,
                        "-c",
                        "android.intent.category.LAUNCHER",
                        "1",
                    ],
                )
                .await?;
            }
        }
        let mut pid = None;
        for _ in 0..25 {
            pid = self.pidof(serial, &app.package).await;
            if pid.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        let Some(pid) = pid else {
            return Err(AndroidError::Tool {
                tool: "adb",
                message: format!(
                    "{} is not running after the launch (it may have crashed; see `adb logcat`)",
                    app.package
                ),
            });
        };
        let mut cmd = sdk::command(self.adb_path());
        cmd.args(["-s", serial, "logcat", "-v", "brief"])
            .arg(format!("--pid={pid}"));
        if let Some(since) = since {
            cmd.args(["-T", &format!("{since}.000")]);
        }
        cmd.stdout(Stdio::piped()).stderr(Stdio::null());
        let mut logcat = cmd.spawn().map_err(|source| AndroidError::Spawn {
            tool: "adb",
            source,
        })?;
        let stdout = logcat.stdout.take();
        let (tx, rx) = mpsc::channel(256);
        let adb = self.adb_path();
        let (serial, package) = (serial.to_owned(), app.package.clone());
        tokio::spawn(async move {
            follow(stdout, tx, logcat, adb, serial, package, pid).await;
        });
        Ok(Launched {
            app,
            pid,
            output: rx,
        })
    }

    pub(crate) async fn stop(&self, serial: &str, package: &str) -> Result<(), AndroidError> {
        self.shell(serial, &["am", "force-stop", package]).await?;
        Ok(())
    }

    pub(crate) async fn screenshot(&self, serial: &str) -> Result<Vec<u8>, AndroidError> {
        self.start_server().await?;
        let mut cmd = sdk::command(self.adb_path());
        cmd.args(["-s", serial, "exec-out", "screencap", "-p"]);
        let png = sdk::run("adb", cmd, SHORT)
            .await
            .map_err(|e| explained(Some(serial), e))?;
        // Foldables put a warning about their second display first.
        let early = &png[..png.len().min(2048)];
        let start = early.windows(PNG_MAGIC.len()).position(|w| w == PNG_MAGIC);
        if let Some(start) = start {
            Ok(png[start..].to_vec())
        } else {
            let start = String::from_utf8_lossy(&png[..png.len().min(200)]).into_owned();
            Err(AndroidError::Parse {
                tool: "adb",
                message: format!("screencap did not return a PNG: {}", start.trim()),
            })
        }
    }

    pub(crate) async fn build(
        &self,
        request: &BuildRequest,
        log: mpsc::UnboundedSender<String>,
        cancel: oneshot::Receiver<()>,
    ) -> Result<BuildOutcome, AndroidError> {
        build(Some(self.root), request, log, cancel).await
    }
}

impl Shell for Sdk<'_> {
    async fn sh(&self, serial: &str, line: &str, limit: Duration) -> Result<String, AndroidError> {
        self.adb(Some(serial), &["shell", line], limit).await
    }
}

/// adb's own errors about a device, with what to do about them.
fn explained(serial: Option<&str>, e: AndroidError) -> AndroidError {
    let (Some(serial), AndroidError::Tool { message, .. }) = (serial, &e) else {
        return e;
    };
    match parse::device_trouble(message, serial) {
        Some(trouble) => AndroidError::Choice(trouble),
        None => e,
    }
}

/// Whether the app still runs, as `pidof` answered.
#[derive(Debug, PartialEq)]
enum Alive {
    Yes,
    No,
    /// adb could not ask: the device is gone, or slow to answer.
    Unknown(String),
}

fn alive(answer: Result<Vec<u8>, AndroidError>, serial: &str, pid: u32) -> Alive {
    let pid = pid.to_string();
    match answer {
        Ok(out)
            if String::from_utf8_lossy(&out)
                .split_whitespace()
                .any(|p| p == pid) =>
        {
            Alive::Yes
        }
        Ok(_) => Alive::No,
        Err(e @ AndroidError::Timeout { .. }) => Alive::Unknown(e.to_string()),
        Err(e) => match explained(Some(serial), e) {
            AndroidError::Choice(trouble) => Alive::Unknown(trouble),
            // pidof exits 1 when nothing matches.
            _ => Alive::No,
        },
    }
}

/// How many times in a row the device may not answer before the run ends:
/// Wi-Fi drops for a moment, and a phone may sleep.
const LOST_AFTER: usize = 5;

/// Reads the app's logcat into `tx` until the app's process ends or the
/// receiver goes away.
async fn follow(
    stdout: Option<tokio::process::ChildStdout>,
    tx: mpsc::Sender<String>,
    mut logcat: tokio::process::Child,
    adb: PathBuf,
    serial: String,
    package: String,
    pid: u32,
) {
    // RIG_LOGCAT_ALL=1 in rigd's environment keeps the framework's lines.
    let all = std::env::var_os("RIG_LOGCAT_ALL").is_some_and(|v| v == "1");
    let quiet = (!all).then_some(package.as_str());
    let reader = async {
        if let Some(stdout) = stdout {
            let mut lines = BufReader::new(stdout).split(b'\n');
            while let Ok(Some(line)) = lines.next_segment().await {
                if let Some(text) = parse::logcat_line(&String::from_utf8_lossy(&line), quiet)
                    && tx.send(text).await.is_err()
                {
                    return;
                }
            }
        }
    };
    let ask = async || {
        let mut cmd = sdk::command(&adb);
        cmd.args(["-s", &serial, "shell", &shell::line(&["pidof", &package])]);
        alive(sdk::run("adb", cmd, SHORT).await, &serial, pid)
    };
    let watcher = async {
        let mut unanswered = 0;
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            match ask().await {
                Alive::Yes => unanswered = 0,
                Alive::No => {
                    // Let logcat print the last lines.
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    return;
                }
                Alive::Unknown(_) => {
                    unanswered += 1;
                    if unanswered >= LOST_AFTER {
                        return;
                    }
                }
            }
        }
    };
    tokio::select! {
        () = reader => {}
        () = watcher => {}
        () = tx.closed() => {}
    }
    // The output of a phone unplugged ends like that of an app that quit.
    if !tx.is_closed() {
        let lost = match ask().await {
            Alive::No => None,
            Alive::Yes => Some(
                "rig: the connection to the device dropped, so its output ends here; the app may \
                 still be running"
                    .to_owned(),
            ),
            Alive::Unknown(why) => Some(format!("rig: lost the device: {why}")),
        };
        if let Some(lost) = lost {
            let _ = tx.send(lost).await;
        }
    }
    let _ = logcat.kill().await;
}

fn last_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(n)..].join(" | ")
}

// ---- Gradle ----

/// `Debug` → `Debug` (for task names), `release` → `Release`.
fn task_case(config: &str) -> String {
    let config = if config.trim().is_empty() {
        "Debug"
    } else {
        config.trim()
    };
    let mut chars = config.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// `Debug` → `debug` (the APK folder).
fn folder_case(config: &str) -> String {
    let task = task_case(config);
    let mut chars = task.chars();
    chars
        .next()
        .map(|c| c.to_lowercase().chain(chars).collect())
        .unwrap_or_default()
}

/// The Gradle task to run.
pub(crate) fn gradle_task(config: &str, module: Option<&str>) -> String {
    let config = task_case(config);
    match module {
        Some(m) => format!(":{}:assemble{config}", m.trim_start_matches(':')),
        None => format!("assemble{config}"),
    }
}

/// A module's folder: `:feature:app` → `feature/app`.
fn module_dir(dir: &Path, module: &str) -> PathBuf {
    let mut path = dir.to_owned();
    for part in module.split(':').filter(|p| !p.is_empty()) {
        path.push(part);
    }
    path
}

/// The module applying the Android application plugin (`app` first).
pub(crate) fn app_module(dir: &Path) -> Option<String> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || !entry.path().is_dir() {
            continue;
        }
        for script in ["build.gradle.kts", "build.gradle"] {
            let text = std::fs::read_to_string(entry.path().join(script)).unwrap_or_default();
            if text.contains("com.android.application")
                || text.contains("plugins.android.application")
            {
                found.push(name.clone());
                break;
            }
        }
    }
    found.sort();
    if found.iter().any(|m| m == "app") {
        return Some("app".into());
    }
    found.into_iter().next()
}

/// The newest APK for this configuration under `<module>/build/outputs/apk`,
/// a signed one before an `-unsigned` one.
pub(crate) fn find_apk(module_dir: &Path, config: &str) -> Option<PathBuf> {
    let root = module_dir.join("build").join("outputs").join("apk");
    let folder = folder_case(config);
    let mut apks = Vec::new();
    collect_apks(&root, &mut apks, 0);
    let mut apks: Vec<(PathBuf, SystemTime)> = apks
        .into_iter()
        .filter(|p| {
            p.parent()
                .and_then(Path::file_name)
                .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(&folder))
        })
        .map(|p| {
            let modified = std::fs::metadata(&p)
                .and_then(|m| m.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            (p, modified)
        })
        .collect();
    let is_unsigned = |p: &Path| {
        p.file_name()
            .is_some_and(|n| n.to_string_lossy().ends_with("-unsigned.apk"))
    };
    if apks.iter().any(|(p, _)| !is_unsigned(p)) {
        apks.retain(|(p, _)| !is_unsigned(p));
    }
    apks.into_iter().max_by_key(|(_, t)| *t).map(|(p, _)| p)
}

fn collect_apks(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if depth < 4 {
                collect_apks(&path, out, depth + 1);
            }
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("apk"))
        {
            out.push(path);
        }
    }
}

/// The Gradle wrapper (or system `gradle` for a project without one).
pub(crate) fn gradle_command(dir: &Path) -> Result<tokio::process::Command, AndroidError> {
    let bat = dir.join("gradlew.bat");
    let sh = dir.join("gradlew");
    if cfg!(windows) && bat.is_file() {
        return Ok(sdk::command(bat));
    }
    if !cfg!(windows) && sh.is_file() {
        // Through sh: a wrapper synced from Windows may lack its exec bit,
        // and have CRLF line ends, which sh trips over.
        let mut cmd = sdk::command("sh");
        if std::fs::read(&sh).is_ok_and(|text| text.contains(&b'\r')) {
            cmd.args(["-c", r#"eval "$(tr -d '\r' < "$0")""#]);
        }
        cmd.arg(sh);
        return Ok(cmd);
    }
    let has_settings = ["settings.gradle", "settings.gradle.kts"]
        .iter()
        .any(|f| dir.join(f).is_file());
    if has_settings {
        return Ok(sdk::command(if cfg!(windows) {
            "gradle.bat"
        } else {
            "gradle"
        }));
    }
    Err(AndroidError::NoProject(dir.to_owned()))
}

pub(crate) async fn build(
    sdk_root: Option<&Path>,
    request: &BuildRequest,
    log: mpsc::UnboundedSender<String>,
    cancel: oneshot::Receiver<()>,
) -> Result<BuildOutcome, AndroidError> {
    let env = crate::jdk::Env::current();
    build_with(&env, sdk_root, request, log, cancel).await
}

/// [`build`], with the JDK looked up in `jdk_env` (tests make one up).
async fn build_with(
    jdk_env: &crate::jdk::Env,
    sdk_root: Option<&Path>,
    request: &BuildRequest,
    log: mpsc::UnboundedSender<String>,
    mut cancel: oneshot::Receiver<()>,
) -> Result<BuildOutcome, AndroidError> {
    let dir = std::path::absolute(&request.dir)?;
    let mut cmd = gradle_command(&dir)?;
    // Before Gradle: without a JDK the wrapper's own messages say little.
    let jdk = crate::jdk::find(jdk_env)?;
    let module = request.module.clone().or_else(|| app_module(&dir));
    let task = gradle_task(&request.configuration, module.as_deref());
    cmd.current_dir(&dir)
        .args([task.as_str(), "--console=plain"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(root) = sdk_root
        && std::env::var_os("ANDROID_HOME").is_none()
        && std::env::var_os("ANDROID_SDK_ROOT").is_none()
    {
        cmd.env("ANDROID_HOME", root);
    }
    match &jdk {
        crate::jdk::Found::Studio(home) => {
            cmd.env("JAVA_HOME", home);
            let _ = log.send(format!(
                "rig: using Android Studio's JDK at {}",
                home.display()
            ));
        }
        crate::jdk::Found::OnPath(java) => {
            let _ = log.send(format!("rig: using {} (no JAVA_HOME)", java.display()));
        }
        crate::jdk::Found::JavaHome => {}
    }
    #[cfg(unix)]
    cmd.process_group(0);
    let _ = log.send(format!("rig: gradle {task} in {}", dir.display()));
    let mut child = cmd.spawn().map_err(|source| AndroidError::Spawn {
        tool: "gradle",
        source,
    })?;
    let pid = child.id();
    let (line_tx, mut line_rx) = mpsc::unbounded_channel::<String>();
    if let Some(out) = child.stdout.take() {
        tokio::spawn(pump(out, line_tx.clone()));
    }
    if let Some(err) = child.stderr.take() {
        tokio::spawn(pump(err, line_tx.clone()));
    }
    drop(line_tx);
    let mut lines = Vec::new();
    let mut cancelled = false;
    // Set once `cancel` has fired or its sender is gone: a finished oneshot
    // must not be polled again.
    let mut cancel_done = false;
    let status = loop {
        tokio::select! {
            Some(line) = line_rx.recv() => {
                let _ = log.send(line.clone());
                lines.push(line);
            }
            status = child.wait() => break Some(status?),
            fired = &mut cancel, if !cancel_done => {
                cancel_done = true;
                if fired.is_ok() {
                    cancelled = true;
                    kill_tree(pid, &mut child).await;
                }
            }
        }
    };
    // The rest of the output.
    while let Ok(Some(line)) = tokio::time::timeout(Duration::from_secs(2), line_rx.recv()).await {
        let _ = log.send(line.clone());
        lines.push(line);
    }
    if cancelled {
        return Ok(BuildOutcome {
            status: JobStatus::Cancelled,
            apk: None,
            diagnostics: Vec::new(),
        });
    }
    let success = status.is_some_and(|s| s.success());
    let mut diagnostics = parse::diagnostics(&lines, &dir);
    if !success {
        if !diagnostics.iter().any(|d| d.severity == Severity::Error) {
            let message = parse::what_went_wrong(&lines).unwrap_or_else(|| match status {
                Some(s) => format!("Gradle failed ({s})"),
                None => "Gradle failed".into(),
            });
            diagnostics.push(Diagnostic {
                severity: Severity::Error,
                message,
                file: None,
                path: None,
                line: None,
                column: None,
                category: Some("Gradle".into()),
            });
        }
        return Ok(BuildOutcome {
            status: JobStatus::Failed,
            apk: None,
            diagnostics,
        });
    }
    let apk = match &module {
        Some(m) => find_apk(&module_dir(&dir, m), &request.configuration),
        None => std::fs::read_dir(&dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| find_apk(&e.path(), &request.configuration))
            .max_by_key(|p| {
                std::fs::metadata(p)
                    .and_then(|m| m.modified())
                    .unwrap_or(SystemTime::UNIX_EPOCH)
            }),
    };
    if apk.is_none() {
        let _ = log.send("rig: the build succeeded but rig found no APK".to_owned());
    }
    Ok(BuildOutcome {
        status: JobStatus::Succeeded,
        apk,
        diagnostics,
    })
}

async fn pump(reader: impl AsyncRead + Unpin, tx: mpsc::UnboundedSender<String>) {
    let mut lines = BufReader::new(reader).split(b'\n');
    while let Ok(Some(line)) = lines.next_segment().await {
        let text = String::from_utf8_lossy(&line);
        if tx.send(text.trim_end_matches('\r').to_owned()).is_err() {
            return;
        }
    }
}

/// Kills Gradle and everything it started.
async fn kill_tree(pid: Option<u32>, child: &mut tokio::process::Child) {
    if let Some(pid) = pid {
        #[cfg(windows)]
        {
            let mut cmd = sdk::command("taskkill");
            cmd.args(["/T", "/F", "/PID", &pid.to_string()]);
            let _ = sdk::run("taskkill", cmd, SHORT).await;
        }
        #[cfg(unix)]
        {
            use rustix::process::{Pid, Signal, kill_process_group};
            if let Some(p) = i32::try_from(pid).ok().and_then(Pid::from_raw) {
                let _ = kill_process_group(p, Signal::TERM);
            }
        }
    }
    let _ = child.start_kill();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up JDK (an empty `bin/java[.exe]`) as Android Studio's, so
    /// fake-wrapper tests do not depend on this machine's Java.
    fn fake_jdk_env() -> (tempfile::TempDir, crate::jdk::Env) {
        let dir = tempfile::tempdir().unwrap();
        let jbr = dir.path().join("jbr");
        std::fs::create_dir_all(jbr.join("bin")).unwrap();
        std::fs::write(jbr.join("bin").join(sdk::exe("java")), b"").unwrap();
        let env = crate::jdk::Env {
            java_home: None,
            path: None,
            studio: vec![jbr],
        };
        (dir, env)
    }

    #[test]
    fn tasks() {
        assert_eq!(gradle_task("Debug", None), "assembleDebug");
        assert_eq!(gradle_task("release", None), "assembleRelease");
        assert_eq!(gradle_task("", Some("app")), ":app:assembleDebug");
        assert_eq!(
            gradle_task("Debug", Some(":apps:phone")),
            ":apps:phone:assembleDebug"
        );
        assert_eq!(folder_case("Release"), "release");
        assert_eq!(
            module_dir(Path::new("p"), ":apps:phone"),
            Path::new("p").join("apps").join("phone")
        );
    }

    #[test]
    fn app_module_and_apk() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for (m, script) in [
            ("lib", "plugins { id(\"com.android.library\") }"),
            (
                "phone",
                "plugins { alias(libs.plugins.android.application) }",
            ),
        ] {
            std::fs::create_dir_all(root.join(m)).unwrap();
            std::fs::write(root.join(m).join("build.gradle.kts"), script).unwrap();
        }
        assert_eq!(app_module(root).as_deref(), Some("phone"));
        std::fs::create_dir_all(root.join("app")).unwrap();
        std::fs::write(
            root.join("app").join("build.gradle"),
            "apply plugin: 'com.android.application'",
        )
        .unwrap();
        assert_eq!(app_module(root).as_deref(), Some("app"));

        let apk_dir = root.join("app").join("build").join("outputs").join("apk");
        assert_eq!(find_apk(&root.join("app"), "Release"), None);
        let release = apk_dir.join("release");
        std::fs::create_dir_all(&release).unwrap();
        std::fs::write(release.join("app-release-unsigned.apk"), b"x").unwrap();
        assert_eq!(
            find_apk(&root.join("app"), "Release"),
            Some(release.join("app-release-unsigned.apk"))
        );
        std::fs::write(release.join("app-release.apk"), b"x").unwrap();
        assert_eq!(
            find_apk(&root.join("app"), "Release"),
            Some(release.join("app-release.apk"))
        );
        let flavored = apk_dir.join("free").join("debug");
        std::fs::create_dir_all(&flavored).unwrap();
        std::fs::write(flavored.join("app-free-debug.apk"), b"x").unwrap();
        assert_eq!(
            find_apk(&root.join("app"), "Debug"),
            Some(flavored.join("app-free-debug.apk"))
        );
    }

    #[tokio::test]
    async fn no_project() {
        let dir = tempfile::tempdir().unwrap();
        let (log, _rx) = mpsc::unbounded_channel();
        let (_tx, cancel) = oneshot::channel();
        let request = BuildRequest {
            dir: dir.path().to_owned(),
            configuration: "Debug".into(),
            module: None,
        };
        let err = build(None, &request, log, cancel).await.unwrap_err();
        assert!(matches!(err, AndroidError::NoProject(_)), "{err}");
    }

    /// A fake wrapper that prints a Kotlin error and fails, to check the
    /// streaming, the exit status and the diagnostics end to end.
    #[tokio::test]
    async fn fake_wrapper_fails_with_diagnostics() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::path::absolute(dir.path()).unwrap();
        let file = root.join("app").join("Main.kt");
        let url = format!(
            "file://{}{}",
            if cfg!(windows) { "/" } else { "" },
            file.to_string_lossy().replace('\\', "/")
        );
        if cfg!(windows) {
            std::fs::write(
                root.join("gradlew.bat"),
                format!(
                    "@echo off\r\necho ^> Task :app:compileDebugKotlin\r\necho e: {url}:8:13 Unresolved reference 'Txt'. 1>&2\r\necho BUILD FAILED in 1s\r\nexit /b 1\r\n"
                ),
            )
            .unwrap();
        } else {
            std::fs::write(
                root.join("gradlew"),
                format!(
                    "echo '> Task :app:compileDebugKotlin'\necho \"e: {url}:8:13 Unresolved reference 'Txt'.\" >&2\necho 'BUILD FAILED in 1s'\nexit 1\n"
                ),
            )
            .unwrap();
        }
        let (log, mut log_rx) = mpsc::unbounded_channel();
        let (_tx, cancel) = oneshot::channel();
        let request = BuildRequest {
            dir: root.clone(),
            configuration: "Debug".into(),
            module: None,
        };
        let (_jdk, env) = fake_jdk_env();
        let outcome = build_with(&env, None, &request, log, cancel).await.unwrap();
        assert_eq!(outcome.status, JobStatus::Failed);
        assert_eq!(outcome.apk, None);
        assert_eq!(outcome.diagnostics.len(), 1, "{:?}", outcome.diagnostics);
        let d = &outcome.diagnostics[0];
        assert_eq!(
            d.file.as_deref(),
            Some(Path::new("app").join("Main.kt").to_string_lossy().as_ref())
        );
        assert_eq!((d.line, d.column), (Some(8), Some(13)));
        let mut logged = Vec::new();
        while let Ok(l) = log_rx.try_recv() {
            logged.push(l);
        }
        assert!(
            logged.iter().any(|l| l == "BUILD FAILED in 1s"),
            "{logged:?}"
        );
    }

    #[tokio::test]
    async fn fake_wrapper_is_cancelled() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::path::absolute(dir.path()).unwrap();
        if cfg!(windows) {
            std::fs::write(
                root.join("gradlew.bat"),
                "@echo off\r\necho started\r\nping -n 30 127.0.0.1 >nul\r\necho BUILD SUCCESSFUL\r\n",
            )
            .unwrap();
        } else {
            std::fs::write(
                root.join("gradlew"),
                "echo started\nsleep 30\necho BUILD SUCCESSFUL\n",
            )
            .unwrap();
        }
        let (log, mut log_rx) = mpsc::unbounded_channel();
        let (tx, cancel) = oneshot::channel();
        let request = BuildRequest {
            dir: root,
            configuration: "Debug".into(),
            module: None,
        };
        let started = Instant::now();
        let (_jdk, env) = fake_jdk_env();
        let task = tokio::spawn(async move { build_with(&env, None, &request, log, cancel).await });
        // Wait until the wrapper runs, then cancel.
        while let Some(line) = log_rx.recv().await {
            if line == "started" {
                break;
            }
        }
        tx.send(()).unwrap();
        let outcome = task.await.unwrap().unwrap();
        assert_eq!(outcome.status, JobStatus::Cancelled);
        assert!(started.elapsed() < Duration::from_secs(20));
    }
}
