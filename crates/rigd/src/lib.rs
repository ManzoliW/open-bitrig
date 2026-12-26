//! The `rigd` server: one WebSocket endpoint at `/rpc` speaking JSON-RPC 2.0,
//! and the web UI at `/`.
//!
//! Every connection must authenticate first: its first message is an `auth`
//! request with a token `rigd` accepts. Anything else gets an `unauthorized`
//! error and the socket is closed. See docs/PRD.md » Protocol and API.

use std::collections::HashMap;
use std::future::Future;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::State;
use axum::extract::connect_info::ConnectInfo;
use axum::extract::ws::{CloseFrame, Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::response::Response as HttpResponse;
use axum::routing::get;
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use futures_util::{SinkExt, StreamExt};
use rig_agent::Event;
use rig_core::auth::{AuthError, TokenStore};
use rig_core::config::{HubConfig, NodeConfig};
use rig_core::projects::{ProjectStore, ProjectsError};
use rig_core::sync::{NodeStore, Upload};
use rig_core::tls::Identity;
use rig_core::wire::{Duplex, Gone, PING_EVERY, Wire};
use rig_core::worktree;
use rig_proto::frame::{FrameKind, decode_frame};
use rig_proto::hub::{InviteClaim, MemberRef, Role};
use rig_proto::methods::{
    AGENT_DIFF_MAX_PATCH, AgentAttach, AgentAttachResult, AgentCommit, AgentCommitParams,
    AgentDetach, AgentDiff, AgentDiscard, AgentDiscardParams, AgentExit, AgentExitParams,
    AgentIdParams, AgentInput, AgentInputParams, AgentKill, AgentList, AgentMerge, AgentOutput,
    AgentOutputParams, AgentPr, AgentPrParams, AgentResize, AgentResizeParams, AgentSeen,
    AgentShipInfo, AgentSpawn, AgentSpawnParams, AndroidAct, AndroidActParams, AndroidBoot,
    AndroidDeviceParams, AndroidList, AndroidRun, AndroidRunParams, AndroidScreenshot,
    AndroidSnapshot, AndroidStreamParams, AndroidStreamStart, AuditReport, Auth, AuthParams,
    AuthResult, BuildCancel, BuildStart, BuildStartParams, CodexAccount, CodexCancelParams,
    CodexCapabilities, CodexLoginStart, CodexModels, CodexStart, CodexStop, CodexThreadParams,
    CodexThreadStart, CodexTurnCancel, CodexTurnParams, CodexTurnStart, CodexUserInputRespond,
    CodexUserInputResponse, CodexWorktreeCreate, CodexWorktreeParams, JobGet, JobIdParams, JobList,
    Method, NodeAdd, NodeAddParams, NodeChanged, NodeInfo, NodeInfoMethod, NodeList,
    NodeListResult, NodeNameParams, NodeParams, NodeRemove, NotificationMethod, PairClaim,
    PairClaimParams, PairStart, Project, ProjectAudit, ProjectChanged, ProjectChangedParams,
    ProjectClose, ProjectList, ProjectOpen, ProjectPathParams, ProjectSchemes,
    ProjectSchemesParams, ProviderDetect, QueueEnter, QueueEnterParams, RunStart, RunStartParams,
    RunStop, SimAct, SimActParams, SimBoot, SimList, SimParams, SimScreenshot, SimSnapshot,
    SimStreamStart, SimStreamStop, SimWait, SimWaitParams, SimctlAct, SimctlActParams, SimctlBoot,
    SimctlDuo, SimctlList, SimctlRun, SimctlRunParams, SimctlScreenshot, SimctlSnapshot,
    SimctlStreamParams, SimctlStreamStart, SimctlStreamStop, StreamParams, SyncBegin,
    SyncBeginResult, SyncCommit, SyncCommitParams, SyncCommitResult, SyncFilesParams, SyncManifest,
    SyncManifestResult, SyncRun, SyncRunParams, UdidParams, WorktreeDiff, WorktreeDiffParams,
    WorktreeFiles, WorktreeFilesParams, WorktreeList, WorktreeRead, WorktreeSearch,
    WorktreeSearchParams, XcodeBuild, XcodeBuildParams, XcodeCancel, XcodeListMethod,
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
pub mod chat;
pub mod codex;
pub mod discovery;
pub mod env;
pub mod events;
mod gate;
pub mod hub;
pub mod jobs;
pub mod joined;
mod machines;
pub mod node_server;
pub mod nodes;
mod people;
pub mod principal;
mod providers;
mod queue;
mod sessions;
pub mod sim;
pub mod sync;
mod throttle;
mod tickets;
pub mod ui;
mod worktree_files;
mod worktree_search;

use agents::Agents;
use android::Asker;
use discovery::Discovery;
use events::Events;
use gate::{Doors, Gate};
use jobs::Jobs;
use node_server::NodeListener;
use nodes::Nodes;
use principal::{Caller, Principal};
use sessions::{Parties, Session, Sessions};

/// How long a new connection has to send `auth`.
pub const AUTH_TIMEOUT: Duration = Duration::from_secs(10);

/// WebSocket close code for a policy violation (RFC 6455 §7.4.1).
const CLOSE_POLICY: u16 = 1008;

/// What a client whose access ended is told.
const REMOVED: &str = "access removed";

/// Connections from other machines that may be authenticating at once; more
/// wait. It bounds the memory strangers can make rigd use.
const KNOCKING: usize = 128;

/// Longest message from another machine once it has authenticated: a list of
/// all the files of a big project. A chunk of a file is far smaller.
const MAX_MESSAGE: usize = 16 << 20;

/// Time a connection that is ending has to take its last messages.
const LINGER: Duration = Duration::from_secs(5);

/// Time the other side has to take a close frame and answer it. What it
/// sends until then is thrown away.
const PARTING: Duration = Duration::from_secs(2);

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
    codex_worktree_lock: tokio::sync::Mutex<()>,
    chat_worktrees: RwLock<HashMap<PathBuf, (PathBuf, String)>>,
    // Organizations (docs/decisions/025): one of these two at most.
    hub: Option<hub::Hub>,
    joined: joined::Joined,
    sessions: Sessions,
    throttle: throttle::Throttle,
    knocking: tokio::sync::Semaphore,
    doors: Arc<Doors>,
    // The shared chat (docs/decisions/027), on a hub.
    chat: OnceLock<chat::HubChat>,
    chat_setup: std::sync::Mutex<Option<chat::ChatSetup>>,
    /// What `projects` lists.
    open_projects: chat::OpenProjects,
    /// Where programs of this machine reach this `rigd`.
    local_url: OnceLock<String>,
}

/// Errors from setting up a [`ServerState`].
#[derive(Debug, thiserror::Error)]
pub enum StateError {
    #[error(transparent)]
    Projects(#[from] ProjectsError),
    #[error("cannot load the paired nodes: {0}")]
    Nodes(String),
    #[error("cannot load this machine's organization: {0}")]
    Joined(String),
    #[error("cannot start the hub: {0}")]
    Hub(String),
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
        let projects = ProjectStore::load(&home)?;
        Ok(Self {
            chat: OnceLock::new(),
            chat_setup: std::sync::Mutex::default(),
            open_projects: RwLock::new(projects.list()),
            local_url: OnceLock::new(),
            tokens: RwLock::new(tokens),
            started: Instant::now(),
            agents: Agents::new(home.join("worktrees"), events.clone()),
            events,
            projects: tokio::sync::Mutex::new(projects),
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
            codex_worktree_lock: tokio::sync::Mutex::new(()),
            chat_worktrees: RwLock::new(HashMap::new()),
            hub: None,
            joined: joined::Joined::load(&home).map_err(StateError::Joined)?,
            sessions: Sessions::default(),
            throttle: throttle::Throttle::default(),
            knocking: tokio::sync::Semaphore::new(KNOCKING),
            doors: Arc::default(),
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

    /// Makes this rigd a hub if `config` says so.
    pub fn with_hub(mut self, config: HubConfig) -> Result<Self, StateError> {
        if config.enabled {
            self.hub = Some(hub::Hub::open(&self.home, config).map_err(StateError::Hub)?);
        }
        Ok(self)
    }

    /// The agents of the shared chat: Codex and Claude Code by default, which
    /// tests replace.
    #[must_use]
    pub fn with_chat(self, setup: chat::ChatSetup) -> Self {
        *self.chat_setup.lock().unwrap_or_else(|p| p.into_inner()) = Some(setup);
        self
    }

    /// Where the loopback listener is. Without it, the agents of the shared
    /// chat get no `rig` tools.
    #[must_use]
    pub fn with_local_addr(self, addr: std::net::SocketAddr) -> Self {
        let _ = self.local_url.set(rig_core::client::local_url(addr.port()));
        self
    }

    /// Ends the agents this `rigd` started; those of shared threads get time
    /// to finish what they are writing.
    pub async fn shut_down(&self) {
        self.agents.kill_all();
        if let Some(chat) = self.chat.get() {
            chat.shut_down().await;
        }
    }

    /// Where this hub serves people, once it has started. Without a
    /// `hub.public_url` this is an address of this machine only.
    pub fn people_url(&self) -> Option<String> {
        Some(self.hub.as_ref()?.public()?.to_string())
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

    /// Starts background work: links to paired nodes and to the hub, the
    /// node listener if other machines connect to this one, and the hub.
    pub async fn start(self: &Arc<Self>) -> Result<(), RpcError> {
        push_node_changes(self);
        let weak = Arc::downgrade(self);
        self.nodes.set_dial(Box::new(move |machine, member| {
            let weak = weak.clone();
            Box::pin(async move {
                let state = weak
                    .upgrade()
                    .ok_or_else(|| RpcError::internal("rigd is stopping"))?;
                if state.hub.is_some() {
                    hub::tunnel(&state, &machine, member).await
                } else {
                    joined::tunnel(&state, &machine).await
                }
            })
        }));
        self.nodes.start_links();
        joined::start(self);
        if node_server::has_peers(self) {
            node_server::ensure_listening(self).await?;
        }
        hub::start(self).await
    }

    fn tokens(&self) -> std::sync::RwLockReadGuard<'_, TokenStore> {
        self.tokens.read().unwrap_or_else(|p| p.into_inner())
    }

    /// Accepts `token` from a machine that paired as `wanted`; returns the
    /// name it goes by here. Another machine of that name keeps its own
    /// token and copies, so this one gets a name of its own, unless it shows
    /// with `replaces` that it is the same machine pairing again.
    fn add_peer(
        &self,
        wanted: &str,
        token: &str,
        replaces: Option<&str>,
    ) -> Result<String, AuthError> {
        let mut tokens = self.tokens.write().unwrap_or_else(|p| p.into_inner());
        let known = replaces
            .and_then(|old| tokens.verify(old))
            .filter(|name| name.starts_with(node_server::PEER_PREFIX))
            .map(str::to_owned);
        let name = known.unwrap_or_else(|| tokens.free_name(wanted));
        tokens.set(&name, token);
        tokens.save(&self.home)?;
        Ok(name)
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
    ws.on_upgrade(move |socket| handle_socket(socket, state, Origin::Local, None))
}

pub(crate) async fn node_rpc_upgrade(
    ws: WebSocketUpgrade,
    State(state): State<Arc<ServerState>>,
    ConnectInfo(from): ConnectInfo<gate::Visitor>,
) -> HttpResponse {
    ws.max_message_size(MAX_MESSAGE)
        .max_frame_size(MAX_MESSAGE)
        .on_upgrade(move |socket| {
            let from = Some((from.addr.ip(), from.gate));
            handle_socket(socket, state, Origin::Node, from)
        })
}

/// Which listener a connection came in on. It decides which tokens count;
/// what the caller may do is up to the [`Principal`] the token stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    /// The loopback listener: this machine's app, browser and CLI.
    Local,
    /// The TLS node listener: paired machines and machines pairing, and on a
    /// hub joined machines and their members.
    Node,
    /// A hub's listener for people.
    People,
}

/// The server's side of a socket.
fn accepted(socket: WebSocket) -> Duplex {
    let (sink, stream) = socket.split();
    let sink = sink.with(|wire: Wire| {
        std::future::ready(Ok::<_, Gone>(match wire {
            Wire::Text(text) => WsMessage::Text(text.into()),
            Wire::Binary(bytes) => WsMessage::Binary(bytes.into()),
            Wire::Ping => WsMessage::Ping(Vec::new().into()),
            Wire::Pong => WsMessage::Pong(Vec::new().into()),
            Wire::Close(frame) => WsMessage::Close(frame.map(|(code, reason)| CloseFrame {
                code,
                reason: reason.into(),
            })),
        }))
    });
    let stream = stream
        .take_while(|message| std::future::ready(message.is_ok()))
        .filter_map(|message| {
            std::future::ready(message.ok().map(|message| match message {
                WsMessage::Text(text) => Wire::Text(text.to_string()),
                WsMessage::Binary(bytes) => Wire::Binary(bytes.to_vec()),
                // axum answers pings itself.
                WsMessage::Ping(_) => Wire::Ping,
                WsMessage::Pong(_) => Wire::Pong,
                WsMessage::Close(frame) => {
                    Wire::Close(frame.map(|f| (f.code, f.reason.to_string())))
                }
            }))
        });
    Duplex {
        sink: Box::pin(sink),
        stream: Box::pin(stream),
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
    /// Bounded notifications of Codex and of the shared chat: a slow socket
    /// makes their sender wait.
    codex_out: mpsc::Sender<String>,
    /// Tasks forwarding agent output to this client, by session id.
    attached: HashMap<String, JoinHandle<()>>,
    principal: Principal,
    /// Its entry in [`Sessions`], for a member's connection.
    session: Option<u64>,
    uploads: HashMap<u32, UploadSlot>,
    /// How those get on; a peer's places in the build queue depend on it.
    progress: Arc<queue::Progress>,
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
    codex: Option<codex::Codex>,
    codex_worktrees: Vec<PathBuf>,
    codex_threads: std::collections::HashSet<String>,
    codex_turns: HashMap<String, String>,
    /// The running `worktree.search`, and `worktree.files`; a newer one
    /// ends it.
    search: worktree_search::Running,
    listing: worktree_search::Running,
    chat: Option<chat::Line>,
    /// Told when what this client had open on the hub is gone, so that it
    /// connects again.
    lost: Arc<tokio::sync::Notify>,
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

/// Serves one accepted socket. `from` is the other machine's address and the
/// gate it stands at, unless the client is on this one.
async fn handle_socket(
    socket: WebSocket,
    state: Arc<ServerState>,
    origin: Origin,
    from: Option<(IpAddr, Gate)>,
) {
    let mut socket = accepted(socket);
    let ip = from.as_ref().map(|(ip, _)| *ip);
    let entering = async {
        let _slot = match ip {
            Some(_) => state.knocking.acquire().await.ok(),
            None => None,
        };
        authenticate(&mut socket, &state, origin, ip).await
    };
    let principal = match tokio::time::timeout(AUTH_TIMEOUT, entering).await {
        Ok(Some(principal)) => principal,
        Ok(None) => return part(&mut socket.stream).await,
        Err(_) => {
            tracing::debug!("client did not authenticate in time");
            let _ = tokio::time::timeout(PARTING, refuse(&mut socket, None)).await;
            return part(&mut socket.stream).await;
        }
    };
    if let Some((_, gate)) = from {
        gate.open();
    }
    match principal {
        Principal::Machine { id, owner } => hub::serve_machine(state, socket, id, owner).await,
        Principal::Member(member) => {
            let session = state.sessions.open(Parties::member(&member.id));
            let principal = Principal::Member(member);
            // Removed since the token was checked?
            if hub::still_valid(&state, &principal) {
                let socket = socket.ending_when_idle();
                answer(socket, state, principal, Some(session), true).await;
            } else {
                drop(session);
                dismiss(&mut socket).await;
            }
        }
        Principal::Agent(turn) => {
            let session = state.sessions.open(Parties {
                turn: Some(turn.turn.clone()),
                ..Parties::member(&turn.member.id)
            });
            let principal = Principal::Agent(turn);
            // Ended since the token was checked?
            if hub::still_valid(&state, &principal) {
                answer(socket, state, principal, Some(session), false).await;
            } else {
                drop(session);
                dismiss(&mut socket).await;
            }
        }
        principal => answer(socket, state, principal, None, false).await,
    }
}

/// Closes the socket of a client whose access ended before it could use it.
async fn dismiss(socket: &mut Duplex) {
    let goodbye = Wire::Close(Some((CLOSE_POLICY, REMOVED.to_owned())));
    let _ = tokio::time::timeout(PARTING, socket.sink.send(goodbye)).await;
    part(&mut socket.stream).await;
}

/// Throws away what still comes in until the other side has closed too, for
/// [`PARTING`] at most. Closing a socket with unread data resets it, and some
/// systems (macOS) then drop what we sent last: the close frame with the reason.
async fn part(stream: &mut (impl futures_util::Stream<Item = Wire> + Unpin)) {
    let rest = async { while stream.next().await.is_some() {} };
    let _ = tokio::time::timeout(PARTING, rest).await;
}

/// Answers an authenticated client until it leaves, or until its `session`
/// is ended.
async fn answer(
    socket: Duplex,
    state: Arc<ServerState>,
    principal: Principal,
    session: Option<Session>,
    ping: bool,
) {
    let Duplex { mut sink, stream } = socket;
    // It is read once more after its end.
    let mut stream = stream.fuse();
    let (out, mut outbox) = mpsc::unbounded_channel::<String>();
    let (codex_out, mut codex_box) = mpsc::channel::<String>(8);
    let (frames, mut frame_box) = mpsc::channel::<Vec<u8>>(FRAME_BACKLOG);
    let (cut, mut is_cut) = tokio::sync::oneshot::channel::<()>();
    let mut writer = tokio::spawn(async move {
        let mut pings = tokio::time::interval(PING_EVERY);
        let mut goodbye = None;
        loop {
            let message = tokio::select! {
                // Text first: replies and logs matter more than images.
                biased;
                Ok(()) = &mut is_cut => {
                    goodbye = Some((CLOSE_POLICY, REMOVED.to_owned()));
                    break;
                }
                text = outbox.recv() => match text {
                    Some(text) => Wire::Text(text),
                    None => break,
                },
                Some(text) = codex_box.recv() => Wire::Text(text),
                _ = pings.tick(), if ping => Wire::Ping,
                Some(frame) = frame_box.recv() => Wire::Binary(frame),
            };
            if sink.send(message).await.is_err() {
                break;
            }
        }
        let _ = sink.send(Wire::Close(goodbye)).await;
        let _ = sink.close().await;
    });
    let lost = Arc::new(tokio::sync::Notify::new());
    let mut conn = Connection {
        chat: None,
        lost: Arc::clone(&lost),
        out,
        codex_out,
        attached: HashMap::new(),
        principal,
        session: session.as_ref().map(|s| s.id),
        uploads: HashMap::new(),
        progress: Arc::default(),
        next_stream: 1,
        builds: HashMap::new(),
        forwards: Vec::new(),
        frames,
        streams: HashMap::new(),
        codex: None,
        codex_worktrees: Vec::new(),
        codex_threads: std::collections::HashSet::new(),
        codex_turns: HashMap::new(),
        search: worktree_search::Running::default(),
        listing: worktree_search::Running::default(),
    };
    match &conn.principal {
        // Every authenticated local client hears about every job and every
        // change to the agent, project, node and member lists.
        Principal::Local => {
            conn.forwards = vec![
                forward(state.jobs.subscribe(), conn.out.clone(), "job", Some),
                forward(
                    state.events.subscribe(),
                    conn.out.clone(),
                    "workspace",
                    |(_, text)| Some(text),
                ),
            ];
        }
        Principal::Member(_) => {
            conn.forwards = vec![
                forward(state.jobs.subscribe(), conn.out.clone(), "job", Some),
                forward(
                    state.events.subscribe(),
                    conn.out.clone(),
                    "workspace",
                    |(name, text)| {
                        principal::EVENTS_FOR_MEMBERS
                            .contains(&name)
                            .then_some(text)
                    },
                ),
            ];
        }
        // For the builds and runs it starts.
        Principal::Agent(_) => {
            conn.forwards = vec![forward(
                state.jobs.subscribe(),
                conn.out.clone(),
                "job",
                Some,
            )];
        }
        Principal::Peer { .. } | Principal::Machine { .. } => {}
    }

    let serving = async {
        while let Some(message) = stream.next().await {
            // Removed while this was on its way: `ended` takes over.
            if conn.session.is_some_and(|id| !state.sessions.is_open(id)) {
                std::future::pending::<()>().await;
            }
            let text = match message {
                Wire::Text(text) => text,
                Wire::Close(_) => return false,
                Wire::Binary(bytes) => {
                    receive_frame(&mut conn, &bytes);
                    continue;
                }
                Wire::Ping | Wire::Pong => continue,
            };
            match serde_json::from_str::<Message>(&text) {
                Ok(Message::Request(request)) if searches(&state, &conn, &request) => {
                    start_search(&state, &mut conn, request);
                }
                Ok(Message::Request(request)) if chat::is_chat_method(&request.method) => {
                    chat::accept(&state, &mut conn, request).await;
                }
                Ok(Message::Request(request)) => {
                    let member_change = request.method.starts_with("member.");
                    let caller = Caller {
                        member: acting_member(&state, &conn),
                        session: conn.session,
                        local: conn.principal == Principal::Local,
                        turn: match &conn.principal {
                            Principal::Agent(turn) => Some(Arc::clone(turn)),
                            _ => None,
                        },
                    };
                    let work = dispatch(&state, &mut conn, request);
                    let reply = principal::acting_for(caller, work).await;
                    conn.send(&reply);
                    // Members can remove themselves, or give up a role.
                    if member_change && !hub::still_valid(&state, &conn.principal) {
                        return false;
                    }
                }
                Ok(Message::Notification(_) | Message::Response(_)) => {}
                Err(e) => conn.send(&Response::err(None, RpcError::parse(e.to_string()))),
            }
        }
        false
    };
    let ended = async {
        match session {
            Some(mut session) => session.ended().await,
            None => std::future::pending().await,
        }
        true
    };
    // This also ends a request in the middle.
    let removed = tokio::select! {
        biased;
        removed = ended => removed,
        removed = serving => removed,
        () = lost.notified() => false,
    };
    if removed {
        tracing::info!("closed a connection whose access was removed");
        // What it started while they were being removed.
        let member = match &conn.principal {
            Principal::Member(member) => Some(&member.id),
            Principal::Agent(turn) => Some(&turn.member.id),
            _ => None,
        };
        if let Some(member) = member.filter(|id| hub::has_left(&state, id)) {
            state.jobs.cancel_started_by(member);
        }
        let _ = cut.send(());
    }
    // From here on nothing it sends is handled.
    drop(conn);
    let limit = if removed { PARTING } else { LINGER };
    let writing = async {
        if tokio::time::timeout(limit, &mut writer).await.is_err() {
            writer.abort();
        }
    };
    tokio::join!(writing, part(&mut stream));
}

/// The member a connection's work is for, if any: on the hub and on joined
/// machines, this machine's own programs act for its member.
fn acting_member(state: &ServerState, conn: &Connection) -> Option<MemberRef> {
    match &conn.principal {
        Principal::Local if !on_this_machine(state, conn) => None,
        Principal::Local => match &state.hub {
            Some(hub) => hub.local_member(),
            None => state.joined.member(),
        },
        Principal::Peer { member, .. } => member.clone(),
        Principal::Member(member) => Some(MemberRef {
            id: member.id.clone(),
            name: member.name.clone(),
        }),
        Principal::Agent(turn) => Some(turn.member.clone()),
        Principal::Machine { .. } => None,
    }
}

/// Reads the first message; returns whom the client is if it is a valid
/// `auth`. A `pair.claim` (on the node listener) or an `invite.claim` (on a
/// hub) is answered instead, and the socket closed.
async fn authenticate(
    socket: &mut Duplex,
    state: &ServerState,
    origin: Origin,
    ip: Option<IpAddr>,
) -> Option<Principal> {
    let request = match socket.next_message().await {
        Some(Wire::Text(text)) => serde_json::from_str::<Request>(&text).ok(),
        _ => None,
    };
    let Some(request) = request else {
        refuse(socket, None).await;
        return None;
    };
    let claims = match request.method.as_str() {
        PairClaim::NAME => origin == Origin::Node,
        InviteClaim::NAME => origin != Origin::Local && state.hub.is_some(),
        _ => false,
    };
    if claims {
        match claim(state, &request, origin, ip) {
            Ok(value) => {
                let _ = send(socket, &Response::ok(request.id, value)).await;
                let _ = socket.sink.send(Wire::Close(None)).await;
            }
            Err(e) if e.code == rig_proto::rpc::code::UNAUTHORIZED => {
                refuse(socket, Some(request)).await;
            }
            Err(e) => {
                let _ = send(socket, &Response::err(Some(request.id), e)).await;
                let _ = socket.sink.send(Wire::Close(None)).await;
            }
        }
        return None;
    }
    let principal = (request.method == Auth::NAME)
        .then(|| parse_params::<AuthParams>(&request).ok())
        .flatten()
        .and_then(|params| who(state, origin, &params.token));
    let Some(principal) = principal else {
        tracing::warn!("refused a connection with a missing or wrong token");
        if let Some(ip) = ip {
            state.throttle.failed(ip, Instant::now());
        }
        refuse(socket, Some(request)).await;
        return None;
    };
    tracing::debug!(?origin, "client authenticated");
    let result = AuthResult {
        protocol_version: rig_proto::PROTOCOL_VERSION,
    };
    send(socket, &Response::ok(request.id, result)).await.ok()?;
    Some(principal)
}

/// Whom `token` stands for on this listener.
fn who(state: &ServerState, origin: Origin, token: &str) -> Option<Principal> {
    // This machine's tokens. The local one opens agents, so it counts on
    // its own listener only, and that listener takes no other.
    let name = state.tokens().verify(token).map(str::to_owned);
    match (origin, name) {
        (Origin::Local, None) => {
            // Or an agent of the shared chat, which runs on this machine.
            let chat = state.chat.get().filter(|_| state.loopback_only)?;
            return chat.turn_of(token).map(Principal::Agent);
        }
        (Origin::Local, Some(name)) => {
            return (name == "local").then_some(Principal::Local);
        }
        (Origin::Node, Some(name)) if name.starts_with(node_server::PEER_PREFIX) => {
            return Some(Principal::Peer { name, member: None });
        }
        _ => {}
    }
    hub::verify(state.hub.as_ref()?, token)
        // Machines come in over pinned TLS only.
        .filter(|p| origin == Origin::Node || matches!(p, Principal::Member(_)))
}

/// Trades a one-time secret for a token, unless this address has been
/// guessing.
fn claim(
    state: &ServerState,
    request: &Request,
    origin: Origin,
    ip: Option<IpAddr>,
) -> Result<serde_json::Value, RpcError> {
    let now = Instant::now();
    if ip.is_some_and(|ip| state.throttle.blocked(ip, now)) {
        tracing::warn!("refused a claim: too many wrong secrets from that address");
        return Err(RpcError::failed("too many attempts; wait a minute"));
    }
    let result = if request.method == PairClaim::NAME {
        parse_params::<PairClaimParams>(request)
            .and_then(|p| node_server::claim(state, &p))
            .and_then(|(_, claimed)| to_value(claimed))
    } else {
        parse_params(request)
            .and_then(|p| hub::claim(state, &p, origin == Origin::Node))
            .and_then(to_value)
    };
    if let (Err(e), Some(ip)) = (&result, ip)
        && e.code == rig_proto::rpc::code::UNAUTHORIZED
    {
        state.throttle.failed(ip, now);
    }
    result
}

/// Sends `unauthorized` (to the request, if there was one) and closes.
async fn refuse(socket: &mut Duplex, request: Option<Request>) {
    let reply = Response::err(request.map(|r| r.id), RpcError::unauthorized());
    let _ = send(socket, &reply).await;
    let _ = socket
        .sink
        .send(Wire::Close(Some((CLOSE_POLICY, "unauthorized".to_owned()))))
        .await;
}

/// Whether the client can only be a program of this computer.
fn on_this_machine(state: &ServerState, conn: &Connection) -> bool {
    state.loopback_only && conn.principal == Principal::Local
}

/// Whether the caller may stop job `id`: it is theirs, it runs on a machine
/// of theirs, or they run the organization.
fn may_stop(state: &ServerState, principal: &Principal, id: &str) -> Result<(), RpcError> {
    let me = match principal {
        Principal::Member(me) => me,
        Principal::Agent(turn) => return its_job(state, turn, id),
        _ => return Ok(()),
    };
    let job = state.jobs.get(id)?.info;
    let owner = if job.node == state.name() {
        state.hub.as_ref().and_then(hub::Hub::local_member)
    } else {
        state.nodes.owner_of(&job.node)
    };
    if me.role >= Role::Admin
        || [job.started_by, owner]
            .iter()
            .flatten()
            .any(|m| m.id == me.id)
    {
        return Ok(());
    }
    Err(RpcError::forbidden(
        "only whoever started a job, the owner of its machine, and admins may stop it",
    ))
}

/// Whether an agent may know of job `id`: only its member's own.
fn its_job(state: &ServerState, turn: &chat::AgentTurn, id: &str) -> Result<(), RpcError> {
    let started_by = state.jobs.get(id)?.info.started_by;
    if started_by.is_some_and(|m| m.id == turn.member.id) {
        return Ok(());
    }
    Err(RpcError::not_found(format!("no job {id}")))
}

/// Whether `path` is in an open project or in a worktree made here: all of
/// this machine that members may name.
async fn in_a_project(state: &ServerState, path: &str) -> bool {
    let Ok(path) = dunce::canonicalize(path) else {
        return false;
    };
    let mut roots = chat::worktrees(state);
    let projects = state.projects.lock().await.list();
    roots.extend(projects.into_iter().map(|p| p.path.into()));
    roots.extend(state.agents.list().into_iter().map(|a| a.worktree.into()));
    roots
        .iter()
        .any(|root| dunce::canonicalize(root).is_ok_and(|root| path.starts_with(root)))
}

/// Requests that may take seconds in a large project. The others on a
/// connection wait for each other, so these are answered on the side:
/// typing in a terminal must not wait for a search.
fn searches(state: &ServerState, conn: &Connection, request: &Request) -> bool {
    [WorktreeFiles::NAME, WorktreeSearch::NAME].contains(&&*request.method)
        && on_this_machine(state, conn)
}

fn start_search(state: &Arc<ServerState>, conn: &mut Connection, request: Request) {
    let running = worktree_search::Running::default();
    let ended = running.flag();
    let list = request.method == WorktreeFiles::NAME;
    // Dropping the older one ends it.
    if list {
        conn.listing = running;
    } else {
        conn.search = running;
    }
    let (state, out) = (Arc::clone(state), conn.out.clone());
    tokio::spawn(async move {
        let result = if list {
            find_files(&state, &request, ended).await
        } else {
            find_text(&state, &request, ended).await
        };
        let reply = match result {
            Ok(value) => Response::ok(request.id, value),
            Err(error) => Response::err(Some(request.id), error),
        };
        let text = serde_json::to_string(&reply).expect("protocol types always serialize");
        let _ = out.send(text);
    });
}

async fn find_files(
    state: &ServerState,
    request: &Request,
    ended: Arc<AtomicBool>,
) -> Result<serde_json::Value, RpcError> {
    let p = parse_params::<WorktreeFilesParams>(request)?;
    if !p.path.is_empty() {
        return Err(RpcError::invalid_params("`path` must be empty"));
    }
    let (root, _) = worktree_access(state, &p.repo, &p.worktree, p.agent_id.as_deref()).await?;
    blocking(move || to_value(worktree_search::files(&root, &ended))).await
}

async fn find_text(
    state: &ServerState,
    request: &Request,
    ended: Arc<AtomicBool>,
) -> Result<serde_json::Value, RpcError> {
    let p = parse_params::<WorktreeSearchParams>(request)?;
    let (root, _) = worktree_access(state, &p.repo, &p.worktree, p.agent_id.as_deref()).await?;
    blocking(move || worktree_search::search(&root, &p, &ended).and_then(to_value)).await
}

async fn dispatch(state: &Arc<ServerState>, conn: &mut Connection, request: Request) -> Response {
    tracing::debug!(method = request.method, "call");
    let id = request.id.clone();
    if !conn.principal.allows(&request.method) {
        return Response::err(Some(id), RpcError::method_not_found(&request.method));
    }
    // Principal::Local comes in on the normal listener, which may be
    // configured on a non-loopback interface. Never expose the bridge, or
    // the organization's keys, on that listener.
    let org = principal::is_org_method(&request.method);
    let may_be_remote = org && conn.principal != Principal::Local;
    if (request.method.starts_with("codex.")
        || request.method.starts_with("worktree.")
        || request.method == ProviderDetect::NAME
        || org)
        && !may_be_remote
        && !on_this_machine(state, conn)
    {
        return Response::err(Some(id), RpcError::method_not_found(&request.method));
    }
    if let Principal::Agent(turn) = &conn.principal {
        if !hub::still_valid(state, &conn.principal) {
            return Response::err(Some(id), RpcError::unauthorized());
        }
        let path = request.params.get("path").and_then(|p| p.as_str());
        if conn.principal.must_stay_in_projects(&request.method)
            && !dunce::canonicalize(path.unwrap_or_default())
                .is_ok_and(|path| path.starts_with(&turn.worktree))
        {
            let error = RpcError::forbidden("that folder is not in this thread's worktree");
            return Response::err(Some(id), error);
        }
    } else if conn.principal.must_stay_in_projects(&request.method) {
        let path = request.params.get("path").and_then(|p| p.as_str());
        if !in_a_project(state, path.unwrap_or_default()).await {
            let error = RpcError::forbidden("open a project of the hub; that folder is not in one");
            return Response::err(Some(id), error);
        }
    }
    if org {
        return match hub::call(state, &conn.principal, &request).await {
            Ok(value) => Response::ok(id, value),
            Err(error) => Response::err(Some(id), error),
        };
    }
    let asker = Asker::of(&principal::caller());
    let result = match request.method.as_str() {
        NodeInfoMethod::NAME => to_value(state.node_info()),
        // PATH entries and symlinks can lead to slow network volumes.
        ProviderDetect::NAME => tokio::time::timeout(
            Duration::from_secs(4),
            blocking(|| to_value(providers::detect())),
        )
        .await
        .unwrap_or_else(|_| Err(RpcError::failed("Provider detection timed out"))),
        Auth::NAME => Err(RpcError::invalid_request("already authenticated")),
        CodexStart::NAME => {
            if conn.codex.as_mut().is_some_and(|codex| !codex.running()) {
                conn.codex = None;
                conn.codex_threads.clear();
                conn.codex_turns.clear();
            }
            if conn.codex.is_none() {
                match codex::Codex::start(conn.codex_out.clone()).await {
                    Ok(codex) => {
                        conn.codex = Some(codex);
                        to_value(())
                    }
                    Err(e) => Err(e),
                }
            } else {
                to_value(())
            }
        }
        CodexStop::NAME => {
            conn.codex = None;
            conn.codex_threads.clear();
            conn.codex_turns.clear();
            to_value(())
        }
        CodexAccount::NAME => match &conn.codex {
            Some(codex) => codex.account().await.and_then(to_value),
            None => Err(RpcError::failed("Codex is not started")),
        },
        CodexLoginStart::NAME => match &conn.codex {
            Some(codex) => codex
                .login()
                .await
                .map(|auth_url| rig_proto::methods::CodexLoginResult { auth_url })
                .and_then(to_value),
            None => Err(RpcError::failed("Codex is not started")),
        },
        CodexModels::NAME => match &conn.codex {
            Some(codex) => codex.models().await.and_then(to_value),
            None => Err(RpcError::failed("Codex is not started")),
        },
        CodexCapabilities::NAME => match &conn.codex {
            Some(codex) => to_value(rig_proto::methods::CodexCapabilitiesResult {
                plan: codex.supports_plan(),
            }),
            None => Err(RpcError::failed("Codex is not started")),
        },
        CodexUserInputRespond::NAME => match parse_params::<CodexUserInputResponse>(&request) {
            Ok(p) if conn.codex_turns.get(&p.turn_id) != Some(&p.thread_id) => {
                Err(RpcError::invalid_params("Unknown Codex turn"))
            }
            Ok(p) => match &conn.codex {
                Some(codex) => codex.respond(p).await.and_then(to_value),
                None => Err(RpcError::failed("Codex is not started")),
            },
            Err(e) => Err(e),
        },
        CodexWorktreeCreate::NAME => match parse_params::<CodexWorktreeParams>(&request) {
            Ok(p) => {
                let repo = dunce::canonicalize(&p.repo);
                let projects = state.projects.lock().await.list();
                let project = repo.as_ref().ok().and_then(|path| {
                    projects.iter().find(|project| {
                        dunce::canonicalize(&project.path).is_ok_and(|candidate| candidate == *path)
                    })
                });
                if project.is_none() {
                    Err(RpcError::invalid_params("Select an open project"))
                } else {
                    let repo = repo.expect("checked above");
                    let source = p
                        .checkout
                        .or_else(|| project.and_then(|p| p.selected_checkout.clone()))
                        .unwrap_or_else(|| repo.to_string_lossy().into_owned());
                    match new_chat_worktree(state, &repo, Path::new(&source), "rig/codex-").await {
                        Ok(result) => {
                            conn.codex_worktrees.push(PathBuf::from(&result.path));
                            to_value(result)
                        }
                        Err(e) => Err(e),
                    }
                }
            }
            Err(e) => Err(e),
        },
        CodexThreadStart::NAME => match parse_params::<CodexThreadParams>(&request) {
            Ok(p) => {
                let cwd = dunce::canonicalize(&p.cwd);
                let allowed = cwd.as_ref().is_ok_and(|path| {
                    conn.codex_worktrees.iter().any(|tree| {
                        dunce::canonicalize(tree).is_ok_and(|candidate| candidate == *path)
                    })
                });
                if !allowed {
                    Err(RpcError::invalid_params(
                        "Select a worktree created by this chat connection",
                    ))
                } else if let Some(codex) = &conn.codex {
                    let path = cwd.expect("checked above");
                    match codex
                        .thread(&path.to_string_lossy(), p.model.as_deref())
                        .await
                    {
                        Ok(thread_id) => {
                            conn.codex_threads.insert(thread_id.clone());
                            to_value(rig_proto::methods::CodexThreadResult { thread_id })
                        }
                        Err(e) => Err(e),
                    }
                } else {
                    Err(RpcError::failed("Codex is not started"))
                }
            }
            Err(e) => Err(e),
        },
        CodexTurnStart::NAME => match parse_params::<CodexTurnParams>(&request) {
            Ok(p) if p.text.trim().is_empty() || p.text.len() > 100_000 => Err(
                RpcError::invalid_params("Message must contain 1 to 100000 bytes"),
            ),
            Ok(p) if !conn.codex_threads.contains(&p.thread_id) => {
                Err(RpcError::invalid_params("Unknown Codex thread"))
            }
            Ok(p) => match &conn.codex {
                Some(codex) => match codex
                    .turn(&p.thread_id, &p.text, p.effort.as_deref(), p.plan)
                    .await
                {
                    Ok(turn_id) => {
                        conn.codex_turns.insert(turn_id.clone(), p.thread_id);
                        to_value(rig_proto::methods::CodexTurnResult { turn_id })
                    }
                    Err(e) => Err(e),
                },
                None => Err(RpcError::failed("Codex is not started")),
            },
            Err(e) => Err(e),
        },
        CodexTurnCancel::NAME => match parse_params::<CodexCancelParams>(&request) {
            Ok(p) if conn.codex_turns.get(&p.turn_id) != Some(&p.thread_id) => {
                Err(RpcError::invalid_params("Unknown Codex turn"))
            }
            Ok(p) => match &conn.codex {
                Some(codex) => codex
                    .cancel(&p.thread_id, &p.turn_id)
                    .await
                    .and_then(to_value),
                None => Err(RpcError::failed("Codex is not started")),
            },
            Err(e) => Err(e),
        },
        AgentSpawn::NAME => match parse_params::<AgentSpawnParams>(&request) {
            Ok(mut params) => {
                // When no base was requested, a project opened through a linked
                // checkout should start at that checkout's committed HEAD.
                // Explicit bases and unregistered repositories keep their
                // existing semantics.
                if params.base.is_some() && params.checkout.is_some() {
                    return Response::err(
                        Some(id),
                        RpcError::invalid_params("Choose either a checkout or an explicit base"),
                    );
                }
                let selected = if params.base.is_none() && params.checkout.is_some() {
                    params.checkout.clone()
                } else if params.base.is_none() {
                    let repo = dunce::canonicalize(&params.repo).ok();
                    state
                        .projects
                        .lock()
                        .await
                        .list()
                        .into_iter()
                        .find_map(|p| {
                            (dunce::canonicalize(&p.path).ok() == repo && repo.is_some())
                                .then_some(p.selected_checkout)
                                .flatten()
                        })
                } else {
                    None
                };
                async {
                    if let Some(selected) = selected {
                        let checkout = checkout_root(Path::new(&selected)).await?;
                        let common = git_read_with_timeout(
                            async {
                                worktree::repo_root(&checkout).await.map_err(|_| {
                                    RpcError::failed("Cannot inspect project repository")
                                })
                            },
                            GIT_READ_TIMEOUT,
                        )
                        .await?;
                        let common = dunce::canonicalize(common)
                            .map_err(|_| RpcError::invalid_params("Invalid checkout repository"))?;
                        let repo = dunce::canonicalize(&params.repo)
                            .map_err(|_| RpcError::invalid_params("Invalid project repository"))?;
                        if common != repo {
                            return Err(RpcError::invalid_params(
                                "Checkout does not belong to this project",
                            ));
                        }
                        params.base = Some(
                            git_read_with_timeout(
                                async {
                                    worktree::head(&checkout)
                                        .await
                                        .map_err(|_| RpcError::failed("Cannot read checkout HEAD"))
                                },
                                GIT_READ_TIMEOUT,
                            )
                            .await?,
                        );
                    }
                    state.agents.spawn(params).await.and_then(to_value)
                }
                .await
            }
            Err(e) => Err(e),
        },
        AgentList::NAME => to_value(state.agents.list()),
        WorktreeList::NAME | WorktreeRead::NAME => {
            match parse_params::<WorktreeFilesParams>(&request) {
                Ok(p) => match worktree_access(state, &p.repo, &p.worktree, p.agent_id.as_deref())
                    .await
                {
                    Ok((root, _)) => {
                        let list = request.method == WorktreeList::NAME;
                        tokio::task::spawn_blocking(move || {
                            if list {
                                worktree_files::list(&root, &p.path).and_then(to_value)
                            } else {
                                worktree_files::read(&root, &p.path).and_then(to_value)
                            }
                        })
                        .await
                        .unwrap_or_else(|_| Err(RpcError::failed("Could not inspect worktree")))
                    }
                    Err(e) => Err(e),
                },
                Err(e) => Err(e),
            }
        }
        WorktreeDiff::NAME => match parse_params::<WorktreeDiffParams>(&request) {
            Ok(p) => match worktree_access(state, &p.repo, &p.worktree, None).await {
                Ok((root, Some(base))) => worktree::diff(&root, &base, AGENT_DIFF_MAX_PATCH)
                    .await
                    .map_err(|e| RpcError::failed(e.to_string()))
                    .and_then(to_value),
                Ok(_) => Err(RpcError::invalid_params("No chat worktree base")),
                Err(e) => Err(e),
            },
            Err(e) => Err(e),
        },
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
        ProjectAudit::NAME => match parse_params::<ProjectPathParams>(&request) {
            Ok(p) => audit_project(p.path).await.and_then(to_value),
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
        BuildCancel::NAME | RunStop::NAME => parse_params::<JobIdParams>(&request)
            .and_then(|p| {
                may_stop(state, &conn.principal, &p.job_id)?;
                state.jobs.cancel(&p.job_id)
            })
            .and_then(to_value),
        JobList::NAME => {
            let mut jobs = state.jobs.list();
            if let Principal::Agent(turn) = &conn.principal {
                let its = |m: &MemberRef| m.id == turn.member.id;
                jobs.retain(|job| job.started_by.as_ref().is_some_and(its));
            }
            to_value(jobs)
        }
        JobGet::NAME => parse_params::<JobIdParams>(&request)
            .and_then(|p| {
                if let Principal::Agent(turn) = &conn.principal {
                    its_job(state, turn, &p.job_id)?;
                }
                state.jobs.get(&p.job_id)
            })
            .and_then(to_value),
        XcodeListMethod::NAME => match parse_params::<XcodeListParams>(&request) {
            Ok(p) => build::node_list(state, conn.principal.peer_name(), p)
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
            let cancel = build::node_build(state, conn.out.clone(), conn.principal.guest(), p)?;
            conn.builds.insert(id, cancel);
            to_value(())
        }),
        XcodeCancel::NAME => parse_params::<JobIdParams>(&request).and_then(|p| {
            let place = conn.builds.remove(&queue::place_key(&p.job_id));
            for cancel in [conn.builds.remove(&p.job_id), place].into_iter().flatten() {
                let _ = cancel.send(());
            }
            to_value(())
        }),
        QueueEnter::NAME => parse_params::<QueueEnterParams>(&request).and_then(|p| {
            conn.builds.retain(|_, cancel| !cancel.is_closed());
            let key = queue::place_key(&p.job_id);
            let leave = queue::node_enter(
                state,
                conn.out.clone(),
                conn.principal.guest(),
                Arc::clone(&conn.progress),
                p,
            )?;
            conn.builds.insert(key, leave);
            to_value(())
        }),
        AndroidList::NAME => android::list(state, asker).await.and_then(to_value),
        AndroidBoot::NAME => match parse_params::<AndroidDeviceParams>(&request) {
            Ok(p) => android::boot(state, asker, p.device.as_deref())
                .await
                .and_then(to_value),
            Err(e) => Err(e),
        },
        AndroidScreenshot::NAME => match parse_params::<AndroidDeviceParams>(&request) {
            Ok(p) => android::screenshot(state, asker, p.device.as_deref())
                .await
                .and_then(to_value),
            Err(e) => Err(e),
        },
        AndroidSnapshot::NAME => match parse_params::<AndroidDeviceParams>(&request) {
            Ok(p) => android::snapshot(state, asker, p.device.as_deref(), !p.quick)
                .await
                .and_then(to_value),
            Err(e) => Err(e),
        },
        AndroidAct::NAME => match parse_params::<AndroidActParams>(&request) {
            Ok(p) => android::act(state, asker, p).await.and_then(to_value),
            Err(e) => Err(e),
        },
        AndroidStreamStart::NAME => match parse_params::<AndroidStreamParams>(&request) {
            Ok(p) => {
                conn.streams.retain(|_, task| !task.is_finished());
                if conn.streams.contains_key(&p.stream) {
                    Err(RpcError::invalid_params(format!(
                        "stream {} is already running",
                        p.stream
                    )))
                } else {
                    let frames = conn.frames.clone();
                    match android::stream_start(state, asker, p.device.as_deref(), frames, p.stream)
                        .await
                    {
                        Ok((simulator, task)) => {
                            conn.streams.insert(p.stream, task);
                            to_value(simulator)
                        }
                        Err(e) => Err(e),
                    }
                }
            }
            Err(e) => Err(e),
        },
        AndroidRun::NAME => parse_params::<AndroidRunParams>(&request).and_then(|p| {
            conn.builds.retain(|_, cancel| !cancel.is_closed());
            if conn.builds.contains_key(&p.job_id) {
                return Err(RpcError::invalid_params(format!(
                    "job {} is already running",
                    p.job_id
                )));
            }
            let id = p.job_id.clone();
            let cancel = android::node_run(state, conn.out.clone(), conn.principal.guest(), p)?;
            conn.builds.insert(id, cancel);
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
            let cancel = sim::node_run(state, conn.out.clone(), conn.principal.guest(), p)?;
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

/// The folder to read, and the commit a chat's worktree started from.
async fn worktree_access(
    state: &ServerState,
    repo: &str,
    tree: &str,
    agent_id: Option<&str>,
) -> Result<(PathBuf, Option<String>), RpcError> {
    let repo =
        dunce::canonicalize(repo).map_err(|_| RpcError::invalid_params("Invalid project"))?;
    let open = state
        .projects
        .lock()
        .await
        .list()
        .iter()
        .any(|p| dunce::canonicalize(&p.path).is_ok_and(|path| path == repo));
    if !open {
        return Err(RpcError::invalid_params("Select an open project"));
    }
    let tree =
        dunce::canonicalize(tree).map_err(|_| RpcError::invalid_params("Worktree unavailable"))?;
    if let Some(id) = agent_id {
        let (info, _) = state.agents.get(id)?;
        if dunce::canonicalize(&info.repo).is_ok_and(|p| p == repo)
            && dunce::canonicalize(&info.worktree).is_ok_and(|p| p == tree)
        {
            return Ok((tree, None));
        }
        return Err(RpcError::invalid_params(
            "Worktree does not belong to this agent",
        ));
    }
    let base = state
        .chat_worktrees
        .read()
        .expect("worktree registry")
        .get(&tree)
        .filter(|(owner, _)| *owner == repo)
        .map(|(_, base)| base.clone());
    if base.is_some() || tree == repo {
        return Ok((tree, base));
    }
    // Another checkout of the project, such as one a chat was started on.
    let owner = git_read_with_timeout(
        async {
            worktree::repo_root(&tree)
                .await
                .map_err(|_| RpcError::invalid_params("Select a folder of this project"))
        },
        GIT_READ_TIMEOUT,
    )
    .await?;
    if dunce::canonicalize(owner).is_ok_and(|owner| owner == repo) {
        Ok((tree, None))
    } else {
        Err(RpcError::invalid_params("Select a folder of this project"))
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

/// Reads the project's files only; it need not be in the project list.
async fn audit_project(path: String) -> Result<AuditReport, RpcError> {
    let root = PathBuf::from(path);
    if !root.is_absolute() {
        return Err(RpcError::invalid_params("the path must be absolute"));
    }
    blocking(move || rig_core::audit::audit(&root).map_err(|e| RpcError::failed(e.to_string())))
        .await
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
    let _working = conn.progress.working();
    let store = state.sync_store.clone();
    let peer = rig_core::sync::peer_folder(conn.principal.peer_name());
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
    let _working = conn.progress.working();
    let store = state.sync_store.clone();
    let peer = rig_core::sync::peer_folder(conn.principal.peer_name());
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
    let _working = conn.progress.working();
    let peer = rig_core::sync::peer_folder(conn.principal.peer_name());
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
    if let UploadSlot::Open(upload) = slot {
        match upload.write(payload) {
            Ok(()) => conn.progress.received(payload.len()),
            Err(e) => *slot = UploadSlot::Failed(e.to_string()),
        }
    }
}

const GIT_READ_TIMEOUT: Duration = Duration::from_secs(10);

async fn git_read_with_timeout<T>(
    future: impl Future<Output = Result<T, RpcError>>,
    timeout: Duration,
) -> Result<T, RpcError> {
    tokio::time::timeout(timeout, future).await.map_err(|_| {
        RpcError::failed("Git did not respond. Check access to the selected checkout and its main repository, then try again.")
    })?
}

/// The checkout containing a chosen folder, including linked worktrees.
async fn checkout_root(path: &Path) -> Result<PathBuf, RpcError> {
    let output = git_read_with_timeout(
        async {
            tokio::process::Command::new("git")
                .arg("-C")
                .arg(path)
                .args(["rev-parse", "--show-toplevel"])
                .env("GIT_TERMINAL_PROMPT", "0")
                .kill_on_drop(true)
                .output()
                .await
                .map_err(|_| RpcError::failed("Cannot inspect checkout"))
        },
        GIT_READ_TIMEOUT,
    )
    .await?;
    if !output.status.success() {
        return Err(RpcError::invalid_params("Select a Git checkout"));
    }
    let root =
        String::from_utf8(output.stdout).map_err(|_| RpcError::failed("Invalid checkout path"))?;
    dunce::canonicalize(root.trim_end_matches(['\n', '\r']))
        .map_err(|_| RpcError::failed("Cannot open checkout"))
}

/// Makes a worktree for a chat, and remembers what it started from.
async fn new_chat_worktree(
    state: &ServerState,
    repo: &Path,
    source: &Path,
    prefix: &str,
) -> Result<rig_proto::methods::CodexWorktreeResult, RpcError> {
    let root = state.home.join("worktrees");
    let _guard = state.codex_worktree_lock.lock().await;
    let made = create_chat_worktree(repo, source, &root, prefix).await?;
    if let Ok(path) = dunce::canonicalize(&made.path) {
        state
            .chat_worktrees
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .insert(path, (repo.to_owned(), made.base_commit.clone()));
    }
    Ok(made)
}

/// Start a new chat at the selected checkout's committed HEAD, not the main
/// checkout's HEAD. Uncommitted and untracked files are never copied.
async fn create_chat_worktree(
    repo: &Path,
    source: &Path,
    root: &Path,
    prefix: &str,
) -> Result<rig_proto::methods::CodexWorktreeResult, RpcError> {
    let source = checkout_root(source).await?;
    let common = git_read_with_timeout(
        async {
            worktree::repo_root(&source)
                .await
                .map_err(|_| RpcError::invalid_params("Invalid checkout"))
        },
        GIT_READ_TIMEOUT,
    )
    .await?;
    let common =
        dunce::canonicalize(common).map_err(|_| RpcError::invalid_params("Invalid checkout"))?;
    let repo =
        dunce::canonicalize(repo).map_err(|_| RpcError::invalid_params("Invalid project"))?;
    if common != repo {
        return Err(RpcError::invalid_params(
            "Checkout does not belong to this project",
        ));
    }
    let base_commit = git_read_with_timeout(
        async {
            worktree::head(&source)
                .await
                .map_err(|_| RpcError::failed("Cannot read checkout HEAD"))
        },
        GIT_READ_TIMEOUT,
    )
    .await?;
    let branch = git_read_with_timeout(
        async {
            worktree::free_branch(&repo, prefix, root)
                .await
                .map_err(|_| RpcError::failed("Could not create the worktree"))
        },
        GIT_READ_TIMEOUT,
    )
    .await?;
    let tree = worktree::create_new(&repo, &branch, &base_commit, root)
        .await
        .map_err(|_| RpcError::failed("Could not create the worktree"))?;
    Ok(rig_proto::methods::CodexWorktreeResult {
        path: tree.path.to_string_lossy().into_owned(),
        branch: tree.branch,
        source_checkout: source.to_string_lossy().into_owned(),
        base_commit,
    })
}

async fn open_project(state: &ServerState, path: &str) -> Result<Project, RpcError> {
    // `project.open` historically reports a non-Git folder as FAILED;
    // preserve that public contract while retaining the checkout validation.
    let checkout = checkout_root(Path::new(path))
        .await
        .map_err(|e| RpcError::failed(e.message))?;
    let root = git_read_with_timeout(
        async {
            worktree::repo_root(&checkout)
                .await
                .map_err(|e| RpcError::failed(e.to_string()))
        },
        GIT_READ_TIMEOUT,
    )
    .await?;
    let root = dunce::canonicalize(root).map_err(|_| RpcError::failed("Cannot open project"))?;
    let mut projects = state.projects.lock().await;
    let (project, changed) = projects.add_with_checkout(&root, &checkout);
    if changed {
        projects
            .save(&state.home)
            .map_err(|e| RpcError::failed(error_chain(&e)))?;
        projects_changed(state, &projects);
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
    projects_changed(state, &projects);
    state.events.push::<ProjectChanged>(ProjectChangedParams {
        projects: projects.list(),
    });
    projects
        .save(&state.home)
        .map_err(|e| RpcError::failed(error_chain(&e)))
}

fn projects_changed(state: &ServerState, projects: &ProjectStore) {
    let now = projects.list();
    let mut open = state
        .open_projects
        .write()
        .unwrap_or_else(|p| p.into_inner());
    let before = std::mem::replace(&mut *open, now);
    let closed = before
        .iter()
        .filter(|p| open.iter().all(|now| now.path != p.path));
    if let Some(chat) = state.chat.get() {
        closed.for_each(|project| chat.project_closed(&project.path));
    }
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

/// Sends the notifications that `pick` lets through to a client.
fn forward<E: Clone + Send + 'static>(
    mut events: broadcast::Receiver<E>,
    out: mpsc::UnboundedSender<String>,
    what: &'static str,
    pick: fn(E) -> Option<Arc<str>>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            match events.recv().await {
                Ok(event) => {
                    if let Some(text) = pick(event)
                        && out.send(text.to_string()).is_err()
                    {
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

async fn send(socket: &mut Duplex, message: &impl Serialize) -> Result<(), Gone> {
    let text = serde_json::to_string(message).expect("protocol types always serialize");
    socket.send_text(text).await
}

#[cfg(test)]
mod tests {
    use rig_proto::methods::{DiscoveredNode, NodeEntry, NodeLink, PairedNode};

    use super::is_paired;

    #[cfg(unix)]
    #[tokio::test]
    async fn git_read_timeout_returns_actionable_error() {
        let mut child = tokio::process::Command::new("/bin/sleep")
            .arg("30")
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let result = super::git_read_with_timeout(
            async move {
                child
                    .wait()
                    .await
                    .map_err(|_| rig_proto::rpc::RpcError::failed("fixture failed"))
            },
            std::time::Duration::from_millis(50),
        )
        .await;
        let error = result.unwrap_err();
        assert!(error.message.contains("did not respond"));
        assert!(error.message.contains("checkout"));
    }

    fn git(dir: &std::path::Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", dir.join(".fixture-no-gitconfig"))
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    #[tokio::test]
    async fn chat_uses_selected_linked_checkout_head_and_keeps_dirty_changes_out() {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q"]);
        // Git for Windows checks files out with CRLF by default; the test
        // compares file contents byte for byte.
        git(&repo, &["config", "core.autocrlf", "false"]);
        let no_hooks = temp.path().join("no-hooks");
        std::fs::create_dir(&no_hooks).unwrap();
        git(
            &repo,
            &["config", "core.hooksPath", no_hooks.to_str().unwrap()],
        );
        std::fs::write(repo.join("file"), "main\n").unwrap();
        git(&repo, &["add", "file"]);
        git(&repo, &["commit", "-qm", "main"]);
        let main_head = git(&repo, &["rev-parse", "HEAD"]);
        let linked = temp.path().join("linked");
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-qb",
                "linked-branch",
                linked.to_str().unwrap(),
            ],
        );
        std::fs::write(linked.join("file"), "linked committed\n").unwrap();
        git(&linked, &["add", "file"]);
        git(&linked, &["commit", "-qm", "linked"]);
        let linked_head = git(&linked, &["rev-parse", "HEAD"]);
        assert_ne!(main_head, linked_head);
        let repo_canonical = dunce::canonicalize(&repo).unwrap();
        let linked_canonical = dunce::canonicalize(&linked).unwrap();
        let state_home = temp.path().join("rig-home");
        let state =
            super::ServerState::new(rig_core::auth::TokenStore::default(), state_home.clone())
                .unwrap();
        let initial = super::open_project(&state, repo.to_str().unwrap())
            .await
            .unwrap();
        assert_eq!(
            initial.selected_checkout.as_deref(),
            Some(repo_canonical.to_str().unwrap())
        );
        let selected = super::open_project(&state, linked.to_str().unwrap())
            .await
            .unwrap();
        assert_eq!(selected.path, initial.path);
        assert_eq!(
            selected.selected_checkout.as_deref(),
            Some(linked_canonical.to_str().unwrap())
        );
        let reloaded = rig_core::projects::ProjectStore::load(&state_home).unwrap();
        assert_eq!(reloaded.list().len(), 1);
        assert_eq!(
            reloaded.list()[0].selected_checkout.as_deref(),
            Some(linked_canonical.to_str().unwrap())
        );
        std::fs::write(linked.join("file"), "uncommitted\n").unwrap();
        std::fs::write(linked.join("untracked"), "private\n").unwrap();

        let result =
            super::create_chat_worktree(&repo, &linked, &temp.path().join("chat"), "rig/codex-")
                .await
                .unwrap();
        let created = std::path::Path::new(&result.path);
        assert_eq!(result.base_commit, linked_head);
        assert_eq!(git(created, &["rev-parse", "HEAD"]), linked_head);
        assert_eq!(
            std::fs::read_to_string(created.join("file")).unwrap(),
            "linked committed\n"
        );
        assert!(!created.join("untracked").exists());
        assert_eq!(
            std::fs::read_to_string(linked.join("file")).unwrap(),
            "uncommitted\n"
        );
        let other = temp.path().join("other");
        std::fs::create_dir(&other).unwrap();
        git(&other, &["init", "-q"]);
        assert!(
            super::create_chat_worktree(&repo, &other, &temp.path().join("chat"), "rig/codex-")
                .await
                .is_err()
        );
        // Another process creates the chosen branch after free_branch returns.
        // The chat must refuse it, not check it out at the wrong commit.
        let chat_root = temp.path().join("chat");
        let chosen = rig_core::worktree::free_branch(&repo, "rig/codex-", &chat_root)
            .await
            .unwrap();
        git(&repo, &["branch", &chosen, &main_head]);
        assert!(
            rig_core::worktree::create_new(&repo, &chosen, &linked_head, &chat_root)
                .await
                .is_err()
        );
        assert_eq!(git(&repo, &["rev-parse", &chosen]), main_head);
        assert!(!rig_core::worktree::worktree_path(&chat_root, &repo_canonical, &chosen).exists());
    }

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
            machine: None,
        }];
        assert!(is_paired(&found("192.168.100.9", "3ae4bfb4"), &paired));
        // An older rigd's announcement, still cached, at the same address.
        assert!(is_paired(&found("192.168.100.103", "fbbd901f"), &paired));
        assert!(!is_paired(&found("192.168.100.9", "fbbd901f"), &paired));
        assert!(!is_paired(&found("192.168.100.9", ""), &paired));
    }
}
