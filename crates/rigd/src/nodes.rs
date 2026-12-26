//! The machines this `rigd` can build and run on.
//!
//! - **Paired nodes** (decision 004), in `~/.rig/nodes.toml`, with one task
//!   per node keeping a pinned TLS connection open.
//! - **Machines of the organization** (decision 025). On the hub they are
//!   the machines that joined it; on a joined machine, the others the hub
//!   says its owner may use. Their connections go through the hub and are
//!   opened when needed, one per member, so the far end always knows for
//!   whom it works.
//!
//! Both are used alike: ask [`Nodes::client`] for a connection by name.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use futures_util::future::BoxFuture;
use rig_core::auth::write_private_bytes;
use rig_core::client::{Client, ClientError};
use rig_core::pairing;
use rig_core::tls::Pin;
use rig_proto::hub::{Access, Machine, MemberRef, NodeMachine};
use rig_proto::methods::{
    NodeAddParams, NodeEntry, NodeInfoMethod, NodeLink, PairClaim, PairClaimParams, PairedNode,
};
use rig_proto::rpc::{Notification, RpcError};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::discovery::Discovery;
use crate::principal;

pub const NODES_FILE: &str = "nodes.toml";

/// How long to wait before reconnecting, doubling up to the maximum.
const BACKOFF_START: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(30);
/// Time allowed to reach a node before giving up on one attempt.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// A connection through the hub that nothing has used for this long, seen
/// twice in a row, is closed.
const TUNNEL_IDLE: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct NodesFile {
    #[serde(default, rename = "node")]
    nodes: Vec<StoredNode>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredNode {
    name: String,
    host: String,
    port: u16,
    fingerprint: String,
    /// Sent in `auth`, so it is kept as is; the file is private.
    token: String,
}

struct Linked {
    stored: StoredNode,
    link: NodeLink,
    client: Option<Arc<Client>>,
    task: Option<JoinHandle<()>>,
}

impl Drop for Linked {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

/// A machine of the organization, and who else may use it.
#[derive(Debug, Clone, PartialEq)]
pub struct OrgMachine {
    /// Its `access` is this machine's own; on a hub, `allowed` decides.
    pub machine: Machine,
    /// On a hub: the members its owner allowed. Unset on a joined machine.
    pub allowed: Option<Vec<String>>,
}

impl OrgMachine {
    fn access(&self, member: Option<&MemberRef>) -> Access {
        let Some(member) = member else {
            return Access::Refused;
        };
        match &self.allowed {
            Some(allowed) => rig_core::hub::access(
                self.machine.sharing,
                &self.machine.owner.id,
                allowed,
                &member.id,
            ),
            None => self.machine.access,
        }
    }

    /// Whether it is linked and can build and run some kind of app.
    fn builds(&self) -> bool {
        let info = self.machine.info.as_ref();
        info.is_some_and(|info| !info.targets.is_empty())
    }

    fn listed(&self, name: &str) -> PairedNode {
        PairedNode {
            entry: NodeEntry {
                name: name.to_owned(),
                host: String::new(),
                port: 0,
                fingerprint: String::new(),
            },
            link: match &self.machine.info {
                Some(info) => NodeLink::Connected { info: info.clone() },
                None => NodeLink::Offline {
                    error: "not connected to the hub".to_owned(),
                },
            },
            machine: Some(NodeMachine {
                id: self.machine.id.clone(),
                owner: self.machine.owner.clone(),
                sharing: self.machine.sharing,
            }),
        }
    }
}

/// Opens a connection through the hub to the machine with this id, for this
/// member.
pub type Dial =
    Box<dyn Fn(String, MemberRef) -> BoxFuture<'static, Result<Client, RpcError>> + Send + Sync>;

/// A connection through the hub. The lock keeps two callers from opening it
/// twice.
type Tunnel = Arc<tokio::sync::Mutex<Option<Arc<Client>>>>;
/// The machine's name here (jobs are routed by it), its id, and the member.
type TunnelKey = (String, String, String);

/// What [`Nodes::client`] found for a name.
enum Found {
    Paired(String, Arc<Client>),
    Org { name: String, id: String },
}

/// A node's name and a stream id the PC gave it.
type StreamKey = (String, u32);
/// A node's name and a job's id.
type JobKey = (String, String);

pub struct Nodes {
    home: PathBuf,
    my_name: String,
    nodes: Mutex<BTreeMap<String, Linked>>,
    /// The organization's machines, by the name they are used under here:
    /// the hub's, unless a paired node already has it.
    machines: Mutex<BTreeMap<String, OrgMachine>>,
    tunnels: Mutex<HashMap<TunnelKey, Tunnel>>,
    dial: OnceLock<Dial>,
    /// Who waits for a job's notifications, by node name and job id: a node
    /// speaks only for the jobs it was given.
    routes: Mutex<HashMap<JobKey, mpsc::UnboundedSender<Notification>>>,
    /// Who waits for a node's binary frames, by node name and stream id.
    streams: Mutex<HashMap<StreamKey, mpsc::Sender<Vec<u8>>>>,
    /// Signalled when a node is added or removed or its link changes.
    changed: Arc<tokio::sync::Notify>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn entry(stored: &StoredNode) -> NodeEntry {
    NodeEntry {
        name: stored.name.clone(),
        host: stored.host.clone(),
        port: stored.port,
        fingerprint: stored.fingerprint.clone(),
    }
}

impl Nodes {
    /// Reads `nodes.toml`; call [`Nodes::start_links`] to connect.
    pub fn load(home: &Path, my_name: String) -> Result<Arc<Self>, String> {
        let path = home.join(NODES_FILE);
        let file: NodesFile = match std::fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => NodesFile::default(),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let nodes = file
            .nodes
            .into_iter()
            .map(|stored| {
                let linked = Linked {
                    stored: stored.clone(),
                    link: NodeLink::Connecting,
                    client: None,
                    task: None,
                };
                (stored.name, linked)
            })
            .collect();
        Ok(Arc::new(Self {
            home: home.to_owned(),
            my_name,
            nodes: Mutex::new(nodes),
            machines: Mutex::default(),
            tunnels: Mutex::default(),
            dial: OnceLock::new(),
            routes: Mutex::default(),
            streams: Mutex::default(),
            changed: Arc::default(),
        }))
    }

    /// The name this machine pairs under.
    pub fn set_name(&mut self, name: &str) {
        name.clone_into(&mut self.my_name);
    }

    /// Signalled (`notify_one`) whenever [`Nodes::list`] may have changed.
    pub fn changes(&self) -> Arc<tokio::sync::Notify> {
        Arc::clone(&self.changed)
    }

    pub fn start_links(self: &Arc<Self>) {
        let names: Vec<String> = lock(&self.nodes).keys().cloned().collect();
        for name in names {
            self.spawn_link(&name);
        }
    }

    fn save(&self) -> Result<(), RpcError> {
        let file = NodesFile {
            nodes: lock(&self.nodes)
                .values()
                .map(|l| l.stored.clone())
                .collect(),
        };
        let text = toml::to_string(&file).map_err(|e| RpcError::internal(e.to_string()))?;
        write_private_bytes(&self.home.join(NODES_FILE), text.as_bytes())
            .map_err(|e| RpcError::failed(e.to_string()))
    }

    pub fn list(&self) -> Vec<PairedNode> {
        let mut list: Vec<PairedNode> = lock(&self.nodes)
            .values()
            .map(|l| PairedNode {
                entry: entry(&l.stored),
                link: l.link.clone(),
                machine: None,
            })
            .collect();
        list.extend(lock(&self.machines).iter().map(|(name, m)| m.listed(name)));
        list
    }

    /// Whether there is no other machine for the current caller: no paired
    /// node, and none of the organization that they may use or ask for.
    pub fn is_empty(&self) -> bool {
        let member = principal::caller().member;
        lock(&self.nodes).is_empty()
            && !lock(&self.machines)
                .values()
                .any(|m| m.access(member.as_ref()) != Access::Refused)
    }

    /// What the current caller may do with the node called `name`; a paired
    /// one is there for everybody who may use this machine.
    pub fn access(&self, name: &str) -> Access {
        if lock(&self.nodes).contains_key(name) {
            return Access::Allowed;
        }
        let member = principal::caller().member;
        lock(&self.machines)
            .get(name)
            .map_or(Access::Refused, |m| m.access(member.as_ref()))
    }

    /// Whose machine `name` is, for a machine of the organization.
    pub fn owner_of(&self, name: &str) -> Option<MemberRef> {
        if lock(&self.nodes).contains_key(name) {
            return None;
        }
        let machines = lock(&self.machines);
        machines.get(name).map(|m| m.machine.owner.clone())
    }

    /// How to reach the organization's machines. Set once, at start.
    pub fn set_dial(&self, dial: Dial) {
        let _ = self.dial.set(dial);
    }

    /// Replaces the list of the organization's machines.
    pub fn set_machines(&self, list: Vec<OrgMachine>) {
        let paired: Vec<String> = lock(&self.nodes).keys().cloned().collect();
        let mut machines = BTreeMap::new();
        for machine in list {
            // The hub gives every machine a name of its own, but a node
            // paired with this rigd keeps its name whatever the hub says.
            let name = &machine.machine.name;
            let name = if paired.contains(name) || machines.contains_key(name) {
                machine.machine.id.clone()
            } else {
                name.clone()
            };
            machines.insert(name, machine);
        }
        *lock(&self.machines) = machines;
        self.changed.notify_one();
    }

    /// Pairs with a node: checks its certificate against the code, trades
    /// the secret for a token, stores the node and starts its link.
    pub async fn add(
        self: &Arc<Self>,
        params: NodeAddParams,
        discovery: &Discovery,
    ) -> Result<NodeEntry, RpcError> {
        let code = pairing::parse_code(&params.code)
            .map_err(|e| RpcError::invalid_params(e.to_string()))?;
        let (host, port) = match discovery.lookup(&params.host) {
            // A name seen on the LAN: dial its address.
            Some(found) if params.port.is_none() => (found.host, found.port),
            _ => (
                params.host.clone(),
                params.port.unwrap_or(rig_proto::DEFAULT_NODE_PORT),
            ),
        };

        let pin = Pin::prefix(&code.fingerprint_prefix);
        let client = tokio::time::timeout(
            CONNECT_TIMEOUT,
            Client::connect_node(&host, port, Arc::clone(&pin)),
        )
        .await
        .map_err(|_| RpcError::failed(format!("{host}:{port} did not answer in time")))?
        .map_err(|e| match &e {
            ClientError::Network { .. } if pin.seen().is_none() && is_cert_error(&e) => {
                RpcError::failed(format!(
                    "{host}:{port} is not the node that printed this code (its certificate \
                     does not match); check the host and the code"
                ))
            }
            _ => RpcError::failed(chain(&e)),
        })?;
        let fingerprint = pin
            .seen()
            .ok_or_else(|| RpcError::internal("the certificate was not recorded"))?;

        // Pairing again with the same node: it keeps its name here, and this
        // machine keeps its name there.
        let known = lock(&self.nodes)
            .values()
            .find(|l| l.stored.fingerprint == fingerprint)
            .map(|l| l.stored.clone());
        let claimed = client
            .call::<PairClaim>(PairClaimParams {
                secret: code.secret,
                name: self.my_name.clone(),
                replaces: known.as_ref().map(|k| k.token.clone()),
            })
            .await
            .map_err(|e| match e {
                ClientError::Rpc(e) if e.code == rig_proto::rpc::code::UNAUTHORIZED => {
                    RpcError::failed(
                        "the node refused the code: it is wrong, expired or used; run \
                         `rig pair` on the Mac again",
                    )
                }
                other => RpcError::failed(chain(&other)),
            })?;
        client.close().await;

        // Another node, or a machine of the organization, may be in use
        // under this name.
        let taken = |name: &str| {
            lock(&self.nodes).contains_key(name) || lock(&self.machines).contains_key(name)
        };
        let name = known.map_or_else(
            || {
                let mut name = claimed.name.clone();
                let mut n = 2;
                while taken(&name) {
                    name = format!("{}-{n}", claimed.name);
                    n += 1;
                }
                name
            },
            |known| known.name,
        );
        let stored = StoredNode {
            name,
            host,
            port,
            fingerprint,
            token: claimed.token,
        };
        let result = entry(&stored);
        {
            let mut nodes = lock(&self.nodes);
            nodes.insert(
                stored.name.clone(),
                Linked {
                    stored,
                    link: NodeLink::Connecting,
                    client: None,
                    task: None,
                },
            );
        }
        self.changed.notify_one();
        self.save()?;
        self.spawn_link(&result.name);
        tracing::info!(node = result.name, "paired");
        Ok(result)
    }

    pub fn remove(&self, name: &str) -> Result<(), RpcError> {
        if lock(&self.nodes).remove(name).is_none() {
            return Err(if lock(&self.machines).contains_key(name) {
                RpcError::failed(format!(
                    "{name} is a machine of your organization; `rig machine remove` removes it"
                ))
            } else {
                RpcError::not_found(format!("no paired node called {name}"))
            });
        }
        self.changed.notify_one();
        self.save()
    }

    /// A connection to `name`, or to the only node when `name` is `None`,
    /// and the name to use for it from here on. For a machine of the
    /// organization this acts for the current caller (`principal::caller`)
    /// and opens a connection if there is none.
    pub async fn client(
        self: &Arc<Self>,
        name: Option<&str>,
    ) -> Result<(String, Arc<Client>), RpcError> {
        match self.find(name)? {
            Found::Paired(name, client) => Ok((name, client)),
            Found::Org { name, id } => {
                let member = principal::caller()
                    .member
                    .ok_or_else(|| RpcError::forbidden("only members may use this machine"))?;
                let client = self.tunnel(&name, id, member).await?;
                Ok((name, client))
            }
        }
    }

    /// A machine of the organization by the name or id given, if the caller
    /// may use it or ask to.
    fn find_machine(&self, name: &str) -> Option<Found> {
        let member = principal::caller().member;
        lock(&self.machines)
            .iter()
            .find(|(n, m)| *n == name || m.machine.id == name)
            .filter(|(_, m)| m.access(member.as_ref()) != Access::Refused)
            .map(|(name, m)| Found::Org {
                name: name.clone(),
                id: m.machine.id.clone(),
            })
    }

    /// The machine of the organization to use when none is named: the only
    /// one this caller may use that builds apps.
    fn only_machine(&self) -> Result<Option<Found>, RpcError> {
        let member = principal::caller().member;
        let machines = lock(&self.machines);
        let mut usable = machines
            .iter()
            .filter(|(_, m)| m.builds() && m.access(member.as_ref()) == Access::Allowed);
        match (usable.next(), usable.next()) {
            (Some((name, m)), None) => Ok(Some(Found::Org {
                name: name.clone(),
                id: m.machine.id.clone(),
            })),
            (None, _) => Ok(None),
            _ => Err(RpcError::invalid_params(
                "several machines can do this; name one",
            )),
        }
    }

    fn find(&self, name: Option<&str>) -> Result<Found, RpcError> {
        let nodes = lock(&self.nodes);
        let linked = match name {
            // The paired name, or the name the node gives itself now.
            Some(name) => match nodes.get(name) {
                Some(linked) => linked,
                None => {
                    if let Some(found) = self.find_machine(name) {
                        return Ok(found);
                    }
                    nodes
                        .values()
                        .find(|l| {
                            matches!(&l.link, NodeLink::Connected { info } if info.name == name)
                        })
                        .ok_or_else(|| {
                            RpcError::not_found(format!("no paired node called {name}"))
                        })?
                }
            },
            None => {
                let mut all = nodes.values();
                match (all.next(), all.next()) {
                    (Some(only), None) => only,
                    (None, _) => {
                        return self.only_machine()?.ok_or_else(|| {
                            RpcError::failed(
                                "no node is paired; run `rig pair` on the Mac, then `rig node add`",
                            )
                        });
                    }
                    _ => {
                        return Err(RpcError::invalid_params(
                            "several nodes are paired; name one",
                        ));
                    }
                }
            }
        };
        match (&linked.client, &linked.link) {
            (Some(client), NodeLink::Connected { .. }) if !client.is_closed() => Ok(Found::Paired(
                linked.stored.name.clone(),
                Arc::clone(client),
            )),
            (_, NodeLink::Offline { error }) => Err(RpcError::failed(format!(
                "node {} is offline: {error}",
                linked.stored.name
            ))),
            _ => Err(RpcError::failed(format!(
                "still connecting to node {}",
                linked.stored.name
            ))),
        }
    }

    /// The open connection to a machine for a member, or a new one.
    async fn tunnel(
        self: &Arc<Self>,
        name: &str,
        id: String,
        member: MemberRef,
    ) -> Result<Arc<Client>, RpcError> {
        let key = (name.to_owned(), id.clone(), member.id.clone());
        let tunnel = Arc::clone(lock(&self.tunnels).entry(key.clone()).or_default());
        let mut open = tunnel.lock().await;
        if let Some(client) = open.as_ref().filter(|c| !c.is_closed()) {
            return Ok(Arc::clone(client));
        }
        let dial = self
            .dial
            .get()
            .ok_or_else(|| RpcError::internal("rigd is still starting"))?;
        let client = Arc::new(dial(id, member).await?);
        listen(&Arc::downgrade(self), name, &client);
        *open = Some(Arc::clone(&client));
        drop(open);
        tokio::spawn(close_when_idle(
            Arc::downgrade(self),
            key,
            Arc::downgrade(&client),
        ));
        Ok(client)
    }

    /// Takes `client` off the list unless someone uses it; `false` then.
    fn forget_tunnel(&self, key: &TunnelKey, client: &Arc<Client>) -> bool {
        let mut tunnels = lock(&self.tunnels);
        let Some(tunnel) = tunnels.get(key).cloned() else {
            return true;
        };
        // Locked: someone is taking or replacing it now.
        let Ok(open) = tunnel.try_lock() else {
            return false;
        };
        if open.as_ref().is_some_and(|c| Arc::ptr_eq(c, client)) {
            if Arc::strong_count(client) > 2 && !client.is_closed() {
                return false;
            }
            tunnels.remove(key);
        }
        true
    }

    /// Notifications `node` sends about job `job_id`, from now until
    /// [`Nodes::unroute`].
    pub fn route(&self, node: &str, job_id: &str) -> mpsc::UnboundedReceiver<Notification> {
        let (tx, rx) = mpsc::unbounded_channel();
        lock(&self.routes).insert((node.to_owned(), job_id.to_owned()), tx);
        rx
    }

    pub fn unroute(&self, job_id: &str) {
        lock(&self.routes).retain(|(_, job), _| job != job_id);
    }

    fn deliver(&self, node: &str, note: Notification) {
        let job = note.params.get("job_id").and_then(|v| v.as_str());
        let route = job.and_then(|id| {
            lock(&self.routes)
                .get(&(node.to_owned(), id.to_owned()))
                .cloned()
        });
        match route {
            Some(tx) => {
                let _ = tx.send(note);
            }
            None => tracing::debug!(method = note.method, "dropping a node notification"),
        }
    }

    /// Payloads of the frames `node` sends on `stream`, until
    /// [`Nodes::unroute_stream`]. Frames are dropped while the receiver is
    /// full.
    pub fn route_stream(&self, node: &str, stream: u32) -> mpsc::Receiver<Vec<u8>> {
        let (tx, rx) = mpsc::channel(2);
        lock(&self.streams).insert((node.to_owned(), stream), tx);
        rx
    }

    pub fn unroute_stream(&self, node: &str, stream: u32) {
        lock(&self.streams).remove(&(node.to_owned(), stream));
    }

    fn deliver_frame(&self, node: &str, frame: &[u8]) {
        let Ok((header, payload)) = rig_proto::frame::decode_frame(frame) else {
            tracing::debug!(node, "ignoring a bad frame");
            return;
        };
        let route = lock(&self.streams)
            .get(&(node.to_owned(), header.stream_id))
            .cloned();
        if let Some(tx) = route {
            let _ = tx.try_send(payload.to_vec());
        }
    }

    fn spawn_link(self: &Arc<Self>, name: &str) {
        let weak = Arc::downgrade(self);
        let task_name = name.to_owned();
        let task = tokio::spawn(async move { link_loop(weak, task_name).await });
        if let Some(linked) = lock(&self.nodes).get_mut(name) {
            if let Some(old) = linked.task.replace(task) {
                old.abort();
            }
        } else {
            task.abort();
        }
    }

    fn set(&self, name: &str, link: NodeLink, client: Option<Arc<Client>>) {
        if let Some(linked) = lock(&self.nodes).get_mut(name) {
            linked.link = link;
            linked.client = client;
        }
        self.changed.notify_one();
    }
}

/// Passes on what `client` receives from the node called `name`. The tasks
/// end by themselves once the connection's reader stops, after delivering
/// what was already received.
fn listen(nodes: &Weak<Nodes>, name: &str, client: &Client) {
    if let Some(mut notes) = client.take_notifications() {
        let (nodes, name) = (nodes.clone(), name.to_owned());
        tokio::spawn(async move {
            while let Some(note) = notes.recv().await {
                match nodes.upgrade() {
                    Some(n) => n.deliver(&name, note),
                    None => return,
                }
            }
        });
    }
    if let Some(mut frames) = client.take_frames() {
        let (nodes, name) = (nodes.clone(), name.to_owned());
        tokio::spawn(async move {
            while let Some(frame) = frames.recv().await {
                match nodes.upgrade() {
                    Some(n) => n.deliver_frame(&name, &frame),
                    None => return,
                }
            }
        });
    }
}

/// Closes a connection through the hub once only the list of them holds it.
async fn close_when_idle(nodes: Weak<Nodes>, key: TunnelKey, client: Weak<Client>) {
    let mut idle = false;
    loop {
        tokio::time::sleep(TUNNEL_IDLE).await;
        let (Some(nodes), Some(client)) = (nodes.upgrade(), client.upgrade()) else {
            return;
        };
        // Here and in the list.
        let unused = Arc::strong_count(&client) <= 2;
        if !client.is_closed() && !(unused && idle) {
            idle = unused;
            continue;
        }
        if nodes.forget_tunnel(&key, &client) {
            client.shut_down();
            return;
        }
        idle = false;
    }
}

/// Keeps one node connected, reconnecting with backoff.
async fn link_loop(nodes: Weak<Nodes>, name: String) {
    let mut backoff = BACKOFF_START;
    loop {
        let Some(stored) = nodes
            .upgrade()
            .and_then(|n| lock(&n.nodes).get(&name).map(|l| l.stored.clone()))
        else {
            return;
        };
        match connect(&stored).await {
            Ok((client, info)) => {
                backoff = BACKOFF_START;
                tracing::info!(node = name, host = stored.host, "node link up");
                let client = Arc::new(client);
                listen(&nodes, &name, &client);
                if let Some(n) = nodes.upgrade() {
                    n.set(
                        &name,
                        NodeLink::Connected { info },
                        Some(Arc::clone(&client)),
                    );
                }
                client.closed().await;
                tracing::warn!(node = name, "node link dropped");
                if let Some(n) = nodes.upgrade() {
                    n.set(
                        &name,
                        NodeLink::Offline {
                            error: "connection lost".to_owned(),
                        },
                        None,
                    );
                }
            }
            Err(error) => {
                tracing::debug!(node = name, error, "cannot reach node");
                if let Some(n) = nodes.upgrade() {
                    n.set(&name, NodeLink::Offline { error }, None);
                }
            }
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(BACKOFF_MAX);
    }
}

async fn connect(stored: &StoredNode) -> Result<(Client, rig_proto::methods::NodeInfo), String> {
    let attempt = async {
        let pin = Arc::new(Pin::Exact(stored.fingerprint.clone()));
        let mut client = Client::connect_node(&stored.host, stored.port, pin).await?;
        client.authenticate(&stored.token).await?;
        let info = client.call::<NodeInfoMethod>(()).await?;
        Ok::<_, ClientError>((client, info))
    };
    match tokio::time::timeout(CONNECT_TIMEOUT, attempt).await {
        Ok(Ok(linked)) => Ok(linked),
        Ok(Err(e)) => Err(chain(&e)),
        Err(_) => Err("timed out".to_owned()),
    }
}

fn is_cert_error(error: &ClientError) -> bool {
    chain(error).contains("certificate")
}

fn chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}
