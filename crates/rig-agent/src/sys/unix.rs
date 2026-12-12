//! Unix sessions with `pty-process`.

use std::io::{Read, Write};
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
    // `spawn` consumes our copy of the child side, so the reader sees the
    // end of output when the program exits.
    let mut child = command.spawn(pts).map_err(|e| AgentError::Spawn {
        cmd: options.cmd.clone(),
        message: e.to_string(),
    })?;

    let exited = Arc::new(AtomicBool::new(false));
    let killer = UnixKiller {
        pid: Pid::from_child(&child),
        exited: Arc::clone(&exited),
    };
    let wait = move || {
        use std::os::unix::process::ExitStatusExt;
        let status = child.wait();
        exited.store(true, Ordering::SeqCst);
        match status {
            Ok(status) if status.signal().is_some() => None,
            Ok(status) => status.code(),
            Err(e) => {
                tracing::warn!("waiting for agent failed: {e}");
                None
            }
        }
    };

    let pty = Arc::new(pty);
    Ok(Spawned {
        reader: Box::new(SharedPty(Arc::clone(&pty))),
        writer: Box::new(SharedPty(Arc::clone(&pty))),
        terminal: Box::new(SharedPty(pty)),
        killer: Box::new(killer),
        wait: Box::new(wait),
    })
}
