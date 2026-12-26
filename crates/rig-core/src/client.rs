//! WebSocket client for talking to a `rigd`: connect, authenticate, call,
//! and receive pushed notifications.
//!
//! A reader task routes each response to the call waiting for it and every
//! notification to [`Client::take_notifications`], so calls can be made from
//! several tasks while output streams in.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use futures_util::{SinkExt, StreamExt};
use rig_proto::methods::{Auth, AuthParams, Method, NotificationMethod};
use rig_proto::rpc::{Id, Message, Notification, Request, Response, RpcError};
use tokio::sync::{mpsc, oneshot, watch};
use tokio_tungstenite::{client_async, connect_async};

use crate::tls::{self, Pin};
use crate::wire::{Duplex, PING_EVERY, Wire};

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("cannot connect to {url}")]
    Connect {
        url: String,
        source: Box<tokio_tungstenite::tungstenite::Error>,
    },
    #[error("cannot reach {addr}")]
    Network {
        addr: String,
        source: std::io::Error,
    },
    #[error("TLS setup failed: {0}")]
    Tls(String),
    #[error("rigd closed the connection")]
    Closed,
    #[error("unexpected message from rigd: {0}")]
    Protocol(String),
    #[error(transparent)]
    Rpc(#[from] RpcError),
}

impl ClientError {
    /// True when nothing is listening at the address (rigd is not running).
    pub fn is_connection_refused(&self) -> bool {
        use tokio_tungstenite::tungstenite::Error;
        match self {
            ClientError::Connect { source, .. } => matches!(
                source.as_ref(),
                Error::Io(e) if e.kind() == std::io::ErrorKind::ConnectionRefused
            ),
            ClientError::Network { source, .. } => {
                source.kind() == std::io::ErrorKind::ConnectionRefused
            }
            _ => false,
        }
    }
}

type Pending = Arc<Mutex<HashMap<Id, oneshot::Sender<Response>>>>;

/// An authenticated connection to a `rigd`.
pub struct Client {
    out: mpsc::UnboundedSender<Wire>,
    pending: Pending,
    notifications: Mutex<Option<mpsc::UnboundedReceiver<Notification>>>,
    frames: Mutex<Option<mpsc::Receiver<Vec<u8>>>>,
    next_id: AtomicI64,
    protocol_version: u32,
    /// Turns `true` when the reader sees the connection end.
    closed: watch::Receiver<bool>,
    /// Set to `true` to end the connection from this side.
    stop: watch::Sender<bool>,
}

/// Binary frames held for a slow reader; more are dropped (they are
/// screen images, and the next one replaces them).
const FRAME_BACKLOG: usize = 8;

/// The local `rigd`'s URL for a configured port.
pub fn local_url(port: u16) -> String {
    format!("ws://127.0.0.1:{port}{}", rig_proto::RPC_PATH)
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// A node's address: `wss://<host>:<port>/rpc`.
pub fn node_url(host: &str, port: u16) -> String {
    let host = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]") // An IPv6 address.
    } else {
        host.to_owned()
    };
    format!("wss://{host}:{port}{}", rig_proto::RPC_PATH)
}

impl Client {
    /// Connects to `url` and authenticates with `token`.
    pub async fn connect(url: &str, token: &str) -> Result<Self, ClientError> {
        let (socket, _) = connect_async(url)
            .await
            .map_err(|source| ClientError::Connect {
                url: url.to_owned(),
                source: Box::new(source),
            })?;
        let mut client = Self::over(Duplex::dialled(socket), false);
        client.authenticate(token).await?;
        Ok(client)
    }

    /// Connects to a node's TLS listener, accepting only the certificate
    /// `pin` allows, without authenticating yet: follow with
    /// [`Client::authenticate`], or a `pair.claim` call when pairing.
    pub async fn connect_node(host: &str, port: u16, pin: Arc<Pin>) -> Result<Self, ClientError> {
        Ok(Self::over(dial_node(host, port, pin).await?, false))
    }

    /// Sends `auth` with `token`; must be the first call.
    pub async fn authenticate(&mut self, token: &str) -> Result<(), ClientError> {
        let auth = self
            .call::<Auth>(AuthParams {
                token: token.to_owned(),
            })
            .await?;
        self.protocol_version = auth.protocol_version;
        Ok(())
    }

    /// Makes calls over a socket that is already open and, where that is
    /// needed, authenticated. With `ping` it also pings, to keep the
    /// connection open through NATs and proxies.
    pub fn over(socket: Duplex, ping: bool) -> Self {
        let Duplex {
            mut sink,
            mut stream,
        } = socket;
        let (stop, stopped) = watch::channel(false);

        let (out, mut outbox) = mpsc::unbounded_channel::<Wire>();
        let mut writer_stopped = stopped.clone();
        tokio::spawn(async move {
            let mut pings = tokio::time::interval(PING_EVERY);
            loop {
                let message = tokio::select! {
                    message = outbox.recv() => match message {
                        Some(message) => message,
                        None => break,
                    },
                    _ = pings.tick(), if ping => Wire::Ping,
                    Ok(_) = writer_stopped.wait_for(|s| *s) => Wire::Close(None),
                };
                let closing = matches!(message, Wire::Close(_));
                if sink.send(message).await.is_err() || closing {
                    break;
                }
            }
        });

        let pending: Pending = Arc::default();
        let (notify_tx, notify_rx) = mpsc::unbounded_channel();
        let reader_pending = Arc::clone(&pending);
        let (closed_tx, closed) = watch::channel(false);
        let (frame_tx, frame_rx) = mpsc::channel(FRAME_BACKLOG);
        let mut reader_stopped = stopped;
        tokio::spawn(async move {
            loop {
                let message = tokio::select! {
                    message = stream.next() => message,
                    // An error means every `Client` handle is gone; the
                    // connection then lasts as long as the other side likes.
                    Ok(_) = reader_stopped.wait_for(|s| *s) => None,
                };
                let text = match message {
                    Some(Wire::Text(text)) => text,
                    Some(Wire::Binary(bytes)) => {
                        let _ = frame_tx.try_send(bytes);
                        continue;
                    }
                    Some(Wire::Ping | Wire::Pong) => continue,
                    Some(Wire::Close(_)) | None => break,
                };
                match serde_json::from_str::<Message>(&text) {
                    Ok(Message::Response(response)) => route(&reader_pending, response),
                    Ok(Message::Notification(note)) => {
                        let _ = notify_tx.send(note);
                    }
                    Ok(Message::Request(r)) => {
                        tracing::debug!(method = r.method, "ignoring request from rigd");
                    }
                    Err(e) => tracing::warn!("unreadable message from rigd: {e}"),
                }
            }
            let _ = closed_tx.send(true);
            // Dropping the senders wakes every waiting call with `Closed`.
            lock(&reader_pending).clear();
        });

        Self {
            out,
            pending,
            notifications: Mutex::new(Some(notify_rx)),
            frames: Mutex::new(Some(frame_rx)),
            next_id: AtomicI64::new(1),
            protocol_version: 0,
            closed,
            stop,
        }
    }

    /// Sends a binary frame (header and payload, see `rig_proto::frame`).
    /// Frames and calls go out in the order they are made.
    pub fn send_frame(&self, frame: Vec<u8>) -> Result<(), ClientError> {
        self.out
            .send(Wire::Binary(frame))
            .map_err(|_| ClientError::Closed)
    }

    /// True once the connection has dropped.
    pub fn is_closed(&self) -> bool {
        *self.closed.borrow()
    }

    /// Waits until the connection drops.
    pub async fn closed(&self) {
        let mut closed = self.closed.clone();
        let _ = closed.wait_for(|c| *c).await;
    }

    /// The server's protocol version, from the `auth` reply.
    pub fn protocol_version(&self) -> u32 {
        self.protocol_version
    }

    /// The stream of notifications `rigd` pushes. Returns `None` after the
    /// first call: there is one receiver per connection.
    pub fn take_notifications(&self) -> Option<mpsc::UnboundedReceiver<Notification>> {
        lock(&self.notifications).take()
    }

    /// The binary frames `rigd` sends (header and payload, see
    /// `rig_proto::frame`). Returns `None` after the first call. Frames
    /// arriving while this receiver is full are dropped.
    pub fn take_frames(&self) -> Option<mpsc::Receiver<Vec<u8>>> {
        lock(&self.frames).take()
    }

    /// Calls method `M` and waits for its result.
    pub async fn call<M: Method>(&self, params: M::Params) -> Result<M::Result, ClientError> {
        let response = self.request(M::NAME, params).await?;
        Ok(response.into_result::<M::Result>()?)
    }

    /// Calls `method` with params and a result this side does not look at.
    pub async fn call_raw(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, ClientError> {
        Ok(self.request(method, params).await?.into_result()?)
    }

    /// Sends a notification. Notifications and calls arrive in the order
    /// they are made.
    pub fn notify<N: NotificationMethod>(&self, params: N::Params) -> Result<(), ClientError> {
        let text = serde_json::to_string(&Notification::new(N::NAME, params))
            .map_err(|e| ClientError::Protocol(e.to_string()))?;
        self.out
            .send(Wire::Text(text))
            .map_err(|_| ClientError::Closed)
    }

    async fn request(
        &self,
        method: &str,
        params: impl serde::Serialize,
    ) -> Result<Response, ClientError> {
        let id = Id::Number(self.next_id.fetch_add(1, Ordering::Relaxed));
        let request = Request::new(id.clone(), method, params);
        let text =
            serde_json::to_string(&request).map_err(|e| ClientError::Protocol(e.to_string()))?;

        let (tx, rx) = oneshot::channel();
        lock(&self.pending).insert(id.clone(), tx);
        // Checked after registering: the reader marks the connection closed
        // before it drops the calls that wait.
        if self.is_closed() || self.out.send(Wire::Text(text)).is_err() {
            lock(&self.pending).remove(&id);
            return Err(ClientError::Closed);
        }
        rx.await.map_err(|_| ClientError::Closed)
    }

    /// Ends the connection now, whatever still waits for a reply.
    pub fn shut_down(&self) {
        let _ = self.stop.send(true);
    }

    /// Ends the connection from elsewhere, without holding the client.
    pub fn stopper(&self) -> Stopper {
        Stopper {
            stop: self.stop.clone(),
            closed: self.closed.clone(),
        }
    }

    /// Closes the connection politely.
    pub async fn close(self) {
        let _ = self.out.send(Wire::Close(None));
        // Give the writer a moment to send the close frame.
        tokio::task::yield_now().await;
    }
}

/// See [`Client::stopper`].
pub struct Stopper {
    stop: watch::Sender<bool>,
    closed: watch::Receiver<bool>,
}

impl Stopper {
    pub fn stop(&self) {
        let _ = self.stop.send(true);
    }

    /// Waits until the connection drops.
    pub async fn closed(&self) {
        let mut closed = self.closed.clone();
        let _ = closed.wait_for(|c| *c).await;
    }
}

/// Opens a WebSocket to a node's TLS listener, accepting only the
/// certificate `pin` allows. Nothing is sent on it yet.
pub async fn dial_node(host: &str, port: u16, pin: Arc<Pin>) -> Result<Duplex, ClientError> {
    let addr = format!("{host}:{port}");
    let tcp = tokio::net::TcpStream::connect((host, port))
        .await
        .map_err(|source| ClientError::Network {
            addr: addr.clone(),
            source,
        })?;
    let _ = tcp.set_nodelay(true);
    let config = tls::client_config(pin).map_err(|e| ClientError::Tls(e.to_string()))?;
    let stream = tokio_rustls::TlsConnector::from(config)
        .connect(tls::server_name(), tcp)
        .await
        .map_err(|source| ClientError::Network {
            addr: addr.clone(),
            source,
        })?;
    let url = node_url(host, port);
    let (socket, _) =
        client_async(url.as_str(), stream)
            .await
            .map_err(|source| ClientError::Connect {
                url,
                source: Box::new(source),
            })?;
    Ok(Duplex::dialled(socket))
}

/// One call on a socket nothing else uses yet: for the steps before it is
/// handed to a [`Client`], or to the code that answers calls.
pub async fn call_on<M: Method>(
    socket: &mut Duplex,
    params: M::Params,
) -> Result<M::Result, ClientError> {
    let request = Request::new(0, M::NAME, params);
    let text = serde_json::to_string(&request).map_err(|e| ClientError::Protocol(e.to_string()))?;
    socket
        .send_text(text)
        .await
        .map_err(|_| ClientError::Closed)?;
    let Some(Wire::Text(reply)) = socket.next_message().await else {
        return Err(ClientError::Closed);
    };
    let response: Response =
        serde_json::from_str(&reply).map_err(|e| ClientError::Protocol(e.to_string()))?;
    Ok(response.into_result::<M::Result>()?)
}

/// Hands a response to the call waiting for it. A response without an id
/// (the server could not read the request) fails every waiting call.
fn route(pending: &Pending, response: Response) {
    let mut pending = lock(pending);
    match &response.id {
        Some(id) => {
            if let Some(tx) = pending.remove(id) {
                let _ = tx.send(response);
            }
        }
        None => {
            for (_, tx) in pending.drain() {
                let _ = tx.send(response.clone());
            }
        }
    }
}
