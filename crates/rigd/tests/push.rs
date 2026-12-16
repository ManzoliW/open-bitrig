//! Workspace notifications: a second client hears about agents and projects
//! the first one changes, and about agents that need the user.

mod common;

use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use common::{start, test_repo};
use rig_core::client::Client;
use rig_proto::methods::{
    AgentAttention, AgentChanged, AgentDiscard, AgentDiscardParams, AgentIdParams, AgentInfo,
    AgentInput, AgentInputParams, AgentKill, AgentList, AgentRemoved, AgentSeen, AgentSpawn,
    AgentSpawnParams, AgentStatus, NotificationMethod, ProjectChanged, ProjectChangedParams,
    ProjectClose, ProjectOpen, ProjectPathParams,
};
use rig_proto::rpc::Notification;
use tokio::sync::mpsc::UnboundedReceiver;

fn spawn_params(repo: &std::path::Path, cmd: &str, args: &[&str]) -> AgentSpawnParams {
    AgentSpawnParams {
        cmd: cmd.into(),
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        repo: repo.to_string_lossy().into_owned(),
        checkout: None,
        branch: None,
        base: None,
        cols: 80,
        rows: 24,
    }
}

/// A shell running `script`: `cmd /Q /C` on Windows, `sh -c` elsewhere.
fn shell(repo: &std::path::Path, windows: &str, unix: &str) -> AgentSpawnParams {
    if cfg!(windows) {
        spawn_params(repo, "cmd", &["/Q", "/C", windows])
    } else {
        spawn_params(repo, "sh", &["-c", unix])
    }
}

/// The params of the first `N` notification that `accept` takes, skipping
/// others; panics after `secs` seconds.
async fn next<N: NotificationMethod>(
    notes: &mut UnboundedReceiver<Notification>,
    secs: u64,
    mut accept: impl FnMut(&N::Params) -> bool,
) -> N::Params {
    let wait = async {
        while let Some(note) = notes.recv().await {
            if note.method != N::NAME {
                continue;
            }
            let params: N::Params = serde_json::from_value(note.params).unwrap();
            if accept(&params) {
                return params;
            }
        }
        panic!("connection closed while waiting for {}", N::NAME);
    };
    tokio::time::timeout(Duration::from_secs(secs), wait)
        .await
        .unwrap_or_else(|_| panic!("no matching {} in {secs} s", N::NAME))
}

async fn changed(
    notes: &mut UnboundedReceiver<Notification>,
    secs: u64,
    accept: impl Fn(&AgentInfo) -> bool,
) -> AgentInfo {
    next::<AgentChanged>(notes, secs, accept).await
}

/// Two clients, the second only listening.
async fn two_clients(server: &common::Server) -> (Client, Client, UnboundedReceiver<Notification>) {
    let first = Client::connect(&server.url, &server.token).await.unwrap();
    let second = Client::connect(&server.url, &server.token).await.unwrap();
    let notes = second.take_notifications().unwrap();
    // A call proves the second socket is authenticated and subscribed.
    second.call::<AgentList>(()).await.unwrap();
    (first, second, notes)
}

#[tokio::test]
async fn another_client_sees_agents_start_stop_and_go() {
    let server = start().await;
    let repo = test_repo();
    let (first, _second, mut notes) = two_clients(&server).await;

    let params = if cfg!(windows) {
        spawn_params(repo.path(), "ping", &["-n", "30", "127.0.0.1"])
    } else {
        spawn_params(repo.path(), "sleep", &["30"])
    };
    let agent = first.call::<AgentSpawn>(params).await.unwrap();
    let seen = changed(&mut notes, 5, |a| a.id == agent.id).await;
    assert_eq!(seen.status, AgentStatus::Running);
    assert_eq!(seen.branch, agent.branch);

    first
        .call::<AgentKill>(AgentIdParams {
            id: agent.id.clone(),
        })
        .await
        .unwrap();
    let killed = changed(&mut notes, 10, |a| {
        a.id == agent.id && a.status != AgentStatus::Running
    })
    .await;
    assert_eq!(killed.status, AgentStatus::Exited { code: None });
    // Whoever killed it knows: no attention.
    assert_eq!(killed.attention, AgentAttention::None);

    first
        .call::<AgentDiscard>(AgentDiscardParams {
            id: agent.id.clone(),
            kill: None,
        })
        .await
        .unwrap();
    let removed = next::<AgentRemoved>(&mut notes, 10, |_| true).await;
    assert_eq!(removed.id, agent.id);
}

#[tokio::test]
async fn another_client_sees_projects_open_and_close() {
    let server = start().await;
    let repo = test_repo();
    let (first, _second, mut notes) = two_clients(&server).await;
    let path = repo.path().to_string_lossy().into_owned();

    let project = first
        .call::<ProjectOpen>(ProjectPathParams { path: path.clone() })
        .await
        .unwrap();
    let ProjectChangedParams { projects } = next::<ProjectChanged>(&mut notes, 5, |_| true).await;
    assert_eq!(projects, vec![project]);

    first
        .call::<ProjectClose>(ProjectPathParams { path })
        .await
        .unwrap();
    let ProjectChangedParams { projects } = next::<ProjectChanged>(&mut notes, 5, |_| true).await;
    assert!(projects.is_empty());
}

#[tokio::test]
async fn a_bell_asks_for_attention_and_typing_answers_it() {
    let server = start().await;
    let repo = test_repo();
    let (first, _second, mut notes) = two_clients(&server).await;

    // Rings, waits for a line, then exits 0.
    let agent = first
        .call::<AgentSpawn>(shell(
            repo.path(),
            "echo ring\x07 & set /p LINE= & echo got",
            "printf 'ring\\a\\n'; read LINE; echo got",
        ))
        .await
        .unwrap();
    // Sooner than going quiet (5 s) would: the bell did it.
    let waiting = changed(&mut notes, 4, |a| {
        a.id == agent.id && a.attention == AgentAttention::Waiting
    })
    .await;
    assert_eq!(waiting.status, AgentStatus::Running);
    assert!(waiting.last_output_ms.is_some());

    first
        .call::<AgentInput>(AgentInputParams {
            id: agent.id.clone(),
            data: BASE64.encode("ok\r"),
        })
        .await
        .unwrap();
    let answered = changed(&mut notes, 5, |a| a.id == agent.id).await;
    assert_eq!(answered.attention, AgentAttention::None);

    // It ends well: done, until the user has seen it.
    let done = changed(&mut notes, 20, |a| {
        a.id == agent.id && a.status != AgentStatus::Running
    })
    .await;
    assert_eq!(done.status, AgentStatus::Exited { code: Some(0) });
    assert_eq!(done.attention, AgentAttention::Done);
    first
        .call::<AgentSeen>(AgentIdParams {
            id: agent.id.clone(),
        })
        .await
        .unwrap();
    let seen = changed(&mut notes, 5, |a| a.id == agent.id).await;
    assert_eq!(seen.attention, AgentAttention::None);
    let list = first.call::<AgentList>(()).await.unwrap();
    assert_eq!(list[0].attention, AgentAttention::None);
}

#[tokio::test]
async fn a_notification_sequence_carries_its_message() {
    let server = start().await;
    let repo = test_repo();
    let (first, _second, mut notes) = two_clients(&server).await;

    let agent = first
        .call::<AgentSpawn>(shell(
            repo.path(),
            "echo \x1b]9;Tests finished\x07 & set /p LINE=",
            "printf '\\033]9;Tests finished\\007'; read LINE",
        ))
        .await
        .unwrap();
    let waiting = changed(&mut notes, 20, |a| {
        a.id == agent.id && a.attention == AgentAttention::Waiting
    })
    .await;
    assert_eq!(waiting.attention_message.as_deref(), Some("Tests finished"));
    first
        .call::<AgentKill>(AgentIdParams { id: agent.id })
        .await
        .unwrap();
}

#[tokio::test]
async fn going_quiet_after_work_is_waiting_and_a_failure_is_failed() {
    let server = start().await;
    let repo = test_repo();
    let (first, _second, mut notes) = two_clients(&server).await;

    // Prints, then waits for a line without a bell; then fails.
    let agent = first
        .call::<AgentSpawn>(shell(
            repo.path(),
            "echo working & set /p LINE= & exit 3",
            "echo working; read LINE; exit 3",
        ))
        .await
        .unwrap();
    let waiting = changed(&mut notes, 30, |a| {
        a.id == agent.id && a.attention == AgentAttention::Waiting
    })
    .await;
    assert_eq!(waiting.attention_message, None);

    first
        .call::<AgentInput>(AgentInputParams {
            id: agent.id.clone(),
            data: BASE64.encode("x\r"),
        })
        .await
        .unwrap();
    let failed = changed(&mut notes, 20, |a| {
        a.id == agent.id && a.status != AgentStatus::Running
    })
    .await;
    assert_eq!(failed.status, AgentStatus::Exited { code: Some(3) });
    assert_eq!(failed.attention, AgentAttention::Failed);
}
