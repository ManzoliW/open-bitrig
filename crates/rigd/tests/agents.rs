//! M2 "Done" check: two agent sessions on two branches, each in its own
//! worktree, with output streamed over the socket.

mod common;

use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use common::{git, start, test_repo};
use rig_core::client::{Client, ClientError};
use rig_proto::methods::{
    AgentAttach, AgentDiff, AgentExit, AgentIdParams, AgentInfo, AgentInput, AgentInputParams,
    AgentKill, AgentList, AgentOutput, AgentOutputParams, AgentSpawn, AgentSpawnParams,
    AgentStatus, DiffStatus, NotificationMethod,
};
use rig_proto::rpc::{Notification, code};
use tokio::sync::mpsc::UnboundedReceiver;

fn spawn_params(repo: &std::path::Path, cmd: &str, args: &[&str]) -> AgentSpawnParams {
    AgentSpawnParams {
        cmd: cmd.into(),
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        repo: repo.to_string_lossy().into_owned(),
        branch: None,
        base: None,
        cols: 80,
        rows: 24,
    }
}

/// Collects a session's output until its `agent.exit`; returns (text, code).
async fn output_until_exit(
    notes: &mut UnboundedReceiver<Notification>,
    id: &str,
) -> (String, Option<i32>) {
    let mut text = String::new();
    let wait = async {
        while let Some(note) = notes.recv().await {
            if note.params["id"] != id {
                continue;
            }
            match note.method.as_str() {
                AgentOutput::NAME => {
                    let p: AgentOutputParams = serde_json::from_value(note.params).unwrap();
                    text.push_str(&String::from_utf8_lossy(&BASE64.decode(p.data).unwrap()));
                }
                AgentExit::NAME => {
                    return serde_json::from_value::<Option<i32>>(note.params["code"].clone())
                        .unwrap();
                }
                _ => {}
            }
        }
        panic!("connection closed before agent.exit");
    };
    let code = tokio::time::timeout(Duration::from_secs(20), wait)
        .await
        .expect("agent did not exit");
    (text, code)
}

/// Waits until `agent.list` shows the session as exited.
async fn wait_exited(client: &Client, id: &str) -> AgentInfo {
    for _ in 0..200 {
        let list = client.call::<AgentList>(()).await.unwrap();
        let info = list.into_iter().find(|a| a.id == id).unwrap();
        if matches!(info.status, AgentStatus::Exited { .. }) {
            return info;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("agent {id} did not exit");
}

#[tokio::test]
async fn two_agents_run_on_two_branches() {
    let server = start().await;
    let repo = test_repo();
    let client = Client::connect(&server.url, &server.token).await.unwrap();

    // Each agent prints the branch of the folder it runs in.
    let show_branch = ["branch", "--show-current"];
    let a = client
        .call::<AgentSpawn>(spawn_params(repo.path(), "git", &show_branch))
        .await
        .unwrap();
    let b = client
        .call::<AgentSpawn>(AgentSpawnParams {
            branch: Some("feature/b".into()),
            ..spawn_params(repo.path(), "git", &show_branch)
        })
        .await
        .unwrap();

    assert_eq!(a.branch, "rig/git-1");
    assert_eq!(b.branch, "feature/b");
    assert_ne!(a.worktree, b.worktree);
    assert!(
        a.worktree
            .starts_with(&*server.home.path().to_string_lossy())
    );

    for (agent, other) in [(&a, &b), (&b, &a)] {
        wait_exited(&client, &agent.id).await;
        // Attaching after the end still gives the full output.
        let attached = client
            .call::<AgentAttach>(AgentIdParams {
                id: agent.id.clone(),
            })
            .await
            .unwrap();
        let bytes = BASE64.decode(attached.scrollback).unwrap();
        let out = String::from_utf8_lossy(&bytes);
        // `contains`, not `==`: Windows terminals wrap output in escape codes.
        let (id, mine, theirs) = (&agent.id, &agent.branch, &other.branch);
        assert!(out.contains(mine), "agent {id} printed {out:?}");
        assert!(!out.contains(theirs), "agent {id} printed {out:?}");
        assert_eq!(attached.info.status, AgentStatus::Exited { code: Some(0) });
    }

    // The main checkout is untouched and git knows both worktrees.
    let worktrees = git(repo.path(), &["worktree", "list"]);
    assert!(worktrees.contains("[rig/git-1]"), "{worktrees}");
    assert!(worktrees.contains("[feature/b]"), "{worktrees}");

    let list = client.call::<AgentList>(()).await.unwrap();
    assert_eq!(list.len(), 2);
}

#[tokio::test]
async fn attached_client_streams_output_and_sends_input() {
    let server = start().await;
    let repo = test_repo();
    let client = Client::connect(&server.url, &server.token).await.unwrap();
    let mut notes = client.take_notifications().unwrap();

    let (cmd, args): (&str, &[&str]) = if cfg!(windows) {
        // /V:ON and !LINE!: %LINE% would be expanded before `set /p` runs.
        (
            "cmd",
            &["/V:ON", "/Q", "/C", "set /p LINE= & echo got:!LINE!"],
        )
    } else {
        ("sh", &["-c", "read LINE; echo got:$LINE"])
    };
    let agent = client
        .call::<AgentSpawn>(spawn_params(repo.path(), cmd, args))
        .await
        .unwrap();
    client
        .call::<AgentAttach>(AgentIdParams {
            id: agent.id.clone(),
        })
        .await
        .unwrap();
    client
        .call::<AgentInput>(AgentInputParams {
            id: agent.id.clone(),
            data: BASE64.encode("ping\r"),
        })
        .await
        .unwrap();

    let (out, code) = output_until_exit(&mut notes, &agent.id).await;
    assert!(out.contains("got:ping"), "{out:?}");
    assert_eq!(code, Some(0));
}

#[tokio::test]
async fn kill_stops_an_agent_and_bad_requests_fail_cleanly() {
    let server = start().await;
    let repo = test_repo();
    let client = Client::connect(&server.url, &server.token).await.unwrap();

    let (cmd, args): (&str, &[&str]) = if cfg!(windows) {
        ("ping", &["-n", "60", "127.0.0.1"])
    } else {
        ("sleep", &["60"])
    };
    let agent = client
        .call::<AgentSpawn>(spawn_params(repo.path(), cmd, args))
        .await
        .unwrap();
    assert_eq!(agent.status, AgentStatus::Running);
    client
        .call::<AgentKill>(AgentIdParams {
            id: agent.id.clone(),
        })
        .await
        .unwrap();
    let stopped = wait_exited(&client, &agent.id).await;
    // Killed reads the same on every OS: no exit code.
    assert_eq!(stopped.status, AgentStatus::Exited { code: None });

    let missing = client
        .call::<AgentKill>(AgentIdParams { id: "999".into() })
        .await;
    assert!(matches!(missing, Err(ClientError::Rpc(e)) if e.code == code::NOT_FOUND));

    let not_a_repo = tempfile::tempdir().unwrap();
    let failed = client
        .call::<AgentSpawn>(spawn_params(not_a_repo.path(), "git", &["status"]))
        .await;
    assert!(matches!(failed, Err(ClientError::Rpc(e)) if e.code == code::FAILED));

    let same_branch = client
        .call::<AgentSpawn>(AgentSpawnParams {
            branch: Some(agent.branch.clone()),
            ..spawn_params(repo.path(), "git", &["status"])
        })
        .await;
    assert!(matches!(same_branch, Err(ClientError::Rpc(e)) if e.code == code::FAILED));
}

#[tokio::test]
async fn diff_shows_what_an_agent_changed() {
    let server = start().await;
    let repo = test_repo();
    let client = Client::connect(&server.url, &server.token).await.unwrap();

    let agent = client
        .call::<AgentSpawn>(spawn_params(repo.path(), "git", &["status"]))
        .await
        .unwrap();
    assert!(agent.started_ms.is_some());
    wait_exited(&client, &agent.id).await;
    let id = AgentIdParams {
        id: agent.id.clone(),
    };

    let clean = client.call::<AgentDiff>(id.clone()).await.unwrap();
    assert!(clean.files.is_empty(), "{:?}", clean.files);
    assert_eq!(clean.base, git(repo.path(), &["rev-parse", "HEAD"]));

    // What an agent does: edit a file, commit, and leave a new file.
    let tree = std::path::Path::new(&agent.worktree);
    std::fs::write(tree.join("README.md"), "hello\nworld\n").unwrap();
    git(tree, &["commit", "-q", "-am", "agent work"]);
    std::fs::write(tree.join("notes.txt"), "one\ntwo\n").unwrap();

    let diff = client.call::<AgentDiff>(id).await.unwrap();
    let paths: Vec<_> = diff.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["README.md", "notes.txt"]);
    assert_eq!(diff.files[0].status, DiffStatus::Modified);
    assert_eq!(diff.files[0].additions, 1);
    assert_eq!(diff.files[1].status, DiffStatus::Added);
    assert_eq!(diff.files[1].additions, 2);
    assert!(diff.patch.contains("+world"), "{}", diff.patch);
    assert!(diff.patch.contains("+two"), "{}", diff.patch);
    assert!(!diff.truncated);

    let missing = client
        .call::<AgentDiff>(AgentIdParams { id: "999".into() })
        .await;
    assert!(matches!(missing, Err(ClientError::Rpc(e)) if e.code == code::NOT_FOUND));
}
