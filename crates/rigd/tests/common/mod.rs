//! A `rigd` on a random local port with its own temporary home folder.

#![allow(dead_code)]

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use rig_core::auth::{self, TokenStore};
use rig_core::client::Client;
use rig_core::config::NodeConfig;
use rig_core::tls::Pin;
use rig_proto::methods::{
    JobDetail, JobGet, JobIdParams, NodeAdd, NodeAddParams, NodeLink, NodeList, PairStart,
};
use rigd::ServerState;
use tokio::net::TcpListener;

pub struct Server {
    /// Where a hub serves people.
    pub people: Option<String>,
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
            .with_android(None)
            .with_local_addr(listener.local_addr().unwrap()),
    ));
    state.start().await.unwrap();
    let people = state.people_url();
    tokio::spawn(rigd::serve(listener, state, async {
        let _ = stopped.await;
    }));
    Server {
        url,
        token,
        people,
        home,
        stop: Some(stop),
    }
}

/// A node's config for tests: loopback, any port, no announcements.
pub fn node_config() -> NodeConfig {
    NodeConfig {
        bind: "127.0.0.1".into(),
        port: 0,
        discovery: false,
        ..NodeConfig::default()
    }
}

impl Server {
    pub async fn client(&self) -> Client {
        Client::connect(&self.url, &self.token).await.unwrap()
    }
}

/// A connection to the one node `pc` is paired with, as `pc`'s rigd makes
/// it, for calls that rigd would not make.
pub async fn as_peer(pc: &Server) -> Client {
    let nodes = std::fs::read_to_string(pc.home.path().join("nodes.toml")).unwrap();
    let nodes: toml::Table = toml::from_str(&nodes).unwrap();
    let node = &nodes["node"][0];
    let text = |key: &str| node[key].as_str().unwrap().to_owned();
    let port = node["port"].as_integer().unwrap().try_into().unwrap();
    let pin = Arc::new(Pin::Exact(text("fingerprint")));
    let mut client = Client::connect_node("127.0.0.1", port, pin).await.unwrap();
    client.authenticate(&text("token")).await.unwrap();
    client
}

/// Pairs `pc` with the rigd `node` and waits for the link.
pub async fn pair(pc: &Client, node: &Server) {
    let code = node.client().await.call::<PairStart>(()).await.unwrap();
    let before = pc.call::<NodeList>(()).await.unwrap().paired.len();
    pc.call::<NodeAdd>(NodeAddParams {
        host: "127.0.0.1".into(),
        code: code.code.clone(),
        port: Some(code.port),
    })
    .await
    .unwrap();
    for _ in 0..100 {
        let paired = pc.call::<NodeList>(()).await.unwrap().paired;
        if paired.len() > before
            && paired
                .iter()
                .all(|n| matches!(n.link, NodeLink::Connected { .. }))
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the node link did not come up");
}

/// A repository with a Gradle project in `android/`.
pub fn android_repo() -> tempfile::TempDir {
    let repo = test_repo();
    let app = repo.path().join("android");
    std::fs::create_dir_all(app.join("app")).unwrap();
    std::fs::write(app.join("gradlew"), "#!/bin/sh\n").unwrap();
    std::fs::write(app.join("gradlew.bat"), "@echo off\r\n").unwrap();
    std::fs::write(app.join("settings.gradle.kts"), "include(\":app\")\n").unwrap();
    repo
}

/// Asks for job `id` until `is` it; the log and state when it was.
pub async fn job_until(pc: &Client, id: &str, is: impl Fn(&JobDetail) -> bool) -> JobDetail {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let job_id = id.to_owned();
        let job = pc.call::<JobGet>(JobIdParams { job_id }).await.unwrap();
        if is(&job) {
            return job;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {:?}; it logged:\n{}",
            job.info,
            job.log
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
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

/// Fails unless `path` is `inside` (with `/`) of `root`. The file need not
/// exist, and Windows may spell the temp folder in its short form.
pub fn assert_path_in(path: Option<&str>, root: &Path, inside: &str) {
    let path = Path::new(path.expect("a path"));
    assert!(path.ends_with(inside), "{}", path.display());
    let folder = path.ancestors().nth(inside.split('/').count()).unwrap();
    assert_eq!(
        dunce::canonicalize(folder).unwrap(),
        dunce::canonicalize(root).unwrap()
    );
}
