//! When an agent needs the user: signals read from its terminal output.
//!
//! Two pure pieces, used by [`crate::agents`]:
//!
//! - [`Scanner`] finds the bell (`BEL`, 0x07) and desktop-notification
//!   escape sequences (OSC 9, OSC 777 `notify`, OSC 99) in the output stream.
//!   A `BEL` that ends an OSC string, or sits inside a DCS/APC/PM/SOS
//!   string, is a terminator, not a bell. Sequences may be split across
//!   reads, so the scanner keeps its state between calls.
//! - [`Activity`] notices output going quiet after a burst: busy, then no
//!   output for [`IDLE_AFTER`]. Output right after the user typed or resized
//!   (echo, redraw) does not make the agent busy.
//!
//! See docs/decisions/010-ui-overhaul.md » Agent attention and push.

use std::time::{Duration, Instant};

/// Quiet this long after a burst of output means the agent is waiting.
pub const IDLE_AFTER: Duration = Duration::from_secs(5);

/// Output this soon after the user typed or resized is an echo or a redraw,
/// not work; a bell this soon is the program answering a key (a shell's
/// bell on Backspace at an empty prompt), not asking for the user.
pub const ECHO_WINDOW: Duration = Duration::from_secs(1);

/// The longest notification text kept, in characters.
const MAX_MESSAGE: usize = 200;

/// The longest OSC payload looked at, in bytes; the rest is skipped.
const MAX_OSC: usize = 1024;

const BEL: u8 = 0x07;
const ESC: u8 = 0x1b;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;

/// Something in the output that asks for the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Signal {
    /// A bare `BEL`.
    Bell,
    /// A desktop notification sequence, with its text (may be empty).
    Notify(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum State {
    #[default]
    Ground,
    /// After `ESC`.
    Escape,
    /// Inside an OSC string (`ESC ]`).
    Osc,
    /// Inside an OSC string, after `ESC` (maybe the start of `ESC \`).
    OscEscape,
    /// Inside a DCS, APC, PM or SOS string: skipped.
    Str,
    StrEscape,
}

/// Finds [`Signal`]s in a terminal output stream, chunk by chunk.
#[derive(Debug, Default)]
pub struct Scanner {
    state: State,
    osc: Vec<u8>,
}

impl Scanner {
    /// The signals in `chunk`, in order.
    pub fn feed(&mut self, chunk: &[u8]) -> Vec<Signal> {
        let mut out = Vec::new();
        for &b in chunk {
            self.byte(b, &mut out);
        }
        out
    }

    fn byte(&mut self, b: u8, out: &mut Vec<Signal>) {
        match self.state {
            State::Ground => match b {
                BEL => out.push(Signal::Bell),
                ESC => self.state = State::Escape,
                _ => {}
            },
            State::Escape => match b {
                b']' => {
                    self.osc.clear();
                    self.state = State::Osc;
                }
                b'P' | b'X' | b'^' | b'_' => self.state = State::Str,
                ESC => {}
                CAN | SUB => self.state = State::Ground,
                // `ESC BEL` is not a sequence: the bell still rings.
                BEL => {
                    self.state = State::Ground;
                    out.push(Signal::Bell);
                }
                // CSI and every other escape: their bytes hold no bell.
                _ => self.state = State::Ground,
            },
            State::Osc => match b {
                BEL => {
                    self.end_osc(out);
                    self.state = State::Ground;
                }
                ESC => self.state = State::OscEscape,
                CAN | SUB => self.state = State::Ground,
                _ => {
                    if self.osc.len() < MAX_OSC {
                        self.osc.push(b);
                    }
                }
            },
            State::OscEscape => {
                if b == b'\\' {
                    self.end_osc(out);
                    self.state = State::Ground;
                } else {
                    // A new escape cuts the string short; it is dropped.
                    self.state = State::Escape;
                    self.byte(b, out);
                }
            }
            State::Str => match b {
                // xterm also ends these at BEL; either way it is no bell.
                BEL | CAN | SUB => self.state = State::Ground,
                ESC => self.state = State::StrEscape,
                _ => {}
            },
            State::StrEscape => {
                if b == b'\\' {
                    self.state = State::Ground;
                } else {
                    self.state = State::Escape;
                    self.byte(b, out);
                }
            }
        }
    }

    fn end_osc(&mut self, out: &mut Vec<Signal>) {
        if let Some(text) = notification_text(&self.osc) {
            out.push(Signal::Notify(text));
        }
        self.osc.clear();
    }
}

/// The text of a desktop notification, if this OSC payload (between `ESC ]`
/// and the terminator) is one:
///
/// - `9;<text>`: iTerm2's notification. ConEmu and Windows Terminal use
///   `9;<number>;…` for other things (`9;4;…` is a progress bar, `9;9;…` the
///   working folder), so a payload starting with a number is not one.
/// - `777;notify;<title>;<body>`: rxvt's, also Ghostty's.
/// - `99;<metadata>;<text>`: kitty's (not its `p=?` capability query).
pub fn notification_text(payload: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(payload);
    let (code, rest) = text.split_once(';')?;
    let message = match code {
        "9" => {
            let number_end = rest
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(rest.len());
            if number_end > 0 && rest[number_end..].chars().next().is_none_or(|c| c == ';') {
                return None;
            }
            rest.to_owned()
        }
        "777" => {
            let body = rest.strip_prefix("notify;")?;
            match body.split_once(';') {
                Some((title, text)) if !text.trim().is_empty() && !title.trim().is_empty() => {
                    format!("{}: {}", title.trim(), text.trim())
                }
                Some((title, text)) => format!("{}{}", title.trim(), text.trim()),
                None => body.to_owned(),
            }
        }
        "99" => {
            let (meta, body) = rest.split_once(';').unwrap_or((rest, ""));
            if meta.split(':').any(|kv| kv == "p=?") {
                return None;
            }
            body.to_owned()
        }
        _ => return None,
    };
    let message: String = message
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_MESSAGE)
        .collect();
    Some(message)
}

/// Busy or quiet, from when output and user actions happened.
#[derive(Debug, Clone, Default)]
pub struct Activity {
    busy: bool,
    last_output: Option<Instant>,
    last_user: Option<Instant>,
}

impl Activity {
    /// The agent wrote output at `now`.
    pub fn output(&mut self, now: Instant) {
        self.last_output = Some(now);
        if !self.user_recent(now) {
            self.busy = true;
        }
    }

    /// The user typed into the agent or resized its terminal at `now`.
    pub fn user_action(&mut self, now: Instant) {
        self.last_user = Some(now);
    }

    /// Whether the user typed or resized within [`ECHO_WINDOW`] of `now`.
    pub fn user_recent(&self, now: Instant) -> bool {
        self.last_user
            .is_some_and(|t| now.saturating_duration_since(t) < ECHO_WINDOW)
    }

    /// When the agent goes quiet if nothing more comes, while it is busy.
    pub fn deadline(&self) -> Option<Instant> {
        match (self.busy, self.last_output) {
            (true, Some(last)) => Some(last + IDLE_AFTER),
            _ => None,
        }
    }

    /// Whether the agent went from busy to quiet by `now`. True once per
    /// burst: it must be busy again before this fires again.
    pub fn went_quiet(&mut self, now: Instant) -> bool {
        match self.deadline() {
            Some(deadline) if now >= deadline => {
                self.busy = false;
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(chunks: &[&[u8]]) -> Vec<Signal> {
        let mut scanner = Scanner::default();
        chunks.iter().flat_map(|c| scanner.feed(c)).collect()
    }

    fn notify(text: &str) -> Signal {
        Signal::Notify(text.to_owned())
    }

    #[test]
    fn a_bare_bell_rings() {
        assert_eq!(scan(&[b"done\x07\r\n"]), vec![Signal::Bell]);
        assert_eq!(scan(&[b"\x07\x07"]), vec![Signal::Bell, Signal::Bell]);
        assert_eq!(scan(&[b"plain text\r\n\x1b[1;31mred\x1b[0m"]), vec![]);
    }

    #[test]
    fn bel_ending_an_osc_is_not_a_bell() {
        // Window title, set by Claude Code and shells all the time.
        assert_eq!(scan(&[b"\x1b]0;\xe2\x9c\xb3 Claude Code\x07"]), vec![]);
        // Hyperlinks (OSC 8) ended by BEL and by ST.
        assert_eq!(scan(&[b"\x1b]8;;https://x.io\x07link\x1b]8;;\x07"]), vec![]);
        assert_eq!(
            scan(&[b"\x1b]8;;https://x.io\x1b\\link\x1b]8;;\x1b\\"]),
            vec![]
        );
        // A bell after the OSC still rings.
        assert_eq!(scan(&[b"\x1b]2;title\x07\x07"]), vec![Signal::Bell]);
    }

    #[test]
    fn bel_inside_other_strings_is_not_a_bell() {
        assert_eq!(scan(&[b"\x1bP>|xterm(1)\x1b\\"]), vec![]);
        assert_eq!(scan(&[b"\x1b_Gi=1;AAAA\x07"]), vec![]);
        assert_eq!(scan(&[b"\x1b^private\x07after"]), vec![]);
    }

    #[test]
    fn sequences_split_across_reads_are_followed() {
        assert_eq!(scan(&[b"\x1b", b"]0;title", b"\x07"]), vec![]);
        assert_eq!(
            scan(&[b"\x1b]9;Claude needs", b" your permission\x1b", b"\\"]),
            vec![notify("Claude needs your permission")]
        );
        assert_eq!(scan(&[b"\x1b]0;t\x1b", b"\\", b"\x07"]), vec![Signal::Bell]);
    }

    #[test]
    fn desktop_notifications_are_found() {
        assert_eq!(
            scan(&[b"\x1b]9;Claude is waiting for your input\x07"]),
            vec![notify("Claude is waiting for your input")]
        );
        assert_eq!(
            scan(&[b"\x1b]777;notify;Codex;Turn complete\x1b\\"]),
            vec![notify("Codex: Turn complete")]
        );
        assert_eq!(
            scan(&[b"\x1b]777;notify;Only a title;\x07"]),
            vec![notify("Only a title")]
        );
        assert_eq!(
            scan(&[b"\x1b]99;i=1:d=0;Task done\x1b\\"]),
            vec![notify("Task done")]
        );
        assert_eq!(scan(&[b"\x1b]9;\x07"]), vec![notify("")]);
    }

    #[test]
    fn other_uses_of_the_same_numbers_are_not_notifications() {
        // ConEmu / Windows Terminal: progress bar and working folder.
        assert_eq!(scan(&[b"\x1b]9;4;1;50\x07"]), vec![]);
        assert_eq!(scan(&[b"\x1b]9;4\x07"]), vec![]);
        assert_eq!(scan(&[b"\x1b]9;9;\"C:\\src\"\x1b\\"]), vec![]);
        // rxvt extensions other than notify, kitty's capability query.
        assert_eq!(scan(&[b"\x1b]777;precmd\x07"]), vec![]);
        assert_eq!(scan(&[b"\x1b]99;i=1:p=?;\x1b\\"]), vec![]);
        // A number followed by text is a message.
        assert_eq!(
            scan(&[b"\x1b]9;3 tests failed\x07"]),
            vec![notify("3 tests failed")]
        );
    }

    #[test]
    fn cancelled_or_interrupted_strings_are_dropped() {
        // CAN aborts the OSC; the BEL after it rings.
        assert_eq!(scan(&[b"\x1b]9;hi\x18\x07"]), vec![Signal::Bell]);
        // A new escape cuts the OSC short; its BEL-less CSI holds no bell.
        assert_eq!(scan(&[b"\x1b]9;hi\x1b[0m"]), vec![]);
        // ESC BEL: the bell rings.
        assert_eq!(scan(&[b"\x1b\x07"]), vec![Signal::Bell]);
    }

    #[test]
    fn long_messages_are_cut() {
        let mut long = b"\x1b]9;".to_vec();
        long.extend(std::iter::repeat_n(b'a', 5000));
        long.push(BEL);
        match &scan(&[&long])[..] {
            [Signal::Notify(text)] => assert_eq!(text.len(), MAX_MESSAGE),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn quiet_after_a_burst_fires_once() {
        let t0 = Instant::now();
        let mut a = Activity::default();
        assert_eq!(a.deadline(), None);
        a.output(t0);
        a.output(t0 + Duration::from_secs(2));
        assert_eq!(a.deadline(), Some(t0 + Duration::from_secs(2) + IDLE_AFTER));
        assert!(!a.went_quiet(t0 + Duration::from_secs(6)));
        assert!(a.went_quiet(t0 + Duration::from_secs(7)));
        assert!(!a.went_quiet(t0 + Duration::from_secs(20)));
        assert_eq!(a.deadline(), None);
        // A new burst arms it again.
        a.output(t0 + Duration::from_secs(30));
        assert!(a.went_quiet(t0 + Duration::from_secs(36)));
    }

    #[test]
    fn echo_and_redraws_after_the_user_are_not_work() {
        let t0 = Instant::now();
        let mut a = Activity::default();
        a.user_action(t0);
        a.output(t0 + Duration::from_millis(30));
        assert!(a.user_recent(t0 + Duration::from_millis(30)));
        assert_eq!(a.deadline(), None);
        assert!(!a.went_quiet(t0 + Duration::from_secs(60)));
        // Work that goes on past the echo window counts.
        a.output(t0 + Duration::from_millis(1500));
        assert!(!a.user_recent(t0 + Duration::from_millis(1500)));
        assert!(a.went_quiet(t0 + Duration::from_millis(1500) + IDLE_AFTER));
    }
}
