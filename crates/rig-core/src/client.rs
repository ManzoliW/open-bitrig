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
use rig_proto::methods::{Auth, AuthParams, Method};
use rig_proto::rpc::{Id, Message, Notification, Request, Response, RpcError};
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message as WsMessage;

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("cannot connect to {url}")]
    Connect {
        url: String,
        source: Box<tokio_tungstenite::tungstenite::Error>,
    },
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
            _ => false,
        }
    }
}

type Pending = Arc<Mutex<HashMap<Id, oneshot::Sender<Response>>>>;

/// An authenticated connection to a `rigd`.
pub struct Client {
    out: mpsc::UnboundedSender<WsMessage>,
    pending: Pending,
    notifications: Mutex<Option<mpsc::UnboundedReceiver<Notification>>>,
    next_id: AtomicI64,
    protocol_version: u32,
}

/// The local `rigd`'s URL for a configured port.
pub fn local_url(port: u16) -> String {
    format!("ws://127.0.0.1:{port}{}", rig_proto::RPC_PATH)
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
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
        let (mut sink, mut stream) = socket.split();

        let (out, mut outbox) = mpsc::unbounded_channel::<WsMessage>();
        tokio::spawn(async move {
            while let Some(message) = outbox.recv().await {
                let closing = matches!(message, WsMessage::Close(_));
                if sink.send(message).await.is_err() || closing {
                    break;
                }
            }
        });

        let pending: Pending = Arc::default();
        let (notify_tx, notify_rx) = mpsc::unbounded_channel();
        let reader_pending = Arc::clone(&pending);
        tokio::spawn(async move {
            while let Some(Ok(message)) = stream.next().await {
                let text = match message {
                    WsMessage::Text(text) => text,
                    WsMessage::Close(_) => break,
                    _ => continue,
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
            // Dropping the senders wakes every waiting call with `Closed`.
            lock(&reader_pending).clear();
        });

        let mut client = Self {
            out,
            pending,
            notifications: Mutex::new(Some(notify_rx)),
            next_id: AtomicI64::new(1),
            protocol_version: 0,
        };
        let auth = client
            .call::<Auth>(AuthParams {
                token: token.to_owned(),
            })
            .await?;
        client.protocol_version = auth.protocol_version;
        Ok(client)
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

    /// Calls method `M` and waits for its result.
    pub async fn call<M: Method>(&self, params: M::Params) -> Result<M::Result, ClientError> {
        let id = Id::Number(self.next_id.fetch_add(1, Ordering::Relaxed));
        let request = Request::new(id.clone(), M::NAME, params);
        let text =
            serde_json::to_string(&request).map_err(|e| ClientError::Protocol(e.to_string()))?;

        let (tx, rx) = oneshot::channel();
        lock(&self.pending).insert(id.clone(), tx);
        if self.out.send(WsMessage::text(text)).is_err() {
            lock(&self.pending).remove(&id);
            return Err(ClientError::Closed);
        }
        let response = rx.await.map_err(|_| ClientError::Closed)?;
        Ok(response.into_result::<M::Result>()?)
    }

    /// Closes the connection politely.
    pub async fn close(self) {
        let _ = self.out.send(WsMessage::Close(None));
        // Give the writer a moment to send the close frame.
        tokio::task::yield_now().await;
    }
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
