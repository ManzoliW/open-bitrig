//! This machine as a member of an organization: joining, the link it keeps
//! open to the hub, who may use it, and the way to the other machines. See
//! docs/decisions/025-hub-and-organizations.md.
//!
//! The hub says who is calling; whether they may is decided here, from what
//! this machine's owner set on it.

use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use rig_core::client::{Client, ClientError, call_on, dial_node};
use rig_core::hub::access;
use rig_core::hub::code::{InviteCode, split_addr};
use rig_core::hub::membership::Membership;
use rig_core::tls::Pin;
use rig_core::wire::{Duplex, PING_EVERY, Wire};
use rig_proto::hub::*;
use rig_proto::methods::{Auth, AuthParams, Method, NotificationMethod};
use rig_proto::rpc::{Message, Notification, Request, Response, RpcError, code};
use serde_json::Value;
use tokio::sync::{Notify, watch};
use tokio::task::JoinHandle;

use crate::nodes::OrgMachine;
use crate::people::PublicUrl;
use crate::principal::Principal;
use crate::sessions::Parties;
use crate::{ServerState, error_chain};

/// How long to wait before linking again, doubling up to the maximum.
const BACKOFF_START: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(30);
/// Between tries once the hub has said no: it will hardly change its mind.
const REFUSED_WAIT: Duration = Duration::from_secs(300);
/// Time allowed to reach the hub.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Time the hub has to connect this machine to another one.
const RELAY_TIMEOUT: Duration = Duration::from_secs(30);

pub struct Joined {
    home: std::path::PathBuf,
    membership: Mutex<Option<Membership>>,
    /// The owner's role, from the hub.
    role: Mutex<Option<Role>>,
    /// Why the link is down; `None` while it is up.
    offline: Mutex<Option<String>>,
    /// The hub should hear about a change of sharing.
    changed: Notify,
    link: Mutex<Option<JoinHandle<()>>>,
    /// Held while joining, so two joins cannot run at once.
    joining: tokio::sync::Mutex<()>,
    /// Changes when this machine leaves its organization.
    left: watch::Sender<()>,
}

impl Drop for Joined {
    fn drop(&mut self) {
        if let Some(link) = lock(&self.link).take() {
            link.abort();
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

const NOT_JOINED: &str =
    "this machine is not in an organization; run `rig join <code>` with an invite";

fn not_joined() -> RpcError {
    RpcError::failed(NOT_JOINED)
}

impl Joined {
    pub fn load(home: &std::path::Path) -> Result<Self, String> {
        Ok(Self {
            home: home.to_owned(),
            membership: Mutex::new(Membership::load(home)?),
            role: Mutex::default(),
            offline: Mutex::new(Some("connecting".to_owned())),
            changed: Notify::new(),
            link: Mutex::default(),
            joining: tokio::sync::Mutex::default(),
            left: watch::Sender::new(()),
        })
    }

    fn get(&self) -> Option<Membership> {
        lock(&self.membership).clone()
    }

    /// This machine's owner.
    pub fn member(&self) -> Option<MemberRef> {
        lock(&self.membership).as_ref().map(|m| MemberRef {
            id: m.member_id.clone(),
            name: m.member_name.clone(),
        })
    }

    /// Changes when this machine leaves its organization.
    pub fn leaving(&self) -> watch::Receiver<()> {
        self.left.subscribe()
    }

    /// Whether `member` may run code here.
    fn access(&self, member: &str) -> Access {
        lock(&self.membership)
            .as_ref()
            .map_or(Access::Refused, |m| {
                access(m.sharing, &m.member_id, &m.allowed, member)
            })
    }
}

fn joined_machine(joined: &Joined, m: &Membership) -> JoinedMachine {
    JoinedMachine {
        id: m.machine_id.clone(),
        name: m.machine_name.clone(),
        sharing: m.sharing,
        allowed: m.allowed.clone(),
        offline: lock(&joined.offline).clone(),
    }
}

pub(crate) fn info(state: &ServerState) -> OrgInfo {
    let joined = &state.joined;
    match joined.get() {
        Some(m) => OrgInfo {
            hub: HubRole::Joined,
            org: Some(m.org.clone()),
            // Older hubs without a domain gave an address of their own.
            public_url: PublicUrl::parse(&m.public_url)
                .filter(|url| !url.is_loopback())
                .map(|url| url.to_string()),
            me: joined.member(),
            role: *lock(&joined.role),
            machine: Some(joined_machine(joined, &m)),
        },
        None => OrgInfo {
            hub: HubRole::None,
            org: None,
            public_url: None,
            me: None,
            role: None,
            machine: None,
        },
    }
}

// ----------------------------------------------------- joining, leaving

pub(crate) async fn join(
    state: &Arc<ServerState>,
    params: HubJoinParams,
) -> Result<OrgInfo, RpcError> {
    let joined = &state.joined;
    let _joining = joined.joining.lock().await;
    if state.hub.is_some() {
        return Err(RpcError::failed(
            "this rigd is a hub, so it cannot join one",
        ));
    }
    if let Some(m) = joined.get() {
        return Err(RpcError::failed(format!(
            "this machine is already in {}; run `rig leave` first",
            m.org
        )));
    }
    let code =
        InviteCode::parse(&params.code).map_err(|e| RpcError::invalid_params(e.to_string()))?;
    let mut socket = dial(&code.addr, &code.fingerprint).await?;
    let claim = call_on::<InviteClaim>(
        &mut socket,
        InviteClaimParams {
            secret: code.secret,
            name: params.name,
            machine: Some(state.name().to_owned()),
        },
    );
    let claimed = tokio::time::timeout(CONNECT_TIMEOUT, claim)
        .await
        .map_err(|_| RpcError::failed("the hub did not answer in time"))?
        .map_err(|e| match e {
            ClientError::Rpc(e) if e.code == code::UNAUTHORIZED => RpcError::failed(
                "the hub refused the invite: it is wrong, used, revoked or expired; ask for a \
                 new one",
            ),
            ClientError::Rpc(e) => e,
            e => RpcError::failed(error_chain(&e)),
        })?;
    let machine = claimed
        .machine
        .ok_or_else(|| RpcError::failed("the hub did not take this machine"))?;
    let membership = Membership {
        org: claimed.org,
        hub: code.addr,
        fingerprint: code.fingerprint,
        public_url: code.url,
        member_id: claimed.member.id,
        member_name: claimed.member.name,
        machine_id: machine.id,
        machine_name: machine.name,
        sharing: Sharing::default(),
        allowed: Vec::new(),
        machine_token: machine.token,
        member_token: claimed.token,
    };
    membership.save(&joined.home).map_err(RpcError::failed)?;
    tracing::info!(org = membership.org, "joined an organization");
    *lock(&joined.membership) = Some(membership);
    *lock(&joined.role) = Some(claimed.member.role);
    start(state);
    state.events.push::<OrgChanged>(());
    Ok(info(state))
}

pub(crate) async fn leave(state: &Arc<ServerState>) -> Result<(), RpcError> {
    let joined = &state.joined;
    let _joining = joined.joining.lock().await;
    let m = joined.get().ok_or_else(not_joined)?;
    let remove = MachineParams {
        machine: m.machine_id.clone(),
    };
    let request = Request::new(0, MachineRemove::NAME, remove);
    if let Err(e) = forward(state, &request).await {
        // The tokens are deleted here all the same.
        tracing::warn!("the hub did not hear that this machine left: {}", e.message);
    }
    Membership::forget(&joined.home).map_err(RpcError::failed)?;
    *lock(&joined.membership) = None;
    *lock(&joined.role) = None;
    if let Some(link) = lock(&joined.link).take() {
        link.abort();
    }
    joined.left.send_replace(());
    state.nodes.set_machines(Vec::new());
    end_refused(state);
    state.events.push::<OrgChanged>(());
    Ok(())
}

// --------------------------------------------------------------- sharing

pub(crate) fn share(state: &ServerState, sharing: Sharing) -> Result<JoinedMachine, RpcError> {
    update(state, |m| m.sharing = sharing)
}

pub(crate) async fn allow(
    state: &Arc<ServerState>,
    member: &str,
    allow: bool,
) -> Result<JoinedMachine, RpcError> {
    let known = state.joined.get().ok_or_else(not_joined)?;
    // Taking it back must work without the hub, by id.
    let id = if known.allowed.iter().any(|m| m == member) {
        member.to_owned()
    } else {
        let request = Request::new(0, MemberList::NAME, ());
        let members: Vec<Member> = serde_json::from_value(forward(state, &request).await?)
            .map_err(|e| RpcError::internal(e.to_string()))?;
        let mut named = members
            .iter()
            .filter(|m| m.id == member || m.name.to_lowercase() == member.to_lowercase());
        match (named.next(), named.next()) {
            (Some(member), None) => member.id.clone(),
            (None, _) => return Err(RpcError::not_found(format!("no member called {member}"))),
            _ => {
                return Err(RpcError::invalid_params(format!(
                    "several members are called {member}; use an id from `rig member list`"
                )));
            }
        }
    };
    update(state, |m| {
        m.allowed.retain(|x| *x != id);
        if allow {
            m.allowed.push(id.clone());
        }
    })
}

/// Changes who may use this machine: saves it, closes connections it no
/// longer allows, and tells the hub.
fn update(
    state: &ServerState,
    change: impl FnOnce(&mut Membership),
) -> Result<JoinedMachine, RpcError> {
    if state.hub.is_some() {
        return Err(RpcError::failed(
            "this is the hub; sharing is set on the machines that joined it",
        ));
    }
    let joined = &state.joined;
    let updated = {
        let mut slot = lock(&joined.membership);
        let mut updated = slot.clone().ok_or_else(not_joined)?;
        change(&mut updated);
        updated.save(&joined.home).map_err(RpcError::failed)?;
        *slot = Some(updated.clone());
        updated
    };
    end_refused(state);
    joined.changed.notify_one();
    state.events.push::<OrgChanged>(());
    Ok(joined_machine(joined, &updated))
}

/// Closes the connections of members who may no longer use this machine.
fn end_refused(state: &ServerState) {
    state.sessions.end(None, |parties| {
        parties
            .members
            .iter()
            .any(|member| state.joined.access(member) != Access::Allowed)
    });
}

// -------------------------------------------------------------- the link

/// Keeps the link to the hub open, if this machine joined one.
pub(crate) fn start(state: &Arc<ServerState>) {
    if state.hub.is_some() || state.joined.get().is_none() {
        return;
    }
    let link = tokio::spawn(keep_link(Arc::downgrade(state)));
    if let Some(old) = lock(&state.joined.link).replace(link) {
        old.abort();
    }
}

async fn keep_link(state: Weak<ServerState>) {
    let mut backoff = BACKOFF_START;
    loop {
        let Some(membership) = state.upgrade().and_then(|s| s.joined.get()) else {
            return;
        };
        let (error, wait) = match open_link(&state, &membership).await {
            Ok(link) => {
                backoff = BACKOFF_START;
                hold_link(&state, link).await;
                ("the connection to the hub was lost".to_owned(), backoff)
            }
            Err(e) if e.code == code::UNAUTHORIZED => (
                "the hub no longer accepts this machine; run `rig leave`, then join again with a \
                 new invite"
                    .to_owned(),
                REFUSED_WAIT,
            ),
            Err(e) => (e.message, backoff),
        };
        let Some(strong) = state.upgrade() else {
            return;
        };
        tracing::warn!("no link to the hub: {error}");
        *lock(&strong.joined.offline) = Some(error);
        // Nothing can be reached without the hub.
        strong.nodes.set_machines(Vec::new());
        strong.events.push::<OrgChanged>(());
        drop(strong);
        tokio::time::sleep(wait).await;
        backoff = (backoff * 2).min(BACKOFF_MAX);
    }
}

fn link_state(state: &ServerState) -> Option<LinkState> {
    let m = state.joined.get()?;
    Some(LinkState {
        info: state.node_info(),
        sharing: m.sharing,
        allowed: m.allowed,
    })
}

async fn open_link(state: &Weak<ServerState>, m: &Membership) -> Result<Duplex, RpcError> {
    let mut socket = authenticated(m, &m.machine_token).await?;
    let strong = state.upgrade().ok_or_else(not_joined)?;
    let link = link_state(&strong).ok_or_else(not_joined)?;
    drop(strong);
    let opened = tokio::time::timeout(CONNECT_TIMEOUT, call_on::<LinkOpen>(&mut socket, link))
        .await
        .map_err(|_| RpcError::failed("the hub did not answer in time"))?
        .map_err(rpc_error)?;
    let strong = state.upgrade().ok_or_else(not_joined)?;
    *lock(&strong.joined.role) = Some(opened.role);
    *lock(&strong.joined.offline) = None;
    tracing::info!(org = opened.org, "linked to the hub");
    strong.events.push::<OrgChanged>(());
    Ok(socket)
}

/// Answers the hub until the connection ends.
async fn hold_link(state: &Weak<ServerState>, socket: Duplex) {
    let mut socket = socket.ending_when_idle();
    let mut pings = tokio::time::interval(PING_EVERY);
    loop {
        let changed = async {
            match state.upgrade() {
                // Not holding `state` while waiting would lose the borrow;
                // the ping ends the wait often enough.
                Some(state) => state.joined.changed.notified().await,
                None => std::future::pending().await,
            }
        };
        let out = tokio::select! {
            message = socket.stream.next() => match message {
                Some(Wire::Text(text)) => match answer_hub(state, &text) {
                    Some(reply) => Wire::Text(reply),
                    None => continue,
                },
                Some(Wire::Close(_)) | None => return,
                Some(_) => continue,
            },
            _ = pings.tick() => {
                if state.strong_count() == 0 {
                    return;
                }
                Wire::Ping
            }
            () = changed => {
                let Some(link) = state.upgrade().and_then(|s| link_state(&s)) else {
                    return;
                };
                Wire::Text(to_text(&Notification::new(LinkChanged::NAME, link)))
            }
        };
        if socket.sink.send(out).await.is_err() {
            return;
        }
    }
}

fn to_text(message: &impl serde::Serialize) -> String {
    serde_json::to_string(message).expect("protocol types always serialize")
}

/// One message from the hub on the link; the reply, if it needs one.
fn answer_hub(state: &Weak<ServerState>, text: &str) -> Option<String> {
    let state = state.upgrade()?;
    let request = match serde_json::from_str::<Message>(text) {
        Ok(Message::Request(request)) => request,
        Ok(Message::Notification(note)) if note.method == LinkMachines::NAME => {
            if let Ok(p) = serde_json::from_value::<LinkMachinesParams>(note.params) {
                state.nodes.set_machines(
                    p.machines
                        .into_iter()
                        .map(|machine| OrgMachine {
                            machine,
                            allowed: None,
                        })
                        .collect(),
                );
                state.events.push::<OrgChanged>(());
            }
            return None;
        }
        _ => return None,
    };
    let result = if request.method == RelayAccept::NAME {
        crate::parse_params::<RelayAcceptParams>(&request).and_then(|p| accept(&state, p))
    } else {
        Err(RpcError::method_not_found(&request.method))
    };
    Some(to_text(&match result {
        Ok(()) => Response::ok(request.id, ()),
        Err(e) => Response::err(Some(request.id), e),
    }))
}

/// `relay.accept`: lets the caller in, if this machine's own settings do.
fn accept(state: &Arc<ServerState>, p: RelayAcceptParams) -> Result<(), RpcError> {
    if state.joined.access(&p.member.id) != Access::Allowed {
        tracing::warn!(
            member = p.member.id,
            caller = p.caller,
            "refused a member this machine is not shared with"
        );
        return Err(RpcError::forbidden(
            "this machine is not shared with that member",
        ));
    }
    let state = Arc::clone(state);
    tokio::spawn(async move {
        if let Err(e) = serve_caller(state, p).await {
            tracing::warn!("cannot connect back to the hub: {}", e.message);
        }
    });
    Ok(())
}

/// Dials the hub with the ticket, then answers whoever waits there the way
/// a paired node would.
async fn serve_caller(state: Arc<ServerState>, p: RelayAcceptParams) -> Result<(), RpcError> {
    let m = state.joined.get().ok_or_else(not_joined)?;
    let mut socket = authenticated(&m, &m.machine_token).await?;
    let ticket = RelayJoinParams { ticket: p.ticket };
    tokio::time::timeout(CONNECT_TIMEOUT, call_on::<RelayJoin>(&mut socket, ticket))
        .await
        .map_err(|_| RpcError::failed("the hub did not answer in time"))?
        .map_err(rpc_error)?;
    let session = state.sessions.open(Parties::member(&p.member.id));
    // Sharing may have changed since `accept`.
    if state.joined.access(&p.member.id) != Access::Allowed {
        return Err(not_joined());
    }
    // Each caller's synced copies are kept apart. The prefix keeps them
    // apart from paired machines too, whatever the hub calls the caller.
    let name = if p.caller == "hub" {
        format!("org-hub-{}", p.member.id)
    } else {
        format!("org-{}", p.caller)
    };
    tracing::info!(member = p.member.id, caller = p.caller, "serving a member");
    let principal = Principal::Peer {
        name,
        member: Some(p.member),
    };
    crate::answer(
        socket.ending_when_idle(),
        state,
        principal,
        Some(session),
        true,
    )
    .await;
    Ok(())
}

// ---------------------------------------------------- calls to the hub

fn rpc_error(e: ClientError) -> RpcError {
    match e {
        ClientError::Rpc(e) => e,
        e => RpcError::failed(format!("the hub: {}", error_chain(&e))),
    }
}

/// A connection to the hub's TLS listener, whose certificate must be the
/// one the invite named.
async fn dial(addr: &str, fingerprint: &str) -> Result<Duplex, RpcError> {
    let (host, port) = split_addr(addr)
        .ok_or_else(|| RpcError::failed(format!("{addr} is not a hub's address")))?;
    let pin = Arc::new(Pin::Exact(fingerprint.to_owned()));
    tokio::time::timeout(CONNECT_TIMEOUT, dial_node(&host, port, pin))
        .await
        .map_err(|_| RpcError::failed(format!("{addr} did not answer in time")))?
        .map_err(|e| {
            let text = error_chain(&e);
            RpcError::failed(if text.contains("certificate") {
                format!("{addr} is not the hub that made the invite: its certificate differs")
            } else {
                text
            })
        })
}

async fn authenticated(m: &Membership, token: &str) -> Result<Duplex, RpcError> {
    let mut socket = dial(&m.hub, &m.fingerprint).await?;
    let auth = AuthParams {
        token: token.to_owned(),
    };
    tokio::time::timeout(CONNECT_TIMEOUT, call_on::<Auth>(&mut socket, auth))
        .await
        .map_err(|_| RpcError::failed("the hub did not answer in time"))?
        .map_err(rpc_error)?;
    Ok(socket)
}

/// Passes a request of this machine's user on to the hub, as its member.
pub(crate) async fn forward(state: &ServerState, request: &Request) -> Result<Value, RpcError> {
    let client = Arc::new(member_line(state).await?);
    let params = request.params.clone();
    let result = ask_hub(Arc::clone(&client), request.method.clone(), params).await;
    client.shut_down();
    result
}

/// A connection to the hub as this machine's member.
pub(crate) async fn member_line(state: &ServerState) -> Result<Client, RpcError> {
    let m = state.joined.get().ok_or_else(not_joined)?;
    let socket = authenticated(&m, &m.member_token).await?;
    Ok(Client::over(socket.ending_when_idle(), true))
}

pub(crate) async fn ask_hub(
    client: Arc<Client>,
    method: String,
    params: Value,
) -> Result<Value, RpcError> {
    tokio::time::timeout(RELAY_TIMEOUT, client.call_raw(&method, params))
        .await
        .map_err(|_| RpcError::failed("the hub did not answer in time"))?
        .map_err(rpc_error)
}

/// A connection to another machine of the organization, through the hub.
pub(crate) async fn tunnel(state: &ServerState, machine: &str) -> Result<Client, RpcError> {
    let m = state.joined.get().ok_or_else(not_joined)?;
    let mut socket = authenticated(&m, &m.machine_token).await?;
    let open = call_on::<RelayOpen>(
        &mut socket,
        MachineParams {
            machine: machine.to_owned(),
        },
    );
    tokio::time::timeout(RELAY_TIMEOUT, open)
        .await
        .map_err(|_| RpcError::failed("the hub did not answer in time"))?
        .map_err(rpc_error)?;
    Ok(Client::over(socket.ending_when_idle(), true))
}

#[cfg(test)]
mod tests {
    use rig_core::auth::TokenStore;

    use super::*;

    /// A joined machine whose sharing is `sharing`, and what it answers when
    /// the hub says that Ana calls.
    async fn asked_for_ana(sharing: Sharing, allowed: &[&str]) -> Response {
        let home = tempfile::tempdir().unwrap();
        let membership = Membership {
            org: "Acme".into(),
            hub: "127.0.0.1:1".into(),
            fingerprint: "00".into(),
            public_url: "http://127.0.0.1:1".into(),
            member_id: "u-olga".into(),
            member_name: "Olga".into(),
            machine_id: "m-1".into(),
            machine_name: "mac".into(),
            sharing,
            allowed: allowed.iter().map(ToString::to_string).collect(),
            machine_token: "a".into(),
            member_token: "b".into(),
        };
        membership.save(home.path()).unwrap();
        let state = ServerState::new(TokenStore::default(), home.path().to_owned()).unwrap();
        let state = Arc::new(state);
        let accept = RelayAcceptParams {
            ticket: "t".into(),
            caller: "hub".into(),
            member: MemberRef {
                id: "u-ana".into(),
                name: "Olga".into(),
            },
        };
        let request = to_text(&Request::new(1, RelayAccept::NAME, accept));
        let reply = answer_hub(&Arc::downgrade(&state), &request).unwrap();
        serde_json::from_str(&reply).unwrap()
    }

    #[tokio::test]
    async fn the_machine_itself_refuses_whom_its_owner_does_not_allow() {
        for (sharing, allowed) in [
            (Sharing::Private, &[][..]),
            (Sharing::Private, &["u-ana"]),
            (Sharing::Ask, &["u-bea"]),
        ] {
            let reply = asked_for_ana(sharing, allowed).await;
            assert_eq!(
                reply.into_result::<Value>().unwrap_err().code,
                code::FORBIDDEN
            );
        }
        for (sharing, allowed) in [(Sharing::Ask, &["u-ana"][..]), (Sharing::Org, &[])] {
            assert!(
                asked_for_ana(sharing, allowed)
                    .await
                    .into_result::<Value>()
                    .is_ok()
            );
        }
    }
}
