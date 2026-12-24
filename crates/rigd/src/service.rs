//! What differs when `rigd` runs as the login service
//! (docs/decisions/021-start-at-login.md).

use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use tokio::net::{TcpListener, TcpStream};

/// How often a waiting service looks whether the port is free.
pub const POLL: Duration = Duration::from_secs(5);

/// Listens on `addr`, waiting while something else does.
///
/// The user may run rigd by hand, and the desktop app starts one when none
/// answers yet at login. Failing would make the system start the service
/// again and again; waiting lets the other rigd work and takes over when it
/// stops.
pub async fn listen_when_free(addr: SocketAddr, poll: Duration) -> io::Result<TcpListener> {
    let mut told = false;
    loop {
        // macOS lets a program bind 127.0.0.1 while another has 0.0.0.0, so
        // a bind that works does not prove the port is free: ask it first.
        if !answers(addr.port()).await {
            match TcpListener::bind(addr).await {
                Err(e) if e.kind() == io::ErrorKind::AddrInUse => {}
                other => return other,
            }
        }
        if !told {
            told = true;
            tracing::info!(
                port = addr.port(),
                "another program, probably a rigd started by hand or by the desktop app, \
                 has the port; waiting until it stops"
            );
        }
        tokio::time::sleep(poll).await;
    }
}

async fn answers(port: u16) -> bool {
    let local = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    // Port 0 asks for any free port.
    port != 0
        && tokio::time::timeout(Duration::from_millis(500), TcpStream::connect(local))
            .await
            .is_ok_and(|connected| connected.is_ok())
}

/// Resolves on SIGTERM, which launchd and systemd send to stop a service, so
/// rigd stops its agents first. It listens from the call on, not from the
/// first poll: a signal in between is not lost.
#[cfg(unix)]
pub fn terminated() -> impl Future<Output = ()> {
    let signal = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate());
    async move {
        match signal {
            Ok(mut signal) => {
                if signal.recv().await.is_some() {
                    return;
                }
            }
            Err(e) => tracing::error!("cannot listen for SIGTERM: {e}"),
        }
        std::future::pending().await
    }
}

/// Windows has no SIGTERM: never resolves.
#[cfg(not(unix))]
pub async fn terminated() {
    std::future::pending().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_service_waits_for_the_port_and_then_takes_it() {
        let other = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = other.local_addr().unwrap();
        let waiting = tokio::spawn(listen_when_free(addr, Duration::from_millis(20)));
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!waiting.is_finished());
        drop(other);
        let listener = tokio::time::timeout(Duration::from_secs(10), waiting)
            .await
            .expect("the port is free")
            .unwrap()
            .unwrap();
        assert_eq!(listener.local_addr().unwrap(), addr);
    }

    #[tokio::test]
    async fn other_errors_are_reported_at_once() {
        // Not an address of this machine (TEST-NET-1, RFC 5737).
        let addr: SocketAddr = "192.0.2.1:0".parse().unwrap();
        assert!(listen_when_free(addr, POLL).await.is_err());
    }
}
