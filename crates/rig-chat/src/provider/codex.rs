//! Codex through its app-server, JSON-RPC over stdio.
//!
//! Checked against Codex CLI 0.157.1. One app-server runs for one turn and
//! picks the conversation up with `thread/resume`.

use std::path::PathBuf;
use std::time::Duration;

use futures_util::StreamExt;
use futures_util::future::BoxFuture;
use futures_util::stream::FuturesUnordered;
use rig_proto::chat::{ChatToolStatus, ChatTurnError};
use serde_json::{Value, json};

use super::{Ask, End, Provider, ToolUpdate, Tools, Turn, TurnIo, Update, pretty, text};
use crate::process::JsonProcess;

const CALL_TIMEOUT: Duration = Duration::from_secs(60);
const TURN_START: &str = "turn-start";

/// The user's own, unmodified `codex`.
pub struct Codex {
    program: PathBuf,
}

impl Codex {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
        }
    }
}

impl Provider for Codex {
    fn run(&self, turn: Turn, mut io: TurnIo) -> BoxFuture<'static, End> {
        let mut cmd = turn.command(&self.program);
        cmd.args([
            "app-server",
            "--listen",
            "stdio://",
            // The member's own folder, not a keyring all members share.
            "-c",
            "cli_auth_credentials_store=\"file\"",
        ])
        .args(turn.tools.iter().flat_map(mcp_config))
        .current_dir(&turn.cwd);
        Box::pin(async move {
            // A missing folder also reads as "not found".
            if !turn.cwd.is_dir() {
                return End::Failed(ChatTurnError::Provider);
            }
            let mut process = match JsonProcess::spawn(cmd) {
                Ok(process) => process,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return End::Failed(ChatTurnError::NotInstalled);
                }
                Err(_) => return End::Failed(ChatTurnError::Provider),
            };
            let ready = tokio::select! {
                ready = prepare(&mut process, &turn) => ready,
                () = io.stopped() => return End::Stopped,
            };
            let thread = match ready {
                Ok(thread) => thread,
                Err(error) => return End::Failed(error),
            };
            io.send(Update::Session(thread.clone())).await;
            let end = talk(&mut process, &turn, &thread, io).await;
            process.finish().await;
            end
        })
    }
}

/// Names the variables only; the CLI passes them on.
fn mcp_config(tools: &Tools) -> Vec<String> {
    let names: Vec<&String> = tools.env.iter().map(|(name, _)| name).collect();
    // A JSON string or list of strings is also one in TOML.
    [
        ("command", json!(tools.program)),
        ("args", json!(tools.args)),
        ("env_vars", json!(names)),
        // The server asks the members itself, and that can take a while.
        ("default_tools_approval_mode", json!("approve")),
        ("tool_timeout_sec", json!(3600)),
    ]
    .into_iter()
    .flat_map(|(key, value)| ["-c".to_owned(), format!("mcp_servers.rig.{key}={value}")])
    .collect()
}

/// Signs on and opens the conversation; returns its id.
async fn prepare(process: &mut JsonProcess, turn: &Turn) -> Result<String, ChatTurnError> {
    let info =
        json!({"name":"open_bitrig","title":"OpenBitRig","version":env!("CARGO_PKG_VERSION")});
    call(
        process,
        "initialize",
        json!({"clientInfo":info,"capabilities":{"experimentalApi":true}}),
    )
    .await
    .ok_or(ChatTurnError::Provider)?;
    process
        .write(&json!({"method":"initialized","params":{}}))
        .await
        .map_err(|_| ChatTurnError::Provider)?;
    let account = call(process, "account/read", json!({"refreshToken":false}))
        .await
        .ok_or(ChatTurnError::Provider)?;
    if account["account"].is_null() && account["requiresOpenaiAuth"] != false {
        return Err(ChatTurnError::NotSignedIn);
    }
    let mut params = json!({
        "cwd":turn.cwd,
        "model":turn.model,
        "approvalPolicy":"on-request",
        "approvalsReviewer":"user",
        "sandbox":"workspace-write"
    });
    let reply = match &turn.session {
        Some(session) => {
            params["threadId"] = json!(session);
            params["excludeTurns"] = json!(true);
            call(process, "thread/resume", params)
                .await
                .ok_or(ChatTurnError::SessionLost)?
        }
        None => call(process, "thread/start", params)
            .await
            .ok_or(ChatTurnError::Provider)?,
    };
    text(&reply["thread"]["id"]).ok_or(ChatTurnError::Provider)
}

/// One request before the turn; `None` when it fails. Nothing that comes in
/// between matters yet.
async fn call(process: &mut JsonProcess, method: &str, params: Value) -> Option<Value> {
    process
        .write(&json!({"id":method,"method":method,"params":params}))
        .await
        .ok()?;
    let reply = async {
        loop {
            let line = process.next().await?;
            if line["id"] == method && line.get("method").is_none() {
                return line.get("result").cloned();
            }
        }
    };
    tokio::time::timeout(CALL_TIMEOUT, reply).await.ok()?
}

async fn talk(process: &mut JsonProcess, turn: &Turn, thread: &str, mut io: TurnIo) -> End {
    let start = json!({"id":TURN_START,"method":"turn/start","params":{
        "threadId":thread,"input":[{"type":"text","text":turn.prompt}]}});
    if process.write(&start).await.is_err() {
        return End::Failed(ChatTurnError::Provider);
    }
    let mut state = State {
        thread: thread.to_owned(),
        ..State::default()
    };
    let mut answers = FuturesUnordered::new();
    let mut stopping = false;
    let mut interrupted = false;
    loop {
        tokio::select! {
            line = process.next() => {
                let Some(line) = line else {
                    return if stopping { End::Stopped } else { End::Failed(ChatTurnError::Provider) };
                };
                match state.read(&line) {
                    Read::Nothing => {}
                    Read::Update(update) => io.send(update).await,
                    Read::Ask { key, id, ask, grant } => {
                        let answer = io.ask(key, ask).await;
                        answers.push(async move { (id, grant, answer.await) });
                    }
                    Read::Reply(reply) => {
                        let _ = process.write(&reply).await;
                    }
                    Read::End(End::Failed(_)) if stopping => return End::Stopped,
                    Read::End(end) => return end,
                }
            }
            Some((id, grant, answer)) = answers.next(), if !answers.is_empty() => {
                // No answer: resolved elsewhere, or the turn is ending.
                let Ok(allow) = answer else { continue };
                let _ = process.write(&json!({"id":id,"result":grant.reply(allow)})).await;
            }
            () = io.stopped(), if !stopping => stopping = true,
        }
        // The turn's id is only known once it has started.
        if stopping
            && !interrupted
            && let Some(turn) = &state.turn
        {
            interrupted = true;
            let _ = process
                .write(&json!({"id":"stop","method":"turn/interrupt",
                    "params":{"threadId":thread,"turnId":turn}}))
                .await;
        }
    }
}

/// How the answer to a request looks.
#[derive(Debug)]
enum Grant {
    Decision,
    /// The permissions that were asked for, for this turn.
    Permissions(Value),
}

impl Grant {
    fn reply(self, allow: bool) -> Value {
        match self {
            Grant::Decision => json!({"decision": if allow { "accept" } else { "decline" }}),
            Grant::Permissions(asked) => {
                json!({"permissions": if allow { asked } else { json!({}) }, "scope":"turn"})
            }
        }
    }
}

enum Read {
    Nothing,
    Update(Update),
    Ask {
        key: String,
        id: Value,
        ask: Ask,
        grant: Grant,
    },
    Reply(Value),
    End(End),
}

#[derive(Default)]
struct State {
    thread: String,
    turn: Option<String>,
    /// File changes by item: their approval request does not repeat them.
    changes: Vec<(String, String)>,
}

impl State {
    fn read(&mut self, line: &Value) -> Read {
        let params = &line["params"];
        let Some(method) = line["method"].as_str() else {
            if line["id"] == TURN_START {
                if line.get("error").is_some() {
                    return Read::End(End::Failed(ChatTurnError::Provider));
                }
                self.turn = text(&line["result"]["turn"]["id"]);
            }
            return Read::Nothing;
        };
        // An app-server can run subagents in threads of their own.
        let ours = params["threadId"] == self.thread;
        if let Some(id) = line.get("id") {
            return self.request(method, id, params);
        }
        if !ours {
            return Read::Nothing;
        }
        match method {
            "turn/started" => {
                self.turn = text(&params["turn"]["id"]);
                Read::Nothing
            }
            "item/agentMessage/delta" => Read::Update(Update::Text {
                id: text(&params["itemId"]).unwrap_or_default(),
                text: text(&params["delta"]).unwrap_or_default(),
            }),
            "item/started" => self.item(&params["item"], false),
            "item/completed" => self.item(&params["item"], true),
            "serverRequest/resolved" => Read::Update(Update::Withdrawn {
                id: params["requestId"].to_string(),
            }),
            "turn/completed" => Read::End(end(&params["turn"])),
            _ => Read::Nothing,
        }
    }

    fn request(&self, method: &str, id: &Value, params: &Value) -> Read {
        let reason = text(&params["reason"]);
        let (title, detail, grant) = match method {
            "item/commandExecution/requestApproval" => {
                // More than a command, such as extra permissions or a host:
                // show all of it.
                let more = ["additionalPermissions", "networkApprovalContext"]
                    .iter()
                    .filter(|key| !params[**key].is_null())
                    .map(|key| format!("\n\n{key}: {}", pretty(&params[*key])))
                    .collect::<String>();
                match params["command"].as_str() {
                    Some(command) if params["kind"] != "writeStdin" => {
                        ("Run a command", format!("{command}{more}"), Grant::Decision)
                    }
                    _ => ("Continue a command", pretty(params), Grant::Decision),
                }
            }
            "item/fileChange/requestApproval" => {
                let item = params["itemId"].as_str().unwrap_or_default();
                let mut detail = self
                    .changes
                    .iter()
                    .find(|(id, _)| id == item)
                    .map_or_else(|| pretty(params), |(_, changes)| changes.clone());
                if let Some(root) = params["grantRoot"].as_str() {
                    detail.push_str(&format!("\n\nWrite access to: {root}"));
                }
                ("Change files", detail, Grant::Decision)
            }
            "item/permissions/requestApproval" => {
                let mut asked = params["permissions"].clone();
                if let Some(fields) = asked.as_object_mut() {
                    fields.retain(|_, value| !value.is_null());
                }
                (
                    "More permissions for this turn",
                    pretty(&asked),
                    Grant::Permissions(asked),
                )
            }
            // Left unanswered, a request would hang the turn.
            _ => {
                return Read::Reply(json!({"id":id,
                    "error":{"code":-32601,"message":"Unsupported client request"}}));
            }
        };
        Read::Ask {
            key: id.to_string(),
            id: id.clone(),
            ask: Ask {
                title: title.to_owned(),
                detail,
                reason,
            },
            grant,
        }
    }

    fn item(&mut self, item: &Value, done: bool) -> Read {
        let id = text(&item["id"]).unwrap_or_default();
        let (name, title, output) = match item["type"].as_str() {
            Some("agentMessage") if done => {
                return Read::Update(Update::Message {
                    id,
                    text: text(&item["text"]).unwrap_or_default(),
                });
            }
            Some("commandExecution") => {
                // Without the shell that Codex wraps around it.
                let title = match item["commandActions"].as_array().map(Vec::as_slice) {
                    Some([action]) => text(&action["command"]),
                    _ => None,
                };
                (
                    "command".to_owned(),
                    title.or_else(|| text(&item["command"])).unwrap_or_default(),
                    text(&item["aggregatedOutput"]),
                )
            }
            Some("fileChange") => {
                let changes = item["changes"].as_array().map_or(&[][..], Vec::as_slice);
                let path = |change: &Value| text(&change["path"]).unwrap_or_default();
                let diffs = changes
                    .iter()
                    .map(|c| format!("{}\n{}", path(c), c["diff"].as_str().unwrap_or_default()))
                    .collect::<Vec<_>>()
                    .join("\n");
                self.changes.retain(|(known, _)| *known != id);
                self.changes.push((id.clone(), diffs.clone()));
                (
                    "edit".to_owned(),
                    changes.iter().map(path).collect::<Vec<_>>().join(", "),
                    Some(diffs),
                )
            }
            Some("mcpToolCall") => (
                text(&item["server"]).unwrap_or_default(),
                text(&item["tool"]).unwrap_or_default(),
                mcp_output(item),
            ),
            Some("webSearch") => (
                "web search".to_owned(),
                text(&item["query"]).unwrap_or_default(),
                None,
            ),
            _ => return Read::Nothing,
        };
        let status = match (done, item["status"].as_str()) {
            (false, _) => ChatToolStatus::Running,
            (true, Some("failed" | "declined")) => ChatToolStatus::Failed,
            (true, _) => ChatToolStatus::Done,
        };
        Read::Update(Update::Tool(ToolUpdate {
            id,
            name,
            title,
            status,
            output: output.filter(|text| !text.is_empty()),
        }))
    }
}

fn mcp_output(item: &Value) -> Option<String> {
    if let Some(error) = item["error"]["message"].as_str() {
        return Some(error.to_owned());
    }
    let parts = item["result"]["content"].as_array()?;
    let texts = parts
        .iter()
        .map(|part| part["text"].as_str().unwrap_or("[not text]"));
    Some(texts.collect::<Vec<_>>().join("\n"))
}

fn end(turn: &Value) -> End {
    match turn["status"].as_str() {
        Some("completed") => End::Completed,
        Some("interrupted") => End::Stopped,
        _ => End::Failed(match turn["error"]["codexErrorInfo"].as_str() {
            Some("unauthorized") => ChatTurnError::NotSignedIn,
            Some("usageLimitExceeded" | "sessionBudgetExceeded" | "rateLimitExceeded") => {
                ChatTurnError::UsageLimit
            }
            _ => ChatTurnError::Provider,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> State {
        State {
            thread: "t".into(),
            ..State::default()
        }
    }

    #[test]
    fn a_file_approval_shows_the_diff_of_its_item() {
        let mut state = state();
        state.read(
            &json!({"method":"item/started","params":{"threadId":"t","item":{
            "type":"fileChange","id":"f1","status":"inProgress",
            "changes":[{"path":"a.rs","kind":{"type":"update"},"diff":"-old\n+new"}]}}}),
        );
        let read = state.read(&json!({"id":4,"method":"item/fileChange/requestApproval",
            "params":{"threadId":"t","itemId":"f1","grantRoot":"/etc"}}));
        let Read::Ask { ask, .. } = read else {
            panic!("expected a question")
        };
        assert_eq!(ask.detail, "a.rs\n-old\n+new\n\nWrite access to: /etc");
    }

    #[test]
    fn permissions_are_granted_as_asked_or_not_at_all() {
        let ask = json!({"id":"p","method":"item/permissions/requestApproval","params":{
            "threadId":"t","reason":null,"permissions":{"network":{"enabled":true},"fileSystem":null}}});
        for (allow, permissions) in [
            (true, json!({"network":{"enabled":true}})),
            (false, json!({})),
        ] {
            let Read::Ask { grant, .. } = state().read(&ask) else {
                panic!("expected a question")
            };
            assert_eq!(
                grant.reply(allow),
                json!({"permissions":permissions,"scope":"turn"})
            );
        }
    }

    #[test]
    fn unknown_requests_are_refused_and_other_threads_ignored() {
        assert!(matches!(
            state().read(&json!({"id":1,"method":"item/tool/call","params":{}})),
            Read::Reply(_)
        ));
        assert!(matches!(
            state().read(&json!({"method":"turn/completed",
                "params":{"threadId":"other","turn":{"status":"completed"}}})),
            Read::Nothing
        ));
    }

    #[test]
    fn failures_become_one_of_ours() {
        assert_eq!(
            end(&json!({"status":"failed","error":{"message":"secret",
                "codexErrorInfo":"usageLimitExceeded"}})),
            End::Failed(ChatTurnError::UsageLimit)
        );
        assert_eq!(
            end(&json!({"status":"failed","error":{"codexErrorInfo":{"other":1}}})),
            End::Failed(ChatTurnError::Provider)
        );
    }
}
