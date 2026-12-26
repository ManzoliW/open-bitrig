//! The hub: the organization's machines while they are linked, the relay
//! between them, and the `org.*`, `invite.*`, `member.*`, `machine.*` and
//! `audit.*` methods. See docs/decisions/025-hub-and-organizations.md.
//!
//! What people may do to each other is decided in `rig_core::hub::db`; who
//! may use a machine in [`rig_core::hub::access`], here and again on the
//! machine.

use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use rig_core::client::{Client, ClientError};
use rig_core::config::HubConfig;
use rig_core::hub::code::{InviteCode, JOIN_PATH};
use rig_core::hub::db::{DbError, HubDb, MachineRow, TokenOwner};
use rig_core::hub::{access, clean_name};
use rig_core::wire::{Duplex, Wire, WireSink, WireStream};
use rig_proto::hub::*;
use rig_proto::methods::{Method, NodeInfo, NotificationMethod};
use rig_proto::rpc::{Notification, Request, Response, RpcError};
use serde_json::Value;

use crate::nodes::OrgMachine;
use crate::people::{self, PublicUrl};
use crate::principal::{self, Principal};
use crate::sessions::Parties;
use crate::tickets::{self, Tickets};
use crate::{ServerState, joined, node_server, to_value};

/// Time a linked machine has to answer that it accepts a caller.
const ACCEPT_TIMEOUT: Duration = Duration::from_secs(10);
/// The caller's name in `relay.accept` when the hub itself calls.
const HUB_CALLER: &str = "hub";

/// A machine's open link.
struct Link {
    number: u64,
    client: Arc<Client>,
    state: LinkState,
}

pub struct Hub {
    pub db: HubDb,
    config: HubConfig,
    listen: SocketAddr,
    configured_url: Option<PublicUrl>,
    /// Known once the listener for people is open.
    public: OnceLock<PublicUrl>,
    links: Mutex<HashMap<String, Link>>,
    next_link: AtomicU64,
    tickets: Tickets,
    /// Members who tried to use an `ask` machine, by machine id, then
    /// member id.
    requests: Mutex<HashMap<String, BTreeMap<String, MemberRef>>>,
    /// Held while the machine list is made and sent, so that an older list
    /// never overtakes a newer one.
    sending: Mutex<()>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn params<M: Method>(request: &Request) -> Result<M::Params, RpcError> {
    crate::parse_params(request)
}

fn db_error(e: DbError) -> RpcError {
    match e {
        DbError::Denied(why) => RpcError::forbidden(why),
        DbError::Invalid(why) => RpcError::invalid_params(why),
        DbError::NotFound(why) => RpcError::not_found(why),
        DbError::Unauthorized => RpcError::unauthorized(),
        e @ (DbError::Sql(_) | DbError::Open { .. } | DbError::Newer(_)) => {
            tracing::error!("{e}");
            RpcError::internal("the hub's database failed; its log says why")
        }
    }
}

/// Whom a token of the organization stands for.
pub(crate) fn verify(hub: &Hub, token: &str) -> Option<Principal> {
    match hub.db.verify(token) {
        Ok(Some(TokenOwner::Member(member))) => Some(Principal::Member(member)),
        Ok(Some(TokenOwner::Machine { id, owner })) => Some(Principal::Machine { id, owner }),
        Ok(None) => None,
        Err(e) => {
            tracing::error!("{e}");
            None
        }
    }
}

fn reference(member: &Member) -> MemberRef {
    MemberRef {
        id: member.id.clone(),
        name: member.name.clone(),
    }
}

/// What a machine says about itself, fit for other people's screens.
fn clean_state(mut state: LinkState) -> LinkState {
    let clean = |text: &str| clean_name(text).unwrap_or_default();
    let info = &mut state.info;
    *info = NodeInfo {
        name: clean(&info.name),
        version: clean(&info.version),
        os: clean(&info.os),
        arch: clean(&info.arch),
        targets: info.targets.iter().take(16).map(|t| clean(t)).collect(),
        ..info.clone()
    };
    state.allowed.truncate(1000);
    state
}

impl Hub {
    pub fn open(home: &std::path::Path, config: HubConfig) -> Result<Self, String> {
        let (listen, configured_url) = people::check(&config)?;
        Ok(Self {
            db: HubDb::open(home).map_err(|e| e.to_string())?,
            config,
            listen,
            configured_url,
            public: OnceLock::new(),
            links: Mutex::default(),
            next_link: AtomicU64::new(1),
            tickets: Tickets::default(),
            requests: Mutex::default(),
            sending: Mutex::default(),
        })
    }

    /// Where it serves people: `hub.public_url`, or else an address of this
    /// machine, which means nothing on others.
    pub fn public(&self) -> Option<&PublicUrl> {
        self.public.get()
    }

    /// The member that commands on this machine act for.
    pub fn local_member(&self) -> Option<MemberRef> {
        let creator = self.db.creator().inspect_err(|e| tracing::error!("{e}"));
        creator.ok().flatten().as_ref().map(reference)
    }

    fn rows(&self) -> Vec<MachineRow> {
        self.db.machines().unwrap_or_else(|e| {
            tracing::error!("{e}");
            Vec::new()
        })
    }

    /// The machine as its link says it is now, or as it was last.
    fn org_machine(&self, row: MachineRow) -> OrgMachine {
        let links = lock(&self.links);
        let state = links.get(&row.id).map(|l| &l.state);
        OrgMachine {
            allowed: Some(state.map(|s| s.allowed.clone()).unwrap_or_default()),
            machine: Machine {
                sharing: state.map_or(row.sharing, |s| s.sharing),
                info: state.map(|s| s.info.clone()),
                id: row.id,
                name: row.name,
                owner: row.owner,
                access: Access::Refused,
                requests: Vec::new(),
            },
        }
    }

    /// The machine list as `member` sees it.
    fn machines_for(&self, member: &str) -> Vec<Machine> {
        self.rows()
            .into_iter()
            .map(|row| {
                let OrgMachine {
                    mut machine,
                    allowed,
                } = self.org_machine(row);
                let allowed = allowed.unwrap_or_default();
                machine.access = access(machine.sharing, &machine.owner.id, &allowed, member);
                if machine.owner.id == member
                    && let Some(asked) = lock(&self.requests).get(&machine.id)
                {
                    machine.requests = asked.values().cloned().collect();
                }
                machine
            })
            .collect()
    }
}

/// Opens the hub's listeners, and lists the machines it knows.
pub async fn start(state: &Arc<ServerState>) -> Result<(), RpcError> {
    let Some(hub) = &state.hub else {
        return Ok(());
    };
    crate::chat::start(state, hub)?;
    let failed = |e: std::io::Error| {
        RpcError::failed(format!("cannot listen for people on {}: {e}", hub.listen))
    };
    let listener = tokio::net::TcpListener::bind(hub.listen)
        .await
        .map_err(failed)?;
    let addr = listener.local_addr().map_err(failed)?;
    let public = match &hub.configured_url {
        Some(url) => url.clone(),
        None => PublicUrl::parse(&format!("http://{addr}"))
            .ok_or_else(|| RpcError::internal("no address to serve people at"))?,
    };
    tracing::info!(%addr, %public, "serving the organization's members");
    let _ = hub.public.set(public);
    people::serve(listener, Arc::clone(state));
    if hub.db.org().map_err(db_error)?.is_some() {
        node_server::ensure_listening(state).await?;
    }
    changed(state);
    Ok(())
}

/// Tells everyone that members, machines or their access changed: this
/// `rigd`'s own list, every linked machine, and every client.
fn changed(state: &ServerState) {
    let Some(hub) = &state.hub else {
        return;
    };
    let _sending = lock(&hub.sending);
    let rows = hub.rows();
    state.nodes.set_machines(
        rows.iter()
            .map(|row| hub.org_machine(row.clone()))
            .collect(),
    );
    let linked: Vec<(String, Arc<Client>)> = lock(&hub.links)
        .iter()
        .map(|(id, link)| (id.clone(), Arc::clone(&link.client)))
        .collect();
    for (id, client) in linked {
        let Some(row) = rows.iter().find(|r| r.id == id) else {
            continue;
        };
        let machines = hub
            .machines_for(&row.owner.id)
            .into_iter()
            .filter(|m| m.id != id && m.access != Access::Refused)
            .collect();
        let _ = client.notify::<LinkMachines>(LinkMachinesParams { machines });
    }
    state.events.push::<OrgChanged>(());
}

// ------------------------------------------------------ links and relays

/// Serves a machine's connection: its first request says what it is for.
pub(crate) async fn serve_machine(
    state: Arc<ServerState>,
    socket: Duplex,
    id: String,
    owner: Member,
) {
    let Some(hub) = &state.hub else {
        return;
    };
    let mut session = state.sessions.open(Parties::machine(&id, &owner.id));
    // Removed since it authenticated?
    if !hub.rows().iter().any(|row| row.id == id) {
        return;
    }
    tokio::select! {
        () = session.ended() => tracing::info!(machine = id, "closed a removed machine's connection"),
        () = machine_connection(&state, hub, socket, &id, &owner) => {}
    }
}

async fn machine_connection(
    state: &Arc<ServerState>,
    hub: &Hub,
    mut socket: Duplex,
    id: &str,
    owner: &Member,
) {
    let first = tokio::time::timeout(crate::AUTH_TIMEOUT, socket.next_message()).await;
    let Ok(Some(Wire::Text(text))) = first else {
        return;
    };
    let Ok(request) = serde_json::from_str::<Request>(&text) else {
        return;
    };
    match request.method.as_str() {
        LinkOpen::NAME => match params::<LinkOpen>(&request) {
            Ok(link) => hold_link(state, hub, socket, request, clean_state(link), id, owner).await,
            Err(e) => reply(&mut socket, request, Err(e)).await,
        },
        RelayOpen::NAME => {
            let other = match params::<RelayOpen>(&request) {
                Ok(p) => open_relay(state, hub, &p.machine, id, owner).await,
                Err(e) => Err(e),
            };
            match other {
                Ok((other, target)) => {
                    // The caller's own session covers its half.
                    let mut session = state
                        .sessions
                        .open(Parties::machine(&target.id, &target.owner.id));
                    if !hub.rows().iter().any(|row| row.id == target.id) {
                        return;
                    }
                    reply(&mut socket, request, Ok(())).await;
                    tokio::select! {
                        () = session.ended() => {}
                        () = splice(socket, other) => {}
                    }
                }
                Err(e) => reply(&mut socket, request, Err(e)).await,
            }
        }
        RelayJoin::NAME => {
            let waiting = params::<RelayJoin>(&request)
                .ok()
                .and_then(|p| hub.tickets.redeem(&p.ticket, id, Instant::now()));
            match waiting {
                Some(waiting) => {
                    reply(&mut socket, request, Ok(())).await;
                    let _ = waiting.send(socket);
                }
                None => {
                    tracing::warn!(machine = id, "refused a relay ticket");
                    reply(&mut socket, request, Err(RpcError::unauthorized())).await;
                }
            }
        }
        other => {
            let error = RpcError::method_not_found(other);
            reply(&mut socket, request, Err(error)).await;
        }
    }
}

async fn reply(socket: &mut Duplex, request: Request, result: Result<(), RpcError>) {
    let response = match result {
        Ok(()) => Response::ok(request.id, ()),
        Err(e) => Response::err(Some(request.id), e),
    };
    let _ = crate::send(socket, &response).await;
}

/// Takes a link off the list when its connection ends, unless the machine
/// already opened a newer one.
struct Linked<'a> {
    state: &'a ServerState,
    hub: &'a Hub,
    id: &'a str,
    number: u64,
    client: Arc<Client>,
}

impl Drop for Linked<'_> {
    fn drop(&mut self) {
        self.client.shut_down();
        let current = {
            let mut links = lock(&self.hub.links);
            let current = links.get(self.id).is_some_and(|l| l.number == self.number);
            if current {
                links.remove(self.id);
            }
            current
        };
        if current {
            tracing::info!(machine = self.id, "link down");
            changed(self.state);
        }
    }
}

async fn hold_link(
    state: &Arc<ServerState>,
    hub: &Hub,
    mut socket: Duplex,
    request: Request,
    link: LinkState,
    id: &str,
    owner: &Member,
) {
    let opened = LinkOpened {
        org: hub.db.org().ok().flatten().unwrap_or_default(),
        member: reference(owner),
        role: owner.role,
    };
    if crate::send(&mut socket, &Response::ok(request.id, opened))
        .await
        .is_err()
    {
        return;
    }
    // The machine pings; silence means it is gone.
    let client = Arc::new(Client::over(socket.ending_when_idle(), false));
    let Some(mut notes) = client.take_notifications() else {
        return;
    };
    let number = hub.next_link.fetch_add(1, Ordering::Relaxed);
    let _linked = Linked {
        state,
        hub,
        id,
        number,
        client: Arc::clone(&client),
    };
    take_state(hub, id, &link);
    let old = lock(&hub.links).insert(
        id.to_owned(),
        Link {
            number,
            client: Arc::clone(&client),
            state: link,
        },
    );
    if let Some(old) = old {
        old.client.shut_down();
    }
    tracing::info!(machine = id, "link up");
    changed(state);
    // Ends when the connection does.
    while let Some(note) = notes.recv().await {
        let Some(link) = link_changed(note) else {
            continue;
        };
        take_state(hub, id, &link);
        if let Some(current) = lock(&hub.links).get_mut(id)
            && current.number == number
        {
            current.state = link;
        }
        changed(state);
    }
}

fn link_changed(note: Notification) -> Option<LinkState> {
    (note.method == LinkChanged::NAME)
        .then(|| serde_json::from_value(note.params).ok())
        .flatten()
        .map(clean_state)
}

/// Records a machine's sharing, and drops the requests it answers.
fn take_state(hub: &Hub, id: &str, link: &LinkState) {
    if let Err(e) = hub.db.set_sharing(id, link.sharing) {
        tracing::error!("{e}");
    }
    if let Some(asked) = lock(&hub.requests).get_mut(id) {
        if link.sharing == Sharing::Ask {
            asked.retain(|member, _| !link.allowed.contains(member));
        } else {
            asked.clear();
        }
    }
}

/// `relay.open`: a connection to `wanted` for the machine `caller`.
async fn open_relay(
    state: &ServerState,
    hub: &Hub,
    wanted: &str,
    caller: &str,
    owner: &Member,
) -> Result<(Duplex, MachineRow), RpcError> {
    let target = hub.db.machine(wanted).map_err(db_error)?;
    if target.id == caller {
        return Err(RpcError::invalid_params("that is this machine itself"));
    }
    let socket = connect(state, hub, &target, caller, reference(owner)).await?;
    Ok((socket, target))
}

/// Checks access, then has `target` dial back; returns its connection.
async fn connect(
    state: &ServerState,
    hub: &Hub,
    target: &MachineRow,
    caller: &str,
    member: MemberRef,
) -> Result<Duplex, RpcError> {
    let name = &target.name;
    let (client, sharing, allowed) = {
        let links = lock(&hub.links);
        let link = links
            .get(&target.id)
            .ok_or_else(|| RpcError::failed(format!("{name} is not connected to the hub")))?;
        (
            Arc::clone(&link.client),
            link.state.sharing,
            link.state.allowed.clone(),
        )
    };
    match access(sharing, &target.owner.id, &allowed, &member.id) {
        Access::Allowed => {}
        Access::Refused => {
            return Err(RpcError::forbidden(format!(
                "{name} is private to {}",
                target.owner.name
            )));
        }
        Access::Ask => {
            let asked = lock(&hub.requests)
                .entry(target.id.clone())
                .or_default()
                .insert(member.id.clone(), member.clone());
            if asked.is_none() {
                changed(state);
            }
            return Err(RpcError::forbidden(format!(
                "{name} asks its owner first: {} was told, and can run `rig machine allow {}` \
                 on it",
                target.owner.name, member.id
            )));
        }
    }
    let (ticket, arrives) = hub.tickets.issue(&target.id, Instant::now())?;
    let accept = client.call::<RelayAccept>(RelayAcceptParams {
        ticket,
        caller: caller.to_owned(),
        member: member.clone(),
    });
    tokio::time::timeout(ACCEPT_TIMEOUT, accept)
        .await
        .map_err(|_| RpcError::failed(format!("{name} did not answer")))?
        .map_err(|e| match e {
            ClientError::Rpc(e) => RpcError::new(e.code, format!("{name}: {}", e.message)),
            e => RpcError::failed(format!("{name}: {e}")),
        })?;
    let socket = tokio::time::timeout(tickets::TTL, arrives)
        .await
        .ok()
        .and_then(Result::ok)
        .ok_or_else(|| RpcError::failed(format!("{name} did not connect back")))?;
    let detail = format!("{caller} to {name} ({})", target.id);
    if let Err(e) = hub.db.audit(&member, "relay.open", &detail) {
        tracing::error!("{e}");
    }
    Ok(socket)
}

/// The hub's own connection to a machine, for work `member` started here.
pub(crate) async fn tunnel(
    state: &Arc<ServerState>,
    machine: &str,
    member: MemberRef,
) -> Result<Client, RpcError> {
    let Some(hub) = &state.hub else {
        return Err(RpcError::internal("this rigd is not a hub"));
    };
    let target = hub.db.machine(machine).map_err(db_error)?;
    let parties = Parties {
        members: vec![member.id.clone(), target.owner.id.clone()],
        machines: vec![target.id.clone()],
        turn: None,
    };
    let mut session = state.sessions.open(parties);
    if hub.db.member(&member.id).map_err(db_error)?.is_none() {
        return Err(RpcError::unauthorized());
    }
    let socket = connect(state, hub, &target, HUB_CALLER, member).await?;
    // The machine pings.
    let client = Client::over(socket.ending_when_idle(), false);
    let watched = client.stopper();
    tokio::spawn(async move {
        tokio::select! {
            () = session.ended() => watched.stop(),
            () = watched.closed() => {}
        }
    });
    Ok(client)
}

/// Passes messages between two connections until either ends. Each message
/// is sent before the next is read, so a slow side slows the other down
/// instead of filling the hub's memory.
async fn splice(a: Duplex, b: Duplex) {
    async fn pass(from: &mut WireStream, to: &mut WireSink) {
        while let Some(message) = from.next().await {
            match message {
                // Each side pings the hub, which has answered already.
                Wire::Ping | Wire::Pong => {}
                Wire::Close(_) => return,
                message => {
                    if to.send(message).await.is_err() {
                        return;
                    }
                }
            }
        }
    }
    let (mut a, mut b) = (a.ending_when_idle(), b.ending_when_idle());
    tokio::select! {
        () = pass(&mut a.stream, &mut b.sink) => {}
        () = pass(&mut b.stream, &mut a.sink) => {}
    }
    let close = async {
        let _ = tokio::join!(
            a.sink.send(Wire::Close(None)),
            b.sink.send(Wire::Close(None))
        );
    };
    let _ = tokio::time::timeout(Duration::from_secs(1), close).await;
}

// --------------------------------------------------------------- methods

/// `invite.claim`, as the first message on either of the hub's listeners.
pub(crate) fn claim(
    state: &ServerState,
    params: &InviteClaimParams,
    machine_listener: bool,
) -> Result<InviteClaimed, RpcError> {
    let hub = state.hub.as_ref().ok_or_else(RpcError::unauthorized)?;
    if params.machine.is_some() && !machine_listener {
        return Err(RpcError::invalid_params(
            "machines join on the hub's TLS listener",
        ));
    }
    let claimed = hub
        .db
        .claim(&params.secret, &params.name, params.machine.as_deref())
        .map_err(db_error)?;
    tracing::info!(
        member = claimed.member.id,
        machine = claimed.machine.as_ref().map(|m| &m.id),
        "an invite was used"
    );
    changed(state);
    Ok(InviteClaimed {
        org: hub.db.org().map_err(db_error)?.unwrap_or_default(),
        member: claimed.member,
        token: claimed.token,
        machine: claimed.machine,
    })
}

/// Serves the organization's methods. The caller is a member, or a program
/// of this machine's user.
pub(crate) async fn call(
    state: &Arc<ServerState>,
    principal: &Principal,
    request: &Request,
) -> Result<Value, RpcError> {
    let local = *principal == Principal::Local;
    match request.method.as_str() {
        OrgInfoMethod::NAME => return to_value(info(state, principal)?),
        HubJoin::NAME if local => {
            return to_value(joined::join(state, params::<HubJoin>(request)?).await?);
        }
        HubLeave::NAME if local => return to_value(joined::leave(state).await?),
        MachineShare::NAME if local => {
            let p = params::<MachineShare>(request)?;
            return to_value(joined::share(state, p.sharing)?);
        }
        MachineAllow::NAME if local => {
            let p = params::<MachineAllow>(request)?;
            return to_value(joined::allow(state, &p.member, p.allow).await?);
        }
        _ => {}
    }
    let Some(hub) = &state.hub else {
        if request.method == OrgCreate::NAME {
            return Err(RpcError::failed(
                "this rigd is not a hub; set `enabled = true` under `[hub]` in its config.toml \
                 and start it again",
            ));
        }
        return joined::forward(state, request).await;
    };
    if request.method == OrgCreate::NAME && local {
        return to_value(create_org(state, hub, params::<OrgCreate>(request)?).await?);
    }
    let me = match principal {
        Principal::Member(member) => member.id.clone(),
        _ if hub.db.org().map_err(db_error)?.is_none() => {
            return Err(RpcError::failed(
                "this hub has no organization yet; run `rig org create <name>`",
            ));
        }
        _ => match hub.local_member() {
            Some(member) => member.id,
            None => {
                return Err(RpcError::forbidden(
                    "whoever made this organization is no longer a member; sign in as one",
                ));
            }
        },
    };
    let db = &hub.db;
    match request.method.as_str() {
        InviteCreate::NAME => {
            let p = params::<InviteCreate>(request)?;
            let (invite, secret) = db.create_invite(&me, &p).map_err(db_error)?;
            to_value(with_code(state, hub, invite, secret).await?)
        }
        InviteList::NAME => to_value(db.invites(&me).map_err(db_error)?),
        InviteRevoke::NAME => {
            let p = params::<InviteRevoke>(request)?;
            to_value(db.revoke_invite(&me, &p.id).map_err(db_error)?)
        }
        MemberList::NAME => to_value(db.members().map_err(db_error)?),
        MemberRemove::NAME => {
            let p = params::<MemberRemove>(request)?;
            let gone = db.remove_member(&me, &p.member).map_err(db_error)?;
            state.jobs.cancel_started_by(&gone.id);
            // Machines carry their owner, so this closes theirs too.
            end_member(state, &gone.id);
            if let Some(chat) = state.chat.get() {
                chat.member_removed(&gone.id);
            }
            for asked in lock(&hub.requests).values_mut() {
                asked.remove(&gone.id);
            }
            changed(state);
            to_value(())
        }
        MemberSetRole::NAME => {
            let p = params::<MemberSetRole>(request)?;
            let member = db.set_role(&me, &p.member, p.role).map_err(db_error)?;
            // A connection keeps the role it began with, so begin again.
            end_member(state, &member.id);
            changed(state);
            to_value(member)
        }
        MachineList::NAME => to_value(hub.machines_for(&me)),
        MachineRemove::NAME => {
            let p = params::<MachineRemove>(request)?;
            let gone = db.remove_machine(&me, &p.machine).map_err(db_error)?;
            state.sessions.end(None, |s| s.has_machine(&gone.id));
            lock(&hub.requests).remove(&gone.id);
            changed(state);
            to_value(())
        }
        AuditList::NAME => to_value(db.audit_log(&me).map_err(db_error)?),
        other => Err(RpcError::method_not_found(other)),
    }
}

/// Closes a member's connections. The one this request came on ends by
/// itself after its reply (`still_valid`).
fn end_member(state: &ServerState, id: &str) {
    state
        .sessions
        .end(principal::caller().session, |s| s.has_member(id));
}

/// Whether a member was removed, or cannot be asked for.
pub(crate) fn has_left(state: &ServerState, member: &str) -> bool {
    let member = state.hub.as_ref().map(|hub| hub.db.member(member));
    !matches!(member, Some(Ok(Some(_))))
}

/// Whether a member is still what their connection says they are.
pub(crate) fn still_valid(state: &ServerState, principal: &Principal) -> bool {
    match (principal, &state.hub) {
        (Principal::Member(member), Some(hub)) => {
            matches!(hub.db.member(&member.id), Ok(Some(now)) if now == *member)
        }
        (Principal::Member(_), None) => false,
        (Principal::Agent(turn), _) => {
            let runs = state.chat.get().is_some_and(|chat| chat.runs(turn));
            runs && !has_left(state, &turn.member.id)
        }
        _ => true,
    }
}

fn info(state: &ServerState, principal: &Principal) -> Result<OrgInfo, RpcError> {
    let Some(hub) = &state.hub else {
        return Ok(joined::info(state));
    };
    let me = match principal {
        Principal::Member(member) => Some(member.clone()),
        _ => hub.db.creator().map_err(db_error)?,
    };
    Ok(OrgInfo {
        hub: HubRole::Hub,
        org: hub.db.org().map_err(db_error)?,
        public_url: hub.configured_url.as_ref().map(ToString::to_string),
        role: me.as_ref().map(|m| m.role),
        me: me.as_ref().map(reference),
        machine: None,
    })
}

async fn create_org(
    state: &Arc<ServerState>,
    hub: &Hub,
    p: OrgCreateParams,
) -> Result<OrgCreated, RpcError> {
    // First what can fail for reasons outside the database.
    node_server::ensure_listening(state).await?;
    let (owner, invite, secret) = hub.db.create_org(&p.name, &p.owner).map_err(db_error)?;
    changed(state);
    Ok(OrgCreated {
        owner,
        invite: with_code(state, hub, invite, secret).await?,
    })
}

async fn with_code(
    state: &Arc<ServerState>,
    hub: &Hub,
    invite: Invite,
    secret: String,
) -> Result<InviteCreated, RpcError> {
    let port = node_server::ensure_listening(state).await?;
    let public = hub
        .public()
        .ok_or_else(|| RpcError::failed("the hub's listener for people is not open"))?;
    let addr = match &hub.config.node_address {
        Some(addr) => addr.clone(),
        None => format!("{}:{port}", public.host_name()),
    };
    let fingerprint = node_server::identity(state)?.fingerprint.clone();
    let url = hub.configured_url.as_ref().map(ToString::to_string);
    let code = InviteCode::new(addr, fingerprint, url.clone().unwrap_or_default(), secret).encode();
    Ok(InviteCreated {
        invite,
        url: url.map(|url| format!("{url}{JOIN_PATH}#{code}")),
        code,
    })
}
