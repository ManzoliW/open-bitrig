//! Keeps credentials out of what a thread stores and shows.
//!
//! An agent's commands run with its credentials within reach, and what they
//! print goes to every member. This takes out the keys rig handed over and
//! anything shaped like a provider's key. It is a net against accidents, not
//! a wall: an agent that means to leak a key can encode it.

const MARK: &str = "[hidden]";
/// How the providers' keys and tokens start.
const PREFIXES: &[&str] = &["sk-", "eyJ"];
/// Shorter than this it is a word like `sk-learn`, not a key.
const MIN_KEY: usize = 20;

#[derive(Clone, Default)]
pub struct Redactor {
    secrets: Vec<String>,
}

fn key_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')
}

impl Redactor {
    pub fn new(secrets: impl IntoIterator<Item = String>) -> Self {
        Self {
            secrets: secrets.into_iter().filter(|s| s.len() >= 8).collect(),
        }
    }

    pub fn clean(&self, text: &str) -> String {
        let mut text = text.to_owned();
        for secret in &self.secrets {
            text = text.replace(secret, MARK);
        }
        let mut out = String::with_capacity(text.len());
        let mut rest = text.as_str();
        while !rest.is_empty() {
            let word = rest.find(|c| !key_char(c)).unwrap_or(rest.len());
            if word == 0 {
                let c = rest.chars().next().map_or(1, char::len_utf8);
                out.push_str(&rest[..c]);
                rest = &rest[c..];
                continue;
            }
            let (head, tail) = rest.split_at(word);
            let key = head.len() >= MIN_KEY && PREFIXES.iter().any(|p| head.starts_with(p));
            out.push_str(if key { MARK } else { head });
            rest = tail;
        }
        out
    }
}

/// Cleans text that arrives in pieces: a key split over two pieces is held
/// back until its end is seen.
#[derive(Default)]
pub struct Stream {
    held: String,
}

impl Stream {
    /// Adds a piece and returns what can be shown.
    pub fn push(&mut self, redactor: &Redactor, piece: &str) -> String {
        self.held.push_str(piece);
        let word = self.held.rfind(|c| !key_char(c)).map_or(0, |at| {
            at + self.held[at..].chars().next().map_or(1, char::len_utf8)
        });
        let last = &self.held[word..];
        // Hold the last word back only when it could be the start of a key,
        // so ordinary text streams as it comes.
        let keylike = !last.is_empty()
            && PREFIXES
                .iter()
                .copied()
                .chain(redactor.secrets.iter().map(String::as_str))
                .any(|p| last.starts_with(p) || p.starts_with(last));
        let show = if keylike { word } else { self.held.len() };
        let ready: String = self.held.drain(..show).collect();
        redactor.clean(&ready)
    }

    /// The rest, once the text is complete.
    pub fn finish(&mut self, redactor: &Redactor) -> String {
        redactor.clean(&std::mem::take(&mut self.held))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "sk-ant-api03-abcdefghijklmnopqrstuvwxyz";

    #[test]
    fn hides_known_secrets_and_key_shapes() {
        let redactor = Redactor::new(["hunter2hunter2".to_owned()]);
        assert_eq!(
            redactor.clean(&format!("KEY={KEY} pw=hunter2hunter2, é sk-learn eyJ")),
            "KEY=[hidden] pw=[hidden], é sk-learn eyJ"
        );
    }

    #[test]
    fn a_key_split_over_pieces_never_shows() {
        let redactor = Redactor::default();
        for size in 1..12 {
            let mut stream = Stream::default();
            let text = format!("the key is {KEY}, sorry. Ask me something");
            let mut shown = String::new();
            for piece in text.as_bytes().chunks(size) {
                shown += &stream.push(&redactor, std::str::from_utf8(piece).unwrap());
            }
            shown += &stream.finish(&redactor);
            assert_eq!(shown, "the key is [hidden], sorry. Ask me something");
        }
    }

    #[test]
    fn ordinary_text_is_not_held_back() {
        let mut stream = Stream::default();
        assert_eq!(stream.push(&Redactor::default(), "Hello wor"), "Hello wor");
        assert_eq!(stream.push(&Redactor::default(), "ld"), "ld");
    }
}
