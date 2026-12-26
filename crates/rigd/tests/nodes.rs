//! M4 "Done" check: pair two rigds over TLS, then sync a project and see
//! that editing one file re-sends only that file. Also: every way of
//! getting pairing wrong is refused.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{Server, start_with, test_repo};
use rig_core::client::{Client, ClientError};
use rig_core::config::NodeConfig;
use rig_core::tls::Pin;
use rig_proto::methods::{
    AgentList, NodeAdd, NodeAddParams, NodeInfoMethod, NodeLink, NodeList, PairClaim,
    PairClaimParams, PairStart, PairingCode, SyncReport, SyncRun, SyncRunParams,
};
use rig_proto::rpc::code;

fn node_config() -> NodeConfig {
    NodeConfig {
        bind: "127.0.0.1".into(),
        port: 0,
        discovery: false,
        ..NodeConfig::default()
    }
}

async fn mac() -> Server {
    start_with(|s| s.with_name("mac").with_node_config(node_config())).await
}

async fn pc() -> Server {
    start_with(|s| s.with_name("pc")).await
}

async fn local(server: &Server) -> Client {
    Client::connect(&server.url, &server.token).await.unwrap()
}

async fn pair_code(mac: &Client) -> PairingCode {
    mac.call::<PairStart>(()).await.unwrap()
}

fn add_params(code: &PairingCode, text: &str) -> NodeAddParams {
    NodeAddParams {
        host: "127.0.0.1".into(),
        code: text.into(),
        port: Some(code.port),
    }
}

/// Swaps the last letter of a code for another valid one.
fn tamper_last(code: &str) -> String {
    let mut text = code.to_owned();
    let last = text.pop().unwrap();
    text.push(if last == 'A' { 'B' } else { 'A' });
    text
}

async fn wait_connected(pc: &Client) {
    for _ in 0..100 {
        let list = pc.call::<NodeList>(()).await.unwrap();
        if matches!(
            list.paired.first().map(|n| &n.link),
            Some(NodeLink::Connected { .. })
        ) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the node link did not come up");
}

async fn sync(pc: &Client, repo: &std::path::Path) -> SyncReport {
    pc.call::<SyncRun>(SyncRunParams {
        path: repo.to_string_lossy().into_owned(),
        node: None,
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn pair_then_sync_only_what_changed() {
    let (mac_server, pc_server) = (mac().await, pc().await);
    let (mac, pc) = (local(&mac_server).await, local(&pc_server).await);

    let code = pair_code(&mac).await;
    let node = pc
        .call::<NodeAdd>(add_params(&code, &code.code))
        .await
        .unwrap();
    assert_eq!(node.name, "mac");
    assert_eq!(node.fingerprint, code.fingerprint);
    wait_connected(&pc).await;

    // A code works once.
    let again = pc.call::<NodeAdd>(add_params(&code, &code.code)).await;
    assert!(again.is_err(), "{again:?}");

    let repo = test_repo();
    std::fs::create_dir_all(repo.path().join("Sources")).unwrap();
    std::fs::write(repo.path().join("Sources/App.swift"), "struct App {}\n").unwrap();
    std::fs::write(repo.path().join("Sources/View.swift"), "struct V {}\n").unwrap();
    std::fs::write(repo.path().join(".gitignore"), "build/\n").unwrap();
    std::fs::create_dir_all(repo.path().join("build")).unwrap();
    std::fs::write(repo.path().join("build/junk.o"), "x").unwrap();

    let first = sync(&pc, repo.path()).await;
    assert_eq!(first.node, "mac");
    assert_eq!(first.files, 4, "{first:?}");
    assert_eq!(first.sent.len(), 4);

    let tree = mac_server
        .home
        .path()
        .join("sync")
        .join("pc")
        .join(&first.project)
        .join("tree");
    assert_eq!(
        std::fs::read_to_string(tree.join("Sources/View.swift")).unwrap(),
        "struct V {}\n"
    );
    assert!(!tree.join("build").exists(), "ignored files stay home");

    let unchanged = sync(&pc, repo.path()).await;
    assert!(unchanged.sent.is_empty(), "{unchanged:?}");

    std::fs::write(
        repo.path().join("Sources/View.swift"),
        "struct V { var x = 1 }\n",
    )
    .unwrap();
    let edited = sync(&pc, repo.path()).await;
    assert_eq!(edited.sent, ["Sources/View.swift"]);
    assert_eq!(
        std::fs::read_to_string(tree.join("Sources/View.swift")).unwrap(),
        "struct V { var x = 1 }\n"
    );

    std::fs::remove_file(repo.path().join("Sources/App.swift")).unwrap();
    let removed = sync(&pc, repo.path()).await;
    assert!(removed.sent.is_empty());
    assert_eq!(removed.deleted, ["Sources/App.swift"]);
    assert!(!tree.join("Sources/App.swift").exists());
}

#[tokio::test]
async fn a_different_certificate_is_refused() {
    let (mac_server, pc_server) = (mac().await, pc().await);
    let (mac, pc) = (local(&mac_server).await, local(&pc_server).await);
    let code = pair_code(&mac).await;

    // The fingerprint half no longer matches the node's certificate.
    let err = pc
        .call::<NodeAdd>(add_params(&code, &tamper_last(&code.code)))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("not the node"), "{err}");
    // The secret was never sent, so the real code still works.
    pc.call::<NodeAdd>(add_params(&code, &code.code))
        .await
        .unwrap();
}

#[tokio::test]
async fn wrong_secrets_spend_the_code() {
    let mac_server = mac().await;
    let mac = local(&mac_server).await;
    let code = pair_code(&mac).await;
    let parsed = rig_core::pairing::parse_code(&code.code).unwrap();

    let prefix = parsed.fingerprint_prefix.clone();
    let port = code.port;
    let claim = |secret: String| {
        let prefix = prefix.clone();
        async move {
            let pin = Pin::prefix(&prefix);
            let client = Client::connect_node("127.0.0.1", port, pin).await.unwrap();
            client
                .call::<PairClaim>(PairClaimParams {
                    secret,
                    name: "intruder".into(),
                    replaces: None,
                })
                .await
        }
    };
    for _ in 0..rig_core::pairing::MAX_TRIES {
        let err = claim("AAAAAAAA".into()).await.unwrap_err();
        assert!(matches!(err, ClientError::Rpc(e) if e.code == code::UNAUTHORIZED));
    }
    // Even the right secret is refused now.
    let err = claim(parsed.secret.clone()).await.unwrap_err();
    assert!(matches!(err, ClientError::Rpc(e) if e.code == code::UNAUTHORIZED));
}

#[tokio::test]
async fn the_node_listener_serves_only_paired_machines_and_node_methods() {
    let (mac_server, pc_server) = (mac().await, pc().await);
    let (mac, pc) = (local(&mac_server).await, local(&pc_server).await);
    let code = pair_code(&mac).await;
    pc.call::<NodeAdd>(add_params(&code, &code.code))
        .await
        .unwrap();
    let pin = || Arc::new(Pin::Exact(code.fingerprint.clone()));

    // The Mac's local token does not work over the network.
    let mut client = Client::connect_node("127.0.0.1", code.port, pin())
        .await
        .unwrap();
    let err = client.authenticate(&mac_server.token).await.unwrap_err();
    assert!(matches!(err, ClientError::Rpc(e) if e.code == code::UNAUTHORIZED));

    // The PC's token does, for node methods only.
    let nodes: toml::Table =
        toml::from_str(&std::fs::read_to_string(pc_server.home.path().join("nodes.toml")).unwrap())
            .unwrap();
    let token = nodes["node"][0]["token"].as_str().unwrap().to_owned();
    let mut client = Client::connect_node("127.0.0.1", code.port, pin())
        .await
        .unwrap();
    client.authenticate(&token).await.unwrap();
    client.call::<NodeInfoMethod>(()).await.unwrap();
    let err = client.call::<AgentList>(()).await.unwrap_err();
    assert!(matches!(err, ClientError::Rpc(e) if e.code == code::METHOD_NOT_FOUND));
    let err = client.call::<PairStart>(()).await.unwrap_err();
    assert!(matches!(err, ClientError::Rpc(e) if e.code == code::METHOD_NOT_FOUND));
}

/// The names of the tokens a node accepts from paired machines.
fn peers(node: &Server) -> Vec<String> {
    let store = rig_core::auth::TokenStore::load(node.home.path()).unwrap();
    let names = store.tokens.into_iter().map(|t| t.name);
    names.filter(|name| name != "local").collect()
}

#[tokio::test]
async fn a_second_machine_of_the_same_name_does_not_replace_the_first() {
    let (mac_server, first, second) = (mac().await, pc().await, pc().await);
    let mac = local(&mac_server).await;
    let (first, second) = (local(&first).await, local(&second).await);
    let repo = test_repo();
    for pc in [&first, &second] {
        let code = pair_code(&mac).await;
        pc.call::<NodeAdd>(add_params(&code, &code.code))
            .await
            .unwrap();
        wait_connected(pc).await;
        sync(pc, repo.path()).await;
    }
    assert_eq!(peers(&mac_server), ["node:pc", "node:pc-2"]);
    assert!(mac_server.home.path().join("sync").join("pc-2").is_dir());

    // The first is still let in, on a new connection too, and pairing it
    // again gives it a new token under its old name.
    let code = pair_code(&mac).await;
    first
        .call::<NodeAdd>(add_params(&code, &code.code))
        .await
        .unwrap();
    wait_connected(&first).await;
    let mut names = peers(&mac_server);
    names.sort_unstable();
    assert_eq!(names, ["node:pc", "node:pc-2"]);
    assert_eq!(first.call::<NodeList>(()).await.unwrap().paired.len(), 1);
    let again = sync(&first, repo.path()).await;
    assert!(again.sent.is_empty(), "its copy is still there: {again:?}");
}

#[tokio::test]
async fn two_nodes_of_the_same_name_are_both_kept() {
    let (one, two, pc_server) = (mac().await, mac().await, pc().await);
    let pc = local(&pc_server).await;
    let mut names = Vec::new();
    for node in [&one, &two, &one] {
        let code = pair_code(&local(node).await).await;
        let added = pc.call::<NodeAdd>(add_params(&code, &code.code));
        names.push(added.await.unwrap().name);
    }
    assert_eq!(names, ["mac", "mac-2", "mac"]);
    assert_eq!(pc.call::<NodeList>(()).await.unwrap().paired.len(), 2);
}
