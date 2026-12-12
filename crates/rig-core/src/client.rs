//! WebSocket client for talking to a `rigd`: connect, authenticate, call.
//!
//! Calls are made one at a time; notifications that arrive while waiting for
//! a response are skipped. Streaming clients arrive with jobs in later
//! milestones.

use futures_util::{SinkExt, StreamExt};
use rig_proto::methods::{Auth, AuthParams, Method};
use rig_proto::rpc::{Id, Message, Request, RpcError};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("cannot connect to {url}")]
    Connect {
        url: String,
        source: Box<tokio_tungstenite::tungstenite::Error>,
    },
    #[error("connection error: {0}")]
    Socket(#[from] Box<tokio_tungstenite::tungstenite::Error>),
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

/// An authenticated connection to a `rigd`.
pub struct Client {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    next_id: i64,
    protocol_version: u32,
}

/// The local `rigd`'s URL for a configured port.
pub fn local_url(port: u16) -> String {
    format!("ws://127.0.0.1:{port}{}", rig_proto::RPC_PATH)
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
        let mut client = Self {
            socket,
            next_id: 1,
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

    /// Calls method `M` and waits for its result.
    pub async fn call<M: Method>(&mut self, params: M::Params) -> Result<M::Result, ClientError> {
        let id = Id::Number(self.next_id);
        self.next_id += 1;
        let request = Request::new(id.clone(), M::NAME, params);
        let text =
            serde_json::to_string(&request).map_err(|e| ClientError::Protocol(e.to_string()))?;
        self.socket
            .send(WsMessage::text(text))
            .await
            .map_err(Box::new)?;

        loop {
            let message = match self.socket.next().await {
                Some(message) => message.map_err(Box::new)?,
                None => return Err(ClientError::Closed),
            };
            let text = match message {
                WsMessage::Text(text) => text,
                WsMessage::Close(_) => return Err(ClientError::Closed),
                // Binary frames and pings are not answers to calls.
                _ => continue,
            };
            match serde_json::from_str::<Message>(&text) {
                Ok(Message::Response(response)) if response.id.as_ref() == Some(&id) => {
                    return Ok(response.into_result::<M::Result>()?);
                }
                Ok(Message::Response(response)) if response.id.is_none() => {
                    return Err(response.into_result::<()>().err().map_or_else(
                        || ClientError::Protocol("response without id".into()),
                        ClientError::Rpc,
                    ));
                }
                Ok(Message::Notification(_)) => continue,
                Ok(other) => return Err(ClientError::Protocol(format!("{other:?}"))),
                Err(e) => return Err(ClientError::Protocol(e.to_string())),
            }
        }
    }

    /// Closes the connection politely.
    pub async fn close(mut self) {
        let _ = self.socket.close(None).await;
    }
}
