//! The Android side of rig: the user's own Android SDK (`emulator`, `adb`,
//! `aapt2`) and the project's Gradle wrapper. rig never ships the SDK.
//!
//! Unlike `rig-apple`, this runs on every OS: an Android emulator runs on
//! Windows, Linux and macOS, so the local `rigd` can run Android itself.
//!
//! [`Android::Real`] calls the SDK; [`Android::Replay`] stands in for it in
//! tests (no SDK, no emulator): a fixed device list, a canned build log, a
//! fixed PNG screen and a short scripted app output.
//!
//! CONTRACT (agreed before the work was split): rigd, the CLI, the MCP
//! server and the tests use only the items below. The implementation may
//! add private helpers and modules, but must not change these signatures
//! without agreement.

use std::path::{Path, PathBuf};

use rig_proto::methods::JobStatus;
use tokio::sync::{mpsc, oneshot};

#[derive(Debug, thiserror::Error)]
pub enum AndroidError {
    /// No SDK found; the message says where rig looked and how to set
    /// `ANDROID_HOME`.
    #[error("no Android SDK: {0}")]
    NoSdk(String),
    /// No `gradlew`/`gradlew.bat` (or settings.gradle[.kts]) in the folder.
    #[error("no Gradle project in {0}")]
    NoProject(PathBuf),
    #[error("cannot run {tool}: {source}")]
    Spawn {
        tool: &'static str,
        source: std::io::Error,
    },
    #[error("{tool} failed: {message}")]
    Tool { tool: &'static str, message: String },
    #[error("unexpected output from {tool}: {message}")]
    Parse { tool: &'static str, message: String },
    /// Bad or ambiguous device choice; the message lists the choices.
    #[error("{0}")]
    Choice(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// An Android target: a running emulator, an AVD that is not running yet,
/// or a physical device seen by `adb`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    /// Stable id. A running device: its adb serial (`emulator-5554`,
    /// `R58M...`). An AVD that is not running: `avd:<name>`.
    pub id: String,
    /// For people: the AVD name (`Medium_Phone_API_37.0`) or the device
    /// model.
    pub name: String,
    /// Such as `Android 17 (API 37)`; empty when unknown (a stopped AVD
    /// may only know its API level).
    pub runtime: String,
    pub kind: DeviceKind,
    /// `Booted` once `sys.boot_completed` is 1, `Booting` while starting,
    /// `Shutdown` for an AVD that is not running, `Offline`/`Unauthorized`
    /// as adb reports them. (The same words as iOS where they overlap.)
    pub state: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceKind {
    Emulator,
    Physical,
}

/// What to build.
#[derive(Debug, Clone)]
pub struct BuildRequest {
    /// The folder holding the Gradle project (with `gradlew`).
    pub dir: PathBuf,
    /// `Debug` or `Release` (rig's words); maps to `assembleDebug` /
    /// `assembleRelease`. Default build: Debug.
    pub configuration: String,
    /// Gradle module holding the app; default: the one applying
    /// `com.android.application` (usually `app`).
    pub module: Option<String>,
}

/// What a build produced.
#[derive(Debug, Clone)]
pub struct BuildOutcome {
    pub status: JobStatus,
    /// The APK, when the build succeeded.
    pub apk: Option<PathBuf>,
    /// Compiler errors and warnings parsed from Gradle's output
    /// (`e: file:///C:/x/Main.kt:8:13 Unresolved reference 'Txt'` and
    /// javac's `Main.java:8: error: ...`), with paths relative to
    /// `BuildRequest::dir` when they are inside it.
    pub diagnostics: Vec<rig_proto::methods::Diagnostic>,
}

/// The app inside an APK, from `aapt2 dump badging`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppId {
    /// Such as `dev.rig.hellorig`.
    pub package: String,
    /// Launchable activity, such as `dev.rig.hellorig.MainActivity`.
    pub activity: Option<String>,
}

/// A running app: its output and a way to stop it.
pub struct Launched {
    pub app: AppId,
    /// The app's process id on the device.
    pub pid: u32,
    /// The app's log lines (`logcat --pid`), as plain text. Ends when the
    /// app's process ends.
    pub output: mpsc::Receiver<String>,
}

pub enum Android {
    /// The user's SDK at this root.
    Real { sdk: PathBuf },
    /// Stand-in for tests.
    Replay,
}

impl Android {
    /// The SDK, found from `ANDROID_HOME`, then `ANDROID_SDK_ROOT`, then
    /// the default install folder for this OS (`%LOCALAPPDATA%\Android\Sdk`,
    /// `~/Library/Android/sdk`, `~/Android/Sdk`). `None` when none has
    /// `platform-tools/adb[.exe]`.
    pub fn system() -> Option<Android> {
        todo!("rig-android: locate the SDK")
    }

    /// Running devices (`adb devices -l`) plus AVDs that are not running
    /// (`emulator -list-avds`), emulators first, then physical devices.
    pub async fn devices(&self) -> Result<Vec<Device>, AndroidError> {
        todo!("rig-android: list devices")
    }

    /// Pick a device for a run: `wanted` matches an id or a name (exact,
    /// then case-insensitive). Default: a booted emulator, else a booted
    /// physical device, else the first AVD.
    pub fn choose(devices: &[Device], wanted: Option<&str>) -> Result<Device, AndroidError> {
        let _ = (devices, wanted);
        todo!("rig-android: choose a device")
    }

    /// Make sure the device is booted and return it with its adb serial as
    /// `id`. For `avd:<name>`: start the emulator (detached, so it outlives
    /// the run and rigd) and wait until `sys.boot_completed` is 1, up to
    /// `timeout`. Lines about progress go to `log`.
    pub async fn boot(
        &self,
        device: &Device,
        timeout: std::time::Duration,
        log: mpsc::UnboundedSender<String>,
    ) -> Result<Device, AndroidError> {
        let _ = (device, timeout, log);
        todo!("rig-android: boot")
    }

    /// Build with the project's Gradle wrapper. Every output line goes to
    /// `log` as it comes. `cancel` firing kills Gradle (the whole process
    /// tree on Windows) and returns status `Cancelled`.
    pub async fn build(
        &self,
        request: &BuildRequest,
        log: mpsc::UnboundedSender<String>,
        cancel: oneshot::Receiver<()>,
    ) -> Result<BuildOutcome, AndroidError> {
        let _ = (request, log, cancel);
        todo!("rig-android: build")
    }

    /// The package and launchable activity of an APK.
    pub async fn app_id(&self, apk: &Path) -> Result<AppId, AndroidError> {
        let _ = apk;
        todo!("rig-android: aapt2 dump badging")
    }

    /// `adb install -r`, then launch the app, then follow its logcat.
    /// Stops an earlier copy of the same package first.
    pub async fn install_and_launch(
        &self,
        serial: &str,
        apk: &Path,
    ) -> Result<Launched, AndroidError> {
        let _ = (serial, apk);
        todo!("rig-android: install and launch")
    }

    /// `am force-stop <package>`.
    pub async fn stop(&self, serial: &str, package: &str) -> Result<(), AndroidError> {
        let _ = (serial, package);
        todo!("rig-android: stop")
    }

    /// One PNG of the screen (`adb exec-out screencap -p`).
    pub async fn screenshot(&self, serial: &str) -> Result<Vec<u8>, AndroidError> {
        let _ = serial;
        todo!("rig-android: screenshot")
    }
}
