//! Starting a program in a pseudo-terminal, per OS.
//!
//! - Unix (macOS, Linux): `pty-process`, which runs only async-signal-safe
//!   code (`setsid`, one `ioctl`) between `fork` and `exec`. portable-pty's
//!   Unix spawn lists `/dev/fd` and allocates there, which can crash the child
//!   when another thread holds the allocator lock at fork time; in a
//!   multi-threaded daemon that happened about one spawn in ten under load.
//! - Windows: portable-pty's ConPTY support.

use std::ffi::OsString;
use std::io::{Read, Write};

use crate::{AgentError, SpawnOptions, env_matches};

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub(crate) use unix::spawn;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::spawn;

/// The terminal's parent side: resizing. Dropping it closes the terminal.
pub(crate) trait Terminal: Send {
    fn resize(&self, cols: u16, rows: u16) -> Result<(), AgentError>;
}

/// Ends the process. Must be safe to call after the process has ended.
pub(crate) trait Killer: Send + Sync {
    fn kill(&self) -> std::io::Result<()>;
}

/// A started program and the handles to drive it.
pub(crate) struct Spawned {
    pub reader: Box<dyn Read + Send>,
    pub writer: Box<dyn Write + Send>,
    pub terminal: Box<dyn Terminal>,
    pub killer: Box<dyn Killer>,
    /// Blocks until the process ends; `None` if it was ended by a signal.
    pub wait: Box<dyn FnOnce() -> Option<i32> + Send>,
}

/// Names of `rigd`'s own variables that match `options.remove_env`.
pub(crate) fn env_to_remove(options: &SpawnOptions) -> Vec<OsString> {
    std::env::vars_os()
        .map(|(key, _)| key)
        .filter(|key| env_matches(&key.to_string_lossy(), &options.remove_env))
        .collect()
}

/// Variables every session gets, before `options.env`.
pub(crate) const TERMINAL_ENV: [(&str, &str); 2] =
    [("TERM", "xterm-256color"), ("COLORTERM", "truecolor")];
