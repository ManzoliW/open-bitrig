//! `rig service`: `rigd` starts at login (docs/decisions/021-start-at-login.md).
//!
//! What the system is told is written by `rig_core::service`; here are the
//! calls to it, behind [`System`] so the tests register nothing.

use std::io;
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{Context, bail};
use clap::Subcommand;
use rig_core::service::{self, Definition, MARKER, launchd, systemd, windows};
use rig_core::{Config, config};

#[derive(Debug, Subcommand)]
pub enum ServiceCommand {
    /// Start rigd at every login, and now unless one is running.
    ///
    /// Needs no administrator rights: a LaunchAgent on macOS, a systemd user
    /// unit on Linux, the user's Run key on Windows. On macOS and Linux it
    /// copies this terminal's PATH and the SDK variables, so run it from a
    /// terminal where your agents work, and again after changing them.
    Install {
        /// macOS: keep the Mac awake while rigd runs, for a build node (as
        /// `caffeinate -i rigd` does).
        #[arg(long)]
        keep_awake: bool,
        /// Also pass on this variable of the current terminal, such as
        /// HTTPS_PROXY. Its value is stored unencrypted in a file only you
        /// can read. Repeatable.
        #[arg(long = "env", value_name = "NAME")]
        env: Vec<String>,
        /// The rigd to start [default: the one next to rig, else on PATH].
        #[arg(long, value_name = "PATH")]
        rigd: Option<PathBuf>,
        /// Linux: start it at boot, before you log in, and keep it running
        /// after you log out (`loginctl enable-linger`, which is for all
        /// your user services).
        #[arg(long)]
        at_boot: bool,
    },
    /// Stop the rigd started at login, with its agents, and start it no
    /// more. Your settings, pairing and logs are kept.
    Uninstall,
    /// Restart it, for a new version or changed settings. Stops its agents.
    Restart,
    /// Show whether rigd starts at login, and whether it runs.
    Status,
}

/// Runs `command`; `config_path` is `--config`, which the service gets too.
pub fn run(
    command: ServiceCommand,
    config: &Config,
    config_path: Option<&Path>,
) -> anyhow::Result<()> {
    let home = std::path::absolute(config::rig_home()?)?;
    let manager = Manager {
        system: &Real,
        os: Os::current()?,
        dir: service_dir()?,
        port: config.daemon.port,
    };
    let lines = match command {
        ServiceCommand::Install {
            keep_awake,
            env,
            rigd,
            at_boot,
        } => {
            if keep_awake && manager.os != Os::Mac {
                bail!("--keep-awake is only for macOS; use this system's power settings");
            }
            if at_boot && manager.os != Os::Linux {
                bail!("--at-boot is only for Linux; elsewhere rigd starts when you log in");
            }
            let rigd = find_rigd(rigd)?;
            check_version(manager.system, &rigd)?;
            // launchd and rigd's working folder need it to exist.
            std::fs::create_dir_all(&home)
                .with_context(|| format!("cannot create {}", home.display()))?;
            let env = service::environment(std::env::consts::OS, |n| std::env::var_os(n), &env)?;
            let config_path = config_path.map(std::path::absolute).transpose()?;
            let def = Definition::new(&rigd, &home, config_path.as_deref(), env, keep_awake)?;
            manager.install(&def, &rigd.with_file_name(windows::LAUNCHER), at_boot)?
        }
        ServiceCommand::Uninstall => manager.uninstall()?,
        ServiceCommand::Restart => manager.restart()?,
        ServiceCommand::Status => manager.status(&home)?,
    };
    for line in lines {
        println!("{line}");
    }
    Ok(())
}

/// Calls to the operating system.
pub(crate) trait System {
    /// Runs a program to its end.
    fn run(&self, program: &str, args: &[&str]) -> io::Result<Ran>;
    fn port_answers(&self, port: u16) -> bool;
    /// Windows: whether the launcher in this folder runs.
    fn launcher_running(&self, dir: &Path) -> bool;
    fn sleep(&self, time: Duration);
}

/// What [`System::run`] saw.
#[derive(Debug, Clone, Default)]
pub(crate) struct Ran {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

impl Ran {
    /// What went wrong, in the program's words.
    pub fn complaint(&self) -> &str {
        match self.stderr.trim() {
            "" => self.stdout.trim(),
            stderr => stderr,
        }
    }
}

const POWERSHELL: &str = "powershell";

pub(crate) struct Real;

impl System for Real {
    fn run(&self, program: &str, args: &[&str]) -> io::Result<Ran> {
        let mut command = Command::new(program);
        command.args(args);
        if program == POWERSHELL {
            // In PowerShell 7 it names modules that Windows PowerShell cannot
            // load, Start-Process among them; without it the default is used.
            command.env_remove("PSModulePath");
        }
        let out = command.output()?;
        Ok(Ran {
            ok: out.status.success(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }

    fn port_answers(&self, port: u16) -> bool {
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        TcpStream::connect_timeout(&addr, Duration::from_millis(300)).is_ok()
    }

    fn launcher_running(&self, dir: &Path) -> bool {
        windows::launcher_running(dir)
    }

    fn sleep(&self, time: Duration) {
        std::thread::sleep(time);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Os {
    Mac,
    Linux,
    Windows,
}

impl Os {
    fn current() -> anyhow::Result<Self> {
        match std::env::consts::OS {
            "macos" => Ok(Self::Mac),
            "linux" => Ok(Self::Linux),
            "windows" => Ok(Self::Windows),
            other => bail!("rig cannot start rigd at login on {other}"),
        }
    }
}

/// The folder of the service's file: the same whatever RIG_HOME says, so
/// that `uninstall` always finds it.
fn service_dir() -> anyhow::Result<PathBuf> {
    let dir = match Os::current()? {
        Os::Mac => dirs::home_dir().map(|d| d.join("Library").join("LaunchAgents")),
        Os::Linux => dirs::config_dir().map(|d| d.join("systemd").join("user")),
        Os::Windows => dirs::data_local_dir().map(|d| d.join("rig-service")),
    };
    dir.context("cannot find your home folder")
}

/// The rigd to start: `given`, else the one next to this `rig`, else the
/// one on `PATH`.
fn find_rigd(given: Option<PathBuf>) -> anyhow::Result<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let on_path: Vec<PathBuf> = std::env::split_paths(&path).collect();
    let next_to_rig = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.to_owned()));
    let rigd = match given {
        Some(given) => given,
        None => pick_rigd(next_to_rig.as_deref(), &on_path)
            .context("cannot find rigd next to rig or on PATH; name it with --rigd <path>")?,
    };
    if !rigd.is_file() {
        bail!("{} is not a file", rigd.display());
    }
    Ok(std::path::absolute(rigd)?)
}

fn pick_rigd(next_to_rig: Option<&Path>, on_path: &[PathBuf]) -> Option<PathBuf> {
    let name = format!("rigd{}", std::env::consts::EXE_SUFFIX);
    let in_dir = |dir: &Path| Some(dir.join(&name)).filter(|p| p.is_file());
    let found = on_path
        .iter()
        .filter(|dir| dir.is_absolute())
        .find_map(|dir| in_dir(dir));
    match next_to_rig.and_then(in_dir) {
        // A link on PATH to the same file is the better name: package
        // managers keep it, and move the file on every upgrade.
        Some(near) => Some(
            found
                .filter(|p| p.canonicalize().ok() == near.canonicalize().ok())
                .unwrap_or(near),
        ),
        None => found,
    }
}

/// An older rigd would not know `--service` and fail at every login.
pub(crate) fn check_version(system: &dyn System, rigd: &Path) -> anyhow::Result<()> {
    let ran = system
        .run(&rigd.to_string_lossy(), &["--version"])
        .with_context(|| format!("cannot run {}", rigd.display()))?;
    let version = ran.stdout.trim().trim_start_matches("rigd ").to_owned();
    if version != env!("CARGO_PKG_VERSION") {
        bail!(
            "{} is version `{version}` but this rig is {}; install the same version of both",
            rigd.display(),
            env!("CARGO_PKG_VERSION")
        );
    }
    Ok(())
}

/// The service, on one system.
struct Manager<'a> {
    system: &'a dyn System,
    os: Os,
    /// Where its file goes.
    dir: PathBuf,
    /// The port rigd listens on.
    port: u16,
}

/// Longer than launchd and systemd give a program to stop, and rigd to start.
pub(crate) const PATIENCE: Duration = Duration::from_secs(25);
pub(crate) const STEP: Duration = Duration::from_millis(250);

type Lines = Vec<String>;

impl Manager<'_> {
    fn file(&self) -> PathBuf {
        self.dir.join(match self.os {
            Os::Mac => launchd::FILE,
            Os::Linux => systemd::UNIT,
            Os::Windows => windows::SETTINGS_FILE,
        })
    }

    fn describe(&self) -> &'static str {
        match self.os {
            Os::Mac => "LaunchAgent",
            Os::Linux => "systemd user unit",
            Os::Windows => "Run key, set up in",
        }
    }

    fn render(&self, def: &Definition) -> String {
        match self.os {
            Os::Mac => launchd::plist(def),
            Os::Linux => systemd::unit(def),
            Os::Windows => windows::settings(def),
        }
    }

    fn parse(&self, text: &str) -> Option<Definition> {
        match self.os {
            Os::Mac => launchd::parse(text),
            Os::Linux => systemd::parse(text),
            Os::Windows => windows::parse(text),
        }
    }

    /// The installed file's text; `None` when there is none. Fails when it
    /// is someone else's.
    fn installed(&self) -> anyhow::Result<Option<String>> {
        let file = self.file();
        let bytes = match std::fs::read(&file) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e).with_context(|| format!("cannot read {}", file.display())),
        };
        let text = String::from_utf8_lossy(&bytes).into_owned();
        if !text.contains(MARKER) {
            bail!(
                "{} was not made by rig, so rig leaves it alone; move it away first",
                file.display()
            );
        }
        Ok(Some(text))
    }

    fn install(&self, def: &Definition, launcher: &Path, at_boot: bool) -> anyhow::Result<Lines> {
        if self.os == Os::Linux {
            self.require_systemd(def)?;
            systemd::check_program(def)?;
        }
        let text = self.render(def);
        let before = self.installed()?;
        let changed = before.as_deref() != Some(text.as_str());
        if self.os == Os::Windows {
            self.require_own_run_value()?;
            self.place_launcher(launcher)?;
        }
        if changed {
            write_private(&self.file(), &text)
                .with_context(|| format!("cannot write {}", self.file().display()))?;
        }
        self.register()?;

        let mut lines = vec![
            format!(
                "rigd starts at login ({} {}).",
                self.describe(),
                self.file().display()
            ),
            format!("  program   {}", def.rigd),
            format!(
                "  log       {}",
                service::log_path(Path::new(def.home())).display()
            ),
        ];
        if self.running()? {
            lines.push(if changed {
                "It is already running, with its old settings until it restarts: \
                 `rig service restart` (this stops its agents) or your next login."
                    .to_owned()
            } else {
                "It is already running; nothing changed. After an upgrade: \
                 `rig service restart` (this stops its agents)."
                    .to_owned()
            });
        } else if self.system.port_answers(self.port) {
            lines.push(format!(
                "Another rigd is running on port {} (started by hand or by the desktop app). \
                 It was left alone, with its agents. The service starts at your next login; to \
                 switch now, stop that rigd and run `rig service restart`.",
                self.port
            ));
        } else {
            lines.push(self.start()?);
        }
        if at_boot {
            // Without a name it is for the user who asks, and needs no root.
            self.must("loginctl", &["enable-linger"]).context(
                "it is set up, but not to start at boot; as root: `loginctl enable-linger <you>`",
            )?;
            lines.push(
                "It also starts at boot and keeps running after you log out; \
                 `loginctl disable-linger` undoes that."
                    .to_owned(),
            );
        } else if self.os == Os::Linux {
            lines.push(
                "It runs while you are logged in. To start it at boot and keep it running after \
                 you log out, add `--at-boot` (`loginctl enable-linger`). For a server that \
                 others use too: `sudo rig hub install`."
                    .to_owned(),
            );
        }
        Ok(lines)
    }

    fn uninstall(&self) -> anyhow::Result<Lines> {
        let installed = self.installed()?.is_some();
        let running = self.running()?;
        match self.os {
            Os::Mac => {
                // Also when its file was deleted by hand.
                if self.loaded()? {
                    self.boot_out()?;
                }
            }
            Os::Linux => {
                if installed {
                    self.must("systemctl", &["--user", "disable", "--now", systemd::UNIT])?;
                }
            }
            Os::Windows => {
                self.stop_launcher()?;
                if self.require_own_run_value()? {
                    self.must(
                        "reg",
                        &["delete", windows::RUN_KEY, "/v", windows::RUN_VALUE, "/f"],
                    )?;
                }
            }
        }
        if !installed {
            return Ok(vec!["rigd was not set to start at login.".to_owned()]);
        }
        match self.os {
            Os::Mac => remove(&self.file())?,
            Os::Linux => {
                remove(&self.file())?;
                self.must("systemctl", &["--user", "daemon-reload"])?;
            }
            Os::Windows => {
                for name in [
                    windows::LAUNCHER,
                    windows::OLD_LAUNCHER,
                    windows::RIGD_COPY,
                    windows::NEW_RIGD_COPY,
                    windows::LOCK_FILE,
                    windows::STOP_FILE,
                ] {
                    // Windows keeps a program locked until it has ended, and
                    // the launcher lets go of its lock file a little before.
                    let file = self.dir.join(name);
                    self.wait_until(|| Ok(remove(&file).is_ok()))?;
                    remove(&file)?;
                }
                // Last: with it, uninstalling can be tried again.
                remove(&self.file())?;
                // Only when nothing else is in it.
                let _ = std::fs::remove_dir(&self.dir);
            }
        }
        let mut lines = vec!["rigd no longer starts at login.".to_owned()];
        if running {
            lines.push("The one it had started was stopped.".to_owned());
        } else if self.system.port_answers(self.port) {
            lines.push(format!(
                "The rigd on port {} was not started at login; it keeps running.",
                self.port
            ));
        }
        Ok(lines)
    }

    fn restart(&self) -> anyhow::Result<Lines> {
        let Some(text) = self.installed()? else {
            bail!("rigd is not set to start at login; run `rig service install`");
        };
        if let Some(def) = self.parse(&text)
            && !Path::new(&def.rigd).is_file()
        {
            bail!("{} is gone; run `rig service install` again", def.rigd);
        }
        if !self.running()? && self.system.port_answers(self.port) {
            bail!(
                "a rigd that was not started at login has port {}; stop it first (Ctrl-C in \
                 its terminal, or end `rigd` in the task manager)",
                self.port
            );
        }
        Ok(vec![self.start()?])
    }

    fn status(&self, home: &Path) -> anyhow::Result<Lines> {
        let answers = self.system.port_answers(self.port);
        let rigd = if answers {
            format!("  port      {}, answering", self.port)
        } else {
            format!("  port      {}, nothing answers", self.port)
        };
        let Some(text) = self.installed()? else {
            return Ok(vec![
                "rigd does not start at login; `rig service install` sets that up.".to_owned(),
                rigd,
            ]);
        };
        let running = self.running()?;
        let mut lines = vec![
            format!(
                "rigd starts at login ({} {}).",
                self.describe(),
                self.file().display()
            ),
            format!(
                "  service   {}",
                if running { "running" } else { "not running" }
            ),
            rigd,
        ];
        let Some(def) = self.parse(&text) else {
            lines.push("Its file was changed by hand, so rig cannot read it; `rig service install` writes it again.".to_owned());
            return Ok(lines);
        };
        if running && answers {
            lines.push(
                "  (if another rigd had the port first, the service waits for it; see its log)"
                    .to_owned(),
            );
        }
        lines.push(format!("  program   {}", def.rigd));
        lines.push(format!("  rig home  {}", def.home()));
        lines.push(format!(
            "  log       {}",
            service::log_path(Path::new(def.home())).display()
        ));
        if def.keep_awake {
            lines.push("  awake     this Mac does not sleep by itself while it runs".to_owned());
        }
        if !Path::new(&def.rigd).is_file() {
            lines.push(
                "The program is gone (moved, or removed by an upgrade): run `rig service install` \
                 again."
                    .to_owned(),
            );
        }
        if Path::new(def.home()) != home {
            lines.push(format!(
                "This terminal uses another rig home: {}.",
                home.display()
            ));
        }
        if !self.registered()? {
            lines.push(
                "The system does not have it turned on: run `rig service install` again."
                    .to_owned(),
            );
        }
        if !running && answers {
            lines.push(
                "The rigd that answers was started by hand or by the desktop app.".to_owned(),
            );
        }
        Ok(lines)
    }

    /// Tells the system to start it at login.
    fn register(&self) -> anyhow::Result<()> {
        match self.os {
            // launchd reads the folder at login. Its own on/off switch may
            // be off from before.
            Os::Mac => {
                self.must("/bin/launchctl", &["enable", &self.target()?])?;
            }
            Os::Linux => {
                self.must("systemctl", &["--user", "daemon-reload"])?;
                self.must("systemctl", &["--user", "enable", systemd::UNIT])?;
            }
            Os::Windows => {
                let command = windows::run_command(&self.dir.join(windows::LAUNCHER))?;
                self.must(
                    "reg",
                    &[
                        "add",
                        windows::RUN_KEY,
                        "/v",
                        windows::RUN_VALUE,
                        "/t",
                        "REG_SZ",
                        "/d",
                        &command,
                        "/f",
                    ],
                )?;
            }
        }
        Ok(())
    }

    /// Whether the system starts it at the next login.
    fn registered(&self) -> anyhow::Result<bool> {
        match self.os {
            Os::Mac => {
                let ran = self.call("/bin/launchctl", &["print-disabled", &self.domain()?])?;
                // `"dev.rig.rigd" => disabled`, or `=> true` before macOS 13.
                let name = format!("\"{}\"", launchd::LABEL);
                Ok(!ran.stdout.lines().any(|line| {
                    line.trim().starts_with(&name)
                        && (line.contains("=> disabled") || line.contains("=> true"))
                }))
            }
            Os::Linux => Ok(self
                .call("systemctl", &["--user", "is-enabled", systemd::UNIT])?
                .ok),
            Os::Windows => self.require_own_run_value(),
        }
    }

    /// Whether the system runs it now (it may be waiting for the port).
    fn running(&self) -> anyhow::Result<bool> {
        match self.os {
            Os::Mac => {
                let ran = self.call("/bin/launchctl", &["print", &self.target()?])?;
                Ok(ran.ok && ran.stdout.lines().any(|l| l.trim() == "state = running"))
            }
            Os::Linux => Ok(self
                .system
                .run("systemctl", &["--user", "is-active", systemd::UNIT])
                .is_ok_and(|ran| ran.ok)),
            Os::Windows => Ok(self.system.launcher_running(&self.dir)),
        }
    }

    /// Starts it with its current file, ending the one that runs.
    fn start(&self) -> anyhow::Result<String> {
        self.stop()?;
        // What answers now is not the service, which may have been waiting.
        let taken = self.system.port_answers(self.port);
        match self.os {
            Os::Mac => {
                let file = self.file();
                let file = file.to_str().context("the LaunchAgent's path")?;
                self.must("/bin/launchctl", &["bootstrap", &self.domain()?, file])
                    .context(
                        "launchd did not start rigd now (over SSH it cannot, when nobody is \
                         logged in on the Mac's screen); it still starts at the next login",
                    )?;
            }
            Os::Linux => {
                self.must("systemctl", &["--user", "daemon-reload"])?;
                self.must("systemctl", &["--user", "start", systemd::UNIT])?;
            }
            Os::Windows => {
                // Not a plain child: that would inherit this program's
                // output pipes and hold them open (decision 008).
                let launcher = self.dir.join(windows::LAUNCHER);
                let script = format!(
                    "$ErrorActionPreference = 'Stop'; Start-Process -FilePath {}",
                    powershell_quote(&launcher.to_string_lossy())
                );
                self.must(
                    POWERSHELL,
                    &["-NoProfile", "-NonInteractive", "-Command", &script],
                )?;
            }
        }
        if taken {
            return Ok(format!(
                "It was started, but another rigd (started by hand or by the desktop app) has \
                 port {}: it waits, and takes over when that one stops.",
                self.port
            ));
        }
        Ok(
            if self.wait_until(|| Ok(self.system.port_answers(self.port)))? {
                format!("It is running on port {}.", self.port)
            } else {
                format!(
                    "It was started but does not answer on port {} yet; its log may say why.",
                    self.port
                )
            },
        )
    }

    /// Ends the one that runs, if any; it stays registered.
    fn stop(&self) -> anyhow::Result<()> {
        match self.os {
            Os::Mac if self.loaded()? => self.boot_out(),
            Os::Mac => Ok(()),
            Os::Linux => {
                if self.running()? {
                    self.must("systemctl", &["--user", "stop", systemd::UNIT])?;
                }
                Ok(())
            }
            Os::Windows => self.stop_launcher(),
        }
    }

    /// macOS: whether launchd has the service, running or not.
    fn loaded(&self) -> anyhow::Result<bool> {
        Ok(self.call("/bin/launchctl", &["print", &self.target()?])?.ok)
    }

    /// macOS: stops and forgets the service. `bootout` returns before rigd
    /// has ended, and a `bootstrap` until then fails.
    fn boot_out(&self) -> anyhow::Result<()> {
        let ran = self.call("/bin/launchctl", &["bootout", &self.target()?])?;
        if !self.wait_until(|| Ok(!self.loaded()?))? {
            bail!("launchd did not stop rigd: {}", ran.complaint());
        }
        Ok(())
    }

    fn domain(&self) -> anyhow::Result<String> {
        let ran = self.must("/usr/bin/id", &["-u"])?;
        Ok(format!("gui/{}", ran.stdout.trim()))
    }

    fn target(&self) -> anyhow::Result<String> {
        Ok(format!("{}/{}", self.domain()?, launchd::LABEL))
    }

    fn require_systemd(&self, def: &Definition) -> anyhow::Result<()> {
        let reason = match self
            .system
            .run("systemctl", &["--user", "show", "--property=Version"])
        {
            Ok(ran) if ran.ok => return Ok(()),
            Ok(ran) => ran.complaint().to_owned(),
            Err(e) => e.to_string(),
        };
        bail!(
            "rig needs a systemd user session to start rigd at login, and there is none here \
             ({reason}). Containers, WSL without systemd and some distributions do not have one. \
             Have your desktop's or init system's own startup settings run:\n  {} {}",
            def.rigd,
            def.args.join(" ")
        );
    }

    /// Windows: whether the Run value is there. Fails when it is not rig's.
    fn require_own_run_value(&self) -> anyhow::Result<bool> {
        let ran = self.call(
            "reg",
            &["query", windows::RUN_KEY, "/v", windows::RUN_VALUE],
        )?;
        if ran.ok && !ran.stdout.contains(windows::LAUNCHER) {
            bail!(
                "the value `{}` in {} was not made by rig, so rig leaves it alone",
                windows::RUN_VALUE,
                windows::RUN_KEY
            );
        }
        Ok(ran.ok)
    }

    /// Windows: copies the launcher to the service's folder. One that runs
    /// is locked but can be moved aside.
    fn place_launcher(&self, launcher: &Path) -> anyhow::Result<()> {
        let to = self.dir.join(windows::LAUNCHER);
        // Before anything is written: the Run key may not take the path.
        windows::run_command(&to)?;
        if !launcher.is_file() {
            bail!(
                "{} is missing; it comes with rig, so copy it from the same archive or install \
                 rig again",
                launcher.display()
            );
        }
        if windows::same_contents(launcher, &to) {
            return Ok(());
        }
        let place = || -> io::Result<()> {
            std::fs::create_dir_all(&self.dir)?;
            if to.exists() {
                let old = self.dir.join(windows::OLD_LAUNCHER);
                match std::fs::remove_file(&old) {
                    Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                    _ => std::fs::rename(&to, &old)?,
                }
            }
            std::fs::copy(launcher, &to).map(|_| ())
        };
        place().with_context(|| format!("cannot write {}", to.display()))
    }

    /// Windows: asks the launcher to end rigd and itself.
    fn stop_launcher(&self) -> anyhow::Result<()> {
        if !self.system.launcher_running(&self.dir) {
            return Ok(());
        }
        std::fs::write(self.dir.join(windows::STOP_FILE), "")?;
        if !self.wait_until(|| Ok(!self.system.launcher_running(&self.dir)))? {
            bail!(
                "{} did not stop; end it and rigd.exe in the Task Manager",
                windows::LAUNCHER
            );
        }
        Ok(())
    }

    fn wait_until(&self, done: impl Fn() -> anyhow::Result<bool>) -> anyhow::Result<bool> {
        let mut waited = Duration::ZERO;
        while !done()? {
            if waited >= PATIENCE {
                return Ok(false);
            }
            self.system.sleep(STEP);
            waited += STEP;
        }
        Ok(true)
    }

    fn call(&self, program: &str, args: &[&str]) -> anyhow::Result<Ran> {
        self.system
            .run(program, args)
            .with_context(|| format!("cannot run {program}"))
    }

    /// Like [`Self::call`], failing when the program does.
    fn must(&self, program: &str, args: &[&str]) -> anyhow::Result<Ran> {
        let ran = self.call(program, args)?;
        if !ran.ok {
            bail!("{program} {} failed: {}", args.join(" "), ran.complaint());
        }
        Ok(ran)
    }
}

/// A PowerShell string. Typographic quotes end one too, and a user name in
/// the path can have them.
fn powershell_quote(text: &str) -> String {
    let mut quoted = String::from("'");
    for c in text.chars() {
        if matches!(c, '\'' | '\u{2018}'..='\u{201b}') {
            quoted.push(c);
        }
        quoted.push(c);
    }
    quoted.push('\'');
    quoted
}

/// Replaces `file` in one step. Only the user may read it: `--env` can put
/// anything in.
pub(crate) fn write_private(file: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut new = file.as_os_str().to_owned();
    new.push(".new");
    let new = PathBuf::from(new);
    // A leftover would keep its own permissions.
    remove(&new)?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    io::Write::write_all(&mut options.open(&new)?, text.as_bytes())?;
    std::fs::rename(&new, file)
}

/// Deletes a file that may not exist.
pub(crate) fn remove(file: &Path) -> io::Result<()> {
    match std::fs::remove_file(file) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(io::Error::new(
            e.kind(),
            format!("cannot delete {}: {e}", file.display()),
        )),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeMap;

    /// A system with one service in it, which answers as the real tools do.
    #[derive(Default)]
    struct Fake {
        calls: RefCell<Vec<String>>,
        running: Cell<bool>,
        /// launchd has the service; stays after its rigd has ended.
        loaded: Cell<bool>,
        enabled: Cell<bool>,
        /// A rigd that is not the service has the port.
        by_hand: Cell<bool>,
        run_value: RefCell<Option<String>>,
        no_systemd: bool,
        /// The service's folder, to see the stop file.
        dir: PathBuf,
    }

    fn ok(stdout: &str) -> Ran {
        Ran {
            ok: true,
            stdout: stdout.to_owned(),
            stderr: String::new(),
        }
    }

    fn failed(stderr: &str) -> Ran {
        Ran {
            ok: false,
            stdout: String::new(),
            stderr: stderr.to_owned(),
        }
    }

    impl System for Fake {
        fn run(&self, program: &str, args: &[&str]) -> io::Result<Ran> {
            let program = program.rsplit('/').next().unwrap();
            let call = format!("{program} {}", args.join(" "));
            let ran = match args {
                ["-u"] => return Ok(ok("501\n")),
                _ if program == "systemctl" && self.no_systemd => {
                    return Err(io::ErrorKind::NotFound.into());
                }
                ["print", _] if !self.loaded.get() => failed("Could not find service"),
                ["print", _] if self.running.get() => ok("\tstate = running\n\tpid = 7\n"),
                ["print", _] => ok("\tstate = not running\n"),
                ["print-disabled", _] if self.enabled.get() => {
                    ok("\t\"dev.rig.rigd\" => enabled\n")
                }
                ["print-disabled", _] => ok("\t\"dev.rig.rigd\" => disabled\n"),
                ["enable", _] | ["--user", "enable", _] => {
                    self.enabled.set(true);
                    ok("")
                }
                ["bootstrap", ..] if self.loaded.get() => failed("Bootstrap failed: 5"),
                ["bootstrap", ..] | ["--user", "start", _] => {
                    self.loaded.set(true);
                    self.running.set(true);
                    ok("")
                }
                ["bootout", _] => {
                    self.loaded.set(false);
                    self.running.set(false);
                    ok("")
                }
                ["--user", "disable", "--now", _] => {
                    self.enabled.set(false);
                    self.running.set(false);
                    ok("")
                }
                ["--user", "stop", _] => {
                    self.running.set(false);
                    ok("")
                }
                ["--user", "is-active", _] if !self.running.get() => failed("inactive"),
                ["--user", "is-enabled", _] if !self.enabled.get() => failed("disabled"),
                ["--user", ..] | ["enable-linger"] => ok(""),
                ["query", ..] => match &*self.run_value.borrow() {
                    Some(value) => ok(&format!("    rigd    REG_SZ    {value}\r\n")),
                    None => failed("ERROR: The system was unable to find it"),
                },
                ["add", ..] => {
                    *self.run_value.borrow_mut() = Some(args[7].to_owned());
                    ok("")
                }
                ["delete", ..] => {
                    self.run_value.borrow_mut().take();
                    ok("")
                }
                ["-NoProfile", ..] => {
                    self.running.set(true);
                    ok("")
                }
                _ => panic!("unexpected call: {call}"),
            };
            self.calls.borrow_mut().push(call);
            Ok(ran)
        }

        fn port_answers(&self, _port: u16) -> bool {
            self.running.get() || self.by_hand.get()
        }

        fn launcher_running(&self, _dir: &Path) -> bool {
            if self.dir.join(windows::STOP_FILE).exists() {
                self.running.set(false);
            }
            self.running.get()
        }

        fn sleep(&self, _time: Duration) {}
    }

    struct Setup {
        fake: Fake,
        os: Os,
        rigd: PathBuf,
        launcher: PathBuf,
        home: PathBuf,
        tmp: tempfile::TempDir,
    }

    impl Setup {
        fn new(os: Os) -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let bin = tmp.path().join("bin José & co");
            std::fs::create_dir(&bin).unwrap();
            let rigd = bin.join("rigd");
            let launcher = bin.join(windows::LAUNCHER);
            std::fs::write(&rigd, "rigd").unwrap();
            std::fs::write(&launcher, "launcher").unwrap();
            let fake = Fake {
                dir: tmp.path().join("service"),
                ..Fake::default()
            };
            Self {
                fake,
                os,
                rigd,
                launcher,
                home: tmp.path().join("home"),
                tmp,
            }
        }

        fn manager(&self) -> Manager<'_> {
            Manager {
                system: &self.fake,
                os: self.os,
                dir: self.fake.dir.clone(),
                port: 7420,
            }
        }

        fn def(&self) -> Definition {
            let env = BTreeMap::from([("PATH".to_owned(), "/usr/bin".to_owned())]);
            Definition::new(&self.rigd, &self.home, None, env, false).unwrap()
        }

        fn install(&self) -> anyhow::Result<String> {
            let lines = self.manager().install(&self.def(), &self.launcher, false)?;
            Ok(lines.join("\n"))
        }

        fn status(&self) -> String {
            self.manager().status(&self.home).unwrap().join("\n")
        }

        fn calls(&self, start: &str) -> usize {
            let calls = self.fake.calls.borrow();
            calls.iter().filter(|c| c.starts_with(start)).count()
        }
    }

    /// Without Linux on Windows: systemd refuses the backslashes in the paths
    /// of these tests' files there.
    const ALL: &[Os] = if cfg!(windows) {
        &[Os::Mac, Os::Windows]
    } else {
        &[Os::Mac, Os::Linux, Os::Windows]
    };

    #[test]
    fn install_starts_it_and_uninstall_leaves_nothing() {
        for &os in ALL {
            let s = Setup::new(os);
            assert!(s.status().contains("does not start at login"), "{os:?}");
            let said = s.install().unwrap();
            assert!(
                said.contains("It is running on port 7420"),
                "{os:?}: {said}"
            );
            let status = s.status();
            assert!(status.contains("service   running"), "{os:?}: {status}");
            assert!(status.contains(s.rigd.to_str().unwrap()));
            assert!(!status.contains("again"), "{os:?}: {status}");

            let said = s.manager().uninstall().unwrap().join("\n");
            assert!(said.contains("was stopped"), "{os:?}: {said}");
            assert!(!s.fake.running.get());
            assert!(s.fake.run_value.borrow().is_none());
            let left = std::fs::read_dir(&s.fake.dir).map_or(0, Iterator::count);
            assert_eq!(left, 0, "{os:?}");
            assert_eq!(
                s.manager().uninstall().unwrap(),
                ["rigd was not set to start at login."]
            );
        }
    }

    #[test]
    fn installing_twice_does_not_restart_it() {
        for &os in ALL {
            let s = Setup::new(os);
            s.install().unwrap();
            let file = std::fs::read(s.manager().file()).unwrap();
            let said = s.install().unwrap();
            assert!(said.contains("nothing changed"), "{os:?}: {said}");
            assert_eq!(std::fs::read(s.manager().file()).unwrap(), file);
            let starts = s.calls("launchctl bootstrap")
                + s.calls("systemctl --user start")
                + s.calls("powershell");
            assert_eq!(starts, 1, "{os:?}");
        }
    }

    #[test]
    fn new_settings_wait_for_a_restart() {
        for &os in ALL {
            let mut s = Setup::new(os);
            s.install().unwrap();
            s.home = s.tmp.path().join("another home");
            let said = s.install().unwrap();
            assert!(said.contains("old settings"), "{os:?}: {said}");
            assert!(s.fake.running.get());
            let said = s.manager().restart().unwrap().join("\n");
            assert!(said.contains("It is running"), "{os:?}: {said}");
            assert!(s.status().contains("another home"));
        }
    }

    #[test]
    fn a_rigd_started_by_hand_is_left_alone() {
        for &os in ALL {
            let s = Setup::new(os);
            s.fake.by_hand.set(true);
            let said = s.install().unwrap();
            assert!(said.contains("Another rigd is running"), "{os:?}: {said}");
            assert!(!s.fake.running.get(), "{os:?}");
            assert!(s.status().contains("started by hand"));
            let refused = s.manager().restart().unwrap_err().to_string();
            assert!(refused.contains("stop it first"), "{os:?}: {refused}");
            let said = s.manager().uninstall().unwrap().join("\n");
            assert!(said.contains("keeps running"), "{os:?}: {said}");
        }
    }

    #[test]
    fn restarting_a_service_that_waits_does_not_claim_the_port() {
        for &os in ALL {
            let s = Setup::new(os);
            s.install().unwrap();
            // At login the desktop app's rigd was first.
            s.fake.by_hand.set(true);
            let said = s.manager().restart().unwrap().join("\n");
            assert!(said.contains("another rigd"), "{os:?}: {said}");
            assert!(!said.contains("It is running"), "{os:?}: {said}");
            assert!(s.fake.running.get(), "{os:?}");
        }
    }

    #[test]
    fn a_path_systemd_cannot_run_is_refused_before_anything_is_written() {
        let mut s = Setup::new(Os::Linux);
        s.rigd = s.tmp.path().join("O'Neil").join("rigd");
        assert!(s.install().unwrap_err().to_string().contains("a quote"));
        assert!(!s.fake.dir.exists());
    }

    #[test]
    fn uninstalling_on_windows_can_be_tried_again() {
        let s = Setup::new(Os::Windows);
        s.install().unwrap();
        // Something that cannot be deleted, as a locked program.
        let stuck = s.fake.dir.join(windows::RIGD_COPY);
        std::fs::create_dir(&stuck).unwrap();
        assert!(s.manager().uninstall().is_err());
        std::fs::remove_dir(&stuck).unwrap();
        s.manager().uninstall().unwrap();
        assert!(!s.fake.dir.exists());
    }

    #[test]
    fn quotes_in_a_path_stay_inside_the_powershell_string() {
        assert_eq!(
            powershell_quote("C:\\O'Neil \u{2019}; calc"),
            "'C:\\O''Neil \u{2019}\u{2019}; calc'"
        );
    }

    #[test]
    fn a_rigd_that_moved_is_noticed_and_installing_again_mends_it() {
        for &os in ALL {
            let mut s = Setup::new(os);
            s.install().unwrap();
            let moved = s.tmp.path().join("rigd");
            std::fs::rename(&s.rigd, &moved).unwrap();
            assert!(s.status().contains("The program is gone"), "{os:?}");
            assert!(s.manager().restart().is_err());
            s.rigd = moved;
            s.install().unwrap();
            assert!(!s.status().contains("gone"), "{os:?}");
        }
    }

    #[test]
    fn files_rig_did_not_make_are_left_alone() {
        for &os in ALL {
            let s = Setup::new(os);
            let file = s.manager().file();
            std::fs::create_dir_all(&s.fake.dir).unwrap();
            std::fs::write(&file, "mine").unwrap();
            assert!(s.install().is_err(), "{os:?}");
            assert!(s.manager().uninstall().is_err(), "{os:?}");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "mine");
        }
        let s = Setup::new(Os::Windows);
        *s.fake.run_value.borrow_mut() = Some(r"C:\mine.exe".to_owned());
        assert!(s.install().is_err());
        assert!(!s.fake.dir.exists());
    }

    #[test]
    fn a_service_switched_off_in_the_system_is_shown() {
        let s = Setup::new(Os::Mac);
        s.install().unwrap();
        s.fake.enabled.set(false);
        assert!(s.status().contains("does not have it turned on"));
        s.install().unwrap();
        assert!(!s.status().contains("does not have it turned on"));
    }

    #[test]
    fn launchd_forgets_the_old_file_before_it_gets_the_new_one() {
        let s = Setup::new(Os::Mac);
        s.install().unwrap();
        // Its rigd ended well, so launchd keeps it without running it.
        s.fake.running.set(false);
        s.install().unwrap();
        let calls = s.fake.calls.borrow();
        let at = |what: &str| calls.iter().rposition(|c| c.starts_with(what)).unwrap();
        assert!(at("launchctl bootout gui/501/dev.rig.rigd") < at("launchctl bootstrap gui/501 "));
    }

    #[test]
    fn without_systemd_nothing_is_written() {
        let mut s = Setup::new(Os::Linux);
        s.fake.no_systemd = true;
        let refused = s.install().unwrap_err().to_string();
        assert!(refused.contains("systemd user session"), "{refused}");
        assert!(refused.contains("--service"));
        assert!(!s.fake.dir.exists());
        assert!(s.status().contains("does not start at login"));
    }

    #[cfg(not(windows))] // As in `ALL`.
    #[test]
    fn linger_is_mentioned_on_linux_only() {
        assert!(Setup::new(Os::Linux).install().unwrap().contains("linger"));
        assert!(!Setup::new(Os::Mac).install().unwrap().contains("linger"));
    }

    #[cfg(not(windows))] // As in `ALL`.
    #[test]
    fn starting_at_boot_is_only_turned_on_when_asked() {
        let s = Setup::new(Os::Linux);
        s.install().unwrap();
        assert_eq!(s.calls("loginctl"), 0);
        let said = s.manager().install(&s.def(), &s.launcher, true).unwrap();
        assert!(said.join("\n").contains("starts at boot"));
        assert_eq!(s.calls("loginctl enable-linger"), 1);
    }

    #[test]
    fn the_run_key_starts_the_launcher_from_its_own_folder() {
        let s = Setup::new(Os::Windows);
        s.install().unwrap();
        let launcher = s.fake.dir.join(windows::LAUNCHER);
        assert_eq!(std::fs::read_to_string(&launcher).unwrap(), "launcher");
        assert_eq!(
            s.fake.run_value.borrow().as_deref(),
            Some(format!("\"{}\"", launcher.display()).as_str())
        );
        // A newer one replaces it while the old one may still run.
        std::fs::write(&s.launcher, "newer launcher").unwrap();
        s.install().unwrap();
        assert_eq!(
            std::fs::read_to_string(&launcher).unwrap(),
            "newer launcher"
        );
        std::fs::remove_file(&s.launcher).unwrap();
        assert!(s.install().unwrap_err().to_string().contains("is missing"));
    }

    #[cfg(unix)]
    #[test]
    fn only_the_user_can_read_the_file() {
        use std::os::unix::fs::PermissionsExt;
        let s = Setup::new(Os::Linux);
        s.install().unwrap();
        let mode = std::fs::metadata(s.manager().file()).unwrap().permissions();
        assert_eq!(mode.mode() & 0o777, 0o600);
    }

    #[test]
    fn rigd_next_to_rig_wins_and_path_is_next() {
        let tmp = tempfile::tempdir().unwrap();
        let name = format!("rigd{}", std::env::consts::EXE_SUFFIX);
        let (near, far) = (tmp.path().join("near"), tmp.path().join("far"));
        std::fs::create_dir(&near).unwrap();
        std::fs::create_dir(&far).unwrap();
        std::fs::write(far.join(&name), "").unwrap();
        let path = [PathBuf::from("."), far.clone()];
        assert_eq!(pick_rigd(Some(&near), &path), Some(far.join(&name)));
        std::fs::write(near.join(&name), "").unwrap();
        assert_eq!(pick_rigd(Some(&near), &path), Some(near.join(&name)));
        assert_eq!(pick_rigd(None, &[]), None);
    }

    /// Homebrew and others: `bin/rigd` stays, the file behind it moves.
    #[cfg(unix)]
    #[test]
    fn a_link_on_path_is_preferred_to_the_versioned_file() {
        let tmp = tempfile::tempdir().unwrap();
        let (cellar, bin) = (tmp.path().join("0.1.0"), tmp.path().join("bin"));
        std::fs::create_dir(&cellar).unwrap();
        std::fs::create_dir(&bin).unwrap();
        std::fs::write(cellar.join("rigd"), "").unwrap();
        std::os::unix::fs::symlink(cellar.join("rigd"), bin.join("rigd")).unwrap();
        assert_eq!(
            pick_rigd(Some(&cellar), std::slice::from_ref(&bin)),
            Some(bin.join("rigd"))
        );
    }

    #[test]
    fn a_rigd_of_another_version_is_refused() {
        struct Version(&'static str);
        impl System for Version {
            fn run(&self, _: &str, _: &[&str]) -> io::Result<Ran> {
                Ok(ok(self.0))
            }
            fn port_answers(&self, _: u16) -> bool {
                unreachable!()
            }
            fn launcher_running(&self, _: &Path) -> bool {
                unreachable!()
            }
            fn sleep(&self, _: Duration) {}
        }
        let same = concat!("rigd ", env!("CARGO_PKG_VERSION"), "\n");
        assert!(check_version(&Version(same), Path::new("rigd")).is_ok());
        assert!(check_version(&Version("rigd 0.0.1\n"), Path::new("rigd")).is_err());
    }
}
