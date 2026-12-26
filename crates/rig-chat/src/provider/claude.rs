//! Claude Code without a terminal: `claude -p` with stream-json both ways.
//!
//! Checked against Claude Code 2.1.358. `--permission-prompt-tool stdio`
//! makes the CLI put each permission prompt on its output as a
//! `control_request` (`can_use_tool`) and wait for our `control_response`.
//! Without it, `-p` refuses whatever would have asked.

use std::path::PathBuf;

use futures_util::StreamExt;
use futures_util::future::BoxFuture;
use futures_util::stream::FuturesUnordered;
use rig_proto::chat::{ChatToolStatus, ChatTurnError};
use serde_json::{Value, json};

use super::{Ask, End, Provider, ToolUpdate, Tools, Turn, TurnIo, Update, pretty, text};
use crate::process::JsonProcess;

/// The user's own, unmodified `claude`.
pub struct ClaudeCode {
    program: PathBuf,
}

impl ClaudeCode {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
        }
    }
}

fn args(turn: &Turn) -> Vec<String> {
    let mut args: Vec<String> = [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose", // stream-json output needs it
        "--include-partial-messages",
        "--permission-prompt-tool",
        "stdio",
        // Said outright, so that a repository's settings cannot turn
        // approvals off by naming another default mode.
        "--permission-mode",
        "default",
        // Its questions need a form we do not have; it asks in its text.
        "--disallowedTools",
        "AskUserQuestion",
    ]
    .map(str::to_owned)
    .into();
    if let Some(tools) = &turn.tools {
        args.extend(["--mcp-config".to_owned(), mcp_config(tools)]);
        args.extend(["--allowedTools".to_owned(), "mcp__rig".to_owned()]);
    }
    if let Some(model) = &turn.model {
        args.extend(["--model".to_owned(), model.clone()]);
    }
    if let Some(session) = &turn.session {
        args.extend(["--resume".to_owned(), session.clone()]);
    }
    args
}

/// Names the variables only; the CLI fills them in.
fn mcp_config(tools: &Tools) -> String {
    let env: serde_json::Map<String, Value> = tools
        .env
        .iter()
        .map(|(name, _)| (name.clone(), json!(format!("${{{name}}}"))))
        .collect();
    json!({"mcpServers":{"rig":{"type":"stdio","command":tools.program,"args":tools.args,"env":env}}})
        .to_string()
}

impl Provider for ClaudeCode {
    fn run(&self, turn: Turn, io: TurnIo) -> BoxFuture<'static, End> {
        let mut cmd = turn.command(&self.program);
        cmd.args(args(&turn)).current_dir(&turn.cwd);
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
            let end = talk(&mut process, &turn, io).await;
            process.finish().await;
            end
        })
    }
}

async fn talk(process: &mut JsonProcess, turn: &Turn, mut io: TurnIo) -> End {
    let hello =
        json!({"type":"control_request","request_id":"init","request":{"subtype":"initialize"}});
    let message = json!({
        "type":"user",
        "message":{"role":"user","content":[{"type":"text","text":turn.prompt}]},
        "parent_tool_use_id":null
    });
    if process.write(&hello).await.is_err() || process.write(&message).await.is_err() {
        // It may still say why it gave up.
        tracing::debug!("claude closed its input early");
    }
    let mut state = State::default();
    let mut answers = FuturesUnordered::new();
    let mut stopping = false;
    loop {
        tokio::select! {
            line = process.next() => {
                let Some(line) = line else {
                    return if stopping { End::Stopped } else { End::Failed(ChatTurnError::Provider) };
                };
                match state.read(&line) {
                    Read::Updates(updates) => {
                        for update in updates {
                            io.send(update).await;
                        }
                    }
                    Read::Ask { id, ask, input } => {
                        let answer = io.ask(id.clone(), ask).await;
                        answers.push(async move { (id, input, answer.await) });
                    }
                    Read::Unsupported { id } => {
                        let reply = json!({"type":"control_response","response":{
                            "subtype":"error","request_id":id,"error":"Not supported by this client"}});
                        let _ = process.write(&reply).await;
                    }
                    Read::End(_) if stopping => return End::Stopped,
                    Read::End(end) => return end,
                }
            }
            Some((id, input, answer)) = answers.next(), if !answers.is_empty() => {
                // No answer: withdrawn, or the turn is ending.
                let Ok(allow) = answer else { continue };
                let response = if allow {
                    json!({"behavior":"allow","updatedInput":input})
                } else {
                    json!({"behavior":"deny","message":"A member of this chat declined this."})
                };
                let _ = process.write(&json!({"type":"control_response","response":{
                    "subtype":"success","request_id":id,"response":response}})).await;
            }
            () = io.stopped(), if !stopping => {
                stopping = true;
                let _ = process.write(&json!({"type":"control_request","request_id":"stop",
                    "request":{"subtype":"interrupt"}})).await;
            }
        }
    }
}

enum Read {
    Updates(Vec<Update>),
    Ask { id: String, ask: Ask, input: Value },
    Unsupported { id: Value },
    End(End),
}

/// What earlier lines said that later ones refer to.
#[derive(Default)]
struct State {
    /// The message now streaming and its block.
    message: String,
    block: u64,
    tools: Vec<ToolUpdate>,
    error: Option<ChatTurnError>,
}

impl State {
    fn read(&mut self, line: &Value) -> Read {
        // A subagent's inner steps are its own; its permission requests come
        // as control requests like any other.
        let top = line["parent_tool_use_id"].is_null();
        let updates = match line["type"].as_str() {
            Some("system") if line["subtype"] == "init" => text(&line["session_id"])
                .map(Update::Session)
                .into_iter()
                .collect(),
            Some("stream_event") if top => self.partial(&line["event"]),
            Some("assistant") if top => self.assistant(line),
            Some("user") if top => self.results(line),
            Some("control_request") => {
                let request = &line["request"];
                match (text(&line["request_id"]), request["subtype"].as_str()) {
                    (Some(id), Some("can_use_tool")) => {
                        return Read::Ask {
                            id,
                            ask: ask(request),
                            input: request["input"].clone(),
                        };
                    }
                    _ => {
                        return Read::Unsupported {
                            id: line["request_id"].clone(),
                        };
                    }
                }
            }
            Some("control_cancel_request") => text(&line["request_id"])
                .map(|id| Update::Withdrawn { id })
                .into_iter()
                .collect(),
            Some("result") => return Read::End(self.end(line)),
            _ => Vec::new(),
        };
        Read::Updates(updates)
    }

    fn partial(&mut self, event: &Value) -> Vec<Update> {
        match event["type"].as_str() {
            Some("message_start") => {
                self.message = text(&event["message"]["id"]).unwrap_or_default();
            }
            Some("content_block_start") => self.block = event["index"].as_u64().unwrap_or(0),
            Some("content_block_delta") if event["delta"]["type"] == "text_delta" => {
                return vec![Update::Text {
                    id: format!("{}:{}", self.message, event["index"].as_u64().unwrap_or(0)),
                    text: text(&event["delta"]["text"]).unwrap_or_default(),
                }];
            }
            _ => {}
        }
        Vec::new()
    }

    /// The CLI sends each finished block as an `assistant` line of its own.
    fn assistant(&mut self, line: &Value) -> Vec<Update> {
        if let Some(error) = line["error"].as_str() {
            // The CLI's own words about a failed request, not the agent's.
            self.error = Some(match error {
                "authentication_failed" | "oauth_org_not_allowed" => ChatTurnError::NotSignedIn,
                "rate_limit" | "billing_error" => ChatTurnError::UsageLimit,
                _ => ChatTurnError::Provider,
            });
            return Vec::new();
        }
        let id = text(&line["message"]["id"]).unwrap_or_default();
        let mut updates = Vec::new();
        for (index, block) in blocks(line).iter().enumerate() {
            match block["type"].as_str() {
                Some("text") => {
                    let at = if id == self.message {
                        self.block + index as u64
                    } else {
                        index as u64
                    };
                    updates.push(Update::Message {
                        id: format!("{id}:{at}"),
                        text: text(&block["text"]).unwrap_or_default(),
                    });
                }
                Some("tool_use") => {
                    let name = text(&block["name"]).unwrap_or_default();
                    let tool = ToolUpdate {
                        id: text(&block["id"]).unwrap_or_default(),
                        title: title(&name, &block["input"]),
                        name,
                        status: ChatToolStatus::Running,
                        output: None,
                    };
                    self.tools.push(tool.clone());
                    updates.push(Update::Tool(tool));
                }
                _ => {}
            }
        }
        updates
    }

    fn results(&mut self, line: &Value) -> Vec<Update> {
        blocks(line)
            .iter()
            .filter(|block| block["type"] == "tool_result")
            .filter_map(|block| {
                let at = self
                    .tools
                    .iter()
                    .position(|t| block["tool_use_id"] == t.id)?;
                let mut tool = self.tools.swap_remove(at);
                tool.status = if block["is_error"] == true {
                    ChatToolStatus::Failed
                } else {
                    ChatToolStatus::Done
                };
                tool.output = Some(match &block["content"] {
                    Value::String(text) => text.clone(),
                    Value::Array(parts) => parts
                        .iter()
                        .map(|part| part["text"].as_str().unwrap_or("[not text]"))
                        .collect::<Vec<_>>()
                        .join("\n"),
                    _ => String::new(),
                });
                Some(Update::Tool(tool))
            })
            .collect()
    }

    fn end(&self, line: &Value) -> End {
        if line["startup_failure_reason"] == "resume_target_not_found" {
            return End::Failed(ChatTurnError::SessionLost);
        }
        if line["is_error"] != true && line["subtype"] == "success" {
            return End::Completed;
        }
        End::Failed(match line["api_error_status"].as_u64() {
            Some(401 | 403) => ChatTurnError::NotSignedIn,
            Some(429) => ChatTurnError::UsageLimit,
            _ if line["api_error"] == "no_credential" => ChatTurnError::NotSignedIn,
            _ => self.error.unwrap_or(ChatTurnError::Provider),
        })
    }
}

fn blocks(line: &Value) -> &[Value] {
    line["message"]["content"]
        .as_array()
        .map_or(&[], Vec::as_slice)
}

/// One line for the list of steps.
fn title(name: &str, input: &Value) -> String {
    [
        "command",
        "file_path",
        "notebook_path",
        "pattern",
        "url",
        "query",
        "description",
    ]
    .iter()
    .find_map(|key| input[key].as_str())
    .unwrap_or(name)
    .to_owned()
}

fn ask(request: &Value) -> Ask {
    let input = &request["input"];
    // A plain command reads best as it is. Any other input is shown whole,
    // so no member allows something they were not shown.
    let only_command = input.as_object().is_some_and(|fields| {
        fields.contains_key("command")
            && fields
                .keys()
                .all(|k| matches!(k.as_str(), "command" | "description"))
    });
    Ask {
        title: text(&request["tool_name"]).unwrap_or_else(|| "Tool".to_owned()),
        detail: match input["command"].as_str() {
            Some(command) if only_command => command.to_owned(),
            _ => pretty(input),
        },
        reason: text(&request["description"])
            .or_else(|| text(&input["description"]))
            .or_else(|| text(&request["decision_reason"])),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_line_names_the_tools_variables_but_not_their_values() {
        let turn = Turn {
            cwd: PathBuf::new(),
            prompt: String::new(),
            model: None,
            session: None,
            home: crate::Home::default(),
            tools: Some(Tools {
                program: "/bin/rig".into(),
                args: vec!["mcp".into()],
                env: vec![("RIG_MCP_TOKEN".into(), "s3cret".into())],
                secrets: Vec::new(),
            }),
        };
        let line = args(&turn).join(" ");
        assert!(
            line.contains(r#""RIG_MCP_TOKEN":"${RIG_MCP_TOKEN}""#),
            "{line}"
        );
        assert!(!line.contains("s3cret"), "{line}");
    }

    #[test]
    fn asks_show_the_whole_input() {
        let plain = ask(&json!({"tool_name":"Bash","input":{"command":"ls","description":"List"}}));
        assert_eq!(
            (plain.detail.as_str(), plain.reason.as_deref()),
            ("ls", Some("List"))
        );
        let odd = ask(&json!({"tool_name":"Bash",
            "input":{"command":"ls","dangerouslyDisableSandbox":true}}));
        assert!(odd.detail.contains("dangerouslyDisableSandbox"));
    }

    #[test]
    fn failures_become_one_of_ours() {
        let end = |line: Value| State::default().end(&line);
        // Both as Claude Code 2.1.358 prints them.
        assert_eq!(
            end(
                json!({"subtype":"success","is_error":true,"api_error":"no_credential",
                "result":"Not logged in · Please run /login"})
            ),
            End::Failed(ChatTurnError::NotSignedIn)
        );
        assert_eq!(
            end(json!({"subtype":"error_during_execution","is_error":true,
                "startup_failure_reason":"resume_target_not_found"})),
            End::Failed(ChatTurnError::SessionLost)
        );
        assert_eq!(
            end(json!({"subtype":"success","is_error":true,"api_error_status":429})),
            End::Failed(ChatTurnError::UsageLimit)
        );
        assert_eq!(
            end(json!({"subtype":"success","is_error":false})),
            End::Completed
        );
    }

    #[test]
    fn a_subagents_steps_are_left_out() {
        let mut state = State::default();
        let line = json!({"type":"assistant","parent_tool_use_id":"toolu_1",
            "message":{"id":"m","content":[{"type":"text","text":"inner"}]}});
        assert!(matches!(state.read(&line), Read::Updates(u) if u.is_empty()));
    }
}
