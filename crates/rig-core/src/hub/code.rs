//! Invite codes: `rig1.` and the base64url of a small JSON object with
//! where the hub is, its certificate's full fingerprint and the secret.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};

pub const PREFIX: &str = "rig1.";
/// The page of the web UI that takes a code, in its fragment.
pub const JOIN_PATH: &str = "/join";
/// Longer than any real code.
const MAX_LEN: usize = 4096;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InviteCode {
    v: u32,
    /// `host:port` of the hub's TLS listener.
    pub addr: String,
    pub fingerprint: String,
    pub url: String,
    pub secret: String,
}

impl std::fmt::Debug for InviteCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InviteCode")
            .field("addr", &self.addr)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CodeError {
    #[error("this is not an invite code; it starts with `{PREFIX}`")]
    Format,
    #[error("this invite code is from a newer rig; update rig first")]
    Version,
}

impl InviteCode {
    pub fn new(addr: String, fingerprint: String, url: String, secret: String) -> Self {
        Self {
            v: 1,
            addr,
            fingerprint,
            url,
            secret,
        }
    }

    pub fn encode(&self) -> String {
        let json = serde_json::to_vec(self).expect("strings always serialize");
        format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(json))
    }

    /// Reads a code, or the join page's address with the code in it.
    pub fn parse(text: &str) -> Result<Self, CodeError> {
        #[derive(Deserialize)]
        struct Version {
            v: u32,
        }
        let text = text.trim();
        let text = text.rsplit_once('#').map_or(text, |(_, code)| code);
        let body = text
            .strip_prefix(PREFIX)
            .filter(|b| b.len() <= MAX_LEN)
            .ok_or(CodeError::Format)?;
        let json = URL_SAFE_NO_PAD
            .decode(body)
            .map_err(|_| CodeError::Format)?;
        let version: Version = serde_json::from_slice(&json).map_err(|_| CodeError::Format)?;
        if version.v != 1 {
            return Err(CodeError::Version);
        }
        let code: Self = serde_json::from_slice(&json).map_err(|_| CodeError::Format)?;
        let hex64 = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
        if !hex64(&code.fingerprint) || split_addr(&code.addr).is_none() {
            return Err(CodeError::Format);
        }
        Ok(code)
    }
}

/// `host:port`, `1.2.3.4:port` or `[::1]:port` as a host and a port.
pub fn split_addr(addr: &str) -> Option<(String, u16)> {
    let (host, port) = addr.rsplit_once(':')?;
    let port = port.parse().ok().filter(|p| *p != 0)?;
    let host = match host.strip_prefix('[') {
        Some(rest) => rest.strip_suffix(']')?,
        None if host.contains(':') => return None,
        None => host,
    };
    (!host.is_empty()).then(|| (host.to_owned(), port))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code() -> InviteCode {
        InviteCode::new(
            "hub.example.com:7421".into(),
            "ab".repeat(32),
            "https://hub.example.com".into(),
            "s3cret".into(),
        )
    }

    #[test]
    fn codes_round_trip_also_as_a_page_address() {
        let text = code().encode();
        assert!(text.starts_with("rig1."));
        assert_eq!(InviteCode::parse(&format!(" {text}\n")), Ok(code()));
        let page = format!("https://hub.example.com/join#{text}");
        assert_eq!(InviteCode::parse(&page), Ok(code()));
    }

    #[test]
    fn debug_output_hides_the_secret() {
        assert!(!format!("{:?}", code()).contains("s3cret"));
    }

    #[test]
    fn bad_codes_are_refused() {
        let encode = |json: &str| format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(json));
        for bad in ["", "rig1.", "rig1.!!!", "ABCD-EFGH", &encode("{}")] {
            assert_eq!(InviteCode::parse(bad), Err(CodeError::Format), "{bad}");
        }
        assert_eq!(
            InviteCode::parse(&encode(r#"{"v":2}"#)),
            Err(CodeError::Version)
        );
        let mut short = code();
        short.fingerprint = "abcd".into();
        assert_eq!(InviteCode::parse(&short.encode()), Err(CodeError::Format));
    }

    #[test]
    fn addresses_split() {
        assert_eq!(split_addr("a.b:7421"), Some(("a.b".into(), 7421)));
        assert_eq!(split_addr("[::1]:1"), Some(("::1".into(), 1)));
        for bad in ["a.b", ":1", "a:0", "::1:5", "a:99999"] {
            assert_eq!(split_addr(bad), None, "{bad}");
        }
    }
}
