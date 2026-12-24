//! Real RPC coverage for chat worktree selection. No Codex process is started.

mod common;

use common::{git, start};
use rig_core::client::{Client, ClientError};
use rig_proto::methods::{
    CodexWorktreeCreate, CodexWorktreeParams, ProjectOpen, ProjectPathParams,
};
use rig_proto::rpc::code;
use std::path::Path;

fn string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

#[tokio::test]
async fn chat_worktree_rpc_uses_selected_checkout_and_rejects_other_repositories() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    let linked = temp.path().join("linked");
    let other = temp.path().join("other");
    let no_hooks = temp.path().join("no-hooks");
    std::fs::create_dir(&repo).unwrap();
    std::fs::create_dir(&other).unwrap();
    std::fs::create_dir(&no_hooks).unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["config", "commit.gpgsign", "false"]);
    // Git for Windows checks files out with CRLF by default; the test
    // compares file contents byte for byte.
    git(&repo, &["config", "core.autocrlf", "false"]);
    git(
        &repo,
        &["config", "core.hooksPath", no_hooks.to_str().unwrap()],
    );
    std::fs::write(repo.join("file"), "main committed\n").unwrap();
    git(&repo, &["add", "file"]);
    git(&repo, &["commit", "-qm", "main"]);
    let main_head = git(&repo, &["rev-parse", "HEAD"]);
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-qb",
            "feature",
            linked.to_str().unwrap(),
        ],
    );
    std::fs::write(linked.join("file"), "feature committed\n").unwrap();
    git(&linked, &["commit", "-qam", "feature"]);
    let linked_head = git(&linked, &["rev-parse", "HEAD"]);
    assert_ne!(main_head, linked_head);
    std::fs::write(linked.join("file"), "feature uncommitted\n").unwrap();
    std::fs::write(linked.join("untracked"), "untracked\n").unwrap();
    std::fs::create_dir(linked.join("subfolder")).unwrap();
    git(&other, &["init", "-q"]);

    let server = start().await;
    let client = Client::connect(&server.url, &server.token).await.unwrap();
    let project = client
        .call::<ProjectOpen>(ProjectPathParams {
            path: string(&linked.join("subfolder")),
        })
        .await
        .unwrap();
    let main_path = dunce::canonicalize(&repo).unwrap();
    let linked_path = dunce::canonicalize(&linked).unwrap();
    assert_eq!(project.path, string(&main_path));
    assert_eq!(project.selected_checkout.as_deref(), linked_path.to_str());

    // The terminal-based Claude Code flow shares the project's selected base.
    // A shell fixture proves the real spawn route without running a provider.
    #[cfg(unix)]
    {
        use rig_proto::methods::{AgentSpawn, AgentSpawnParams};

        // Another tab may change the project's current checkout. This tab's
        // explicitly captured checkout must still determine its base.
        client
            .call::<ProjectOpen>(ProjectPathParams {
                path: string(&repo),
            })
            .await
            .unwrap();
        let terminal = client
            .call::<AgentSpawn>(AgentSpawnParams {
                cmd: "sh".into(),
                args: vec!["-c".into(), "exit 0".into()],
                repo: project.path.clone(),
                checkout: Some(string(&linked_path)),
                branch: None,
                base: None,
                cols: 80,
                rows: 24,
            })
            .await
            .unwrap();
        assert_eq!(
            git(Path::new(&terminal.worktree), &["rev-parse", "HEAD"]),
            linked_head
        );
        assert_eq!(
            std::fs::read_to_string(Path::new(&terminal.worktree).join("file")).unwrap(),
            "feature committed\n"
        );
        assert!(!Path::new(&terminal.worktree).join("untracked").exists());

        // A requested branch must not silently reuse an existing branch at a
        // different commit when the caller supplied a checkout.
        git(&repo, &["branch", "existing-branch", &main_head]);
        let collision = client
            .call::<AgentSpawn>(AgentSpawnParams {
                cmd: "sh".into(),
                args: vec!["-c".into(), "exit 0".into()],
                repo: project.path.clone(),
                checkout: Some(string(&linked_path)),
                branch: Some("existing-branch".into()),
                base: None,
                cols: 80,
                rows: 24,
            })
            .await;
        assert!(matches!(collision, Err(ClientError::Rpc(e)) if e.code == code::FAILED));
        assert_eq!(git(&repo, &["rev-parse", "existing-branch"]), main_head);
        assert!(
            !git(&repo, &["worktree", "list", "--porcelain"])
                .contains("refs/heads/existing-branch")
        );

        let bad = client
            .call::<AgentSpawn>(AgentSpawnParams {
                cmd: "sh".into(),
                args: vec!["-c".into(), "exit 0".into()],
                repo: project.path.clone(),
                checkout: Some(string(&other)),
                branch: None,
                base: None,
                cols: 80,
                rows: 24,
            })
            .await;
        assert!(matches!(bad, Err(ClientError::Rpc(e)) if e.code == code::INVALID_PARAMS));
        client
            .call::<ProjectOpen>(ProjectPathParams {
                path: string(&linked),
            })
            .await
            .unwrap();
    }

    // Omitted checkout uses the stored selection, not the main checkout.
    let created = client
        .call::<CodexWorktreeCreate>(CodexWorktreeParams {
            repo: project.path.clone(),
            checkout: None,
        })
        .await
        .unwrap();
    let worktree = Path::new(&created.path);
    assert_eq!(created.source_checkout, string(&linked_path));
    assert_eq!(created.base_commit, linked_head);
    assert_eq!(git(worktree, &["rev-parse", "HEAD"]), linked_head);
    assert_eq!(
        std::fs::read_to_string(worktree.join("file")).unwrap(),
        "feature committed\n"
    );
    assert!(!worktree.join("untracked").exists());
    assert_eq!(
        std::fs::read_to_string(linked.join("file")).unwrap(),
        "feature uncommitted\n"
    );

    // A caller can explicitly select a subfolder in that same checkout.
    let explicit = client
        .call::<CodexWorktreeCreate>(CodexWorktreeParams {
            repo: project.path.clone(),
            checkout: Some(string(&linked.join("subfolder"))),
        })
        .await
        .unwrap();
    assert_eq!(explicit.source_checkout, string(&linked_path));
    assert_eq!(explicit.base_commit, linked_head);
    assert_eq!(
        git(Path::new(&explicit.path), &["rev-parse", "HEAD"]),
        linked_head
    );

    // An open project cannot be used to authorize an unrelated checkout.
    let wrong_checkout = client
        .call::<CodexWorktreeCreate>(CodexWorktreeParams {
            repo: project.path.clone(),
            checkout: Some(string(&other)),
        })
        .await;
    assert!(matches!(wrong_checkout, Err(ClientError::Rpc(e)) if e.code == code::INVALID_PARAMS));
    // Nor can a caller create a worktree for a repository it has not opened.
    let wrong_repo = client
        .call::<CodexWorktreeCreate>(CodexWorktreeParams {
            repo: string(&other),
            checkout: None,
        })
        .await;
    assert!(matches!(wrong_repo, Err(ClientError::Rpc(e)) if e.code == code::INVALID_PARAMS));
}

#[tokio::test]
async fn browsing_and_diff_use_only_the_registered_chat_worktree() {
    use rig_proto::methods::{
        WorktreeDiff, WorktreeDiffParams, WorktreeFiles, WorktreeFilesParams, WorktreeList,
        WorktreeRead, WorktreeSearch, WorktreeSearchParams,
    };
    let repo = tempfile::tempdir().unwrap();
    git(repo.path(), &["init", "-q"]);
    git(repo.path(), &["config", "commit.gpgsign", "false"]);
    git(repo.path(), &["config", "core.autocrlf", "false"]);
    std::fs::write(repo.path().join("README.md"), "hello\n").unwrap();
    git(repo.path(), &["add", "README.md"]);
    git(repo.path(), &["commit", "-qm", "initial"]);
    let server = start().await;
    let creator = Client::connect(&server.url, &server.token).await.unwrap();
    let project = creator
        .call::<ProjectOpen>(ProjectPathParams {
            path: string(repo.path()),
        })
        .await
        .unwrap();
    let a = creator
        .call::<CodexWorktreeCreate>(CodexWorktreeParams {
            repo: project.path.clone(),
            checkout: None,
        })
        .await
        .unwrap();
    let b = creator
        .call::<CodexWorktreeCreate>(CodexWorktreeParams {
            repo: project.path.clone(),
            checkout: None,
        })
        .await
        .unwrap();
    std::fs::write(Path::new(&a.path).join("README.md"), "only alpha\n").unwrap();
    std::fs::write(Path::new(&b.path).join("README.md"), "only beta\n").unwrap();
    std::fs::write(Path::new(&a.path).join("alpha.txt"), "alpha file").unwrap();
    std::fs::write(Path::new(&b.path).join("beta.txt"), "beta file").unwrap();
    // The workspace uses a different authenticated connection from Codex.
    let client = Client::connect(&server.url, &server.token).await.unwrap();
    for (tree, expected, absent) in [(&a.path, "alpha", "beta"), (&b.path, "beta", "alpha")] {
        let params = WorktreeFilesParams {
            repo: project.path.clone(),
            worktree: tree.clone(),
            path: String::new(),
            agent_id: None,
        };
        let entries = client
            .call::<WorktreeList>(params.clone())
            .await
            .unwrap()
            .entries;
        assert!(entries.iter().any(|e| e.name == format!("{expected}.txt")));
        assert!(!entries.iter().any(|e| e.name == format!("{absent}.txt")));
        assert!(!entries.iter().any(|e| e.name == ".git"));
        let read = client
            .call::<WorktreeRead>(WorktreeFilesParams {
                path: "README.md".into(),
                ..params.clone()
            })
            .await
            .unwrap();
        assert_eq!(read.content, format!("only {expected}\n"));
        let diff = client
            .call::<WorktreeDiff>(WorktreeDiffParams {
                repo: project.path.clone(),
                worktree: tree.clone(),
            })
            .await
            .unwrap();
        assert!(diff.patch.contains(&format!("only {expected}")));
        assert!(!diff.patch.contains(&format!("only {absent}")));
        assert!(
            client
                .call::<WorktreeRead>(WorktreeFilesParams {
                    path: "../README.md".into(),
                    ..params
                })
                .await
                .is_err()
        );
    }
    // Before a chat has a worktree: the project's own folder, or another
    // checkout of it, but nothing else.
    let linked = tempfile::tempdir().unwrap();
    let linked = linked.path().join("linked");
    git(
        repo.path(),
        &["worktree", "add", "-q", "--detach", &string(&linked)],
    );
    for (folder, allowed) in [
        (string(repo.path()), true),
        (string(&linked), true),
        (string(server.home.path()), false),
    ] {
        let params = WorktreeFilesParams {
            repo: project.path.clone(),
            worktree: folder.clone(),
            path: String::new(),
            agent_id: None,
        };
        let list = client.call::<WorktreeList>(params.clone()).await;
        assert_eq!(list.is_ok(), allowed, "{folder}");
        let files = client.call::<WorktreeFiles>(params).await;
        assert_eq!(files.is_ok(), allowed, "{folder}");
        let found = client
            .call::<WorktreeSearch>(WorktreeSearchParams {
                repo: project.path.clone(),
                worktree: folder.clone(),
                query: "HELLO".into(),
                ..WorktreeSearchParams::default()
            })
            .await;
        assert_eq!(found.is_ok(), allowed, "{folder}");
        if let Ok(found) = found {
            assert_eq!(found.files.len(), 1);
            assert_eq!(found.files[0].path, "README.md");
            assert_eq!(found.files[0].lines[0].ranges, [(0, 5)]);
        }
    }
}

/// A connection answers one request after the other, but not while it
/// searches; and only the newest search goes on.
#[tokio::test]
async fn a_search_holds_nothing_up() {
    use rig_proto::methods::{NodeInfoMethod, WorktreeSearch, WorktreeSearchParams};
    use std::time::Instant;
    let repo = tempfile::tempdir().unwrap();
    git(repo.path(), &["init", "-q"]);
    // Slow to search: a pattern that tries again at each letter.
    let line = format!("{}\n", "a".repeat(20_000));
    for i in 0..40 {
        std::fs::write(repo.path().join(format!("{i}.txt")), line.repeat(40)).unwrap();
    }
    let server = start().await;
    let client = Client::connect(&server.url, &server.token).await.unwrap();
    let project = client
        .call::<ProjectOpen>(ProjectPathParams {
            path: string(repo.path()),
        })
        .await
        .unwrap();
    let search = |query: &str| WorktreeSearchParams {
        repo: project.path.clone(),
        worktree: project.path.clone(),
        query: query.into(),
        regex: true,
        ..WorktreeSearchParams::default()
    };
    let begun = Instant::now();
    let slow = async {
        let found = client.call::<WorktreeSearch>(search("a{200}[^a]b")).await;
        (found.unwrap(), begun.elapsed())
    };
    let others = async {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        client.call::<NodeInfoMethod>(()).await.unwrap();
        let answered = begun.elapsed();
        client.call::<WorktreeSearch>(search("^b")).await.unwrap();
        answered
    };
    let ((ended, took), answered) = tokio::join!(slow, others);
    assert!(answered < took, "{answered:?} {took:?}");
    assert!(ended.truncated);
}
