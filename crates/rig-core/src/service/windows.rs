//! Windows: a value in the user's Run key, and the launcher it starts.
//!
//! Run needs no administrator rights, but gives a console program such as
//! rigd a console window, has no restart after a crash and takes at most 260
//! characters. So it starts `rig-login.exe`, a program without a window,
//! which reads what to run from [`SETTINGS_FILE`] beside it, starts rigd with
//! a hidden console (as the desktop app does, decision 011) and starts it
//! again when it fails.
//!
//! Both programs run from copies in the service's own folder, so an update
//! can replace the installed files while they run; the launcher takes over a
//! changed `rigd.exe` each time it starts it.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::{Definition, RESTART_SECS, ServiceError, log_path};
use crate::logging::BoundedFile;

/// Programs the user's login starts.
pub const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
/// The value's name. The desktop app's "Open rig at login" uses `rig`.
pub const RUN_VALUE: &str = "rigd";
/// The longest command the Run key takes.
pub const RUN_KEY_MAX: usize = 260;

/// The launcher's file, next to `rig.exe` and in the service's folder.
pub const LAUNCHER: &str = "rig-login.exe";
/// The previous launcher, moved aside while it may still run.
pub const OLD_LAUNCHER: &str = "rig-login.old.exe";
/// The copy of rigd the launcher runs.
pub const RIGD_COPY: &str = "rigd.exe";
/// [`RIGD_COPY`] while it is written.
pub const NEW_RIGD_COPY: &str = "rigd.new";
/// What the launcher runs.
pub const SETTINGS_FILE: &str = "service.json";
/// Held open by the running launcher.
pub const LOCK_FILE: &str = "running.lock";
/// Asks the running launcher to stop rigd and leave.
pub const STOP_FILE: &str = "stop";

/// How often the launcher looks at rigd and the stop file.
const POLL: Duration = Duration::from_millis(500);

/// [`SETTINGS_FILE`].
#[derive(Debug, Serialize, Deserialize)]
struct Settings {
    #[serde(rename = "_")]
    marker: String,
    rigd: String,
    args: Vec<String>,
    env: BTreeMap<String, String>,
}

/// The settings file for `def`.
pub fn settings(def: &Definition) -> String {
    let settings = Settings {
        marker: format!("{}; `rig service uninstall` removes it.", super::MARKER),
        rigd: def.rigd.clone(),
        args: def.args.clone(),
        env: def.env.clone(),
    };
    let mut text = serde_json::to_string_pretty(&settings).expect("strings always serialize");
    text.push('\n');
    text
}

/// Reads back [`settings`].
pub fn parse(text: &str) -> Option<Definition> {
    let settings: Settings = serde_json::from_str(text).ok()?;
    Some(Definition {
        rigd: settings.rigd,
        args: settings.args,
        env: settings.env,
        keep_awake: false,
    })
}

/// The Run value: the launcher's quoted path. A Windows path cannot hold a
/// quote, and Run expands no variables in a `REG_SZ` value.
pub fn run_command(launcher: &Path) -> Result<String, ServiceError> {
    let command = format!("\"{}\"", super::text("the launcher's path", launcher)?);
    let length = command.encode_utf16().count();
    if length > RUN_KEY_MAX {
        return Err(ServiceError::TooLong(length, command));
    }
    Ok(command)
}

/// Whether a launcher is running from `dir`.
pub fn launcher_running(dir: &Path) -> bool {
    dir.join(LOCK_FILE).exists() && matches!(lock(dir), Ok(None))
}

/// Takes the launcher's lock, which ends with the process; `None` when
/// another launcher has it.
#[cfg(windows)]
fn lock(dir: &Path) -> io::Result<Option<std::fs::File>> {
    use std::os::windows::fs::OpenOptionsExt;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    match std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(dir.join(LOCK_FILE))
    {
        Ok(file) => Ok(Some(file)),
        Err(e) if e.raw_os_error() == Some(ERROR_SHARING_VIOLATION) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Only Windows uses the launcher; elsewhere it exists for the tests.
#[cfg(not(windows))]
fn lock(dir: &Path) -> io::Result<Option<std::fs::File>> {
    std::fs::File::create(dir.join(LOCK_FILE)).map(Some)
}

/// The launcher: runs rigd until it stops by itself or `dir`'s
/// [`STOP_FILE`] appears, starting it again after failures.
pub fn launch(dir: &Path) -> io::Result<()> {
    let Some(_lock) = lock(dir)? else {
        return Ok(());
    };
    let stop = dir.join(STOP_FILE);
    let _ = std::fs::remove_file(&stop);
    let _ = std::fs::remove_file(dir.join(OLD_LAUNCHER));
    supervise(
        || start(dir),
        || stop.exists(),
        POLL,
        Duration::from_secs(RESTART_SECS),
    );
    let _ = std::fs::remove_file(&stop);
    Ok(())
}

/// Starts rigd as the settings say now, noting a failure in its log: the
/// launcher has nowhere else to report it.
fn start(dir: &Path) -> io::Result<Child> {
    let text = std::fs::read_to_string(dir.join(SETTINGS_FILE))?;
    let def = parse(&text).ok_or_else(|| io::Error::other("the settings file is damaged"))?;
    let home = PathBuf::from(def.home());
    let program = up_to_date_copy(Path::new(&def.rigd), &dir.join(RIGD_COPY));
    let mut command = Command::new(&program);
    command
        .args(&def.args)
        .envs(&def.env)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .current_dir(&home);
    hide_console(&mut command);
    command.spawn().inspect_err(|e| {
        if let Ok(mut log) = BoundedFile::open(&log_path(&home)) {
            let _ = writeln!(log, "rig-login: cannot start {}: {e}", program.display());
        }
    })
}

#[cfg(windows)]
fn hide_console(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    // rigd's children share the hidden console, so they show no window either.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    command.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
}

#[cfg(not(windows))]
fn hide_console(_command: &mut Command) {}

/// The program to run: `copy`, brought up to date with `installed`. When
/// `installed` is gone the last copy still runs, and when copying fails
/// (a rigd left over from a killed launcher locks it) so does whichever of
/// the two exists.
fn up_to_date_copy(installed: &Path, copy: &Path) -> PathBuf {
    if installed.is_file()
        && !same_contents(installed, copy)
        && replace(installed, copy).is_err()
        && !copy.is_file()
    {
        return installed.to_owned();
    }
    copy.to_owned()
}

fn replace(from: &Path, to: &Path) -> io::Result<()> {
    let new = to.with_file_name(NEW_RIGD_COPY);
    std::fs::copy(from, &new)?;
    std::fs::rename(&new, to).inspect_err(|_| {
        let _ = std::fs::remove_file(&new);
    })
}

/// Whether both files exist with the same bytes.
pub fn same_contents(a: &Path, b: &Path) -> bool {
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(ma), Ok(mb)) if ma.len() == mb.len() => {
            matches!((std::fs::read(a), std::fs::read(b)), (Ok(x), Ok(y)) if x == y)
        }
        _ => false,
    }
}

/// A started rigd, or a stand-in for one.
trait Process {
    /// Whether it succeeded, once it has ended.
    fn ended(&mut self) -> io::Result<Option<bool>>;
    fn end(&mut self);
}

impl Process for Child {
    fn ended(&mut self) -> io::Result<Option<bool>> {
        Ok(self.try_wait()?.map(|status| status.success()))
    }

    fn end(&mut self) {
        let _ = self.kill();
        let _ = self.wait();
    }
}

fn supervise<P: Process>(
    mut start: impl FnMut() -> io::Result<P>,
    stop: impl Fn() -> bool,
    poll: Duration,
    restart_after: Duration,
) {
    loop {
        if let Ok(mut process) = start() {
            loop {
                if stop() {
                    process.end();
                    return;
                }
                match process.ended() {
                    Ok(Some(true)) => return,
                    Ok(None) => std::thread::sleep(poll),
                    Ok(Some(false)) | Err(_) => break,
                }
            }
        }
        let again = std::time::Instant::now() + restart_after;
        while std::time::Instant::now() < again {
            if stop() {
                return;
            }
            std::thread::sleep(poll.min(restart_after));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::tests::tricky;
    use std::cell::Cell;

    #[test]
    fn settings_survive() {
        let mut def = tricky();
        def.rigd = r"C:\Users\João da Silva\.cargo\bin\rigd.exe".to_owned();
        let text = settings(&def);
        assert!(text.contains(crate::service::MARKER));
        assert_eq!(parse(&text), Some(def));
        assert_eq!(parse("{}"), None);
    }

    #[test]
    fn the_run_value_is_quoted_and_fits() {
        let launcher = r"C:\Users\João da Silva\AppData\Local\rig-service\rig-login.exe";
        assert_eq!(
            run_command(Path::new(launcher)).unwrap(),
            format!("\"{launcher}\"")
        );
        let long = format!(r"C:\{}\rig-login.exe", "x".repeat(250));
        assert!(matches!(
            run_command(Path::new(&long)),
            Err(ServiceError::TooLong(269, _))
        ));
    }

    #[test]
    fn the_copy_follows_the_installed_rigd() {
        let dir = tempfile::tempdir().unwrap();
        let installed = dir.path().join("installed.exe");
        let copy = dir.path().join(RIGD_COPY);
        std::fs::write(&installed, "v1").unwrap();
        assert_eq!(up_to_date_copy(&installed, &copy), copy);
        assert_eq!(std::fs::read(&copy).unwrap(), b"v1");
        std::fs::write(&installed, "v2").unwrap();
        up_to_date_copy(&installed, &copy);
        assert_eq!(std::fs::read(&copy).unwrap(), b"v2");
        // Moved or uninstalled: the last copy goes on.
        std::fs::remove_file(&installed).unwrap();
        assert_eq!(up_to_date_copy(&installed, &copy), copy);
        assert_eq!(std::fs::read(&copy).unwrap(), b"v2");
    }

    /// Ends with the given results in turn; `None` keeps running.
    struct Fake<'a>(Option<bool>, &'a Cell<bool>);

    impl Process for Fake<'_> {
        fn ended(&mut self) -> io::Result<Option<bool>> {
            Ok(self.0)
        }

        fn end(&mut self) {
            self.1.set(true);
        }
    }

    const STEP: Duration = Duration::from_millis(1);

    #[test]
    fn rigd_is_started_again_after_failures_until_it_ends_well() {
        let starts = Cell::new(0);
        let killed = Cell::new(false);
        supervise(
            || {
                starts.set(starts.get() + 1);
                match starts.get() {
                    1 => Err(io::Error::other("cannot start")),
                    2 => Ok(Fake(Some(false), &killed)),
                    _ => Ok(Fake(Some(true), &killed)),
                }
            },
            || false,
            STEP,
            STEP,
        );
        assert_eq!(starts.get(), 3);
        assert!(!killed.get());
    }

    #[test]
    fn the_stop_file_ends_rigd_or_the_wait_to_restart_it() {
        let killed = Cell::new(false);
        let polls = Cell::new(0);
        let stop = || {
            polls.set(polls.get() + 1);
            polls.get() > 3
        };
        supervise(|| Ok(Fake(None, &killed)), stop, STEP, STEP);
        assert!(killed.get());

        killed.set(false);
        supervise(
            || Ok(Fake(Some(false), &killed)),
            || polls.get() > 3 && !killed.replace(true),
            STEP,
            Duration::from_secs(60),
        );
    }

    #[test]
    fn a_launcher_that_cannot_start_rigd_says_so_in_the_log() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        let mut def = tricky();
        def.rigd = dir.path().join("gone.exe").to_str().unwrap().to_owned();
        def.env = BTreeMap::from([("RIG_HOME".to_owned(), home.to_str().unwrap().to_owned())]);
        std::fs::write(dir.path().join(SETTINGS_FILE), settings(&def)).unwrap();
        assert!(start(dir.path()).is_err());
        let log = std::fs::read_to_string(log_path(&home)).unwrap();
        assert!(log.contains("rig-login: cannot start"), "{log}");
    }
}
