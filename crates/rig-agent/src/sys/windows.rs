//! Windows sessions with portable-pty's ConPTY support.

use std::sync::Mutex;

use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};

use super::{Killer, Spawned, TERMINAL_ENV, Terminal, env_to_remove};
use crate::{AgentError, SpawnOptions};

fn size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        rows: rows.max(1),
        cols: cols.max(1),
        pixel_width: 0,
        pixel_height: 0,
    }
}

impl Terminal for Box<dyn MasterPty + Send> {
    fn resize(&self, cols: u16, rows: u16) -> Result<(), AgentError> {
        MasterPty::resize(&**self, size(cols, rows)).map_err(|e| AgentError::Pty(e.to_string()))
    }
}

struct WinKiller(Mutex<Box<dyn ChildKiller + Send + Sync>>);

impl Killer for WinKiller {
    fn kill(&self) -> std::io::Result<()> {
        let mut killer = self.0.lock().unwrap_or_else(|p| p.into_inner());
        // portable-pty 0.9 reports a successful TerminateProcess as an error
        // (its check is inverted), so the result means nothing; the waiter
        // reports the exit.
        if let Err(e) = killer.kill() {
            tracing::debug!("ignoring Windows kill result: {e}");
        }
        Ok(())
    }
}

pub(crate) fn spawn(options: &SpawnOptions) -> Result<Spawned, AgentError> {
    let pair = native_pty_system()
        .openpty(size(options.cols, options.rows))
        .map_err(|e| AgentError::Pty(e.to_string()))?;

    let mut command = CommandBuilder::new(&options.cmd);
    command.args(&options.args);
    command.cwd(&options.cwd);
    for key in env_to_remove(options) {
        command.env_remove(key);
    }
    for (key, value) in TERMINAL_ENV {
        command.env(key, value);
    }
    for (key, value) in &options.env {
        command.env(key, value);
    }

    let mut child = pair
        .slave
        .spawn_command(command)
        .map_err(|e| AgentError::Spawn {
            cmd: options.cmd.clone(),
            message: e.to_string(),
        })?;
    drop(pair.slave);

    let reader = pair
        .master
        .try_clone_reader()
        .map_err(|e| AgentError::Pty(e.to_string()))?;
    let writer = pair
        .master
        .take_writer()
        .map_err(|e| AgentError::Pty(e.to_string()))?;
    let killer = WinKiller(Mutex::new(child.clone_killer()));
    let wait = move || match child.wait() {
        Ok(status) => i32::try_from(status.exit_code()).ok(),
        Err(e) => {
            tracing::warn!("waiting for agent failed: {e}");
            None
        }
    };

    Ok(Spawned {
        reader,
        writer,
        terminal: Box::new(pair.master),
        killer: Box::new(killer),
        wait: Box::new(wait),
    })
}
