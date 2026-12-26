//! `rig hub`: this Linux server as an organization's hub
//! (docs/decisions/029-self-hosting.md).
//!
//! Run as root, it writes one systemd system unit. The unit's text is in
//! `rig_core::service::hub`; the calls to the system go through [`System`],
//! as in `rig service`, so the tests change nothing.
//!
//! The members' agents run as the hub's user, so root touches nothing inside
//! that user's folder itself, where a link could lead it anywhere: it does
//! so as that user ([`Manager::as_user`]).

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, bail};
use clap::Subcommand;
use rig_core::service::hub::{self, Hub, MARKER, UNIT};
use rig_core::service::systemd;
use rig_core::{Config, config};

use crate::backup;
use crate::service::{PATIENCE, Ran, Real, STEP, System, check_version, remove};

/// The same script people install rig with.
const INSTALLER: &str = include_str!("../../../scripts/install.sh");
const BACKUPS: &str = "/var/backups/rig";

#[derive(Debug, Subcommand)]
pub enum HubCommand {
    /// Set up rigd as a system service that starts at boot, and start it.
    ///
    /// Run it as root on a Linux server with systemd. It makes a user and a
    /// folder for the hub, and changes no firewall: it says what to open.
    /// Safe to repeat; it never restarts a hub that runs.
    Install {
        /// The address people will open, such as https://rig.example.com. A
        /// reverse proxy on this server answers it (docs/SELF-HOSTING.md).
        #[arg(long, value_name = "URL")]
        url: Option<String>,
        /// The folder for everything the hub keeps [default: /var/lib/rig].
        #[arg(long, value_name = "FOLDER")]
        data: Option<String>,
        /// The user the hub and its agents run as; made if missing
        /// [default: rig].
        #[arg(long)]
        user: Option<String>,
    },
    /// Show whether the hub runs, its version, and where things are.
    Status,
    /// Back up, install the newest rig and rigd, and restart the hub. Stops
    /// its agents.
    #[command(disable_version_flag = true)]
    Upgrade {
        /// This version, such as 0.1.0, instead of the newest; an older one
        /// goes back.
        #[arg(long)]
        version: Option<String>,
        /// The newest release, pre-releases included.
        #[arg(long)]
        pre: bool,
        /// Take the archives from this folder instead of GitHub.
        #[arg(long, value_name = "FOLDER")]
        from: Option<PathBuf>,
    },
    /// Stop the hub and remove its service. Its data, user and programs
    /// are kept.
    Uninstall,
    /// Back up the hub while it runs (see `rig backup`).
    Backup {
        /// The file to write [default: a new one in /var/backups/rig].
        file: Option<PathBuf>,
    },
    /// Stop the hub, put a backup back, and start it. What is replaced is
    /// kept in the rig home.
    Restore { file: PathBuf },
    /// Run a rig command as the hub, such as `rig hub exec status`.
    Exec {
        #[arg(
            required = true,
            trailing_var_arg = true,
            allow_hyphen_values = true,
            value_name = "COMMAND"
        )]
        args: Vec<String>,
    },
    /// Print a first config.toml, for container images.
    #[command(hide = true)]
    Config {
        #[arg(long, value_name = "URL")]
        url: Option<String>,
        #[arg(long)]
        container: bool,
    },
}

pub fn run(command: HubCommand) -> anyhow::Result<()> {
    if let HubCommand::Config { url, container } = &command {
        let url = url.as_deref().map(check_url).transpose()?;
        print!("{}", first_config(url.as_deref(), *container));
        return Ok(());
    }
    if std::env::consts::OS != "linux" {
        bail!(
            "a hub runs on a Linux server with systemd, or in a container on any system \
             (docs/SELF-HOSTING.md); `rig service install` starts rigd at login here"
        );
    }
    let manager = Manager {
        system: &Real,
        units: PathBuf::from("/etc/systemd/system"),
        bin: PathBuf::from("/usr/local/bin"),
        booted: PathBuf::from("/run/systemd/system"),
        backups: PathBuf::from(BACKUPS),
    };
    let lines = match command {
        HubCommand::Install { url, data, user } => {
            let url = url.as_deref().map(check_url).transpose()?;
            let rig = std::env::current_exe().context("cannot find this rig")?;
            manager.install(&rig, url.as_deref(), data.as_deref(), user.as_deref())?
        }
        HubCommand::Status => manager.status()?,
        HubCommand::Upgrade { version, pre, from } => {
            let mut options = Vec::new();
            if let Some(version) = version {
                options.extend(["--version".to_owned(), version]);
            }
            if pre {
                options.push("--pre".to_owned());
            }
            if let Some(from) = from {
                options.extend(["--from".to_owned(), path_text(&from)?]);
            }
            manager.upgrade(&options)?
        }
        HubCommand::Uninstall => manager.uninstall()?,
        HubCommand::Backup { file } => manager.backup(file)?,
        HubCommand::Restore { file } => manager.restore(&file)?,
        HubCommand::Exec { args } => {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let hub = manager.required()?;
            std::process::exit(manager.rig(&hub, &args, None, None)?);
        }
        HubCommand::Config { .. } => unreachable!("handled above"),
    };
    for line in lines {
        println!("{line}");
    }
    Ok(())
}

fn check_url(url: &str) -> anyhow::Result<String> {
    hub::public_url(url)
        .with_context(|| format!("`{url}` is not an address like https://rig.example.com"))
}

/// Whether this rig, and so the rigd of the same version, has the `[hub]`
/// settings: rigd refuses a config with names it does not know.
fn first_config(url: Option<&str>, container: bool) -> String {
    let text = hub::config(url, container, true);
    if Config::parse(&text).is_ok() {
        text
    } else {
        hub::config(url, container, false)
    }
}

fn path_text(path: &Path) -> anyhow::Result<String> {
    let path = std::path::absolute(path)?;
    let text = path.to_str().context("the path is not valid Unicode")?;
    Ok(text.to_owned())
}

/// What `rig hub` needs besides [`System`]: a program that shares this
/// terminal, or reads and writes files too large to hold.
trait Terminal: System {
    /// Runs a program to its end; its exit code. Without `input` or
    /// `output` it has this program's.
    fn stream(
        &self,
        dir: &Path,
        args: &[&str],
        input: Option<File>,
        output: Option<File>,
    ) -> io::Result<i32>;
}

impl Terminal for Real {
    fn stream(
        &self,
        dir: &Path,
        args: &[&str],
        input: Option<File>,
        output: Option<File>,
    ) -> io::Result<i32> {
        let mut command = Command::new(args[0]);
        command.args(&args[1..]).current_dir(dir);
        if let Some(input) = input {
            command.stdin(input);
        }
        if let Some(output) = output {
            command.stdout(output);
        }
        Ok(command.status()?.code().unwrap_or(1))
    }
}

struct Manager<'a> {
    system: &'a dyn Terminal,
    /// Where system units go.
    units: PathBuf,
    /// Where rig and rigd go: only root may write there.
    bin: PathBuf,
    /// There when systemd runs this machine.
    booted: PathBuf,
    backups: PathBuf,
}

type Lines = Vec<String>;

impl Manager<'_> {
    fn unit(&self) -> PathBuf {
        self.units.join(UNIT)
    }

    fn installed(&self) -> anyhow::Result<Option<String>> {
        let unit = self.unit();
        let text = match std::fs::read_to_string(&unit) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e).with_context(|| format!("cannot read {}", unit.display())),
        };
        if !text.contains(MARKER) {
            bail!(
                "{} was not made by rig, so rig leaves it alone; move it away first",
                unit.display()
            );
        }
        Ok(Some(text))
    }

    /// The hub that is set up here, for commands that need one.
    fn required(&self) -> anyhow::Result<Hub> {
        self.require_root()?;
        let text = self
            .installed()?
            .context("there is no hub here; `rig hub install` sets one up")?;
        Hub::parse(&text)
            .context("the hub's unit was changed by hand; `rig hub install` writes it again")
    }

    fn require_root(&self) -> anyhow::Result<()> {
        if self.must("id", &["-u"])?.stdout.trim() != "0" {
            bail!("this needs root: put `sudo` before it");
        }
        Ok(())
    }

    fn install(
        &self,
        rig: &Path,
        url: Option<&str>,
        data: Option<&str>,
        user: Option<&str>,
    ) -> anyhow::Result<Lines> {
        // Everything that can be refused, before anything is changed.
        if !self.booted.is_dir() {
            bail!(
                "systemd does not run this system (a container, WSL, or another init system); \
                 docs/SELF-HOSTING.md shows how to run the hub with Docker"
            );
        }
        self.require_root()?;
        let before = self.installed()?;
        let old = before.as_deref().and_then(Hub::parse);
        let old_or = |given: Option<&str>, old: Option<&String>, default: &str| {
            given
                .map(str::to_owned)
                .or_else(|| old.cloned())
                .unwrap_or_else(|| default.to_owned())
        };
        let user = old_or(user, old.as_ref().map(|h| &h.user), hub::USER);
        let data = old_or(data, old.as_ref().map(|h| &h.data), hub::DATA);
        if let Some(old) = &old
            && (old.user != user || old.data != data)
        {
            bail!(
                "this hub runs as `{}` in {}; to move it: `rig hub backup`, `rig hub uninstall`, \
                 install it again, `rig hub restore`",
                old.user,
                old.data
            );
        }
        if !hub::check_user(&user) || user == "root" {
            bail!("`{user}` cannot be the hub's user");
        }
        if let Some(why) = hub::check_data(&data) {
            bail!("{data} cannot hold the hub's data: {why}");
        }
        let rigd = rig.with_file_name("rigd");
        if !rigd.is_file() {
            bail!(
                "{} is missing; install rig and rigd together",
                rigd.display()
            );
        }
        check_version(self.system, &rigd)?;
        self.require_own_programs(rig)?;
        self.require_own_user(&user, &data)?;

        self.place_programs(rig)?;
        let shell = ["/bin/bash", "/bin/sh"]
            .into_iter()
            .find(|shell| Path::new(shell).exists())
            .unwrap_or("/bin/sh");
        let hub = Hub::new(&path_text(&self.bin.join("rigd"))?, &user, &data, shell);
        systemd::check_program(&hub.def)?;
        self.make_user_and_folder(&hub)?;
        let config_note = self.write_config(&hub, url)?;

        let text = hub.unit();
        let changed = before.as_deref() != Some(text.as_str());
        if changed {
            write_public(&self.unit(), &text)
                .with_context(|| format!("cannot write {}", self.unit().display()))?;
        }
        self.must("systemctl", &["daemon-reload"])?;
        self.must("systemctl", &["enable", UNIT])?;

        let port = self.port(&hub);
        let mut lines = vec![
            format!("The hub starts at boot ({}).", self.unit().display()),
            format!("  user      {user}"),
            format!("  data      {data}"),
            format!("  settings  {}", config_file(&hub)),
            "  log       journalctl -u rig-hub".to_owned(),
        ];
        lines.extend(config_note);
        if self.running() {
            let stale = self.runs_old_program();
            lines.push(if changed || stale {
                "It is running with its old program or settings. To switch, which stops its \
                 agents: `sudo systemctl restart rig-hub`."
                    .to_owned()
            } else {
                "It is already running; nothing changed.".to_owned()
            });
        } else if self.system.port_answers(port) {
            lines.push(format!(
                "It was not started: another program, probably a rigd started by hand, has port \
                 {port}. Stop that, then: `sudo systemctl start rig-hub`."
            ));
        } else {
            lines.push(self.start(&hub)?);
        }
        lines.extend(self.firewall_hints());
        Ok(lines)
    }

    /// R's installation manager and a Debian package have a `rig` too.
    fn require_own_programs(&self, rig: &Path) -> anyhow::Result<()> {
        let there = self.bin.join("rig");
        if !there.exists() || same_file(rig, &there) {
            return Ok(());
        }
        let theirs = self
            .system
            .run(&there.to_string_lossy(), &["--version"])
            .is_ok_and(|ran| {
                ran.stdout
                    .strip_prefix("rig ")
                    .is_some_and(|v| v.starts_with(|c: char| c.is_ascii_digit()))
            });
        if !theirs {
            bail!(
                "{} is another program with the same name; move it away first",
                there.display()
            );
        }
        Ok(())
    }

    /// The hub's user cannot see /root or /home, and must not be able to
    /// change the programs, so they go where only root writes.
    fn place_programs(&self, rig: &Path) -> anyhow::Result<()> {
        if same_file(rig, &self.bin.join("rig")) {
            return Ok(());
        }
        for name in ["rigd", "rig"] {
            let (from, to) = (path_text(&rig.with_file_name(name))?, self.bin.join(name));
            let new = path_text(&self.bin.join(format!(".{name}.new")))?;
            // Renamed into place: a program that runs cannot be written to.
            self.must("install", &["-m", "0755", &from, &new])?;
            std::fs::rename(&new, &to).with_context(|| format!("cannot write {}", to.display()))?;
        }
        Ok(())
    }

    /// Fails when the user's name or the folder is someone else's.
    fn require_own_user(&self, user: &str, data: &str) -> anyhow::Result<()> {
        let entry = self.call("getent", &["passwd", user])?;
        if entry.ok {
            let home = entry.stdout.trim().split(':').nth(5).unwrap_or_default();
            if home != data {
                bail!(
                    "there is a user `{user}` already, with home {home}; choose another name \
                     with --user"
                );
            }
        }
        if Path::new(data).exists() {
            let owner = self.must("stat", &["-c", "%U %F", data])?;
            if owner.stdout.trim() != format!("{user} directory") {
                bail!("{data} exists and is not a folder of `{user}`; choose another with --data");
            }
        }
        Ok(())
    }

    fn make_user_and_folder(&self, hub: &Hub) -> anyhow::Result<()> {
        let (user, data) = (hub.user.as_str(), hub.data.as_str());
        if !self.call("getent", &["passwd", user])?.ok {
            self.must(
                "useradd",
                &[
                    "--system",
                    "--user-group",
                    "--no-create-home",
                    "--home-dir",
                    data,
                    "--shell",
                    "/usr/sbin/nologin",
                    "--comment",
                    "rig hub",
                    user,
                ],
            )?;
        }
        if !Path::new(data).exists() {
            self.must(
                "install",
                &["-d", "-m", "0700", "-o", user, "-g", user, data],
            )?;
        }
        self.as_user(hub, &["mkdir", "-p", "-m", "0700", &hub::rig_home(data)])?;
        Ok(())
    }

    /// Writes the first config, or again one that nobody changed.
    fn write_config(&self, hub: &Hub, url: Option<&str>) -> anyhow::Result<Lines> {
        let file = config_file(hub);
        let there = self.call_as_user(hub, &["test", "-e", &file])?.ok;
        let mut url = url.map(str::to_owned);
        if there {
            let text = self.as_user(hub, &["cat", &file])?.stdout;
            let Some(old) = hub::untouched(&text) else {
                return Ok(url
                    .map(|url| {
                        format!(
                            "You changed {file}, so it was left alone; set \
                             `public_url = \"{url}\"` under [hub] yourself."
                        )
                    })
                    .into_iter()
                    .collect());
            };
            url = url.or(old);
            if text == first_config(url.as_deref(), false) {
                return Ok(self.config_notes(url.as_deref()));
            }
        }
        let text = first_config(url.as_deref(), false);
        let script = "umask 077; printf %s \"$2\" > \"$1.new\" && mv \"$1.new\" \"$1\"";
        self.as_user(hub, &["sh", "-c", script, "sh", &file, &text])?;
        let mut notes = self.config_notes(url.as_deref());
        if there && self.running() {
            notes.push("Its settings changed: `sudo systemctl restart rig-hub`.".to_owned());
        }
        Ok(notes)
    }

    fn config_notes(&self, url: Option<&str>) -> Lines {
        let text = first_config(url, false);
        let mut notes = Vec::new();
        if text == hub::config(url, false, false) {
            notes.push(
                "This version of rig has no organizations yet: it runs rigd as a service, and \
                 a later `rig hub upgrade` turns the hub on."
                    .to_owned(),
            );
        }
        match url {
            Some(url) => notes.push(format!(
                "  address   {url} (point your reverse proxy at 127.0.0.1:{})",
                hub::PEOPLE_PORT
            )),
            None => notes.push(
                "No domain yet, which browsers need: `sudo rig hub install --url https://...`. \
                 Computers can join without one: set `node_address` in the settings."
                    .to_owned(),
            ),
        }
        notes
    }

    fn port(&self, hub: &Hub) -> u16 {
        // As the user, so that a link there cannot show root other files.
        self.call_as_user(hub, &["cat", &config_file(hub)])
            .ok()
            .filter(|ran| ran.ok)
            .and_then(|ran| Config::parse(&ran.stdout).ok())
            .unwrap_or_default()
            .daemon
            .port
    }

    /// (Re)starts the hub and waits until it answers.
    fn start(&self, hub: &Hub) -> anyhow::Result<String> {
        self.must("systemctl", &["restart", UNIT])?;
        let port = self.port(hub);
        let mut waited = std::time::Duration::ZERO;
        while !self.system.port_answers(port) {
            if waited >= PATIENCE {
                bail!(
                    "the hub was started but does not answer on port {port}; see why with \
                     `journalctl -u rig-hub -n 50`"
                );
            }
            self.system.sleep(STEP);
            waited += STEP;
        }
        Ok(format!("It is running (port {port}, this server only)."))
    }

    /// What to open. Only reads the firewalls' state.
    fn firewall_hints(&self) -> Lines {
        let says = |program: &str, args: &[&str], text: &str| {
            self.system
                .run(program, args)
                .is_ok_and(|ran| ran.ok && ran.stdout.contains(text))
        };
        let mut lines = vec![
            "Open to the internet: TCP 7421 (members' machines) and TCP 443 (your reverse \
             proxy). Nothing was changed; to do it:"
                .to_owned(),
        ];
        if says("ufw", &["status"], "Status: active") {
            lines.push("  sudo ufw allow 7421/tcp && sudo ufw allow 443/tcp".to_owned());
        } else if says("firewall-cmd", &["--state"], "running") {
            lines.push(
                "  sudo firewall-cmd --permanent --add-port=7421/tcp --add-port=443/tcp && \
                 sudo firewall-cmd --reload"
                    .to_owned(),
            );
        } else {
            lines.push(
                "  no ufw or firewalld is active here; other rules (nftables, iptables) may be"
                    .to_owned(),
            );
        }
        lines.push("  and in your provider's own firewall or security group, if it has one".into());
        lines
    }

    fn status(&self) -> anyhow::Result<Lines> {
        let Some(text) = self.installed()? else {
            return Ok(vec![
                "There is no hub here; `sudo rig hub install` sets one up.".to_owned(),
            ]);
        };
        let Some(hub) = Hub::parse(&text) else {
            return Ok(vec![format!(
                "{} was changed by hand, so rig cannot read it; `sudo rig hub install` writes it \
                 again.",
                self.unit().display()
            )]);
        };
        let state = self.call("systemctl", &["is-active", UNIT])?;
        let enabled = self.call("systemctl", &["is-enabled", UNIT])?.ok;
        let version = self
            .system
            .run(&hub.def.rigd, &["--version"])
            .ok()
            .filter(|ran| ran.ok);
        let mut lines = vec![
            format!("service   {}", state.stdout.trim()),
            format!(
                "program   {} ({})",
                hub.def.rigd,
                version
                    .as_ref()
                    .map_or("missing or broken", |ran| ran.stdout.trim())
            ),
            format!("user      {}", hub.user),
            format!("data      {}", hub.data),
            format!("settings  {}", config_file(&hub)),
            "log       journalctl -u rig-hub".to_owned(),
        ];
        if !enabled {
            lines.push("It does not start at boot: `sudo rig hub install` mends that.".to_owned());
        }
        if version.is_none() {
            lines.push("Install rig again, then run `sudo rig hub install`.".to_owned());
        }
        // The rest is in the hub's own folder, closed to others.
        if self.require_root().is_err() {
            lines.push("(more with sudo)".to_owned());
            return Ok(lines);
        }
        let port = self.port(&hub);
        let answers = self.system.port_answers(port);
        lines.insert(
            1,
            format!(
                "port      {port}, {}",
                if answers {
                    "answering"
                } else {
                    "nothing answers"
                }
            ),
        );
        if state.ok && self.runs_old_program() {
            lines.push(
                "The program was replaced since it started: `sudo systemctl restart rig-hub` \
                 switches to the new one, and stops its agents."
                    .to_owned(),
            );
        }
        Ok(lines)
    }

    fn upgrade(&self, options: &[String]) -> anyhow::Result<Lines> {
        let hub = self.required()?;
        let old = self.version(&hub)?;
        let was_stale = self.running() && self.runs_old_program();
        // A new version may change its database for good.
        let saved = self.save(&hub, None)?;

        let bin = path_text(&self.bin)?;
        let mut args = vec!["env", "RIG_NO_HINTS=1", "sh", "-c", INSTALLER, "install.sh"];
        args.extend(["--dir", &bin]);
        args.extend(options.iter().map(String::as_str));
        if self.system.stream(Path::new("/"), &args, None, None)? != 0 {
            bail!("rig was not upgraded; the hub was left as it is");
        }
        let new = self.version(&hub)?;
        if new == old && !was_stale && self.running() {
            return Ok(vec![format!("The hub already runs {new}; it goes on.")]);
        }
        let back = format!(
            "To go back: `sudo rig hub upgrade --version {old}`, then `sudo rig hub restore {}`.",
            saved.display()
        );
        // The new rig knows what its unit and settings look like.
        let rig = path_text(&self.bin.join("rig"))?;
        let code = self
            .system
            .stream(Path::new("/"), &[&rig, "hub", "install"], None, None)?;
        if code != 0 {
            bail!("rig {new} is installed, but could not set up the hub. {back}");
        }
        let started = self.start(&hub).with_context(|| back.clone())?;
        Ok(vec![
            format!("The hub went from {old} to {new}. {started}"),
            back,
        ])
    }

    fn version(&self, hub: &Hub) -> anyhow::Result<String> {
        let ran = self.must(&hub.def.rigd, &["--version"])?;
        Ok(ran.stdout.trim().trim_start_matches("rigd ").to_owned())
    }

    fn uninstall(&self) -> anyhow::Result<Lines> {
        self.require_root()?;
        let Some(text) = self.installed()? else {
            return Ok(vec!["There is no hub here.".to_owned()]);
        };
        self.must("systemctl", &["disable", "--now", UNIT])?;
        remove(&self.unit())?;
        self.must("systemctl", &["daemon-reload"])?;
        let mut lines = vec!["The hub was stopped, and its service removed.".to_owned()];
        if let Some(hub) = Hub::parse(&text) {
            lines.push(format!(
                "Kept: {data}, with everything in it. `sudo rig hub install{data_option}{user_option}` \
                 goes on with it.",
                data = hub.data,
                data_option = option("data", &hub.data, hub::DATA),
                user_option = option("user", &hub.user, hub::USER),
            ));
            lines.push(format!(
                "To delete it for good: sudo userdel {} && sudo rm -rf {}",
                hub.user, hub.data
            ));
        }
        let unit = self.unit();
        let own = unit.with_extension("service.d");
        if own.exists() {
            lines.push(format!("Your own settings stay in {}.", own.display()));
        }
        lines.push("Close the ports you opened for it (TCP 7421 and 443).".to_owned());
        Ok(lines)
    }

    fn backup(&self, file: Option<PathBuf>) -> anyhow::Result<Lines> {
        let hub = self.required()?;
        self.save(&hub, file)?;
        Ok(vec![
            "Copy it to another machine: a backup on the same disk is lost with it.".to_owned(),
        ])
    }

    /// Writes a backup to `file`, else to a new one with the others.
    fn save(&self, hub: &Hub, file: Option<PathBuf>) -> anyhow::Result<PathBuf> {
        let file = match file {
            Some(file) => std::path::absolute(file)?,
            None => {
                let dir = path_text(&self.backups)?;
                self.must("install", &["-d", "-m", "0700", &dir])?;
                self.backups.join(backup::file_name())
            }
        };
        backup::write_whole(&file, |out| {
            let code = self.rig(hub, &["backup", "--output", "-"], None, Some(out))?;
            if code != 0 {
                bail!("`rig backup` failed");
            }
            Ok(())
        })?;
        Ok(file)
    }

    fn restore(&self, file: &Path) -> anyhow::Result<Lines> {
        let hub = self.required()?;
        let input = File::open(file).with_context(|| format!("cannot open {}", file.display()))?;
        self.must("systemctl", &["stop", UNIT])?;
        let code = self.rig(&hub, &["restore", "-"], Some(input), None);
        // Also after a failure, which leaves what was there.
        let started = self.start(&hub);
        if code? != 0 {
            started?;
            bail!("nothing was restored; the hub runs as before");
        }
        Ok(vec![started?])
    }

    /// Runs the installed rig as the hub's user, on this terminal.
    fn rig(
        &self,
        hub: &Hub,
        args: &[&str],
        input: Option<File>,
        output: Option<File>,
    ) -> anyhow::Result<i32> {
        let rig = path_text(&self.bin.join("rig"))?;
        // Nothing of root's environment, and what the service has.
        let mut set = vec![format!("HOME={}", hub.data)];
        set.extend(
            hub.def
                .env
                .iter()
                .map(|(name, value)| format!("{name}={value}")),
        );
        if let Ok(term) = std::env::var("TERM") {
            set.push(format!("TERM={term}"));
        }
        let mut words = vec!["runuser", "-u", &hub.user, "--", "env", "-i"];
        words.extend(set.iter().map(String::as_str));
        words.push(&rig);
        words.extend(args);
        self.system
            .stream(Path::new(&hub.data), &words, input, output)
            .context("cannot run runuser")
    }

    /// Runs a program as the hub's user, failing when it does.
    fn as_user(&self, hub: &Hub, args: &[&str]) -> anyhow::Result<Ran> {
        let ran = self.call_as_user(hub, args)?;
        if !ran.ok {
            bail!("{} as {} failed: {}", args[0], hub.user, ran.complaint());
        }
        Ok(ran)
    }

    fn call_as_user(&self, hub: &Hub, args: &[&str]) -> anyhow::Result<Ran> {
        let mut words = vec!["-u", hub.user.as_str(), "--"];
        words.extend(args);
        self.call("runuser", &words)
    }

    fn running(&self) -> bool {
        self.system
            .run("systemctl", &["is-active", UNIT])
            .is_ok_and(|ran| ran.ok)
    }

    /// Whether the hub's program was replaced since it started.
    fn runs_old_program(&self) -> bool {
        let pid = self.system.run(
            "systemctl",
            &["show", "--property=MainPID", "--value", UNIT],
        );
        pid.is_ok_and(|pid| {
            self.system
                .run("readlink", &[&format!("/proc/{}/exe", pid.stdout.trim())])
                .is_ok_and(|ran| ran.stdout.trim().ends_with(" (deleted)"))
        })
    }

    fn call(&self, program: &str, args: &[&str]) -> anyhow::Result<Ran> {
        self.system
            .run(program, args)
            .with_context(|| format!("cannot run {program}"))
    }

    fn must(&self, program: &str, args: &[&str]) -> anyhow::Result<Ran> {
        let ran = self.call(program, args)?;
        if !ran.ok {
            bail!("{program} {} failed: {}", args.join(" "), ran.complaint());
        }
        Ok(ran)
    }
}

fn config_file(hub: &Hub) -> String {
    format!("{}/{}", hub::rig_home(&hub.data), config::CONFIG_FILE)
}

/// ` --name value`, unless it is the default.
fn option(name: &str, value: &str, default: &str) -> String {
    if value == default {
        String::new()
    } else {
        format!(" --{name} {value}")
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// Replaces a unit in one step. Everyone may read it; it holds no secrets.
fn write_public(file: &Path, text: &str) -> io::Result<()> {
    let new = file.with_extension("service.new");
    remove(&new)?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o644);
    io::Write::write_all(&mut options.open(&new)?, text.as_bytes())?;
    std::fs::rename(&new, file)
}

// The hub is only for Linux, and these paths are not ones of Windows.
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::io::{Read, Write};
    use std::time::Duration;

    const NOW: &str = env!("CARGO_PKG_VERSION");
    /// Not there on any machine that runs the tests.
    const DATA: &str = "/srv/rig-test-not-there";

    /// A server that answers as the real tools do.
    #[derive(Default)]
    struct Fake {
        calls: RefCell<Vec<String>>,
        uid: Cell<u32>,
        user_home: RefCell<Option<String>>,
        config: RefCell<Option<String>>,
        running: Cell<bool>,
        enabled: Cell<bool>,
        stale: Cell<bool>,
        by_hand: Cell<bool>,
        /// The hub starts, but never answers.
        broken: Cell<bool>,
        ufw: Cell<bool>,
        version: RefCell<String>,
        /// What the installer installs; `None`: it fails.
        newest: RefCell<Option<String>>,
        restored: RefCell<Vec<u8>>,
    }

    fn ran(ok: bool, out: &str) -> Ran {
        Ran {
            ok,
            stdout: out.to_owned(),
            stderr: String::new(),
        }
    }

    impl Fake {
        fn as_user(&self, args: &[&str]) -> Ran {
            let config = self.config.borrow().clone();
            match args {
                ["mkdir", ..] => ran(true, ""),
                ["test", "-e", _] => ran(config.is_some(), ""),
                ["cat", _] => ran(config.is_some(), &config.unwrap_or_default()),
                ["sh", "-c", _, "sh", _, text] => {
                    *self.config.borrow_mut() = Some((*text).to_owned());
                    ran(true, "")
                }
                _ => panic!("as the user: {args:?}"),
            }
        }
    }

    impl System for Fake {
        fn run(&self, program: &str, args: &[&str]) -> io::Result<Ran> {
            self.calls
                .borrow_mut()
                .push(format!("{program} {}", args.join(" ")));
            Ok(match (program, args) {
                ("id", _) => ran(true, &format!("{}\n", self.uid.get())),
                ("getent", _) => match &*self.user_home.borrow() {
                    Some(home) => ran(true, &format!("rig:x:998:998::{home}:/x\n")),
                    None => ran(false, ""),
                },
                ("useradd", _) => {
                    *self.user_home.borrow_mut() = Some(DATA.to_owned());
                    ran(true, "")
                }
                ("install", ["-m", _, from, to]) => {
                    std::fs::copy(from, to)?;
                    ran(true, "")
                }
                ("install", ["-d", .., dir]) => {
                    if !dir.starts_with("/srv/") {
                        std::fs::create_dir_all(dir)?;
                    }
                    ran(true, "")
                }
                ("runuser", ["-u", "rig", "--", args @ ..]) => self.as_user(args),
                ("systemctl", ["is-active", _]) => ran(
                    self.running.get(),
                    if self.running.get() {
                        "active\n"
                    } else {
                        "inactive\n"
                    },
                ),
                ("systemctl", ["is-enabled", _]) => ran(self.enabled.get(), ""),
                ("systemctl", ["daemon-reload"]) => ran(true, ""),
                ("systemctl", ["enable", _]) => {
                    self.enabled.set(true);
                    ran(true, "")
                }
                ("systemctl", ["restart", _]) => {
                    self.running.set(true);
                    self.stale.set(false);
                    ran(true, "")
                }
                ("systemctl", ["stop", _]) => {
                    self.running.set(false);
                    ran(true, "")
                }
                ("systemctl", ["disable", "--now", _]) => {
                    self.running.set(false);
                    self.enabled.set(false);
                    ran(true, "")
                }
                ("systemctl", ["show", ..]) => ran(true, "7\n"),
                ("readlink", ["/proc/7/exe"]) if self.stale.get() => {
                    ran(true, "/usr/local/bin/rigd (deleted)\n")
                }
                ("readlink", _) => ran(true, "/usr/local/bin/rigd\n"),
                ("ufw", ["status"]) if self.ufw.get() => ran(true, "Status: active\n"),
                ("ufw", ["status"]) | ("firewall-cmd", ["--state"]) => {
                    return Err(io::ErrorKind::NotFound.into());
                }
                (rigd, ["--version"]) if rigd.ends_with("rigd") => {
                    ran(true, &format!("rigd {}\n", self.version.borrow()))
                }
                (rig, ["--version"]) => ran(true, &std::fs::read_to_string(rig)?),
                _ => panic!("unexpected: {program} {args:?}"),
            })
        }

        fn port_answers(&self, _: u16) -> bool {
            self.by_hand.get() || (self.running.get() && !self.broken.get())
        }

        fn launcher_running(&self, _: &Path) -> bool {
            unreachable!()
        }

        fn sleep(&self, _: Duration) {}
    }

    impl Terminal for Fake {
        fn stream(
            &self,
            _: &Path,
            args: &[&str],
            input: Option<File>,
            output: Option<File>,
        ) -> io::Result<i32> {
            let shown: Vec<_> = args.iter().filter(|a| **a != INSTALLER).copied().collect();
            self.calls.borrow_mut().push(shown.join(" "));
            Ok(match args {
                ["runuser", .., "backup", "--output", "-"] => {
                    output.unwrap().write_all(b"a backup")?;
                    0
                }
                ["runuser", .., "restore", "-"] => {
                    assert!(!self.running.get(), "restored under a running hub");
                    input
                        .unwrap()
                        .read_to_end(&mut self.restored.borrow_mut())?;
                    i32::from(self.restored.borrow().is_empty())
                }
                ["env", "RIG_NO_HINTS=1", "sh", ..] => match &*self.newest.borrow() {
                    Some(version) => {
                        version.clone_into(&mut self.version.borrow_mut());
                        0
                    }
                    None => 1,
                },
                [_, "hub", "install"] => 0,
                _ => panic!("unexpected: {args:?}"),
            })
        }
    }

    struct Setup {
        fake: Fake,
        tmp: tempfile::TempDir,
    }

    impl Setup {
        fn new() -> Self {
            let tmp = tempfile::tempdir().unwrap();
            for dir in ["units", "bin", "booted", "unpacked"] {
                std::fs::create_dir(tmp.path().join(dir)).unwrap();
            }
            for name in ["rig", "rigd"] {
                let text = format!("{name} {NOW}\n");
                std::fs::write(tmp.path().join("unpacked").join(name), text).unwrap();
            }
            let fake = Fake::default();
            NOW.clone_into(&mut fake.version.borrow_mut());
            Self { fake, tmp }
        }

        fn manager(&self) -> Manager<'_> {
            let dir = |name: &str| self.tmp.path().join(name);
            Manager {
                system: &self.fake,
                units: dir("units"),
                bin: dir("bin"),
                booted: dir("booted"),
                backups: dir("backups"),
            }
        }

        fn install(&self, url: Option<&str>) -> anyhow::Result<String> {
            let rig = self.tmp.path().join("unpacked").join("rig");
            let lines = self.manager().install(&rig, url, Some(DATA), None)?;
            Ok(lines.join("\n"))
        }

        fn unit(&self) -> String {
            std::fs::read_to_string(self.manager().unit()).unwrap_or_default()
        }

        fn calls(&self, start: &str) -> usize {
            let calls = self.fake.calls.borrow();
            calls.iter().filter(|c| c.starts_with(start)).count()
        }

        fn status(&self) -> String {
            self.manager().status().unwrap().join("\n")
        }
    }

    #[test]
    fn a_new_server_gets_a_user_a_folder_and_a_service() {
        let s = Setup::new();
        let said = s.install(Some("https://rig.example.com")).unwrap();
        assert!(said.contains("It is running (port 7420"), "{said}");
        assert!(said.contains("https://rig.example.com"), "{said}");
        assert_eq!(s.calls("useradd --system"), 1);
        assert_eq!(
            s.calls(&format!("install -d -m 0700 -o rig -g rig {DATA}")),
            1
        );
        let hub = Hub::parse(&s.unit()).unwrap();
        assert_eq!((hub.user.as_str(), hub.data.as_str()), ("rig", DATA));
        assert_eq!(
            hub.def.rigd,
            s.tmp.path().join("bin/rigd").to_str().unwrap()
        );
        assert!(s.tmp.path().join("bin/rig").is_file());
        let config = s.fake.config.borrow().clone().unwrap();
        assert!(Config::parse(&config).is_ok());
        assert!(config.contains("public_url = \"https://rig.example.com\""));
        let status = s.status();
        assert!(status.contains("service   active"), "{status}");
        assert!(status.contains("7420, answering"), "{status}");
    }

    #[test]
    fn installing_again_changes_and_restarts_nothing() {
        let s = Setup::new();
        s.install(Some("https://a.example")).unwrap();
        let (unit, config) = (s.unit(), s.fake.config.borrow().clone());
        // Without options, from the installed rig: the old choices stay.
        let rig = s.tmp.path().join("bin").join("rig");
        let said = s.manager().install(&rig, None, None, None).unwrap();
        assert!(said.join("\n").contains("nothing changed"), "{said:?}");
        assert_eq!((s.unit(), s.fake.config.borrow().clone()), (unit, config));
        assert_eq!(s.calls("systemctl restart"), 1);
        assert_eq!(s.calls("useradd"), 1);
        s.fake.stale.set(true);
        assert!(s.install(None).unwrap().contains("old program"));
        assert!(s.status().contains("was replaced"));
        assert_eq!(s.calls("systemctl restart"), 1);
    }

    #[test]
    fn settings_changed_by_hand_are_left_alone() {
        let s = Setup::new();
        s.install(None).unwrap();
        let said = s.install(Some("https://a.example")).unwrap();
        assert!(said.contains("Its settings changed"), "{said}");
        let mine = "[daemon]\nport = 7500\n".to_owned();
        *s.fake.config.borrow_mut() = Some(mine.clone());
        let said = s.install(Some("https://b.example")).unwrap();
        assert!(said.contains("left alone"), "{said}");
        assert_eq!(s.fake.config.borrow().as_ref(), Some(&mine));
        assert!(s.status().contains("7500"));
    }

    #[test]
    fn what_cannot_work_is_refused_before_anything_changes() {
        let refused = |change: fn(&Setup), why: &str| {
            let s = Setup::new();
            change(&s);
            let error = s.install(None).unwrap_err().to_string();
            assert!(error.contains(why), "{error}");
            assert_eq!(s.calls("useradd") + s.calls("install"), 0, "{why}");
            assert!(s.fake.config.borrow().is_none());
        };
        refused(|s| s.fake.uid.set(1000), "needs root");
        refused(
            |s| std::fs::remove_dir(s.tmp.path().join("booted")).unwrap(),
            "Docker",
        );
        refused(
            |s| "0.0.1".clone_into(&mut s.fake.version.borrow_mut()),
            "same version",
        );
        refused(
            |s| *s.fake.user_home.borrow_mut() = Some("/home/rig".to_owned()),
            "--user",
        );
        refused(
            |s| {
                let rig = s.tmp.path().join("bin").join("rig");
                std::fs::write(rig, "RIG -- The R Installation Manager\n").unwrap();
            },
            "another program",
        );
        refused(
            |s| std::fs::write(s.tmp.path().join("units").join(UNIT), "mine").unwrap(),
            "not made by rig",
        );
    }

    #[test]
    fn a_port_in_use_and_the_firewall_are_only_reported() {
        let s = Setup::new();
        s.fake.by_hand.set(true);
        s.fake.ufw.set(true);
        let said = s.install(None).unwrap();
        assert!(said.contains("It was not started"), "{said}");
        assert!(said.contains("sudo ufw allow 7421/tcp"), "{said}");
        assert_eq!(s.calls("systemctl restart"), 0);
        assert_eq!((s.calls("ufw"), s.calls("ufw status")), (1, 1));
    }

    #[test]
    fn uninstalling_keeps_the_data_and_says_how_to_go_on() {
        let s = Setup::new();
        s.install(None).unwrap();
        let said = s.manager().uninstall().unwrap().join("\n");
        assert!(said.contains(&format!("--data {DATA}")), "{said}");
        assert!(!s.manager().unit().exists());
        assert!(!s.fake.running.get() && !s.fake.enabled.get());
        assert_eq!(s.calls("userdel") + s.calls("rm"), 0);
        assert!(s.fake.config.borrow().is_some());
        assert_eq!(s.manager().uninstall().unwrap(), ["There is no hub here."]);
        assert!(s.status().contains("no hub here"));
    }

    #[test]
    fn an_upgrade_backs_up_first_and_says_how_to_go_back() {
        let s = Setup::new();
        s.install(None).unwrap();
        *s.fake.newest.borrow_mut() = Some("9.0.0".to_owned());
        let said = s
            .manager()
            .upgrade(&["--pre".to_owned()])
            .unwrap()
            .join("\n");
        assert!(said.contains(&format!("from {NOW} to 9.0.0")), "{said}");
        assert!(said.contains(&format!("--version {NOW}")), "{said}");
        let backups = std::fs::read_dir(s.tmp.path().join("backups")).unwrap();
        assert_eq!(backups.count(), 1);
        assert_eq!(s.calls("systemctl restart"), 2);
        let calls = s.fake.calls.borrow();
        let at = |what: &str| calls.iter().position(|c| c.contains(what)).unwrap();
        assert!(at("backup --output -") < at("--pre"));
        assert!(at("--pre") < at("bin/rig hub install"));
    }

    #[test]
    fn an_upgrade_that_changes_nothing_or_fails_does_not_stop_agents() {
        let s = Setup::new();
        s.install(None).unwrap();
        assert!(s.manager().upgrade(&[]).is_err());
        *s.fake.newest.borrow_mut() = Some(NOW.to_owned());
        // Backups are named by the second.
        std::fs::remove_dir_all(s.tmp.path().join("backups")).unwrap();
        let said = s.manager().upgrade(&[]).unwrap().join("\n");
        assert!(said.contains("goes on"), "{said}");
        assert_eq!(s.calls("systemctl restart"), 1);
    }

    #[test]
    fn a_hub_that_does_not_come_back_is_an_error() {
        let s = Setup::new();
        s.install(None).unwrap();
        s.fake.broken.set(true);
        *s.fake.newest.borrow_mut() = Some("9.0.0".to_owned());
        let error = format!("{:#}", s.manager().upgrade(&[]).unwrap_err());
        assert!(error.contains("To go back"), "{error}");
        assert!(error.contains("journalctl"), "{error}");
    }

    #[test]
    fn a_restore_stops_the_hub_and_starts_it_again() {
        let s = Setup::new();
        s.install(None).unwrap();
        let file = s.tmp.path().join("b.tar.zst");
        s.manager().backup(Some(file.clone())).unwrap();
        s.manager().restore(&file).unwrap();
        assert_eq!(*s.fake.restored.borrow(), b"a backup");
        assert!(s.fake.running.get());
        std::fs::write(&file, "").unwrap();
        s.fake.restored.borrow_mut().clear();
        assert!(s.manager().restore(&file).is_err());
        assert!(s.fake.running.get());
    }
}
