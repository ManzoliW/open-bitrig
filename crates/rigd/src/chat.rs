//! The shared chat (docs/decisions/027) on a hub: who may use it, how
//! members sign in to the agents they run there, and the tools their agents
//! get. On a joined machine, the way to the hub's chat for this machine's
//! own programs.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock, Weak};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use futures_util::future::BoxFuture;
use rig_agent::{Event, Session, SpawnOptions, Status};
use rig_chat::provider::{ClaudeCode, Codex, Provider};
use rig_chat::{
    Access, Ask, Chat, CredentialHomes, Credentials, Host, Programs, Store, Tools, TurnInfo,
    Worktree,
};
use rig_core::auth::{MCP_TOKEN_ENV, MCP_URL_ENV};
use rig_core::client::Client;
use rig_core::hub::db::DB_FILE;
use rig_proto::chat::*;
use rig_proto::hub::MemberRef;
use rig_proto::methods::{Method, NotificationMethod, Project};
use rig_proto::rpc::{Notification, Request, Response, RpcError};
use serde_json::Value;
use tokio::sync::{Notify, Semaphore, mpsc};
use tokio::task::JoinHandle;

use crate::hub::Hub;
use crate::principal::{self, Principal};
use crate::{Connection, ServerState, joined, parse_params, providers, to_value};

/// The members' logins, in rigd's home folder.
const LOGINS: &str = "chat-logins";
/// Requests of one connection that wait for their turn; then its socket does.
const WAITING: usize = 32;
/// Slow requests of one connection that run at once.
const AT_ONCE: usize = 8;
/// How long a sign-in command may take.
const LOGIN_TIME: Duration = Duration::from_secs(600);
const MAX_KEY: usize = 1024;

/// What serves the chat, when it is not what this machine has.
pub struct ChatSetup {
    pub programs: Programs,
    pub providers: Vec<(ChatProvider, Arc<dyn Provider>)>,
}

impl ChatSetup {
    fn system() -> Self {
        let programs = Programs {
            codex: providers::preferred_program("codex"),
            claude: providers::preferred_program("claude"),
        };
        let codex: Arc<dyn Provider> = Arc::new(Codex::new(programs.codex.clone()));
        let claude: Arc<dyn Provider> = Arc::new(ClaudeCode::new(programs.claude.clone()));
        Self {
            programs,
            providers: vec![(ChatProvider::Codex, codex), (ChatProvider::Claude, claude)],
        }
    }
}

/// A hub's chat.
pub(crate) struct HubChat {
    chat: Chat,
    homes: Arc<CredentialHomes>,
    turns: Arc<Turns>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn internal(e: impl std::fmt::Display) -> RpcError {
    tracing::error!("the shared chat: {e}");
    RpcError::internal("the shared chat failed; the hub's log says why")
}

/// Opens the chat in the hub's database. Called once, before anyone can
/// connect.
pub(crate) fn start(state: &Arc<ServerState>, hub: &Hub) -> Result<(), RpcError> {
    let setup = lock(&state.chat_setup)
        .take()
        .unwrap_or_else(ChatSetup::system);
    let homes = CredentialHomes::new(state.home.join(LOGINS), setup.programs)
        .remove_env(crate::env::agent_env_denylist());
    // Those of members removed just before rigd stopped.
    let members = hub.db.members().map_err(internal)?;
    if let Err(e) = homes.keep_only(members.iter().map(|m| m.id.as_str())) {
        tracing::error!("cannot delete the logins of removed members: {e}");
    }
    let homes = Arc::new(homes);
    let turns = Arc::new(Turns::default());
    let host = HubHost {
        state: Arc::downgrade(state),
        turns: Arc::clone(&turns),
    };
    let store = Store::open(&state.home.join(DB_FILE)).map_err(internal)?;
    let credentials: Arc<dyn Credentials> = Arc::clone(&homes) as _;
    let chat = Chat::new(store, Arc::new(host), credentials, setup.providers).map_err(internal)?;
    let _ = state.chat.set(HubChat { chat, homes, turns });
    Ok(())
}

impl HubChat {
    pub(crate) async fn shut_down(&self) {
        self.chat.shut_down().await;
    }

    /// The turn whose agent has `token`.
    pub(crate) fn turn_of(&self, token: &str) -> Option<Arc<AgentTurn>> {
        lock(&self.turns.0).get(token).cloned()
    }

    pub(crate) fn runs(&self, turn: &AgentTurn) -> bool {
        lock(&self.turns.0).values().any(|t| **t == *turn)
    }

    /// Stops what a removed member's access was used for, then deletes their
    /// logins. Their token no longer works by now.
    pub(crate) fn member_removed(&self, id: &str) {
        let (chat, homes, id) = (self.chat.clone(), Arc::clone(&self.homes), id.to_owned());
        tokio::spawn(async move {
            chat.stop_turns(|thread, author| thread.owner.id == id || author.id == id)
                .await;
            if let Err(e) = homes.forget(&id) {
                tracing::error!("cannot delete a removed member's logins: {e}");
            }
        });
    }

    pub(crate) fn project_closed(&self, path: &str) {
        let (chat, path) = (self.chat.clone(), path.to_owned());
        tokio::spawn(async move {
            chat.stop_turns(|thread, _| thread.project == path).await;
        });
    }
}

/// The worktrees of all chats: those made since `rigd` started, and those
/// of the shared threads of open projects.
pub(crate) fn worktrees(state: &ServerState) -> Vec<PathBuf> {
    let made = state.chat_worktrees.read();
    let mut trees: Vec<PathBuf> = made
        .unwrap_or_else(PoisonError::into_inner)
        .keys()
        .cloned()
        .collect();
    if let Some(chat) = state.chat.get() {
        let open = open_projects(state);
        let threads = chat.chat.threads().unwrap_or_default();
        trees.extend(
            threads
                .into_iter()
                .filter(|t| open.iter().any(|p| p.path == t.project))
                .map(|t| t.worktree.into()),
        );
    }
    trees
}

// -------------------------------------------------------------- the host

/// The open projects, for checks that cannot wait for the list's own lock.
pub(crate) type OpenProjects = RwLock<Vec<Project>>;

pub(crate) fn open_projects(state: &ServerState) -> Vec<Project> {
    let projects = state.open_projects.read();
    projects.unwrap_or_else(PoisonError::into_inner).clone()
}

struct HubHost {
    state: Weak<ServerState>,
    turns: Arc<Turns>,
}

impl Host for HubHost {
    /// Everyone in the organization may use every project open on the hub.
    fn allows(&self, member: &ChatMember, project: &str, _access: Access) -> bool {
        let Some(state) = self.state.upgrade() else {
            return false;
        };
        let projects = state.open_projects.read();
        let open = projects
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|p| p.path == project);
        open && !crate::hub::has_left(&state, &member.id)
    }

    fn create_worktree<'a>(
        &'a self,
        _member: &'a ChatMember,
        project: &'a str,
    ) -> BoxFuture<'a, Result<Worktree, RpcError>> {
        Box::pin(async move {
            let state = self
                .state
                .upgrade()
                .ok_or_else(|| RpcError::internal("rigd is stopping"))?;
            let project = open_projects(&state)
                .into_iter()
                .find(|p| p.path == project)
                .ok_or_else(|| RpcError::not_found("no such project"))?;
            let source = project.selected_checkout.unwrap_or(project.path.clone());
            let made = crate::new_chat_worktree(
                &state,
                Path::new(&project.path),
                Path::new(&source),
                "rig/chat-",
            )
            .await?;
            Ok(Worktree {
                path: made.path.into(),
                branch: made.branch,
            })
        })
    }

    fn tools(&self, turn: &TurnInfo) -> Option<Tools> {
        let state = self.state.upgrade()?;
        // The token must not work from other machines.
        let url = state.local_url.get().filter(|_| state.loopback_only)?;
        let worktree = dunce::canonicalize(&turn.thread.worktree).ok()?;
        let token = rig_core::auth::generate_token().ok()?;
        let agent = AgentTurn {
            member: MemberRef {
                id: turn.author.id.clone(),
                name: turn.author.name.clone(),
            },
            turn: turn.id.clone(),
            thread: turn.thread.id.clone(),
            worktree,
            machines: tokio::sync::Mutex::default(),
        };
        lock(&self.turns.0).insert(token.clone(), Arc::new(agent));
        Some(Tools {
            program: rig_program(),
            args: vec!["mcp".to_owned()],
            env: vec![
                (MCP_URL_ENV.to_owned(), url.clone()),
                (MCP_TOKEN_ENV.to_owned(), token.clone()),
            ],
            secrets: vec![token],
        })
    }

    fn turn_ended(&self, turn: &str) {
        lock(&self.turns.0).retain(|_, t| t.turn != turn);
        if let Some(state) = self.state.upgrade() {
            state
                .sessions
                .end(None, |p| p.turn.as_deref() == Some(turn));
        }
    }
}

/// The `rig` installed with this `rigd`, else the one on the PATH.
fn rig_program() -> PathBuf {
    let name = if cfg!(windows) { "rig.exe" } else { "rig" };
    std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name(name))
        .filter(|path| path.is_file())
        .unwrap_or_else(|| name.into())
}

// ------------------------------------------------------ the agents' tools

/// A running turn whose agent uses this hub's tools as `member`.
#[derive(Debug)]
pub struct AgentTurn {
    pub member: MemberRef,
    pub turn: String,
    pub thread: String,
    pub worktree: PathBuf,
    /// The machines `member` was asked about, and what they said.
    machines: tokio::sync::Mutex<HashMap<String, bool>>,
}

impl PartialEq for AgentTurn {
    fn eq(&self, other: &Self) -> bool {
        self.turn == other.turn
    }
}

impl Eq for AgentTurn {}

/// By token. Only in memory: a token ends with its turn.
#[derive(Default)]
struct Turns(Mutex<HashMap<String, Arc<AgentTurn>>>);

/// Asks the member whose turn it is before their agent first uses `machine`.
///
/// Others may have written in the thread and changed its files, and that
/// code would run on a machine that may be shared with this member only. So
/// nobody else can allow it, and it holds for one turn. Callers that are no
/// agent pass.
pub(crate) async fn may_use(state: &ServerState, machine: &str) -> Result<(), RpcError> {
    let Some(turn) = principal::caller().turn else {
        return Ok(());
    };
    let chat = state
        .chat
        .get()
        .ok_or_else(|| RpcError::internal("no shared chat here"))?;
    let name = &turn.member.name;
    // Held while asking, so that nobody is asked twice.
    let mut machines = turn.machines.lock().await;
    let allowed = match machines.get(machine) {
        Some(allowed) => *allowed,
        None => {
            let ask = Ask {
                title: format!("Use {machine}"),
                detail: format!(
                    "Build and run this thread's code on {machine}, and use its simulators, \
                     with {name}'s access until this turn ends."
                ),
                reason: None,
            };
            let member = ChatMember {
                id: turn.member.id.clone(),
                name: name.clone(),
            };
            let asked = chat.chat.ask(&turn.thread, &turn.turn, ask, Some(member));
            let allowed = asked.await?;
            if allowed {
                audit(state, &turn.member, "chat.machine", machine);
            }
            machines.insert(machine.to_owned(), allowed);
            allowed
        }
    };
    if allowed {
        Ok(())
    } else {
        Err(RpcError::forbidden(format!(
            "using {machine} was denied for this turn; do not try again"
        )))
    }
}

fn audit(state: &ServerState, member: &MemberRef, action: &str, detail: &str) {
    if let Some(hub) = &state.hub
        && let Err(e) = hub.db.audit(member, action, detail)
    {
        tracing::error!("{e}");
    }
}

// ---------------------------------------------------- a client's requests

/// Answers a connection's `chat.*` requests in a task of its own, in order,
/// so that they do not hold up its other requests.
pub(crate) struct Line {
    requests: mpsc::Sender<Request>,
    worker: JoinHandle<()>,
}

impl Drop for Line {
    fn drop(&mut self) {
        self.worker.abort();
    }
}

pub(crate) fn is_chat_method(method: &str) -> bool {
    method.starts_with("chat.")
}

pub(crate) async fn accept(state: &Arc<ServerState>, conn: &mut Connection, request: Request) {
    let local = conn.principal == Principal::Local;
    let here = state.chat.get().is_some();
    let served = conn.principal.allows(&request.method)
        && (!local || crate::on_this_machine(state, conn))
        && (here || (local && state.joined.member().is_some()));
    if !served {
        let error = RpcError::method_not_found(&request.method);
        conn.send(&Response::err(Some(request.id), error));
        return;
    }
    if conn.chat.is_none() {
        let line = if here {
            // `chat.*` on a hub needs someone to act for.
            crate::acting_member(state, conn).map(|me| open_here(state, conn, me))
        } else {
            Some(open_away(state, conn))
        };
        let Some(line) = line else {
            let error = RpcError::forbidden("sign in as a member of the organization");
            conn.send(&Response::err(Some(request.id), error));
            return;
        };
        conn.chat = Some(line);
    }
    if let Some(line) = &conn.chat {
        let _ = line.requests.send(request).await;
    }
}

/// Sends the client the answer to one request.
fn answer(
    out: &mpsc::UnboundedSender<String>,
    id: rig_proto::rpc::Id,
    result: Result<Value, RpcError>,
) {
    let reply = match result {
        Ok(value) => Response::ok(id, value),
        Err(error) => Response::err(Some(id), error),
    };
    let _ = out.send(serde_json::to_string(&reply).expect("protocol types always serialize"));
}

/// What takes seconds: git, or asking the providers' CLIs. The rest of the
/// chat does not wait for these.
fn is_slow(method: &str) -> bool {
    [
        ChatCreate::NAME,
        ChatLoginList::NAME,
        ChatLoginKey::NAME,
        ChatLoginClear::NAME,
    ]
    .contains(&method)
}

/// Answers on the side. It finishes even if the client leaves: a key is
/// stored or not, never half.
async fn on_the_side(
    slots: &Arc<Semaphore>,
    out: &mpsc::UnboundedSender<String>,
    id: rig_proto::rpc::Id,
    work: impl Future<Output = Result<Value, RpcError>> + Send + 'static,
) {
    let slot = Arc::clone(slots).acquire_owned().await;
    let out = out.clone();
    tokio::spawn(async move {
        answer(&out, id, work.await);
        drop(slot);
    });
}

// ------------------------------------------------------------ on the hub

/// A member's connection to the chat of this hub.
struct Here {
    state: Arc<ServerState>,
    me: MemberRef,
    chat: Arc<rig_chat::Connection>,
    out: mpsc::UnboundedSender<String>,
    /// Bounded: a slow client makes its own events wait.
    events: mpsc::Sender<String>,
    signing_in: Option<SigningIn>,
}

fn open_here(state: &Arc<ServerState>, conn: &Connection, me: MemberRef) -> Line {
    let member = ChatMember {
        id: me.id.clone(),
        name: me.name.clone(),
    };
    let chat = &state.chat.get().expect("checked by `accept`").chat;
    let mut here = Here {
        chat: Arc::new(chat.connect(member, conn.codex_out.clone())),
        state: Arc::clone(state),
        me,
        out: conn.out.clone(),
        events: conn.codex_out.clone(),
        signing_in: None,
    };
    let (requests, mut waiting) = mpsc::channel::<Request>(WAITING);
    let worker = tokio::spawn(async move {
        let slots = Arc::new(Semaphore::new(AT_ONCE));
        while let Some(request) = waiting.recv().await {
            if is_slow(&request.method) {
                let work = slow(
                    Arc::clone(&here.state),
                    here.me.clone(),
                    Arc::clone(&here.chat),
                    request.method,
                    request.params,
                );
                on_the_side(&slots, &here.out, request.id, work).await;
            } else {
                let id = request.id.clone();
                let result = here.call(request).await;
                answer(&here.out, id, result);
            }
        }
    });
    Line { requests, worker }
}

fn homes(state: &ServerState) -> Result<&Arc<CredentialHomes>, RpcError> {
    let chat = state.chat.get();
    chat.map(|chat| &chat.homes)
        .ok_or_else(|| RpcError::internal("no shared chat here"))
}

async fn slow(
    state: Arc<ServerState>,
    me: MemberRef,
    chat: Arc<rig_chat::Connection>,
    method: String,
    params: Value,
) -> Result<Value, RpcError> {
    // Not the parser's own words: they can quote what was sent.
    let bad = |_| RpcError::invalid_params("name a provider, and a key when setting one");
    match method.as_str() {
        ChatLoginList::NAME => {
            let homes = homes(&state)?;
            let mut logins = Vec::new();
            for provider in [ChatProvider::Claude, ChatProvider::Codex] {
                let installed = homes.installed(provider);
                logins.push(ChatLoginState {
                    provider,
                    installed,
                    login: homes.login(&me.id, provider).await,
                });
            }
            to_value(logins)
        }
        ChatLoginKey::NAME => {
            let p: ChatLoginKeyParams = serde_json::from_value(params).map_err(bad)?;
            set_key(&state, &me, p).await.and_then(to_value)
        }
        ChatLoginClear::NAME => {
            let p: ChatLoginClearParams = serde_json::from_value(params).map_err(bad)?;
            sign_out(&state, &me, p.provider).await.and_then(to_value)
        }
        other => chat.call(other, params).await,
    }
}

fn name_of(provider: ChatProvider) -> &'static str {
    match provider {
        ChatProvider::Claude => "Claude Code",
        ChatProvider::Codex => "Codex",
    }
}

fn check_installed(homes: &CredentialHomes, provider: ChatProvider) -> Result<(), RpcError> {
    if homes.installed(provider) {
        return Ok(());
    }
    let name = name_of(provider);
    Err(RpcError::failed(format!(
        "{name} is not installed on the hub"
    )))
}

async fn set_key(
    state: &ServerState,
    me: &MemberRef,
    p: ChatLoginKeyParams,
) -> Result<(), RpcError> {
    let homes = homes(state)?;
    if p.key.len() > MAX_KEY {
        return Err(RpcError::invalid_params("that is not an API key"));
    }
    check_installed(homes, p.provider)?;
    if homes.login(&me.id, p.provider).await == ChatLogin::Subscription {
        return Err(RpcError::failed("sign out of your subscription first"));
    }
    homes
        .set_api_key(&me.id, p.provider, &p.key)
        .await
        .map_err(|e| RpcError::failed(e.to_string()))?;
    if crate::hub::has_left(state, &me.id) {
        // Removed meanwhile: their logins may be gone already.
        let _ = homes.forget(&me.id);
        return Err(RpcError::unauthorized());
    }
    audit(state, me, "chat.login.key", name_of(p.provider));
    Ok(())
}

async fn sign_out(
    state: &ServerState,
    me: &MemberRef,
    provider: ChatProvider,
) -> Result<(), RpcError> {
    let homes = homes(state)?;
    if let Some(chat) = state.chat.get() {
        chat.chat
            .stop_turns(|thread, _| thread.owner.id == me.id && thread.provider == provider)
            .await;
    }
    homes
        .sign_out(&me.id, provider)
        .await
        .map_err(|e| RpcError::failed(format!("cannot sign out: {e}")))?;
    audit(state, me, "chat.login.clear", name_of(provider));
    Ok(())
}

impl Here {
    async fn call(&mut self, request: Request) -> Result<Value, RpcError> {
        match request.method.as_str() {
            ChatProjects::NAME => to_value(
                open_projects(&self.state)
                    .into_iter()
                    .map(|p| ChatProject {
                        name: p.name,
                        path: p.path,
                    })
                    .collect::<Vec<_>>(),
            ),
            ChatLoginStart::NAME => {
                let p = parse_params::<ChatLoginStartParams>(&request)?;
                self.sign_in(p).await.and_then(to_value)
            }
            ChatLoginInput::NAME => {
                let p: ChatLoginInputParams = parse_params(&request)
                    .map_err(|_| RpcError::invalid_params("`data` is missing"))?;
                let data = BASE64
                    .decode(&p.data)
                    .map_err(|_| RpcError::invalid_params("data is not base64"))?;
                let running = self.signing_in.as_ref().filter(|s| s.is_running());
                running
                    .ok_or_else(|| RpcError::failed("no sign-in is running"))?
                    .terminal
                    .write(&data)
                    .map_err(|e| RpcError::failed(e.to_string()))?;
                to_value(())
            }
            ChatLoginCancel::NAME => {
                if let Some(signing_in) = &self.signing_in {
                    // `chat.login.done` follows.
                    let _ = signing_in.terminal.kill();
                }
                to_value(())
            }
            _ => self.chat.call(&request.method, request.params).await,
        }
    }

    /// Runs the provider's own sign-in command. Its terminal goes to this
    /// connection only and is not kept or logged: it can show a code.
    async fn sign_in(&mut self, p: ChatLoginStartParams) -> Result<(), RpcError> {
        if self.signing_in.as_ref().is_some_and(SigningIn::is_running) {
            return Err(RpcError::failed("a sign-in is running already"));
        }
        let homes = homes(&self.state)?;
        check_installed(homes, p.provider)?;
        if homes.login(&self.me.id, p.provider).await != ChatLogin::None {
            return Err(RpcError::failed("you are signed in; sign out first"));
        }
        let failed = |e: String| RpcError::failed(format!("cannot start the sign-in: {e}"));
        let command = homes
            .login_command(&self.me.id, p.provider)
            .map_err(|e| failed(e.to_string()))?;
        let mut env = Vec::new();
        for (name, value) in command.env {
            let value = value
                .into_string()
                .map_err(|_| failed("rigd's home folder is not valid Unicode".to_owned()))?;
            env.push((name, value));
        }
        let terminal = Session::spawn(SpawnOptions {
            cmd: command.program.to_string_lossy().into_owned(),
            args: command.args,
            cwd: self.state.home.join(LOGINS),
            env,
            remove_env: command.remove_env,
            cols: p.cols.clamp(20, 500),
            rows: p.rows.clamp(5, 200),
        })
        .map_err(|e| failed(e.to_string()))?;
        let task = tokio::spawn(watch(
            Arc::clone(&self.state),
            self.me.clone(),
            p.provider,
            terminal.clone(),
            self.events.clone(),
        ));
        self.signing_in = Some(SigningIn { terminal, task });
        Ok(())
    }
}

/// A sign-in command and its terminal; dropping it ends both.
struct SigningIn {
    terminal: Session,
    task: JoinHandle<()>,
}

impl SigningIn {
    fn is_running(&self) -> bool {
        !self.task.is_finished()
    }
}

impl Drop for SigningIn {
    fn drop(&mut self) {
        let _ = self.terminal.kill();
        self.task.abort();
    }
}

fn note<N: NotificationMethod>(params: N::Params) -> String {
    let note = Notification::new(N::NAME, params);
    serde_json::to_string(&note).expect("protocol types always serialize")
}

async fn watch(
    state: Arc<ServerState>,
    me: MemberRef,
    provider: ChatProvider,
    terminal: Session,
    events: mpsc::Sender<String>,
) {
    let output = |bytes: &[u8]| {
        events.send(note::<ChatLoginOutput>(ChatLoginOutputParams {
            provider,
            data: BASE64.encode(bytes),
        }))
    };
    let (first, status, mut news) = terminal.attach();
    let shown = async {
        if !first.is_empty() && output(&first).await.is_err() {
            return;
        }
        if status != Status::Running {
            return;
        }
        loop {
            match news.recv().await {
                Ok(Event::Output(bytes)) => {
                    if output(&bytes).await.is_err() {
                        return;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Ok(Event::Exit(_)) | Err(_) => return,
            }
        }
    };
    let _ = tokio::time::timeout(LOGIN_TIME, shown).await;
    let _ = terminal.kill();
    let Ok(homes) = homes(&state) else {
        return;
    };
    homes.refresh(&me.id, provider);
    let login = homes.login(&me.id, provider).await;
    if login != ChatLogin::None {
        audit(&state, &me, "chat.login", name_of(provider));
    }
    let done = note::<ChatLoginDone>(ChatLoginDoneParams { provider, login });
    let _ = events.send(done).await;
}

// --------------------------------------------------- on a joined machine

/// The way of one of this machine's programs to the hub's chat, as this
/// machine's member.
struct Away {
    state: Arc<ServerState>,
    out: mpsc::UnboundedSender<String>,
    events: mpsc::Sender<String>,
    lost: Arc<Notify>,
    line: Option<HubLine>,
}

/// One long-lived connection to the hub: what a program has open there is
/// tied to it.
struct HubLine {
    client: Arc<Client>,
    /// Something is open that only a new start brings back: a thread, or a
    /// sign-in. The program's own connection then ends with this one, and it
    /// opens the thread again after the last event it has.
    held: Arc<AtomicBool>,
    pass: JoinHandle<()>,
}

impl Drop for HubLine {
    fn drop(&mut self) {
        self.client.shut_down();
        self.pass.abort();
    }
}

fn open_away(state: &Arc<ServerState>, conn: &Connection) -> Line {
    let mut away = Away {
        state: Arc::clone(state),
        out: conn.out.clone(),
        events: conn.codex_out.clone(),
        lost: Arc::clone(&conn.lost),
        line: None,
    };
    let (requests, mut waiting) = mpsc::channel::<Request>(WAITING);
    let worker = tokio::spawn(async move {
        let slots = Arc::new(Semaphore::new(AT_ONCE));
        while let Some(request) = waiting.recv().await {
            let line = match away.line().await {
                Ok(line) => line,
                Err(e) => {
                    answer(&away.out, request.id, Err(e));
                    continue;
                }
            };
            if [ChatOpen::NAME, ChatLoginStart::NAME].contains(&&*request.method) {
                line.held.store(true, Ordering::SeqCst);
            }
            let client = Arc::clone(&line.client);
            let slow = is_slow(&request.method);
            let work = joined::ask_hub(client, request.method, request.params);
            if slow {
                on_the_side(&slots, &away.out, request.id, work).await;
            } else {
                answer(&away.out, request.id, work.await);
            }
        }
    });
    Line { requests, worker }
}

impl Away {
    async fn line(&mut self) -> Result<&HubLine, RpcError> {
        if self.line.as_ref().is_none_or(|l| l.pass.is_finished()) {
            // Before dialling, so that leaving meanwhile is not missed.
            let mut left = self.state.joined.leaving();
            let client = Arc::new(joined::member_line(&self.state).await?);
            let mut notes = client
                .take_notifications()
                .ok_or_else(|| RpcError::internal("the line to the hub is in use"))?;
            let held = Arc::new(AtomicBool::new(false));
            let (events, lost) = (self.events.clone(), Arc::clone(&self.lost));
            let (watched, is_held) = (Arc::clone(&client), Arc::clone(&held));
            let pass = tokio::spawn(async move {
                loop {
                    let note = tokio::select! {
                        note = notes.recv() => note,
                        _ = left.changed() => None,
                    };
                    let Some(note) = note else { break };
                    if !is_chat_method(&note.method) {
                        continue;
                    }
                    let text =
                        serde_json::to_string(&note).expect("protocol types always serialize");
                    if events.send(text).await.is_err() {
                        break;
                    }
                }
                watched.shut_down();
                if is_held.load(Ordering::SeqCst) {
                    lost.notify_one();
                }
            });
            self.line = Some(HubLine { client, held, pass });
        }
        self.line
            .as_ref()
            .ok_or_else(|| RpcError::internal("no line to the hub"))
    }
}
