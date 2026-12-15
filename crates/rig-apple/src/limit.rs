//! Short tool calls with a time limit. `simctl` can hang when CoreSimulator
//! is stuck (a `simctl terminate` once outlived `rig stop` and held up the
//! next run for ten minutes), so every call that waits on a simulator gets
//! one: past it the process is killed and the error names the simulator and
//! how to unstick it.
//!
//! Builds on every OS so its tests run everywhere; `simctl.rs` (macOS) is
//! the only user outside tests.

#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;

use crate::AppleError;

/// How long each `simctl` call may take before it is killed.
pub(crate) mod limits {
    use std::time::Duration;

    /// `simctl list` (CoreSimulator starts on the first call).
    pub const LIST: Duration = Duration::from_secs(60);
    /// `simctl create`.
    pub const CREATE: Duration = Duration::from_secs(120);
    /// `simctl bootstatus -b`: booting and waiting. A 2012 MacBook Pro took
    /// just over 5 minutes for a first boot under load (two simulators and a
    /// runtime install at once), so this is long; it only has to catch a
    /// simulator that is stuck for good.
    pub const BOOT: Duration = Duration::from_secs(900);
    /// `simctl install`.
    pub const INSTALL: Duration = Duration::from_secs(180);
    /// An app that has printed nothing this long after `simctl launch` is
    /// looked for in the simulator; not running means the launch is stuck
    /// (a 2012 MacBook Pro's iPad simulator took the request to open it and
    /// never did).
    pub const START: Duration = Duration::from_secs(120);
    /// `simctl shutdown`, restarting a simulator whose launch got stuck.
    pub const SHUTDOWN: Duration = Duration::from_secs(60);
    /// `simctl spawn … launchctl list`, looking for the app.
    pub const SPAWN: Duration = Duration::from_secs(20);
    /// `simctl terminate`.
    pub const TERMINATE: Duration = Duration::from_secs(10);
    /// `simctl io screenshot`.
    pub const SCREENSHOT: Duration = Duration::from_secs(20);
    /// `clang`, building the CPU-drawn preview's helper (one small file).
    pub const COMPILE: Duration = Duration::from_secs(120);
    /// `plutil`, reading the app's bundle id.
    pub const PLUTIL: Duration = Duration::from_secs(10);
}

/// Runs a short command and returns its stdout; kills it after `after`.
/// `udid` names the simulator it waits on, for the error.
pub(crate) async fn output(
    mut command: Command,
    tool: &'static str,
    udid: Option<&str>,
    after: Duration,
) -> Result<String, AppleError> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // Dropped on a timeout, or when the caller is cancelled: killed.
        .kill_on_drop(true);
    let child = command
        .spawn()
        .map_err(|source| AppleError::Spawn { tool, source })?;
    let out = match tokio::time::timeout(after, child.wait_with_output()).await {
        Ok(out) => out.map_err(|source| AppleError::Spawn { tool, source })?,
        Err(_) => {
            return Err(AppleError::Timeout {
                tool,
                after_s: after.as_secs().max(1),
                udid: udid.map(str::to_owned),
            });
        }
    };
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let message = stderr
            .lines()
            .rfind(|l| !l.trim().is_empty())
            .unwrap_or("no output")
            .trim()
            .to_owned();
        return Err(AppleError::Tool { tool, message });
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// What a timeout says: which call, on which simulator, and the way out.
pub(crate) fn timeout_message(tool: &str, after_s: u64, udid: Option<&str>) -> String {
    match udid {
        Some(udid) => format!(
            "{tool} did not finish in {after_s} s on simulator {udid}; it may be stuck. \
             On the Mac, run `xcrun simctl shutdown {udid}` (or quit Simulator) and try again"
        ),
        None => format!(
            "{tool} did not finish in {after_s} s; the simulator service may be stuck. On the \
             Mac, run `xcrun simctl shutdown all` (or quit Simulator) and try again"
        ),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Instant;

    use super::*;

    /// A command that takes about `secs` seconds, on any OS.
    fn slow(secs: u32) -> Command {
        if cfg!(windows) {
            let mut c = Command::new("ping");
            c.args(["-n", &(secs + 1).to_string(), "127.0.0.1"]);
            c
        } else {
            let mut c = Command::new("sleep");
            c.arg(secs.to_string());
            c
        }
    }

    /// A command that writes `file` after about a second, unless killed
    /// first (the shell itself writes it).
    fn slow_write(file: &Path) -> Command {
        if cfg!(windows) {
            let mut c = Command::new("cmd");
            c.arg("/C").arg(format!(
                "ping -n 3 127.0.0.1 >NUL & echo late> \"{}\"",
                file.display()
            ));
            c
        } else {
            let mut c = Command::new("sh");
            c.arg("-c")
                .arg(format!("sleep 2; echo late > '{}'", file.display()));
            c
        }
    }

    #[tokio::test]
    async fn a_hung_call_times_out_and_names_the_simulator() {
        let started = Instant::now();
        let err = output(
            slow(30),
            "simctl terminate",
            Some("ABCD-1234"),
            Duration::from_millis(300),
        )
        .await
        .unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(10), "it waited");
        let text = err.to_string();
        assert!(text.contains("simctl terminate did not finish"), "{text}");
        assert!(text.contains("ABCD-1234"), "{text}");
        assert!(text.contains("xcrun simctl shutdown ABCD-1234"), "{text}");
    }

    #[tokio::test]
    async fn a_timed_out_call_is_killed() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("late.txt");
        let err = output(
            slow_write(&file),
            "simctl install",
            Some("X"),
            Duration::from_millis(300),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, AppleError::Timeout { .. }), "{err}");
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert!(!file.exists(), "the process lived on after the timeout");
    }

    #[tokio::test]
    async fn a_cancelled_call_is_killed() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("late.txt");
        // A cancel drops the call's future (as `rig stop` does to a run).
        let call = output(slow_write(&file), "simctl launch", None, limits::BOOT);
        let cancelled = tokio::time::timeout(Duration::from_millis(300), call).await;
        assert!(cancelled.is_err());
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert!(!file.exists(), "the process lived on after the cancel");
    }

    #[tokio::test]
    async fn quick_calls_pass_their_output_and_errors() {
        let mut ok = if cfg!(windows) {
            let mut c = Command::new("cmd");
            c.args(["/C", "echo hello"]);
            c
        } else {
            let mut c = Command::new("echo");
            c.arg("hello");
            c
        };
        ok.kill_on_drop(true);
        let text = output(ok, "echo", None, Duration::from_secs(10))
            .await
            .unwrap();
        assert_eq!(text.trim(), "hello");

        let bad = if cfg!(windows) {
            let mut c = Command::new("cmd");
            c.args(["/C", "echo Invalid device: X 1>&2 & exit 1"]);
            c
        } else {
            let mut c = Command::new("sh");
            c.args(["-c", "echo 'Invalid device: X' >&2; exit 1"]);
            c
        };
        let err = output(bad, "simctl boot", Some("X"), Duration::from_secs(10))
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("Invalid device: X"), "{err}");
        assert!(timeout_message("simctl list", 60, None).contains("shutdown all"));
    }
}
