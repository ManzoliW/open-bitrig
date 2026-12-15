//! `rig agent`: start, list, attach to and stop agent sessions.

use std::io::Write;
use std::path::Path;

use anyhow::{Context, bail};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use crossterm::event::{Event, EventStream, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::terminal;
use futures_util::{FutureExt, StreamExt};
use rig_core::client::Client;
use rig_proto::methods::{
    AgentAttach, AgentDetach, AgentExit, AgentExitParams, AgentIdParams, AgentInfo, AgentInput,
    AgentInputParams, AgentKill, AgentList, AgentOutput, AgentOutputParams, AgentResize,
    AgentResizeParams, AgentSpawn, AgentSpawnParams, AgentStatus, NotificationMethod,
};

/// The key that detaches: Ctrl-], as in telnet and docker.
const DETACH_HINT: &str = "Ctrl-]";

pub struct NewOptions<'a> {
    pub cmd: String,
    pub args: Vec<String>,
    pub repo: &'a Path,
    pub branch: Option<String>,
    pub base: Option<String>,
    pub attach: bool,
}

pub async fn new(client: &Client, options: NewOptions<'_>) -> anyhow::Result<()> {
    let repo = std::fs::canonicalize(options.repo)
        .with_context(|| format!("cannot open {}", options.repo.display()))?;
    let (cols, rows) = terminal::size().unwrap_or((120, 32));
    let info = client
        .call::<AgentSpawn>(AgentSpawnParams {
            cmd: options.cmd,
            args: options.args,
            repo: repo.to_string_lossy().into_owned(),
            checkout: None,
            branch: options.branch,
            base: options.base,
            cols,
            rows,
        })
        .await?;
    println!(
        "started agent {}: {} on branch {}",
        info.id, info.cmd, info.branch
    );
    println!("  worktree  {}", info.worktree);
    if options.attach {
        attach(client, &info.id).await
    } else {
        println!("  attach    rig agent attach {}", info.id);
        Ok(())
    }
}

pub async fn list(client: &Client) -> anyhow::Result<()> {
    let agents = client.call::<AgentList>(()).await?;
    if agents.is_empty() {
        println!("no agent sessions; start one with `rig agent new --cmd <program>`");
        return Ok(());
    }
    print!("{}", format_table(&agents));
    Ok(())
}

pub async fn stop(client: &Client, id: &str) -> anyhow::Result<()> {
    client
        .call::<AgentKill>(AgentIdParams { id: id.to_owned() })
        .await?;
    println!("stopped agent {id} (its worktree is kept)");
    Ok(())
}

fn status_text(status: &AgentStatus) -> String {
    match status {
        AgentStatus::Running => "running".into(),
        AgentStatus::Exited { code: Some(code) } => format!("exited {code}"),
        AgentStatus::Exited { code: None } => "killed".into(),
    }
}

fn format_table(agents: &[AgentInfo]) -> String {
    let rows: Vec<[String; 5]> = agents
        .iter()
        .map(|a| {
            let cmd = std::iter::once(a.cmd.as_str())
                .chain(a.args.iter().map(String::as_str))
                .collect::<Vec<_>>()
                .join(" ");
            [
                a.id.clone(),
                status_text(&a.status),
                a.branch.clone(),
                cmd,
                a.worktree.clone(),
            ]
        })
        .collect();
    let header = ["ID", "STATUS", "BRANCH", "COMMAND", "WORKTREE"].map(String::from);
    let mut widths = header.clone().map(|h| h.len());
    for row in &rows {
        for (w, cell) in widths.iter_mut().zip(row) {
            *w = (*w).max(cell.chars().count());
        }
    }
    let mut out = String::new();
    for row in std::iter::once(&header).chain(&rows) {
        let mut line = String::new();
        for (i, (cell, w)) in row.iter().zip(widths).enumerate() {
            if i + 1 == row.len() {
                line.push_str(cell);
            } else {
                line.push_str(&format!("{cell:<w$}  "));
            }
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

/// Puts the terminal back in normal mode when dropped, even on error.
struct RawMode;

impl RawMode {
    fn enable() -> anyhow::Result<Self> {
        terminal::enable_raw_mode().context("cannot switch the terminal to raw mode")?;
        Ok(Self)
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        let _ = terminal::disable_raw_mode();
    }
}

enum Ended {
    Detached,
    Exited(Option<i32>),
}

/// Connects this terminal to a session until it exits or the user detaches.
pub async fn attach(client: &Client, id: &str) -> anyhow::Result<()> {
    let Some(mut notes) = client.take_notifications() else {
        bail!("this connection is already attached");
    };
    let attached = client
        .call::<AgentAttach>(AgentIdParams { id: id.to_owned() })
        .await?;
    let running = attached.info.status == AgentStatus::Running;
    // Decide before printing anything: a finished session's output can go to
    // a file or pipe, but a live one needs a terminal to type into.
    if running && !crossterm::tty::IsTty::is_tty(&std::io::stdin()) {
        let _ = client
            .call::<AgentDetach>(AgentIdParams { id: id.to_owned() })
            .await;
        bail!("`rig agent attach` needs an interactive terminal while the agent runs");
    }
    let mut stdout = std::io::stdout();
    stdout.write_all(&BASE64.decode(&attached.scrollback)?)?;
    stdout.flush()?;
    if !running {
        println!("\n[agent {id} {}]", status_text(&attached.info.status));
        return Ok(());
    }

    eprintln!("[attached to agent {id}; {DETACH_HINT} detaches]\r");
    let raw = RawMode::enable()?;
    if let Ok((cols, rows)) = terminal::size() {
        resize(client, id, cols, rows).await?;
    }

    let mut keys = EventStream::new();
    let ended = loop {
        tokio::select! {
            note = notes.recv() => {
                let Some(note) = note else { bail!("rigd closed the connection") };
                if note.params["id"] != id {
                    continue;
                }
                match note.method.as_str() {
                    AgentOutput::NAME => {
                        let p: AgentOutputParams = serde_json::from_value(note.params)?;
                        stdout.write_all(&BASE64.decode(p.data)?)?;
                        stdout.flush()?;
                    }
                    AgentExit::NAME => {
                        let p: AgentExitParams = serde_json::from_value(note.params)?;
                        break Ended::Exited(p.code);
                    }
                    _ => {}
                }
            }
            event = keys.next() => {
                let Some(event) = event else { break Ended::Detached };
                // Take everything that is already waiting, so input that
                // arrived together (a paste, a terminal's reply) is sent in
                // one write. rigd strips terminal replies per write.
                let mut batch = vec![event?];
                while let Some(Some(next)) = keys.next().now_or_never() {
                    batch.push(next?);
                }
                let mut bytes = Vec::new();
                let mut detach = false;
                for event in batch {
                    match event {
                        Event::Key(key) if is_detach(&key) => {
                            detach = true;
                            break;
                        }
                        Event::Key(key) => bytes.extend(key_bytes(&key).unwrap_or_default()),
                        Event::Paste(text) => bytes.extend_from_slice(text.as_bytes()),
                        Event::Resize(cols, rows) => resize(client, id, cols, rows).await?,
                        _ => {}
                    }
                }
                if !bytes.is_empty() {
                    input(client, id, &bytes).await?;
                }
                if detach {
                    break Ended::Detached;
                }
            }
        }
    };
    drop(raw);
    match ended {
        Ended::Detached => println!("\n[detached from agent {id}; it keeps running]"),
        Ended::Exited(code) => println!(
            "\n[agent {id} {}]",
            status_text(&AgentStatus::Exited { code })
        ),
    }
    Ok(())
}

async fn input(client: &Client, id: &str, bytes: &[u8]) -> anyhow::Result<()> {
    client
        .call::<AgentInput>(AgentInputParams {
            id: id.to_owned(),
            data: BASE64.encode(bytes),
        })
        .await?;
    Ok(())
}

async fn resize(client: &Client, id: &str, cols: u16, rows: u16) -> anyhow::Result<()> {
    client
        .call::<AgentResize>(AgentResizeParams {
            id: id.to_owned(),
            cols,
            rows,
        })
        .await?;
    Ok(())
}

fn is_detach(key: &KeyEvent) -> bool {
    key.kind != KeyEventKind::Release
        && (matches!(key.code, KeyCode::Char('\x1d'))
            || (key.modifiers.contains(KeyModifiers::CONTROL)
                && matches!(key.code, KeyCode::Char(']') | KeyCode::Char('5'))))
}

/// The bytes a terminal sends for a key press (xterm conventions).
///
/// Key events, rather than raw stdin, work the same on Windows consoles and
/// Unix terminals.
fn key_bytes(key: &KeyEvent) -> Option<Vec<u8>> {
    if key.kind == KeyEventKind::Release {
        return None;
    }
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let mut bytes: Vec<u8> = match key.code {
        KeyCode::Char(c) if ctrl => vec![control_byte(c)?],
        KeyCode::Char(c) => c.to_string().into_bytes(),
        KeyCode::Enter => b"\r".to_vec(),
        KeyCode::Tab => b"\t".to_vec(),
        KeyCode::BackTab => b"\x1b[Z".to_vec(),
        KeyCode::Backspace => b"\x7f".to_vec(),
        KeyCode::Esc => b"\x1b".to_vec(),
        KeyCode::Up => b"\x1b[A".to_vec(),
        KeyCode::Down => b"\x1b[B".to_vec(),
        KeyCode::Right => b"\x1b[C".to_vec(),
        KeyCode::Left => b"\x1b[D".to_vec(),
        KeyCode::Home => b"\x1b[H".to_vec(),
        KeyCode::End => b"\x1b[F".to_vec(),
        KeyCode::Insert => b"\x1b[2~".to_vec(),
        KeyCode::Delete => b"\x1b[3~".to_vec(),
        KeyCode::PageUp => b"\x1b[5~".to_vec(),
        KeyCode::PageDown => b"\x1b[6~".to_vec(),
        KeyCode::F(n) => function_key(n)?.as_bytes().to_vec(),
        _ => return None,
    };
    if alt {
        bytes.insert(0, 0x1b);
    }
    Some(bytes)
}

fn control_byte(c: char) -> Option<u8> {
    match c.to_ascii_lowercase() {
        c @ 'a'..='z' => Some(c as u8 - b'a' + 1),
        '@' | ' ' | '2' => Some(0),
        '[' | '3' => Some(0x1b),
        '\\' | '4' => Some(0x1c),
        ']' | '5' => Some(0x1d),
        '^' | '6' => Some(0x1e),
        '_' | '7' | '-' => Some(0x1f),
        '?' | '8' => Some(0x7f),
        _ => None,
    }
}

fn function_key(n: u8) -> Option<&'static str> {
    Some(match n {
        1 => "\x1bOP",
        2 => "\x1bOQ",
        3 => "\x1bOR",
        4 => "\x1bOS",
        5 => "\x1b[15~",
        6 => "\x1b[17~",
        7 => "\x1b[18~",
        8 => "\x1b[19~",
        9 => "\x1b[20~",
        10 => "\x1b[21~",
        11 => "\x1b[23~",
        12 => "\x1b[24~",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    #[test]
    fn keys_become_terminal_bytes() {
        let none = KeyModifiers::NONE;
        assert_eq!(key_bytes(&key(KeyCode::Char('a'), none)).unwrap(), b"a");
        assert_eq!(
            key_bytes(&key(KeyCode::Char('é'), none)).unwrap(),
            "é".as_bytes()
        );
        assert_eq!(key_bytes(&key(KeyCode::Enter, none)).unwrap(), b"\r");
        assert_eq!(key_bytes(&key(KeyCode::Up, none)).unwrap(), b"\x1b[A");
        assert_eq!(key_bytes(&key(KeyCode::F(5), none)).unwrap(), b"\x1b[15~");
        assert_eq!(
            key_bytes(&key(KeyCode::Char('c'), KeyModifiers::CONTROL)).unwrap(),
            [3]
        );
        assert_eq!(
            key_bytes(&key(KeyCode::Char('b'), KeyModifiers::ALT)).unwrap(),
            b"\x1bb"
        );
        let mut release = key(KeyCode::Char('a'), none);
        release.kind = KeyEventKind::Release;
        assert_eq!(key_bytes(&release), None);
    }

    #[test]
    fn ctrl_bracket_detaches() {
        assert!(is_detach(&key(KeyCode::Char(']'), KeyModifiers::CONTROL)));
        assert!(!is_detach(&key(KeyCode::Char(']'), KeyModifiers::NONE)));
        assert!(!is_detach(&key(KeyCode::Char('c'), KeyModifiers::CONTROL)));
    }

    #[test]
    fn table_lines_up() {
        let agent = |id: &str, status, branch: &str| AgentInfo {
            id: id.into(),
            cmd: "claude".into(),
            args: vec![],
            branch: branch.into(),
            worktree: format!("/wt/{branch}"),
            repo: "/src/app".into(),
            status,
            started_ms: None,
            attention: Default::default(),
            attention_message: None,
            last_output_ms: None,
        };
        let table = format_table(&[
            agent("1", AgentStatus::Running, "rig/claude-1"),
            agent("2", AgentStatus::Exited { code: Some(0) }, "b"),
        ]);
        let lines: Vec<_> = table.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].starts_with("ID  STATUS    BRANCH"));
        assert!(lines[1].starts_with("1   running   rig/claude-1"));
        assert!(lines[2].starts_with("2   exited 0  b "));
    }
}
