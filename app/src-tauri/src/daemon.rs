//! Starting the local rigd when nothing answers on its port
//! (docs/decisions/011-packaging.md).
//!
//! - A rigd that already answers (the user's own, the CLI's, one an earlier
//!   app session started) is used as is; the app never starts a second one.
//! - Otherwise the app starts the rigd bundled next to its executable, with
//!   its output in `<rig home>/logs/rigd.log`, and waits until it answers.
//! - That rigd outlives the app: agents and builds in it are the user's
//!   work, and the CLI and browser use the same rigd. It is detached from
//!   the app (own process group, no console, out of the app's job object)
//!   so closing the window or a terminal does not take it down.
//! - On Windows (and from an AppImage) it runs from a copy in
//!   `<rig home>/bin`, so a running rigd never locks the installed file: an
//!   update or uninstall can still replace it.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How long a fresh rigd may take to answer.
const START_TIMEOUT: Duration = Duration::from_secs(20);
/// A log this big is moved to `rigd.log.1` before the next start.
const LOG_ROTATE_BYTES: u64 = 10 * 1024 * 1024;
const LOG_FILE: &str = "rigd.log";

/// Whether something accepts connections on the local rigd port.
pub fn port_answers(port: u16) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    TcpStream::connect_timeout(&addr, Duration::from_millis(300)).is_ok()
}

/// `<rig home>/logs/rigd.log`: where a rigd the app started writes.
pub fn log_path(home: &Path) -> PathBuf {
    home.join("logs").join(LOG_FILE)
}

/// What [`ensure_running`] did.
#[derive(Debug, PartialEq, Eq)]
pub enum Started {
    /// Something already answered on the port.
    AlreadyRunning,
    /// The app started the bundled rigd.
    Started,
}

/// Makes sure a rigd answers on `port`, starting the bundled one if needed.
/// Errors are sentences for the user and name the log file.
pub fn ensure_running(port: u16, home: &Path, version: &str) -> Result<Started, String> {
    // Two windows (or a retry while a start is still waiting) start one rigd.
    static STARTING: Mutex<()> = Mutex::new(());
    let _guard = STARTING.lock().unwrap_or_else(|p| p.into_inner());
    if port_answers(port) {
        return Ok(Started::AlreadyRunning);
    }
    let bundled = bundled_rigd()?;
    let program = if runs_from_copy(std::env::consts::OS, std::env::var_os("APPIMAGE").is_some()) {
        // A failed copy is not fatal: running the installed file only costs
        // a locked file during the next update.
        prepare_copy(&bundled, &home.join("bin"), version).unwrap_or(bundled)
    } else {
        bundled
    };
    let log = log_path(home);
    let mut child = spawn(&program, home, &log, version)
        .map_err(|e| format!("cannot start {}: {e}", program.display()))?;
    let outcome = wait_for(
        || port_answers(port),
        || match child.try_wait() {
            Ok(Some(status)) => Some(status.to_string()),
            _ => None,
        },
        START_TIMEOUT,
        Duration::from_millis(100),
    );
    // Reap it whenever it ends, so it never lingers as a zombie while the
    // app runs. The app does not stop it (see the module docs).
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    let detail = |what: String| {
        let tail = fs::read_to_string(&log)
            .map(|text| log_tail(&text, 12))
            .unwrap_or_default();
        let mut msg = format!("{what}. Its log is {}", log.display());
        if !tail.is_empty() {
            msg.push_str(":\n");
            msg.push_str(&tail);
        }
        msg
    };
    match outcome {
        Wait::Ready => Ok(Started::Started),
        Wait::Exited(status) => Err(detail(format!(
            "rigd stopped right after starting ({status})"
        ))),
        Wait::TimedOut => Err(detail(format!(
            "rigd did not answer on port {port} within {} s",
            START_TIMEOUT.as_secs()
        ))),
    }
}

/// The rigd bundled with the app: next to its executable, where Tauri puts
/// `bundle.externalBin` in every installer and in `target/<profile>`.
fn bundled_rigd() -> Result<PathBuf, String> {
    let exe =
        std::env::current_exe().map_err(|e| format!("cannot find the app's own path: {e}"))?;
    let dir = exe.parent().ok_or("the app's path has no folder")?;
    let path = dir.join(format!("rigd{}", std::env::consts::EXE_SUFFIX));
    match fs::metadata(&path) {
        Ok(meta) if meta.len() > 0 => Ok(path),
        Ok(_) => Err(format!(
            "this build of the app has no rigd ({} is an empty placeholder): run `npm run sidecar` \
             in app/ and build again, or start rigd yourself",
            path.display()
        )),
        Err(_) => Err(format!(
            "rigd is not installed next to the app ({}); reinstall rig or start rigd yourself",
            path.display()
        )),
    }
}

/// Whether rigd should run from a copy instead of the installed file:
/// Windows locks a running executable (updates and uninstalls could not
/// replace it), and an AppImage's files vanish when the app quits.
pub fn runs_from_copy(os: &str, appimage: bool) -> bool {
    os == "windows" || (os == "linux" && appimage)
}

/// `rigd-<app version>[.exe]`: one copy per app version, so an update
/// never has to overwrite a copy that is still running.
pub fn copy_name(version: &str, exe_suffix: &str) -> String {
    format!("rigd-{version}{exe_suffix}")
}

/// Copies `bundled` to `bin_dir` (unless an identical copy is there) and
/// deletes copies of other versions that are not running.
fn prepare_copy(bundled: &Path, bin_dir: &Path, version: &str) -> io::Result<PathBuf> {
    fs::create_dir_all(bin_dir)?;
    let name = copy_name(version, std::env::consts::EXE_SUFFIX);
    let dest = bin_dir.join(&name);
    if !same_contents(bundled, &dest) {
        let tmp = bin_dir.join(format!("{name}.tmp"));
        fs::copy(bundled, &tmp)?;
        fs::rename(&tmp, &dest)?;
    }
    if let Ok(entries) = fs::read_dir(bin_dir) {
        for entry in entries.flatten() {
            let file = entry.file_name().to_string_lossy().into_owned();
            if is_stale_copy(&file, &name) {
                // A copy that still runs is locked on Windows; it goes next time.
                let _ = fs::remove_file(entry.path());
            }
        }
    }
    Ok(dest)
}

/// Another version's copy (or a leftover temporary file), not `current`.
pub fn is_stale_copy(file: &str, current: &str) -> bool {
    file != current && file.starts_with("rigd-")
}

fn same_contents(a: &Path, b: &Path) -> bool {
    match (fs::metadata(a), fs::metadata(b)) {
        (Ok(ma), Ok(mb)) if ma.len() == mb.len() => {
            matches!((fs::read(a), fs::read(b)), (Ok(x), Ok(y)) if x == y)
        }
        _ => false,
    }
}

/// Opens the log for appending, moving a big one aside first.
fn open_log(log: &Path) -> io::Result<File> {
    if let Some(dir) = log.parent() {
        fs::create_dir_all(dir)?;
    }
    if fs::metadata(log).is_ok_and(|m| m.len() > LOG_ROTATE_BYTES) {
        let _ = fs::rename(log, log.with_extension("log.1"));
    }
    OpenOptions::new().create(true).append(true).open(log)
}

fn spawn(program: &Path, home: &Path, log: &Path, version: &str) -> io::Result<Child> {
    let mut out = open_log(log)?;
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    writeln!(
        out,
        "--- rig app {version} starts {} (unix time {secs}) ---",
        program.display()
    )?;
    let err = out.try_clone()?;
    let mut cmd = command(program);
    cmd.stdin(Stdio::null())
        .stdout(out)
        .stderr(err)
        // Not the app's folder: a process's working folder cannot be
        // deleted on Windows, which would block uninstalls.
        .current_dir(home);
    detach_and_spawn(&mut cmd)
}

/// On macOS and Linux, through the user's login shell when it is a POSIX
/// one: an app started from the Dock or a launcher gets a minimal `PATH`,
/// and agents (claude, git, Homebrew tools) must see the user's own.
#[cfg(unix)]
fn command(program: &Path) -> Command {
    let shell = std::env::var("SHELL").unwrap_or_default();
    if login_shell_is_posix(&shell) {
        let mut cmd = Command::new(&shell);
        cmd.args(["-l", "-c", "exec \"$0\""]).arg(program);
        cmd
    } else {
        Command::new(program)
    }
}

#[cfg(not(unix))]
fn command(program: &Path) -> Command {
    Command::new(program)
}

/// Shells known to take `-l -c 'exec "$0"' <program>`.
#[cfg_attr(not(unix), allow(dead_code))]
pub fn login_shell_is_posix(shell: &str) -> bool {
    let name = shell.rsplit('/').next().unwrap_or("");
    shell.starts_with('/') && matches!(name, "sh" | "bash" | "zsh" | "dash" | "ksh")
}

#[cfg(windows)]
fn detach_and_spawn(cmd: &mut Command) -> io::Result<Child> {
    use std::os::windows::process::CommandExt;
    // No console window (rigd is a console program; its children share the
    // hidden console, so they do not flash one either), and Ctrl+C or
    // Ctrl+Break aimed at the app's group do not reach it.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    // Out of the app's job object, if it is in one that kills its members
    // when it closes (some launchers do that). Refused when the job does
    // not allow it, so then start it without.
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    const ERROR_ACCESS_DENIED: i32 = 5;
    let base = CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP;
    match cmd.creation_flags(base | CREATE_BREAKAWAY_FROM_JOB).spawn() {
        Err(e) if e.raw_os_error() == Some(ERROR_ACCESS_DENIED) => cmd.creation_flags(base).spawn(),
        other => other,
    }
}

#[cfg(unix)]
fn detach_and_spawn(cmd: &mut Command) -> io::Result<Child> {
    use std::os::unix::process::CommandExt;
    // Its own process group: a Ctrl+C or hang-up sent to the terminal that
    // started the app (`npm run tauri dev`) does not stop it.
    cmd.process_group(0).spawn()
}

/// How a wait ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Wait {
    Ready,
    /// The process ended first; its exit status.
    Exited(String),
    TimedOut,
}

/// Polls `ready` every `step` until it is true, `exited` reports an exit,
/// or `timeout` passes.
pub fn wait_for(
    mut ready: impl FnMut() -> bool,
    mut exited: impl FnMut() -> Option<String>,
    timeout: Duration,
    step: Duration,
) -> Wait {
    let start = Instant::now();
    loop {
        if ready() {
            return Wait::Ready;
        }
        if let Some(status) = exited() {
            // It may have answered just before exiting (a second rigd that
            // lost the race for the port exits, while the first answers).
            return if ready() {
                Wait::Ready
            } else {
                Wait::Exited(status)
            };
        }
        if start.elapsed() >= timeout {
            return Wait::TimedOut;
        }
        std::thread::sleep(step);
    }
}

/// The last `lines` lines of a log, for an error message.
pub fn log_tail(text: &str, lines: usize) -> String {
    let all: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn a_listening_port_answers_and_a_closed_one_does_not() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(port_answers(port));
        drop(listener);
        assert!(!port_answers(port));
    }

    #[test]
    fn an_answering_port_is_used_without_starting_anything() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let home = tempfile::tempdir().unwrap();
        // The test binary has no rigd next to it; reaching the start would fail.
        assert_eq!(
            ensure_running(port, home.path(), "0.0.0"),
            Ok(Started::AlreadyRunning)
        );
        assert!(!log_path(home.path()).exists());
    }

    #[test]
    fn copies_on_windows_and_from_an_appimage_only() {
        assert!(runs_from_copy("windows", false));
        assert!(runs_from_copy("linux", true));
        assert!(!runs_from_copy("linux", false));
        assert!(!runs_from_copy("macos", false));
    }

    #[test]
    fn copies_are_per_version_and_old_ones_are_stale() {
        let current = copy_name("0.2.0", ".exe");
        assert_eq!(current, "rigd-0.2.0.exe");
        assert!(is_stale_copy("rigd-0.1.0.exe", &current));
        assert!(is_stale_copy("rigd-0.2.0.exe.tmp", &current));
        assert!(!is_stale_copy("rigd-0.2.0.exe", &current));
        assert!(!is_stale_copy("notes.txt", &current));
    }

    #[test]
    fn prepare_copy_copies_once_and_removes_other_versions() {
        let dir = tempfile::tempdir().unwrap();
        let bundled = dir.path().join("bundled");
        fs::write(&bundled, b"rigd v2").unwrap();
        let bin = dir.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        let old = bin.join(copy_name("0.1.0", std::env::consts::EXE_SUFFIX));
        fs::write(&old, b"rigd v1").unwrap();

        let dest = prepare_copy(&bundled, &bin, "0.2.0").unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"rigd v2");
        assert!(!old.exists());

        // Same contents: left alone. Different (a rebuilt dev rigd): replaced.
        let modified = fs::metadata(&dest).unwrap().modified().unwrap();
        prepare_copy(&bundled, &bin, "0.2.0").unwrap();
        assert_eq!(fs::metadata(&dest).unwrap().modified().unwrap(), modified);
        fs::write(&bundled, b"rigd v3").unwrap();
        prepare_copy(&bundled, &bin, "0.2.0").unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"rigd v3");
    }

    #[test]
    fn a_big_log_is_moved_aside() {
        let dir = tempfile::tempdir().unwrap();
        let log = log_path(dir.path());
        drop(open_log(&log).unwrap());
        let big = File::options().write(true).open(&log).unwrap();
        big.set_len(LOG_ROTATE_BYTES + 1).unwrap();
        drop(big);
        drop(open_log(&log).unwrap());
        assert_eq!(fs::metadata(&log).unwrap().len(), 0);
        assert!(log.with_extension("log.1").exists());
    }

    #[test]
    fn waiting_ends_on_ready_exit_or_timeout() {
        let step = Duration::from_millis(1);
        let mut polls = 0;
        let ready = wait_for(
            || {
                polls += 1;
                polls >= 3
            },
            || None,
            Duration::from_secs(5),
            step,
        );
        assert_eq!(ready, Wait::Ready);
        assert_eq!(
            wait_for(
                || false,
                || Some("exit code: 1".into()),
                Duration::from_secs(5),
                step
            ),
            Wait::Exited("exit code: 1".into())
        );
        assert_eq!(
            wait_for(|| false, || None, Duration::from_millis(20), step),
            Wait::TimedOut
        );
    }

    #[test]
    fn the_log_tail_skips_blank_lines() {
        assert_eq!(log_tail("a\n\nb\nc\n", 2), "b\nc");
        assert_eq!(log_tail("only\n", 5), "only");
        assert_eq!(log_tail("", 5), "");
    }

    #[test]
    fn only_posix_login_shells_wrap_rigd() {
        assert!(login_shell_is_posix("/bin/zsh"));
        assert!(login_shell_is_posix("/usr/local/bin/bash"));
        assert!(!login_shell_is_posix("/opt/homebrew/bin/fish"));
        assert!(!login_shell_is_posix("zsh"));
        assert!(!login_shell_is_posix(""));
    }
}
