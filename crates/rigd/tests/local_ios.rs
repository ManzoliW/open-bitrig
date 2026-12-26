//! A Mac with Xcode builds and runs its own iOS projects: one rigd, no node
//! paired, with a replayed Xcode. The project is built where it is.

mod common;

use std::path::Path;
use std::time::Duration;

use common::{Server, job_until, node_config, start_with, test_repo};
use rig_apple::Xcode;
use rig_core::client::Client;
use rig_proto::frame::{FrameKind, decode_frame};
use rig_proto::methods::{
    BuildCancel, BuildOptions, BuildStart, BuildStartParams, JobIdParams, JobStatus,
    NodeInfoMethod, NodeParams, ProjectSchemes, ProjectSchemesParams, RunStart, RunStartParams,
    RunStop, SimAct, SimActParams, SimBoot, SimList, SimParams, SimScreenshot, SimSnapshot,
    SimStreamStart, TARGET_IOS_SIM, UiAction, UiTarget,
};

async fn mac(fixture: &str, line_delay: u64) -> (Server, Client) {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../rig-apple/fixtures")
        .join(fixture);
    let xcode = Xcode::replay(fixture, Duration::from_millis(line_delay));
    let server = start_with(move |s| {
        s.with_name("mac")
            .with_node_config(node_config())
            .with_xcode(Some(xcode))
    })
    .await;
    let client = server.client().await;
    (server, client)
}

fn add_project(dir: &Path) {
    std::fs::create_dir_all(dir.join("App.xcodeproj")).unwrap();
    std::fs::write(dir.join("App.xcodeproj/project.pbxproj"), "// project\n").unwrap();
}

fn app_repo() -> tempfile::TempDir {
    let repo = test_repo();
    add_project(&repo.path().join("ios"));
    repo
}

fn build_params(dir: &Path) -> BuildStartParams {
    BuildStartParams {
        path: dir.to_string_lossy().into_owned(),
        node: None,
        build: BuildOptions::default(),
    }
}

fn run_params(dir: &Path) -> RunStartParams {
    RunStartParams {
        path: dir.to_string_lossy().into_owned(),
        ..RunStartParams::default()
    }
}

#[tokio::test]
async fn shows_its_own_simulators() {
    let (_server, mac) = mac("replay-run", 0).await;
    let info = mac.call::<NodeInfoMethod>(()).await.unwrap();
    assert_eq!(info.targets, [TARGET_IOS_SIM]);
    let sims = mac.call::<SimList>(NodeParams::default()).await.unwrap();
    assert_eq!(sims.len(), 4, "{sims:?}");
    assert!(sims.iter().all(|s| s.node.as_deref() == Some("mac")));
    let booted = mac.call::<SimBoot>(SimParams::default()).await.unwrap();
    assert_eq!(booted.name, "iPhone 17 Pro");

    let on = SimParams {
        node: Some("mac".into()),
        simulator: Some("iPhone 17".into()),
    };
    let shot = mac.call::<SimScreenshot>(on.clone()).await.unwrap();
    assert_eq!(shot.simulator.name, "iPhone 17");
    let mut frames = mac.take_frames().unwrap();
    let stream = mac.call::<SimStreamStart>(on).await.unwrap();
    let frame = tokio::time::timeout(Duration::from_secs(10), frames.recv())
        .await
        .expect("a frame in time")
        .unwrap();
    let (header, _) = decode_frame(&frame).unwrap();
    assert_eq!(header.kind, FrameKind::SimFrame);
    assert_eq!(header.stream_id, stream.stream);
}

#[tokio::test]
async fn runs_a_local_project_until_stopped() {
    let (server, mac) = mac("replay-run", 5).await;
    let repo = app_repo();
    let job = mac
        .call::<RunStart>(run_params(&repo.path().join("ios")))
        .await
        .unwrap();
    assert_eq!(job.node, "mac");
    let ran = job_until(&mac, &job.id, |j| j.log.contains("App started")).await;
    assert!(ran.log.contains("** BUILD SUCCEEDED **"), "{}", ran.log);
    assert!(ran.log.contains("running on iPhone 17 Pro"), "{}", ran.log);
    assert!(!ran.log.contains("syncing"), "{}", ran.log);

    let seen = mac.call::<SimSnapshot>(SimParams::default()).await.unwrap();
    assert_eq!(Some(&seen.simulator), job.simulator.as_ref());
    let acted = mac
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

    mac.call::<RunStop>(JobIdParams {
        job_id: job.id.clone(),
    })
    .await
    .unwrap();
    let ended = job_until(&mac, &job.id, |j| j.info.status.is_finished()).await;
    assert_eq!(ended.info.status, JobStatus::Cancelled);
    // Derived data goes to rig's home, nothing into the project.
    assert!(server.home.path().join("builds").is_dir());
    assert_eq!(common::git(repo.path(), &["status", "--short"]), "?? ios/");
    let left: Vec<_> = std::fs::read_dir(repo.path().join("ios"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(left, ["App.xcodeproj"]);
}

#[tokio::test]
async fn an_emulated_duo_runs_locally_too() {
    let (_server, mac) = mac("replay-run", 0).await;
    let repo = app_repo();
    let job = mac
        .call::<RunStart>(RunStartParams {
            device: Some("iphone-duo".into()),
            ..run_params(&repo.path().join("ios"))
        })
        .await
        .unwrap();
    let duo = job.duo.expect("both simulators");
    assert_eq!(duo.inner.node.as_deref(), Some("mac"));
    job_until(&mac, &job.id, |j| {
        j.log.contains("[cover] App started") && j.log.contains("[inner] App started")
    })
    .await;
}

#[tokio::test]
async fn builds_locally_with_errors_at_their_files() {
    let (_server, mac) = mac("replay-app", 0).await;
    let repo = app_repo();
    let dir = repo.path().join("ios");
    let schemes = mac
        .call::<ProjectSchemes>(ProjectSchemesParams {
            path: dir.to_string_lossy().into_owned(),
            node: None,
        })
        .await
        .unwrap();
    assert!(!schemes.schemes.is_empty());

    let job = mac.call::<BuildStart>(build_params(&dir)).await.unwrap();
    let failed = job_until(&mac, &job.id, |j| j.info.status.is_finished()).await;
    assert_eq!(failed.info.status, JobStatus::Failed, "{}", failed.log);
    let diagnostic = failed.diagnostics.first().expect("the planted error");
    let file = diagnostic.file.as_deref().expect("its file");
    let expected = file
        .split('/')
        .fold(repo.path().to_owned(), |p, part| p.join(part));
    assert_eq!(
        diagnostic.path.as_deref(),
        Some(&*expected.to_string_lossy())
    );

    // Outside any repository as well: nothing has to be synced.
    let plain = tempfile::tempdir().unwrap();
    add_project(plain.path());
    let job = mac.call::<BuildStart>(build_params(plain.path())).await;
    let job = job.unwrap();
    let failed = job_until(&mac, &job.id, |j| j.info.status.is_finished()).await;
    assert_eq!(failed.info.errors, 1, "{}", failed.log);
}

#[tokio::test]
async fn local_builds_take_turns() {
    // Slow enough to be there while the second one waits.
    let (_server, mac) = mac("replay-app", 2000).await;
    let (first, second) = (app_repo(), app_repo());
    let first = mac.call::<BuildStart>(build_params(&first.path().join("ios")));
    let first = first.await.unwrap();
    // `first` is in line as soon as its log says anything.
    job_until(&mac, &first.id, |j| !j.log.is_empty()).await;
    let second = mac.call::<BuildStart>(build_params(&second.path().join("ios")));
    let second = second.await.unwrap();
    job_until(&mac, &second.id, |j| j.info.queued == Some(1)).await;
    mac.call::<BuildCancel>(JobIdParams { job_id: first.id })
        .await
        .unwrap();
    let ready = job_until(&mac, &second.id, |j| j.info.queued.is_none()).await;
    assert!(ready.log.contains("ahead on mac"), "{}", ready.log);
    mac.call::<BuildCancel>(JobIdParams {
        job_id: second.id.clone(),
    })
    .await
    .unwrap();
    let ended = job_until(&mac, &second.id, |j| j.info.status.is_finished()).await;
    assert_eq!(ended.info.status, JobStatus::Cancelled);
}
