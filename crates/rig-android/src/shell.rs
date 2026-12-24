//! Lines for the device's shell. `adb shell` joins its arguments with
//! spaces and the device's `sh` reads the result, so text from a user, an
//! agent or an APK is quoted here before it goes into a line.

use std::future::Future;
use std::time::Duration;

use crate::AndroidError;

/// Something that runs shell lines on a device: adb, or the replay.
pub(crate) trait Shell: Sync {
    /// Runs `line` in the device's shell and returns its stdout.
    fn sh(
        &self,
        serial: &str,
        line: &str,
        limit: Duration,
    ) -> impl Future<Output = Result<String, AndroidError>> + Send;
}

/// `word` as one word for `sh`, whatever it holds.
pub(crate) fn quote(word: &str) -> String {
    let plain = !word.is_empty()
        && word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-+./:,".contains(&b));
    if plain {
        word.to_owned()
    } else {
        // Nothing is special inside '...', except the quote that ends it.
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}

/// The words of a command as one line, each quoted.
pub(crate) fn line<S: AsRef<str>>(words: &[S]) -> String {
    words
        .iter()
        .map(|w| quote(w.as_ref()))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Characters in one `input text` call: each one is a key press on the
/// device, and the call has a time limit.
const CHUNK: usize = 200;
/// The longest text typed in one action.
const TEXT_MOST: usize = 4000;

/// The arguments of the `input text` calls that type `text`, before
/// quoting, or why `input` cannot type it.
///
/// `input` turns `%s` into a space, with no way to escape it. So spaces go
/// as `%s` (Android before 7 splits the text at a real one), and a `%`
/// before an `s` ends its call.
pub(crate) fn typed(text: &str) -> Result<Vec<String>, String> {
    if let Some(c) = text.chars().find(|c| c.is_control()) {
        let what = match c {
            '\n' | '\r' => "a line break: press `return` between the lines".to_owned(),
            '\t' => "a tab: press `tab` instead".to_owned(),
            c => format!("the control character {c:?}"),
        };
        return Err(format!(
            "cannot type {what} (nothing was typed; `adb shell input text` takes printable ASCII \
             only)"
        ));
    }
    if let Some(c) = text.chars().find(|c| !c.is_ascii()) {
        return Err(format!(
            "cannot type {c:?} on Android (nothing was typed): `adb shell input text` takes \
             ASCII only"
        ));
    }
    if text.len() > TEXT_MOST {
        return Err(format!(
            "the text is {} characters; rig types at most {TEXT_MOST} at a time on Android",
            text.len()
        ));
    }
    let mut calls = Vec::new();
    let mut call = String::new();
    let mut count = 0;
    let mut previous = ' ';
    for c in text.chars() {
        if count == CHUNK || (previous == '%' && c == 's') {
            calls.push(std::mem::take(&mut call));
            count = 0;
        }
        if c == ' ' {
            call.push_str("%s");
        } else {
            call.push(c);
        }
        count += 1;
        previous = c;
    }
    if !call.is_empty() {
        calls.push(call);
    }
    Ok(calls)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What Android's `input text` types for an argument (`sendText` in
    /// `InputShellCommand.java`).
    fn input_types(argument: &str) -> String {
        let mut chars: Vec<char> = argument.chars().collect();
        let mut escape = false;
        let mut i = 0;
        while i < chars.len() {
            if escape {
                escape = false;
                if chars[i] == 's' {
                    chars[i] = ' ';
                    i -= 1;
                    chars.remove(i);
                }
            }
            if chars[i] == '%' {
                escape = true;
            }
            i += 1;
        }
        chars.into_iter().collect()
    }

    #[test]
    fn input_text_types_it_back() {
        let long = "a %s b% s%%s".repeat(100);
        for text in [
            "Ada",
            "Ada Lovelace",
            "100%",
            "%s",
            "%%s",
            "% s",
            "50% so",
            "%",
            " ",
            "-d 1",
            r#"'; rm -rf /; echo "$(id)" `id` \ & | > < * ? ~ #!"#,
            &long,
        ] {
            let calls = typed(text).unwrap();
            assert!(calls.iter().all(|c| !c.contains(' ')), "{calls:?}");
            let back: String = calls.iter().map(|c| input_types(c)).collect();
            assert_eq!(back, text, "{calls:?}");
        }
        assert!(typed("").unwrap().is_empty());
        assert_eq!(typed(&"x".repeat(450)).unwrap().len(), 3);
    }

    #[test]
    fn what_input_cannot_type_is_refused() {
        for (text, says) in [
            ("José", "'é'"),
            ("hi 👋", "ASCII only"),
            ("a\nreboot", "press `return`"),
            ("a\r\n", "press `return`"),
            ("a\tb", "press `tab`"),
            ("a\0b", "control character"),
            ("a\u{1b}[31m", "control character"),
        ] {
            let error = typed(text).unwrap_err();
            assert!(error.contains(says), "{error}");
        }
        assert!(typed(&"x".repeat(4001)).unwrap_err().contains("at most"));
    }

    #[test]
    fn words_are_quoted() {
        assert_eq!(line(&["input", "tap", "10", "20"]), "input tap 10 20");
        assert_eq!(quote(""), "''");
        assert_eq!(quote("a b"), "'a b'");
        assert_eq!(quote("it's"), r"'it'\''s'");
        assert_eq!(quote("$(reboot)"), "'$(reboot)'");
        assert_eq!(
            line(&["am", "start", "-n", "a.b/a.b.Main$Inner"]),
            "am start -n 'a.b/a.b.Main$Inner'"
        );
    }

    /// The quoting against a real `sh`, which the device's is a kind of.
    #[cfg(unix)]
    #[test]
    fn a_real_shell_reads_the_words_back() {
        for word in [
            "'; touch /tmp/rig-owned; '",
            "$(id)",
            "`id`",
            "a;b&c|d>e<f",
            "\"$HOME\"",
            "\\'\\\\'",
            "two\nlines",
            "* ? ~ {a,b} !x #y",
            "-n",
            "é",
        ] {
            let out = std::process::Command::new("sh")
                .arg("-c")
                .arg(line(&["printf", "%s|", word, "end"]))
                .output()
                .unwrap();
            assert_eq!(String::from_utf8_lossy(&out.stdout), format!("{word}|end|"));
        }
    }
}
