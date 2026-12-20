//! Narrow, connection-owned bridge to Codex app-server's stdio protocol.
//! Raw protocol messages, provider credentials and stderr are not forwarded
//! or logged. The validated login URL is returned only to the local client.
//! Command and file approval requests are rejected, never auto-approved.
use rig_proto::methods::{
    CodexAccountResult, CodexEvent, CodexEventParams, CodexInputOption, CodexInputQuestion,
    CodexModel, CodexModelsResult, CodexUserInput, CodexUserInputResponse,
};
use rig_proto::rpc::RpcError;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::process::Stdio;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Mutex, mpsc, oneshot};
use tokio::task::JoinHandle;

const MAX_LINE: u64 = 1024 * 1024;
type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>;
struct InputRequest {
    id: Value,
    thread: String,
    turn: String,
    questions: HashSet<String>,
}
type Inputs = Arc<Mutex<HashMap<String, InputRequest>>>;
pub struct Codex {
    child: Child,
    input: Arc<Mutex<ChildStdin>>,
    pending: Pending,
    next: AtomicU64,
    reader: JoinHandle<()>,
    threads: Arc<std::sync::Mutex<HashSet<String>>>,
    inputs: Inputs,
    out: mpsc::Sender<String>,
    model_efforts: std::sync::Mutex<HashMap<String, HashSet<String>>>,
    thread_models: std::sync::Mutex<HashMap<String, String>>,
    plan: bool,
}

impl Codex {
    pub fn running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None)) && !self.reader.is_finished()
    }
    pub async fn start(out: mpsc::Sender<String>) -> Result<Self, RpcError> {
        // Finder starts apps with a minimal PATH. Prefer the user's standard
        // local CLI installation when present; do not execute a login shell.
        let make_command = || {
            let mut cmd = Command::new(crate::providers::preferred_program("codex"));
            cmd.args(["app-server", "--listen", "stdio://"]);
            for key in std::env::vars_os().map(|(key, _)| key) {
                if rig_agent::env_matches(&key.to_string_lossy(), &crate::env::agent_env_denylist())
                {
                    cmd.env_remove(key);
                }
            }
            cmd
        };
        match Self::spawn_mode(make_command(), out.clone(), true).await {
            Ok(client) => Ok(client),
            Err(_) => Self::spawn_mode(make_command(), out, false).await,
        }
    }

    #[cfg(all(test, unix))]
    async fn spawn(cmd: Command, out: mpsc::Sender<String>) -> Result<Self, RpcError> {
        Self::spawn_mode(cmd, out, true).await
    }

    async fn spawn_mode(
        mut cmd: Command,
        out: mpsc::Sender<String>,
        experimental: bool,
    ) -> Result<Self, RpcError> {
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = cmd.spawn().map_err(|_| {
            RpcError::failed("Codex could not be started. Install Codex CLI and try again.")
        })?;
        let input = Arc::new(Mutex::new(
            child
                .stdin
                .take()
                .ok_or_else(|| RpcError::failed("Codex input unavailable"))?,
        ));
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| RpcError::failed("Codex output unavailable"))?;
        let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
        let task_pending = Arc::clone(&pending);
        let task_input = Arc::clone(&input);
        let threads = Arc::new(std::sync::Mutex::new(HashSet::<String>::new()));
        let task_threads = Arc::clone(&threads);
        let inputs: Inputs = Arc::new(Mutex::new(HashMap::new()));
        let task_inputs = Arc::clone(&inputs);
        let next_input = Arc::new(AtomicU64::new(1));
        let client_out = out.clone();
        let initialized = Arc::new(AtomicBool::new(false));
        let reader_initialized = Arc::clone(&initialized);
        let reader = tokio::spawn(async move {
            let mut reader = BufReader::new(stdout);
            loop {
                if out.is_closed() {
                    break;
                }
                let mut line = Vec::new();
                let result = (&mut reader)
                    .take(MAX_LINE + 1)
                    .read_until(b'\n', &mut line)
                    .await;
                if !matches!(result, Ok(n) if n > 0 && (n as u64) <= MAX_LINE) {
                    break;
                }
                let Ok(msg) = serde_json::from_slice::<Value>(&line) else {
                    continue;
                };
                if let Some(method) = msg.get("method").and_then(Value::as_str) {
                    if let Some(id) = msg.get("id") {
                        if method == "item/tool/requestUserInput"
                            && belongs_to_thread(msg.get("params"), &task_threads)
                            && handle_user_input(
                                id,
                                msg.get("params"),
                                &task_inputs,
                                &task_input,
                                &out,
                                &next_input,
                            )
                            .await
                        {
                            continue;
                        }
                        // An unanswered approval hangs the run. Decline known
                        // approval requests; reject all other server requests.
                        let approval = matches!(
                            method,
                            "item/commandExecution/requestApproval"
                                | "item/fileChange/requestApproval"
                        );
                        let reply = if approval {
                            json!({"id":id,"result":{"decision":"decline"}})
                        } else {
                            json!({"id":id,"error":{"code":-32601,"message":"Unsupported client request"}})
                        };
                        let _ = write_message(&task_input, &reply).await;
                        if belongs_to_thread(msg.get("params"), &task_threads) {
                            emit(
                                &out,
                                if approval {
                                    "approval_required"
                                } else {
                                    "unsupported_request"
                                },
                                msg.get("params"),
                                None,
                            )
                            .await;
                        }
                    } else {
                        let params = msg.get("params");
                        match method {
                            "serverRequest/resolved"
                                if belongs_to_thread(params, &task_threads) =>
                            {
                                if let Some(p) = params
                                    && let (Some(thread), Some(server_id)) = (
                                        p.get("threadId").and_then(Value::as_str),
                                        p.get("requestId"),
                                    )
                                {
                                    let public_id = {
                                        let entries = task_inputs.lock().await;
                                        entries
                                            .iter()
                                            .find(|(_, request)| {
                                                request.thread == thread && request.id == *server_id
                                            })
                                            .map(|(id, _)| id.clone())
                                    };
                                    if let Some(id) = public_id {
                                        remove_input(&task_inputs, &out, &id).await;
                                    }
                                }
                            }
                            "item/agentMessage/delta"
                                if belongs_to_thread(params, &task_threads) =>
                            {
                                emit(
                                    &out,
                                    "delta",
                                    params,
                                    params.and_then(|p| p.get("delta")).and_then(Value::as_str),
                                )
                                .await
                            }
                            "turn/completed" if belongs_to_thread(params, &task_threads) => {
                                if let (Some(thread), Some(turn)) = (
                                    params
                                        .and_then(|p| p.get("threadId"))
                                        .and_then(Value::as_str),
                                    params
                                        .and_then(|p| p.pointer("/turn/id"))
                                        .and_then(Value::as_str),
                                ) {
                                    remove_turn_inputs(&task_inputs, &out, thread, turn).await;
                                }
                                let status = params
                                    .and_then(|p| p.pointer("/turn/status"))
                                    .and_then(Value::as_str);
                                emit(
                                    &out,
                                    match status {
                                        Some("completed") => "completed",
                                        Some("interrupted") => "interrupted",
                                        _ => "failed",
                                    },
                                    params,
                                    None,
                                )
                                .await;
                            }
                            "account/login/completed" => {
                                let success = params
                                    .and_then(|p| p.get("success"))
                                    .and_then(Value::as_bool)
                                    == Some(true);
                                emit(
                                    &out,
                                    if success {
                                        "login_completed"
                                    } else {
                                        "login_failed"
                                    },
                                    None,
                                    None,
                                )
                                .await;
                            }
                            _ => {}
                        }
                    }
                } else if let Some(id) = msg.get("id").and_then(Value::as_u64)
                    && let Some(sender) = task_pending.lock().await.remove(&id)
                {
                    let _ = sender.send(msg);
                }
            }
            task_pending.lock().await.clear();
            if reader_initialized.load(Ordering::Acquire) {
                emit(&out, "disconnected", None, None).await;
            }
        });
        let mut client = Self {
            child,
            input,
            pending,
            next: AtomicU64::new(1),
            reader,
            threads,
            inputs,
            out: client_out,
            model_efforts: std::sync::Mutex::new(HashMap::new()),
            thread_models: std::sync::Mutex::new(HashMap::new()),
            plan: false,
        };
        let info =
            json!({"name":"open_bitrig","title":"OpenBitRig","version":env!("CARGO_PKG_VERSION")});
        let params = if experimental {
            json!({"clientInfo":info,"capabilities":{"experimentalApi":true}})
        } else {
            json!({"clientInfo":info})
        };
        client.call("initialize", params).await?;
        write_message(&client.input, &json!({"method":"initialized","params":{}})).await?;
        initialized.store(true, Ordering::Release);
        if experimental {
            client.plan = client
                .call("collaborationMode/list", json!({}))
                .await
                .ok()
                .and_then(|value| value.get("data").and_then(Value::as_array).cloned())
                .is_some_and(|items| {
                    items
                        .iter()
                        .any(|item| item.get("mode").and_then(Value::as_str) == Some("plan"))
                });
        }
        Ok(client)
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (send, recv) = oneshot::channel();
        self.pending.lock().await.insert(id, send);
        if write_message(
            &self.input,
            &json!({"id":id,"method":method,"params":params}),
        )
        .await
        .is_err()
        {
            self.pending.lock().await.remove(&id);
            return Err(RpcError::failed("Codex connection closed"));
        }
        let reply = tokio::time::timeout(Duration::from_secs(15), recv).await;
        self.pending.lock().await.remove(&id);
        let msg = reply
            .map_err(|_| RpcError::failed("Codex did not respond"))?
            .map_err(|_| RpcError::failed("Codex connection closed"))?;
        if msg.get("error").is_some() {
            return Err(RpcError::failed(
                "Codex request failed; check CLI authentication and version",
            ));
        }
        msg.get("result")
            .cloned()
            .ok_or_else(|| RpcError::failed("Invalid Codex response"))
    }

    pub async fn account(&self) -> Result<CodexAccountResult, RpcError> {
        let result = self
            .call("account/read", json!({"refreshToken":false}))
            .await?;
        let account = result.get("account").filter(|v| !v.is_null());
        let auth_mode = account
            .and_then(|a| a.get("type"))
            .and_then(Value::as_str)
            .filter(|s| {
                matches!(
                    *s,
                    "chatgpt" | "apiKey" | "amazonBedrock" | "chatgptAuthTokens"
                )
            })
            .map(str::to_owned);
        Ok(CodexAccountResult {
            authenticated: account.is_some(),
            auth_mode,
        })
    }

    pub async fn login(&self) -> Result<String, RpcError> {
        let result = self
            .call("account/login/start", json!({"type":"chatgpt"}))
            .await?;
        let url = result
            .get("authUrl")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::failed("Invalid Codex login response"))?;
        let parsed: axum::http::Uri = url
            .parse()
            .map_err(|_| RpcError::failed("Invalid Codex login URL"))?;
        if parsed.scheme_str() != Some("https")
            || parsed.port_u16().is_some_and(|port| port != 443)
            || !matches!(parsed.host(), Some("chatgpt.com" | "auth.openai.com"))
        {
            return Err(RpcError::failed("Untrusted Codex login URL"));
        }
        Ok(url.to_owned())
    }

    pub async fn models(&self) -> Result<CodexModelsResult, RpcError> {
        let mut models = Vec::new();
        let mut default_model = None;
        let mut cursor: Option<String> = None;
        for _ in 0..10 {
            let result = self
                .call(
                    "model/list",
                    json!({"limit":100,"includeHidden":false,"cursor":cursor}),
                )
                .await?;
            let data = result
                .get("data")
                .and_then(Value::as_array)
                .ok_or_else(|| RpcError::failed("Invalid Codex model list"))?;
            for item in data {
                let Some(id) = item.get("model").and_then(Value::as_str) else {
                    continue;
                };
                let name = item
                    .get("displayName")
                    .and_then(Value::as_str)
                    .unwrap_or(id);
                if item.get("isDefault").and_then(Value::as_bool) == Some(true) {
                    default_model = Some(id.to_owned());
                }
                models.push(CodexModel {
                    id: id.to_owned(),
                    display_name: name.to_owned(),
                    supported_reasoning_efforts: item
                        .get("supportedReasoningEfforts")
                        .and_then(Value::as_array)
                        .map(|values| {
                            values
                                .iter()
                                .filter_map(|effort| {
                                    effort.get("reasoningEffort").and_then(Value::as_str)
                                })
                                .filter(|effort| !effort.is_empty() && effort.len() <= 64)
                                .map(str::to_owned)
                                .collect()
                        }),
                    default_reasoning_effort: item
                        .get("defaultReasoningEffort")
                        .and_then(Value::as_str)
                        .filter(|effort| !effort.is_empty() && effort.len() <= 64)
                        .map(str::to_owned),
                });
            }
            cursor = result
                .get("nextCursor")
                .and_then(Value::as_str)
                .map(str::to_owned);
            if cursor.is_none() {
                *self.model_efforts.lock().unwrap_or_else(|p| p.into_inner()) = models
                    .iter()
                    .map(|model| {
                        (
                            model.id.clone(),
                            model
                                .supported_reasoning_efforts
                                .iter()
                                .flatten()
                                .cloned()
                                .collect(),
                        )
                    })
                    .collect();
                return Ok(CodexModelsResult {
                    models,
                    default_model,
                });
            }
        }
        Err(RpcError::failed("Codex model list exceeds the page limit"))
    }

    pub async fn thread(&self, cwd: &str, model: Option<&str>) -> Result<String, RpcError> {
        let result = self.call("thread/start", json!({"cwd":cwd,"model":model,"approvalPolicy":"on-request","sandbox":"workspace-write"})).await?;
        let id = result
            .pointer("/thread/id")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| RpcError::failed("Invalid Codex thread response"))?;
        self.threads
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(id.clone());
        if let Some(model) = model {
            self.thread_models
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(id.clone(), model.to_owned());
        }
        Ok(id)
    }
    pub async fn turn(
        &self,
        thread_id: &str,
        text: &str,
        effort: Option<&str>,
        plan: Option<bool>,
    ) -> Result<String, RpcError> {
        if let Some(effort) = effort {
            let model = self
                .thread_models
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(thread_id)
                .cloned();
            let allowed = model
                .as_ref()
                .and_then(|model| {
                    self.model_efforts
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .get(model)
                        .map(|values| values.contains(effort))
                })
                .unwrap_or(false);
            if !allowed {
                return Err(RpcError::invalid_params(
                    "Reasoning effort is not available for this model",
                ));
            }
        }
        let mut params = json!({"threadId":thread_id,"input":[{"type":"text","text":text}]});
        if let Some(effort) = effort {
            params["effort"] = json!(effort);
        }
        if let Some(plan) = plan {
            if !self.plan {
                return Err(RpcError::invalid_params("Plan mode is unavailable"));
            }
            let model = self
                .thread_models
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(thread_id)
                .cloned()
                .ok_or_else(|| RpcError::invalid_params("Select a model"))?;
            params["collaborationMode"] = json!({"mode": if plan {"plan"} else {"default"}, "settings":{"model":model,"reasoning_effort":effort,"developer_instructions":null}});
        }
        let result = self.call("turn/start", params).await?;
        result
            .pointer("/turn/id")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| RpcError::failed("Invalid Codex turn response"))
    }
    pub async fn cancel(&self, thread_id: &str, turn_id: &str) -> Result<(), RpcError> {
        self.call(
            "turn/interrupt",
            json!({"threadId":thread_id,"turnId":turn_id}),
        )
        .await?;
        remove_turn_inputs(&self.inputs, &self.out, thread_id, turn_id).await;
        Ok(())
    }
    pub async fn respond(&self, response: CodexUserInputResponse) -> Result<(), RpcError> {
        let mut pending = self.inputs.lock().await;
        let request = pending
            .get(&response.request_id)
            .ok_or_else(|| RpcError::invalid_params("Question is no longer available"))?;
        if request.thread != response.thread_id
            || request.turn != response.turn_id
            || response.answers.len() != request.questions.len()
            || response.answers.iter().any(|(id, answers)| {
                !request.questions.contains(id)
                    || answers.is_empty()
                    || answers.len() > 8
                    || answers
                        .iter()
                        .any(|answer| answer.is_empty() || answer.len() > 8192)
            })
        {
            return Err(RpcError::invalid_params("Invalid answers"));
        }
        let request = pending.remove(&response.request_id).expect("checked above");
        drop(pending);
        let answers: serde_json::Map<String, Value> = response
            .answers
            .into_iter()
            .map(|(id, answers)| (id, json!({"answers": answers})))
            .collect();
        write_message(
            &self.input,
            &json!({"id":request.id,"result":{"answers":answers}}),
        )
        .await
    }
    pub fn supports_plan(&self) -> bool {
        self.plan
    }
}
fn bounded(value: Option<&Value>, max: usize) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= max)
        .map(str::to_owned)
}

fn bounded_display(value: Option<&Value>, max: usize) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|s| s.len() <= max)
        .map(str::to_owned)
}

async fn handle_user_input(
    id: &Value,
    params: Option<&Value>,
    pending: &Inputs,
    input: &Arc<Mutex<ChildStdin>>,
    out: &mpsc::Sender<String>,
    next: &AtomicU64,
) -> bool {
    let Some(p) = params else {
        return false;
    };
    let (Some(thread), Some(turn), Some(raw)) = (
        bounded(p.get("threadId"), 128),
        bounded(p.get("turnId"), 128),
        p.get("questions").and_then(Value::as_array),
    ) else {
        return false;
    };
    if raw.is_empty()
        || raw.len() > 5
        || !(id.as_str().is_some_and(|s| s.len() <= 128)
            || id.as_i64().is_some()
            || id.as_u64().is_some())
    {
        return false;
    }
    let mut questions = Vec::new();
    let mut ids = HashSet::new();
    for q in raw {
        let (Some(qid), Some(header), Some(question)) = (
            bounded(q.get("id"), 128),
            bounded_display(q.get("header"), 256),
            bounded(q.get("question"), 4096),
        ) else {
            return false;
        };
        if matches!(qid.as_str(), "__proto__" | "constructor" | "prototype")
            || !qid
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            || !ids.insert(qid.clone())
        {
            return false;
        }
        let options = match q.get("options") {
            None | Some(Value::Null) => None,
            Some(Value::Array(options)) if options.len() <= 10 => {
                let mut result = Vec::new();
                for option in options {
                    let (Some(label), Some(description)) = (
                        bounded(option.get("label"), 256),
                        bounded_display(option.get("description"), 2048),
                    ) else {
                        return false;
                    };
                    result.push(CodexInputOption { label, description });
                }
                Some(result)
            }
            _ => return false,
        };
        questions.push(CodexInputQuestion {
            id: qid,
            header,
            question,
            options,
            is_other: q.get("isOther").and_then(Value::as_bool).unwrap_or(false),
            is_secret: q.get("isSecret").and_then(Value::as_bool).unwrap_or(false),
        });
    }
    let request_id = format!("input-{}", next.fetch_add(1, Ordering::Relaxed));
    let mut entries = pending.lock().await;
    if entries.len() >= 8 {
        return false;
    }
    entries.insert(
        request_id.clone(),
        InputRequest {
            id: id.clone(),
            thread: thread.clone(),
            turn: turn.clone(),
            questions: ids,
        },
    );
    drop(entries);
    let event = CodexEventParams {
        kind: "user_input".into(),
        thread_id: Some(thread),
        turn_id: Some(turn),
        item_id: None,
        text: None,
        user_input: Some(CodexUserInput {
            request_id: request_id.clone(),
            questions,
        }),
    };
    let _ = out.send(crate::notification::<CodexEvent>(event)).await;
    let pending = Arc::clone(pending);
    let input = Arc::clone(input);
    let out = out.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(300)).await;
        let request = pending.lock().await.remove(&request_id);
        if let Some(request) = request {
            let _ = write_message(&input, &json!({"id":request.id,"error":{"code":-32000,"message":"Input request timed out"}})).await;
            emit_input_closed(&out, &request_id, &request).await;
        }
    });
    true
}

async fn emit_input_closed(out: &mpsc::Sender<String>, id: &str, request: &InputRequest) {
    let event = CodexEventParams {
        kind: "user_input_closed".into(),
        thread_id: Some(request.thread.clone()),
        turn_id: Some(request.turn.clone()),
        item_id: None,
        text: None,
        user_input: Some(CodexUserInput {
            request_id: id.to_owned(),
            questions: Vec::new(),
        }),
    };
    let _ = out.send(crate::notification::<CodexEvent>(event)).await;
}

async fn remove_input(pending: &Inputs, out: &mpsc::Sender<String>, id: &str) {
    let request = pending.lock().await.remove(id);
    if let Some(request) = request {
        emit_input_closed(out, id, &request).await;
    }
}

async fn remove_turn_inputs(
    pending: &Inputs,
    out: &mpsc::Sender<String>,
    thread: &str,
    turn: &str,
) {
    let ids: Vec<String> = pending
        .lock()
        .await
        .iter()
        .filter(|(_, request)| request.thread == thread && request.turn == turn)
        .map(|(id, _)| id.clone())
        .collect();
    for id in ids {
        remove_input(pending, out, &id).await;
    }
}

fn belongs_to_thread(params: Option<&Value>, threads: &std::sync::Mutex<HashSet<String>>) -> bool {
    let Some(id) = params
        .and_then(|p| p.get("threadId"))
        .and_then(Value::as_str)
    else {
        return false;
    };
    threads
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .contains(id)
}
impl Drop for Codex {
    fn drop(&mut self) {
        self.reader.abort();
        let _ = self.child.start_kill();
    }
}

async fn write_message(input: &Mutex<ChildStdin>, msg: &Value) -> Result<(), RpcError> {
    let mut bytes =
        serde_json::to_vec(msg).map_err(|_| RpcError::internal("Cannot encode Codex request"))?;
    bytes.push(b'\n');
    input
        .lock()
        .await
        .write_all(&bytes)
        .await
        .map_err(|_| RpcError::failed("Codex connection closed"))
}
async fn emit(out: &mpsc::Sender<String>, kind: &str, params: Option<&Value>, text: Option<&str>) {
    let field = |name| {
        params
            .and_then(|p| p.get(name))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    let turn_id = field("turnId").or_else(|| {
        params
            .and_then(|p| p.pointer("/turn/id"))
            .and_then(Value::as_str)
            .map(str::to_owned)
    });
    let event = CodexEventParams {
        kind: kind.into(),
        thread_id: field("threadId"),
        turn_id,
        item_id: (kind == "delta")
            .then(|| field("itemId"))
            .flatten()
            .filter(|id| {
                !id.is_empty()
                    && id.len() <= 128
                    && id.bytes().all(|b| {
                        b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':')
                    })
            }),
        text: text.map(str::to_owned),
        user_input: None,
    };
    let _ = out.send(crate::notification::<CodexEvent>(event)).await;
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn old_server_restarts_without_experimental_handshake() {
        const OLD: &str = r#"
import sys,json
for line in sys.stdin:
 m=json.loads(line)
 if m.get('method')=='initialize':
  if m['params'].get('capabilities'):
   print(json.dumps({'id':m['id'],'error':{'code':-32602,'message':'unsupported'}}),flush=True); sys.exit(0)
  print(json.dumps({'id':m['id'],'result':{}}),flush=True)
"#;
        let make = || {
            let mut c = Command::new("/usr/bin/python3");
            c.env_clear().args(["-u", "-c", OLD]);
            c
        };
        let (out, mut events) = mpsc::channel(8);
        assert!(Codex::spawn_mode(make(), out.clone(), true).await.is_err());
        let client = Codex::spawn_mode(make(), out, false).await.unwrap();
        assert!(!client.supports_plan());
        assert!(events.try_recv().is_err());
    }

    // This subprocess is a deterministic protocol fixture, not Codex. It has
    // no inherited environment, network calls, or credentials.
    const FIXTURE: &str = r#"
import sys,json
for line in sys.stdin:
    m=json.loads(line)
    method=m.get('method')
    if method=='initialized': continue
    if method is None:
        if m.get('id') == 'req-1' and m.get('result',{}).get('decision') != 'decline': sys.exit(5)
        continue
    result={}
    if method=='collaborationMode/list': result={'data':[{'name':'Plan','mode':'plan'}]}
    elif method=='account/read': result={'account':{'type':'chatgpt','email':'private-fixture@example.invalid'}}
    elif method=='model/list':
        if m['params'].get('cursor') is None: result={'data':[{'model':'fixture-model','displayName':'Fixture','isDefault':True,'supportedReasoningEfforts':[{'reasoningEffort':'low','description':'Fast'},{'reasoningEffort':'high','description':'Deep'}],'defaultReasoningEffort':'high'}],'nextCursor':'page-2'}
        else: result={'data':[{'model':'second-model','displayName':'Second'}],'nextCursor':None}
    elif method=='account/login/start': result={'authUrl':'https://chatgpt.com/fixture','loginId':'fake'}
    elif method=='thread/start': result={'thread':{'id':'thread-fixture'}}
    elif method=='turn/start':
        if m['params'].get('effort') not in (None, 'low'): sys.exit(8)
        mode=m['params'].get('collaborationMode')
        if mode and (mode.get('mode')!='plan' or mode['settings'].get('model')!='fixture-model' or mode['settings'].get('reasoning_effort')!='low' or mode['settings'].get('developer_instructions') is not None): sys.exit(9)
        result={'turn':{'id':'turn-fixture'}}
        print(json.dumps({'method':'item/agentMessage/delta','params':{'threadId':'thread-fixture','turnId':'turn-fixture','itemId':'item-first','delta':'fixture-output'}}),flush=True)
        print(json.dumps({'method':'item/agentMessage/delta','params':{'threadId':'thread-fixture','turnId':'turn-fixture','itemId':'item-second','delta':'second-output'}}),flush=True)
        print(json.dumps({'method':'item/agentMessage/delta','params':{'threadId':'thread-fixture','turnId':'turn-fixture','itemId':'invalid secret\nvalue','delta':'third-output'}}),flush=True)
        print(json.dumps({'method':'item/commandExecution/requestApproval','id':'req-1','params':{'threadId':'thread-fixture','turnId':'turn-fixture','command':'secret-command'}}),flush=True)
    elif method=='turn/interrupt':
        print(json.dumps({'method':'turn/completed','params':{'threadId':'thread-fixture','turn':{'id':'turn-fixture','status':'interrupted'}}}),flush=True)
    elif method=='fixture/questions':
        q={'id':'topic','header':'','question':'Which option?','options':[{'label':'A','description':''}],'isSecret':True,'isOther':True}
        for req in ('question-1','question-2'):
            print(json.dumps({'id':req,'method':'item/tool/requestUserInput','params':{'threadId':'thread-fixture','turnId':'turn-fixture','questions':[q]}}),flush=True)
        q['id']='__proto__'
        print(json.dumps({'id':'question-hostile','method':'item/tool/requestUserInput','params':{'threadId':'thread-fixture','turnId':'turn-fixture','questions':[q]}}),flush=True)
    elif method=='fixture/resolve':
        print(json.dumps({'method':'serverRequest/resolved','params':{'threadId':'thread-fixture','requestId':'question-2'}}),flush=True)
    elif method=='fixture/flood':
        for n in range(100):
            print(json.dumps({'method':'item/agentMessage/delta','params':{'threadId':'thread-fixture','turnId':'turn-fixture','delta':'x'*100000}}),flush=True)
    print(json.dumps({'id':m['id'],'result':result}),flush=True)
    if method=='fixture/exit': break
"#;

    #[tokio::test]
    async fn user_questions_are_bound_to_their_thread_and_turn() {
        let mut command = Command::new("/usr/bin/python3");
        command.env_clear().args(["-u", "-c", FIXTURE]);
        let (out, mut events) = mpsc::channel(8);
        let client = Codex::spawn(command, out).await.unwrap();
        assert!(client.supports_plan());
        client.thread("/fixture", None).await.unwrap();
        client.call("fixture/questions", json!({})).await.unwrap();
        let first: Value = serde_json::from_str(&events.recv().await.unwrap()).unwrap();
        let second: Value = serde_json::from_str(&events.recv().await.unwrap()).unwrap();
        let hostile = events.recv().await.unwrap();
        assert!(hostile.contains("unsupported_request"));
        assert!(!hostile.contains("__proto__"));
        assert_eq!(first["params"]["kind"], "user_input");
        assert_eq!(first["params"]["user_input"]["questions"][0]["header"], "");
        assert_eq!(
            first["params"]["user_input"]["questions"][0]["options"][0]["description"],
            ""
        );
        assert_eq!(
            first["params"]["user_input"]["questions"][0]["is_secret"],
            true
        );
        let first_id = first["params"]["user_input"]["request_id"]
            .as_str()
            .unwrap();
        let second_id = second["params"]["user_input"]["request_id"]
            .as_str()
            .unwrap();
        let response = |request_id: &str, thread: &str, turn: &str| CodexUserInputResponse {
            request_id: request_id.into(),
            thread_id: thread.into(),
            turn_id: turn.into(),
            answers: HashMap::from([("topic".into(), vec!["private-answer".into()])]),
        };
        assert!(
            client
                .respond(response(first_id, "wrong", "turn-fixture"))
                .await
                .is_err()
        );
        assert!(
            client
                .respond(response(first_id, "thread-fixture", "wrong"))
                .await
                .is_err()
        );
        client
            .respond(response(first_id, "thread-fixture", "turn-fixture"))
            .await
            .unwrap();
        assert!(
            client
                .respond(response(first_id, "thread-fixture", "turn-fixture"))
                .await
                .is_err()
        );
        client.call("fixture/resolve", json!({})).await.unwrap();
        let closed = events.recv().await.unwrap();
        assert!(!closed.contains("private-answer"));
        let closed: Value = serde_json::from_str(&closed).unwrap();
        assert_eq!(closed["params"]["kind"], "user_input_closed");
        assert_eq!(closed["params"]["user_input"]["request_id"], second_id);
        assert!(
            client
                .respond(response(second_id, "thread-fixture", "turn-fixture"))
                .await
                .is_err()
        );

        client.call("fixture/questions", json!({})).await.unwrap();
        let cancelled: Value = serde_json::from_str(&events.recv().await.unwrap()).unwrap();
        let cancelled_id = cancelled["params"]["user_input"]["request_id"]
            .as_str()
            .unwrap();
        let _ = events.recv().await.unwrap(); // Second concurrent question.
        let _ = events.recv().await.unwrap(); // Invalid question rejected.
        client
            .cancel("thread-fixture", "turn-fixture")
            .await
            .unwrap();
        assert!(
            client
                .respond(response(cancelled_id, "thread-fixture", "turn-fixture"))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn fixture_streams_and_sanitizes_without_provider_access() {
        let legacy: rig_proto::methods::CodexTurnParams =
            serde_json::from_value(json!({"thread_id":"thread-fixture","text":"hello"})).unwrap();
        assert!(legacy.effort.is_none());
        let mut command = Command::new("/usr/bin/python3");
        command.env_clear().args(["-u", "-c", FIXTURE]);
        let (out, mut events) = mpsc::channel(8);
        let client = Codex::spawn(command, out).await.unwrap();
        let account = client.account().await.unwrap();
        assert!(account.authenticated);
        assert_eq!(account.auth_mode.as_deref(), Some("chatgpt"));
        assert!(
            !serde_json::to_string(&account)
                .unwrap()
                .contains("private-fixture")
        );
        let models = client.models().await.unwrap();
        assert_eq!(models.default_model.as_deref(), Some("fixture-model"));
        assert_eq!(models.models.len(), 2);
        assert_eq!(
            models.models[0].supported_reasoning_efforts.as_deref(),
            Some(["low".to_owned(), "high".to_owned()].as_slice())
        );
        assert_eq!(
            models.models[0].default_reasoning_effort.as_deref(),
            Some("high")
        );
        assert!(models.models[1].supported_reasoning_efforts.is_none());
        assert_eq!(client.login().await.unwrap(), "https://chatgpt.com/fixture");
        assert_eq!(
            client
                .thread("/fixture", Some("fixture-model"))
                .await
                .unwrap(),
            "thread-fixture"
        );
        assert_eq!(
            client
                .turn("thread-fixture", "test", Some("low"), Some(true))
                .await
                .unwrap(),
            "turn-fixture"
        );
        assert!(
            client
                .turn("thread-fixture", "test", Some("unsupported"), None)
                .await
                .is_err()
        );
        client
            .cancel("thread-fixture", "turn-fixture")
            .await
            .unwrap();
        let mut observed = Vec::new();
        for _ in 0..5 {
            let e = tokio::time::timeout(Duration::from_secs(2), events.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(!e.contains("secret-command"));
            observed.push(e);
        }
        assert!(observed.iter().any(|e| e.contains("fixture-output")));
        let deltas: Vec<Value> = observed
            .iter()
            .filter_map(|event| {
                let parsed: Value = serde_json::from_str(event).unwrap();
                (parsed["params"]["kind"] == "delta").then_some(parsed)
            })
            .collect();
        assert_eq!(deltas[0]["params"]["item_id"], "item-first");
        assert_eq!(deltas[1]["params"]["item_id"], "item-second");
        assert!(deltas[2]["params"].get("item_id").is_none());
        assert!(!observed.iter().any(|e| e.contains("invalid secret")));
        assert!(observed.iter().any(|e| e.contains("approval_required")));
        assert!(observed.iter().any(|e| e.contains("interrupted")));
        client.call("fixture/exit", json!({})).await.unwrap();
        let disconnected = tokio::time::timeout(Duration::from_secs(2), events.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(disconnected.contains("disconnected"));
    }

    #[tokio::test]
    async fn slow_client_backpressures_and_large_stream_remains_complete() {
        let mut command = Command::new("/usr/bin/python3");
        command.env_clear().args(["-u", "-c", FIXTURE]);
        let (out, mut events) = mpsc::channel(8);
        let client = Arc::new(Codex::spawn(command, out).await.unwrap());
        client.thread("/fixture", None).await.unwrap();
        let task_client = Arc::clone(&client);
        let flood = tokio::spawn(async move { task_client.call("fixture/flood", json!({})).await });
        tokio::time::timeout(Duration::from_secs(5), async {
            while events.len() < 8 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("bounded queue should fill");
        assert!(
            !flood.is_finished(),
            "the producer must wait for the slow consumer"
        );
        for _ in 0..100 {
            let event = tokio::time::timeout(Duration::from_secs(5), events.recv())
                .await
                .unwrap()
                .unwrap();
            let parsed: Value = serde_json::from_str(&event).unwrap();
            assert_eq!(parsed["params"]["text"].as_str().unwrap().len(), 100_000);
        }
        tokio::time::timeout(Duration::from_secs(5), flood)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }
}
