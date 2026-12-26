//! A provider's CLI as a child process that speaks JSON, one value a line.

use std::io;
use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::mpsc;

/// A tool's result can be a whole file or an image.
const MAX_LINE: u64 = 32 * 1024 * 1024;

/// Keeps a console window from flashing up on Windows.
pub(crate) fn hide_window(cmd: &mut Command) {
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    #[cfg(not(windows))]
    let _ = cmd;
}

/// Dropping it kills the CLI and everything it started.
pub(crate) struct JsonProcess {
    child: Child,
    /// For the process group, after the child itself is gone.
    pid: Option<u32>,
    stdin: Option<ChildStdin>,
    lines: mpsc::Receiver<Value>,
}

impl JsonProcess {
    /// Its stderr is dropped: it can hold credentials.
    pub fn spawn(mut cmd: Command) -> io::Result<Self> {
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);
        let mut child = cmd.spawn()?;
        let stdin = child.stdin.take();
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("no stdout"))?;
        let (tx, lines) = mpsc::channel(64);
        tokio::spawn(async move {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut line = Vec::new();
                let read = (&mut reader)
                    .take(MAX_LINE)
                    .read_until(b'\n', &mut line)
                    .await;
                if !matches!(read, Ok(n) if n > 0) || line.last() != Some(&b'\n') {
                    return; // closed, or a line without an end
                }
                // A CLI may print a warning between its messages.
                if let Ok(value) = serde_json::from_slice(&line)
                    && tx.send(value).await.is_err()
                {
                    return;
                }
            }
        });
        Ok(Self {
            pid: child.id(),
            child,
            stdin,
            lines,
        })
    }

    pub async fn write(&mut self, value: &Value) -> io::Result<()> {
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| io::Error::other("stdin is closed"))?;
        let mut line = serde_json::to_vec(value)?;
        line.push(b'\n');
        stdin.write_all(&line).await?;
        stdin.flush().await
    }

    /// The next message; `None` once the CLI has closed its output.
    pub async fn next(&mut self) -> Option<Value> {
        self.lines.recv().await
    }

    /// Closes stdin and gives the CLI a moment to save its session.
    pub async fn finish(mut self) {
        self.stdin = None;
        let _ = tokio::time::timeout(Duration::from_secs(5), async {
            // Read on, or it could block on its last words.
            while self.lines.recv().await.is_some() {}
            self.child.wait().await
        })
        .await;
    }
}

impl Drop for JsonProcess {
    fn drop(&mut self) {
        let Some(pid) = self.pid else { return };
        #[cfg(unix)]
        {
            use rustix::process::{Pid, Signal, kill_process_group};
            // The group outlives its leader while anything in it runs, and
            // its number is not given to a new process until then.
            if let Some(group) = i32::try_from(pid).ok().and_then(Pid::from_raw) {
                let _ = kill_process_group(group, Signal::KILL);
            }
        }
        #[cfg(windows)]
        // Only while the CLI runs: a finished one's number may be reused.
        if matches!(self.child.try_wait(), Ok(None)) {
            use std::os::windows::process::CommandExt;
            let _ = std::process::Command::new("taskkill")
                .args(["/T", "/F", "/PID", &pid.to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(0x0800_0000)
                .status();
        }
    }
}
