//! [`Android::replay()`](crate::Android::replay()): a fixed stand-in for tests.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use rig_proto::methods::{Diagnostic, JobStatus, Severity};
use tokio::sync::{mpsc, oneshot};

use crate::replay_screen::Hello;
use crate::shell::Shell;
use crate::ui::Screens;
use crate::{AndroidError, AppId, BuildOutcome, BuildRequest, Device, DeviceKind, Launched};

/// A 2x4 PNG: blue on top, white below.
pub(crate) const SCREEN_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x04, 0x08, 0x06, 0x00, 0x00, 0x00, 0xa4, 0xef, 0xee,
    0x39, 0x00, 0x00, 0x00, 0x01, 0x73, 0x52, 0x47, 0x42, 0x00, 0xae, 0xce, 0x1c, 0xe9, 0x00, 0x00,
    0x00, 0x04, 0x67, 0x41, 0x4d, 0x41, 0x00, 0x00, 0xb1, 0x8f, 0x0b, 0xfc, 0x61, 0x05, 0x00, 0x00,
    0x00, 0x09, 0x70, 0x48, 0x59, 0x73, 0x00, 0x00, 0x0e, 0xc3, 0x00, 0x00, 0x0e, 0xc3, 0x01, 0xc7,
    0x6f, 0xa8, 0x64, 0x00, 0x00, 0x00, 0x16, 0x49, 0x44, 0x41, 0x54, 0x18, 0x57, 0x63, 0x30, 0xa9,
    0xf8, 0xf6, 0x1f, 0x84, 0x19, 0xe0, 0x8c, 0xff, 0x50, 0x00, 0x67, 0x00, 0x00, 0xa5, 0xd1, 0x1a,
    0x75, 0x9d, 0xcf, 0x45, 0x20, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60,
    0x82,
];

pub(crate) const PACKAGE: &str = "dev.rig.hellorig";
const PID: u32 = 4242;
/// How long each step of the canned build takes, so a test can cancel it.
const STEP: Duration = Duration::from_millis(100);

const RUNTIME: &str = "Android 17 (API 37)";

fn devices() -> Vec<Device> {
    vec![
        Device {
            id: "emulator-5554".into(),
            name: "Replay_Phone".into(),
            runtime: RUNTIME.into(),
            kind: DeviceKind::Emulator,
            state: "Booted".into(),
        },
        Device {
            id: "avd:Replay_Tablet".into(),
            name: "Replay_Tablet".into(),
            runtime: String::new(),
            kind: DeviceKind::Emulator,
            state: "Shutdown".into(),
        },
    ]
}

pub(crate) fn boot(
    device: &Device,
    log: &mpsc::UnboundedSender<String>,
) -> Result<Device, AndroidError> {
    if let Some(trouble) = device.trouble() {
        return Err(AndroidError::Choice(trouble));
    }
    if device.state == "Booted" {
        return Ok(device.clone());
    }
    if device.id == "avd:Replay_Tablet" {
        let _ = log.send("rig: starting the Replay_Tablet emulator".to_owned());
        return Ok(Device {
            id: "emulator-5556".into(),
            name: "Replay_Tablet".into(),
            runtime: RUNTIME.into(),
            kind: DeviceKind::Emulator,
            state: "Booted".into(),
        });
    }
    Err(AndroidError::Tool {
        tool: "emulator",
        message: format!("no replay device {}", device.id),
    })
}

/// The Kotlin error line the failing replay build prints for `dir`.
pub(crate) fn error_line(dir: &Path) -> String {
    let dir = dir.to_string_lossy().replace('\\', "/");
    let slash = if dir.starts_with('/') { "" } else { "/" };
    format!(
        "e: file://{slash}{dir}/app/src/main/java/dev/rig/hellorig/MainActivity.kt:8:13 Unresolved reference 'Txt'."
    )
}

pub(crate) async fn build(
    request: &BuildRequest,
    log: mpsc::UnboundedSender<String>,
    cancel: oneshot::Receiver<()>,
) -> Result<BuildOutcome, AndroidError> {
    let cancelled = || {
        Ok(BuildOutcome {
            status: JobStatus::Cancelled,
            apk: None,
            diagnostics: Vec::new(),
        })
    };
    let mut cancel = Some(cancel);
    if step(&mut cancel).await {
        return cancelled();
    }
    let _ = log.send("> Task :app:compileDebugKotlin".to_owned());
    if step(&mut cancel).await {
        return cancelled();
    }
    let dir = &request.dir;
    while dir.join("REPLAY_HOLD").exists() {
        if step(&mut cancel).await {
            return cancelled();
        }
    }
    if dir.join("REPLAY_FAIL").exists() {
        let _ = log.send(error_line(dir));
        let _ = log.send("BUILD FAILED in 1s".to_owned());
        let file: std::path::PathBuf = ["app", "src", "main", "java", "dev", "rig", "hellorig"]
            .iter()
            .collect::<std::path::PathBuf>()
            .join("MainActivity.kt");
        return Ok(BuildOutcome {
            status: JobStatus::Failed,
            apk: None,
            diagnostics: vec![Diagnostic {
                severity: Severity::Error,
                message: "Unresolved reference 'Txt'.".into(),
                file: Some(file.to_string_lossy().into_owned()),
                path: Some(dir.join(&file).to_string_lossy().into_owned()),
                line: Some(8),
                column: Some(13),
                category: Some("Kotlin compiler".into()),
            }],
        });
    }
    let _ = log.send("> Task :app:assembleDebug".to_owned());
    if step(&mut cancel).await {
        return cancelled();
    }
    let _ = log.send("BUILD SUCCESSFUL in 1s".to_owned());
    let apk = dir
        .join("app")
        .join("build")
        .join("outputs")
        .join("apk")
        .join("debug")
        .join("app-debug.apk");
    Ok(BuildOutcome {
        status: JobStatus::Succeeded,
        apk: Some(apk),
        diagnostics: Vec::new(),
    })
}

/// Waits one build step; true when `cancel` fired. A finished receiver is
/// dropped so it is not polled again.
async fn step(cancel: &mut Option<oneshot::Receiver<()>>) -> bool {
    let Some(rx) = cancel.as_mut() else {
        tokio::time::sleep(STEP).await;
        return false;
    };
    tokio::select! {
        () = tokio::time::sleep(STEP) => false,
        fired = rx => {
            *cancel = None;
            if fired.is_ok() {
                return true;
            }
            tokio::time::sleep(STEP).await;
            false
        }
    }
}

pub(crate) fn app_id() -> AppId {
    AppId {
        package: PACKAGE.into(),
        activity: Some(format!("{PACKAGE}.MainActivity")),
    }
}

/// Physical phones: one ready, and two with the usual troubles.
fn phones() -> Vec<Device> {
    let phone = |id: &str, name: &str, runtime: &str, state: &str| Device {
        id: id.into(),
        name: name.into(),
        runtime: runtime.into(),
        kind: DeviceKind::Physical,
        state: state.into(),
    };
    vec![
        phone("R58M123ABC", "Replay S21", RUNTIME, "Booted"),
        phone("ZY22LOCKED", "ZY22LOCKED", "", "Unauthorized"),
        phone("192.168.1.20:5555", "Replay Pixel", "", "Offline"),
    ]
}

type Running = HashMap<(String, String), Vec<mpsc::Sender<String>>>;

/// One stand-in's apps: their outputs, open until `stop`, and the screen
/// of each device.
#[derive(Default)]
pub struct Apps {
    running: Mutex<Running>,
    phones: bool,
    pub(crate) screens: Screens,
    shown: Mutex<HashMap<String, Hello>>,
}

impl Shell for Apps {
    /// Does what the device would with a line from [`crate::ui`], and gives
    /// the app what it prints for it.
    async fn sh(&self, serial: &str, line: &str, _: Duration) -> Result<String, AndroidError> {
        let (out, printed) = {
            let mut shown = self.shown.lock().unwrap_or_else(|e| e.into_inner());
            shown.entry(serial.to_owned()).or_default().sh(line)
        };
        if let Some(printed) = printed {
            let running = self.running.lock().unwrap_or_else(|e| e.into_inner());
            for app in running
                .get(&(serial.to_owned(), PACKAGE.to_owned()))
                .into_iter()
                .flatten()
            {
                let _ = app.try_send(printed.clone());
            }
        }
        Ok(out)
    }
}

impl Apps {
    pub(crate) fn with_phones() -> Self {
        Self {
            phones: true,
            ..Self::default()
        }
    }

    pub(crate) fn devices(&self) -> Vec<Device> {
        let mut all = devices();
        if self.phones {
            all.extend(phones());
        }
        all
    }

    pub(crate) fn install_and_launch(&self, serial: &str) -> Launched {
        let (tx, rx) = mpsc::channel(16);
        let _ = tx.try_send("HelloRig started".to_owned());
        self.shown
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(serial);
        let mut running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        let senders = running
            .entry((serial.to_owned(), PACKAGE.to_owned()))
            .or_default();
        senders.retain(|s| !s.is_closed());
        senders.push(tx);
        Launched {
            app: app_id(),
            pid: PID,
            output: rx,
        }
    }

    pub(crate) fn stop(&self, serial: &str, package: &str) {
        let mut running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        running.remove(&(serial.to_owned(), package.to_owned()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Android;

    #[tokio::test]
    async fn device_list_and_boot() {
        let android = Android::replay();
        let devices = android.devices().await.unwrap();
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].id, "emulator-5554");
        assert_eq!(devices[0].runtime, "Android 17 (API 37)");
        assert_eq!(devices[1].state, "Shutdown");
        let (log, mut log_rx) = mpsc::unbounded_channel();
        let phone = android
            .boot(&devices[0], Duration::from_secs(1), log.clone())
            .await
            .unwrap();
        assert_eq!(phone, devices[0]);
        let tablet = android
            .boot(&devices[1], Duration::from_secs(1), log)
            .await
            .unwrap();
        assert_eq!(tablet.id, "emulator-5556");
        assert_eq!(tablet.state, "Booted");
        assert_eq!(tablet.runtime, "Android 17 (API 37)");
        assert_eq!(
            log_rx.recv().await.as_deref(),
            Some("rig: starting the Replay_Tablet emulator")
        );
        assert!(log_rx.try_recv().is_err());
    }

    fn request(dir: &Path) -> BuildRequest {
        BuildRequest {
            dir: dir.to_owned(),
            configuration: "Debug".into(),
            module: None,
        }
    }

    fn drain(rx: &mut mpsc::UnboundedReceiver<String>) -> Vec<String> {
        let mut out = Vec::new();
        while let Ok(l) = rx.try_recv() {
            out.push(l);
        }
        out
    }

    #[tokio::test]
    async fn build_succeeds() {
        let dir = tempfile::tempdir().unwrap();
        let (log, mut rx) = mpsc::unbounded_channel();
        let (_tx, cancel) = oneshot::channel();
        let out = Android::replay()
            .build(&request(dir.path()), log, cancel)
            .await
            .unwrap();
        assert_eq!(out.status, JobStatus::Succeeded);
        assert_eq!(
            out.apk,
            Some(
                dir.path()
                    .join("app")
                    .join("build")
                    .join("outputs")
                    .join("apk")
                    .join("debug")
                    .join("app-debug.apk")
            )
        );
        assert!(out.diagnostics.is_empty());
        assert_eq!(
            drain(&mut rx),
            [
                "> Task :app:compileDebugKotlin",
                "> Task :app:assembleDebug",
                "BUILD SUCCESSFUL in 1s"
            ]
        );
    }

    #[tokio::test]
    async fn build_fails_and_its_log_parses_the_same() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("REPLAY_FAIL"), b"").unwrap();
        let (log, mut rx) = mpsc::unbounded_channel();
        // The sender dropped is not a cancel.
        let (_, cancel) = oneshot::channel();
        let out = Android::replay()
            .build(&request(dir.path()), log, cancel)
            .await
            .unwrap();
        assert_eq!(out.status, JobStatus::Failed);
        assert_eq!(out.apk, None);
        assert_eq!(out.diagnostics.len(), 1);
        let d = &out.diagnostics[0];
        let file: std::path::PathBuf = ["app", "src", "main", "java", "dev", "rig", "hellorig"]
            .iter()
            .collect::<std::path::PathBuf>()
            .join("MainActivity.kt");
        assert_eq!(d.file.as_deref(), Some(&*file.to_string_lossy()));
        assert_eq!((d.line, d.column), (Some(8), Some(13)));
        assert_eq!(d.message, "Unresolved reference 'Txt'.");
        let lines = drain(&mut rx);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[1], error_line(dir.path()));
        assert_eq!(lines[2], "BUILD FAILED in 1s");
        // The real parser reads the replay's log the same way.
        let parsed = crate::parse::diagnostics(&lines, dir.path());
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].file, d.file);
        assert_eq!((parsed[0].line, parsed[0].column), (Some(8), Some(13)));
        assert_eq!(parsed[0].message, d.message);
    }

    #[tokio::test]
    async fn build_cancels() {
        let dir = tempfile::tempdir().unwrap();
        let (log, _rx) = mpsc::unbounded_channel();
        let (tx, cancel) = oneshot::channel();
        tx.send(()).unwrap();
        let out = Android::replay()
            .build(&request(dir.path()), log, cancel)
            .await
            .unwrap();
        assert_eq!(out.status, JobStatus::Cancelled);
    }

    #[tokio::test]
    async fn app_runs_until_stopped() {
        let android = Android::replay();
        let apk = Path::new("app-debug.apk");
        let app = android.app_id(apk).await.unwrap();
        assert_eq!(app.package, "dev.rig.hellorig");
        assert_eq!(
            app.activity.as_deref(),
            Some("dev.rig.hellorig.MainActivity")
        );
        // A serial of its own, so other tests cannot stop it.
        let serial = "emulator-replay-test";
        let mut launched = android.install_and_launch(serial, apk).await.unwrap();
        assert_eq!(launched.pid, 4242);
        assert_eq!(launched.app, app);
        assert_eq!(
            launched.output.recv().await.as_deref(),
            Some("HelloRig started")
        );
        let pending =
            tokio::time::timeout(Duration::from_millis(100), launched.output.recv()).await;
        assert!(pending.is_err(), "the output stays open while the app runs");
        android.stop(serial, "dev.rig.hellorig").await.unwrap();
        assert_eq!(launched.output.recv().await, None);
    }

    #[tokio::test]
    async fn screenshot_is_a_png() {
        let png = Android::replay().screenshot("emulator-5554").await.unwrap();
        let decoder = png::Decoder::new(std::io::Cursor::new(png));
        let mut reader = decoder.read_info().unwrap();
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        assert_eq!((info.width, info.height), (2, 4));
        let px = info.line_size;
        assert_ne!(buf[..4], buf[3 * px..3 * px + 4], "not one colour");
    }
}
