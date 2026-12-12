//! Agent sessions: a command running in a pseudo-terminal (ConPTY on
//! Windows), with its output kept in a scrollback buffer and broadcast to
//! whoever is attached. How the terminal is opened per OS is in [`sys`].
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

use tokio::sync::broadcast;

mod sys;

/// Most output bytes kept for redrawing an attached screen.
pub const SCROLLBACK_LIMIT: usize = 512 * 1024;

/// How long to wait for remaining output after the process ends.
pub const DRAIN_TIMEOUT: Duration = Duration::from_secs(2);

/// "Where is the cursor?" (DSR 6). On Windows, ConPTY asks this once at start
/// and holds the program until it gets an answer.
const CURSOR_QUERY: &[u8] = b"\x1b[6n";

/// Answer to [`CURSOR_QUERY`]: top-left corner.
const CURSOR_REPLY: &[u8] = b"\x1b[1;1R";

/// How much early output is searched for ConPTY's start-up cursor query.
const STARTUP_QUERY_WINDOW: usize = 4096;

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
    /// Variables of `rigd`'s own not to pass on: exact names, or prefixes
    /// ending in `*`. Matched without regard to case, as Windows does.
    pub remove_env: Vec<String>,
    pub cols: u16,
    pub rows: u16,
}

/// True if `name` matches one of `patterns` (see [`SpawnOptions::remove_env`]).
pub fn env_matches(name: &str, patterns: &[String]) -> bool {
    let name = name.to_ascii_uppercase();
    patterns.iter().any(|pattern| {
        let pattern = pattern.to_ascii_uppercase();
        match pattern.strip_suffix('*') {
            Some(prefix) => name.starts_with(prefix),
            None => name == pattern,
        }
    })
}

/// Removes complete terminal replies (DCS, OSC, APC, PM and SOS strings) from
/// one input write.
///
/// When a terminal attached to a session receives a query from the program
/// (such as XTVERSION), it answers on its input, and the answer reaches
/// [`Session::write`]. On Windows, ConPTY cannot parse these strings: it drops
/// the escape byte and types the rest into the program. Nobody types such a
/// string by hand, and a terminal sends each answer in one piece, so only
/// strings that start and end within `data` are removed. An Esc key press
/// followed by `]` in a later write is left alone.
pub fn strip_terminal_replies(data: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    const ESC: u8 = 0x1b;
    const BEL: u8 = 0x07;
    let is_string_start = |b: u8| matches!(b, b'P' | b']' | b'_' | b'^' | b'X');

    let mut out: Option<Vec<u8>> = None;
    let mut i = 0;
    while i < data.len() {
        if data[i] == ESC && data.get(i + 1).copied().is_some_and(is_string_start) {
            // Find the terminator: BEL or ESC \ (string terminator).
            let mut j = i + 2;
            let end = loop {
                match data.get(j) {
                    None => break None,
                    Some(&BEL) => break Some(j + 1),
                    Some(&ESC) if data.get(j + 1) == Some(&b'\\') => break Some(j + 2),
                    Some(_) => j += 1,
                }
            };
            if let Some(end) = end {
                // Keep what came before; skip the reply.
                out.get_or_insert_with(|| data[..i].to_vec());
                i = end;
                continue;
            }
        }
        if let Some(kept) = out.as_mut() {
            kept.push(data[i]);
        }
        i += 1;
    }
    match out {
        Some(kept) => std::borrow::Cow::Owned(kept),
        None => std::borrow::Cow::Borrowed(data),
    }
}

/// Process state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Running,
    /// `None` when the process was killed (by [`Session::kill`] or a signal).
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
    terminal: Mutex<Option<Box<dyn sys::Terminal>>>,
    writer: Mutex<Option<Box<dyn Write + Send>>>,
    killer: Box<dyn sys::Killer>,
    /// Set by [`Session::kill`], so a killed process reports no exit code on
    /// every OS (Windows would otherwise report 1).
    killed: std::sync::atomic::AtomicBool,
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
        let sys::Spawned {
            reader,
            writer,
            terminal,
            killer,
            wait,
        } = sys::spawn(&options)?;

        let (events, _) = broadcast::channel(CHANNEL_CAPACITY);
        let inner = Arc::new(Inner {
            state: Mutex::new(State {
                scrollback: VecDeque::new(),
                status: Status::Running,
                events,
            }),
            terminal: Mutex::new(Some(terminal)),
            writer: Mutex::new(Some(writer)),
            killer,
            killed: std::sync::atomic::AtomicBool::new(false),
        });

        let (drained_tx, drained_rx) = mpsc::channel::<()>();
        let reader_inner = Arc::clone(&inner);
        std::thread::Builder::new()
            .name("agent-reader".into())
            .spawn(move || read_output(reader, &reader_inner, drained_tx, cfg!(windows)))?;

        let waiter_inner = Arc::clone(&inner);
        std::thread::Builder::new()
            .name("agent-waiter".into())
            .spawn(move || {
                let code = wait();
                // Closing the terminal ends the reader on Windows (ConPTY).
                lock(&waiter_inner.writer).take();
                lock(&waiter_inner.terminal).take();
                let _ = drained_rx.recv_timeout(DRAIN_TIMEOUT);

                let killed = waiter_inner
                    .killed
                    .load(std::sync::atomic::Ordering::SeqCst);
                let code = if killed { None } else { code };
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
    ///
    /// On Windows, complete terminal replies are removed first (see
    /// [`strip_terminal_replies`]). Send each burst of input in one call.
    pub fn write(&self, data: &[u8]) -> Result<(), AgentError> {
        let data = if cfg!(windows) {
            strip_terminal_replies(data)
        } else {
            std::borrow::Cow::Borrowed(data)
        };
        if data.is_empty() {
            return Ok(());
        }
        let mut writer = lock(&self.inner.writer);
        let writer = writer.as_mut().ok_or(AgentError::Ended)?;
        writer.write_all(&data)?;
        writer.flush()?;
        Ok(())
    }

    pub fn resize(&self, cols: u16, rows: u16) -> Result<(), AgentError> {
        let terminal = lock(&self.inner.terminal);
        terminal
            .as_ref()
            .ok_or(AgentError::Ended)?
            .resize(cols, rows)
    }

    /// Ends the process. Does nothing if it already ended.
    pub fn kill(&self) -> Result<(), AgentError> {
        if self.status() != Status::Running {
            return Ok(());
        }
        self.inner
            .killed
            .store(true, std::sync::atomic::Ordering::SeqCst);
        match self.inner.killer.kill() {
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

/// Copies terminal output into the scrollback and to attached clients.
///
/// With `answer_startup_query` (Windows), the first cursor-position query in
/// the early output is answered here and removed from the output. Otherwise
/// the program would wait for an answer only an attached terminal could give,
/// and a terminal that attaches later would answer it again from the
/// scrollback, typing stray characters into the program.
fn read_output(
    mut reader: Box<dyn Read + Send>,
    inner: &Inner,
    drained: mpsc::Sender<()>,
    answer_startup_query: bool,
) {
    let mut buf = [0u8; 8192];
    let mut watching = answer_startup_query;
    let mut seen = 0usize;
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            // Linux reports EIO once the process side closes: that is the end.
            Err(_) => break,
        };
        let mut chunk = buf[..n].to_vec();
        if watching {
            if let Some(at) = find(&chunk, CURSOR_QUERY) {
                chunk.drain(at..at + CURSOR_QUERY.len());
                if let Some(writer) = lock(&inner.writer).as_mut() {
                    let _ = writer.write_all(CURSOR_REPLY).and_then(|()| writer.flush());
                }
                watching = false;
            }
            seen += n;
            if seen >= STARTUP_QUERY_WINDOW {
                watching = false;
            }
        }
        if chunk.is_empty() {
            continue;
        }
        let chunk: Arc<[u8]> = chunk.into();
        let mut state = lock(&inner.state);
        state.scrollback.extend(chunk.iter());
        let excess = state.scrollback.len().saturating_sub(SCROLLBACK_LIMIT);
        state.scrollback.drain(..excess);
        let _ = state.events.send(Event::Output(chunk));
    }
    let _ = drained.send(());
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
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
            remove_env: vec![],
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

    #[test]
    fn startup_cursor_query_is_answered_and_hidden() {
        let (events, _) = broadcast::channel(16);
        let reply = Arc::new(Mutex::new(Vec::new()));

        struct Shared(Arc<Mutex<Vec<u8>>>);
        impl Write for Shared {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                lock(&self.0).extend_from_slice(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        struct NoKill;
        impl sys::Killer for NoKill {
            fn kill(&self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let inner = Inner {
            state: Mutex::new(State {
                scrollback: VecDeque::new(),
                status: Status::Running,
                events,
            }),
            terminal: Mutex::new(None),
            writer: Mutex::new(Some(Box::new(Shared(Arc::clone(&reply))))),
            killer: Box::new(NoKill),
            killed: std::sync::atomic::AtomicBool::new(false),
        };
        let output = b"\x1b[?25l\x1b[6nhello \x1b[6n".to_vec();
        let (tx, _rx) = mpsc::channel();
        read_output(Box::new(std::io::Cursor::new(output)), &inner, tx, true);

        assert_eq!(*lock(&reply), CURSOR_REPLY);
        let kept: Vec<u8> = lock(&inner.state).scrollback.iter().copied().collect();
        // The first query is answered and removed; later ones are the
        // program's own and go to the attached terminal.
        assert_eq!(kept, b"\x1b[?25lhello \x1b[6n");
    }

    #[test]
    fn env_patterns_match_names_and_prefixes() {
        let patterns = vec!["CLAUDECODE".to_owned(), "claude_code_*".to_owned()];
        assert!(env_matches("CLAUDECODE", &patterns));
        assert!(env_matches("claudecode", &patterns));
        assert!(env_matches("CLAUDE_CODE_SESSION_ID", &patterns));
        assert!(!env_matches("CLAUDECODE_X", &patterns));
        assert!(!env_matches("PATH", &patterns));
    }

    #[tokio::test]
    async fn removed_env_vars_do_not_reach_the_agent() {
        // A variable every test run has; matched by a prefix pattern.
        let (name, script) = if cfg!(windows) {
            ("USERPROFILE", "echo value=%USERPROFILE%")
        } else {
            ("HOME", "echo value=${HOME:-unset}")
        };
        let real = std::env::var(name).unwrap();
        let mut opts = shell(script);
        opts.remove_env = vec![format!("{}*", &name[..3].to_ascii_lowercase())];
        let session = Session::spawn(opts).unwrap();
        session.wait().await;
        let out = text(&session);
        assert!(out.contains("value="), "{out:?}");
        assert!(!out.contains(&real), "{name} reached the agent: {out:?}");
    }

    #[test]
    fn terminal_replies_are_stripped_but_keys_are_not() {
        let strip = |b: &[u8]| strip_terminal_replies(b).into_owned();
        // XTVERSION reply (DCS ... ST) and an OSC reply ending in BEL.
        assert_eq!(strip(b"a\x1bP>|xterm.js(6.1)\x1b\\b"), b"ab");
        assert_eq!(strip(b"\x1b]7501;?:states=idle\x07"), b"");
        assert_eq!(strip(b"\x1b]11;rgb:0000/0000/0000\x1b\\x"), b"x");
        // Keys and CSI sequences (arrows, bracketed paste) pass.
        assert_eq!(
            strip(b"\x1b[A\x1b[200~hi\x1b[201~"),
            b"\x1b[A\x1b[200~hi\x1b[201~"
        );
        // Esc then `]` with no terminator in the same write is a person typing.
        assert_eq!(strip(b"\x1b]"), b"\x1b]");
        assert_eq!(strip(b"\x1bP"), b"\x1bP");
        assert!(matches!(
            strip_terminal_replies(b"plain"),
            std::borrow::Cow::Borrowed(_)
        ));
    }

    #[tokio::test]
    async fn missing_command_is_an_error() {
        let result = Session::spawn(options("rig-no-such-command-xyz", &[]));
        // Some systems fail at spawn, others start and exit non-zero.
        if let Ok(session) = result {
            assert_ne!(session.wait().await, Some(0));
        }
    }

    #[tokio::test]
    async fn input_reaches_the_process() {
        let session = if cfg!(windows) {
            // /V:ON and !LINE!: %LINE% would be expanded before `set /p` runs.
            Session::spawn(options(
                "cmd",
                &["/V:ON", "/Q", "/C", "set /p LINE= & echo got:!LINE!"],
            ))
            .unwrap()
        } else {
            Session::spawn(shell("read line; echo got:$line")).unwrap()
        };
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
        assert_eq!(session.status(), Status::Exited(None));
        session.kill().unwrap();
    }
}
