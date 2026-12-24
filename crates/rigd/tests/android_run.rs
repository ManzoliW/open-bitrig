//! Android on the PC itself: a rigd with no paired Mac runs an app on an
//! Android emulator, with `Android::Replay` standing in for the SDK (a
//! fixed device list, a canned Gradle log, a small PNG screen and a short
//! app output). The same protocol as iOS runs: `node.info` targets,
//! `sim.*`, `run.start`/`run.stop`, the launch mark and diagnostics.

mod common;

use std::path::Path;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use common::{Server, start_with, test_repo};
use rig_android::Android;
use rig_core::client::Client;
use rig_proto::frame::{FrameKind, decode_frame};
use rig_proto::methods::{
    JobDone, JobDoneParams, JobGet, JobIdParams, JobLog, JobLogParams, JobStatus, LAUNCH_MARK,
    NodeInfoMethod, NodeParams, NotificationMethod, PLATFORM_ANDROID, RunStart, RunStartParams,
    RunStop, Severity, SimAct, SimActParams, SimBoot, SimList, SimParams, SimScreenshot,
    SimSnapshot, SimStreamStart, SimStreamStop, SimWait, SimWaitParams, StreamParams,
    TARGET_ANDROID_DEVICE, TARGET_ANDROID_EMU, UiAction, UiTarget,
};
use rig_proto::rpc::Notification;
use tokio::sync::mpsc::UnboundedReceiver;

const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

/// A rigd called `pc`, with no Mac paired and a replayed Android SDK.
async fn pc() -> (Server, Client) {
    pc_with(Android::replay()).await
}

async fn pc_with(android: Android) -> (Server, Client) {
    let server = start_with(|s| {
        s.with_name("pc")
            .with_xcode(None)
            .with_android(Some(android))
    })
    .await;
    let client = Client::connect(&server.url, &server.token).await.unwrap();
    (server, client)
}

/// A repository with a Gradle project in `android/`.
fn android_repo() -> tempfile::TempDir {
    let repo = test_repo();
    let app = repo.path().join("android");
    std::fs::create_dir_all(app.join("app")).unwrap();
    std::fs::write(app.join("gradlew"), "#!/bin/sh\n").unwrap();
    std::fs::write(app.join("gradlew.bat"), "@echo off\r\n").unwrap();
    std::fs::write(app.join("settings.gradle.kts"), "include(\":app\")\n").unwrap();
    repo
}

fn run_params(repo: &Path, target: Option<&str>) -> RunStartParams {
    RunStartParams {
        path: repo.join("android").to_string_lossy().into_owned(),
        target: target.map(str::to_owned),
        ..RunStartParams::default()
    }
}

/// Collects job `id`'s log until `until` says stop; returns the log and
/// `job.done` if it came.
async fn listen(
    notes: &mut UnboundedReceiver<Notification>,
    id: &str,
    until: impl Fn(&str, Option<&JobDoneParams>) -> bool,
) -> (String, Option<JobDoneParams>) {
    let mut log = String::new();
    let mut done = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while !until(&log, done.as_ref()) {
        let note = tokio::time::timeout_at(deadline, notes.recv())
            .await
            .unwrap_or_else(|_| panic!("timed out; job {id} logged:\n{log}"))
            .expect("connection open");
        if note.method == JobLog::NAME {
            let p: JobLogParams = serde_json::from_value(note.params).unwrap();
            if p.job_id == id {
                log.push_str(&p.text);
            }
        } else if note.method == JobDone::NAME {
            let p: JobDoneParams = serde_json::from_value(note.params).unwrap();
            if p.job_id == id {
                done = Some(p);
            }
        }
    }
    (log, done)
}

#[tokio::test]
async fn node_info_lists_the_android_targets() {
    let (_server, pc) = pc().await;
    let info = pc.call::<NodeInfoMethod>(()).await.unwrap();
    assert_eq!(info.targets, [TARGET_ANDROID_EMU, TARGET_ANDROID_DEVICE]);

    let bare = start_with(|s| s.with_name("bare").with_xcode(None)).await;
    let client = Client::connect(&bare.url, &bare.token).await.unwrap();
    let info = client.call::<NodeInfoMethod>(()).await.unwrap();
    assert!(info.targets.is_empty(), "{:?}", info.targets);
}

#[tokio::test]
async fn lists_boots_and_screenshots_android_devices() {
    let (_server, pc) = pc().await;
    let sims = pc.call::<SimList>(NodeParams::default()).await.unwrap();
    let phone = sims
        .iter()
        .find(|s| s.name == "Replay_Phone")
        .unwrap_or_else(|| panic!("{sims:?}"));
    assert_eq!(phone.udid, "emulator-5554");
    assert_eq!(phone.platform, PLATFORM_ANDROID);
    assert!(phone.is_booted());
    assert_eq!(phone.runtime, "Android 17 (API 37)");
    assert!(sims.iter().all(|s| s.is_android()), "{sims:?}");

    let only = pc
        .call::<SimList>(NodeParams {
            node: None,
            platform: Some("android".into()),
        })
        .await
        .unwrap();
    assert_eq!(only, sims);
    // No Mac is paired, so asking for iOS says how to pair one.
    let ios = pc
        .call::<SimList>(NodeParams {
            node: None,
            platform: Some("ios".into()),
        })
        .await
        .unwrap_err();
    assert!(ios.to_string().contains("no node is paired"), "{ios}");

    let shot = pc
        .call::<SimScreenshot>(SimParams::default())
        .await
        .unwrap();
    assert_eq!(shot.simulator.udid, "emulator-5554");
    assert!(shot.simulator.is_android());
    let png = BASE64.decode(&shot.png).unwrap();
    assert!(png.starts_with(&PNG_MAGIC), "not a PNG");

    let tablet = pc
        .call::<SimBoot>(SimParams {
            node: None,
            simulator: Some("avd:Replay_Tablet".into()),
        })
        .await
        .unwrap();
    assert_eq!(tablet.udid, "emulator-5556");
    assert_eq!(tablet.name, "Replay_Tablet");
    assert!(tablet.is_booted());
}

#[tokio::test]
async fn streams_the_android_screen_as_png_frames() {
    let (_server, pc) = pc().await;
    let mut frames = pc.take_frames().unwrap();
    let stream = pc
        .call::<SimStreamStart>(SimParams {
            node: None,
            simulator: Some("Replay_Phone".into()),
        })
        .await
        .unwrap();
    assert_eq!(stream.simulator.udid, "emulator-5554");

    let frame = tokio::time::timeout(Duration::from_secs(10), frames.recv())
        .await
        .expect("a frame in time")
        .unwrap();
    let (header, payload) = decode_frame(&frame).unwrap();
    assert_eq!(header.kind, FrameKind::SimFrame);
    assert_eq!(header.stream_id, stream.stream);
    assert_eq!(header.sequence, 0);
    assert!(payload.starts_with(&PNG_MAGIC), "not a PNG");

    pc.call::<SimStreamStop>(StreamParams {
        stream: stream.stream,
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn runs_on_the_emulator_until_stopped() {
    let (_server, pc) = pc().await;
    let repo = android_repo();
    let mut notes = pc.take_notifications().unwrap();

    let job = pc
        .call::<RunStart>(run_params(repo.path(), Some(TARGET_ANDROID_EMU)))
        .await
        .unwrap();
    assert_eq!(job.kind, "run");
    assert_eq!(job.node, "pc");
    let simulator = job.simulator.clone().expect("a run names its device");
    assert_eq!(simulator.udid, "emulator-5554");
    assert!(simulator.is_android());
    assert!(job.title.ends_with("on Replay_Phone"), "{}", job.title);

    let (log, done) = listen(&mut notes, &job.id, |log, _| {
        log.contains("HelloRig started")
    })
    .await;
    assert!(done.is_none(), "the run ended early:\n{log}");
    assert!(log.contains("> Task :app:compileDebugKotlin"), "{log}");
    assert!(log.contains("BUILD SUCCESSFUL"), "{log}");
    let mark = format!("{LAUNCH_MARK}dev.rig.hellorig\n");
    let launched = log.find(&mark).unwrap_or_else(|| panic!("{log}"));
    assert!(
        log[launched..].contains("HelloRig started"),
        "the app's output comes after the launch mark:\n{log}"
    );

    // The screen of the run's device, as a client would ask for it.
    let shot = pc
        .call::<SimScreenshot>(SimParams {
            node: None,
            simulator: Some(simulator.udid.clone()),
        })
        .await
        .unwrap();
    assert!(BASE64.decode(&shot.png).unwrap().starts_with(&PNG_MAGIC));

    pc.call::<RunStop>(JobIdParams {
        job_id: job.id.clone(),
    })
    .await
    .unwrap();
    let (_, done) = listen(&mut notes, &job.id, |_, done| done.is_some()).await;
    assert_eq!(done.unwrap().status, JobStatus::Cancelled);
}

#[tokio::test]
async fn running_again_replaces_the_earlier_android_run() {
    let (_server, pc) = pc().await;
    let repo = android_repo();
    let mut notes = pc.take_notifications().unwrap();

    let first = pc
        .call::<RunStart>(run_params(repo.path(), Some(TARGET_ANDROID_EMU)))
        .await
        .unwrap();
    listen(&mut notes, &first.id, |log, _| {
        log.contains("HelloRig started")
    })
    .await;

    let second = pc
        .call::<RunStart>(run_params(repo.path(), Some(TARGET_ANDROID_EMU)))
        .await
        .unwrap();
    let (_, done) = listen(&mut notes, &first.id, |_, done| done.is_some()).await;
    assert_eq!(done.unwrap().status, JobStatus::Cancelled);
    let (log, done) = listen(&mut notes, &second.id, |log, _| {
        log.contains("HelloRig started")
    })
    .await;
    assert!(done.is_none(), "{log}");
    pc.call::<RunStop>(JobIdParams { job_id: second.id })
        .await
        .unwrap();
}

#[tokio::test]
async fn a_failed_gradle_build_reports_its_error() {
    let (_server, pc) = pc().await;
    let repo = android_repo();
    std::fs::write(repo.path().join("android").join("REPLAY_FAIL"), "").unwrap();
    let mut notes = pc.take_notifications().unwrap();

    // No target: with no Mac paired and an SDK here, it is the emulator.
    let job = pc
        .call::<RunStart>(run_params(repo.path(), None))
        .await
        .unwrap();
    assert!(job.simulator.as_ref().is_some_and(|s| s.is_android()));
    let (log, done) = listen(&mut notes, &job.id, |_, done| done.is_some()).await;
    let done = done.unwrap();
    assert_eq!(done.status, JobStatus::Failed, "{log}");
    assert_eq!(done.errors, 1);
    assert!(!log.contains(LAUNCH_MARK), "{log}");

    let detail = pc
        .call::<JobGet>(JobIdParams {
            job_id: job.id.clone(),
        })
        .await
        .unwrap();
    let [diagnostic] = detail.diagnostics.as_slice() else {
        panic!("{:?}", detail.diagnostics);
    };
    assert_eq!(diagnostic.severity, Severity::Error);
    assert_eq!(diagnostic.message, "Unresolved reference 'Txt'.");
    assert_eq!(
        diagnostic.file.as_deref(),
        Some("android/app/src/main/java/dev/rig/hellorig/MainActivity.kt")
    );
    assert_eq!((diagnostic.line, diagnostic.column), (Some(8), Some(13)));
    let expected = ["app", "src", "main", "java", "dev", "rig", "hellorig"]
        .iter()
        .fold(repo.path().join("android"), |p, part| p.join(part))
        .join("MainActivity.kt");
    assert_eq!(
        diagnostic.path.as_deref(),
        Some(&*expected.to_string_lossy())
    );
}

#[tokio::test]
async fn unknown_targets_are_refused() {
    let (_server, pc) = pc().await;
    let repo = android_repo();
    let error = pc
        .call::<RunStart>(run_params(repo.path(), Some("windows-phone")))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("unknown target"), "{error}");
}

fn on(simulator: &str) -> SimParams {
    SimParams {
        node: None,
        simulator: Some(simulator.to_owned()),
    }
}

async fn act(pc: &Client, action: UiAction) -> Result<String, String> {
    pc.call::<SimAct>(SimActParams {
        node: None,
        simulator: None,
        action,
    })
    .await
    .map(|acted| acted.done)
    .map_err(|e| e.to_string())
}

#[tokio::test]
async fn reads_and_drives_the_running_android_app() {
    let (_server, pc) = pc().await;
    let repo = android_repo();
    let mut notes = pc.take_notifications().unwrap();
    let job = pc
        .call::<RunStart>(run_params(repo.path(), Some(TARGET_ANDROID_EMU)))
        .await
        .unwrap();
    listen(&mut notes, &job.id, |log, _| {
        log.contains("HelloRig started")
    })
    .await;

    // No simulator named: the run's.
    let shot = pc.call::<SimSnapshot>(SimParams::default()).await.unwrap();
    assert_eq!(shot.simulator.udid, "emulator-5554");
    assert_eq!(shot.tree.app, "dev.rig.hellorig");
    let text = shot.tree.to_string();
    assert!(
        text.contains("button \"Tapped 0 times\" [ref=e2]"),
        "{text}"
    );

    let done = act(
        &pc,
        UiAction::Tap {
            target: UiTarget::by_ref("e2"),
        },
    )
    .await;
    assert_eq!(done.unwrap(), "tapped button \"Tapped 0 times\"");
    listen(&mut notes, &job.id, |log, _| log.contains("tapped 1 times")).await;
    // A click on the preview, on the same button.
    let click = UiTarget {
        x: Some(0.5),
        y: Some(0.23),
        relative: true,
        ..UiTarget::default()
    };
    assert_eq!(
        act(&pc, UiAction::Tap { target: click }).await.unwrap(),
        "tapped 540, 552"
    );
    listen(&mut notes, &job.id, |log, _| log.contains("tapped 2 times")).await;

    // The button of that snapshot says something else by now.
    let stale = act(
        &pc,
        UiAction::Tap {
            target: UiTarget::by_ref("e2"),
        },
    )
    .await
    .unwrap_err();
    assert!(
        stale.contains("e2 is gone (or from an older snapshot); take a new snapshot"),
        "{stale}"
    );

    let fill = |text: &str| UiAction::Fill {
        target: UiTarget {
            id: Some("name".into()),
            ..UiTarget::default()
        },
        text: text.into(),
    };
    let refused = act(&pc, fill("Zoë")).await.unwrap_err();
    assert!(refused.contains("ASCII only"), "{refused}");
    act(&pc, fill("Ada")).await.unwrap();
    let wait = |text: &str, gone: bool| SimWaitParams {
        node: None,
        simulator: None,
        text: text.to_owned(),
        gone,
        timeout_ms: Some(600),
    };
    pc.call::<SimWait>(wait("Hello, Ada!", false))
        .await
        .unwrap();
    pc.call::<SimWait>(wait("Hello, rig!", true)).await.unwrap();
    let never = pc
        .call::<SimWait>(wait("Goodbye", false))
        .await
        .unwrap_err()
        .to_string();
    assert!(never.contains("did not appear in 0.6 s"), "{never}");
    assert!(never.contains("text \"Hello, Ada!\""), "{never}");
    act(
        &pc,
        UiAction::Press {
            key: "return".into(),
        },
    )
    .await
    .unwrap();
    listen(&mut notes, &job.id, |log, _| log.contains("submitted Ada")).await;
}

#[tokio::test]
async fn ui_control_can_be_turned_off_here_too() {
    let server = start_with(|s| {
        s.with_xcode(None)
            .with_android(Some(Android::replay()))
            .with_node_config(rig_core::config::NodeConfig {
                ui_control: false,
                ..rig_core::config::NodeConfig::default()
            })
    })
    .await;
    let pc = Client::connect(&server.url, &server.token).await.unwrap();
    let error = pc
        .call::<SimSnapshot>(SimParams::default())
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("UI control is off"), "{error}");
}

#[tokio::test]
async fn runs_shows_drives_and_stops_on_a_phone() {
    let (_server, pc) = pc_with(Android::replay_with_phones()).await;
    let repo = android_repo();
    let mut notes = pc.take_notifications().unwrap();
    let job = pc
        .call::<RunStart>(run_params(repo.path(), Some(TARGET_ANDROID_DEVICE)))
        .await
        .unwrap();
    let phone = job.simulator.clone().unwrap();
    assert_eq!(phone.udid, "R58M123ABC");
    listen(&mut notes, &job.id, |log, _| {
        log.contains("HelloRig started")
    })
    .await;

    let shot = pc.call::<SimScreenshot>(on(&phone.udid)).await.unwrap();
    assert_eq!(shot.simulator, phone);
    let stream = pc.call::<SimStreamStart>(on(&phone.udid)).await.unwrap();
    assert_eq!(stream.simulator, phone);
    // The run's phone, though an emulator is up too.
    let tree = pc.call::<SimSnapshot>(SimParams::default()).await.unwrap();
    assert_eq!(tree.simulator, phone);
    act(
        &pc,
        UiAction::Tap {
            target: UiTarget::by_text("Tapped"),
        },
    )
    .await
    .unwrap();
    listen(&mut notes, &job.id, |log, _| log.contains("tapped 1 times")).await;

    pc.call::<RunStop>(JobIdParams {
        job_id: job.id.clone(),
    })
    .await
    .unwrap();
    let (_, done) = listen(&mut notes, &job.id, |_, done| done.is_some()).await;
    assert_eq!(done.unwrap().status, JobStatus::Cancelled);
}

#[tokio::test]
async fn phones_that_are_not_ready_say_what_to_do() {
    let (_server, pc) = pc_with(Android::replay_with_phones()).await;
    let repo = android_repo();
    for (id, says) in [
        ("ZY22LOCKED", "Allow USB debugging?"),
        ("192.168.1.20:5555", "is offline"),
    ] {
        let run = RunStartParams {
            simulator: Some(id.into()),
            ..run_params(repo.path(), None)
        };
        for error in [
            pc.call::<RunStart>(run).await.unwrap_err(),
            pc.call::<SimBoot>(on(id)).await.unwrap_err(),
            pc.call::<SimScreenshot>(on(id)).await.unwrap_err(),
            pc.call::<SimStreamStart>(on(id)).await.unwrap_err(),
            pc.call::<SimSnapshot>(on(id)).await.unwrap_err(),
        ] {
            assert!(error.to_string().contains(says), "{error}");
        }
    }
}
