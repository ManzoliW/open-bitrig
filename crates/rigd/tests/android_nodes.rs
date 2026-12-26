//! Android on another machine: a PC rigd with no SDK uses the emulators of
//! a paired one, whose SDK is `Android::replay()`. It syncs, waits its turn
//! in the node's queue, runs, and shows and drives the screen, all as if
//! the emulator were here. See docs/decisions/026-android-on-other-machines.md.

mod common;

use std::path::Path;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use common::{Server, android_repo, job_until, node_config, pair, start_with};
use rig_android::Android;
use rig_core::client::Client;
use rig_proto::frame::{FrameKind, decode_frame};
use rig_proto::methods::{
    JobGet, JobIdParams, JobInfo, JobQueued, JobQueuedParams, JobStatus, LAUNCH_MARK, NodeParams,
    NotificationMethod, RunStart, RunStartParams, RunStop, SimAct, SimActParams, SimBoot, SimList,
    SimParams, SimScreenshot, SimSnapshot, SimStreamStart, SimStreamStop, SimWait, SimWaitParams,
    StreamParams, TARGET_ANDROID_DEVICE, TARGET_ANDROID_EMU, TARGET_IOS_SIM, UiAction, UiTarget,
};
use tokio::runtime::{Builder, Runtime};

const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

/// A rigd called `name` with this SDK, ready to pair.
async fn machine(name: &'static str, android: Option<Android>) -> Server {
    start_with(move |s| {
        s.with_name(name)
            .with_node_config(node_config())
            .with_xcode(None)
            .with_android(android)
    })
    .await
}

/// A PC without an SDK, paired with `box`, which has one.
async fn paired_with(android: Android) -> (Server, Server, Client) {
    let node = machine("box", Some(android)).await;
    let pc_server = machine("pc", None).await;
    let pc = pc_server.client().await;
    pair(&pc, &node).await;
    (node, pc_server, pc)
}

async fn paired() -> (Server, Server, Client) {
    paired_with(Android::replay()).await
}

fn run_params(repo: &Path) -> RunStartParams {
    RunStartParams {
        path: repo.join("android").to_string_lossy().into_owned(),
        ..RunStartParams::default()
    }
}

async fn run(pc: &Client, repo: &Path) -> JobInfo {
    pc.call::<RunStart>(run_params(repo)).await.unwrap()
}

async fn stop(pc: &Client, job: &JobInfo) {
    let job_id = job.id.clone();
    pc.call::<RunStop>(JobIdParams { job_id }).await.unwrap();
}

fn on(node: Option<&str>, simulator: Option<&str>) -> SimParams {
    SimParams {
        node: node.map(str::to_owned),
        simulator: simulator.map(str::to_owned),
    }
}

/// Makes the replayed Gradle go on until the job is cancelled.
fn hold(repo: &Path) {
    std::fs::write(repo.join("android").join("REPLAY_HOLD"), "").unwrap();
}

#[tokio::test]
async fn lists_boots_shows_and_streams_a_nodes_emulators() {
    let (_node, _pc_server, pc) = paired().await;
    let sims = pc.call::<SimList>(NodeParams::default()).await.unwrap();
    assert_eq!(sims.len(), 2, "{sims:?}");
    assert!(
        sims.iter()
            .all(|s| s.is_android() && !s.physical && s.node.as_deref() == Some("box")),
        "{sims:?}"
    );

    // Neither the machine nor the emulator has to be named.
    let shot = pc
        .call::<SimScreenshot>(SimParams::default())
        .await
        .unwrap();
    assert_eq!(shot.simulator, sims[0]);
    assert!(BASE64.decode(&shot.png).unwrap().starts_with(&PNG_MAGIC));

    let tablet = pc
        .call::<SimBoot>(on(None, Some("avd:Replay_Tablet")))
        .await
        .unwrap();
    assert_eq!(tablet.udid, "emulator-5556");
    assert_eq!(tablet.node.as_deref(), Some("box"));

    let mut frames = pc.take_frames().unwrap();
    let stream = pc
        .call::<SimStreamStart>(on(Some("box"), Some("Replay_Phone")))
        .await
        .unwrap();
    assert_eq!(stream.simulator, sims[0]);
    let frame = tokio::time::timeout(Duration::from_secs(10), frames.recv())
        .await
        .expect("a frame in time")
        .unwrap();
    let (header, payload) = decode_frame(&frame).unwrap();
    assert_eq!(header.kind, FrameKind::SimFrame);
    assert_eq!((header.stream_id, header.sequence), (stream.stream, 0));
    assert!(payload.starts_with(&PNG_MAGIC), "not a PNG");
    pc.call::<SimStreamStop>(StreamParams {
        stream: stream.stream,
    })
    .await
    .unwrap();
    while let Ok(Some(_)) = tokio::time::timeout(Duration::from_millis(300), frames.recv()).await {}
    let late = tokio::time::timeout(Duration::from_millis(2500), frames.recv()).await;
    assert!(late.is_err(), "a frame came after the stream stopped");
}

#[tokio::test]
async fn runs_on_a_nodes_emulator_and_drives_it_until_stopped() {
    let (_node, _pc_server, pc) = paired().await;
    let repo = android_repo();
    let job = run(&pc, repo.path()).await;
    assert_eq!(job.node, "box");
    let phone = job.simulator.clone().expect("a run names its device");
    assert_eq!(phone.udid, "emulator-5554");

    let ran = job_until(&pc, &job.id, |j| j.log.contains("HelloRig started")).await;
    let log = &ran.log;
    assert!(log.contains("rig: synced in"), "{log}");
    assert!(log.contains("running on Replay_Phone"), "{log}");
    assert!(log.contains("BUILD SUCCESSFUL"), "{log}");
    let mark = log.find(&format!("{LAUNCH_MARK}dev.rig.hellorig\n"));
    assert!(mark < log.find("HelloRig started"), "{log}");
    assert_eq!(ran.info.queued, None);

    // No device named: the run's.
    let seen = pc.call::<SimSnapshot>(SimParams::default()).await.unwrap();
    assert_eq!(seen.simulator, phone);
    let act = |target: UiTarget| SimActParams {
        node: None,
        simulator: None,
        action: UiAction::Tap { target },
    };
    // Refs of that snapshot are good on the node.
    let acted = pc.call::<SimAct>(act(UiTarget::by_ref("e2"))).await;
    assert_eq!(acted.unwrap().done, "tapped button \"Tapped 0 times\"");
    job_until(&pc, &job.id, |j| j.log.contains("tapped 1 times")).await;
    let wait = |text: &str| SimWaitParams {
        node: None,
        simulator: None,
        text: text.to_owned(),
        gone: false,
        timeout_ms: Some(600),
    };
    let seen = pc.call::<SimWait>(wait("Tapped 1 times")).await.unwrap();
    assert_eq!(seen.simulator, phone);
    let never = pc.call::<SimWait>(wait("Goodbye")).await.unwrap_err();
    assert!(never.to_string().contains("did not appear"), "{never}");

    stop(&pc, &job).await;
    let ended = job_until(&pc, &job.id, |j| j.info.status.is_finished()).await;
    assert_eq!(ended.info.status, JobStatus::Cancelled);
    assert!(
        ended.log.contains("rig: stopping dev.rig.hellorig"),
        "{}",
        ended.log
    );
}

#[tokio::test]
async fn a_failed_build_on_a_node_points_at_this_machines_files() {
    let (_node, _pc_server, pc) = paired().await;
    let repo = android_repo();
    std::fs::write(repo.path().join("android").join("REPLAY_FAIL"), "").unwrap();
    let job = run(&pc, repo.path()).await;
    let failed = job_until(&pc, &job.id, |j| j.info.status.is_finished()).await;
    assert_eq!(failed.info.status, JobStatus::Failed, "{}", failed.log);
    assert_eq!(failed.info.errors, 1);
    let [diagnostic] = failed.diagnostics.as_slice() else {
        panic!("{:?}", failed.diagnostics);
    };
    assert_eq!(
        diagnostic.file.as_deref(),
        Some("android/app/src/main/java/dev/rig/hellorig/MainActivity.kt")
    );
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
async fn builds_wait_their_turn_and_can_be_cancelled_there() {
    let (_node, _pc_server, pc) = paired().await;
    let mut notes = pc.take_notifications().unwrap();
    let (first_repo, second_repo, third_repo) = (android_repo(), android_repo(), android_repo());
    hold(first_repo.path());

    let first = run(&pc, first_repo.path()).await;
    job_until(&pc, &first.id, |j| j.log.contains("compileDebugKotlin")).await;
    let second = run(&pc, second_repo.path()).await;
    let waiting = job_until(&pc, &second.id, |j| j.info.queued == Some(1)).await;
    assert_eq!(waiting.info.status, JobStatus::Running);
    assert!(
        waiting
            .log
            .contains("rig: waiting for 1 build ahead on box\n"),
        "{}",
        waiting.log
    );
    let third = run(&pc, third_repo.path()).await;
    job_until(&pc, &third.id, |j| j.info.queued == Some(2)).await;

    // Cancelled while it waits: nothing was synced or built.
    stop(&pc, &second).await;
    let ended = job_until(&pc, &second.id, |j| j.info.status.is_finished()).await;
    assert_eq!(ended.info.status, JobStatus::Cancelled);
    assert_eq!(ended.info.queued, None);
    assert!(!ended.log.contains("syncing"), "{}", ended.log);
    // The one behind it moves up, and builds once the first is over.
    job_until(&pc, &third.id, |j| j.info.queued == Some(1)).await;
    stop(&pc, &first).await;
    let ran = job_until(&pc, &third.id, |j| j.log.contains("HelloRig started")).await;
    assert_eq!(ran.info.queued, None);

    // Clients heard of every move.
    let mut heard = Vec::new();
    while let Ok(note) = notes.try_recv() {
        if note.method == JobQueued::NAME {
            let p: JobQueuedParams = serde_json::from_value(note.params).unwrap();
            if p.job_id == third.id {
                heard.push(p.ahead);
            }
        }
    }
    assert_eq!(heard, [2, 1, 0]);
}

#[tokio::test]
async fn a_nodes_own_builds_wait_in_the_same_line() {
    let (node, _pc_server, pc) = paired().await;
    let own = node.client().await;
    let (here, there) = (android_repo(), android_repo());
    hold(there.path());
    let remote = run(&pc, there.path()).await;
    job_until(&pc, &remote.id, |j| j.log.contains("compileDebugKotlin")).await;
    let local = run(&own, here.path()).await;
    assert_eq!(local.node, "box");
    job_until(&own, &local.id, |j| j.info.queued == Some(1)).await;

    // An app that runs holds nobody up: only the build has the place.
    stop(&pc, &remote).await;
    job_until(&own, &local.id, |j| j.log.contains("HelloRig started")).await;
    let next = android_repo();
    let next = run(&pc, next.path()).await;
    job_until(&pc, &next.id, |j| j.log.contains("HelloRig started")).await;
}

/// A rigd in a runtime of its own; shutting that down ends it as a crash
/// would, links and all.
async fn process(name: &'static str, android: Option<Android>) -> (Runtime, Server) {
    let runtime = Builder::new_multi_thread().enable_all().build().unwrap();
    let server = runtime.spawn(machine(name, android)).await.unwrap();
    (runtime, server)
}

#[tokio::test]
async fn a_caller_that_goes_away_frees_the_node() {
    let node = machine("box", Some(Android::replay())).await;
    let own = node.client().await;
    let (process, pc_server) = process("pc", None).await;
    let pc = pc_server.client().await;
    pair(&pc, &node).await;
    let repo = android_repo();
    hold(repo.path());
    let job = run(&pc, repo.path()).await;
    job_until(&pc, &job.id, |j| j.log.contains("compileDebugKotlin")).await;
    let mine = android_repo();
    let local = run(&own, mine.path()).await;
    job_until(&own, &local.id, |j| j.info.queued == Some(1)).await;

    // Its build stops, and the next one runs.
    process.shutdown_background();
    job_until(&own, &local.id, |j| j.log.contains("HelloRig started")).await;
}

#[tokio::test]
async fn a_node_that_goes_away_fails_the_run() {
    let (process, node) = process("box", Some(Android::replay())).await;
    let pc_server = machine("pc", None).await;
    let pc = pc_server.client().await;
    pair(&pc, &node).await;
    let repo = android_repo();
    let job = run(&pc, repo.path()).await;
    job_until(&pc, &job.id, |j| j.log.contains("HelloRig started")).await;
    process.shutdown_background();
    let lost = job_until(&pc, &job.id, |j| j.info.status.is_finished()).await;
    assert_eq!(lost.info.status, JobStatus::Failed);
    assert!(lost.log.contains("lost the link to box"), "{}", lost.log);
}

#[tokio::test]
async fn several_machines_with_an_sdk_have_to_be_named() {
    let node = machine("box", Some(Android::replay())).await;
    let pc_server = machine("pc", Some(Android::replay())).await;
    let pc = pc_server.client().await;
    pair(&pc, &node).await;
    let repo = android_repo();
    let choices = "pc (this machine), box; name one";

    let error = pc.call::<RunStart>(run_params(repo.path())).await;
    let error = error.unwrap_err().to_string();
    assert!(error.contains(choices), "{error}");
    // Both have an emulator of that id, and one running.
    for simulator in [None, Some("emulator-5554")] {
        let error = pc.call::<SimScreenshot>(on(None, simulator)).await;
        let error = error.unwrap_err().to_string();
        assert!(error.contains(choices), "{error}");
    }
    let sims = pc.call::<SimList>(NodeParams::default()).await.unwrap();
    let nodes: Vec<_> = sims.iter().filter_map(|s| s.node.as_deref()).collect();
    assert_eq!(nodes, ["pc", "pc", "box", "box"]);

    for name in ["box", "pc"] {
        let shot = pc.call::<SimScreenshot>(on(Some(name), None)).await;
        assert_eq!(shot.unwrap().simulator.node.as_deref(), Some(name));
        let params = RunStartParams {
            node: Some(name.into()),
            ..run_params(repo.path())
        };
        let job = pc.call::<RunStart>(params).await.unwrap();
        assert_eq!(job.node, name);
        job_until(&pc, &job.id, |j| j.log.contains("HelloRig started")).await;
        // Its screen needs no name while it runs, not even its device's.
        let seen = pc
            .call::<SimSnapshot>(on(None, Some("emulator-5554")))
            .await
            .unwrap();
        assert_eq!(seen.simulator.node.as_deref(), Some(name));
    }
}

#[tokio::test]
async fn a_phone_on_a_node_is_used_only_when_asked_for() {
    let node = machine("box", Some(Android::replay_with_phones())).await;
    let pc_server = machine("pc", Some(Android::replay())).await;
    let pc = pc_server.client().await;
    pair(&pc, &node).await;
    let repo = android_repo();

    let on_box = |target: &str| RunStartParams {
        node: Some("box".into()),
        target: Some(target.into()),
        ..run_params(repo.path())
    };
    let job = pc.call::<RunStart>(on_box(TARGET_ANDROID_EMU)).await;
    assert!(!job.unwrap().simulator.unwrap().physical);

    // Asked for a phone: the machine that has one.
    let params = RunStartParams {
        target: Some(TARGET_ANDROID_DEVICE.into()),
        ..run_params(repo.path())
    };
    let job = pc.call::<RunStart>(params).await.unwrap();
    assert_eq!(job.node, "box");
    let phone = job.simulator.clone().unwrap();
    assert!(phone.physical);
    assert_eq!(phone.udid, "R58M123ABC");
    job_until(&pc, &job.id, |j| j.log.contains("HelloRig started")).await;
    // The run is on it, so its screen is what is meant.
    let seen = pc.call::<SimSnapshot>(SimParams::default()).await.unwrap();
    assert_eq!(seen.simulator, phone);
    stop(&pc, &job).await;
    job_until(&pc, &job.id, |j| j.info.status.is_finished()).await;
    let shot = pc.call::<SimScreenshot>(on(Some("box"), None)).await;
    assert!(!shot.unwrap().simulator.physical);

    let locked = pc.call::<SimScreenshot>(on(None, Some("ZY22LOCKED"))).await;
    let locked = locked.unwrap_err().to_string();
    assert!(locked.contains("Allow USB debugging?"), "{locked}");
}

#[tokio::test]
async fn machines_that_cannot_say_why() {
    let bare = machine("bare", None).await;
    let pc_server = machine("pc", None).await;
    let pc = pc_server.client().await;
    let repo = android_repo();
    let error = pc.call::<RunStart>(run_params(repo.path())).await;
    let error = error.unwrap_err().to_string();
    assert!(error.contains("no Android SDK"), "{error}");
    let plain = common::test_repo();
    let params = RunStartParams {
        path: plain.path().to_string_lossy().into_owned(),
        ..RunStartParams::default()
    };
    let error = pc.call::<RunStart>(params).await.unwrap_err().to_string();
    assert!(error.contains("nothing to run on"), "{error}");

    pair(&pc, &bare).await;
    for (target, says) in [
        (TARGET_ANDROID_EMU, "node bare has no Android SDK"),
        (TARGET_IOS_SIM, "node bare cannot build Apple apps"),
    ] {
        for node in [None, Some("bare".to_owned())] {
            let params = RunStartParams {
                node,
                target: Some(target.into()),
                ..run_params(repo.path())
            };
            let error = pc.call::<RunStart>(params).await.unwrap_err().to_string();
            assert!(error.contains(says), "{error}");
        }
    }
    let unknown = pc.call::<SimScreenshot>(on(Some("nobody"), None)).await;
    let unknown = unknown.unwrap_err().to_string();
    assert!(
        unknown.contains("no paired node called nobody"),
        "{unknown}"
    );
}

#[tokio::test]
async fn a_node_may_refuse_ui_control() {
    let node = start_with(|s| {
        s.with_name("box")
            .with_node_config(rig_core::config::NodeConfig {
                ui_control: false,
                ..node_config()
            })
            .with_xcode(None)
            .with_android(Some(Android::replay()))
    })
    .await;
    let pc_server = machine("pc", None).await;
    let pc = pc_server.client().await;
    pair(&pc, &node).await;
    let error = pc.call::<SimSnapshot>(SimParams::default()).await;
    let error = error.unwrap_err().to_string();
    assert!(error.contains("UI control is off"), "{error}");
    let jobs = pc.call::<JobGet>(JobIdParams { job_id: "1".into() }).await;
    assert!(jobs.is_err(), "looking starts no job");
}
