//! Whose login an agent uses.
//!
//! Every member has a folder of their own per provider, and a thread's agent
//! runs with the folder of the thread's **owner**: `CODEX_HOME` or
//! `CLAUDE_CONFIG_DIR` points into it, and every credential of `rigd`'s own
//! environment is taken out. Signing in is the provider's own flow in its
//! own, unmodified CLI ([`CredentialHomes::login_command`]); rig does not see
//! the password or the token, and has no way to use one member's login for
//! another member's thread.
//!
//! The folders keep logins apart; they do not guard them. All agents run as
//! the user `rigd` runs as, so a member who can run commands on the hub can
//! read files there (decision 025 » Access). An API key made for the hub,
//! with a spending limit, is the better choice than a personal login.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use futures_util::future::BoxFuture;
use rig_proto::chat::{ChatLogin, ChatProvider};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::process::hide_window;

/// The API key file in a Claude home; Claude Code has no command to store one.
const CLAUDE_KEY_FILE: &str = "rig-api-key";
/// Asking a CLI for its login takes a second or so.
const LOGIN_CACHE: Duration = Duration::from_secs(60);
const CLI_TIMEOUT: Duration = Duration::from_secs(20);

/// Variables of `rigd`'s own that no member's agent gets: they would make it
/// use the hub's login, or another account's. Exact names, or prefixes
/// ending in `*`.
pub const ENV_DENYLIST: &[&str] = &[
    "ANTHROPIC_*",
    "CLAUDE*",
    "OPENAI_*",
    "CODEX_*",
    "AWS_BEARER_TOKEN_BEDROCK",
    "RIG_*",
];
/// Not a credential, and Claude Code on Windows may need it.
const ENV_KEEP: &str = "CLAUDE_CODE_GIT_BASH_PATH";

/// Where one agent finds its login. `Debug` leaves the values out.
#[derive(Clone, Default)]
pub struct Home {
    /// Set for the agent: the folder, and an API key if there is one.
    pub env: Vec<(String, OsString)>,
    /// Patterns of variables to take out, besides [`ENV_DENYLIST`].
    pub remove_env: Vec<String>,
    /// Values that must not show up in a thread.
    pub secrets: Vec<String>,
}

impl std::fmt::Debug for Home {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<_> = self.env.iter().map(|(name, _)| name).collect();
        f.debug_struct("Home")
            .field("env", &names)
            .finish_non_exhaustive()
    }
}

impl Home {
    /// A command that runs with this login and no other.
    pub fn command(&self, program: &Path) -> Command {
        let mut cmd = Command::new(program);
        for (name, _) in std::env::vars_os() {
            let name_text = name.to_string_lossy();
            if removed(&name_text, &self.remove_env) {
                cmd.env_remove(&name);
            }
        }
        cmd.envs(self.env.iter().map(|(k, v)| (k, v)));
        hide_window(&mut cmd);
        cmd
    }
}

fn removed(name: &str, more: &[String]) -> bool {
    let matches = |pattern: &str| match pattern.strip_suffix('*') {
        Some(prefix) => name
            .get(..prefix.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(prefix)),
        None => name.eq_ignore_ascii_case(pattern),
    };
    !name.eq_ignore_ascii_case(ENV_KEEP)
        && (ENV_DENYLIST.iter().any(|p| matches(p)) || more.iter().any(|p| matches(p)))
}

/// How the engine finds a member's login. [`CredentialHomes`] is the real
/// one; tests bring their own.
pub trait Credentials: Send + Sync + 'static {
    /// The login of `member`, and only theirs. An error means turns cannot
    /// run; its text is logged, not shown.
    fn home(&self, member: &str, provider: ChatProvider) -> io::Result<Home>;
    /// What that login is.
    fn login<'a>(&'a self, member: &'a str, provider: ChatProvider) -> BoxFuture<'a, ChatLogin>;
}

/// A command for a terminal in which a member signs in.
#[derive(Debug, Clone)]
pub struct LoginCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, OsString)>,
    /// Patterns, as `rig_agent::SpawnOptions::remove_env` takes them.
    pub remove_env: Vec<String>,
}

/// The CLIs to run, as `rigd` found them.
#[derive(Debug, Clone)]
pub struct Programs {
    pub codex: PathBuf,
    pub claude: PathBuf,
}

/// One folder per member and provider under a root, such as
/// `~/.rig/chat-homes`.
pub struct CredentialHomes {
    root: PathBuf,
    programs: Programs,
    remove_env: Vec<String>,
    logins: Mutex<HashMap<PathBuf, (ChatLogin, Instant)>>,
}

impl CredentialHomes {
    pub fn new(root: impl Into<PathBuf>, programs: Programs) -> Self {
        Self {
            root: root.into(),
            programs,
            remove_env: Vec::new(),
            logins: Mutex::default(),
        }
    }

    /// More variables that agents do not get, such as `rigd`'s own
    /// `AGENT_ENV_DENYLIST`.
    pub fn remove_env(mut self, patterns: Vec<String>) -> Self {
        self.remove_env = patterns;
        self
    }

    fn member_dir(&self, member: &str) -> PathBuf {
        // A hash, so no id can climb out of the root or meet another's.
        let hash = blake3::hash(member.as_bytes()).to_hex();
        self.root.join(&hash.as_str()[..32])
    }

    fn dir(&self, member: &str, provider: ChatProvider) -> PathBuf {
        self.member_dir(member).join(match provider {
            ChatProvider::Codex => "codex",
            ChatProvider::Claude => "claude",
        })
    }

    fn program(&self, provider: ChatProvider) -> &Path {
        match provider {
            ChatProvider::Codex => &self.programs.codex,
            ChatProvider::Claude => &self.programs.claude,
        }
    }

    /// What to run in a terminal so that `member` signs in with the
    /// provider's own flow. Show that terminal to that member only, and call
    /// [`CredentialHomes::refresh`] when it exits.
    pub fn login_command(&self, member: &str, provider: ChatProvider) -> io::Result<LoginCommand> {
        let home = self.home(member, provider)?;
        let args: &[&str] = match provider {
            ChatProvider::Codex => &[
                "login",
                "--device-auth",
                "-c",
                "cli_auth_credentials_store=\"file\"",
            ],
            ChatProvider::Claude => &["auth", "login"],
        };
        let mut remove_env: Vec<String> = ENV_DENYLIST.iter().map(|s| (*s).to_owned()).collect();
        remove_env.extend(home.remove_env);
        Ok(LoginCommand {
            program: self.program(provider).to_owned(),
            args: args.iter().map(|s| (*s).to_owned()).collect(),
            env: home.env,
            remove_env,
        })
    }

    /// Stores an API key for `member`'s own threads. Nothing reads it back
    /// to a client.
    pub async fn set_api_key(
        &self,
        member: &str,
        provider: ChatProvider,
        key: &str,
    ) -> io::Result<()> {
        let key = key.trim();
        if key.is_empty() || key.contains(char::is_whitespace) {
            return Err(io::Error::other("that is not an API key"));
        }
        let result = match provider {
            ChatProvider::Claude => {
                let dir = self.prepare(member, provider)?;
                write_private(&dir.join(CLAUDE_KEY_FILE), key)
            }
            ChatProvider::Codex => self.codex_key(member, key).await,
        };
        self.refresh(member, provider);
        result
    }

    async fn codex_key(&self, member: &str, key: &str) -> io::Result<()> {
        let mut child = self
            .home(member, ChatProvider::Codex)?
            .command(&self.programs.codex)
            .args([
                "login",
                "--with-api-key",
                "-c",
                "cli_auth_credentials_store=\"file\"",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(key.as_bytes()).await?;
            stdin.write_all(b"\n").await?;
        }
        match tokio::time::timeout(CLI_TIMEOUT, child.wait()).await {
            Ok(Ok(status)) if status.success() => Ok(()),
            Ok(Err(e)) => Err(e),
            _ => Err(io::Error::other("Codex did not take the API key")),
        }
    }

    /// Deletes a member's login, but not the agent's records of their
    /// threads. The CLI does it, as it knows where it put it; what is left
    /// after that is deleted here.
    pub async fn sign_out(&self, member: &str, provider: ChatProvider) -> io::Result<()> {
        let dir = self.dir(member, provider);
        if !dir.is_dir() {
            return Ok(());
        }
        let args: &[&str] = match provider {
            ChatProvider::Codex => &["logout", "-c", "cli_auth_credentials_store=\"file\""],
            ChatProvider::Claude => &["auth", "logout"],
        };
        let logout = self
            .home(member, provider)?
            .command(self.program(provider))
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .status();
        let _ = tokio::time::timeout(CLI_TIMEOUT, logout).await;
        let files: &[&str] = match provider {
            ChatProvider::Codex => &["auth.json"],
            ChatProvider::Claude => &[CLAUDE_KEY_FILE, ".credentials.json"],
        };
        for file in files {
            match std::fs::remove_file(dir.join(file)) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        self.refresh(member, provider);
        match self.login(member, provider).await {
            ChatLogin::None => Ok(()),
            _ => Err(io::Error::other("the CLI is still signed in")),
        }
    }

    /// Deletes the homes of everyone but `members`: of those who were
    /// removed while the hub could not finish deleting theirs.
    pub fn keep_only<'a>(&self, members: impl IntoIterator<Item = &'a str>) -> io::Result<()> {
        let keep: Vec<PathBuf> = members.into_iter().map(|m| self.member_dir(m)).collect();
        let entries = match std::fs::read_dir(&self.root) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            entries => entries?,
        };
        for entry in entries {
            let path = entry?.path();
            if !keep.contains(&path) {
                std::fs::remove_dir_all(path)?;
            }
        }
        Ok(())
    }

    /// Whether the provider's CLI is there to run.
    pub fn installed(&self, provider: ChatProvider) -> bool {
        let program = self.program(provider);
        if program.is_absolute() {
            return program.is_file();
        }
        std::env::var_os("PATH").is_some_and(|path| {
            std::env::split_paths(&path)
                .map(|dir| dir.join(program))
                .any(|p| p.is_file() || (cfg!(windows) && p.with_extension("exe").is_file()))
        })
    }

    /// Deletes a member's logins and the agents' own records of their
    /// threads, for `rig member remove`.
    pub fn forget(&self, member: &str) -> io::Result<()> {
        self.refresh(member, ChatProvider::Codex);
        self.refresh(member, ChatProvider::Claude);
        match std::fs::remove_dir_all(self.member_dir(member)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    }

    /// Looks at the login anew next time, after a sign-in.
    pub fn refresh(&self, member: &str, provider: ChatProvider) {
        self.logins().remove(&self.dir(member, provider));
    }

    fn logins(&self) -> std::sync::MutexGuard<'_, HashMap<PathBuf, (ChatLogin, Instant)>> {
        self.logins.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn prepare(&self, member: &str, provider: ChatProvider) -> io::Result<PathBuf> {
        let dir = self.dir(member, provider);
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&dir)?;
        Ok(dir)
    }

    /// Asks the CLI itself, which makes no request to a model. Its output
    /// can hold part of a key or an e-mail address, so it is not logged.
    async fn ask(&self, member: &str, provider: ChatProvider) -> ChatLogin {
        let Ok(home) = self.home(member, provider) else {
            return ChatLogin::None;
        };
        let args: &[&str] = match provider {
            ChatProvider::Codex => &[
                "login",
                "status",
                "-c",
                "cli_auth_credentials_store=\"file\"",
            ],
            ChatProvider::Claude => &["auth", "status", "--json"],
        };
        let output = home
            .command(self.program(provider))
            .args(args)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output();
        match tokio::time::timeout(CLI_TIMEOUT, output).await {
            Ok(Ok(output)) => match provider {
                ChatProvider::Codex => {
                    let mut text = output.stdout;
                    text.extend(output.stderr);
                    codex_login(output.status.success(), &String::from_utf8_lossy(&text))
                }
                ChatProvider::Claude => claude_login(&output.stdout),
            },
            _ => ChatLogin::None,
        }
    }
}

/// Anything signed in that is not clearly an API key counts as a personal
/// subscription: the careful side to be wrong on.
fn codex_login(ok: bool, text: &str) -> ChatLogin {
    if !ok || !text.contains("Logged in") {
        ChatLogin::None
    } else if text.contains("API key") {
        ChatLogin::ApiKey
    } else {
        ChatLogin::Subscription
    }
}

fn claude_login(json: &[u8]) -> ChatLogin {
    let Ok(status) = serde_json::from_slice::<serde_json::Value>(json) else {
        return ChatLogin::None;
    };
    if status["loggedIn"] != true {
        return ChatLogin::None;
    }
    match status["authMethod"].as_str() {
        Some("api_key" | "api_key_helper") => ChatLogin::ApiKey,
        _ => ChatLogin::Subscription,
    }
}

fn write_private(path: &Path, text: &str) -> io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)?.write_all(text.as_bytes())
}

impl Credentials for CredentialHomes {
    fn home(&self, member: &str, provider: ChatProvider) -> io::Result<Home> {
        let dir = self.prepare(member, provider)?;
        let mut home = Home {
            remove_env: self.remove_env.clone(),
            ..Home::default()
        };
        match provider {
            ChatProvider::Codex => home.env.push(("CODEX_HOME".into(), dir.into())),
            ChatProvider::Claude => {
                match std::fs::read_to_string(dir.join(CLAUDE_KEY_FILE)) {
                    Ok(key) => {
                        home.env
                            .push(("ANTHROPIC_API_KEY".into(), key.clone().into()));
                        home.secrets.push(key);
                    }
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e),
                }
                home.env.push(("CLAUDE_CONFIG_DIR".into(), dir.into()));
            }
        }
        Ok(home)
    }

    fn login<'a>(&'a self, member: &'a str, provider: ChatProvider) -> BoxFuture<'a, ChatLogin> {
        Box::pin(async move {
            let dir = self.dir(member, provider);
            if !dir.is_dir() {
                return ChatLogin::None;
            }
            if provider == ChatProvider::Claude && dir.join(CLAUDE_KEY_FILE).is_file() {
                return ChatLogin::ApiKey;
            }
            let known = self.logins().get(&dir).copied();
            if let Some((login, at)) = known
                && at.elapsed() < LOGIN_CACHE
            {
                return login;
            }
            let login = self.ask(member, provider).await;
            // "Nobody" is not kept: the member may be signing in right now.
            if login != ChatLogin::None {
                self.logins().insert(dir, (login, Instant::now()));
            }
            login
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn homes(root: &Path) -> CredentialHomes {
        CredentialHomes::new(
            root,
            Programs {
                codex: "codex-not-here".into(),
                claude: "claude-not-here".into(),
            },
        )
    }

    fn folder(home: &Home, name: &str) -> PathBuf {
        home.env
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| PathBuf::from(v))
            .unwrap()
    }

    #[test]
    fn every_member_has_a_home_of_their_own_inside_the_root() {
        let root = tempfile::tempdir().unwrap();
        let homes = homes(root.path());
        let mut seen = std::collections::HashSet::new();
        for member in ["ann", "bea", "../bea", "bea/../ann", ""] {
            for (provider, name) in [
                (ChatProvider::Codex, "CODEX_HOME"),
                (ChatProvider::Claude, "CLAUDE_CONFIG_DIR"),
            ] {
                let dir = folder(&homes.home(member, provider).unwrap(), name);
                assert!(dir.starts_with(root.path()));
                assert!(!dir.components().any(|c| c.as_os_str() == ".."));
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let mode = std::fs::metadata(&dir).unwrap().permissions().mode();
                    assert_eq!(mode & 0o777, 0o700);
                }
                assert!(seen.insert(dir));
            }
        }
    }

    #[tokio::test]
    async fn an_api_key_reaches_its_owner_only_and_is_never_printed() {
        let root = tempfile::tempdir().unwrap();
        let homes = homes(root.path());
        let key = "sk-ant-of-ann-0123456789";
        homes
            .set_api_key("ann", ChatProvider::Claude, &format!(" {key}\n"))
            .await
            .unwrap();
        let ann = homes.home("ann", ChatProvider::Claude).unwrap();
        assert!(ann.env.contains(&("ANTHROPIC_API_KEY".into(), key.into())));
        assert!(!format!("{ann:?}").contains("ann-0123"));
        assert_eq!(
            homes.login("ann", ChatProvider::Claude).await,
            ChatLogin::ApiKey
        );
        let bea = homes.home("bea", ChatProvider::Claude).unwrap();
        assert!(bea.env.iter().all(|(k, _)| k != "ANTHROPIC_API_KEY"));
        assert_eq!(
            homes.login("bea", ChatProvider::Claude).await,
            ChatLogin::None
        );
        homes.forget("ann").unwrap();
        homes.forget("ann").unwrap();
        let ann = homes.home("ann", ChatProvider::Claude).unwrap();
        assert!(ann.secrets.is_empty());
    }

    #[test]
    fn the_hubs_own_logins_do_not_reach_agents() {
        for name in [
            "ANTHROPIC_API_KEY",
            "anthropic_auth_token",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "CLAUDECODE",
            "CLAUDE_CONFIG_DIR",
            "OPENAI_API_KEY",
            "CODEX_HOME",
            "CODEX_ACCESS_TOKEN",
            "RIG_HOME",
            "ORCA_TOKEN",
        ] {
            assert!(removed(name, &["ORCA_*".to_owned()]), "{name}");
        }
        for name in ["PATH", "HOME", "LANG", "CLAUDE_CODE_GIT_BASH_PATH", "É"] {
            assert!(!removed(name, &[]), "{name}");
        }
    }

    #[test]
    fn logins_are_read_from_what_the_clis_say() {
        // Codex 0.157.1 and Claude Code 2.1.358.
        assert_eq!(codex_login(false, "Not logged in\n"), ChatLogin::None);
        assert_eq!(
            codex_login(true, "Logged in using an API key - sk-***ab"),
            ChatLogin::ApiKey
        );
        assert_eq!(
            codex_login(true, "Logged in using ChatGPT"),
            ChatLogin::Subscription
        );
        assert_eq!(
            claude_login(br#"{"loggedIn":false,"authMethod":"none"}"#),
            ChatLogin::None
        );
        assert_eq!(
            claude_login(br#"{"loggedIn":true,"authMethod":"api_key"}"#),
            ChatLogin::ApiKey
        );
        assert_eq!(
            claude_login(br#"{"loggedIn":true,"authMethod":"something new"}"#),
            ChatLogin::Subscription
        );
        assert_eq!(claude_login(b"oops"), ChatLogin::None);
    }

    #[test]
    fn signing_in_is_the_clis_own_flow_in_the_members_home() {
        let root = tempfile::tempdir().unwrap();
        let homes = homes(root.path());
        let ann = homes.login_command("ann", ChatProvider::Claude).unwrap();
        assert_eq!(ann.args, ["auth", "login"]);
        assert!(ann.env.iter().any(|(k, _)| k == "CLAUDE_CONFIG_DIR"));
        assert!(ann.remove_env.contains(&"ANTHROPIC_*".to_owned()));
        let bea = homes.login_command("bea", ChatProvider::Claude).unwrap();
        assert_ne!(ann.env, bea.env);
    }
}
