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

use rig_proto::methods::{JobStatus, UiAction, UiTree};
use tokio::sync::{mpsc, oneshot};

mod detach;
mod jdk;
mod parse;
mod real;
mod replay;
mod replay_screen;
mod sdk;
mod shell;
mod ui;
mod uidump;

#[derive(Debug, thiserror::Error)]
pub enum AndroidError {
    /// No SDK found; the message says where rig looked and how to set
    /// `ANDROID_HOME`.
    #[error("no Android SDK: {0}")]
    NoSdk(String),
    /// No JDK for Gradle: `JAVA_HOME` unset or wrong, no `java` on `PATH`,
    /// no Android Studio JDK. The message says what to do and where rig
    /// looked.
    #[error("{0}")]
    NoJdk(String),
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
    #[error("{tool} gave no answer in {after_s} s{}", asleep(tool))]
    Timeout { tool: &'static str, after_s: u64 },
    #[error("unexpected output from {tool}: {message}")]
    Parse { tool: &'static str, message: String },
    /// Bad or ambiguous device choice; the message lists the choices.
    #[error("{0}")]
    Choice(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Why adb may not answer; other tools talk to no device.
fn asleep(tool: &str) -> &'static str {
    if tool == "adb" {
        "; the device may be asleep, busy or disconnected"
    } else {
        ""
    }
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

impl Device {
    /// Why nothing can be asked of it, and what to do about it. `None` for
    /// a device that runs, is still booting, or is an AVD not started.
    pub fn trouble(&self) -> Option<String> {
        let what = if self.name == self.id {
            self.id.clone()
        } else {
            format!("{} ({})", self.name, self.id)
        };
        trouble(&what, &self.state)
    }
}

/// [`Device::trouble`] for a device called `what`, by rig's word for its
/// state.
pub(crate) fn trouble(what: &str, state: &str) -> Option<String> {
    Some(match state {
        "Booted" | "Booting" | "Shutdown" => return None,
        "Unauthorized" => format!(
            "{what} has not allowed this computer: unlock it and accept its \"Allow USB \
             debugging?\" prompt (no prompt: unplug it and plug it in again, or turn USB \
             debugging off and on in its Developer options)"
        ),
        "Authorizing" | "Connecting" => {
            format!("{what} is still connecting; try again in a few seconds")
        }
        "Offline" => format!(
            "{what} is offline: unplug it and plug it in again (over Wi-Fi, `adb connect` it \
             again), or run `adb reconnect offline`"
        ),
        "NoPermissions" => format!(
            "this user may not open {what} over USB: on Linux, install the udev rules for Android \
             devices, then run `adb kill-server` and plug it in again"
        ),
        other => format!(
            "{what} is in the state \"{}\"; start Android on it normally",
            other.to_lowercase()
        ),
    })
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
    Real { sdk: PathBuf, screens: ui::Screens },
    /// Stand-in for tests; each one keeps its own running apps, so
    /// tests running in parallel do not stop each other's apps. Make one
    /// with [`Android::replay`].
    Replay(replay::Apps),
}

/// Checks that `dir` holds a Gradle project rig can build; returns its app
/// module, if one is recognized.
pub fn find_project(dir: &Path) -> Result<Option<String>, AndroidError> {
    real::gradle_command(dir)?;
    Ok(real::app_module(dir))
}

impl Android {
    /// A fresh test stand-in.
    pub fn replay() -> Android {
        Android::Replay(replay::Apps::default())
    }

    /// The same, with physical phones plugged in too: one ready, one that
    /// has not allowed this computer, and one that is offline.
    pub fn replay_with_phones() -> Android {
        Android::Replay(replay::Apps::with_phones())
    }

    /// The SDK at this root.
    pub fn real(sdk: PathBuf) -> Android {
        Android::Real {
            sdk,
            screens: ui::Screens::default(),
        }
    }

    /// The SDK, found from `ANDROID_HOME`, then `ANDROID_SDK_ROOT`, then
    /// the default install folder for this OS (`%LOCALAPPDATA%\Android\Sdk`,
    /// `~/Library/Android/sdk`, `~/Android/Sdk`). `None` when none has
    /// `platform-tools/adb[.exe]`.
    pub fn system() -> Option<Android> {
        sdk::find().map(Android::real)
    }

    /// Running devices (`adb devices -l`) plus AVDs that are not running
    /// (`emulator -list-avds`), emulators first, then physical devices.
    pub async fn devices(&self) -> Result<Vec<Device>, AndroidError> {
        match self {
            Android::Real { sdk, .. } => real::Sdk::new(sdk).devices().await,
            Android::Replay(apps) => Ok(apps.devices()),
        }
    }

    /// The device with this adb serial, if adb sees it. Much quicker than
    /// [`Android::devices`], which asks every device and lists the AVDs.
    pub async fn device(&self, serial: &str) -> Result<Option<Device>, AndroidError> {
        match self {
            Android::Real { sdk, .. } => real::Sdk::new(sdk).device(serial).await,
            Android::Replay(apps) => Ok(apps.devices().into_iter().find(|d| d.id == serial)),
        }
    }

    /// Pick a device for a run: `wanted` matches an id or a name (exact,
    /// then case-insensitive). Default: a booted emulator, else a booted
    /// physical device, else the first AVD.
    pub fn choose(devices: &[Device], wanted: Option<&str>) -> Result<Device, AndroidError> {
        let list = || {
            if devices.is_empty() {
                return "none (start an emulator in Android Studio's Device Manager, or plug in a device with USB debugging on)".to_owned();
            }
            devices
                .iter()
                .map(|d| format!("{} ({}, {})", d.id, d.name, d.state))
                .collect::<Vec<_>>()
                .join(", ")
        };
        if let Some(wanted) = wanted {
            let exact: Vec<&Device> = devices
                .iter()
                .filter(|d| d.id == wanted || d.name == wanted)
                .collect();
            let matches = if exact.is_empty() {
                devices
                    .iter()
                    .filter(|d| {
                        d.id.eq_ignore_ascii_case(wanted) || d.name.eq_ignore_ascii_case(wanted)
                    })
                    .collect()
            } else {
                exact
            };
            // An id match wins over other devices sharing a name.
            if let Some(d) = matches.iter().find(|d| d.id.eq_ignore_ascii_case(wanted)) {
                return Ok((*d).clone());
            }
            return match matches.as_slice() {
                [one] => Ok((*one).clone()),
                [] => Err(AndroidError::Choice(format!(
                    "no Android device \"{wanted}\"; choices: {}",
                    list()
                ))),
                _ => Err(AndroidError::Choice(format!(
                    "\"{wanted}\" matches more than one device; use an id: {}",
                    matches
                        .iter()
                        .map(|d| format!("{} ({})", d.id, d.name))
                        .collect::<Vec<_>>()
                        .join(", ")
                ))),
            };
        }
        let pick = |kind: DeviceKind| {
            devices
                .iter()
                .find(|d| d.kind == kind && d.state == "Booted")
        };
        pick(DeviceKind::Emulator)
            .or_else(|| pick(DeviceKind::Physical))
            .or_else(|| devices.iter().find(|d| d.id.starts_with("avd:")))
            .cloned()
            .ok_or_else(|| {
                // One plugged in but not usable: say what it needs.
                let trouble = devices.iter().find_map(Device::trouble);
                AndroidError::Choice(
                    trouble.unwrap_or_else(|| {
                        format!("no Android device to run on; choices: {}", list())
                    }),
                )
            })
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
        match self {
            Android::Real { sdk, .. } => real::Sdk::new(sdk).boot(device, timeout, log).await,
            Android::Replay(_) => replay::boot(device, &log),
        }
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
        match self {
            Android::Real { sdk, .. } => real::Sdk::new(sdk).build(request, log, cancel).await,
            Android::Replay(_) => replay::build(request, log, cancel).await,
        }
    }

    /// The package and launchable activity of an APK.
    pub async fn app_id(&self, apk: &Path) -> Result<AppId, AndroidError> {
        match self {
            Android::Real { sdk, .. } => real::Sdk::new(sdk).app_id(apk).await,
            Android::Replay(_) => Ok(replay::app_id()),
        }
    }

    /// `adb install -r`, then launch the app, then follow its logcat.
    /// Stops an earlier copy of the same package first.
    pub async fn install_and_launch(
        &self,
        serial: &str,
        apk: &Path,
    ) -> Result<Launched, AndroidError> {
        match self {
            Android::Real { sdk, .. } => real::Sdk::new(sdk).install_and_launch(serial, apk).await,
            Android::Replay(apps) => Ok(apps.install_and_launch(serial)),
        }
    }

    /// `am force-stop <package>`.
    pub async fn stop(&self, serial: &str, package: &str) -> Result<(), AndroidError> {
        match self {
            Android::Real { sdk, .. } => real::Sdk::new(sdk).stop(serial, package).await,
            Android::Replay(apps) => {
                apps.stop(serial, package);
                Ok(())
            }
        }
    }

    /// One PNG of the screen (`adb exec-out screencap -p`).
    pub async fn screenshot(&self, serial: &str) -> Result<Vec<u8>, AndroidError> {
        match self {
            Android::Real { sdk, .. } => real::Sdk::new(sdk).screenshot(serial).await,
            Android::Replay(_) => Ok(replay::SCREEN_PNG.to_vec()),
        }
    }

    /// The elements on the screen (`uiautomator dump`), whichever app's it
    /// is. Refs name them in [`Android::ui_act`] until the next snapshot. A
    /// screen that keeps moving is read again a few times when `patient`.
    pub async fn ui_snapshot(&self, serial: &str, patient: bool) -> Result<UiTree, AndroidError> {
        match self {
            Android::Real { sdk, screens } => {
                ui::snapshot(&real::Sdk::new(sdk), screens, serial, patient).await
            }
            Android::Replay(apps) => ui::snapshot(apps, &apps.screens, serial, patient).await,
        }
    }

    /// Does `action` on the screen (`adb shell input`); says what was done.
    pub async fn ui_act(&self, serial: &str, action: &UiAction) -> Result<String, AndroidError> {
        match self {
            Android::Real { sdk, screens } => {
                ui::act(&real::Sdk::new(sdk), screens, serial, action).await
            }
            Android::Replay(apps) => ui::act(apps, &apps.screens, serial, action).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn choose_devices() {
        let devices = vec![
            device("avd:Pixel", "Pixel", DeviceKind::Emulator, "Shutdown"),
            device("emulator-5554", "Phone", DeviceKind::Emulator, "Booting"),
            device("R58M", "Galaxy S21", DeviceKind::Physical, "Booted"),
            device("emulator-5556", "Tablet", DeviceKind::Emulator, "Booted"),
            device("X1", "Pixel 7", DeviceKind::Physical, "Booted"),
            device("X2", "Pixel 7", DeviceKind::Physical, "Booted"),
        ];
        let id = |w: Option<&str>| Android::choose(&devices, w).map(|d| d.id);
        assert_eq!(id(None).unwrap(), "emulator-5556");
        assert_eq!(id(Some("R58M")).unwrap(), "R58M");
        assert_eq!(id(Some("galaxy s21")).unwrap(), "R58M");
        assert_eq!(id(Some("Pixel")).unwrap(), "avd:Pixel");
        assert_eq!(id(Some("avd:pixel")).unwrap(), "avd:Pixel");
        let err = id(Some("Pixel 7")).unwrap_err().to_string();
        assert!(err.contains("X1") && err.contains("X2"), "{err}");
        let err = id(Some("nope")).unwrap_err().to_string();
        assert!(err.contains("emulator-5556 (Tablet, Booted)"), "{err}");

        let physical_only = vec![
            device("avd:Pixel", "Pixel", DeviceKind::Emulator, "Shutdown"),
            device("R58M", "Galaxy", DeviceKind::Physical, "Booted"),
        ];
        assert_eq!(Android::choose(&physical_only, None).unwrap().id, "R58M");
        let stopped = vec![device(
            "avd:Pixel",
            "Pixel",
            DeviceKind::Emulator,
            "Shutdown",
        )];
        assert_eq!(Android::choose(&stopped, None).unwrap().id, "avd:Pixel");
        let locked = [device(
            "R58M",
            "Galaxy",
            DeviceKind::Physical,
            "Unauthorized",
        )];
        let err = Android::choose(&locked, None).unwrap_err().to_string();
        assert!(
            err.starts_with("Galaxy (R58M) has not allowed this computer"),
            "{err}"
        );
        assert!(matches!(
            Android::choose(&[], None),
            Err(AndroidError::Choice(_))
        ));
    }

    #[test]
    fn system_finds_this_machines_sdk_or_none() {
        // Whatever the machine has, a found SDK has adb.
        if let Some(Android::Real { sdk, .. }) = Android::system() {
            assert!(sdk::adb_in(&sdk).is_file());
        }
    }
}
