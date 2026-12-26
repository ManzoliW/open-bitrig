//! One WebSocket, whichever library and side it came from.
//!
//! On a reverse link the side that accepted the socket makes the calls, and
//! the side that dialled answers them (docs/decisions/025). So the code that
//! calls ([`crate::client::Client`]) and the code that answers (`rigd`)
//! both work on a [`Duplex`], made from an axum or a tungstenite socket.

use std::pin::Pin;
use std::time::Duration;

use futures_util::{Sink, SinkExt, Stream, StreamExt};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;

/// How often an end that must notice a dead connection sends a ping.
pub const PING_EVERY: Duration = Duration::from_secs(20);
/// Silence after which such a connection counts as dead.
pub const IDLE_LIMIT: Duration = Duration::from_secs(70);

/// A WebSocket message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wire {
    Text(String),
    Binary(Vec<u8>),
    Ping,
    Pong,
    /// Code and reason, when given.
    Close(Option<(u16, String)>),
}

/// The socket is gone; there is nothing more to say about it.
///
/// Any library's error turns into it, which is why it is not an error type
/// itself. (`sink_map_err` would not do: it panics on a second error.)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gone;

impl<E: std::error::Error> From<E> for Gone {
    fn from(_: E) -> Self {
        Self
    }
}

pub type WireSink = Pin<Box<dyn Sink<Wire, Error = Gone> + Send>>;
pub type WireStream = Pin<Box<dyn Stream<Item = Wire> + Send>>;

/// Both directions of one WebSocket. The stream ends when the socket does.
pub struct Duplex {
    pub sink: WireSink,
    pub stream: WireStream,
}

impl Duplex {
    /// The dialling side's socket.
    pub fn dialled<S>(socket: WebSocketStream<S>) -> Self
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let (sink, stream) = socket.split();
        let sink = sink.with(|wire: Wire| std::future::ready(Ok::<_, Gone>(to_ws(wire))));
        let stream = stream
            .take_while(|message| std::future::ready(message.is_ok()))
            .filter_map(|message| std::future::ready(message.ok().and_then(from_ws)));
        Self {
            sink: Box::pin(sink),
            stream: Box::pin(stream),
        }
    }

    /// The same socket, ending when the other side has been silent for
    /// [`IDLE_LIMIT`]. One of the two sides must ping.
    #[must_use]
    pub fn ending_when_idle(self) -> Self {
        let stream = futures_util::stream::unfold(self.stream, |mut stream| async move {
            let message = tokio::time::timeout(IDLE_LIMIT, stream.next())
                .await
                .ok()??;
            Some((message, stream))
        });
        Self {
            sink: self.sink,
            stream: Box::pin(stream),
        }
    }

    pub async fn send_text(&mut self, text: String) -> Result<(), Gone> {
        self.sink.send(Wire::Text(text)).await
    }

    /// The next text or binary message; `None` once the socket closes.
    pub async fn next_message(&mut self) -> Option<Wire> {
        loop {
            match self.stream.next().await? {
                Wire::Ping | Wire::Pong => {}
                Wire::Close(_) => return None,
                message => return Some(message),
            }
        }
    }
}

fn to_ws(wire: Wire) -> WsMessage {
    match wire {
        Wire::Text(text) => WsMessage::text(text),
        Wire::Binary(bytes) => WsMessage::binary(bytes),
        Wire::Ping => WsMessage::Ping(Vec::new().into()),
        Wire::Pong => WsMessage::Pong(Vec::new().into()),
        Wire::Close(frame) => WsMessage::Close(frame.map(|(code, reason)| CloseFrame {
            code: code.into(),
            reason: reason.into(),
        })),
    }
}

fn from_ws(message: WsMessage) -> Option<Wire> {
    Some(match message {
        WsMessage::Text(text) => Wire::Text(text.to_string()),
        WsMessage::Binary(bytes) => Wire::Binary(bytes.to_vec()),
        // The library answers pings itself.
        WsMessage::Ping(_) => Wire::Ping,
        WsMessage::Pong(_) => Wire::Pong,
        WsMessage::Close(frame) => {
            Wire::Close(frame.map(|f| (f.code.into(), f.reason.to_string())))
        }
        WsMessage::Frame(_) => return None,
    })
}

#[cfg(test)]
mod tests {
    use tokio_tungstenite::tungstenite::protocol::Role;

    use super::*;

    #[tokio::test]
    async fn sending_on_a_dead_socket_fails_every_time() {
        let (near, far) = tokio::io::duplex(64);
        let socket = WebSocketStream::from_raw_socket(near, Role::Client, None).await;
        let mut socket = Duplex::dialled(socket);
        drop(far);
        for _ in 0..3 {
            assert_eq!(socket.send_text("hello".into()).await, Err(Gone));
        }
    }
}
