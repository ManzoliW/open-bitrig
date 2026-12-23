//! The user's own simulators: `xcrun simctl`.

use std::process::Stdio;
use std::time::Duration;

use rig_proto::methods::{JobStatus, Simulator};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};

use crate::helper::{self, Features, RunDir};
use crate::limit::{limits, output};
use crate::sim::{NewDevice, default_device, find_app, parse_devices, products_dir};
use crate::xcode::read_lines;
use crate::{AppleError, BuildOutcome, ImageType, LaunchRequest, LogSender};

/// How long a terminated app gets to go before `simctl launch` is stopped.
const QUIT_GRACE: Duration = Duration::from_secs(5);

fn simctl() -> Command {
    let mut command = Command::new("xcrun");
    command
        .arg("simctl")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    command
}

async fn devices() -> Result<Vec<Simulator>, AppleError> {
    let mut command = simctl();
    command.args(["list", "devices", "available", "-j"]);
    parse_devices(&output(command, "simctl list", None, limits::LIST).await?)
}

pub async fn runtimes_json() -> Result<String, AppleError> {
    let mut command = simctl();
    command.args(["list", "runtimes", "-j"]);
    output(command, "simctl list runtimes", None, limits::LIST).await
}

/// Makes a simulator; returns its UDID (what `simctl create` prints).
pub async fn create(new: &NewDevice) -> Result<String, AppleError> {
    let mut create = simctl();
    create.args(["create", &new.name, &new.device_type, &new.runtime]);
    Ok(output(create, "simctl create", None, limits::CREATE)
        .await?
        .trim()
        .to_owned())
}

/// The iOS simulators. With an iOS runtime installed but no simulator (a
/// fresh install where Xcode never opened), first makes one, as Xcode would.
pub async fn list() -> Result<Vec<Simulator>, AppleError> {
    let sims = devices().await?;
    if !sims.is_empty() {
        return Ok(sims);
    }
    let Some(new) = default_device(&runtimes_json().await?)? else {
        return Ok(sims);
    };
    create(&new).await?;
    devices().await
}

pub async fn boot(udid: &str) -> Result<(), AppleError> {
    // Boots if needed, then waits for the device to finish booting.
    let mut command = simctl();
    command.args(["bootstatus", udid, "-b"]);
    output(command, "simctl bootstatus", Some(udid), limits::BOOT)
        .await
        .map(drop)
}

/// Numbers the screenshot files of this process.
static SHOTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Deletes a file when dropped.
struct TempFile(std::path::PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub async fn screenshot(udid: &str, kind: ImageType) -> Result<Vec<u8>, AppleError> {
    let (flag, ext) = match kind {
        ImageType::Png => ("--type=png", "png"),
        ImageType::Jpeg => ("--type=jpeg", "jpg"),
    };
    // A file, not `-`: simctl's help says `-` is stdout, but Xcode 26 writes
    // a file named `-` instead.
    let n = SHOTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let file =
        TempFile(std::env::temp_dir().join(format!("rig-shot-{}-{n}.{ext}", std::process::id())));
    let mut command = simctl();
    command.args(["io", udid, "screenshot", flag]).arg(&file.0);
    output(
        command,
        "simctl io screenshot",
        Some(udid),
        limits::SCREENSHOT,
    )
    .await?;
    let image = std::fs::read(&file.0)?;
    if image.is_empty() {
        return Err(AppleError::Tool {
            tool: "simctl io screenshot",
            message: "the screenshot is empty".to_owned(),
        });
    }
    Ok(image)
}

async fn bundle_id(app: &std::path::Path) -> Result<String, AppleError> {
    let mut command = Command::new("plutil");
    command
        .args(["-extract", "CFBundleIdentifier", "raw", "-o", "-"])
        .arg(app.join("Info.plist"));
    Ok(output(command, "plutil", None, limits::PLUTIL)
        .await?
        .trim()
        .to_owned())
}

/// Asks the app to quit. Fails when it is not running, which is fine; a
/// hung `simctl terminate` is killed after a few seconds (and `simctl
/// launch` after it), so a stop always ends.
async fn terminate(udid: &str, bundle: &str, log: &LogSender) {
    let mut command = simctl();
    command.args(["terminate", udid, bundle]);
    if let Err(e @ AppleError::Timeout { .. }) =
        output(command, "simctl terminate", Some(udid), limits::TERMINATE).await
    {
        let _ = log.send(format!("rig: {e}"));
    }
}

/// Whether the app with `bundle` runs on simulator `udid`; `None` when
/// that cannot be told (the call failed), which is not taken as stuck.
async fn app_running(udid: &str, bundle: &str) -> Option<bool> {
    let mut command = simctl();
    command.args(["spawn", udid, "launchctl", "list"]);
    output(command, "simctl spawn launchctl", Some(udid), limits::SPAWN)
        .await
        .ok()
        .map(|list| crate::sim::lists_app(&list, bundle))
}

/// Shuts simulator `udid` down and boots it again, saying how it went.
async fn restart(udid: &str, log: &LogSender) {
    let _ = log.send(format!("rig: restarting simulator {udid}"));
    let mut shutdown = simctl();
    shutdown.args(["shutdown", udid]);
    let restarted = match output(shutdown, "simctl shutdown", Some(udid), limits::SHUTDOWN).await {
        Ok(_) => boot(udid).await,
        Err(e) => Err(e),
    };
    let _ = log.send(match restarted {
        Ok(()) => format!(
            "rig: simulator {udid} restarted; try again. If it fails the same way, this Mac's GPU \
             may not run this simulator (see docs/decisions/013-cpu-preview.md)"
        ),
        Err(e) => format!("rig: could not restart simulator {udid}: {e}"),
    });
}

/// Loads rig's helper into the app `command` launches, for the CPU-drawn
/// preview and UI control. Without it (the helper does not build), the run
/// goes on as usual.
async fn helper_env(
    command: &mut Command,
    udid: &str,
    features: Features,
    log: &LogSender,
) -> Option<RunDir> {
    let dylib = match helper::ensure_helper().await {
        Ok(dylib) => dylib,
        Err(e) => {
            let _ = log.send(format!(
                "rig: no CPU-drawn preview or UI control (the helper did not build): {e}"
            ));
            return None;
        }
    };
    let run = match RunDir::new(udid, features) {
        Ok(run) => run,
        Err(e) => {
            let _ = log.send(format!("rig: no CPU-drawn preview or UI control: {e}"));
            return None;
        }
    };
    for (key, value) in run.launch_env(&dylib, features) {
        command.env(key, value);
    }
    Some(run)
}

pub async fn launch(
    request: LaunchRequest,
    log: LogSender,
    mut cancel: oneshot::Receiver<()>,
) -> BuildOutcome {
    let configuration = request.configuration.as_deref().unwrap_or("Debug");
    let products = products_dir(
        &request.work.join(crate::xcode::DERIVED_DATA),
        configuration,
    );
    let prepare = async {
        let app = find_app(&products, request.scheme.as_deref())?;
        let name = app.file_name().unwrap_or_default().to_string_lossy();
        let _ = log.send(format!("rig: installing {name}"));
        let mut install = simctl();
        install.args(["install", &request.udid]).arg(&app);
        output(
            install,
            "simctl install",
            Some(&request.udid),
            limits::INSTALL,
        )
        .await?;
        bundle_id(&app).await
    };
    let bundle = tokio::select! {
        bundle = prepare => match bundle {
            Ok(bundle) => bundle,
            Err(e) => return BuildOutcome::failed(e),
        },
        _ = &mut cancel => return BuildOutcome {
            status: JobStatus::Cancelled,
            diagnostics: Vec::new(),
            error: None,
        },
    };
    let _ = log.send(format!("{}{bundle}", rig_proto::methods::LAUNCH_MARK));

    // A PTY, so the app's output is line-buffered rather than held back.
    let mut command = simctl();
    command
        .args(["launch", "--console-pty", "--terminate-running-process"])
        .args([&request.udid, &bundle])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Emptied when the run ends, however it ends, so screenshots go back
    // to the simulator's screen and UI calls say no app runs.
    let features = Features {
        frames: request.cpu_preview,
        control: request.ui_control,
    };
    let _run_dir = if features.any() {
        helper_env(&mut command, &request.udid, features, &log).await
    } else {
        None
    };
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => return BuildOutcome::failed(format!("cannot run simctl launch: {e}")),
    };
    let (line_tx, mut lines) = mpsc::unbounded_channel();
    let readers = [
        child.stdout.take().map(|s| read_lines(s, line_tx.clone())),
        child.stderr.take().map(|s| read_lines(s, line_tx.clone())),
    ];
    drop(line_tx);

    let mut exit = None;
    let mut stopped = false;
    let mut stuck = false;
    let mut lines_open = true;
    // Until the app prints something, or is seen running: a launch the
    // simulator took and never did would otherwise wait forever.
    let mut unconfirmed = true;
    let check = tokio::time::sleep(limits::START);
    tokio::pin!(check);
    while exit.is_none() || lines_open {
        tokio::select! {
            line = lines.recv(), if lines_open => match line {
                Some(line) if crate::sim::is_launch_line(&line, &bundle) => {}
                Some(line) => { unconfirmed = false; let _ = log.send(line); }
                None => lines_open = false,
            },
            status = child.wait(), if exit.is_none() => exit = Some(status),
            () = &mut check, if unconfirmed && exit.is_none() => {
                unconfirmed = false;
                if app_running(&request.udid, &bundle).await == Some(false) {
                    stuck = true;
                    let _ = log.send(format!(
                        "rig: the app did not start in {} s: the simulator took the request to \
                         open it and did nothing",
                        limits::START.as_secs(),
                    ));
                    let _ = child.kill().await;
                    exit = Some(child.wait().await);
                    // The request stays queued in the simulator and blocks
                    // every later one (even `simctl terminate`) until it
                    // restarts.
                    restart(&request.udid, &log).await;
                }
            }
            _ = &mut cancel, if !stopped && exit.is_none() => {
                stopped = true;
                let _ = log.send("rig: stopping the app".to_owned());
                terminate(&request.udid, &bundle, &log).await;
                match tokio::time::timeout(QUIT_GRACE, child.wait()).await {
                    Ok(status) => exit = Some(status),
                    Err(_) => {
                        // simctl launch does not need a gentle stop.
                        let _ = child.kill().await;
                        exit = Some(child.wait().await);
                    }
                }
            }
        }
    }
    for reader in readers.into_iter().flatten() {
        let _ = reader.await;
    }
    if stuck {
        return BuildOutcome::failed(format!(
            "the app did not start on simulator {} in {} s",
            request.udid,
            limits::START.as_secs()
        ));
    }
    if stopped {
        return BuildOutcome {
            status: JobStatus::Cancelled,
            diagnostics: Vec::new(),
            error: None,
        };
    }
    match exit {
        Some(Ok(status)) if status.success() => {
            let _ = log.send("rig: the app exited".to_owned());
            BuildOutcome {
                status: JobStatus::Succeeded,
                diagnostics: Vec::new(),
                error: None,
            }
        }
        Some(Ok(status)) => BuildOutcome::failed(format!("the app ended: simctl launch {status}")),
        Some(Err(e)) => BuildOutcome::failed(format!("waiting for simctl launch: {e}")),
        None => unreachable!("the loop runs until the process exits"),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use rig_proto::methods::{BuildOptions, UiAction, UiTarget};

    use super::*;
    use crate::{BuildRequest, Xcode, sim};

    /// Runs examples/HelloRig on an iOS simulator with the real Xcode: its
    /// output arrives, a screenshot is a JPEG, and stopping ends the run.
    /// Needs an iOS simulator; CI runs it on macOS with `--ignored`.
    #[tokio::test]
    #[ignore = "needs Xcode and an iOS simulator; slow"]
    async fn runs_hellorig_on_a_simulator() {
        let xcode = Xcode::Real;
        let sims = xcode.simulators().await.unwrap();
        let chosen = sim::choose_for_run(&sims, None).unwrap();
        eprintln!("using {} ({})", chosen.name, chosen.runtime);

        let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/HelloRig");
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("tree");
        crate::xcode::tests::copy_dir(&example, &root);
        let work = tmp.path().join("work");

        let booting = {
            let udid = chosen.udid.clone();
            tokio::spawn(async move { Xcode::Real.boot(&udid).await })
        };
        let (log, mut lines) = mpsc::unbounded_channel();
        let (_keep, cancel) = oneshot::channel();
        let built = xcode
            .build(
                BuildRequest {
                    root: root.clone(),
                    dir: root.clone(),
                    work: work.clone(),
                    options: BuildOptions {
                        destination: Some(sim::destination(&chosen.udid)),
                        ..BuildOptions::default()
                    },
                },
                log,
                cancel,
            )
            .await;
        let mut text = String::new();
        while let Ok(line) = lines.try_recv() {
            text.push_str(&line);
            text.push('\n');
        }
        assert_eq!(built.status, JobStatus::Succeeded, "{built:?}\n{text}");
        booting.await.unwrap().unwrap();

        let (log, mut lines) = mpsc::unbounded_channel();
        let (stop, cancel) = oneshot::channel();
        let request = LaunchRequest {
            work,
            scheme: None,
            configuration: None,
            udid: chosen.udid.clone(),
            cpu_preview: false,
            ui_control: false,
        };
        let request_again = request.clone();
        let run = tokio::spawn(async move { Xcode::Real.launch(request, log, cancel).await });
        let mut seen = String::new();
        // A cold simulator on a busy CI runner can take minutes to start the app.
        let started = tokio::time::timeout(Duration::from_secs(300), async {
            while let Some(line) = lines.recv().await {
                seen.push_str(&line);
                seen.push('\n');
                if line.contains("HelloRig started") {
                    return;
                }
            }
        })
        .await;
        assert!(started.is_ok(), "no output from the app:\n{seen}");

        // The first screenshot of a cold simulator can outlast its time limit
        // on a busy CI runner. Only a timeout is tried again.
        let mut tries = 1;
        let jpeg = loop {
            match xcode.screenshot(&chosen.udid, ImageType::Jpeg).await {
                Err(AppleError::Timeout { .. }) if tries < 6 => {
                    println!("screenshot {tries} timed out; trying again");
                    tries += 1;
                }
                shot => break shot.unwrap(),
            }
        };
        assert_eq!(&jpeg[..2], [0xFF, 0xD8], "not a JPEG");
        let png = xcode
            .screenshot(&chosen.udid, ImageType::Png)
            .await
            .unwrap();
        assert_eq!(&png[1..4], b"PNG");
        // CI keeps the screen, to see that the app is drawn (older Macs, such
        // as a 2012 MacBook Pro, draw the simulator screen black).
        if let Some(dir) = std::env::var_os("RIG_TEST_SHOTS") {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(Path::new(&dir).join("hellorig.png"), &png).unwrap();
        }

        stop.send(()).unwrap();
        let outcome = tokio::time::timeout(Duration::from_secs(30), run)
            .await
            .expect("the run stops")
            .unwrap();
        assert_eq!(outcome.status, JobStatus::Cancelled, "{outcome:?}");

        // Again with the helper: it is built with this Xcode and loaded
        // into the app, its frames become the screenshot, and it answers UI
        // control.
        let (log, mut lines) = mpsc::unbounded_channel();
        let (stop, cancel) = oneshot::channel();
        let request = LaunchRequest {
            cpu_preview: true,
            ui_control: true,
            ..request_again
        };
        let udid = chosen.udid.clone();
        let run = tokio::spawn(async move { Xcode::Real.launch(request, log, cancel).await });
        let mut seen = String::new();
        let frame = tokio::time::timeout(Duration::from_secs(300), async {
            loop {
                while let Ok(line) = lines.try_recv() {
                    seen.push_str(&line);
                    seen.push('\n');
                }
                if let Some(frame) = crate::helper::latest_frame(&udid) {
                    return frame;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        })
        .await;
        let frame = frame.unwrap_or_else(|_| panic!("no CPU-drawn frame:\n{seen}"));
        assert_eq!(&frame[1..4], b"PNG");
        let shot = xcode.screenshot(&udid, ImageType::Jpeg).await.unwrap();
        assert_eq!(&shot[1..4], b"PNG", "the screenshot is the app's frame");
        if let Some(dir) = std::env::var_os("RIG_TEST_SHOTS") {
            std::fs::write(Path::new(&dir).join("hellorig-cpu.png"), &frame).unwrap();
        }

        // UI control: the app's elements, then a tap, a fill and a return,
        // each seen in the app's output and on its screen.
        let shows = |text: &'static str| {
            let udid = udid.clone();
            async move {
                let mut last = String::new();
                // Long enough to ask again after a request that got no answer.
                let found = tokio::time::timeout(Duration::from_secs(150), async {
                    loop {
                        match xcode_ui_snapshot(&udid).await {
                            Ok(tree) if tree.shows(text) => return tree,
                            Ok(tree) => last = tree.to_string(),
                            Err(e) => last = e.to_string(),
                        }
                        tokio::time::sleep(Duration::from_millis(300)).await;
                    }
                })
                .await;
                found.unwrap_or_else(|_| panic!("{text:?} never showed; the app showed:\n{last}"))
            }
        };
        let tree = shows("Hello, rig!").await;
        eprintln!("the app's elements:\n{tree}");
        let button = tree
            .elements
            .iter()
            .find(|e| e.label == "Tapped 0 times")
            .unwrap_or_else(|| panic!("no counter button:\n{tree}"));
        assert_eq!(button.role, "button", "{tree}");
        let act = |action: UiAction| {
            let udid = udid.clone();
            async move {
                let asked = std::time::Instant::now();
                let done = Xcode::Real.ui_act(&udid, &action).await;
                let took = asked.elapsed();
                eprintln!("{action:?} took {took:.1?}");
                done.unwrap_or_else(|e| panic!("{action:?} failed after {took:.1?}: {e}"))
            }
        };
        let done = act(UiAction::Tap {
            target: UiTarget::by_ref(&button.reference),
        })
        .await;
        assert_eq!(done, "tapped button \"Tapped 0 times\"");
        printed(&mut lines, "tapped 1 times").await;
        shows("Tapped 1 times").await;

        let name = UiTarget {
            id: Some("name".into()),
            ..UiTarget::default()
        };
        act(UiAction::Fill {
            target: name,
            text: "Ada".into(),
        })
        .await;
        shows("Hello, Ada!").await;
        act(UiAction::Press {
            key: "return".into(),
        })
        .await;
        printed(&mut lines, "submitted Ada").await;

        stop.send(()).unwrap();
        let outcome = tokio::time::timeout(Duration::from_secs(30), run)
            .await
            .expect("the run stops")
            .unwrap();
        assert_eq!(outcome.status, JobStatus::Cancelled, "{outcome:?}");
        assert!(
            crate::helper::latest_frame(&udid).is_none(),
            "the frame outlived the run"
        );
        let ended = xcode_ui_snapshot(&udid).await.unwrap_err().to_string();
        assert!(ended.contains("no app started by rig"), "{ended}");
    }

    /// Waits until the app prints a line with `text`.
    async fn printed(lines: &mut mpsc::UnboundedReceiver<String>, text: &str) {
        let mut seen = String::new();
        let found = tokio::time::timeout(Duration::from_secs(30), async {
            while let Some(line) = lines.recv().await {
                seen.push_str(&line);
                seen.push('\n');
                if line.contains(text) {
                    return;
                }
            }
        })
        .await;
        assert!(found.is_ok(), "the app never printed {text:?}:\n{seen}");
    }

    async fn xcode_ui_snapshot(udid: &str) -> Result<rig_proto::methods::UiTree, AppleError> {
        Xcode::Real.ui_snapshot(udid).await
    }
}
