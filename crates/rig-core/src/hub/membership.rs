//! What a joined machine keeps: where its hub is, its tokens, and who may
//! use it. `~/.rig/joined.toml`, readable only by the user.

use std::path::Path;

use rig_proto::hub::Sharing;
use serde::{Deserialize, Serialize};

use crate::auth::write_private_bytes;

pub const JOINED_FILE: &str = "joined.toml";

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Membership {
    pub org: String,
    /// `host:port` of the hub's TLS listener.
    pub hub: String,
    pub fingerprint: String,
    pub public_url: String,
    pub member_id: String,
    pub member_name: String,
    pub machine_id: String,
    pub machine_name: String,
    pub sharing: Sharing,
    /// Members the owner has allowed, for `sharing = "ask"`.
    #[serde(default)]
    pub allowed: Vec<String>,
    /// Sent in `auth`, so they are kept as they are.
    pub machine_token: String,
    pub member_token: String,
}

impl Membership {
    pub fn load(home: &Path) -> Result<Option<Self>, String> {
        let path = home.join(JOINED_FILE);
        match std::fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text)
                .map(Some)
                // Not the parser's own text, which quotes the line: a token.
                .map_err(|_| {
                    format!(
                        "{} is damaged; run `rig leave` and join again",
                        path.display()
                    )
                }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    pub fn save(&self, home: &Path) -> Result<(), String> {
        let text = toml::to_string(self).map_err(|e| e.to_string())?;
        write_private_bytes(&home.join(JOINED_FILE), text.as_bytes()).map_err(|e| e.to_string())
    }

    pub fn forget(home: &Path) -> Result<(), String> {
        match std::fs::remove_file(home.join(JOINED_FILE)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        }
    }
}
