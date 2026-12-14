//! The PC side of node links: paired nodes in `~/.rig/nodes.toml`, and one
//! task per node keeping a pinned TLS connection open.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use rig_core::auth::write_private_bytes;
use rig_core::client::{Client, ClientError};
use rig_core::pairing;
use rig_core::tls::Pin;
use rig_proto::methods::{
    NodeAddParams, NodeEntry, NodeInfoMethod, NodeLink, PairClaim, PairClaimParams, PairedNode,
};
use rig_proto::rpc::{Notification, RpcError};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::discovery::Discovery;

pub const NODES_FILE: &str = "nodes.toml";

/// How long to wait before reconnecting, doubling up to the maximum.
const BACKOFF_START: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(30);
/// Time allowed to reach a node before giving up on one attempt.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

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

/// A node's name and a stream id the PC gave it.
type StreamKey = (String, u32);

pub struct Nodes {
    home: PathBuf,
    my_name: String,
    nodes: Mutex<BTreeMap<String, Linked>>,
    /// Who waits for a job's notifications from a node, by job id.
    routes: Mutex<HashMap<String, mpsc::UnboundedSender<Notification>>>,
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
        lock(&self.nodes)
            .values()
            .map(|l| PairedNode {
                entry: entry(&l.stored),
                link: l.link.clone(),
            })
            .collect()
    }

    pub fn is_empty(&self) -> bool {
        lock(&self.nodes).is_empty()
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

        let claimed = client
            .call::<PairClaim>(PairClaimParams {
                secret: code.secret,
                name: self.my_name.clone(),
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

        let stored = StoredNode {
            name: claimed.name,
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
            return Err(RpcError::not_found(format!("no paired node called {name}")));
        }
        self.changed.notify_one();
        self.save()
    }

    /// The link to `name`, or to the only node when `name` is `None`.
    pub fn client(&self, name: Option<&str>) -> Result<(String, Arc<Client>), RpcError> {
        let nodes = lock(&self.nodes);
        let linked = match name {
            // The paired name, or the name the node gives itself now.
            Some(name) => nodes
                .get(name)
                .or_else(|| {
                    nodes.values().find(
                        |l| matches!(&l.link, NodeLink::Connected { info } if info.name == name),
                    )
                })
                .ok_or_else(|| RpcError::not_found(format!("no paired node called {name}")))?,
            None => {
                let mut all = nodes.values();
                match (all.next(), all.next()) {
                    (Some(only), None) => only,
                    (None, _) => {
                        return Err(RpcError::failed(
                            "no node is paired; run `rig pair` on the Mac, then `rig node add`",
                        ));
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
            (Some(client), NodeLink::Connected { .. }) if !client.is_closed() => {
                Ok((linked.stored.name.clone(), Arc::clone(client)))
            }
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

    /// Notifications nodes send about job `job_id`, from now until
    /// [`Nodes::unroute`].
    pub fn route(&self, job_id: &str) -> mpsc::UnboundedReceiver<Notification> {
        let (tx, rx) = mpsc::unbounded_channel();
        lock(&self.routes).insert(job_id.to_owned(), tx);
        rx
    }

    pub fn unroute(&self, job_id: &str) {
        lock(&self.routes).remove(job_id);
    }

    fn deliver(&self, note: Notification) {
        let job = note.params.get("job_id").and_then(|v| v.as_str());
        let route = job.and_then(|id| lock(&self.routes).get(id).cloned());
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
                // Ends by itself once the connection's reader stops, after
                // delivering what was already received.
                if let Some(mut notes) = client.take_notifications() {
                    let nodes = nodes.clone();
                    tokio::spawn(async move {
                        while let Some(note) = notes.recv().await {
                            match nodes.upgrade() {
                                Some(n) => n.deliver(note),
                                None => return,
                            }
                        }
                    });
                }
                if let Some(mut frames) = client.take_frames() {
                    let nodes = nodes.clone();
                    let name = name.clone();
                    tokio::spawn(async move {
                        while let Some(frame) = frames.recv().await {
                            match nodes.upgrade() {
                                Some(n) => n.deliver_frame(&name, &frame),
                                None => return,
                            }
                        }
                    });
                }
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
