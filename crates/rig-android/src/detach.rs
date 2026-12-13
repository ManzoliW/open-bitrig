//! Starting a program that outlives rigd (the emulator).
//!
//! On Windows, `CreateProcess` as Rust's std calls it passes *every*
//! inheritable handle of rigd to the child, not just the stdio it is
//! given. rigd's own stdin/stdout/stderr are usually inheritable (they were
//! inherited from rigd's parent), so a child started directly keeps them
//! open for as long as it runs: whoever reads rigd's output (a terminal
//! pipe, `cargo test`, a supervisor) never sees it end. The emulator runs
//! for hours, so it is started through `Start-Process`, which goes through
//! `ShellExecuteEx` and inherits nothing; it is also out of rigd's console
//! and process group, so it does not die with rigd.
//!
//! The adb server has the same problem: `adb` starts it on first use and it
//! keeps whatever the `adb` client inherited, so it is started the same way.
//!
//! On Unix, std opens its descriptors close-on-exec, so a plain spawn in a
//! process group of its own is enough.

use std::path::Path;

use crate::AndroidError;

pub(crate) struct Detached {
    #[cfg(windows)]
    pid: u32,
    #[cfg(not(windows))]
    child: std::process::Child,
}

impl Detached {
    /// Starts `program args...`; its output goes to `log` where possible.
    #[cfg(windows)]
    pub(crate) async fn start(
        tool: &'static str,
        program: &Path,
        args: &[&str],
        _log: &Path,
    ) -> Result<Detached, AndroidError> {
        let quote = |s: &str| format!("'{}'", s.replace('\'', "''"));
        let arg_list: Vec<String> = args.iter().map(|a| quote(a)).collect();
        let script = format!(
            "$p = Start-Process -FilePath {} -ArgumentList {} -WindowStyle Hidden -PassThru; $p.Id",
            quote(&program.to_string_lossy()),
            arg_list.join(",")
        );
        let mut cmd = crate::sdk::command(powershell());
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &script,
        ]);
        let out = crate::sdk::run(tool, cmd, crate::sdk::SHORT).await?;
        let text = String::from_utf8_lossy(&out);
        let pid = text
            .split_whitespace()
            .last()
            .and_then(|p| p.parse().ok())
            .ok_or_else(|| AndroidError::Parse {
                tool,
                message: format!("Start-Process gave no process id: {}", text.trim()),
            })?;
        Ok(Detached { pid })
    }

    #[cfg(not(windows))]
    pub(crate) async fn start(
        tool: &'static str,
        program: &Path,
        args: &[&str],
        log: &Path,
    ) -> Result<Detached, AndroidError> {
        use std::os::unix::process::CommandExt;
        use std::process::Stdio;

        let mut cmd = std::process::Command::new(program);
        cmd.args(args).stdin(Stdio::null()).process_group(0);
        match std::fs::File::create(log).and_then(|f| Ok((f.try_clone()?, f))) {
            Ok((out, err)) => {
                cmd.stdout(out).stderr(err);
            }
            Err(_) => {
                cmd.stdout(Stdio::null()).stderr(Stdio::null());
            }
        }
        let child = cmd
            .spawn()
            .map_err(|source| AndroidError::Spawn { tool, source })?;
        Ok(Detached { child })
    }

    /// `Some(how)` once the program has stopped.
    #[cfg(windows)]
    pub(crate) async fn exited(&mut self) -> Option<String> {
        let mut cmd = crate::sdk::command("tasklist");
        cmd.args(["/FI", &format!("PID eq {}", self.pid), "/FO", "CSV", "/NH"]);
        let out = crate::sdk::run("tasklist", cmd, crate::sdk::SHORT)
            .await
            .ok()?;
        let running = String::from_utf8_lossy(&out).contains(&format!("\"{}\"", self.pid));
        (!running).then(|| format!("process {} ended", self.pid))
    }

    #[cfg(not(windows))]
    pub(crate) async fn exited(&mut self) -> Option<String> {
        match self.child.try_wait() {
            Ok(Some(status)) => Some(status.to_string()),
            _ => None,
        }
    }

    /// Lets it run on its own.
    pub(crate) fn release(self) {
        #[cfg(not(windows))]
        {
            // Wait for it in the background so it leaves no zombie.
            let mut child = self.child;
            let _ = std::thread::Builder::new()
                .name("rig-detached-reaper".into())
                .spawn(move || {
                    let _ = child.wait();
                });
        }
    }
}

/// Runs `program args...` to its end without passing it rigd's handles
/// (see the module docs); for `adb start-server`, whose server lives on.
#[cfg(windows)]
pub(crate) async fn run_clean(
    tool: &'static str,
    program: &Path,
    args: &[&str],
) -> Result<(), AndroidError> {
    let quote = |s: &str| format!("'{}'", s.replace('\'', "''"));
    let arg_list: Vec<String> = args.iter().map(|a| quote(a)).collect();
    // `-Wait` would also wait for the server the client leaves running.
    let script = format!(
        "$p = Start-Process -FilePath {} -ArgumentList {} -WindowStyle Hidden -PassThru; $p.WaitForExit()",
        quote(&program.to_string_lossy()),
        arg_list.join(",")
    );
    let mut cmd = crate::sdk::command(powershell());
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        &script,
    ]);
    crate::sdk::run(tool, cmd, crate::sdk::SHORT).await?;
    Ok(())
}

#[cfg(windows)]
fn powershell() -> std::path::PathBuf {
    let system = std::env::var_os("SystemRoot")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| Path::new(r"C:\Windows").to_owned());
    let path = system
        .join("System32")
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe");
    if path.is_file() {
        path
    } else {
        "powershell.exe".into()
    }
}
