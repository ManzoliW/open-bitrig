//! The `rigd` server: one WebSocket endpoint at `/rpc` speaking JSON-RPC 2.0,
//! and the web UI at `/`.
//!
//! Every connection must authenticate first: its first message is an `auth`
//! request with a token `rigd` accepts. Anything else gets an `unauthorized`
//! error and the socket is closed. See docs/PRD.md » Protocol and API.

use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};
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
use rig_core::auth::{AuthError, TokenStore};
use rig_core::config::NodeConfig;
use rig_core::projects::{ProjectStore, ProjectsError};
use rig_core::sync::{NodeStore, Upload};
use rig_core::tls::Identity;
use rig_core::worktree;
use rig_proto::frame::{FrameKind, decode_frame};
use rig_proto::methods::{
    AgentAttach, AgentAttachResult, AgentCommit, AgentCommitParams, AgentDetach, AgentDiff,
    AgentDiscard, AgentDiscardParams, AgentExit, AgentExitParams, AgentIdParams, AgentInput,
    AgentInputParams, AgentKill, AgentList, AgentMerge, AgentOutput, AgentOutputParams, AgentPr,
    AgentPrParams, AgentResize, AgentResizeParams, AgentSeen, AgentShipInfo, AgentSpawn,
    AgentSpawnParams, Auth, AuthParams, AuthResult, BuildCancel, BuildStart, BuildStartParams,
    JobGet, JobIdParams, JobList, Method, NodeAdd, NodeAddParams, NodeChanged, NodeInfo,
    NodeInfoMethod, NodeList, NodeListResult, NodeNameParams, NodeParams, NodeRemove,
    NotificationMethod, PairClaim, PairClaimParams, PairStart, Project, ProjectChanged,
    ProjectChangedParams, ProjectClose, ProjectList, ProjectOpen, ProjectPathParams,
    ProjectSchemes, ProjectSchemesParams, RunStart, RunStartParams, RunStop, SimAct, SimActParams,
    SimBoot, SimList, SimParams, SimScreenshot, SimSnapshot, SimStreamStart, SimStreamStop,
    SimWait, SimWaitParams, SimctlAct, SimctlActParams, SimctlBoot, SimctlDuo, SimctlList,
    SimctlRun, SimctlRunParams, SimctlScreenshot, SimctlSnapshot, SimctlStreamParams,
    SimctlStreamStart, SimctlStreamStop, StreamParams, SyncBegin, SyncBeginResult, SyncCommit,
    SyncCommitParams, SyncCommitResult, SyncFilesParams, SyncManifest, SyncManifestResult, SyncRun,
    SyncRunParams, UdidParams, XcodeBuild, XcodeBuildParams, XcodeCancel, XcodeListMethod,
    XcodeListParams,
};
use rig_proto::rpc::{Message, Notification, Request, Response, RpcError};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;

pub mod agents;
pub mod android;
pub mod attention;
pub mod build;
pub mod discovery;
pub mod env;
pub mod events;
pub mod jobs;
pub mod node_server;
pub mod nodes;
pub mod sim;
pub mod sync;
pub mod ui;

use agents::Agents;
use discovery::Discovery;
use events::Events;
use jobs::Jobs;
use node_server::NodeListener;
use nodes::Nodes;

/// How long a new connection has to send `auth`.
pub const AUTH_TIMEOUT: Duration = Duration::from_secs(10);

/// WebSocket close code for a policy violation (RFC 6455 §7.4.1).
const CLOSE_POLICY: u16 = 1008;

/// What every connection handler shares.
pub struct ServerState {
    tokens: RwLock<TokenStore>,
    started: Instant,
    name: String,
    agents: Agents,
    /// `agent.*`, `project.changed` and `node.changed` for local clients.
    events: Events,
    home: PathBuf,
    projects: tokio::sync::Mutex<ProjectStore>,
    ui_dir: Option<PathBuf>,
    loopback_only: bool,
    // Node side: the TLS listener, pairing and synced copies.
    node_config: NodeConfig,
    identity: OnceLock<Identity>,
    node_listener: tokio::sync::Mutex<Option<NodeListener>>,
    pairing: std::sync::Mutex<Option<node_server::Pairing>>,
    sync_store: NodeStore,
    // PC side: paired nodes and LAN discovery.
    nodes: Arc<Nodes>,
    discovery: Discovery,
    jobs: Jobs,
    // Node side: who builds, and which synced copies are being built.
    xcode: Option<rig_apple::Xcode>,
    // This machine's Android SDK, when it has one: runs Android itself.
    android: Option<Arc<rig_android::Android>>,
    node_builds: build::Busy,
    runs: sim::Runs,
}

/// Errors from setting up a [`ServerState`].
#[derive(Debug, thiserror::Error)]
pub enum StateError {
    #[error(transparent)]
    Projects(#[from] ProjectsError),
    #[error("cannot load the paired nodes: {0}")]
    Nodes(String),
}

impl ServerState {
    /// State for a `rigd` whose home folder is `home` (`~/.rig`): agent
    /// worktrees go in `home/worktrees`, the project list is
    /// `home/projects.toml`. It serves no UI and answers only on loopback
    /// host names until told otherwise.
    pub fn new(tokens: TokenStore, home: PathBuf) -> Result<Self, StateError> {
        let host = gethostname::gethostname().to_string_lossy().into_owned();
        let name = host.trim_end_matches(".local").to_owned();
        let events = Events::default();
        Ok(Self {
            tokens: RwLock::new(tokens),
            started: Instant::now(),
            agents: Agents::new(home.join("worktrees"), events.clone()),
            events,
            projects: tokio::sync::Mutex::new(ProjectStore::load(&home)?),
            node_config: NodeConfig::default(),
            identity: OnceLock::new(),
            node_listener: tokio::sync::Mutex::new(None),
            pairing: std::sync::Mutex::new(None),
            sync_store: NodeStore::new(home.join("sync")),
            nodes: Nodes::load(&home, name.clone()).map_err(StateError::Nodes)?,
            discovery: Discovery::off(),
            jobs: Jobs::default(),
            xcode: rig_apple::Xcode::system(),
            android: rig_android::Android::system().map(Arc::new),
            node_builds: build::Busy::default(),
            runs: sim::Runs::default(),
            name,
            home,
            ui_dir: None,
            loopback_only: true,
        })
    }

    /// Settings for the node listener.
    #[must_use]
    pub fn with_node_config(mut self, config: NodeConfig) -> Self {
        self.node_config = config;
        self
    }

    /// LAN discovery to use (off by default).
    #[must_use]
    pub fn with_discovery(mut self, discovery: Discovery) -> Self {
        self.discovery = discovery;
        self
    }

    /// Who builds Apple apps here: the Mac's Xcode by default, nothing
    /// elsewhere; tests pass a replaying stand-in.
    #[must_use]
    pub fn with_xcode(mut self, xcode: Option<rig_apple::Xcode>) -> Self {
        self.xcode = xcode;
        self
    }

    /// Who runs Android apps here: the Android SDK found on this machine
    /// by default, if any; tests pass `Android::replay()`, or `None`.
    #[must_use]
    pub fn with_android(mut self, android: Option<rig_android::Android>) -> Self {
        self.android = android.map(Arc::new);
        self
    }

    /// The name this machine gives itself (its host name by default).
    #[must_use]
    pub fn with_name(mut self, name: &str) -> Self {
        self.name = name.to_owned();
        if let Some(nodes) = Arc::get_mut(&mut self.nodes) {
            nodes.set_name(name);
        }
        self
    }

    /// Starts background work: links to paired nodes, and the node listener
    /// if a machine is paired with this one.
    pub async fn start(self: &Arc<Self>) -> Result<(), RpcError> {
        push_node_changes(self);
        self.nodes.start_links();
        if node_server::has_peers(self) {
            node_server::ensure_listening(self).await?;
        }
        Ok(())
    }

    fn tokens(&self) -> std::sync::RwLockReadGuard<'_, TokenStore> {
        self.tokens.read().unwrap_or_else(|p| p.into_inner())
    }

    /// Accepts `token` under `name` from now on, and saves the token store.
    fn add_token(&self, name: &str, token: &str) -> Result<(), AuthError> {
        let mut tokens = self.tokens.write().unwrap_or_else(|p| p.into_inner());
        tokens.set(name, token);
        tokens.save(&self.home)
    }

    /// This machine's name, as nodes and the LAN see it.
    pub fn name(&self) -> &str {
        &self.name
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
            targets: android::targets(self),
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
    ws.on_upgrade(move |socket| handle_socket(socket, state, Origin::Local))
}

pub(crate) async fn node_rpc_upgrade(
    ws: WebSocketUpgrade,
    State(state): State<Arc<ServerState>>,
) -> HttpResponse {
    ws.on_upgrade(move |socket| handle_socket(socket, state, Origin::Node))
}

/// Which listener a connection came in on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    /// The loopback listener: this machine's app, browser and CLI.
    Local,
    /// The TLS node listener: paired machines (and machines pairing).
    Node,
}

impl Origin {
    /// Methods each listener serves. Paired machines get only what a build
    /// node needs; pairing and node management stay local.
    fn allows(self, method: &str) -> bool {
        const NODE_ONLY: [&str; 15] = [
            SyncManifest::NAME,
            SyncBegin::NAME,
            SyncCommit::NAME,
            XcodeListMethod::NAME,
            XcodeBuild::NAME,
            XcodeCancel::NAME,
            SimctlList::NAME,
            SimctlBoot::NAME,
            SimctlScreenshot::NAME,
            SimctlStreamStart::NAME,
            SimctlStreamStop::NAME,
            SimctlRun::NAME,
            SimctlDuo::NAME,
            SimctlSnapshot::NAME,
            SimctlAct::NAME,
        ];
        match self {
            Origin::Local => !NODE_ONLY.contains(&method),
            Origin::Node => NODE_ONLY.contains(&method) || method == NodeInfoMethod::NAME,
        }
    }
}

/// An upload on this connection.
enum UploadSlot {
    Open(Box<Upload>),
    /// A chunk failed; `sync.commit` reports this.
    Failed(String),
}

/// One authenticated client connection.
struct Connection {
    /// Text messages to send; a writer task drains it into the socket.
    out: mpsc::UnboundedSender<String>,
    /// Tasks forwarding agent output to this client, by session id.
    attached: HashMap<String, JoinHandle<()>>,
    origin: Origin,
    /// Name of the token the client used: `local`, or `node:<name>`.
    peer: String,
    uploads: HashMap<u32, UploadSlot>,
    next_stream: u32,
    /// Builds this peer started here, by job id; dropping one cancels it.
    builds: HashMap<String, tokio::sync::oneshot::Sender<()>>,
    /// Forward `job.*` and workspace notifications to a local client.
    forwards: Vec<JoinHandle<()>>,
    /// Binary frames to send. Bounded: a stream waits, or drops a frame,
    /// rather than queue images a slow client cannot take.
    frames: mpsc::Sender<Vec<u8>>,
    /// Screen streams sending to this client, by stream id.
    streams: HashMap<u32, JoinHandle<()>>,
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
        for task in self.forwards.drain(..) {
            task.abort();
        }
        for (_, task) in self.streams.drain() {
            task.abort();
        }
    }
}

impl Connection {
    /// A new id for an upload or a stream on this connection.
    fn new_stream_id(&mut self) -> u32 {
        let id = self.next_stream;
        self.next_stream = self.next_stream.wrapping_add(1).max(1);
        id
    }
}

/// Frames waiting for the socket, per connection.
const FRAME_BACKLOG: usize = 2;

async fn handle_socket(mut socket: WebSocket, state: Arc<ServerState>, origin: Origin) {
    let peer =
        match tokio::time::timeout(AUTH_TIMEOUT, authenticate(&mut socket, &state, origin)).await {
            Ok(Some(name)) => {
                tracing::debug!(client = name, ?origin, "client authenticated");
                name
            }
            Ok(None) => return,
            Err(_) => {
                tracing::debug!("client did not authenticate in time");
                refuse(&mut socket, None).await;
                return;
            }
        };

    let (mut sink, mut stream) = socket.split();
    let (out, mut outbox) = mpsc::unbounded_channel::<String>();
    let (frames, mut frame_box) = mpsc::channel::<Vec<u8>>(FRAME_BACKLOG);
    let writer = tokio::spawn(async move {
        loop {
            let message = tokio::select! {
                // Text first: replies and logs matter more than images.
                biased;
                text = outbox.recv() => match text {
                    Some(text) => WsMessage::Text(text.into()),
                    None => break,
                },
                Some(frame) = frame_box.recv() => WsMessage::Binary(frame.into()),
            };
            if sink.send(message).await.is_err() {
                break;
            }
        }
        let _ = sink.close().await;
    });
    let mut conn = Connection {
        out,
        attached: HashMap::new(),
        origin,
        peer,
        uploads: HashMap::new(),
        next_stream: 1,
        builds: HashMap::new(),
        forwards: Vec::new(),
        frames,
        streams: HashMap::new(),
    };
    if origin == Origin::Local {
        // Every authenticated local client hears about every job and every
        // change to the agent, project and node lists; nodes do not.
        conn.forwards = vec![
            forward(state.jobs.subscribe(), conn.out.clone(), "job"),
            forward(state.events.subscribe(), conn.out.clone(), "workspace"),
        ];
    }

    while let Some(Ok(message)) = stream.next().await {
        let text = match message {
            WsMessage::Text(text) => text,
            WsMessage::Close(_) => break,
            WsMessage::Binary(bytes) => {
                receive_frame(&mut conn, &bytes);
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

/// Reads the first message; returns the token's name if it is a valid
/// `auth`. On the node listener a `pair.claim` is answered instead, and the
/// socket closed.
async fn authenticate(
    socket: &mut WebSocket,
    state: &ServerState,
    origin: Origin,
) -> Option<String> {
    let request = match socket.recv().await {
        Some(Ok(WsMessage::Text(text))) => serde_json::from_str::<Request>(&text).ok(),
        _ => None,
    };
    let Some(request) = request else {
        refuse(socket, None).await;
        return None;
    };
    if origin == Origin::Node && request.method == PairClaim::NAME {
        let reply = match parse_params::<PairClaimParams>(&request) {
            Ok(params) => match node_server::claim(state, &params) {
                Ok((_, result)) => to_value(result).map(|v| Response::ok(request.id.clone(), v)),
                Err(e) => Err(e),
            },
            Err(e) => Err(e),
        };
        match reply {
            Ok(response) => {
                let _ = send(socket, &response).await;
                let _ = socket.send(WsMessage::Close(None)).await;
            }
            Err(e) if e.code == rig_proto::rpc::code::UNAUTHORIZED => {
                refuse(socket, Some(request)).await;
            }
            Err(e) => {
                let _ = send(socket, &Response::err(Some(request.id), e)).await;
            }
        }
        return None;
    }
    let name = (request.method == Auth::NAME)
        .then(|| parse_params::<AuthParams>(&request).ok())
        .flatten()
        .and_then(|params| state.tokens().verify(&params.token).map(str::to_owned))
        // Over the network, only tokens given to paired machines count.
        .filter(|name| origin == Origin::Local || name.starts_with(node_server::PEER_PREFIX));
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

async fn dispatch(state: &Arc<ServerState>, conn: &mut Connection, request: Request) -> Response {
    tracing::debug!(method = request.method, "call");
    let id = request.id.clone();
    if !conn.origin.allows(&request.method) {
        return Response::err(Some(id), RpcError::method_not_found(&request.method));
    }
    let result = match request.method.as_str() {
        NodeInfoMethod::NAME => to_value(state.node_info()),
        Auth::NAME => Err(RpcError::invalid_request("already authenticated")),
        AgentSpawn::NAME => match parse_params::<AgentSpawnParams>(&request) {
            Ok(params) => state.agents.spawn(params).await.and_then(to_value),
            Err(e) => Err(e),
        },
        AgentList::NAME => to_value(state.agents.list()),
        AgentDiff::NAME => match parse_params::<AgentIdParams>(&request) {
            Ok(p) => state.agents.diff(&p.id).await.and_then(to_value),
            Err(e) => Err(e),
        },
        AgentShipInfo::NAME => match parse_params::<AgentIdParams>(&request) {
            Ok(p) => state.agents.ship_info(&p.id).await.and_then(to_value),
            Err(e) => Err(e),
        },
        AgentCommit::NAME => match parse_params::<AgentCommitParams>(&request) {
            Ok(p) => state
                .agents
                .commit(&p.id, &p.message)
                .await
                .and_then(to_value),
            Err(e) => Err(e),
        },
        AgentMerge::NAME => match parse_params::<AgentIdParams>(&request) {
            Ok(p) => state.agents.merge(&p.id).await.and_then(to_value),
            Err(e) => Err(e),
        },
        AgentDiscard::NAME => match parse_params::<AgentDiscardParams>(&request) {
            Ok(p) => state
                .agents
                .discard(&p.id, p.kill.unwrap_or(false))
                .await
                .and_then(to_value),
            Err(e) => Err(e),
        },
        AgentPr::NAME => match parse_params::<AgentPrParams>(&request) {
            Ok(p) => state
                .agents
                .pr(&p.id, p.title.as_deref())
                .await
                .and_then(to_value),
            Err(e) => Err(e),
        },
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
            state.agents.input(&p.id, &data)?;
            to_value(())
        }),
        AgentResize::NAME => parse_params::<AgentResizeParams>(&request).and_then(|p| {
            state.agents.resize(&p.id, p.cols, p.rows)?;
            to_value(())
        }),
        AgentSeen::NAME => parse_params::<AgentIdParams>(&request)
            .and_then(|p| state.agents.seen(&p.id))
            .and_then(to_value),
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
        PairStart::NAME => node_server::start_pairing(state).await.and_then(to_value),
        NodeAdd::NAME => match parse_params::<NodeAddParams>(&request) {
            Ok(p) => state
                .nodes
                .add(p, &state.discovery)
                .await
                .and_then(to_value),
            Err(e) => Err(e),
        },
        NodeList::NAME => to_value(node_list(state)),
        NodeRemove::NAME => parse_params::<NodeNameParams>(&request)
            .and_then(|p| state.nodes.remove(&p.name))
            .and_then(to_value),
        SyncRun::NAME => match parse_params::<SyncRunParams>(&request) {
            Ok(p) => sync::run(state, p).await.and_then(to_value),
            Err(e) => Err(e),
        },
        SyncManifest::NAME => match parse_params::<SyncFilesParams>(&request) {
            Ok(p) => sync_manifest(state, conn, p).await.and_then(to_value),
            Err(e) => Err(e),
        },
        SyncBegin::NAME => match parse_params::<SyncFilesParams>(&request) {
            Ok(p) => sync_begin(state, conn, p).await.and_then(to_value),
            Err(e) => Err(e),
        },
        SyncCommit::NAME => match parse_params::<SyncCommitParams>(&request) {
            Ok(p) => sync_commit(state, conn, p).await.and_then(to_value),
            Err(e) => Err(e),
        },
        ProjectSchemes::NAME => match parse_params::<ProjectSchemesParams>(&request) {
            Ok(p) => build::schemes(state, p).await.and_then(to_value),
            Err(e) => Err(e),
        },
        BuildStart::NAME => match parse_params::<BuildStartParams>(&request) {
            Ok(p) => build::start(state, p).await.and_then(to_value),
            Err(e) => Err(e),
        },
        BuildCancel::NAME => parse_params::<JobIdParams>(&request)
            .and_then(|p| state.jobs.cancel(&p.job_id))
            .and_then(to_value),
        JobList::NAME => to_value(state.jobs.list()),
        JobGet::NAME => parse_params::<JobIdParams>(&request)
            .and_then(|p| state.jobs.get(&p.job_id))
            .and_then(to_value),
        XcodeListMethod::NAME => match parse_params::<XcodeListParams>(&request) {
            Ok(p) => build::node_list(state, &conn.peer, p)
                .await
                .and_then(to_value),
            Err(e) => Err(e),
        },
        XcodeBuild::NAME => parse_params::<XcodeBuildParams>(&request).and_then(|p| {
            conn.builds.retain(|_, cancel| !cancel.is_closed());
            if conn.builds.contains_key(&p.job_id) {
                return Err(RpcError::invalid_params(format!(
                    "job {} is already running",
                    p.job_id
                )));
            }
            let id = p.job_id.clone();
            let cancel = build::node_build(state, conn.out.clone(), &conn.peer, p)?;
            conn.builds.insert(id, cancel);
            to_value(())
        }),
        XcodeCancel::NAME => parse_params::<JobIdParams>(&request).and_then(|p| {
            if let Some(cancel) = conn.builds.remove(&p.job_id) {
                let _ = cancel.send(());
            }
            to_value(())
        }),
        SimList::NAME => match parse_params::<NodeParams>(&request) {
            Ok(p) => sim::list(state, p).await.and_then(to_value),
            Err(e) => Err(e),
        },
        SimBoot::NAME => match parse_params::<SimParams>(&request) {
            Ok(p) => sim::boot(state, p).await.and_then(to_value),
            Err(e) => Err(e),
        },
        SimScreenshot::NAME => match parse_params::<SimParams>(&request) {
            Ok(p) => sim::screenshot(state, p).await.and_then(to_value),
            Err(e) => Err(e),
        },
        SimStreamStart::NAME => match parse_params::<SimParams>(&request) {
            Ok(p) => {
                let id = conn.new_stream_id();
                match sim::stream_start(state, p, conn.frames.clone(), id).await {
                    Ok((stream, task)) => {
                        conn.streams.insert(id, task);
                        to_value(stream)
                    }
                    Err(e) => Err(e),
                }
            }
            Err(e) => Err(e),
        },
        SimStreamStop::NAME | SimctlStreamStop::NAME => parse_params::<StreamParams>(&request)
            .and_then(|p| {
                if let Some(task) = conn.streams.remove(&p.stream) {
                    task.abort();
                }
                to_value(())
            }),
        SimSnapshot::NAME => match parse_params::<SimParams>(&request) {
            Ok(p) => sim::ui_snapshot(state, p).await.and_then(to_value),
            Err(e) => Err(e),
        },
        SimAct::NAME => match parse_params::<SimActParams>(&request) {
            Ok(p) => sim::ui_act(state, p).await.and_then(to_value),
            Err(e) => Err(e),
        },
        SimWait::NAME => match parse_params::<SimWaitParams>(&request) {
            Ok(p) => sim::ui_wait(state, p).await.and_then(to_value),
            Err(e) => Err(e),
        },
        SimctlSnapshot::NAME => match parse_params::<UdidParams>(&request) {
            Ok(p) => sim::node_snapshot(state, &p.udid).await.and_then(to_value),
            Err(e) => Err(e),
        },
        SimctlAct::NAME => match parse_params::<SimctlActParams>(&request) {
            Ok(p) => sim::node_act(state, p).await.and_then(to_value),
            Err(e) => Err(e),
        },
        RunStart::NAME => match parse_params::<RunStartParams>(&request) {
            Ok(p) => sim::run_start(state, p).await.and_then(to_value),
            Err(e) => Err(e),
        },
        RunStop::NAME => parse_params::<JobIdParams>(&request)
            .and_then(|p| state.jobs.cancel(&p.job_id))
            .and_then(to_value),
        SimctlList::NAME => sim::node_list(state).await.and_then(to_value),
        SimctlDuo::NAME => sim::node_duo(state).await.and_then(to_value),
        SimctlBoot::NAME => match parse_params::<UdidParams>(&request) {
            Ok(p) => sim::node_boot(state, &p.udid).await.and_then(to_value),
            Err(e) => Err(e),
        },
        SimctlScreenshot::NAME => match parse_params::<UdidParams>(&request) {
            Ok(p) => sim::node_screenshot(state, &p.udid)
                .await
                .and_then(to_value),
            Err(e) => Err(e),
        },
        SimctlStreamStart::NAME => parse_params::<SimctlStreamParams>(&request).and_then(|p| {
            conn.streams.retain(|_, task| !task.is_finished());
            if conn.streams.contains_key(&p.stream) {
                return Err(RpcError::invalid_params(format!(
                    "stream {} is already running",
                    p.stream
                )));
            }
            let id = p.stream;
            let task = sim::node_stream(state, conn.frames.clone(), p)?;
            conn.streams.insert(id, task);
            to_value(())
        }),
        SimctlRun::NAME => parse_params::<SimctlRunParams>(&request).and_then(|p| {
            conn.builds.retain(|_, cancel| !cancel.is_closed());
            if conn.builds.contains_key(&p.job_id) {
                return Err(RpcError::invalid_params(format!(
                    "job {} is already running",
                    p.job_id
                )));
            }
            let id = p.job_id.clone();
            let cancel = sim::node_run(state, conn.out.clone(), &conn.peer, p)?;
            conn.builds.insert(id, cancel);
            to_value(())
        }),
        other => Err(RpcError::method_not_found(other)),
    };
    match result {
        Ok(value) => Response::ok(id, value),
        Err(error) => Response::err(Some(id), error),
    }
}

fn node_list(state: &ServerState) -> NodeListResult {
    let paired = state.nodes.list();
    let discovered = state
        .discovery
        .found()
        .into_iter()
        .map(|mut found| {
            found.paired = is_paired(&found, &paired);
            found
        })
        .collect();
    NodeListResult { paired, discovered }
}

/// Whether a Mac found on the network is one already paired: the same
/// identity, or the same address (a stale announcement of an earlier rigd
/// there, under an older host name, is still that Mac).
fn is_paired(
    found: &rig_proto::methods::DiscoveredNode,
    paired: &[rig_proto::methods::PairedNode],
) -> bool {
    paired.iter().any(|p| {
        (!found.fingerprint_prefix.is_empty()
            && p.entry.fingerprint.starts_with(&found.fingerprint_prefix))
            || (p.entry.host == found.host && p.entry.port == found.port)
    })
}

fn sync_error(e: rig_core::sync::SyncError) -> RpcError {
    RpcError::failed(e.to_string())
}

/// Runs blocking file work off the async threads.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, RpcError> + Send + 'static,
) -> Result<T, RpcError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| RpcError::internal(e.to_string()))?
}

async fn sync_manifest(
    state: &ServerState,
    conn: &Connection,
    p: SyncFilesParams,
) -> Result<SyncManifestResult, RpcError> {
    let store = state.sync_store.clone();
    let peer = rig_core::sync::peer_folder(&conn.peer);
    blocking(move || {
        store
            .missing(&peer, &p.project, &p.files)
            .map(|missing| SyncManifestResult { missing })
            .map_err(sync_error)
    })
    .await
}

async fn sync_begin(
    state: &ServerState,
    conn: &mut Connection,
    p: SyncFilesParams,
) -> Result<SyncBeginResult, RpcError> {
    let store = state.sync_store.clone();
    let peer = rig_core::sync::peer_folder(&conn.peer);
    let upload =
        blocking(move || store.begin(&peer, &p.project, p.files).map_err(sync_error)).await?;
    let stream = conn.new_stream_id();
    conn.uploads
        .insert(stream, UploadSlot::Open(Box::new(upload)));
    Ok(SyncBeginResult { stream })
}

async fn sync_commit(
    state: &ServerState,
    conn: &mut Connection,
    p: SyncCommitParams,
) -> Result<SyncCommitResult, RpcError> {
    let peer = rig_core::sync::peer_folder(&conn.peer);
    let upload = match p.stream {
        None => None,
        Some(stream) => match conn.uploads.remove(&stream) {
            Some(UploadSlot::Open(upload)) if upload.is_for(&peer, &p.project) => Some(*upload),
            Some(UploadSlot::Open(_)) => {
                return Err(RpcError::invalid_params(
                    "that upload is for another project",
                ));
            }
            Some(UploadSlot::Failed(error)) => return Err(RpcError::failed(error)),
            None => return Err(RpcError::not_found(format!("no upload {stream}"))),
        },
    };
    let store = state.sync_store.clone();
    blocking(move || {
        let (written, deleted, root) = store
            .commit(&peer, &p.project, upload, &p.files)
            .map_err(sync_error)?;
        Ok(SyncCommitResult {
            written,
            deleted,
            root: root.to_string_lossy().into_owned(),
        })
    })
    .await
}

/// A binary frame: a chunk of an upload. Decompressing and writing are
/// quick for one chunk, so this runs inline, which also keeps frames and
/// the `sync.commit` after them in order.
fn receive_frame(conn: &mut Connection, bytes: &[u8]) {
    let (header, payload) = match decode_frame(bytes) {
        Ok(frame) => frame,
        Err(e) => {
            tracing::debug!("ignoring a bad frame: {e}");
            return;
        }
    };
    if header.kind != FrameKind::FileChunk {
        return;
    }
    let Some(slot) = conn.uploads.get_mut(&header.stream_id) else {
        tracing::debug!(stream = header.stream_id, "ignoring a chunk for no upload");
        return;
    };
    if let UploadSlot::Open(upload) = slot
        && let Err(e) = upload.write(payload)
    {
        *slot = UploadSlot::Failed(e.to_string());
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
        state.events.push::<ProjectChanged>(ProjectChangedParams {
            projects: projects.list(),
        });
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
    // The resolved root, or the path as given (as listed by an older rigd).
    if !projects.remove(&root) && !projects.remove(Path::new(path)) {
        return Err(RpcError::not_found(format!("no open project at {path}")));
    }
    // The list changed even if saving it fails.
    state.events.push::<ProjectChanged>(ProjectChangedParams {
        projects: projects.list(),
    });
    projects
        .save(&state.home)
        .map_err(|e| RpcError::failed(error_chain(&e)))
}

/// Pushes `node.changed` whenever what `node.list` returns changes: pairing,
/// removal, a link going up or down, discovery. Links retry with backoff and
/// report the same state again, so only real changes are sent.
fn push_node_changes(state: &Arc<ServerState>) {
    let nodes = state.nodes.changes();
    let found = state.discovery.changes();
    let weak = Arc::downgrade(state);
    let mut last = node_list(state);
    tokio::spawn(async move {
        loop {
            tokio::select! {
                () = nodes.notified() => {}
                () = found.notified() => {}
            }
            let Some(state) = weak.upgrade() else {
                return;
            };
            let now = node_list(&state);
            if now != last {
                state.events.push::<NodeChanged>(now.clone());
                last = now;
            }
        }
    });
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

/// Sends every notification `events` carries to a client.
fn forward(
    mut events: broadcast::Receiver<Arc<str>>,
    out: mpsc::UnboundedSender<String>,
    what: &'static str,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            match events.recv().await {
                Ok(text) => {
                    if out.send(text.to_string()).is_err() {
                        return;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    tracing::warn!("a client fell behind; dropped {n} {what} notifications");
                }
                Err(broadcast::error::RecvError::Closed) => return,
            }
        }
    })
}

pub(crate) fn notification<N: NotificationMethod>(params: N::Params) -> String {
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

#[cfg(test)]
mod tests {
    use rig_proto::methods::{DiscoveredNode, NodeEntry, NodeLink, PairedNode};

    use super::is_paired;

    fn found(host: &str, fingerprint_prefix: &str) -> DiscoveredNode {
        DiscoveredNode {
            name: "Williams-MacBook-Pro-5".to_owned(),
            host: host.to_owned(),
            port: 7421,
            fingerprint_prefix: fingerprint_prefix.to_owned(),
            paired: false,
        }
    }

    #[test]
    fn a_mac_at_a_paired_address_is_paired_whatever_it_announces() {
        let paired = [PairedNode {
            entry: NodeEntry {
                name: "Williams-MacBook-Pro-6".to_owned(),
                host: "192.168.100.103".to_owned(),
                port: 7421,
                fingerprint: "3ae4bfb44dc8fae5".to_owned(),
            },
            link: NodeLink::Connecting,
        }];
        assert!(is_paired(&found("192.168.100.9", "3ae4bfb4"), &paired));
        // An older rigd's announcement, still cached, at the same address.
        assert!(is_paired(&found("192.168.100.103", "fbbd901f"), &paired));
        assert!(!is_paired(&found("192.168.100.9", "fbbd901f"), &paired));
        assert!(!is_paired(&found("192.168.100.9", ""), &paired));
    }
}
