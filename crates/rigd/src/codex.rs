//! Narrow, connection-owned bridge to Codex app-server's stdio protocol.
//! Raw protocol messages, provider credentials and stderr are not forwarded
//! or logged. The validated login URL is returned only to the local client.
//! Server requests are rejected, never auto-approved.
use rig_proto::methods::{
    CodexAccountResult, CodexEvent, CodexEventParams, CodexModel, CodexModelsResult,
};
use rig_proto::rpc::RpcError;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::process::Stdio;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Mutex, mpsc, oneshot};
use tokio::task::JoinHandle;

const MAX_LINE: u64 = 1024 * 1024;
type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>;

pub struct Codex {
    child: Child,
    input: Arc<Mutex<ChildStdin>>,
    pending: Pending,
    next: AtomicU64,
    reader: JoinHandle<()>,
    threads: Arc<std::sync::Mutex<HashSet<String>>>,
}

impl Codex {
    pub fn running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None)) && !self.reader.is_finished()
    }
    pub async fn start(out: mpsc::Sender<String>) -> Result<Self, RpcError> {
        // Finder starts apps with a minimal PATH. Prefer the user's standard
        // local CLI installation when present; do not execute a login shell.
        let local = std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .map(|home| home.join(".local/bin/codex"));
        let program = local
            .filter(|path| path.is_file())
            .unwrap_or_else(|| "codex".into());
        let mut cmd = Command::new(program);
        cmd.args(["app-server", "--listen", "stdio://"]);
        // Do not propagate parent tool session markers to the subprocess.
        for key in std::env::vars_os().map(|(key, _)| key) {
            if rig_agent::env_matches(&key.to_string_lossy(), &crate::env::agent_env_denylist()) {
                cmd.env_remove(key);
            }
        }
        Self::spawn(cmd, out).await
    }

    async fn spawn(mut cmd: Command, out: mpsc::Sender<String>) -> Result<Self, RpcError> {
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
            emit(&out, "disconnected", None, None).await;
        });
        let client = Self {
            child,
            input,
            pending,
            next: AtomicU64::new(1),
            reader,
            threads,
        };
        client.call("initialize", json!({"clientInfo":{"name":"open_bitrig","title":"OpenBitRig","version":env!("CARGO_PKG_VERSION")}})).await?;
        write_message(&client.input, &json!({"method":"initialized","params":{}})).await?;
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
                });
            }
            cursor = result
                .get("nextCursor")
                .and_then(Value::as_str)
                .map(str::to_owned);
            if cursor.is_none() {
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
        Ok(id)
    }
    pub async fn turn(&self, thread_id: &str, text: &str) -> Result<String, RpcError> {
        let result = self
            .call(
                "turn/start",
                json!({"threadId":thread_id,"input":[{"type":"text","text":text}]}),
            )
            .await?;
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
        Ok(())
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
    };
    let _ = out.send(crate::notification::<CodexEvent>(event)).await;
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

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
    if method=='account/read': result={'account':{'type':'chatgpt','email':'private-fixture@example.invalid'}}
    elif method=='model/list':
        if m['params'].get('cursor') is None: result={'data':[{'model':'fixture-model','displayName':'Fixture','isDefault':True}],'nextCursor':'page-2'}
        else: result={'data':[{'model':'second-model','displayName':'Second'}],'nextCursor':None}
    elif method=='account/login/start': result={'authUrl':'https://chatgpt.com/fixture','loginId':'fake'}
    elif method=='thread/start': result={'thread':{'id':'thread-fixture'}}
    elif method=='turn/start':
        result={'turn':{'id':'turn-fixture'}}
        print(json.dumps({'method':'item/agentMessage/delta','params':{'threadId':'thread-fixture','turnId':'turn-fixture','itemId':'item-first','delta':'fixture-output'}}),flush=True)
        print(json.dumps({'method':'item/agentMessage/delta','params':{'threadId':'thread-fixture','turnId':'turn-fixture','itemId':'item-second','delta':'second-output'}}),flush=True)
        print(json.dumps({'method':'item/agentMessage/delta','params':{'threadId':'thread-fixture','turnId':'turn-fixture','itemId':'invalid secret\nvalue','delta':'third-output'}}),flush=True)
        print(json.dumps({'method':'item/commandExecution/requestApproval','id':'req-1','params':{'threadId':'thread-fixture','turnId':'turn-fixture','command':'secret-command'}}),flush=True)
    elif method=='turn/interrupt':
        print(json.dumps({'method':'turn/completed','params':{'threadId':'thread-fixture','turn':{'id':'turn-fixture','status':'interrupted'}}}),flush=True)
    elif method=='fixture/flood':
        for n in range(100):
            print(json.dumps({'method':'item/agentMessage/delta','params':{'threadId':'thread-fixture','turnId':'turn-fixture','delta':'x'*100000}}),flush=True)
    print(json.dumps({'id':m['id'],'result':result}),flush=True)
    if method=='fixture/exit': break
"#;

    #[tokio::test]
    async fn fixture_streams_and_sanitizes_without_provider_access() {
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
        assert_eq!(client.login().await.unwrap(), "https://chatgpt.com/fixture");
        assert_eq!(
            client.thread("/fixture", None).await.unwrap(),
            "thread-fixture"
        );
        assert_eq!(
            client.turn("thread-fixture", "test").await.unwrap(),
            "turn-fixture"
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
