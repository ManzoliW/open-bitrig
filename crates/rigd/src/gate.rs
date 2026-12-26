//! What a connection from another machine may use before it has said who it
//! is: little memory, little time, and few places per address, so that one
//! address can neither fill the hub's memory nor keep others out.
//!
//! A [`Gated`] socket gives up when more than [`MAX_KNOCK`] bytes arrive
//! while its [`Gate`] is closed. The WebSocket library has one size limit
//! per connection, set before anyone authenticates, so the small one has to
//! be kept underneath it.

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::extract::connect_info::Connected;
use axum::serve::{IncomingStream, Listener};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::Sleep;

use crate::throttle;

/// Bytes a connection may send before it has authenticated.
pub(crate) const MAX_KNOCK: usize = 64 * 1024;
/// Connections one address may have that have not authenticated. All of
/// them together have `KNOCKING` places, so it takes many addresses to keep
/// others waiting.
pub(crate) const PER_ADDRESS: usize = 16;
/// How long a connection may stay without authenticating. The WebSocket's
/// own limit is shorter; this one also covers never opening one.
const PATIENCE: Duration = Duration::from_secs(20);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// How many connections stand at the gate, by address.
#[derive(Default)]
pub(crate) struct Doors(Mutex<HashMap<IpAddr, usize>>);

/// One of an address's places, given back when dropped.
pub(crate) struct Knock {
    doors: Arc<Doors>,
    address: IpAddr,
}

impl Doors {
    /// A place for a connection from `ip`, unless it has too many.
    pub(crate) fn knock(self: &Arc<Self>, ip: IpAddr) -> Option<Knock> {
        let address = throttle::key(ip);
        let mut places = lock(&self.0);
        let taken = places.entry(address).or_default();
        if *taken >= PER_ADDRESS {
            tracing::warn!(%ip, "refused a connection: too many from there without a token");
            return None;
        }
        *taken += 1;
        Some(Knock {
            doors: Arc::clone(self),
            address,
        })
    }
}

impl Drop for Knock {
    fn drop(&mut self) {
        let mut places = lock(&self.doors.0);
        if let Some(taken) = places.get_mut(&self.address) {
            *taken -= 1;
            if *taken == 0 {
                places.remove(&self.address);
            }
        }
    }
}

const OPEN: usize = usize::MAX;

struct State {
    /// Bytes that may still come in, or [`OPEN`].
    left: AtomicUsize,
    knock: Mutex<Option<Knock>>,
}

/// Opens once the connection has authenticated.
#[derive(Clone)]
pub(crate) struct Gate(Arc<State>);

impl Gate {
    fn new(left: usize, knock: Option<Knock>) -> Self {
        Self(Arc::new(State {
            left: AtomicUsize::new(left),
            knock: Mutex::new(knock),
        }))
    }

    /// Closed from the start.
    pub(crate) fn closed(knock: Knock) -> Self {
        Self::new(MAX_KNOCK, Some(knock))
    }

    /// Closes it from here on: for plain HTTP, once a request asks for a
    /// WebSocket.
    pub(crate) fn close(&self, knock: Knock) {
        *lock(&self.0.knock) = Some(knock);
        self.0.left.store(MAX_KNOCK, Ordering::Relaxed);
    }

    pub(crate) fn open(&self) {
        self.0.left.store(OPEN, Ordering::Relaxed);
        lock(&self.0.knock).take();
    }

    fn is_open(&self) -> bool {
        self.0.left.load(Ordering::Relaxed) == OPEN
    }

    /// Counts what came in; `false` when it was too much.
    fn take(&self, bytes: usize) -> bool {
        let left = &self.0.left;
        let now = left.load(Ordering::Relaxed);
        if now == OPEN {
            return true;
        }
        let Some(rest) = now.checked_sub(bytes) else {
            return false;
        };
        // Only this socket counts down; if the exchange fails, the gate was
        // opened just now.
        let _ = left.compare_exchange(now, rest, Ordering::Relaxed, Ordering::Relaxed);
        true
    }
}

/// A socket behind its [`Gate`].
pub(crate) struct Gated<T> {
    io: T,
    gate: Gate,
    /// Runs while the gate is closed from the start.
    patience: Option<Pin<Box<Sleep>>>,
}

impl<T> Gated<T> {
    pub(crate) fn closed(io: T, knock: Knock) -> Self {
        Self {
            io,
            gate: Gate::closed(knock),
            patience: Some(Box::pin(tokio::time::sleep(PATIENCE))),
        }
    }

    pub(crate) fn open(io: T) -> Self {
        Self {
            io,
            gate: Gate::new(OPEN, None),
            patience: None,
        }
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for Gated<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = &mut *self;
        if this.gate.is_open() {
            this.patience = None;
            return Pin::new(&mut this.io).poll_read(cx, buf);
        }
        if let Some(patience) = &mut this.patience
            && patience.as_mut().poll(cx).is_ready()
        {
            return Poll::Ready(Err(io::ErrorKind::TimedOut.into()));
        }
        let before = buf.filled().len();
        let read = std::task::ready!(Pin::new(&mut this.io).poll_read(cx, buf));
        if this.gate.take(buf.filled().len() - before) {
            Poll::Ready(read)
        } else {
            buf.set_filled(before);
            let why = "too much was sent before authenticating";
            Poll::Ready(Err(io::Error::new(io::ErrorKind::InvalidData, why)))
        }
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for Gated<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.io).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.io).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.io.is_write_vectored()
    }
}

/// Where a connection came from, and the gate it stands at.
#[derive(Clone)]
pub(crate) struct Visitor {
    pub(crate) addr: SocketAddr,
    pub(crate) gate: Gate,
}

impl Visitor {
    pub(crate) fn of<T>(io: &Gated<T>, addr: SocketAddr) -> Self {
        Self {
            addr,
            gate: io.gate.clone(),
        }
    }
}

/// Plain HTTP connections, whose gates are open until closed.
pub(crate) struct HttpListener(pub(crate) TcpListener);

impl Listener for HttpListener {
    type Io = Gated<TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        let (io, addr) = Listener::accept(&mut self.0).await;
        (Gated::open(io), addr)
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.0.local_addr()
    }
}

impl Connected<IncomingStream<'_, HttpListener>> for Visitor {
    fn connect_info(stream: IncomingStream<'_, HttpListener>) -> Self {
        Self::of(stream.io(), *stream.remote_addr())
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;

    #[test]
    fn an_address_has_few_places_and_leaves_the_others_theirs() {
        let doors = Arc::new(Doors::default());
        let bad: IpAddr = "2001:db8::1".parse().unwrap();
        let mut held: Vec<Knock> = (0..PER_ADDRESS)
            .map(|_| doors.knock(bad).unwrap())
            .collect();
        assert!(doors.knock("2001:db8::2".parse().unwrap()).is_none());
        assert!(doors.knock("192.0.2.1".parse().unwrap()).is_some());
        // One that authenticates gives its place back.
        Gate::closed(held.pop().unwrap()).open();
        held.push(doors.knock(bad).unwrap());
        assert!(doors.knock(bad).is_none());
        held.clear();
        assert!(lock(&doors.0).is_empty());
    }

    fn at_the_gate() -> (Gated<tokio::io::DuplexStream>, tokio::io::DuplexStream) {
        let knock = Arc::new(Doors::default()).knock([192, 0, 2, 1].into());
        let (near, far) = tokio::io::duplex(4 * MAX_KNOCK);
        (Gated::closed(near, knock.unwrap()), far)
    }

    #[tokio::test]
    async fn little_comes_in_until_the_gate_opens() {
        let (mut near, mut far) = at_the_gate();
        far.write_all(&vec![1; MAX_KNOCK]).await.unwrap();
        let mut got = vec![0; MAX_KNOCK];
        near.read_exact(&mut got).await.unwrap();
        far.write_all(&[1]).await.unwrap();
        assert!(near.read_u8().await.is_err());

        let (mut near, mut far) = at_the_gate();
        near.gate.open();
        let mut got = vec![0; 3 * MAX_KNOCK];
        far.write_all(&got).await.unwrap();
        near.read_exact(&mut got).await.unwrap();
    }

    #[tokio::test]
    async fn waiting_at_the_gate_ends() {
        let (mut near, _far) = at_the_gate();
        near.patience = Some(Box::pin(tokio::time::sleep(Duration::from_millis(20))));
        let error = near.read_u8().await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }
}
