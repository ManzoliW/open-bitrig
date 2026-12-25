//! M1 "Done" check: a client connects, authenticates and calls `node.info`,
//! and every way of getting auth wrong is refused.

mod common;

use common::start;
use futures_util::{SinkExt, StreamExt};
use rig_core::client::{Client, ClientError};
use rig_proto::methods::{Method, NodeInfoMethod, ProviderDetect};
use rig_proto::rpc::code;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

/// Sends raw text messages and collects the JSON replies until the socket closes.
async fn raw_exchange(url: &str, messages: &[&str]) -> Vec<Value> {
    let (mut socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    for m in messages {
        socket.send(Message::text(*m)).await.unwrap();
    }
    let mut replies = Vec::new();
    while let Some(Ok(message)) = socket.next().await {
        match message {
            Message::Text(text) => replies.push(serde_json::from_str(&text).unwrap()),
            Message::Close(_) => break,
            _ => {}
        }
        if replies.len() == messages.len() {
            break;
        }
    }
    replies
}

#[tokio::test]
async fn authenticated_client_gets_node_info() {
    let server = start().await;
    let client = Client::connect(&server.url, &server.token).await.unwrap();
    assert_eq!(client.protocol_version(), rig_proto::PROTOCOL_VERSION);

    let info = client.call::<NodeInfoMethod>(()).await.unwrap();
    assert_eq!(info.version, env!("CARGO_PKG_VERSION"));
    assert_eq!(info.os, std::env::consts::OS);
    assert!(!info.name.is_empty());

    // The connection stays usable for more calls.
    let again = client.call::<NodeInfoMethod>(()).await.unwrap();
    assert!(again.uptime_ms >= info.uptime_ms);
    client.close().await;
}

#[tokio::test]
async fn wrong_token_is_refused() {
    let server = start().await;
    let wrong = "0".repeat(64);
    match Client::connect(&server.url, &wrong).await {
        Err(ClientError::Rpc(e)) => assert_eq!(e.code, code::UNAUTHORIZED),
        Err(other) => panic!("expected unauthorized, got {other}"),
        Ok(_) => panic!("wrong token was accepted"),
    }
}

#[tokio::test]
async fn first_message_must_be_auth() {
    let server = start().await;
    let node_info = json!({"jsonrpc": "2.0", "id": 1, "method": NodeInfoMethod::NAME});
    let replies = raw_exchange(&server.url, &[&node_info.to_string()]).await;
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0]["id"], 1);
    assert_eq!(replies[0]["error"]["code"], code::UNAUTHORIZED);
}

#[tokio::test]
async fn provider_detection_requires_auth_and_a_loopback_listener() {
    let server = start().await;
    let request = json!({"jsonrpc": "2.0", "id": 1, "method": ProviderDetect::NAME});
    let replies = raw_exchange(&server.url, &[&request.to_string()]).await;
    assert_eq!(replies[0]["error"]["code"], code::UNAUTHORIZED);
    let client = Client::connect(&server.url, &server.token).await.unwrap();
    let result = client.call::<ProviderDetect>(()).await.unwrap();
    // The result can include short numeric version hints, never local paths.
    let value = serde_json::to_value(result).unwrap();
    assert!(value["codex"].is_boolean());
    assert!(value["claude"].is_boolean());
    let version = regex::Regex::new(r"^[0-9]{1,6}(\.[0-9]{1,6}){2}$").unwrap();
    for (key, hint) in value.as_object().unwrap() {
        match key.as_str() {
            "codex" | "claude" => continue,
            "codex_version" => assert_eq!(value["codex"], true),
            "claude_version" => assert_eq!(value["claude"], true),
            _ => panic!("unexpected provider field: {key}"),
        }
        assert!(version.is_match(hint.as_str().unwrap()));
    }
    client.close().await;

    let public = common::start_with(|state| state.with_loopback_only(false)).await;
    let client = Client::connect(&public.url, &public.token).await.unwrap();
    match client.call::<ProviderDetect>(()).await {
        Err(ClientError::Rpc(error)) => assert_eq!(error.code, code::METHOD_NOT_FOUND),
        result => panic!("expected method not found, got {result:?}"),
    }
    client.close().await;
}

#[tokio::test]
async fn garbage_before_auth_closes_the_socket() {
    let server = start().await;
    let replies = raw_exchange(&server.url, &["not json"]).await;
    assert_eq!(replies[0]["error"]["code"], code::UNAUTHORIZED);
    assert_eq!(replies[0]["id"], Value::Null);
}

#[tokio::test]
async fn errors_after_auth_follow_json_rpc() {
    let server = start().await;
    let auth = json!({"jsonrpc": "2.0", "id": 1, "method": "auth",
                      "params": {"token": server.token}});
    let unknown = json!({"jsonrpc": "2.0", "id": 2, "method": "no.such.method"});
    let replies = raw_exchange(
        &server.url,
        &[&auth.to_string(), &unknown.to_string(), "{broken"],
    )
    .await;
    assert_eq!(replies.len(), 3);
    assert_eq!(
        replies[0]["result"]["protocol_version"],
        rig_proto::PROTOCOL_VERSION
    );
    assert_eq!(replies[1]["id"], 2);
    assert_eq!(replies[1]["error"]["code"], code::METHOD_NOT_FOUND);
    assert_eq!(replies[2]["error"]["code"], code::PARSE_ERROR);
}
