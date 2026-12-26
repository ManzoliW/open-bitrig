//! Starting `rigd` at login (docs/decisions/021-start-at-login.md).
//!
//! This module only describes the service: what to run, with which
//! environment, and how each system writes that down (a LaunchAgent, a
//! systemd user unit, a Run key and a launcher). It is plain text in and out
//! on every OS, so all of it is tested everywhere; the calls to `launchctl`,
//! `systemctl` and `reg` are in the `rig` CLI.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::config::RIG_HOME_ENV;

pub mod hub;
pub mod launchd;
pub mod systemd;
pub mod windows;

/// In every file rig writes, so it never replaces or deletes someone else's.
pub const MARKER: &str = "Made by `rig service install`";

/// `rigd`'s flag for running as the login service.
pub const SERVICE_FLAG: &str = "--service";

/// How long a crashed rigd stays down before it is started again.
pub const RESTART_SECS: u64 = 10;

/// Why a service cannot be described.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ServiceError {
    #[error("{0} is not valid Unicode, which a login service cannot hold")]
    NotUnicode(String),
    #[error("{0} contains a line break or another control character")]
    ControlCharacter(String),
    #[error("systemd cannot run a program whose path has a quote or a backslash: {0}")]
    SystemdPath(String),
    #[error("{0} is not set in this terminal, so there is nothing to pass on")]
    NotSet(String),
    #[error("`{0}` is not a variable name")]
    BadName(String),
    #[error(
        "the launcher's path is too long for Windows' Run key ({0} characters, at most {max}): {1}",
        max = windows::RUN_KEY_MAX
    )]
    TooLong(usize, String),
}

/// What runs at login.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Definition {
    /// The `rigd` to run, absolute.
    pub rigd: String,
    /// Its arguments.
    pub args: Vec<String>,
    /// Variables to set on top of what the system gives login programs.
    /// Always holds `RIG_HOME`.
    pub env: BTreeMap<String, String>,
    /// macOS: hold a "no idle sleep" assertion while rigd runs.
    pub keep_awake: bool,
}

impl Definition {
    /// A service running `rigd` with rig home `home`, and `config` when the
    /// user named another config file. All paths must be absolute.
    pub fn new(
        rigd: &Path,
        home: &Path,
        config: Option<&Path>,
        mut env: BTreeMap<String, String>,
        keep_awake: bool,
    ) -> Result<Self, ServiceError> {
        env.insert(RIG_HOME_ENV.to_owned(), text("the rig home", home)?);
        for (name, value) in &env {
            check(name, value)?;
        }
        let mut args = vec![SERVICE_FLAG.to_owned()];
        if let Some(config) = config {
            args.push("--config".to_owned());
            args.push(text("the config file's path", config)?);
        }
        Ok(Self {
            rigd: text("rigd's path", rigd)?,
            args,
            env,
            keep_awake,
        })
    }

    /// The rig home it runs with.
    pub fn home(&self) -> &str {
        self.env.get(RIG_HOME_ENV).map_or("", String::as_str)
    }
}

fn text(what: &str, path: &Path) -> Result<String, ServiceError> {
    let text = path
        .to_str()
        .ok_or_else(|| ServiceError::NotUnicode(what.to_owned()))?;
    check(what, text)?;
    Ok(text.to_owned())
}

fn check(what: &str, value: &str) -> Result<(), ServiceError> {
    if value.chars().any(char::is_control) {
        return Err(ServiceError::ControlCharacter(what.to_owned()));
    }
    Ok(())
}

/// Where the login service logs. Not `rigd.log`, which a rigd started by the
/// desktop app writes: each file has one writer that moves it aside.
pub fn log_path(home: &Path) -> PathBuf {
    home.join("logs").join("rigd-service.log")
}

/// Variables copied from the terminal into the service on macOS and Linux:
/// what rigd, agents, git, Gradle and the Android tools look things up with.
/// No secrets: API keys and proxies (which can hold passwords) only go in
/// when the user names them.
pub const COPIED: &[&str] = &[
    "ANDROID_HOME",
    "ANDROID_SDK_ROOT",
    "ANDROID_USER_HOME",
    "ANDROID_AVD_HOME",
    "ANDROID_ADB_SERVER_PORT",
    "JAVA_HOME",
    "GRADLE_USER_HOME",
    "DEVELOPER_DIR",
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "RIG_LOGCAT_ALL",
];

/// Where the system's own tools are, kept at the end of the service's PATH.
const SYSTEM_PATH: &[&str] = &["/usr/local/bin", "/usr/bin", "/bin", "/usr/sbin", "/sbin"];

/// The variables the service gets from this terminal: [`COPIED`] and `PATH`
/// on macOS and Linux, plus `extra`, which the user named.
///
/// On Windows only `extra`: Explorer starts login programs with the user's
/// whole environment from the registry, and a copy would go stale.
pub fn environment(
    os: &str,
    get: impl Fn(&str) -> Option<OsString>,
    extra: &[String],
) -> Result<BTreeMap<String, String>, ServiceError> {
    let mut env = BTreeMap::new();
    let read = |name: &str| match get(name).filter(|v| !v.is_empty()) {
        Some(value) => value
            .into_string()
            .map(Some)
            .map_err(|_| ServiceError::NotUnicode(name.to_owned())),
        None => Ok(None),
    };
    if os != "windows" {
        for name in COPIED {
            if let Some(value) = read(name)? {
                env.insert((*name).to_owned(), value);
            }
        }
        let path = read("PATH")?.unwrap_or_default();
        env.insert("PATH".to_owned(), service_path(&path));
    }
    for name in extra {
        if name.is_empty() || name.contains(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
            return Err(ServiceError::BadName(name.clone()));
        }
        let value = read(name)?.ok_or_else(|| ServiceError::NotSet(name.clone()))?;
        // PATH stays the cleaned-up one.
        env.entry(name.clone()).or_insert(value);
    }
    Ok(env)
}

/// The terminal's PATH without repeated and relative entries (which would
/// mean another folder in the service), and with the system's folders.
fn service_path(path: &str) -> String {
    let mut entries: Vec<&str> = Vec::new();
    for entry in path.split(':').chain(SYSTEM_PATH.iter().copied()) {
        if entry.starts_with('/') && !entries.contains(&entry) {
            entries.push(entry);
        }
    }
    entries.join(":")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Everything the formats have to quote, in one definition.
    pub(crate) fn tricky() -> Definition {
        let env = BTreeMap::from([
            (
                "PATH".to_owned(),
                "/Users/José O'Neil/bin & <tools>:/opt/100%/\"q\":/usr/bin".to_owned(),
            ),
            ("LANG".to_owned(), "pt_BR.UTF-8".to_owned()),
            ("EXTRA".to_owned(), r"back\slash $HOME ${X} %h".to_owned()),
        ]);
        Definition::new(
            Path::new("/Users/José O'Neil/My \"rig\" & co/%n/日本/rigd"),
            Path::new("/Users/José O'Neil/.rig"),
            Some(Path::new("/tmp/a $b <c>/config.toml")),
            env,
            false,
        )
        .unwrap()
    }

    fn vars<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| OsString::from(v))
        }
    }

    #[test]
    fn a_definition_names_its_home_and_config() {
        let def = tricky();
        assert_eq!(def.home(), "/Users/José O'Neil/.rig");
        assert_eq!(
            def.args,
            ["--service", "--config", "/tmp/a $b <c>/config.toml"]
        );
    }

    #[test]
    fn control_characters_are_refused() {
        let new =
            |rigd: &str, env| Definition::new(Path::new(rigd), Path::new("/h"), None, env, false);
        assert!(matches!(
            new("/a\nExecStart=/evil", BTreeMap::new()),
            Err(ServiceError::ControlCharacter(_))
        ));
        assert_eq!(
            new(
                "/rigd",
                BTreeMap::from([("LANG".to_owned(), "a\nb".to_owned())])
            ),
            Err(ServiceError::ControlCharacter("LANG".to_owned()))
        );
    }

    #[test]
    fn the_terminals_path_and_sdk_are_copied_but_not_its_secrets() {
        let get = vars(&[
            (
                "PATH",
                "/opt/homebrew/bin:/usr/bin::.:bin:/opt/homebrew/bin",
            ),
            ("ANDROID_HOME", "/sdk"),
            ("JAVA_HOME", ""),
            ("ANTHROPIC_API_KEY", "secret"),
            ("CLAUDECODE", "1"),
        ]);
        let env = environment("macos", get, &[]).unwrap();
        assert_eq!(
            env["PATH"],
            "/opt/homebrew/bin:/usr/bin:/usr/local/bin:/bin:/usr/sbin:/sbin"
        );
        assert_eq!(env["ANDROID_HOME"], "/sdk");
        assert_eq!(env.keys().collect::<Vec<_>>(), ["ANDROID_HOME", "PATH"]);
    }

    #[test]
    fn named_variables_are_added_and_must_exist() {
        let get = vars(&[("HTTPS_PROXY", "http://proxy:3128")]);
        let extra = ["HTTPS_PROXY".to_owned()];
        assert_eq!(
            environment("windows", &get, &extra).unwrap(),
            BTreeMap::from([("HTTPS_PROXY".to_owned(), "http://proxy:3128".to_owned())])
        );
        assert_eq!(
            environment("linux", &get, &["NOPE".to_owned()]),
            Err(ServiceError::NotSet("NOPE".to_owned()))
        );
        assert_eq!(
            environment("linux", &get, &["A=b".to_owned()]),
            Err(ServiceError::BadName("A=b".to_owned()))
        );
    }

    #[test]
    fn windows_keeps_the_users_own_environment() {
        let get = vars(&[("PATH", r"C:\bin"), ("ANDROID_HOME", r"C:\sdk")]);
        assert!(environment("windows", get, &[]).unwrap().is_empty());
    }
}
