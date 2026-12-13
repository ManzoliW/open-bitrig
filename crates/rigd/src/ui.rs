//! Serves the built web UI (`app/dist`) at `/`, and guards every HTTP
//! request against DNS rebinding while rigd listens on loopback only.
//!
//! The UI is read from disk at request time, so `npm run build` takes effect
//! without restarting rigd. Release builds also carry a copy inside the
//! binary (build.rs, `RIG_EMBED_UI`), served when no folder is found. See
//! docs/decisions/003-desktop-app.md.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, Uri, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::ServerState;

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/embedded_ui.rs"));
}

/// Whether this rigd carries the UI inside (release builds).
pub fn built_in() -> bool {
    !embedded::FILES.is_empty()
}

/// Where rigd finds the UI when the config does not say: `ui/` next to the
/// executable (installed layout), then the source tree's `app/dist`.
pub fn default_dir() -> Option<PathBuf> {
    let beside_exe = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("ui")));
    let source_tree = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("app")
        .join("dist");
    [beside_exe, Some(source_tree)]
        .into_iter()
        .flatten()
        .find(|dir| dir.join("index.html").is_file())
}

/// Content security policy for UI pages: scripts and styles from rigd only
/// (xterm.js sets inline styles), sockets to rigd only. Images may be blob:
/// URLs: the simulator screen shows each streamed frame through one.
const CSP: &str = "default-src 'self'; style-src 'self' 'unsafe-inline'; \
     img-src 'self' data: blob:; connect-src 'self'; frame-ancestors 'none'";

const NOT_BUILT: &str = "<!doctype html><meta charset=utf-8><title>rig</title>\
<p>rigd is running, but the web UI is not built.</p>\
<p>Build it with <code>npm ci &amp;&amp; npm run build</code> in <code>app/</code>, \
or set <code>daemon.ui_dir</code> in <code>~/.rig/config.toml</code>.</p>";

/// `GET /*`: a file from the UI folder; paths without an extension get
/// `index.html`, so the UI can route on the client.
pub async fn serve(State(state): State<Arc<ServerState>>, uri: Uri) -> Response {
    let Some(relative) = safe_relative(uri.path()) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let wants_page = relative.extension().is_none();
    let Some(dir) = state.ui_dir() else {
        return match embedded_file(embedded::FILES, &relative) {
            Some((name, bytes)) => cached(
                page(StatusCode::OK, content_type(Path::new(name)), bytes.into()),
                &relative,
            ),
            None if embedded::FILES.is_empty() => {
                page(StatusCode::OK, "text/html; charset=utf-8", NOT_BUILT.into())
            }
            None => StatusCode::NOT_FOUND.into_response(),
        };
    };
    let file = if wants_page {
        dir.join("index.html")
    } else {
        dir.join(&relative)
    };
    match tokio::fs::read(&file).await {
        Ok(bytes) => cached(
            page(StatusCode::OK, content_type(&file), bytes.into()),
            &relative,
        ),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

/// Vite puts a content hash in every asset name, so assets are kept for good;
/// the page is checked every time.
fn cached(mut response: Response, relative: &Path) -> Response {
    let cache = if relative.starts_with("assets") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    response
}

/// The built-in file for a request path: `index.html` for paths without an
/// extension, as on disk.
fn embedded_file(
    files: &'static [(&'static str, &'static [u8])],
    relative: &Path,
) -> Option<(&'static str, &'static [u8])> {
    let wanted = if relative.extension().is_none() {
        "index.html".to_owned()
    } else {
        relative
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/")
    };
    files.iter().copied().find(|(name, _)| *name == wanted)
}

fn page(status: StatusCode, content_type: &'static str, body: Body) -> Response {
    let mut response = (status, body).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CSP),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    response
}

/// The request path as a relative path with only normal components, or
/// `None` if it tries to leave the UI folder.
fn safe_relative(path: &str) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for segment in path.split('/').filter(|s| !s.is_empty()) {
        // Backslashes and drive letters mean something on Windows.
        if segment.contains(['\\', ':', '%']) {
            return None;
        }
        let mut parts = Path::new(segment).components();
        match (parts.next(), parts.next()) {
            (Some(Component::Normal(part)), None) => out.push(part),
            _ => return None,
        }
    }
    Some(out)
}

fn content_type(file: &Path) -> &'static str {
    match file.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "wasm" => "application/wasm",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// While rigd listens on loopback, only requests addressed to a loopback
/// name are served. A web page on another site could otherwise point its own
/// host name at 127.0.0.1 (DNS rebinding) and read the UI or the socket as
/// same-origin.
pub async fn check_host(
    State(state): State<Arc<ServerState>>,
    request: Request,
    next: Next,
) -> Response {
    if state.loopback_only() {
        let host = request
            .headers()
            .get(header::HOST)
            .and_then(|h| h.to_str().ok())
            .unwrap_or("");
        if !is_loopback_host(host) {
            tracing::warn!(host, "refused a request for a non-loopback host name");
            return (StatusCode::FORBIDDEN, "rigd answers only on localhost").into_response();
        }
    }
    next.run(request).await
}

fn is_loopback_host(host: &str) -> bool {
    let name = match host.rsplit_once(':') {
        // `[::1]:7420` or `127.0.0.1:7420`; a bare `[::1]` has `:` inside.
        Some((name, port))
            if !port.is_empty()
                && port.bytes().all(|b| b.is_ascii_digit())
                && !name.ends_with(':') =>
        {
            name
        }
        _ => host,
    };
    matches!(name, "127.0.0.1" | "localhost" | "[::1]")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_files_are_found_like_files_on_disk() {
        static FILES: &[(&str, &[u8])] =
            &[("assets/index-abc.js", b"js"), ("index.html", b"<html>")];
        let find = |path: &str| embedded_file(FILES, &safe_relative(path).unwrap());
        assert_eq!(find("/"), Some(("index.html", &b"<html>"[..])));
        assert_eq!(find("/projects/demo"), Some(("index.html", &b"<html>"[..])));
        assert_eq!(
            find("/assets/index-abc.js"),
            Some(("assets/index-abc.js", &b"js"[..]))
        );
        assert_eq!(find("/assets/other.js"), None);
    }

    #[test]
    fn relative_paths_stay_inside() {
        assert_eq!(safe_relative("/"), Some(PathBuf::new()));
        assert_eq!(
            safe_relative("/assets/index-abc.js"),
            Some(Path::new("assets").join("index-abc.js"))
        );
        for bad in [
            "/../secret",
            "/assets/../../x",
            "/./x",
            "/C:/Windows",
            "/a\\..\\b",
            "/%2e%2e/x",
        ] {
            assert_eq!(safe_relative(bad), None, "{bad}");
        }
    }

    #[test]
    fn loopback_hosts() {
        for ok in [
            "127.0.0.1",
            "127.0.0.1:7420",
            "localhost:7420",
            "[::1]",
            "[::1]:7420",
        ] {
            assert!(is_loopback_host(ok), "{ok}");
        }
        for bad in [
            "",
            "evil.example",
            "evil.example:7420",
            "127.0.0.1.evil.example",
            "localhost.:7420",
            "::1",
        ] {
            assert!(!is_loopback_host(bad), "{bad}");
        }
    }
}
