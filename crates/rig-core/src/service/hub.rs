//! A Linux server as the hub: a systemd *system* unit for a user of its own
//! (docs/decisions/029-self-hosting.md), and the config it starts with.
//!
//! The login service (decision 021) is a poor fit there: a VPS is used as
//! root, nobody logs in, and rigd should not run as root.

use std::fmt::Write;
use std::path::Path;

use super::{Definition, RESTART_SECS, systemd};

pub const UNIT: &str = "rig-hub.service";

/// In every file `rig hub install` writes.
pub const MARKER: &str = "Made by `rig hub install`";

/// The hub's own user, and its home folder.
pub const USER: &str = "rig";
pub const DATA: &str = "/var/lib/rig";

/// Where people's browsers are served, for a reverse proxy (decision 025).
pub const PEOPLE_PORT: u16 = 7422;
const NODE_PORT: u16 = rig_proto::DEFAULT_NODE_PORT;

/// The system unit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hub {
    pub def: Definition,
    pub user: String,
    /// The user's home: the rig home and the members' projects are in it.
    pub data: String,
}

impl Hub {
    /// `rigd` as `user`, with its home and all it may write in `data`.
    pub fn new(rigd: &str, user: &str, data: &str, shell: &str) -> Self {
        let env = [
            ("LANG", "C.UTF-8".to_owned()),
            (
                "PATH",
                // Agents install themselves in ~/.local/bin.
                format!("{data}/.local/bin:/usr/local/bin:/usr/bin:/bin"),
            ),
            ("RIG_HOME", rig_home(data)),
            // Else it is the user's, which is nologin.
            ("SHELL", shell.to_owned()),
        ];
        Self {
            def: Definition {
                rigd: rigd.to_owned(),
                args: Vec::new(),
                env: env.map(|(name, value)| (name.to_owned(), value)).into(),
                keep_awake: false,
            },
            user: user.to_owned(),
            data: data.to_owned(),
        }
    }

    /// The unit file. The rules keep rigd, its agents and so the members
    /// inside `data`; they are no wall between members, who share one user.
    ///
    /// Left out on purpose: `MemoryDenyWriteExecute` (Node.js, which agents
    /// run on, compiles at run time) and `RestrictNamespaces` (the agents'
    /// own sandboxes use them).
    pub fn unit(&self) -> String {
        let mut env = String::new();
        for (name, value) in &self.def.env {
            let _ = writeln!(
                env,
                "Environment={}",
                systemd::quote(&format!("{name}={value}"))
            );
        }
        format!(
            "# {MARKER}, which writes it again; `rig hub uninstall` removes it.
# Put your own settings in {UNIT}.d/*.conf (`systemctl edit rig-hub`).
[Unit]
Description=rig hub (rigd)
Wants=network-online.target
After=network-online.target

[Service]
User={user}
Group={user}
WorkingDirectory={data}
ExecStart={exec}
{env}Restart=on-failure
RestartSec={RESTART_SECS}
TimeoutStopSec=30
# An agent that runs out of memory must not take rigd with it.
OOMPolicy=continue
LimitNOFILE=65536
UMask=0077

NoNewPrivileges=yes
CapabilityBoundingSet=
AmbientCapabilities=
ProtectSystem=strict
ReadWritePaths={data}
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectClock=yes
ProtectControlGroups=yes
ProtectHostname=yes
ProtectKernelLogs=yes
ProtectKernelModules=yes
ProtectKernelTunables=yes
ProtectProc=invisible
LockPersonality=yes
RemoveIPC=yes
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6 AF_NETLINK
RestrictRealtime=yes
RestrictSUIDSGID=yes
SystemCallArchitectures=native
SystemCallFilter=~@clock @cpu-emulation @module @obsolete @raw-io @reboot @swap
SystemCallErrorNumber=EPERM

[Install]
WantedBy=multi-user.target
",
            user = self.user,
            data = self.data,
            exec = systemd::quote(&self.def.rigd),
        )
    }

    /// Reads back a unit written by [`Self::unit`].
    pub fn parse(unit: &str) -> Option<Self> {
        let value = |key: &str| {
            unit.lines()
                .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
                .map(str::to_owned)
        };
        Some(Self {
            def: systemd::parse(unit)?,
            user: value("User")?,
            data: value("WorkingDirectory")?,
        })
    }
}

/// The rig home inside `data`: the `~/.rig` of the hub's user.
pub fn rig_home(data: &str) -> String {
    format!("{data}/.rig")
}

/// Why a folder cannot hold the hub's data; `None` when it can.
pub fn check_data(data: &str) -> Option<&'static str> {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-".contains(c);
    if !data.starts_with('/') || !data.chars().all(plain) || data.split('/').any(|p| p == "..") {
        return Some("it must be an absolute path of plain letters, digits, `.`, `_` and `-`");
    }
    if data.ends_with('/') || data.matches('/').count() < 2 {
        return Some("it must be a folder of its own, such as /srv/rig");
    }
    let inside = |dir: &str| Path::new(data).starts_with(dir);
    if ["/home", "/root", "/run", "/tmp", "/var/tmp", "/etc", "/usr"]
        .into_iter()
        .any(inside)
    {
        return Some("the service cannot use that place; take /var/lib/rig or one in /srv");
    }
    None
}

/// Whether useradd takes `user`, on every distribution.
pub fn check_user(user: &str) -> bool {
    user.len() <= 32
        && user.starts_with(|c: char| c.is_ascii_lowercase())
        && user
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_-".contains(c))
}

/// `https://rig.example.com`, without a final slash; `None` when it is not
/// such an address.
pub fn public_url(text: &str) -> Option<String> {
    let url = text.strip_suffix('/').unwrap_or(text);
    let host = url.strip_prefix("https://")?;
    let plain = |c: char| c.is_ascii_alphanumeric() || ".-:".contains(c);
    (!host.is_empty() && host.chars().all(plain)).then(|| url.to_owned())
}

/// The first `config.toml` of a hub.
///
/// `container`: a proxy in another container must reach it, once there is
/// an address; rigd does not listen beyond loopback without one. `known`: this
/// rig has the `[hub]` settings; without, they are written as comments, as
/// rigd refuses names it does not know.
pub fn config(url: Option<&str>, container: bool, known: bool) -> String {
    let proxied = container && url.is_some();
    let ip = if proxied { "0.0.0.0" } else { "127.0.0.1" };
    let mut hub = format!("[hub]\nenabled = true\nlisten = \"{ip}:{PEOPLE_PORT}\"\n");
    if proxied {
        hub.push_str("behind_proxy = true\n");
    }
    match url {
        Some(url) => {
            let _ = writeln!(hub, "public_url = \"{url}\"");
        }
        None => hub.push_str(&without_a_domain(container)),
    }
    if !known {
        hub = hub.lines().fold(
            "# This version of rig has no hub yet; a later one reads this:\n".to_owned(),
            |text, line| text + "# " + line + "\n",
        );
    }
    format!(
        "# {MARKER}. Restart the hub after a change.

[node]
# A server has no local network to look for other machines on.
discovery = false

{hub}"
    )
}

/// What to change by hand, as comments.
fn without_a_domain(container: bool) -> String {
    let listen = if container {
        format!(
            "#   listen = \"0.0.0.0:{PEOPLE_PORT}\"     (instead of the line above)
#   behind_proxy = true         (only the proxy may reach that port)\n"
        )
    } else {
        String::new()
    };
    format!(
        "#
# There is no domain yet, so browsers cannot open this hub from elsewhere.
# When a reverse proxy serves one with HTTPS, set:
{listen}#   public_url = \"https://rig.example.com\"
#
# Until then other computers can join with `rig join`, once invites name an
# address of this server that they can reach:
#   node_address = \"203.0.113.7:{NODE_PORT}\"\n"
    )
}

/// The public address in `text`, if it is a config that rig wrote and nobody
/// changed; such a file may be written again.
pub fn untouched(text: &str) -> Option<Option<String>> {
    let url = text
        .lines()
        .find_map(|line| {
            line.trim_start_matches("# ")
                .strip_prefix("public_url = \"")?
                .strip_suffix('"')
        })
        .map(str::to_owned);
    // Without one, the comments have an example.
    [url, None].into_iter().find(|url| {
        [true, false]
            .into_iter()
            .any(|known| config(url.as_deref(), false, known) == text)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hub() -> Hub {
        Hub::new("/usr/local/bin/rigd", USER, DATA, "/bin/bash")
    }

    #[test]
    fn the_unit_drops_root_and_survives_being_read_back() {
        let unit = hub().unit();
        for line in [
            "User=rig",
            "ExecStart=\"/usr/local/bin/rigd\"",
            "Environment=\"RIG_HOME=/var/lib/rig/.rig\"",
            "ReadWritePaths=/var/lib/rig",
            "NoNewPrivileges=yes",
            "CapabilityBoundingSet=",
            "OOMPolicy=continue",
            "WantedBy=multi-user.target",
        ] {
            assert!(unit.lines().any(|l| l == line), "{line}\n{unit}");
        }
        assert_eq!(Hub::parse(&unit), Some(hub()));
        assert_eq!(Hub::parse("[Service]\nUser=rig\n"), None);
    }

    #[test]
    fn data_folders_that_would_not_work_are_refused() {
        for good in ["/var/lib/rig", "/srv/rig-hub", "/mnt/disk_1/rig.data"] {
            assert_eq!(check_data(good), None, "{good}");
        }
        for bad in [
            "rig",
            "/",
            "/srv",
            "/srv/",
            "/srv/a b",
            "/srv/a%h",
            "/srv/../etc",
            "/home/ana/rig",
            "/root/rig",
            "/etc/rig",
        ] {
            assert!(check_data(bad).is_some(), "{bad}");
        }
        assert!(check_user("rig") && check_user("rig-hub_2"));
        assert!(!check_user("") && !check_user("Rig") && !check_user("-u") && !check_user("a b"));
    }

    #[test]
    fn addresses_are_https_without_a_path() {
        let url = |text| public_url(text);
        assert_eq!(url("https://a.example/"), Some("https://a.example".into()));
        assert_eq!(
            url("https://a.example:8443").as_deref(),
            Some("https://a.example:8443")
        );
        for bad in [
            "http://a",
            "a.example",
            "https://",
            "https://a/b",
            "https://a\"b",
        ] {
            assert_eq!(url(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_config_parses_and_a_changed_one_is_recognised() {
        use crate::Config;
        let url = Some("https://a.example");
        for container in [false, true] {
            // As comments every version reads it.
            let parsed = Config::parse(&config(url, container, false)).unwrap();
            assert!(!parsed.node.discovery);
            let table: toml::Table = config(url, container, true).parse().unwrap();
            assert_eq!(table["hub"]["public_url"].as_str(), url);
            assert_eq!(table["hub"].get("behind_proxy").is_some(), container);
        }
        // Without an address, rigd refuses to listen beyond loopback.
        for container in [false, true] {
            let text = config(None, container, true);
            let table: toml::Table = text.parse().unwrap();
            assert_eq!(table["hub"]["listen"].as_str(), Some("127.0.0.1:7422"));
            assert_eq!(table["hub"].as_table().unwrap().len(), 2, "{text}");
            assert!(text.contains("#   public_url = ") && text.contains("#   node_address = "));
            assert_eq!(text.contains("#   behind_proxy = true"), container);
        }
        for known in [true, false] {
            for url in [None, Some("https://a.example")] {
                let text = config(url, false, known);
                assert_eq!(untouched(&text), Some(url.map(str::to_owned)));
                assert_eq!(untouched(&(text + "[daemon]\nport = 1\n")), None);
            }
        }
        assert_eq!(untouched(""), None);
    }
}
