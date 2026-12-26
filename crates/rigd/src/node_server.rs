//! The node listener: `wss://<bind>:7421/rpc` for paired machines, and the
//! pairing window that lets a new one in. See
//! docs/decisions/004-pairing-and-sync.md.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

use axum::Router;
use axum::extract::connect_info::Connected;
use axum::routing::get;
use axum::serve::IncomingStream;
use rig_core::auth::generate_token;
use rig_core::pairing;
use rig_core::tls::{Identity, constant_time_eq};
use rig_proto::methods::{PairClaimParams, PairClaimResult, PairingCode};
use rig_proto::rpc::RpcError;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_rustls::server::TlsStream;

use crate::ServerState;
use crate::gate::{Gated, Visitor};

/// Prefix of the token names given to paired machines.
pub const PEER_PREFIX: &str = "node:";

/// Time a new connection has to finish its TLS handshake.
const HANDSHAKE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// An open pairing window.
pub struct Pairing {
    secret: String,
    expires: Instant,
    tries: u32,
}

/// The running node listener.
pub struct NodeListener {
    pub port: u16,
    tasks: Vec<JoinHandle<()>>,
}

impl Drop for NodeListener {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

/// TLS connections, handshaken concurrently so one slow client cannot hold
/// up the others.
struct TlsListener {
    accepted: mpsc::Receiver<(Gated<TlsStream<TcpStream>>, SocketAddr)>,
    local: SocketAddr,
}

impl Connected<IncomingStream<'_, TlsListener>> for Visitor {
    fn connect_info(stream: IncomingStream<'_, TlsListener>) -> Self {
        Self::of(stream.io(), *stream.remote_addr())
    }
}

impl axum::serve::Listener for TlsListener {
    type Io = Gated<TlsStream<TcpStream>>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        match self.accepted.recv().await {
            Some(conn) => conn,
            // The accept task ended: serve nothing more.
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        Ok(self.local)
    }
}

/// This node's TLS identity, made on first use.
pub fn identity(state: &ServerState) -> Result<&Identity, RpcError> {
    if let Some(identity) = state.identity.get() {
        return Ok(identity);
    }
    let identity =
        Identity::load_or_create(&state.home).map_err(|e| RpcError::failed(e.to_string()))?;
    Ok(state.identity.get_or_init(|| identity))
}

/// Opens the node listener if it is not open yet; returns its port.
///
/// Boxed: the listener serves handlers that can call this again, which an
/// `async fn` cannot express.
pub fn ensure_listening(
    state: &Arc<ServerState>,
) -> futures_util::future::BoxFuture<'_, Result<u16, RpcError>> {
    Box::pin(open_listener(state))
}

async fn open_listener(state: &Arc<ServerState>) -> Result<u16, RpcError> {
    let mut slot = state.node_listener.lock().await;
    if let Some(listener) = slot.as_ref() {
        return Ok(listener.port);
    }
    let identity = identity(state)?.clone();
    let tls = identity
        .server_config()
        .map_err(|e| RpcError::failed(e.to_string()))?;
    let bind = (state.node_config.bind.as_str(), state.node_config.port);
    let tcp = TcpListener::bind(bind).await.map_err(|e| {
        RpcError::failed(format!(
            "cannot listen for nodes on {}:{}: {e}",
            bind.0, bind.1
        ))
    })?;
    let local = tcp
        .local_addr()
        .map_err(|e| RpcError::failed(e.to_string()))?;

    let (tx, accepted) = mpsc::channel(16);
    let acceptor = tokio_rustls::TlsAcceptor::from(tls);
    let doors = Arc::clone(&state.doors);
    let accept_task = tokio::spawn(async move {
        loop {
            let (stream, peer) = match tcp.accept().await {
                Ok(conn) => conn,
                Err(e) => {
                    tracing::warn!("node listener accept failed: {e}");
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                    continue;
                }
            };
            let Some(knock) = doors.knock(peer.ip()) else {
                continue;
            };
            let _ = stream.set_nodelay(true);
            let acceptor = acceptor.clone();
            let tx = tx.clone();
            tokio::spawn(async move {
                match tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(stream)).await {
                    Ok(Ok(tls)) => {
                        let _ = tx.send((Gated::closed(tls, knock), peer)).await;
                    }
                    Ok(Err(e)) => tracing::debug!(%peer, "TLS handshake failed: {e}"),
                    Err(_) => tracing::debug!(%peer, "TLS handshake timed out"),
                }
            });
        }
    });

    let router = Router::new()
        .route(
            rig_proto::RPC_PATH,
            get(crate::node_rpc_upgrade).with_state(Arc::clone(state)),
        )
        .into_make_service_with_connect_info::<Visitor>();
    let serve_task = tokio::spawn(async move {
        let listener = TlsListener { accepted, local };
        if let Err(e) = axum::serve(listener, router).await {
            tracing::error!("node listener stopped: {e}");
        }
    });

    tracing::info!(addr = %local, fingerprint = identity.fingerprint, "node listener open");
    if state.node_config.discovery {
        state
            .discovery
            .advertise(&state.name, local.port(), &identity.fingerprint);
    }
    *slot = Some(NodeListener {
        port: local.port(),
        tasks: vec![accept_task, serve_task],
    });
    Ok(local.port())
}

/// Closes the node listener when nothing needs it: no pairing window, no
/// paired peer, and no organization whose machines connect to it.
pub async fn close_if_unused(state: &ServerState) {
    let waiting = state
        .pairing
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_ref()
        .is_some_and(|p| p.expires > Instant::now());
    let hub = state.hub.as_ref();
    let organization = hub.is_some_and(|hub| !matches!(hub.db.org(), Ok(None)));
    if waiting || organization || has_peers(state) {
        return;
    }
    if state.node_listener.lock().await.take().is_some() {
        state.discovery.withdraw();
        tracing::info!("node listener closed: no pairing code waits and no peer is paired");
    }
}

/// Whether any machine is paired with this node.
pub fn has_peers(state: &ServerState) -> bool {
    state
        .tokens()
        .tokens
        .iter()
        .any(|t| t.name.starts_with(PEER_PREFIX))
}

/// `pair.start`: open the listener and a fresh pairing window.
pub async fn start_pairing(state: &Arc<ServerState>) -> Result<PairingCode, RpcError> {
    let port = ensure_listening(state).await?;
    let fingerprint = identity(state)?.fingerprint.clone();
    let (code, secret) =
        pairing::make_code(&fingerprint).map_err(|e| RpcError::internal(e.to_string()))?;
    *state.pairing.lock().unwrap_or_else(|p| p.into_inner()) = Some(Pairing {
        secret,
        expires: Instant::now() + pairing::CODE_TTL,
        tries: 0,
    });
    // Close the listener again if the code goes unused.
    let weak = Arc::downgrade(state);
    tokio::spawn(async move {
        tokio::time::sleep(pairing::CODE_TTL + std::time::Duration::from_secs(1)).await;
        if let Some(state) = weak.upgrade() {
            close_if_unused(&state).await;
        }
    });
    Ok(PairingCode {
        code,
        fingerprint,
        host: host_name(&state.name),
        port,
        expires_in_s: u32::try_from(pairing::CODE_TTL.as_secs()).unwrap_or(u32::MAX),
    })
}

/// The name other machines on the LAN can use for this one.
fn host_name(name: &str) -> String {
    if name.contains('.') {
        name.to_owned()
    } else {
        format!("{name}.local")
    }
}

/// `pair.claim`, as the first message on the node listener. Returns the
/// peer's token name on success.
pub fn claim(
    state: &ServerState,
    params: &PairClaimParams,
) -> Result<(String, PairClaimResult), RpcError> {
    let mut slot = state.pairing.lock().unwrap_or_else(|p| p.into_inner());
    let Some(pairing) = slot.as_mut() else {
        return Err(RpcError::unauthorized());
    };
    if pairing.expires <= Instant::now() {
        *slot = None;
        return Err(RpcError::unauthorized());
    }
    let given = params.secret.to_ascii_uppercase();
    if !constant_time_eq(given.as_bytes(), pairing.secret.as_bytes()) {
        pairing.tries += 1;
        tracing::warn!(
            tries = pairing.tries,
            "a pairing attempt used the wrong code"
        );
        if pairing.tries >= pairing::MAX_TRIES {
            tracing::warn!("too many wrong pairing codes; the code is cancelled");
            *slot = None;
        }
        return Err(RpcError::unauthorized());
    }
    *slot = None;
    drop(slot);

    let token = generate_token().map_err(|e| RpcError::internal(e.to_string()))?;
    let wanted = format!("{PEER_PREFIX}{}", rig_core::sync::peer_folder(&params.name));
    let peer = state
        .add_peer(&wanted, &token, params.replaces.as_deref())
        .map_err(|e| RpcError::failed(e.to_string()))?;
    tracing::info!(peer, "paired with a new machine");
    Ok((
        peer,
        PairClaimResult {
            token,
            name: state.name.clone(),
        },
    ))
}
