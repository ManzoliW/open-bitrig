//! Reads `uiautomator dump`'s XML into rig's accessibility elements. A
//! small parser for that one format: `<node>` elements with quoted
//! attributes, nested in a `<hierarchy>`.

use std::collections::HashMap;

use rig_proto::methods::{UiElement, UiRect, UiScreen, UiTree};

/// One `<node>`, in document order.
#[derive(Debug, Clone, Default)]
struct Node {
    parent: Option<usize>,
    /// The index after its last descendant.
    end: usize,
    class: String,
    package: String,
    id: String,
    text: String,
    desc: String,
    hint: String,
    frame: UiRect,
    clickable: bool,
    checkable: bool,
    checked: bool,
    enabled: bool,
    focused: bool,
    scrollable: bool,
    selected: bool,
    password: bool,
}

/// An element of the screen, with what the protocol's one leaves out.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Found {
    pub element: UiElement,
    /// Such as `android.widget.Button`.
    pub class: String,
    /// The whole resource id, such as `dev.rig.hellorig:id/save`.
    pub full_id: String,
    /// The scroll view it is in (or is).
    pub scroller: Option<UiRect>,
    /// Whether that shows other content in the same places as it scrolls (a
    /// list, a pager), rather than moving what it has (a `ScrollView`).
    pub recycled: bool,
    /// Characters in the field, its hint included when the field shows it.
    pub length: usize,
}

/// A screen as last read from a device.
#[derive(Debug, Clone, Default)]
pub(crate) struct Screen {
    pub app: String,
    pub size: UiScreen,
    pub found: Vec<Found>,
    /// Parts of an element (a button's text) that have an id of their own:
    /// found by that id, not listed.
    pub parts: Vec<Found>,
    pub scrollers: Vec<UiRect>,
}

impl Screen {
    pub fn tree(&self) -> UiTree {
        UiTree {
            app: self.app.clone(),
            screen: self.size,
            elements: self.found.iter().map(|f| f.element.clone()).collect(),
        }
    }
}

fn tail(class: &str) -> &str {
    class.rsplit('.').next().unwrap_or(class)
}

fn area(r: &UiRect) -> f64 {
    r.width * r.height
}

impl Node {
    fn is_field(&self) -> bool {
        let class = tail(&self.class);
        class.contains("EditText") || class.contains("AutoComplete")
    }

    fn is_slider(&self) -> bool {
        matches!(tail(&self.class), "SeekBar" | "RatingBar" | "Slider")
    }

    fn is_switch(&self) -> bool {
        self.checkable
            || matches!(
                tail(&self.class),
                "Switch" | "SwitchCompat" | "CheckBox" | "RadioButton" | "ToggleButton"
            )
    }

    /// Whether a user acts on it, rather than only reading it.
    fn acts(&self) -> bool {
        self.clickable
            || self.is_field()
            || self.is_slider()
            || self.is_switch()
            || tail(&self.class).ends_with("Button")
    }

    fn role(&self) -> &'static str {
        if self.is_field() {
            "textfield"
        } else if self.is_switch() {
            "switch"
        } else if self.is_slider() {
            "adjustable"
        } else if self.acts() {
            "button"
        } else if tail(&self.class).contains("Image") {
            "image"
        } else if self.text.is_empty() {
            "element"
        } else {
            "text"
        }
    }

    /// What it says: its content description, else its text.
    fn says(&self) -> &str {
        if self.desc.is_empty() {
            &self.text
        } else {
            &self.desc
        }
    }

    fn visible(&self) -> bool {
        self.frame.width > 0.0 && self.frame.height > 0.0
    }

    /// The id as the app's code names it (`save`); another package's ids
    /// (`android:id/button1`) stay whole.
    fn short_id(&self) -> &str {
        match self.id.split_once(":id/") {
            Some((package, name)) if package == self.package => name,
            _ => &self.id,
        }
    }
}

/// `&quot;`, `&#10;`, and emoji as one number or as two UTF-16 halves.
fn unescape(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_owned();
    }
    let mut out: Vec<u16> = Vec::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(at) = rest.find('&') {
        out.extend(rest[..at].encode_utf16());
        rest = &rest[at..];
        let entity = rest
            .find(';')
            .filter(|end| *end <= 10)
            .and_then(|end| Some((entity(&rest[1..end])?, end + 1)));
        match entity {
            Some((units, used)) => {
                out.extend(units);
                rest = &rest[used..];
            }
            None => {
                out.push(u16::from(b'&'));
                rest = &rest[1..];
            }
        }
    }
    out.extend(rest.encode_utf16());
    String::from_utf16_lossy(&out)
}

fn entity(name: &str) -> Option<Vec<u16>> {
    let code = match name {
        "quot" => u32::from(b'"'),
        "apos" => u32::from(b'\''),
        "amp" => u32::from(b'&'),
        "lt" => u32::from(b'<'),
        "gt" => u32::from(b'>'),
        _ => {
            let number = name.strip_prefix('#')?;
            match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => number.parse().ok()?,
            }
        }
    };
    match u16::try_from(code) {
        Ok(unit) => Some(vec![unit]),
        Err(_) => Some(char::from_u32(code)?.encode_utf16(&mut [0; 2]).to_vec()),
    }
}

/// The attributes of a tag's inside: `node index="0" text="a > b" /`.
fn attributes(tag: &str) -> HashMap<&str, String> {
    let mut out = HashMap::new();
    let mut rest = tag;
    while let Some(eq) = rest.find('=') {
        let name = rest[..eq].split_whitespace().next_back().unwrap_or("");
        let after = rest[eq + 1..].trim_start();
        let Some(quote) = after.chars().next().filter(|c| matches!(c, '"' | '\'')) else {
            break;
        };
        let Some(end) = after[1..].find(quote) else {
            break;
        };
        out.insert(name, unescape(&after[1..=end]));
        rest = &after[end + 2..];
    }
    out
}

/// Where the tag starting at `text[0] == '<'` ends (its `>`), quotes
/// respected.
fn tag_end(text: &str) -> Option<usize> {
    let mut quote = None;
    for (i, b) in text.bytes().enumerate() {
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return Some(i),
            None => {}
        }
    }
    None
}

/// `[0,63][1080,210]`.
fn bounds(raw: &str) -> Option<UiRect> {
    let mut numbers = raw
        .split(['[', ']', ','])
        .filter(|s| !s.is_empty())
        .map(|s| s.trim().parse::<f64>());
    let mut next = || numbers.next()?.ok();
    let (left, top, right, bottom) = (next()?, next()?, next()?, next()?);
    Some(UiRect {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    })
}

fn nodes(xml: &str) -> Result<Vec<Node>, String> {
    let start = xml.find("<hierarchy").ok_or("no <hierarchy>")?;
    let mut rest = &xml[start..];
    let mut nodes: Vec<Node> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    loop {
        let at = rest.find('<').ok_or("it ends before </hierarchy>")?;
        rest = &rest[at..];
        let end = tag_end(rest).ok_or("it ends inside a tag")?;
        let tag = &rest[1..end];
        rest = &rest[end + 1..];
        if tag.starts_with("/hierarchy") || (tag.starts_with("hierarchy") && tag.ends_with('/')) {
            break;
        }
        if tag.starts_with("/node") {
            let node = open.pop().ok_or("a </node> too many")?;
            nodes[node].end = nodes.len();
        } else if tag.starts_with("node") {
            let mut a = attributes(tag);
            let on =
                |a: &HashMap<&str, String>, name: &str| a.get(name).is_some_and(|v| v == "true");
            let index = nodes.len();
            nodes.push(Node {
                parent: open.last().copied(),
                end: index + 1,
                clickable: on(&a, "clickable") || on(&a, "long-clickable"),
                checkable: on(&a, "checkable"),
                checked: on(&a, "checked"),
                enabled: a.get("enabled").is_none_or(|v| v != "false"),
                focused: on(&a, "focused"),
                scrollable: on(&a, "scrollable"),
                selected: on(&a, "selected"),
                password: on(&a, "password"),
                frame: a.get("bounds").and_then(|b| bounds(b)).unwrap_or_default(),
                class: a.remove("class").unwrap_or_default(),
                package: a.remove("package").unwrap_or_default(),
                id: a.remove("resource-id").unwrap_or_default(),
                text: a.remove("text").unwrap_or_default(),
                desc: a.remove("content-desc").unwrap_or_default(),
                hint: a.remove("hint").unwrap_or_default(),
            });
            if !tag.ends_with('/') {
                open.push(index);
            }
        }
    }
    if open.is_empty() {
        Ok(nodes)
    } else {
        Err("a <node> without its end".into())
    }
}

/// What the nodes below `at` say, in order, once each.
fn said_below(nodes: &[Node], at: usize) -> String {
    let mut said: Vec<&str> = Vec::new();
    for node in &nodes[at + 1..nodes[at].end] {
        let text = node.says();
        if node.visible() && !text.is_empty() && !said.contains(&text) {
            said.push(text);
        }
    }
    said.join(", ")
}

/// The label and value of a text field.
fn field_text(node: &Node) -> (String, String) {
    let label = if node.desc.is_empty() {
        node.hint.clone()
    } else {
        node.desc.clone()
    };
    // An empty field's text is its hint.
    let value = if !node.hint.is_empty() && node.text == node.hint {
        String::new()
    } else if node.password {
        "•".repeat(node.text.chars().count())
    } else {
        node.text.clone()
    };
    (label, value)
}

/// The screen in `xml`, on a display of `size` pixels (else as large as
/// the outermost nodes).
///
/// Elements are what a screen reader would stop at: things to act on, each
/// with the texts inside it as its label, and other nodes that say
/// something. Layouts are left out.
pub(crate) fn screen(xml: &str, size: Option<(f64, f64)>) -> Result<Screen, String> {
    let nodes = nodes(xml)?;
    let (width, height) = size.unwrap_or_else(|| {
        nodes
            .iter()
            .filter(|n| n.parent.is_none())
            .fold((0.0_f64, 0.0_f64), |(w, h), n| {
                (
                    w.max(n.frame.x + n.frame.width),
                    h.max(n.frame.y + n.frame.height),
                )
            })
    });
    let mut screen = Screen {
        app: nodes.first().map(|n| n.package.clone()).unwrap_or_default(),
        // Android's pixels are rig's points: a screenshot, the frames and
        // `adb shell input` all count the same.
        size: UiScreen {
            width,
            height,
            scale: 1.0,
        },
        ..Screen::default()
    };
    // Each node's scroll view (itself, or its parent's), and whether it is
    // a list. Compose has one class for both, so there it counts as one.
    let mut scroller: Vec<Option<(UiRect, bool)>> = Vec::with_capacity(nodes.len());
    // Nodes before this index are part of an element already listed.
    let mut inside = 0;
    for (i, node) in nodes.iter().enumerate() {
        let own = (node.scrollable && node.visible())
            .then(|| (node.frame, !tail(&node.class).contains("ScrollView")));
        screen.scrollers.extend(own.map(|(frame, _)| frame));
        scroller.push(own.or_else(|| node.parent.and_then(|p| scroller[p])));
        if !node.visible() {
            continue;
        }
        let found = |label: String, value: String| Found {
            element: UiElement {
                reference: String::new(),
                role: node.role().to_owned(),
                label,
                value,
                id: node.short_id().to_owned(),
                frame: node.frame,
                enabled: node.enabled,
                selected: node.selected,
                focused: node.focused,
            },
            class: node.class.clone(),
            full_id: node.id.clone(),
            scroller: scroller[i].map(|(frame, _)| frame),
            recycled: scroller[i].is_some_and(|(_, list)| list),
            length: node.text.encode_utf16().count(),
        };
        if i < inside {
            if !node.id.is_empty() {
                screen
                    .parts
                    .push(found(node.says().to_owned(), String::new()));
            }
            continue;
        }
        let (mut label, mut value) = if node.is_field() {
            field_text(node)
        } else if !node.desc.is_empty() && node.text != node.desc {
            (node.desc.clone(), node.text.clone())
        } else {
            (node.says().to_owned(), String::new())
        };
        if node.acts() && !node.is_field() {
            let holds_actions = nodes[i + 1..node.end]
                .iter()
                .any(|n| n.visible() && n.acts());
            // A page that takes taps (to hide the keyboard, say) is not a
            // button named after everything on it.
            let is_page = node.end > i + 1 && area(&node.frame) > width * height / 2.0;
            if holds_actions || is_page {
                if label.is_empty() {
                    continue;
                }
            } else {
                let below = said_below(&nodes, i);
                if label.is_empty() {
                    label = below;
                } else if value.is_empty() && below != label {
                    value = below;
                }
                inside = node.end;
            }
            if node.is_switch() {
                value = if node.checked { "1" } else { "0" }.to_owned();
            }
        } else if !node.is_field() && label.is_empty() {
            continue;
        }
        let mut found = found(label, value);
        found.element.reference = format!("e{}", screen.found.len() + 1);
        screen.found.push(found);
    }
    Ok(screen)
}

/// The current size of the main display, in the rotation it has now, from
/// `dumpsys window displays` (`init=1080x2400 420dpi cur=2400x1080 ...`).
pub(crate) fn display_size(out: &str) -> Option<(f64, f64)> {
    let main = out.find("mDisplayId=0").map_or(out, |at| &out[at..]);
    main.split_whitespace().find_map(|word| {
        let (w, h) = word.strip_prefix("cur=")?.split_once('x')?;
        let (w, h): (f64, f64) = (w.parse().ok()?, h.parse().ok()?);
        (w > 0.0 && h > 0.0).then_some((w, h))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEWS: &str = include_str!("../fixtures/uiautomator-views.xml");
    const COMPOSE: &str = include_str!("../fixtures/uiautomator-compose-landscape.xml");
    const DIALOG: &str = include_str!("../fixtures/uiautomator-permission-dialog.xml");

    fn read(xml: &str, size: (f64, f64)) -> Screen {
        screen(xml, Some(size)).unwrap()
    }

    #[test]
    fn a_views_screen() {
        let s = read(VIEWS, (1080.0, 2400.0));
        assert_eq!(s.app, "dev.rig.hellorig");
        assert_eq!(
            s.tree().to_string(),
            "text \"Hello, rig!\" id=\"title\" [ref=e1]\n\
             button \"Tapped 0 times\" [ref=e2]\n\
             textfield \"Your name\" id=\"name\" [ref=e3]\n\
             textfield value=\"a \\\"b\\\" <c> & d\\n👋\" id=\"notes\" [ref=e4] focused\n\
             textfield \"Password\" value=\"•••\" id=\"password\" [ref=e5]\n\
             switch \"Dark mode\" value=\"1\" id=\"dark\" [ref=e6]\n\
             button \"Ada Lovelace, 2 messages\" id=\"row\" [ref=e7]\n\
             button \"More options\" [ref=e8]\n\
             button \"Send\" id=\"send\" [ref=e9] disabled\n\
             adjustable \"Volume\" [ref=e10]\n\
             image \"Logo\" [ref=e11]\n\
             button \"OK\" id=\"android:id/button1\" [ref=e12]"
        );
        let button = &s.found[1];
        assert_eq!(
            button.element.frame,
            UiRect {
                x: 390.0,
                y: 400.0,
                width: 300.0,
                height: 126.0
            }
        );
        assert_eq!(button.class, "android.widget.Button");
        assert_eq!(s.found[2].full_id, "dev.rig.hellorig:id/name");
        // The row's texts are part of it, and still found by id.
        assert_eq!(s.parts.len(), 1);
        assert_eq!(s.parts[0].element.id, "row_title");
        // Only the row is in the list.
        assert_eq!(s.scrollers.len(), 1);
        assert_eq!(s.found[6].scroller, Some(s.scrollers[0]));
        assert_eq!(s.found[1].scroller, None);
    }

    #[test]
    fn a_compose_screen_in_landscape() {
        let s = screen(COMPOSE, None).unwrap();
        assert_eq!((s.size.width, s.size.height), (2400.0, 1080.0));
        assert_eq!(
            s.tree().to_string(),
            "text \"Settings\" [ref=e1]\n\
             button \"Save\" [ref=e2]\n\
             textfield value=\"Ada\" id=\"name\" [ref=e3]\n\
             switch \"Notifications\" value=\"0\" [ref=e4]"
        );
    }

    #[test]
    fn the_screen_can_be_another_apps() {
        let s = read(DIALOG, (1080.0, 2400.0));
        assert_eq!(s.app, "com.android.permissioncontroller");
        let tree = s.tree();
        assert!(tree.shows("While using the app"), "{tree}");
    }

    #[test]
    fn broken_xml_is_refused() {
        for (xml, says) in [
            ("", "no <hierarchy>"),
            ("ERROR: could not get idle state.", "no <hierarchy>"),
            ("<hierarchy rotation=\"0\"><node text=\"a", "inside a tag"),
            ("<hierarchy rotation=\"0\"><node text=\"a\">", "ends before"),
            ("<hierarchy></node></hierarchy>", "too many"),
            ("<hierarchy><node></hierarchy>", "without its end"),
        ] {
            let error = screen(xml, None).unwrap_err();
            assert!(error.contains(says), "{xml}: {error}");
        }
        assert!(
            screen("<hierarchy rotation=\"0\" />", None)
                .unwrap()
                .found
                .is_empty()
        );
    }

    #[test]
    fn attributes_survive_odd_text() {
        let a = attributes(r#"node text="x=1 > 0 /" content-desc='it"s' empty="" /"#);
        assert_eq!(a["text"], "x=1 > 0 /");
        assert_eq!(a["content-desc"], "it\"s");
        assert_eq!(a["empty"], "");
        assert_eq!(unescape("a&amp;lt; &bogus; & &#x41;"), "a&lt; &bogus; & A");
        assert_eq!(unescape("&#55357;&#56395; &#128075;"), "👋 👋");
        assert_eq!(unescape("é&é;"), "é&é;");
        assert_eq!(bounds("[0,-63][1080,210]").unwrap().height, 273.0);
        assert_eq!(bounds("[0,0]"), None);
    }

    #[test]
    fn the_size_is_the_rotated_one() {
        let out = "WINDOW MANAGER DISPLAY CONTENTS (dumpsys window displays)\n\
  Display: mDisplayId=2 (organized)\n\
    init=720x720 320dpi cur=720x720 app=720x720\n\
  Display: mDisplayId=0 (organized)\n\
    init=1080x2400 420dpi mMinSizeOfResizeableTaskDp=220 cur=2400x1080 app=2274x1080 rng=1080x1017-2337x2274\n";
        assert_eq!(display_size(out), Some((2400.0, 1080.0)));
        assert_eq!(
            display_size("init=720x1280 cur=720x1280"),
            Some((720.0, 1280.0))
        );
        assert_eq!(display_size("nothing"), None);
        assert_eq!(display_size("cur=0x0"), None);
    }
}
