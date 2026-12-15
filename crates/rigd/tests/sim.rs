//! M6 on any OS: a PC rigd runs an app on a paired node whose Xcode and
//! simulators are a replayed recording. The app's output streams back as
//! the job's log, the screen comes back as binary frames, and a run stops
//! when asked or when the project is run again.

mod common;

use std::path::Path;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use common::{Server, start_with, test_repo};
use rig_apple::Xcode;
use rig_core::client::Client;
use rig_core::config::NodeConfig;
use rig_proto::frame::{FrameKind, decode_frame};
use rig_proto::methods::{
    JobDone, JobDoneParams, JobGet, JobIdParams, JobLog, JobLogParams, JobStatus, NodeAdd,
    NodeAddParams, NodeLink, NodeList, NodeParams, NotificationMethod, PairStart, RunStart,
    RunStartParams, RunStop, SimAct, SimActParams, SimBoot, SimList, SimParams, SimScreenshot,
    SimSnapshot, SimStreamStart, SimStreamStop, SimWait, SimWaitParams, StreamParams, UiAction,
    UiTarget,
};
use rig_proto::rpc::Notification;
use tokio::sync::mpsc::UnboundedReceiver;

fn fixture() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../rig-apple/fixtures/replay-run")
}

/// A PC paired with a node whose Xcode replays `replay-run`.
async fn paired() -> (Server, Server, Client) {
    let config = NodeConfig {
        bind: "127.0.0.1".into(),
        port: 0,
        discovery: false,
        cpu_preview: false,
        ui_control: true,
    };
    let xcode = Some(Xcode::replay(fixture(), Duration::from_millis(20)));
    let mac_server = start_with(move |s| {
        s.with_name("mac")
            .with_node_config(config)
            .with_xcode(xcode)
    })
    .await;
    let pc_server = start_with(|s| s.with_name("pc").with_xcode(None)).await;
    let mac = Client::connect(&mac_server.url, &mac_server.token)
        .await
        .unwrap();
    let pc = Client::connect(&pc_server.url, &pc_server.token)
        .await
        .unwrap();
    let code = mac.call::<PairStart>(()).await.unwrap();
    pc.call::<NodeAdd>(NodeAddParams {
        host: "127.0.0.1".into(),
        code: code.code.clone(),
        port: Some(code.port),
    })
    .await
    .unwrap();
    for _ in 0..100 {
        let list = pc.call::<NodeList>(()).await.unwrap();
        if matches!(
            list.paired.first().map(|n| &n.link),
            Some(NodeLink::Connected { .. })
        ) {
            return (mac_server, pc_server, pc);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the node link did not come up");
}

fn app_repo() -> tempfile::TempDir {
    let repo = test_repo();
    let ios = repo.path().join("ios");
    std::fs::create_dir_all(ios.join("App.xcodeproj")).unwrap();
    std::fs::write(ios.join("App.xcodeproj/project.pbxproj"), "// project\n").unwrap();
    std::fs::create_dir_all(ios.join("Sources/App")).unwrap();
    std::fs::write(ios.join("Sources/App/View.swift"), "struct View {}\n").unwrap();
    repo
}

fn run_params(repo: &Path) -> RunStartParams {
    RunStartParams {
        path: repo.join("ios").to_string_lossy().into_owned(),
        ..RunStartParams::default()
    }
}

fn sim(name: &str) -> SimParams {
    SimParams {
        node: None,
        simulator: Some(name.into()),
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
async fn lists_boots_and_screenshots() {
    let (_mac, _pc_server, pc) = paired().await;
    let sims = pc.call::<SimList>(NodeParams::default()).await.unwrap();
    assert_eq!(sims.len(), 4, "{sims:?}");

    let none = pc
        .call::<SimScreenshot>(SimParams::default())
        .await
        .unwrap_err();
    assert!(
        none.to_string().contains("no simulator is running"),
        "{none}"
    );

    let booted = pc.call::<SimBoot>(SimParams::default()).await.unwrap();
    assert_eq!(booted.name, "iPhone 17 Pro");
    assert!(booted.is_booted());

    let shot = pc.call::<SimScreenshot>(sim("iPhone 17")).await.unwrap();
    assert_eq!(shot.simulator.name, "iPhone 17");
    let png = BASE64.decode(&shot.png).unwrap();
    assert_eq!(png, std::fs::read(fixture().join("screen.png")).unwrap());

    let missing = pc.call::<SimBoot>(sim("Pixel 9")).await.unwrap_err();
    assert!(
        missing.to_string().contains("no simulator called"),
        "{missing}"
    );
}

#[tokio::test]
async fn streams_the_screen_as_frames() {
    let (_mac, _pc_server, pc) = paired().await;
    let mut frames = pc.take_frames().unwrap();
    let stream = pc.call::<SimStreamStart>(sim("iPhone 17")).await.unwrap();
    assert_eq!(stream.simulator.name, "iPhone 17");

    let frame = tokio::time::timeout(Duration::from_secs(10), frames.recv())
        .await
        .expect("a frame in time")
        .unwrap();
    let (header, payload) = decode_frame(&frame).unwrap();
    assert_eq!(header.kind, FrameKind::SimFrame);
    assert_eq!(header.stream_id, stream.stream);
    assert_eq!(header.sequence, 0);
    assert_eq!(
        payload,
        std::fs::read(fixture().join("screen.jpg")).unwrap()
    );

    pc.call::<SimStreamStop>(StreamParams {
        stream: stream.stream,
    })
    .await
    .unwrap();
    // The unchanged screen is resent every 2 s while streaming; after the
    // stop nothing more comes.
    while let Ok(Some(_)) = tokio::time::timeout(Duration::from_millis(300), frames.recv()).await {}
    let late = tokio::time::timeout(Duration::from_millis(2500), frames.recv()).await;
    assert!(late.is_err(), "a frame came after the stream stopped");
}

#[tokio::test]
async fn run_streams_app_output_until_stopped() {
    let (_mac, _pc_server, pc) = paired().await;
    let repo = app_repo();
    let mut notes = pc.take_notifications().unwrap();

    let job = pc.call::<RunStart>(run_params(repo.path())).await.unwrap();
    assert_eq!(job.kind, "run");
    let simulator = job.simulator.clone().expect("a run names its simulator");
    assert_eq!(simulator.name, "iPhone 17 Pro");
    assert!(job.title.ends_with("on iPhone 17 Pro"), "{}", job.title);

    let (log, done) = listen(&mut notes, &job.id, |log, _| log.contains("App started")).await;
    assert!(done.is_none(), "the run ended early:\n{log}");
    assert!(log.contains("** BUILD SUCCEEDED **"), "{log}");
    assert!(log.contains("running on iPhone 17 Pro (iOS 26.2"), "{log}");

    pc.call::<RunStop>(JobIdParams {
        job_id: job.id.clone(),
    })
    .await
    .unwrap();
    let (_, done) = listen(&mut notes, &job.id, |_, done| done.is_some()).await;
    assert_eq!(done.unwrap().status, JobStatus::Cancelled);
}

#[tokio::test]
async fn reads_and_drives_the_running_apps_screen() {
    let (_mac, _pc_server, pc) = paired().await;
    let repo = app_repo();
    let mut notes = pc.take_notifications().unwrap();
    let job = pc.call::<RunStart>(run_params(repo.path())).await.unwrap();
    listen(&mut notes, &job.id, |log, _| log.contains("App started")).await;

    // No simulator named: the run's.
    let shot = pc.call::<SimSnapshot>(SimParams::default()).await.unwrap();
    assert_eq!(shot.simulator.name, "iPhone 17 Pro");
    let text = shot.tree.to_string();
    assert!(
        text.contains("button \"Tapped 0 times\" [ref=e2]"),
        "{text}"
    );

    let acted = pc
        .call::<SimAct>(SimActParams {
            node: None,
            simulator: None,
            action: UiAction::Tap {
                target: UiTarget::by_text("tapped 0"),
            },
        })
        .await
        .unwrap();
    assert_eq!(acted.done, "tapped button \"Tapped 0 times\"");

    let wait = |text: &str, gone: bool| SimWaitParams {
        node: None,
        simulator: None,
        text: text.to_owned(),
        gone,
        timeout_ms: Some(600),
    };
    let seen = pc.call::<SimWait>(wait("hello, rig", false)).await.unwrap();
    assert!(seen.tree.shows("Hello, rig!"));
    pc.call::<SimWait>(wait("Goodbye", true)).await.unwrap();
    let never = pc
        .call::<SimWait>(wait("Goodbye", false))
        .await
        .unwrap_err()
        .to_string();
    assert!(
        never.contains("\"Goodbye\" did not appear in 0.6 s"),
        "{never}"
    );
    assert!(never.contains("text \"Hello, rig!\" [ref=e1]"), "{never}");

    let missing = pc
        .call::<SimAct>(SimActParams {
            node: None,
            simulator: None,
            action: UiAction::Tap {
                target: UiTarget::by_text("Nope"),
            },
        })
        .await
        .unwrap_err();
    assert!(
        missing.to_string().contains("no element \"Nope\""),
        "{missing}"
    );
}

#[tokio::test]
async fn running_again_replaces_the_earlier_run() {
    let (_mac, _pc_server, pc) = paired().await;
    let repo = app_repo();
    let mut notes = pc.take_notifications().unwrap();

    let first = pc.call::<RunStart>(run_params(repo.path())).await.unwrap();
    listen(&mut notes, &first.id, |log, _| log.contains("App started")).await;

    let second = pc.call::<RunStart>(run_params(repo.path())).await.unwrap();
    let (_, done) = listen(&mut notes, &first.id, |_, done| done.is_some()).await;
    assert_eq!(done.unwrap().status, JobStatus::Cancelled);
    let (log, done) = listen(&mut notes, &second.id, |log, _| log.contains("App started")).await;
    assert!(done.is_none(), "{log}");
    // Its first lines came while the test waited on the first run.
    let detail = pc
        .call::<JobGet>(JobIdParams {
            job_id: second.id.clone(),
        })
        .await
        .unwrap();
    let expected = format!("stopping the earlier run (job {})", first.id);
    assert!(detail.log.contains(&expected), "{}", detail.log);
}

#[tokio::test]
async fn a_duo_run_builds_once_and_launches_on_two_simulators() {
    let (_mac, _pc_server, pc) = paired().await;
    let repo = app_repo();
    let mut notes = pc.take_notifications().unwrap();
    let mut frames = pc.take_frames().unwrap();

    let params = RunStartParams {
        device: Some("iphone-duo".into()),
        ..run_params(repo.path())
    };
    let job = pc.call::<RunStart>(params).await.unwrap();
    let duo = job.duo.clone().expect("a Duo run names both simulators");
    // The replay has no stand-in type: the smallest iPhone and iPad.
    assert_eq!(duo.cover.name, "iPhone 17");
    assert_eq!(duo.inner.name, "iPad Pro 11-inch (M5)");
    assert_eq!(
        job.simulator.as_ref().map(|s| &s.udid),
        Some(&duo.cover.udid)
    );
    assert!(
        job.title.ends_with("on iPhone Duo (emulated)"),
        "{}",
        job.title
    );

    let (log, done) = listen(&mut notes, &job.id, |log, _| {
        log.contains("[cover] App started") && log.contains("[inner] App started")
    })
    .await;
    assert!(done.is_none(), "the run ended early:\n{log}");
    assert_eq!(log.matches("** BUILD SUCCEEDED **").count(), 1, "{log}");
    assert!(log.contains("emulated iPhone Duo (layout only)"), "{log}");

    // Both screens stream.
    for udid in [&duo.cover.udid, &duo.inner.udid] {
        let stream = pc.call::<SimStreamStart>(sim(udid)).await.unwrap();
        assert_eq!(&stream.simulator.udid, udid);
        let frame = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let frame = frames.recv().await.unwrap();
                let (header, _) = decode_frame(&frame).unwrap();
                if header.stream_id == stream.stream {
                    return header;
                }
            }
        })
        .await
        .expect("a frame in time");
        assert_eq!(frame.kind, FrameKind::SimFrame);
    }

    // One stop ends both apps.
    pc.call::<RunStop>(JobIdParams {
        job_id: job.id.clone(),
    })
    .await
    .unwrap();
    let (_, done) = listen(&mut notes, &job.id, |_, done| done.is_some()).await;
    assert_eq!(done.unwrap().status, JobStatus::Cancelled);
}

#[tokio::test]
async fn unknown_devices_and_android_duos_are_refused() {
    let (_mac, _pc_server, pc) = paired().await;
    let repo = app_repo();
    let unknown = pc
        .call::<RunStart>(RunStartParams {
            device: Some("pixel-fold".into()),
            ..run_params(repo.path())
        })
        .await
        .unwrap_err();
    assert!(unknown.to_string().contains("iphone-duo"), "{unknown}");
    let android = pc
        .call::<RunStart>(RunStartParams {
            device: Some("iphone-duo".into()),
            target: Some("android-emu".into()),
            ..run_params(repo.path())
        })
        .await
        .unwrap_err();
    assert!(android.to_string().contains("ios-sim"), "{android}");
}
