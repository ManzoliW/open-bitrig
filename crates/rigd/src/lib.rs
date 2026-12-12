//! The `rigd` server: one WebSocket endpoint at `/rpc` speaking JSON-RPC 2.0,
//! and the web UI at `/`.
//!
//! Every connection must authenticate first: its first message is an `auth`
//! request with a token `rigd` accepts. Anything else gets an `unauthorized`
//! error and the socket is closed. See docs/PRD.md » Protocol and API.

use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::State;
use axum::extract::ws::{CloseFrame, Message as WsMessage, Utf8Bytes, WebSocket, WebSocketUpgrade};
use axum::response::Response as HttpResponse;
use axum::routing::get;
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use futures_util::{SinkExt, StreamExt};
use rig_agent::Event;
use rig_core::auth::TokenStore;
use rig_core::projects::{ProjectStore, ProjectsError};
use rig_core::worktree;
use rig_proto::methods::{
    AgentAttach, AgentAttachResult, AgentDetach, AgentExit, AgentExitParams, AgentIdParams,
    AgentInput, AgentInputParams, AgentKill, AgentList, AgentOutput, AgentOutputParams,
    AgentResize, AgentResizeParams, AgentSpawn, AgentSpawnParams, Auth, AuthParams, AuthResult,
    Method, NodeInfo, NodeInfoMethod, NotificationMethod, Project, ProjectClose, ProjectList,
    ProjectOpen, ProjectPathParams,
};
use rig_proto::rpc::{Message, Notification, Request, Response, RpcError};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;

pub mod agents;
pub mod env;
pub mod ui;

use agents::Agents;

/// How long a new connection has to send `auth`.
pub const AUTH_TIMEOUT: Duration = Duration::from_secs(10);

/// WebSocket close code for a policy violation (RFC 6455 §7.4.1).
const CLOSE_POLICY: u16 = 1008;

/// What every connection handler shares.
pub struct ServerState {
    tokens: TokenStore,
    started: Instant,
    name: String,
    agents: Agents,
    home: PathBuf,
    projects: tokio::sync::Mutex<ProjectStore>,
    ui_dir: Option<PathBuf>,
    loopback_only: bool,
}

impl ServerState {
    /// State for a `rigd` whose home folder is `home` (`~/.rig`): agent
    /// worktrees go in `home/worktrees`, the project list is
    /// `home/projects.toml`. It serves no UI and answers only on loopback
    /// host names until told otherwise.
    pub fn new(tokens: TokenStore, home: PathBuf) -> Result<Self, ProjectsError> {
        Ok(Self {
            tokens,
            started: Instant::now(),
            name: gethostname::gethostname().to_string_lossy().into_owned(),
            agents: Agents::new(home.join("worktrees")),
            projects: tokio::sync::Mutex::new(ProjectStore::load(&home)?),
            home,
            ui_dir: None,
            loopback_only: true,
        })
    }

    /// Serves the built UI in `dir` at `/`.
    #[must_use]
    pub fn with_ui_dir(mut self, dir: Option<PathBuf>) -> Self {
        self.ui_dir = dir;
        self
    }

    /// Whether to refuse requests addressed to a non-loopback host name.
    #[must_use]
    pub fn with_loopback_only(mut self, loopback_only: bool) -> Self {
        self.loopback_only = loopback_only;
        self
    }

    pub fn ui_dir(&self) -> Option<&std::path::Path> {
        self.ui_dir.as_deref()
    }

    pub fn loopback_only(&self) -> bool {
        self.loopback_only
    }

    pub fn agents(&self) -> &Agents {
        &self.agents
    }

    fn node_info(&self) -> NodeInfo {
        NodeInfo {
            name: self.name.clone(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            protocol_version: rig_proto::PROTOCOL_VERSION,
            os: std::env::consts::OS.to_owned(),
            arch: std::env::consts::ARCH.to_owned(),
            uptime_ms: u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX),
        }
    }
}

/// The HTTP routes `rigd` serves.
pub fn router(state: Arc<ServerState>) -> Router {
    Router::new()
        .route(rig_proto::RPC_PATH, get(rpc_upgrade))
        .fallback(get(ui::serve))
        .layer(axum::middleware::from_fn_with_state(
            Arc::clone(&state),
            ui::check_host,
        ))
        .with_state(state)
}

/// Serves on `listener` until `shutdown` completes.
pub async fn serve(
    listener: TcpListener,
    state: Arc<ServerState>,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    axum::serve(listener, router(state))
        .with_graceful_shutdown(shutdown)
        .await
}

async fn rpc_upgrade(ws: WebSocketUpgrade, State(state): State<Arc<ServerState>>) -> HttpResponse {
    ws.on_upgrade(move |socket| handle_socket(socket, state))
}

/// One authenticated client connection.
struct Connection {
    /// Text messages to send; a writer task drains it into the socket.
    out: mpsc::UnboundedSender<String>,
    /// Tasks forwarding agent output to this client, by session id.
    attached: HashMap<String, JoinHandle<()>>,
}

impl Connection {
    fn send(&self, message: &impl Serialize) {
        let text = serde_json::to_string(message).expect("protocol types always serialize");
        // A closed channel means the client left; the read loop ends soon.
        let _ = self.out.send(text);
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        for (_, task) in self.attached.drain() {
            task.abort();
        }
    }
}

async fn handle_socket(mut socket: WebSocket, state: Arc<ServerState>) {
    match tokio::time::timeout(AUTH_TIMEOUT, authenticate(&mut socket, &state)).await {
        Ok(Some(name)) => tracing::debug!(client = name, "client authenticated"),
        Ok(None) => return,
        Err(_) => {
            tracing::debug!("client did not authenticate in time");
            refuse(&mut socket, None).await;
            return;
        }
    }

    let (mut sink, mut stream) = socket.split();
    let (out, mut outbox) = mpsc::unbounded_channel::<String>();
    let writer = tokio::spawn(async move {
        while let Some(text) = outbox.recv().await {
            if sink.send(WsMessage::Text(text.into())).await.is_err() {
                break;
            }
        }
        let _ = sink.close().await;
    });
    let mut conn = Connection {
        out,
        attached: HashMap::new(),
    };

    while let Some(Ok(message)) = stream.next().await {
        let text = match message {
            WsMessage::Text(text) => text,
            WsMessage::Close(_) => break,
            WsMessage::Binary(_) => {
                tracing::debug!("ignoring binary frame: no stream is open");
                continue;
            }
            // axum answers pings itself.
            WsMessage::Ping(_) | WsMessage::Pong(_) => continue,
        };
        match serde_json::from_str::<Message>(&text) {
            Ok(Message::Request(request)) => {
                let reply = dispatch(&state, &mut conn, request).await;
                conn.send(&reply);
            }
            Ok(Message::Notification(_) | Message::Response(_)) => {}
            Err(e) => conn.send(&Response::err(None, RpcError::parse(e.to_string()))),
        }
    }
    drop(conn);
    let _ = writer.await;
}

/// Reads the first message; returns the token's name if it is a valid `auth`.
async fn authenticate<'a>(socket: &mut WebSocket, state: &'a ServerState) -> Option<&'a str> {
    let request = match socket.recv().await {
        Some(Ok(WsMessage::Text(text))) => serde_json::from_str::<Request>(&text).ok(),
        _ => None,
    };
    let Some(request) = request else {
        refuse(socket, None).await;
        return None;
    };
    let name = (request.method == Auth::NAME)
        .then(|| parse_params::<AuthParams>(&request).ok())
        .flatten()
        .and_then(|params| state.tokens.verify(&params.token));
    let Some(name) = name else {
        tracing::warn!("refused a connection with a missing or wrong token");
        refuse(socket, Some(request)).await;
        return None;
    };
    let result = AuthResult {
        protocol_version: rig_proto::PROTOCOL_VERSION,
    };
    send(socket, &Response::ok(request.id, result)).await.ok()?;
    Some(name)
}

/// Sends `unauthorized` (to the request, if there was one) and closes.
async fn refuse(socket: &mut WebSocket, request: Option<Request>) {
    let reply = Response::err(request.map(|r| r.id), RpcError::unauthorized());
    let _ = send(socket, &reply).await;
    let _ = socket
        .send(WsMessage::Close(Some(CloseFrame {
            code: CLOSE_POLICY,
            reason: Utf8Bytes::from_static("unauthorized"),
        })))
        .await;
}

async fn dispatch(state: &ServerState, conn: &mut Connection, request: Request) -> Response {
    tracing::debug!(method = request.method, "call");
    let id = request.id.clone();
    let result = match request.method.as_str() {
        NodeInfoMethod::NAME => to_value(state.node_info()),
        Auth::NAME => Err(RpcError::invalid_request("already authenticated")),
        AgentSpawn::NAME => match parse_params::<AgentSpawnParams>(&request) {
            Ok(params) => state.agents.spawn(params).await.and_then(to_value),
            Err(e) => Err(e),
        },
        AgentList::NAME => to_value(state.agents.list()),
        AgentAttach::NAME => {
            parse_params::<AgentIdParams>(&request).and_then(|p| attach(state, conn, &p.id))
        }
        AgentDetach::NAME => parse_params::<AgentIdParams>(&request).and_then(|p| {
            if let Some(task) = conn.attached.remove(&p.id) {
                task.abort();
            }
            to_value(())
        }),
        AgentInput::NAME => parse_params::<AgentInputParams>(&request).and_then(|p| {
            let data = BASE64
                .decode(&p.data)
                .map_err(|e| RpcError::invalid_params(format!("data is not base64: {e}")))?;
            let (_, session) = state.agents.get(&p.id)?;
            session
                .write(&data)
                .map_err(|e| RpcError::failed(e.to_string()))?;
            to_value(())
        }),
        AgentResize::NAME => parse_params::<AgentResizeParams>(&request).and_then(|p| {
            let (_, session) = state.agents.get(&p.id)?;
            session
                .resize(p.cols, p.rows)
                .map_err(|e| RpcError::failed(e.to_string()))?;
            to_value(())
        }),
        AgentKill::NAME => parse_params::<AgentIdParams>(&request).and_then(|p| {
            let (_, session) = state.agents.get(&p.id)?;
            session
                .kill()
                .map_err(|e| RpcError::failed(e.to_string()))?;
            to_value(())
        }),
        ProjectList::NAME => to_value(state.projects.lock().await.list()),
        ProjectOpen::NAME => match parse_params::<ProjectPathParams>(&request) {
            Ok(p) => open_project(state, &p.path).await.and_then(to_value),
            Err(e) => Err(e),
        },
        ProjectClose::NAME => match parse_params::<ProjectPathParams>(&request) {
            Ok(p) => close_project(state, &p.path).await.and_then(to_value),
            Err(e) => Err(e),
        },
        other => Err(RpcError::method_not_found(other)),
    };
    match result {
        Ok(value) => Response::ok(id, value),
        Err(error) => Response::err(Some(id), error),
    }
}

async fn open_project(state: &ServerState, path: &str) -> Result<Project, RpcError> {
    let root = worktree::repo_root(path.as_ref())
        .await
        .map_err(|e| RpcError::failed(e.to_string()))?;
    let mut projects = state.projects.lock().await;
    let (project, new) = projects.add(&root);
    if new {
        projects
            .save(&state.home)
            .map_err(|e| RpcError::failed(error_chain(&e)))?;
        tracing::info!(path = project.path, "opened project");
    }
    Ok(project)
}

async fn close_project(state: &ServerState, path: &str) -> Result<(), RpcError> {
    // A project whose folder is gone can still be closed by its listed path.
    let root = match worktree::repo_root(path.as_ref()).await {
        Ok(root) => root,
        Err(_) => PathBuf::from(path),
    };
    let mut projects = state.projects.lock().await;
    if !projects.remove(&root) {
        return Err(RpcError::not_found(format!("no open project at {path}")));
    }
    projects
        .save(&state.home)
        .map_err(|e| RpcError::failed(error_chain(&e)))
}

fn error_chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

fn to_value(value: impl Serialize) -> Result<serde_json::Value, RpcError> {
    serde_json::to_value(value).map_err(|e| RpcError::internal(e.to_string()))
}

/// Subscribes this connection to a session's output; returns the scrollback.
fn attach(
    state: &ServerState,
    conn: &mut Connection,
    id: &str,
) -> Result<serde_json::Value, RpcError> {
    let (info, session) = state.agents.get(id)?;
    let (scrollback, status, mut events) = session.attach();
    let info = rig_proto::methods::AgentInfo {
        status: agents::to_proto_status(status),
        ..info
    };

    if let Some(old) = conn.attached.remove(id) {
        old.abort();
    }
    if status == rig_agent::Status::Running {
        let out = conn.out.clone();
        let id = id.to_owned();
        let task_id = id.clone();
        let task = tokio::spawn(async move {
            loop {
                let note = match events.recv().await {
                    Ok(Event::Output(chunk)) => notification::<AgentOutput>(AgentOutputParams {
                        id: id.clone(),
                        data: BASE64.encode(&chunk),
                    }),
                    Ok(Event::Exit(code)) => {
                        let note = notification::<AgentExit>(AgentExitParams {
                            id: id.clone(),
                            code,
                        });
                        let _ = out.send(note);
                        break;
                    }
                    Err(broadcast::error::RecvError::Lagged(n)) => {
                        tracing::warn!(id, "client fell behind; dropped {n} output chunks");
                        continue;
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                };
                if out.send(note).is_err() {
                    break;
                }
            }
        });
        conn.attached.insert(task_id, task);
    }
    to_value(AgentAttachResult {
        info,
        scrollback: BASE64.encode(&scrollback),
    })
}

fn notification<N: NotificationMethod>(params: N::Params) -> String {
    serde_json::to_string(&Notification::new(N::NAME, params))
        .expect("protocol types always serialize")
}

fn parse_params<P: DeserializeOwned>(request: &Request) -> Result<P, RpcError> {
    serde_json::from_value(request.params.clone())
        .map_err(|e| RpcError::invalid_params(e.to_string()))
}

async fn send(socket: &mut WebSocket, message: &impl Serialize) -> Result<(), axum::Error> {
    let text = serde_json::to_string(message).expect("protocol types always serialize");
    socket.send(WsMessage::Text(text.into())).await
}
