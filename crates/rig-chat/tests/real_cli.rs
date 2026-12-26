//! The real CLIs, talking to a fake model on this machine: no account, no
//! network, no quota. Run with the CLIs' paths:
//!
//! `RIG_TEST_CLAUDE=/path/claude RIG_TEST_CODEX=/path/codex
//!  cargo test -p rig-chat --test real_cli -- --ignored`
//!
//! It shows that the flags are right and that approvals, stopping and
//! continuing a conversation work. It says nothing about signing in.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rig_chat::provider::{ClaudeCode, Codex, End, Provider, Turn, TurnIo, Update};
use rig_chat::{CredentialHomes, Credentials, Programs};
use rig_proto::chat::ChatProvider;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};

const KEY: &str = "sk-ant-fake-key-for-tests-0123456789";

fn program(variable: &str) -> PathBuf {
    std::env::var_os(variable)
        .unwrap_or_else(|| panic!("set {variable} to the CLI's path"))
        .into()
}

/// Asks once to run `touch made.txt`, then says it is done.
async fn fake_model() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            tokio::spawn(answer(socket));
        }
    });
    address
}

async fn answer(mut socket: TcpStream) {
    let mut request = Vec::new();
    let (head, length) = loop {
        let mut piece = [0; 8192];
        match socket.read(&mut piece).await {
            Ok(n) if n > 0 => request.extend(&piece[..n]),
            _ => return,
        }
        if let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&request[..end]).to_lowercase();
            let length: usize = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length:"))
                .map_or(0, |l| l.trim().parse().unwrap());
            request.drain(..end + 4);
            break (head, length);
        }
    };
    while request.len() < length {
        let mut piece = vec![0; 65536];
        match socket.read(&mut piece).await {
            Ok(n) if n > 0 => request.extend(&piece[..n]),
            _ => return,
        }
    }
    let body: Value = serde_json::from_slice(&request).unwrap_or_default();
    let events = if head.starts_with("post /v1/messages") {
        messages_api(&body)
    } else if head.contains("/responses") {
        responses_api(&body)
    } else {
        let none = b"HTTP/1.1 404 Not Found\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}";
        let _ = socket.write_all(none).await;
        return;
    };
    let mut reply =
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n"
            .to_owned();
    for event in events {
        let kind = event["type"].as_str().unwrap();
        reply += &format!("event: {kind}\ndata: {event}\n\n");
    }
    let _ = socket.write_all(reply.as_bytes()).await;
    let _ = socket.shutdown().await;
}

fn messages_api(body: &Value) -> Vec<Value> {
    let messages = body["messages"].as_array().cloned().unwrap_or_default();
    // The CLI adds messages of its own, so not just the last one counts.
    let answered = messages
        .iter()
        .rev()
        .map(|message| message["content"].to_string())
        .find_map(|text| {
            if text.contains("\"tool_result\"") {
                Some(true)
            } else {
                text.contains("make a file").then_some(false)
            }
        });
    let calls = answered == Some(false) && body["tools"].as_array().is_some_and(|t| !t.is_empty());
    let mut events = vec![json!({"type":"message_start","message":{
        "id":format!("msg_{}", messages.len()),"type":"message","role":"assistant",
        "model":body["model"],"content":[],"stop_reason":null,"stop_sequence":null,
        "usage":{"input_tokens":1,"output_tokens":1}}})];
    if calls {
        let input = json!({"command":"touch made.txt","description":"Make a file"}).to_string();
        events.extend([
            json!({"type":"content_block_start","index":0,"content_block":{
                "type":"tool_use","id":format!("toolu_{}", messages.len()),"name":"Bash","input":{}}}),
            json!({"type":"content_block_delta","index":0,"delta":{
                "type":"input_json_delta","partial_json":input}}),
        ]);
    } else {
        events.extend([
            json!({"type":"content_block_start","index":0,
                "content_block":{"type":"text","text":""}}),
            json!({"type":"content_block_delta","index":0,
                "delta":{"type":"text_delta","text":"All done."}}),
        ]);
    }
    let reason = if calls { "tool_use" } else { "end_turn" };
    events.extend([
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"message_delta","delta":{"stop_reason":reason,"stop_sequence":null},
            "usage":{"output_tokens":5}}),
        json!({"type":"message_stop"}),
    ]);
    events
}

fn responses_api(body: &Value) -> Vec<Value> {
    let input = body["input"].as_array().cloned().unwrap_or_default();
    let answered = input
        .last()
        .is_some_and(|item| item["type"] == "function_call_output");
    let item = if answered {
        json!({"type":"message","role":"assistant","id":"m1",
            "content":[{"type":"output_text","text":"All done."}]})
    } else {
        let arguments = json!({"cmd":"touch made.txt","sandbox_permissions":"require_escalated",
            "justification":"Need it"});
        json!({"type":"function_call","id":"f1","call_id":format!("c{}", input.len()),
            "name":"exec_command","arguments":arguments.to_string()})
    };
    vec![
        json!({"type":"response.created","response":{"id":"r"}}),
        json!({"type":"response.output_item.done","output_index":0,"item":item}),
        json!({"type":"response.completed","response":{"id":"r","usage":{
            "input_tokens":1,"input_tokens_details":null,"output_tokens":1,
            "output_tokens_details":null,"total_tokens":2}}}),
    ]
}

struct Outcome {
    end: End,
    session: Option<String>,
    asked: Option<String>,
    said: String,
}

async fn run(provider: &dyn Provider, turn: Turn, allow: Option<bool>) -> Outcome {
    let (updates, mut inbox) = mpsc::channel(16);
    let (stop, stopped) = watch::channel(false);
    let io = TurnIo {
        updates,
        stop: stopped,
    };
    let task = tokio::spawn(provider.run(turn, io));
    let (mut session, mut asked, mut said) = (None, None, String::new());
    let mut held = Vec::new();
    while let Some(update) = tokio::time::timeout(Duration::from_secs(90), inbox.recv())
        .await
        .expect("the CLI hangs")
    {
        match update {
            Update::Session(id) => session = Some(id),
            Update::Message { text, .. } => said += &text,
            Update::Ask { ask, answer, .. } => {
                asked = Some(ask.detail);
                match allow {
                    Some(allow) => answer.send(allow).unwrap(),
                    None => {
                        held.push(answer);
                        stop.send_replace(true);
                    }
                }
            }
            _ => {}
        }
    }
    Outcome {
        end: task.await.unwrap(),
        session,
        asked,
        said,
    }
}

async fn whole_conversation(provider: &dyn Provider, turn: Turn, cwd: &Path) {
    let made = cwd.join("made.txt");
    let denied = run(provider, turn.clone(), Some(false)).await;
    assert_eq!(denied.end, End::Completed);
    assert!(denied.asked.unwrap().contains("touch made.txt"));
    assert_eq!(denied.said, "All done.");
    assert!(!made.exists(), "it ran although it was denied");

    let next = Turn {
        session: denied.session.clone(),
        ..turn
    };
    let stopped = run(provider, next.clone(), None).await;
    assert_eq!(stopped.end, End::Stopped);
    assert_eq!(stopped.session, denied.session, "the same conversation");
    assert!(!made.exists(), "it ran although it was stopped");

    let allowed = run(provider, next.clone(), Some(true)).await;
    assert_eq!(allowed.end, End::Completed);
    assert!(made.exists(), "it did not run although it was allowed");

    let lost = Turn {
        session: Some("11111111-1111-4111-8111-111111111111".into()),
        ..next
    };
    let lost = run(provider, lost, Some(true)).await;
    assert_eq!(
        lost.end,
        End::Failed(rig_proto::chat::ChatTurnError::SessionLost)
    );
}

fn worktree(root: &Path) -> PathBuf {
    let cwd = root.join("tree");
    std::fs::create_dir(&cwd).unwrap();
    let init = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&cwd)
        .status();
    assert!(init.unwrap().success());
    cwd
}

#[tokio::test]
#[ignore = "needs the Claude Code CLI in RIG_TEST_CLAUDE"]
async fn claude_code() {
    let root = tempfile::tempdir().unwrap();
    let cwd = worktree(root.path());
    let claude = program("RIG_TEST_CLAUDE");
    let homes = CredentialHomes::new(
        root.path().join("homes"),
        Programs {
            codex: "codex".into(),
            claude: claude.clone(),
        },
    );
    // Signed out first: the CLI says so and nothing is sent anywhere.
    let mut turn = Turn {
        cwd: cwd.clone(),
        prompt: "[Ann] make a file".into(),
        model: None,
        session: None,
        home: homes.home("ann", ChatProvider::Claude).unwrap(),
        tools: None,
    };
    let model = OsString::from(fake_model().await);
    let extra = [
        ("ANTHROPIC_BASE_URL".to_owned(), model),
        (
            "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC".into(),
            "1".into(),
        ),
    ];
    turn.home.env.extend(extra.clone());
    let provider = ClaudeCode::new(claude);
    let signed_out = run(&provider, turn.clone(), None).await;
    assert_eq!(
        signed_out.end,
        End::Failed(rig_proto::chat::ChatTurnError::NotSignedIn)
    );
    homes
        .set_api_key("ann", ChatProvider::Claude, KEY)
        .await
        .unwrap();
    turn.home = homes.home("ann", ChatProvider::Claude).unwrap();
    turn.home.env.extend(extra);
    whole_conversation(&provider, turn, &cwd).await;
}

#[tokio::test]
#[ignore = "needs the Codex CLI in RIG_TEST_CODEX"]
async fn codex() {
    use rig_proto::chat::ChatLogin;
    let root = tempfile::tempdir().unwrap();
    let cwd = worktree(root.path());
    let codex = program("RIG_TEST_CODEX");
    let homes = CredentialHomes::new(
        root.path().join("homes"),
        Programs {
            codex: codex.clone(),
            claude: "claude".into(),
        },
    );
    let home = homes.home("ann", ChatProvider::Codex).unwrap();
    let provider = Codex::new(codex);
    let turn = Turn {
        cwd: cwd.clone(),
        prompt: "[Ann] make a file".into(),
        model: Some("fake-model".into()),
        session: None,
        home: home.clone(),
        tools: None,
    };
    assert_eq!(
        homes.login("ann", ChatProvider::Codex).await,
        ChatLogin::None
    );
    let signed_out = run(&provider, turn.clone(), None).await;
    assert_eq!(
        signed_out.end,
        End::Failed(rig_proto::chat::ChatTurnError::NotSignedIn)
    );
    // Storing a key is local: Codex does not check it.
    homes
        .set_api_key("ann", ChatProvider::Codex, KEY)
        .await
        .unwrap();
    assert_eq!(
        homes.login("ann", ChatProvider::Codex).await,
        ChatLogin::ApiKey
    );
    assert_eq!(
        homes.login("bea", ChatProvider::Codex).await,
        ChatLogin::None
    );

    let config = format!(
        "model_provider = \"fake\"\n[model_providers.fake]\nname = \"fake\"\n\
         base_url = \"{}/v1\"\nwire_api = \"responses\"\nrequires_openai_auth = true\n\
         supports_websockets = false\n",
        fake_model().await
    );
    std::fs::write(PathBuf::from(&home.env[0].1).join("config.toml"), config).unwrap();
    whole_conversation(&provider, turn, &cwd).await;
}
