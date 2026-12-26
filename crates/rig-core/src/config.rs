//! Loading `~/.rig/config.toml`.
//!
//! Every field has a default, so a missing file, an empty file or a file that
//! sets only a few keys all give a complete [`Config`].

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Environment variable that replaces `~/.rig` as rig's home folder.
pub const RIG_HOME_ENV: &str = "RIG_HOME";

/// File name of the config file inside rig's home folder.
pub const CONFIG_FILE: &str = "config.toml";

/// Errors from finding or reading the config file.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot find the home folder; set {RIG_HOME_ENV}")]
    NoHome,
    #[error("cannot read {path}")]
    Read { path: PathBuf, source: io::Error },
    #[error("invalid config in {path}")]
    Parse {
        path: PathBuf,
        source: Box<toml::de::Error>,
    },
}

/// Full rig configuration.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub daemon: DaemonConfig,
    pub node: NodeConfig,
    pub hub: HubConfig,
    pub log: LogConfig,
}

/// This `rigd` as the hub of an organization. See
/// docs/decisions/025-hub-and-organizations.md.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HubConfig {
    pub enabled: bool,
    /// Address the listener for people binds to: plain HTTP, for a reverse
    /// proxy that ends TLS.
    pub listen: String,
    /// The address people open, such as `https://rig.example.com`. The
    /// proxy must pass the `Host` header on unchanged. Left out, only
    /// browsers on this machine are served.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub public_url: Option<String>,
    /// Allows `listen` to be a non-loopback address, for a proxy in another
    /// container. Everything that reaches it must come through the proxy.
    pub behind_proxy: bool,
    /// `host:port` where machines reach the node listener, for invites
    /// [default: `public_url`'s host and `node.port`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_address: Option<String>,
}

impl Default for HubConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            listen: format!("127.0.0.1:{}", rig_proto::DEFAULT_HUB_PORT),
            public_url: None,
            behind_proxy: false,
            node_address: None,
        }
    }
}

/// The TLS listener other rig machines connect to. It opens only while a
/// pairing code waits or once a peer is paired.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NodeConfig {
    /// Address to listen on for paired machines.
    pub bind: String,
    /// TCP port of the node listener.
    pub port: u16,
    /// Advertise this node on the LAN (mDNS) while the listener is open,
    /// and look for other nodes.
    pub discovery: bool,
    /// On a Mac build node: draw the app's screen on the CPU for the
    /// preview, for Macs whose GPU cannot show the simulator (it draws
    /// black). Debug apps get a small helper loaded into them; Metal
    /// content stays blank. See docs/decisions/013-cpu-preview.md.
    pub cpu_preview: bool,
    /// On a Mac build node: let rig read the running app's accessibility
    /// elements and act on them (tap, fill, type, scroll), for agents and
    /// clicks on the preview. Debug apps run by rig get a small helper
    /// loaded into them. See docs/decisions/014-sim-input.md. Anywhere: the
    /// same for this machine's Android devices, through adb
    /// (docs/decisions/020-android-ui-control.md).
    pub ui_control: bool,
    /// Apple builds this machine does at a time, its own and paired
    /// machines' together; the others wait in order. 0 counts as 1.
    pub apple_builds: usize,
    /// The same for Android builds, which have a queue of their own.
    pub android_builds: usize,
    /// How many builds one other machine, or one member of the
    /// organization, may have waiting here, of both kinds together. With 0
    /// it builds only when nothing is ahead.
    pub queue_places: usize,
    /// Seconds another machine may be first in line without building or
    /// uploading before it loses the place.
    pub queue_idle_secs: u64,
    /// Lets other machines see and use the phones plugged into this one,
    /// with everything on them. Emulators are always shared.
    pub share_phones: bool,
}

impl Default for NodeConfig {
    fn default() -> Self {
        Self {
            bind: "0.0.0.0".to_owned(),
            port: rig_proto::DEFAULT_NODE_PORT,
            discovery: true,
            cpu_preview: false,
            ui_control: true,
            apple_builds: 1,
            android_builds: 1,
            queue_places: 5,
            queue_idle_secs: 120,
            share_phones: false,
        }
    }
}

/// Settings for the `rigd` server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DaemonConfig {
    /// Address to listen on. Stays on localhost until a node is paired.
    pub bind: String,
    /// TCP port of the WebSocket endpoint.
    pub port: u16,
    /// Folder holding the built web UI (`app/dist`), served at `/`. When
    /// unset, rigd looks for `ui/` next to its executable, then for the
    /// source tree's `app/dist`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ui_dir: Option<PathBuf>,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            bind: "127.0.0.1".to_owned(),
            port: rig_proto::DEFAULT_PORT,
            ui_dir: None,
        }
    }
}

/// Logging settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LogConfig {
    /// Default level when `RUST_LOG` is not set: error, warn, info, debug or trace.
    pub level: String,
}

impl Default for LogConfig {
    fn default() -> Self {
        Self {
            level: "info".to_owned(),
        }
    }
}

/// rig's home folder: `$RIG_HOME` if set, otherwise `~/.rig`.
pub fn rig_home() -> Result<PathBuf, ConfigError> {
    if let Some(dir) = std::env::var_os(RIG_HOME_ENV).filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(dir));
    }
    dirs::home_dir()
        .map(|home| home.join(".rig"))
        .ok_or(ConfigError::NoHome)
}

/// Default config file path: `<rig home>/config.toml`.
pub fn default_path() -> Result<PathBuf, ConfigError> {
    Ok(rig_home()?.join(CONFIG_FILE))
}

impl Config {
    /// Loads the config from the default path.
    pub fn load() -> Result<Self, ConfigError> {
        Self::load_from(&default_path()?)
    }

    /// Loads the config from `path`; a missing file gives the defaults.
    pub fn load_from(path: &Path) -> Result<Self, ConfigError> {
        match fs::read_to_string(path) {
            Ok(text) => Self::parse(&text).map_err(|source| ConfigError::Parse {
                path: path.to_owned(),
                source: Box::new(source),
            }),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                tracing::debug!(path = %path.display(), "no config file, using defaults");
                Ok(Self::default())
            }
            Err(source) => Err(ConfigError::Read {
                path: path.to_owned(),
                source,
            }),
        }
    }

    /// Parses config text.
    pub fn parse(text: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_bind_localhost_on_7420() {
        let config = Config::default();
        assert_eq!(config.daemon.bind, "127.0.0.1");
        assert_eq!(config.daemon.port, 7420);
        assert_eq!(config.log.level, "info");
    }

    #[test]
    fn empty_text_gives_defaults() {
        assert_eq!(Config::parse("").unwrap(), Config::default());
    }

    #[test]
    fn partial_file_keeps_other_defaults() {
        let config = Config::parse("[daemon]\nport = 9000\n").unwrap();
        assert_eq!(config.daemon.port, 9000);
        assert_eq!(config.daemon.bind, "127.0.0.1");
        assert_eq!(config.log, LogConfig::default());
    }

    #[test]
    fn cpu_preview_is_off_unless_set() {
        assert!(!Config::default().node.cpu_preview);
        let config = Config::parse("[node]\ncpu_preview = true\n").unwrap();
        assert!(config.node.cpu_preview);
        assert!(
            config.node.discovery,
            "the other node keys keep their defaults"
        );
        assert_eq!(
            (config.node.apple_builds, config.node.android_builds),
            (1, 1)
        );
        assert!(!config.node.share_phones, "phones are private unless set");
    }

    #[test]
    fn unknown_keys_are_rejected() {
        assert!(Config::parse("[daemon]\nprot = 9000\n").is_err());
    }

    #[test]
    fn missing_file_gives_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::load_from(&dir.path().join(CONFIG_FILE)).unwrap();
        assert_eq!(config, Config::default());
    }

    #[test]
    fn file_is_read_and_bad_file_names_its_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE);

        fs::write(&path, "[log]\nlevel = \"debug\"\n").unwrap();
        assert_eq!(Config::load_from(&path).unwrap().log.level, "debug");

        fs::write(&path, "[daemon]\nport = \"not a number\"\n").unwrap();
        let err = Config::load_from(&path).unwrap_err();
        assert!(matches!(err, ConfigError::Parse { .. }));
        assert!(err.to_string().contains(CONFIG_FILE));
    }
}
