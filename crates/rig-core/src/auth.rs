//! Client tokens.
//!
//! A token is 32 random bytes written as 64 hex characters. `rigd` keeps only
//! BLAKE3 hashes of the tokens it accepts, in `<rig home>/tokens.toml`. The
//! token for clients on the same machine (the CLI, the app, `rig mcp`) is also
//! kept in plain text in `<rig home>/local-token`, readable only by the user,
//! so they can log in without pairing.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// File with the local client token, in rig's home folder.
pub const LOCAL_TOKEN_FILE: &str = "local-token";

/// File with the hashes of accepted tokens, in rig's home folder.
pub const TOKENS_FILE: &str = "tokens.toml";

const LOCAL_TOKEN_NAME: &str = "local";

/// Where `rig mcp` finds the rigd to talk to, and the token for it, when a
/// hub starts it for the agent of a shared thread.
pub const MCP_URL_ENV: &str = "RIG_MCP_URL";
pub const MCP_TOKEN_ENV: &str = "RIG_MCP_TOKEN";

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error("cannot read or write {path}")]
    Io { path: PathBuf, source: io::Error },
    #[error("invalid {path}: {message}")]
    Invalid { path: PathBuf, message: String },
    #[error("the system random source failed: {0}")]
    Random(String),
}

fn io_err(path: &Path) -> impl FnOnce(io::Error) -> AuthError + '_ {
    move |source| AuthError::Io {
        path: path.to_owned(),
        source,
    }
}

/// A new random token, 64 hex characters.
pub fn generate_token() -> Result<String, AuthError> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| AuthError::Random(e.to_string()))?;
    Ok(to_hex(&bytes))
}

fn to_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}

/// One accepted token, stored as its hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenEntry {
    /// What the token is for, such as `local` or a paired node's name.
    pub name: String,
    /// BLAKE3 hash of the token, in hex.
    pub hash: String,
}

/// The set of tokens `rigd` accepts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenStore {
    #[serde(default, rename = "token")]
    pub tokens: Vec<TokenEntry>,
}

impl TokenStore {
    /// Loads `tokens.toml` from `home`; a missing file is an empty store.
    pub fn load(home: &Path) -> Result<Self, AuthError> {
        let path = home.join(TOKENS_FILE);
        match fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text).map_err(|e| AuthError::Invalid {
                path,
                message: e.to_string(),
            }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(io_err(&path)(e)),
        }
    }

    pub fn save(&self, home: &Path) -> Result<(), AuthError> {
        let path = home.join(TOKENS_FILE);
        let text = toml::to_string(self).map_err(|e| AuthError::Invalid {
            path: path.clone(),
            message: e.to_string(),
        })?;
        write_private(&path, &text)
    }

    /// Adds or replaces the token called `name`.
    pub fn set(&mut self, name: &str, token: &str) {
        let hash = blake3::hash(token.as_bytes()).to_hex().to_string();
        self.tokens.retain(|t| t.name != name);
        self.tokens.push(TokenEntry {
            name: name.to_owned(),
            hash,
        });
    }

    /// `wanted`, or with a number after it when another token has that name.
    pub fn free_name(&self, wanted: &str) -> String {
        let taken = |name: &str| self.tokens.iter().any(|t| t.name == name);
        let mut name = wanted.to_owned();
        let mut n = 2;
        while taken(&name) {
            name = format!("{wanted}-{n}");
            n += 1;
        }
        name
    }

    /// Returns the name of the matching token, if `token` is accepted.
    ///
    /// Comparing hashes means the time taken does not reveal how much of a
    /// guessed token was right.
    pub fn verify(&self, token: &str) -> Option<&str> {
        let candidate = blake3::hash(token.as_bytes());
        self.tokens.iter().find_map(|entry| {
            let stored = blake3::Hash::from_hex(&entry.hash).ok()?;
            (stored == candidate).then_some(entry.name.as_str())
        })
    }
}

/// Makes sure a local client token exists and is accepted; returns the store.
///
/// Run by `rigd` at start. Creates `home`, `local-token` and `tokens.toml` as
/// needed, and repairs `tokens.toml` if the local token is missing from it.
pub fn ensure_local_token(home: &Path) -> Result<TokenStore, AuthError> {
    fs::create_dir_all(home).map_err(io_err(home))?;
    let mut store = TokenStore::load(home)?;
    let token = match read_local_token(home) {
        Ok(token) => token,
        Err(AuthError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => {
            let token = generate_token()?;
            write_private(&home.join(LOCAL_TOKEN_FILE), &token)?;
            tracing::info!(path = %home.join(LOCAL_TOKEN_FILE).display(), "created local token");
            token
        }
        Err(e) => return Err(e),
    };
    if store.verify(&token) != Some(LOCAL_TOKEN_NAME) {
        store.set(LOCAL_TOKEN_NAME, &token);
        store.save(home)?;
    }
    Ok(store)
}

/// Reads the local client token from `home`.
pub fn read_local_token(home: &Path) -> Result<String, AuthError> {
    let path = home.join(LOCAL_TOKEN_FILE);
    let text = fs::read_to_string(&path).map_err(io_err(&path))?;
    let token = text.trim().to_owned();
    if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(AuthError::Invalid {
            path,
            message: "expected 64 hex characters".to_owned(),
        });
    }
    Ok(token)
}

/// Writes `text` to `path` so only the current user can read it.
///
/// On Unix the file is created with mode 0600. On Windows it inherits the
/// permissions of the user's profile folder, which other users cannot read.
pub(crate) fn write_private(path: &Path, text: &str) -> Result<(), AuthError> {
    write_private_bytes(path, text.as_bytes())
}

/// Like [`write_private`], for any bytes.
pub fn write_private_bytes(path: &Path, bytes: &[u8]) -> Result<(), AuthError> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(io_err(path))?;
    #[cfg(unix)]
    {
        // `mode` only applies to new files; tighten an existing one too.
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(io_err(path))?;
    }
    io::Write::write_all(&mut file, bytes).map_err(io_err(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_64_hex_and_differ() {
        let a = generate_token().unwrap();
        let b = generate_token().unwrap();
        assert_eq!(a.len(), 64);
        assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn store_verifies_only_known_tokens() {
        let mut store = TokenStore::default();
        store.set("local", "aaaa");
        store.set("mac", "bbbb");
        assert_eq!(store.verify("aaaa"), Some("local"));
        assert_eq!(store.verify("bbbb"), Some("mac"));
        assert_eq!(store.verify("cccc"), None);
        assert_eq!(store.verify(""), None);
        store.set("local", "dddd");
        assert_eq!(store.verify("aaaa"), None);
        assert_eq!(store.tokens.len(), 2);
    }

    #[test]
    fn store_keeps_hashes_not_tokens() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = TokenStore::default();
        store.set("local", "secret-token");
        store.save(dir.path()).unwrap();
        let text = fs::read_to_string(dir.path().join(TOKENS_FILE)).unwrap();
        assert!(!text.contains("secret-token"));
        assert_eq!(TokenStore::load(dir.path()).unwrap(), store);
    }

    #[test]
    fn local_token_is_created_once_and_accepted() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("rig");
        let store = ensure_local_token(&home).unwrap();
        let token = read_local_token(&home).unwrap();
        assert_eq!(store.verify(&token), Some("local"));

        let again = ensure_local_token(&home).unwrap();
        assert_eq!(read_local_token(&home).unwrap(), token);
        assert_eq!(again, store);
    }

    #[test]
    fn missing_hash_is_repaired() {
        let dir = tempfile::tempdir().unwrap();
        ensure_local_token(dir.path()).unwrap();
        fs::remove_file(dir.path().join(TOKENS_FILE)).unwrap();
        let store = ensure_local_token(dir.path()).unwrap();
        let token = read_local_token(dir.path()).unwrap();
        assert_eq!(store.verify(&token), Some("local"));
    }

    #[cfg(unix)]
    #[test]
    fn token_files_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        ensure_local_token(dir.path()).unwrap();
        for file in [LOCAL_TOKEN_FILE, TOKENS_FILE] {
            let mode = fs::metadata(dir.path().join(file))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, "{file}");
        }
    }
}
