//! M3 server side: the web UI at `/`, the loopback host check and the
//! project list.

mod common;

use common::{start, start_with, test_repo};
use rig_core::client::{Client, ClientError};
use rig_proto::methods::{AgentSpawn, AgentSpawnParams, ProjectClose, ProjectList, ProjectOpen};
use rig_proto::methods::{Method, ProjectPathParams};
use rig_proto::rpc::code;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Sends one HTTP/1.1 GET and returns the status code, headers and body.
async fn get(url: &str, path: &str, host: Option<&str>) -> (u16, String, String) {
    let addr = url
        .trim_start_matches("ws://")
        .trim_end_matches(rig_proto::RPC_PATH);
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let host = host.unwrap_or(addr);
    let request = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = Vec::new();
    stream.read_to_end(&mut response).await.unwrap();
    let response = String::from_utf8_lossy(&response).into_owned();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, head.to_ascii_lowercase(), body.to_owned())
}

fn ui_folder() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("index.html"), "<p>rig ui</p>").unwrap();
    std::fs::create_dir(dir.path().join("assets")).unwrap();
    std::fs::write(dir.path().join("assets").join("app-1.js"), "go()").unwrap();
    dir
}

#[tokio::test]
async fn serves_the_ui_with_client_routes() {
    let ui = ui_folder();
    let dir = ui.path().to_owned();
    let server = start_with(|state| state.with_ui_dir(Some(dir))).await;

    let (status, head, body) = get(&server.url, "/", None).await;
    assert_eq!((status, body.as_str()), (200, "<p>rig ui</p>"));
    assert!(head.contains("content-type: text/html"), "{head}");
    assert!(head.contains("content-security-policy:"), "{head}");

    let (status, head, body) = get(&server.url, "/assets/app-1.js", None).await;
    assert_eq!((status, body.as_str()), (200, "go()"));
    assert!(head.contains("text/javascript"), "{head}");
    assert!(head.contains("immutable"), "{head}");

    // A client-side route gets the page; a missing file does not.
    assert_eq!(get(&server.url, "/agents/3", None).await.2, "<p>rig ui</p>");
    assert_eq!(get(&server.url, "/missing.js", None).await.0, 404);
    assert_eq!(get(&server.url, "/../Cargo.toml", None).await.0, 404);
}

#[tokio::test]
async fn without_a_ui_explains_how_to_build_it() {
    let server = start().await;
    let (status, _, body) = get(&server.url, "/", None).await;
    assert_eq!(status, 200);
    assert!(body.contains("npm run build"), "{body}");
}

#[tokio::test]
async fn refuses_other_host_names_on_loopback() {
    let server = start().await;
    assert_eq!(get(&server.url, "/", Some("evil.example")).await.0, 403);
    assert_eq!(
        get(&server.url, "/rpc", Some("evil.example:7420")).await.0,
        403
    );
    assert_eq!(get(&server.url, "/", Some("localhost:7420")).await.0, 200);

    let open = start_with(|state| state.with_loopback_only(false)).await;
    assert_eq!(get(&open.url, "/", Some("mac.local")).await.0, 200);
}

#[tokio::test]
async fn project_list_follows_open_and_close() {
    let server = start().await;
    let client = Client::connect(&server.url, &server.token).await.unwrap();
    let repo = test_repo();
    let sub = repo.path().join("src");
    std::fs::create_dir(&sub).unwrap();

    let project = client
        .call::<ProjectOpen>(ProjectPathParams {
            path: sub.to_string_lossy().into_owned(),
        })
        .await
        .unwrap();
    // Opening a subfolder opens the repository; opening again is a no-op.
    let again = client
        .call::<ProjectOpen>(ProjectPathParams {
            path: repo.path().to_string_lossy().into_owned(),
        })
        .await
        .unwrap();
    assert_eq!(project, again);
    assert_eq!(
        client.call::<ProjectList>(()).await.unwrap(),
        std::slice::from_ref(&project)
    );

    // An agent's repo matches its project's path, so the UI can group them.
    let agent = client
        .call::<AgentSpawn>(AgentSpawnParams {
            cmd: "git".into(),
            args: vec!["--version".into()],
            repo: sub.to_string_lossy().into_owned(),
            checkout: None,
            branch: None,
            base: None,
            cols: 80,
            rows: 24,
        })
        .await
        .unwrap();
    assert_eq!(agent.repo, project.path);

    // The list survives a restart of the store.
    let saved = rig_core::projects::ProjectStore::load(server.home.path()).unwrap();
    assert_eq!(saved.list(), std::slice::from_ref(&project));

    client
        .call::<ProjectClose>(ProjectPathParams {
            path: project.path.clone(),
        })
        .await
        .unwrap();
    assert!(client.call::<ProjectList>(()).await.unwrap().is_empty());
    let err = client
        .call::<ProjectClose>(ProjectPathParams { path: project.path })
        .await
        .unwrap_err();
    assert!(matches!(err, ClientError::Rpc(e) if e.code == code::NOT_FOUND));
}

#[tokio::test]
async fn opening_a_folder_outside_git_fails() {
    let server = start().await;
    let client = Client::connect(&server.url, &server.token).await.unwrap();
    let plain = tempfile::tempdir().unwrap();
    let err = client
        .call::<ProjectOpen>(ProjectPathParams {
            path: plain.path().to_string_lossy().into_owned(),
        })
        .await
        .unwrap_err();
    assert!(
        matches!(&err, ClientError::Rpc(e) if e.code == code::FAILED),
        "{err:?} for {}",
        ProjectOpen::NAME
    );
}
