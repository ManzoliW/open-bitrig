//! M5 on any OS: a PC rigd builds on a paired node whose Xcode is a
//! replayed recording. The log streams back, and the planted error arrives
//! as a diagnostic at the right line, with this machine's path.

mod common;

use std::path::Path;
use std::time::Duration;

use common::{Server, git, start_with, test_repo};
use rig_apple::Xcode;
use rig_core::client::{Client, ClientError};
use rig_core::config::NodeConfig;
use rig_proto::methods::{
    AgentSpawn, AgentSpawnParams, BuildCancel, BuildOptions, BuildStart, BuildStartParams,
    Diagnostic, JobDiagnostic, JobDiagnosticParams, JobDone, JobDoneParams, JobGet, JobIdParams,
    JobInfo, JobList, JobLog, JobLogParams, JobStarted, JobStatus, NodeAdd, NodeAddParams,
    NodeLink, NodeList, NotificationMethod, PairStart, ProjectSchemes, ProjectSchemesParams,
    Severity, XcodeBuild, XcodeBuildParams,
};
use rig_proto::rpc::{Notification, code};
use tokio::sync::mpsc::UnboundedReceiver;

fn replay(line_delay: Duration) -> Option<Xcode> {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../rig-apple/fixtures/replay-app");
    Some(Xcode::replay(fixture, line_delay))
}

async fn mac(xcode: Option<Xcode>) -> Server {
    let config = NodeConfig {
        bind: "127.0.0.1".into(),
        port: 0,
        discovery: false,
        ..NodeConfig::default()
    };
    start_with(move |s| {
        s.with_name("mac")
            .with_node_config(config)
            .with_xcode(xcode)
    })
    .await
}

/// A PC paired with a fresh node; returns both servers and a PC client.
async fn paired(xcode: Option<Xcode>) -> (Server, Server, Client) {
    let mac_server = mac(xcode).await;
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

/// A repository with an Xcode project in `ios/`.
fn app_repo() -> tempfile::TempDir {
    let repo = test_repo();
    let ios = repo.path().join("ios");
    std::fs::create_dir_all(ios.join("App.xcodeproj")).unwrap();
    std::fs::write(ios.join("App.xcodeproj/project.pbxproj"), "// project\n").unwrap();
    std::fs::create_dir_all(ios.join("Sources/App")).unwrap();
    std::fs::write(ios.join("Sources/App/View.swift"), "struct View {}\n").unwrap();
    std::fs::write(ios.join("Sources/App/Model.swift"), "struct Model {}\n").unwrap();
    repo
}

/// What a job sent, up to `job.done`.
#[derive(Debug, Default)]
struct Heard {
    started: Vec<JobInfo>,
    log: String,
    diagnostics: Vec<Diagnostic>,
    done: Option<JobDoneParams>,
}

fn params<N: NotificationMethod>(note: &Notification) -> N::Params {
    serde_json::from_value(note.params.clone()).unwrap()
}

async fn follow(notes: &mut UnboundedReceiver<Notification>, id: &str) -> Heard {
    let mut heard = Heard::default();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while heard.done.is_none() {
        let note = tokio::time::timeout_at(deadline, notes.recv())
            .await
            .unwrap_or_else(|_| panic!("no job.done; heard {heard:?}"))
            .expect("connection open");
        match note.method.as_str() {
            JobStarted::NAME => heard.started.push(params::<JobStarted>(&note)),
            JobLog::NAME => {
                let p: JobLogParams = params::<JobLog>(&note);
                if p.job_id == id {
                    heard.log.push_str(&p.text);
                }
            }
            JobDiagnostic::NAME => {
                let p: JobDiagnosticParams = params::<JobDiagnostic>(&note);
                if p.job_id == id {
                    heard.diagnostics.push(p.diagnostic);
                }
            }
            JobDone::NAME => {
                let p: JobDoneParams = params::<JobDone>(&note);
                if p.job_id == id {
                    heard.done = Some(p);
                }
            }
            _ => {}
        }
    }
    heard
}

fn start_params(repo: &Path) -> BuildStartParams {
    BuildStartParams {
        path: repo.join("ios").to_string_lossy().into_owned(),
        node: None,
        build: BuildOptions::default(),
    }
}

#[tokio::test]
async fn build_streams_the_log_and_maps_the_planted_error() {
    let (_mac, _pc_server, pc) = paired(replay(Duration::ZERO)).await;
    let mut notes = pc.take_notifications().unwrap();
    let repo = app_repo();

    let schemes = pc
        .call::<ProjectSchemes>(ProjectSchemesParams {
            path: repo.path().join("ios").to_string_lossy().into_owned(),
            node: None,
        })
        .await
        .unwrap();
    assert_eq!(schemes.container, "App.xcodeproj");
    assert_eq!(schemes.schemes, ["App"]);

    let job = pc
        .call::<BuildStart>(start_params(repo.path()))
        .await
        .unwrap();
    assert_eq!(job.status, JobStatus::Running);
    assert_eq!(job.node, "mac");
    assert_eq!(job.title, "ios (Debug)");

    let heard = follow(&mut notes, &job.id).await;
    assert_eq!(heard.started.first().map(|j| &j.id), Some(&job.id));
    assert!(heard.log.contains("rig: synced"), "{}", heard.log);
    assert!(heard.log.contains("** BUILD FAILED **"), "{}", heard.log);

    let done = heard.done.unwrap();
    assert_eq!(done.status, JobStatus::Failed);
    assert_eq!((done.errors, done.warnings), (1, 1));

    let error = heard
        .diagnostics
        .iter()
        .find(|d| d.severity == Severity::Error)
        .unwrap();
    assert_eq!(error.file.as_deref(), Some("ios/Sources/App/View.swift"));
    assert_eq!((error.line, error.column), (Some(12), Some(5)));
    assert_eq!(error.message, "Cannot find 'titel' in scope");
    let local = Path::new(error.path.as_deref().expect("a local path"));
    assert!(local.is_file(), "{local:?} is this machine's file");
    assert!(
        local.ends_with(
            Path::new("ios")
                .join("Sources")
                .join("App")
                .join("View.swift")
        )
    );

    // A client that comes later sees the same.
    let detail = pc
        .call::<JobGet>(JobIdParams {
            job_id: job.id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(detail.info.status, JobStatus::Failed);
    assert_eq!(detail.diagnostics, heard.diagnostics);
    assert!(detail.log.contains("** BUILD FAILED **"));
    let listed = pc.call::<JobList>(()).await.unwrap();
    assert_eq!(listed[0].id, job.id);
}

#[tokio::test]
async fn cancel_stops_a_build() {
    let (_mac, _pc_server, pc) = paired(replay(Duration::from_millis(100))).await;
    let mut notes = pc.take_notifications().unwrap();
    let repo = app_repo();
    let job = pc
        .call::<BuildStart>(start_params(repo.path()))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    pc.call::<BuildCancel>(JobIdParams {
        job_id: job.id.clone(),
    })
    .await
    .unwrap();
    let heard = follow(&mut notes, &job.id).await;
    assert_eq!(heard.done.unwrap().status, JobStatus::Cancelled);
    assert!(!heard.log.contains("BUILD FAILED"), "{}", heard.log);
}

#[tokio::test]
async fn a_node_without_xcode_says_so() {
    let (_mac, _pc_server, pc) = paired(None).await;
    let repo = app_repo();
    let says = "not a Mac";
    match pc.call::<BuildStart>(start_params(repo.path())).await {
        // At once, before anything is synced.
        Err(error) => assert!(error.to_string().contains(says), "{error}"),
        // A Mac that names no targets may have an old rigd, so it is asked.
        Ok(job) => {
            assert_eq!(std::env::consts::OS, "macos");
            let job = common::job_until(&pc, &job.id, |j| j.info.status.is_finished()).await;
            assert_eq!(job.info.status, JobStatus::Failed);
            assert!(job.log.contains(says), "{}", job.log);
        }
    }
}

#[tokio::test]
async fn local_clients_cannot_call_node_methods() {
    let (_mac, _pc_server, pc) = paired(replay(Duration::ZERO)).await;
    let refused = pc
        .call::<XcodeBuild>(XcodeBuildParams {
            job_id: "1".into(),
            project: "x-00000000".into(),
            dir: String::new(),
            build: BuildOptions::default(),
        })
        .await;
    match refused {
        Err(ClientError::Rpc(e)) => assert_eq!(e.code, code::METHOD_NOT_FOUND),
        other => panic!("{other:?}"),
    }
}

/// An agent's fixes are only worth building in its worktree, which lives
/// under rigd's home, not under the repository.
#[tokio::test]
async fn a_folder_in_an_agent_worktree_builds_the_agents_checkout() {
    let (_mac, _pc_server, pc) = paired(replay(Duration::ZERO)).await;
    let mut notes = pc.take_notifications().unwrap();
    let repo = app_repo();
    git(repo.path(), &["add", "."]);
    git(repo.path(), &["commit", "-q", "-m", "app"]);
    let agent = pc
        .call::<AgentSpawn>(AgentSpawnParams {
            cmd: "git".into(),
            args: vec!["status".into()],
            repo: repo.path().to_string_lossy().into_owned(),
            checkout: None,
            branch: None,
            base: None,
            cols: 80,
            rows: 24,
        })
        .await
        .unwrap();
    let tree = Path::new(&agent.worktree);

    let job = pc.call::<BuildStart>(start_params(tree)).await.unwrap();
    assert_eq!(job.project, agent.worktree);

    let heard = follow(&mut notes, &job.id).await;
    assert!(heard.log.contains("rig: synced"), "{}", heard.log);
    assert_eq!(heard.done.unwrap().status, JobStatus::Failed);
    let error = heard
        .diagnostics
        .iter()
        .find(|d| d.severity == Severity::Error)
        .unwrap();
    assert_eq!(error.file.as_deref(), Some("ios/Sources/App/View.swift"));
    let local = Path::new(error.path.as_deref().expect("a local path"));
    assert!(
        local.starts_with(tree),
        "{local:?} is in the agent's worktree"
    );
    assert!(local.is_file(), "{local:?}");
}
