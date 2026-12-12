//! The `rigd` server: one WebSocket endpoint at `/rpc` speaking JSON-RPC 2.0.
//!
//! Every connection must authenticate first: its first message is an `auth`
//! request with a token `rigd` accepts. Anything else gets an `unauthorized`
//! error and the socket is closed. See docs/PRD.md » Protocol and API.

use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::State;
use axum::extract::ws::{CloseFrame, Message as WsMessage, Utf8Bytes, WebSocket, WebSocketUpgrade};
use axum::response::Response as HttpResponse;
use axum::routing::get;
use rig_core::auth::TokenStore;
use rig_proto::methods::{Auth, AuthParams, AuthResult, Method, NodeInfo, NodeInfoMethod};
use rig_proto::rpc::{Message, Request, Response, RpcError};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::net::TcpListener;

/// How long a new connection has to send `auth`.
pub const AUTH_TIMEOUT: Duration = Duration::from_secs(10);

/// WebSocket close code for a policy violation (RFC 6455 §7.4.1).
const CLOSE_POLICY: u16 = 1008;

/// What every connection handler shares.
pub struct ServerState {
    tokens: TokenStore,
    started: Instant,
    name: String,
}

impl ServerState {
    pub fn new(tokens: TokenStore) -> Self {
        Self {
            tokens,
            started: Instant::now(),
            name: gethostname::gethostname().to_string_lossy().into_owned(),
        }
    }

    fn node_info(&self) -> NodeInfo {
        NodeInfo {
            name: self.name.clone(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            protocol_version: rig_proto::PROTOCOL_VERSION,
            os: std::env::consts::OS.to_owned(),
            arch: std::env::consts::ARCH.to_owned(),
            uptime_ms: u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX),
        }
    }
}

/// The HTTP routes `rigd` serves.
pub fn router(state: Arc<ServerState>) -> Router {
    Router::new()
        .route(rig_proto::RPC_PATH, get(rpc_upgrade))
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
    ws.on_upgrade(move |socket| handle_socket(socket, state))
}

async fn handle_socket(mut socket: WebSocket, state: Arc<ServerState>) {
    match tokio::time::timeout(AUTH_TIMEOUT, authenticate(&mut socket, &state)).await {
        Ok(Some(name)) => tracing::debug!(client = name, "client authenticated"),
        Ok(None) => return,
        Err(_) => {
            tracing::debug!("client did not authenticate in time");
            refuse(&mut socket, None).await;
            return;
        }
    }

    while let Some(Ok(message)) = socket.recv().await {
        let text = match message {
            WsMessage::Text(text) => text,
            WsMessage::Close(_) => break,
            WsMessage::Binary(_) => {
                tracing::debug!("ignoring binary frame: no stream is open");
                continue;
            }
            // axum answers pings itself.
            WsMessage::Ping(_) | WsMessage::Pong(_) => continue,
        };
        let reply = match serde_json::from_str::<Message>(&text) {
            Ok(Message::Request(request)) => Some(dispatch(&state, request)),
            Ok(Message::Notification(_)) => None,
            Ok(Message::Response(_)) => None,
            Err(e) => Some(Response::err(None, RpcError::parse(e.to_string()))),
        };
        if let Some(reply) = reply
            && send(&mut socket, &reply).await.is_err()
        {
            break;
        }
    }
}

/// Reads the first message; returns the token's name if it is a valid `auth`.
async fn authenticate<'a>(socket: &mut WebSocket, state: &'a ServerState) -> Option<&'a str> {
    let request = match socket.recv().await {
        Some(Ok(WsMessage::Text(text))) => serde_json::from_str::<Request>(&text).ok(),
        _ => None,
    };
    let Some(request) = request else {
        refuse(socket, None).await;
        return None;
    };
    let name = (request.method == Auth::NAME)
        .then(|| parse_params::<AuthParams>(&request).ok())
        .flatten()
        .and_then(|params| state.tokens.verify(&params.token));
    let Some(name) = name else {
        tracing::warn!("refused a connection with a missing or wrong token");
        refuse(socket, Some(request)).await;
        return None;
    };
    let result = AuthResult {
        protocol_version: rig_proto::PROTOCOL_VERSION,
    };
    send(socket, &Response::ok(request.id, result)).await.ok()?;
    Some(name)
}

/// Sends `unauthorized` (to the request, if there was one) and closes.
async fn refuse(socket: &mut WebSocket, request: Option<Request>) {
    let reply = Response::err(request.map(|r| r.id), RpcError::unauthorized());
    let _ = send(socket, &reply).await;
    let _ = socket
        .send(WsMessage::Close(Some(CloseFrame {
            code: CLOSE_POLICY,
            reason: Utf8Bytes::from_static("unauthorized"),
        })))
        .await;
}

fn dispatch(state: &ServerState, request: Request) -> Response {
    tracing::debug!(method = request.method, "call");
    match request.method.as_str() {
        NodeInfoMethod::NAME => Response::ok(request.id, state.node_info()),
        Auth::NAME => Response::err(
            Some(request.id),
            RpcError::invalid_request("already authenticated"),
        ),
        other => Response::err(Some(request.id), RpcError::method_not_found(other)),
    }
}

fn parse_params<P: DeserializeOwned>(request: &Request) -> Result<P, RpcError> {
    serde_json::from_value(request.params.clone())
        .map_err(|e| RpcError::invalid_params(e.to_string()))
}

async fn send(socket: &mut WebSocket, message: &impl Serialize) -> Result<(), axum::Error> {
    let text = serde_json::to_string(message).expect("protocol types always serialize");
    socket.send(WsMessage::Text(text.into())).await
}
