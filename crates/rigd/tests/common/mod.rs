//! A `rigd` on a random local port with its own temporary home folder.

#![allow(dead_code)]

use std::path::Path;
use std::sync::Arc;

use rig_core::auth::{self, TokenStore};
use rigd::ServerState;
use tokio::net::TcpListener;

pub struct Server {
    pub url: String,
    pub token: String,
    pub home: tempfile::TempDir,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

pub async fn start() -> Server {
    start_with(|state| state).await
}

/// Like [`start`], with a chance to adjust the server state first.
pub async fn start_with(adjust: impl FnOnce(ServerState) -> ServerState) -> Server {
    let home = tempfile::tempdir().unwrap();
    let tokens: TokenStore = auth::ensure_local_token(home.path()).unwrap();
    let token = auth::read_local_token(home.path()).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/rpc", listener.local_addr().unwrap());
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    // No Android SDK unless a test brings one: the tests must not depend on
    // the machine's own SDK and emulators.
    let state = Arc::new(adjust(
        ServerState::new(tokens, home.path().to_owned())
            .unwrap()
            .with_android(None),
    ));
    state.start().await.unwrap();
    tokio::spawn(rigd::serve(listener, state, async {
        let _ = stopped.await;
    }));
    Server {
        url,
        token,
        home,
        stop: Some(stop),
    }
}

/// Runs git in `dir`, panicking on failure; returns trimmed stdout.
pub fn git(dir: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=rig test",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// A git repository with one commit.
pub fn test_repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q"]);
    std::fs::write(dir.path().join("README.md"), "hello\n").unwrap();
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-q", "-m", "init"]);
    dir
}
