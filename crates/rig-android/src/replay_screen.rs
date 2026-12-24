//! The replay's screen: a small app that reacts to the shell lines rig
//! sends, so that tests see what a tap or a key changed. It reads the lines
//! as the device's shell would (quotes and all) and refuses any it does not
//! know.

use crate::replay::PACKAGE;

const DISPLAY: &str = "  Display: mDisplayId=0 (organized)\n    init=1080x2400 420dpi \
                       cur=1080x2400 app=1080x2274 rng=1080x1017-2337x2274\n";

/// HelloRig on a 1080 x 2400 screen.
#[derive(Default)]
pub(crate) struct Hello {
    taps: u32,
    name: String,
    focused: bool,
    scrolled: bool,
}

/// Splits a line into words like `sh`: quotes and backslashes only, since
/// rig quotes everything else.
fn words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = line.chars();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                quoted = !quoted;
                word.get_or_insert_default();
            }
            _ if quoted => word.get_or_insert_default().push(c),
            '\\' => word.get_or_insert_default().extend(chars.next()),
            ' ' => words.extend(word.take()),
            _ => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    words
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('"', "&quot;")
}

impl Hello {
    /// What the line prints, and what the app does.
    pub(crate) fn sh(&mut self, line: &str) -> (String, Option<String>) {
        if line == "dumpsys window displays" {
            return (DISPLAY.to_owned(), None);
        }
        if line == "dumpsys input_method" {
            return (format!("    mInputShown={}\n", self.focused), None);
        }
        if line.contains("uiautomator dump") {
            return (self.dump(), None);
        }
        let words = words(line);
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        let printed = match words.as_slice() {
            ["input", "tap", x, y, "2>&1"] => self.tap(number(x), number(y)),
            ["input", "swipe", _, from, _, to, _, "2>&1"] => {
                self.scrolled = number(to) < number(from);
                None
            }
            ["input", "text", text, "2>&1"] => {
                if self.focused {
                    self.name.push_str(&text.replace("%s", " "));
                }
                None
            }
            ["input", "keyevent", codes @ .., "2>&1"] => {
                codes.iter().filter_map(|code| self.key(code)).next_back()
            }
            _ => return (format!("Error: the replay does not know: {line}\n"), None),
        };
        (String::new(), printed)
    }

    fn tap(&mut self, x: i64, y: i64) -> Option<String> {
        let inside = |[left, top, right, bottom]: [i64; 4]| {
            (left..right).contains(&x) && (top..bottom).contains(&y)
        };
        self.focused = inside(FIELD);
        inside(BUTTON).then(|| {
            self.taps += 1;
            format!("tapped {} times", self.taps)
        })
    }

    fn key(&mut self, code: &str) -> Option<String> {
        match code {
            "67" if self.focused => {
                self.name.pop();
            }
            "4" => self.focused = false,
            "66" if self.focused => return Some(format!("submitted {}", self.name)),
            _ => {}
        }
        None
    }

    fn dump(&self) -> String {
        let node = |class: &str, text: &str, id: &str, at: [i64; 4], more: &str| {
            let [left, top, right, bottom] = at;
            format!(
                "<node text=\"{}\" resource-id=\"{id}\" class=\"android.widget.{class}\" \
                 package=\"{PACKAGE}\" content-desc=\"\" bounds=\"[{left},{top}][{right},{bottom}]\" \
                 enabled=\"true\" {more}/>",
                escape(text)
            )
        };
        let hello = match self.name.as_str() {
            "" => "Hello, rig!".to_owned(),
            name => format!("Hello, {name}!"),
        };
        let shown = if self.name.is_empty() {
            "Your name"
        } else {
            &self.name
        };
        let field = format!(
            "clickable=\"true\" hint=\"Your name\" focused=\"{}\" ",
            self.focused
        );
        let last = if self.scrolled {
            "The end"
        } else {
            "More below"
        };
        let nodes = [
            node("TextView", &hello, "", [300, 300, 780, 400], ""),
            node(
                "Button",
                &format!("Tapped {} times", self.taps),
                "",
                BUTTON,
                "clickable=\"true\" ",
            ),
            node(
                "EditText",
                shown,
                &format!("{PACKAGE}:id/name"),
                FIELD,
                &field,
            ),
            node("TextView", last, "", [48, 1500, 1032, 1600], ""),
        ];
        format!(
            "UI hierchary dumped to: /data/local/tmp/rig-ui.xml\n<?xml version='1.0' \
             encoding='UTF-8' standalone='yes' ?><hierarchy rotation=\"0\"><node text=\"\" \
             resource-id=\"\" class=\"android.widget.ScrollView\" package=\"{PACKAGE}\" \
             content-desc=\"\" enabled=\"true\" scrollable=\"true\" \
             bounds=\"[0,0][1080,2400]\">{}</node></hierarchy>",
            nodes.concat()
        )
    }
}

const BUTTON: [i64; 4] = [390, 500, 690, 626];
const FIELD: [i64; 4] = [48, 700, 1032, 826];

fn number(word: &str) -> i64 {
    word.parse().unwrap_or(-1)
}

#[cfg(test)]
mod tests {
    use rig_proto::methods::{UiAction, UiTarget};

    use super::*;
    use crate::Android;

    #[tokio::test]
    async fn the_replayed_app_reacts() {
        let android = Android::replay();
        let serial = "emulator-5554";
        let mut app = android
            .install_and_launch(serial, std::path::Path::new("app.apk"))
            .await
            .unwrap();
        assert_eq!(app.output.recv().await.unwrap(), "HelloRig started");
        let act = async |action: UiAction| android.ui_act(serial, &action).await.unwrap();

        let done = act(UiAction::Tap {
            target: UiTarget::by_text("Tapped 0 times"),
        })
        .await;
        assert_eq!(done, "tapped button \"Tapped 0 times\"");
        assert_eq!(app.output.recv().await.unwrap(), "tapped 1 times");
        for name in ["Ada", "O'Hara; $(reboot) `id` \"100%s\" &"] {
            act(UiAction::Fill {
                target: UiTarget::by_text("Your name"),
                text: name.into(),
            })
            .await;
            act(UiAction::Press {
                key: "return".into(),
            })
            .await;
            assert_eq!(
                app.output.recv().await.unwrap(),
                format!("submitted {name}")
            );
        }
        act(UiAction::Scroll {
            target: None,
            direction: "down".into(),
        })
        .await;
        let tree = android.ui_snapshot(serial, true).await.unwrap();
        assert_eq!(tree.app, PACKAGE);
        assert!(tree.shows("The end"), "{tree}");
        assert!(tree.shows("Hello, O'Hara; $(reboot)"), "{tree}");
    }

    #[test]
    fn unknown_lines_are_refused() {
        let (out, _) = Hello::default().sh("input text a; reboot 2>&1");
        assert!(out.starts_with("Error"), "{out}");
    }
}
