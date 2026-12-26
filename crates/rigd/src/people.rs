//! The hub's listener for people: `[hub] listen`, plain HTTP behind a
//! reverse proxy that ends TLS at `[hub] public_url`. It serves the UI and
//! `/rpc`, to requests addressed to `public_url` only, and accepts member
//! tokens and invites, never the local token.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use axum::Router;
use axum::extract::connect_info::ConnectInfo;
use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use rig_core::config::HubConfig;
use tokio::net::TcpListener;

use crate::gate::{HttpListener, Visitor};
use crate::{Origin, ServerState, ui};

/// Longest message a member sends: a prompt, not a file.
const MAX_MESSAGE: usize = 1 << 20;

/// Where people open the hub: scheme, host and port, and nothing else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicUrl {
    https: bool,
    /// Lower case; an IPv6 address keeps its brackets.
    host: String,
    port: u16,
}

fn split_port(authority: &str, default: u16) -> Option<(String, u16)> {
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !port.contains(']') => (host, port.parse().ok()?),
        _ => (authority, default),
    };
    let bare = host
        .strip_prefix('[')
        .map_or(Some(host), |h| h.strip_suffix(']'))?;
    let ok = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_');
    let valid = if bare.len() == host.len() {
        !host.is_empty() && host.chars().all(ok)
    } else {
        bare.parse::<std::net::Ipv6Addr>().is_ok()
    };
    valid.then(|| (host.to_ascii_lowercase(), port))
}

impl PublicUrl {
    pub fn parse(url: &str) -> Option<Self> {
        let (scheme, authority) = url.split_once("://")?;
        let https = match scheme.to_ascii_lowercase().as_str() {
            "https" => true,
            "http" => false,
            _ => return None,
        };
        let (host, port) = split_port(authority, if https { 443 } else { 80 })?;
        Some(Self { https, host, port })
    }

    pub fn is_loopback(&self) -> bool {
        matches!(&*self.host, "localhost" | "[::1]")
            || self
                .host
                .parse::<std::net::Ipv4Addr>()
                .is_ok_and(|ip| ip.is_loopback())
    }

    /// The host as a name to connect to.
    pub fn host_name(&self) -> &str {
        &self.host
    }

    fn is_host(&self, host: &str) -> bool {
        split_port(host, if self.https { 443 } else { 80 })
            .is_some_and(|(host, port)| host == self.host && port == self.port)
    }

    fn is_origin(&self, origin: &str) -> bool {
        Self::parse(origin).is_some_and(|o| o == *self)
    }
}

impl std::fmt::Display for PublicUrl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (scheme, default) = if self.https {
            ("https", 443)
        } else {
            ("http", 80)
        };
        write!(f, "{scheme}://{}", self.host)?;
        if self.port != default {
            write!(f, ":{}", self.port)?;
        }
        Ok(())
    }
}

/// Reads `[hub]`, refusing settings that would expose the hub without TLS.
pub fn check(config: &HubConfig) -> Result<(SocketAddr, Option<PublicUrl>), String> {
    let listen: SocketAddr = config.listen.parse().map_err(|_| {
        format!(
            "hub.listen `{}` is not an address such as 127.0.0.1:7422",
            config.listen
        )
    })?;
    if !listen.ip().is_loopback() && !config.behind_proxy {
        return Err(format!(
            "hub.listen {listen} is reachable from other machines, and it is plain HTTP; use a \
             loopback address, or set hub.behind_proxy = true if only a reverse proxy can reach it"
        ));
    }
    let public = match &config.public_url {
        None if !listen.ip().is_loopback() => {
            return Err("set hub.public_url to the address the reverse proxy serves".to_owned());
        }
        None => None,
        Some(url) => {
            let public = PublicUrl::parse(url.trim_end_matches('/')).ok_or_else(|| {
                format!("hub.public_url `{url}` is not an address such as https://rig.example.com")
            })?;
            if !public.https && !public.is_loopback() {
                return Err(format!(
                    "hub.public_url {public} must be https: members send their tokens there"
                ));
            }
            Some(public)
        }
    };
    if let Some(addr) = &config.node_address
        && rig_core::hub::code::split_addr(addr).is_none()
    {
        return Err(format!(
            "hub.node_address `{addr}` is not host:port, such as rig.example.com:7421"
        ));
    }
    Ok((listen, public))
}

/// Serves people on `listener` until `rigd` stops.
pub fn serve(listener: TcpListener, state: Arc<ServerState>) {
    let router = Router::new()
        .route(rig_proto::RPC_PATH, get(rpc_upgrade))
        .fallback(get(ui::serve))
        .layer(axum::middleware::from_fn_with_state(
            Arc::clone(&state),
            check_host,
        ))
        .with_state(state)
        .into_make_service_with_connect_info::<Visitor>();
    tokio::spawn(async move {
        if let Err(e) = axum::serve(HttpListener(listener), router).await {
            tracing::error!("the hub's listener for people stopped: {e}");
        }
    });
}

fn header_text(headers: &HeaderMap, name: header::HeaderName) -> &str {
    headers
        .get(name)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("")
}

fn public(state: &ServerState) -> Option<&PublicUrl> {
    state.hub.as_ref().and_then(|hub| hub.public())
}

async fn check_host(
    State(state): State<Arc<ServerState>>,
    request: Request,
    next: Next,
) -> Response {
    let host = header_text(request.headers(), header::HOST);
    if !public(&state).is_some_and(|url| url.is_host(host)) {
        tracing::warn!(host, "refused a request that is not for hub.public_url");
        return (
            StatusCode::FORBIDDEN,
            "this hub answers only at its public address",
        )
            .into_response();
    }
    next.run(request).await
}

async fn rpc_upgrade(
    ws: WebSocketUpgrade,
    State(state): State<Arc<ServerState>>,
    ConnectInfo(from): ConnectInfo<Visitor>,
    headers: HeaderMap,
) -> Response {
    // Browsers always say which site opened the socket. Members' other
    // programs use the TLS listener.
    let origin = header_text(&headers, header::ORIGIN);
    if !public(&state).is_some_and(|url| url.is_origin(origin)) {
        tracing::warn!(origin, "refused a socket opened by another site");
        return (StatusCode::FORBIDDEN, "wrong origin").into_response();
    }
    let ip = client_ip(&headers, from.addr.ip());
    let Some(knock) = state.doors.knock(ip) else {
        return (StatusCode::TOO_MANY_REQUESTS, "too many connections").into_response();
    };
    from.gate.close(knock);
    ws.max_message_size(MAX_MESSAGE)
        .max_frame_size(MAX_MESSAGE)
        .on_upgrade(move |socket| {
            crate::handle_socket(socket, state, Origin::People, Some((ip, from.gate)))
        })
}

/// The address the reverse proxy saw: the last one in `X-Forwarded-For`,
/// which is the one it added itself. Only the proxy can connect here.
fn client_ip(headers: &HeaderMap, from: IpAddr) -> IpAddr {
    headers
        .get_all("x-forwarded-for")
        .iter()
        .next_back()
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.rsplit(',').next())
        .and_then(|ip| ip.trim().parse().ok())
        .unwrap_or(from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_urls_match_only_themselves() {
        let url = PublicUrl::parse("https://Rig.Example.com").unwrap();
        assert_eq!(url.to_string(), "https://rig.example.com");
        assert!(url.is_host("rig.example.com") && url.is_host("RIG.example.com:443"));
        assert!(url.is_origin("https://rig.example.com"));
        for bad in [
            "",
            "example.com",
            "rig.example.com:80",
            "rig.example.com.evil.test",
            "rig.example.com@evil.test",
            "rig.example.com:443:443",
        ] {
            assert!(!url.is_host(bad), "{bad}");
        }
        for bad in [
            "",
            "null",
            "http://rig.example.com",
            "https://evil.test",
            "https://rig.example.com:8443",
            "https://rig.example.com/x",
        ] {
            assert!(!url.is_origin(bad), "{bad}");
        }
        for bad in [
            "rig.example.com",
            "ftp://a",
            "https://",
            "https://a b",
            "https://a/b",
        ] {
            assert_eq!(PublicUrl::parse(bad), None, "{bad}");
        }
        let local = PublicUrl::parse("http://[::1]:7422").unwrap();
        assert!(local.is_loopback() && local.is_host("[::1]:7422"));
    }

    #[test]
    fn unsafe_settings_are_refused() {
        let config = |listen: &str, url: Option<&str>, behind_proxy| HubConfig {
            enabled: true,
            listen: listen.into(),
            public_url: url.map(str::to_owned),
            behind_proxy,
            node_address: None,
        };
        let https = Some("https://rig.example.com/");
        assert!(check(&config("127.0.0.1:7422", None, false)).is_ok());
        assert!(check(&config("127.0.0.1:7422", https, false)).is_ok());
        assert!(check(&config("0.0.0.0:7422", https, true)).is_ok());
        assert!(check(&config("0.0.0.0:7422", https, false)).is_err());
        assert!(check(&config("0.0.0.0:7422", None, true)).is_err());
        assert!(
            check(&config(
                "127.0.0.1:7422",
                Some("http://rig.example.com"),
                false
            ))
            .is_err()
        );
        assert!(check(&config("localhost", None, false)).is_err());
    }

    #[test]
    fn the_settings_rig_writes_are_accepted() {
        for url in [None, Some("https://rig.example.com")] {
            for container in [false, true] {
                let text = rig_core::service::hub::config(url, container, true);
                let config = rig_core::config::Config::parse(&text).unwrap();
                let checked = check(&config.hub);
                assert!(checked.is_ok(), "{url:?} {container}: {checked:?}");
            }
        }
    }

    #[test]
    fn the_proxys_own_entry_is_the_client() {
        let proxy: IpAddr = "127.0.0.1".parse().unwrap();
        let mut headers = HeaderMap::new();
        assert_eq!(client_ip(&headers, proxy), proxy);
        headers.insert("x-forwarded-for", "1.1.1.1, 203.0.113.9".parse().unwrap());
        assert_eq!(client_ip(&headers, proxy).to_string(), "203.0.113.9");
    }
}
