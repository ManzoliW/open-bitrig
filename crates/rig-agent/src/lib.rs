//! Agent sessions: a command running in a pseudo-terminal (ConPTY on
//! Windows), with its output kept in a scrollback buffer and broadcast to
//! whoever is attached.
//!
//! Two threads serve each session. The reader copies terminal output into the
//! scrollback and the broadcast channel. The waiter waits for the process to
//! end, closes the terminal (which ends the reader on Windows), waits briefly
//! for the reader to drain, then publishes the exit. So [`Event::Exit`] comes
//! after the last [`Event::Output`], unless a leftover background process
//! keeps the terminal open, in which case the exit is published anyway after
//! [`DRAIN_TIMEOUT`].

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::time::Duration;

use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use tokio::sync::broadcast;

/// Most output bytes kept for redrawing an attached screen.
pub const SCROLLBACK_LIMIT: usize = 512 * 1024;

/// How long to wait for remaining output after the process ends.
pub const DRAIN_TIMEOUT: Duration = Duration::from_secs(2);

const CHANNEL_CAPACITY: usize = 1024;

#[derive(Debug, thiserror::Error)]
pub enum AgentError {
    #[error("cannot open a terminal: {0}")]
    Pty(String),
    #[error("cannot start `{cmd}`: {message}")]
    Spawn { cmd: String, message: String },
    #[error("the session has ended")]
    Ended,
    #[error("terminal I/O failed: {0}")]
    Io(#[from] std::io::Error),
}

/// What to run.
#[derive(Debug, Clone)]
pub struct SpawnOptions {
    pub cmd: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    /// Extra environment variables, on top of `rigd`'s own.
    pub env: Vec<(String, String)>,
    pub cols: u16,
    pub rows: u16,
}

/// Process state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Running,
    /// `None` when the process was ended by a signal.
    Exited(Option<i32>),
}

/// Something that happened in a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Output(Arc<[u8]>),
    Exit(Option<i32>),
}

/// A running or finished agent session. Cloning gives another handle to the
/// same session.
#[derive(Clone)]
pub struct Session {
    inner: Arc<Inner>,
}

struct Inner {
    state: Mutex<State>,
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    writer: Mutex<Option<Box<dyn Write + Send>>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
}

struct State {
    scrollback: VecDeque<u8>,
    status: Status,
    events: broadcast::Sender<Event>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic in another thread must not take the whole session down.
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Session {
    /// Starts `options.cmd` in a new terminal.
    pub fn spawn(options: SpawnOptions) -> Result<Self, AgentError> {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: options.rows.max(1),
                cols: options.cols.max(1),
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| AgentError::Pty(e.to_string()))?;

        let mut command = CommandBuilder::new(&options.cmd);
        command.args(&options.args);
        command.cwd(&options.cwd);
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");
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
        // Our copy of the terminal's child side must close, or the reader
        // never sees the end of output.
        drop(pair.slave);

        let reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| AgentError::Pty(e.to_string()))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|e| AgentError::Pty(e.to_string()))?;
        let killer = child.clone_killer();

        let (events, _) = broadcast::channel(CHANNEL_CAPACITY);
        let inner = Arc::new(Inner {
            state: Mutex::new(State {
                scrollback: VecDeque::new(),
                status: Status::Running,
                events,
            }),
            master: Mutex::new(Some(pair.master)),
            writer: Mutex::new(Some(writer)),
            killer: Mutex::new(killer),
        });

        let (drained_tx, drained_rx) = mpsc::channel::<()>();
        let reader_inner = Arc::clone(&inner);
        std::thread::Builder::new()
            .name("agent-reader".into())
            .spawn(move || read_output(reader, &reader_inner, drained_tx))?;

        let waiter_inner = Arc::clone(&inner);
        std::thread::Builder::new()
            .name("agent-waiter".into())
            .spawn(move || {
                let code = match child.wait() {
                    Ok(status) if status.signal().is_some() => None,
                    Ok(status) => i32::try_from(status.exit_code()).ok(),
                    Err(e) => {
                        tracing::warn!("waiting for agent failed: {e}");
                        None
                    }
                };
                // Closing the terminal ends the reader on Windows (ConPTY).
                lock(&waiter_inner.writer).take();
                lock(&waiter_inner.master).take();
                let _ = drained_rx.recv_timeout(DRAIN_TIMEOUT);

                let mut state = lock(&waiter_inner.state);
                state.status = Status::Exited(code);
                let _ = state.events.send(Event::Exit(code));
            })?;

        Ok(Self { inner })
    }

    pub fn status(&self) -> Status {
        lock(&self.inner.state).status
    }

    /// The output so far, the status, and a receiver for what comes next.
    /// Nothing is lost or repeated between the scrollback and the receiver.
    pub fn attach(&self) -> (Vec<u8>, Status, broadcast::Receiver<Event>) {
        let state = lock(&self.inner.state);
        let scrollback = state.scrollback.iter().copied().collect();
        (scrollback, state.status, state.events.subscribe())
    }

    /// Sends bytes to the process, as if typed.
    pub fn write(&self, data: &[u8]) -> Result<(), AgentError> {
        let mut writer = lock(&self.inner.writer);
        let writer = writer.as_mut().ok_or(AgentError::Ended)?;
        writer.write_all(data)?;
        writer.flush()?;
        Ok(())
    }

    pub fn resize(&self, cols: u16, rows: u16) -> Result<(), AgentError> {
        let master = lock(&self.inner.master);
        let master = master.as_ref().ok_or(AgentError::Ended)?;
        master
            .resize(PtySize {
                rows: rows.max(1),
                cols: cols.max(1),
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| AgentError::Pty(e.to_string()))
    }

    /// Ends the process. Does nothing if it already ended.
    pub fn kill(&self) -> Result<(), AgentError> {
        if self.status() != Status::Running {
            return Ok(());
        }
        match lock(&self.inner.killer).kill() {
            Ok(()) => Ok(()),
            // It may have ended between the check and the kill.
            Err(_) if self.status() != Status::Running => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    /// Waits until the process has ended and returns its exit code.
    pub async fn wait(&self) -> Option<i32> {
        let (_, status, mut events) = self.attach();
        if let Status::Exited(code) = status {
            return code;
        }
        loop {
            match events.recv().await {
                Ok(Event::Exit(code)) => return code,
                Ok(Event::Output(_)) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    }
}

fn read_output(mut reader: Box<dyn Read + Send>, inner: &Inner, drained: mpsc::Sender<()>) {
    let mut buf = [0u8; 8192];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                let chunk: Arc<[u8]> = Arc::from(&buf[..n]);
                let mut state = lock(&inner.state);
                state.scrollback.extend(chunk.iter());
                let excess = state.scrollback.len().saturating_sub(SCROLLBACK_LIMIT);
                state.scrollback.drain(..excess);
                let _ = state.events.send(Event::Output(chunk));
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            // Linux reports EIO once the process side closes: that is the end.
            Err(_) => break,
        }
    }
    let _ = drained.send(());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(cmd: &str, args: &[&str]) -> SpawnOptions {
        SpawnOptions {
            cmd: cmd.to_owned(),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
            cwd: std::env::temp_dir(),
            env: vec![("RIG_TEST_VAR".into(), "from-rig".into())],
            cols: 80,
            rows: 24,
        }
    }

    /// A shell command line for this OS.
    fn shell(script: &str) -> SpawnOptions {
        if cfg!(windows) {
            options("cmd", &["/C", script])
        } else {
            options("sh", &["-c", script])
        }
    }

    fn text(session: &Session) -> String {
        String::from_utf8_lossy(&session.attach().0).into_owned()
    }

    #[tokio::test]
    async fn output_and_exit_code_are_captured() {
        let var = if cfg!(windows) {
            "%RIG_TEST_VAR%"
        } else {
            "$RIG_TEST_VAR"
        };
        let session = Session::spawn(shell(&format!("echo hello {var} && exit 3"))).unwrap();
        assert_eq!(session.wait().await, Some(3));
        assert_eq!(session.status(), Status::Exited(Some(3)));
        let out = text(&session);
        assert!(out.contains("hello from-rig"), "output was {out:?}");
    }

    #[tokio::test]
    async fn exit_comes_after_all_output() {
        let session = Session::spawn(shell("echo one && echo two")).unwrap();
        let (_, _, mut events) = session.attach();
        let mut seen = Vec::new();
        loop {
            match events.recv().await.unwrap() {
                Event::Output(chunk) => seen.extend_from_slice(&chunk),
                Event::Exit(code) => {
                    assert_eq!(code, Some(0));
                    break;
                }
            }
        }
        let seen = String::from_utf8_lossy(&seen);
        // Whatever was not yet in the scrollback at attach time arrived as events.
        let all = text(&session);
        assert!(all.contains("two"), "{all:?}");
        assert!(all.ends_with(&*seen), "{all:?} / {seen:?}");
    }

    #[tokio::test]
    async fn missing_command_is_an_error() {
        let result = Session::spawn(options("rig-no-such-command-xyz", &[]));
        // Some systems fail at spawn, others start and exit non-zero.
        if let Ok(session) = result {
            assert_ne!(session.wait().await, Some(0));
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn input_reaches_the_process() {
        let session = Session::spawn(shell("read line; echo got:$line")).unwrap();
        session.write(b"ping\r").unwrap();
        assert_eq!(session.wait().await, Some(0));
        assert!(text(&session).contains("got:ping"), "{:?}", text(&session));
        assert!(matches!(session.write(b"x"), Err(AgentError::Ended)));
    }

    #[tokio::test]
    async fn kill_ends_a_running_process() {
        let session = if cfg!(windows) {
            Session::spawn(options("ping", &["-n", "30", "127.0.0.1"])).unwrap()
        } else {
            Session::spawn(options("sleep", &["30"])).unwrap()
        };
        session.resize(100, 40).unwrap();
        assert_eq!(session.status(), Status::Running);
        session.kill().unwrap();
        tokio::time::timeout(Duration::from_secs(10), session.wait())
            .await
            .expect("process did not end");
        assert!(matches!(session.status(), Status::Exited(_)));
        session.kill().unwrap();
    }
}
