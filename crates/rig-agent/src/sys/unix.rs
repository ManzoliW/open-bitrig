//! Unix sessions with `pty-process`.

use std::io::{Read, Write};
use std::os::fd::AsFd;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use pty_process::Size;
use pty_process::blocking::{Command, Pty};
use rustix::process::{Pid, Signal, kill_process};

use super::{Killer, Spawned, TERMINAL_ENV, Terminal, env_to_remove};
use crate::{AgentError, SpawnOptions};

/// How long a killed program gets to exit after SIGHUP before SIGKILL.
const KILL_GRACE: Duration = Duration::from_secs(3);

/// After the program exits, how long its last output may wait to be read
/// before rig closes its copy of the child side anyway.
const UNREAD_TIMEOUT: Duration = Duration::from_secs(2);

/// The terminal's parent side, shared by the reader, writer and resizer.
/// The terminal closes when the last copy is dropped.
struct SharedPty(Arc<Pty>);

impl Read for SharedPty {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        (&*self.0).read(buf)
    }
}

impl Write for SharedPty {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        (&*self.0).write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        (&*self.0).flush()
    }
}

impl Terminal for SharedPty {
    fn resize(&self, cols: u16, rows: u16) -> Result<(), AgentError> {
        self.0
            .resize(Size::new(rows.max(1), cols.max(1)))
            .map_err(|e| AgentError::Pty(e.to_string()))
    }
}

/// Sends SIGHUP, as a closing terminal would, then SIGKILL if the program is
/// still running after [`KILL_GRACE`].
struct UnixKiller {
    pid: Pid,
    exited: Arc<AtomicBool>,
}

impl Killer for UnixKiller {
    fn kill(&self) -> std::io::Result<()> {
        if self.exited.load(Ordering::SeqCst) {
            return Ok(());
        }
        kill_process(self.pid, Signal::HUP)?;
        let (pid, exited) = (self.pid, Arc::clone(&self.exited));
        std::thread::Builder::new()
            .name("agent-kill".into())
            .spawn(move || {
                std::thread::sleep(KILL_GRACE);
                // Checked so a reused process id is never signalled.
                if !exited.load(Ordering::SeqCst) {
                    let _ = kill_process(pid, Signal::KILL);
                }
            })?;
        Ok(())
    }
}

/// Waits until the terminal holds no output the reader has yet to read, or
/// `timeout`.
fn wait_until_read(pty: &Pty, timeout: Duration) {
    let start = std::time::Instant::now();
    while start.elapsed() < timeout {
        match rustix::io::ioctl_fionread(pty) {
            Ok(unread) if unread > 0 => std::thread::sleep(Duration::from_millis(5)),
            // All read, or the count is unavailable: stop holding.
            _ => return,
        }
    }
}

pub(crate) fn spawn(options: &SpawnOptions) -> Result<Spawned, AgentError> {
    let pty_err = |e: pty_process::Error| AgentError::Pty(e.to_string());
    let (pty, pts) = pty_process::blocking::open().map_err(pty_err)?;
    pty.resize(Size::new(options.rows.max(1), options.cols.max(1)))
        .map_err(pty_err)?;

    let mut command = Command::new(&options.cmd)
        .args(&options.args)
        .current_dir(&options.cwd);
    for key in env_to_remove(options) {
        command = command.env_remove(key);
    }
    for (key, value) in TERMINAL_ENV {
        command = command.env(key, value);
    }
    for (key, value) in &options.env {
        command = command.env(key, value);
    }
    // rig keeps a copy of the child side open until the program's output has
    // been read. On macOS the last close of the child side (the program
    // exiting) waits about 0.7 s for unread output to be read, then throws
    // it away: on a busy machine whose reader ran late, a program that
    // printed and exited showed nothing (issue #1).
    let held = pts.as_fd().try_clone_to_owned()?;
    let mut child = command.spawn(pts).map_err(|e| AgentError::Spawn {
        cmd: options.cmd.clone(),
        message: e.to_string(),
    })?;

    let exited = Arc::new(AtomicBool::new(false));
    let killer = UnixKiller {
        pid: Pid::from_child(&child),
        exited: Arc::clone(&exited),
    };
    let pty = Arc::new(pty);
    let parent = Arc::clone(&pty);
    let wait = move || {
        use std::os::unix::process::ExitStatusExt;
        let status = child.wait();
        exited.store(true, Ordering::SeqCst);
        // Then the reader sees the end of output once it has read it all.
        wait_until_read(&parent, UNREAD_TIMEOUT);
        drop(held);
        match status {
            Ok(status) if status.signal().is_some() => None,
            Ok(status) => status.code(),
            Err(e) => {
                tracing::warn!("waiting for agent failed: {e}");
                None
            }
        }
    };

    Ok(Spawned {
        reader: Box::new(SharedPty(Arc::clone(&pty))),
        writer: Box::new(SharedPty(Arc::clone(&pty))),
        terminal: Box::new(SharedPty(pty)),
        killer: Box::new(killer),
        wait: Box::new(wait),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The reader may first run after the program has exited (a busy
    /// machine): what it printed must still be there (issue #1).
    #[test]
    fn output_survives_a_reader_that_starts_late() {
        let options = SpawnOptions {
            cmd: "echo".into(),
            args: vec!["late-reader".into()],
            cwd: std::env::temp_dir(),
            env: Vec::new(),
            remove_env: Vec::new(),
            cols: 80,
            rows: 24,
        };
        let Spawned {
            mut reader, wait, ..
        } = spawn(&options).unwrap();
        let waiter = std::thread::spawn(wait);
        // Longer than macOS waits, at the last close of the child side, for
        // unread output before throwing it away (about 0.7 s).
        std::thread::sleep(Duration::from_millis(1000));
        let mut out = Vec::new();
        let _ = reader.read_to_end(&mut out);
        assert_eq!(waiter.join().unwrap(), Some(0));
        let out = String::from_utf8_lossy(&out);
        assert!(out.contains("late-reader"), "read {out:?}");
    }
}
