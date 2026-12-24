//! Property lists with line numbers, in the two text forms an Xcode project
//! holds: XML (`Info.plist`) and OpenStep (`project.pbxproj`).

use std::collections::BTreeMap;

use super::xml::{self, Element};

/// Deeper than any real file; see [`xml`].
const MAX_DEPTH: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Value {
    /// Also numbers and dates.
    String(String),
    Bool(bool),
    Array(Vec<Node>),
    Dict(BTreeMap<String, Node>),
}

/// A value and the line it (or its key) is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Node {
    pub value: Value,
    pub line: u32,
}

impl Node {
    pub(super) fn get(&self, key: &str) -> Option<&Node> {
        self.dict()?.get(key)
    }

    pub(super) fn dict(&self) -> Option<&BTreeMap<String, Node>> {
        match &self.value {
            Value::Dict(d) => Some(d),
            _ => None,
        }
    }

    pub(super) fn str(&self) -> Option<&str> {
        match &self.value {
            Value::String(s) => Some(s),
            _ => None,
        }
    }

    /// An array's strings; a lone string counts as an array of one.
    pub(super) fn strings(&self) -> Vec<&str> {
        match &self.value {
            Value::Array(items) => items.iter().filter_map(Node::str).collect(),
            Value::String(s) => vec![s],
            _ => Vec::new(),
        }
    }

    /// The string under `key`.
    pub(super) fn text(&self, key: &str) -> Option<&str> {
        self.get(key)?.str()
    }

    /// The strings under `key`.
    pub(super) fn list(&self, key: &str) -> Vec<&str> {
        self.get(key).map(Node::strings).unwrap_or_default()
    }
}

/// Reads an XML property list.
pub(super) fn parse_xml(text: &str) -> Option<Node> {
    let root = xml::parse(text)?;
    if root.name != "plist" {
        return None;
    }
    from_element(root.children.first()?)
}

fn from_element(e: &Element) -> Option<Node> {
    let value = match e.name.as_str() {
        "dict" => {
            let mut dict = BTreeMap::new();
            let mut children = e.children.iter();
            while let Some(key) = children.next() {
                if key.name != "key" {
                    return None;
                }
                let mut node = from_element(children.next()?)?;
                node.line = key.line;
                dict.insert(key.text.clone(), node);
            }
            Value::Dict(dict)
        }
        "array" => Value::Array(e.children.iter().map(from_element).collect::<Option<_>>()?),
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        "string" | "integer" | "real" | "date" | "data" => Value::String(e.text.clone()),
        _ => return None,
    };
    Some(Node {
        value,
        line: e.line,
    })
}

/// Reads an OpenStep property list, such as `project.pbxproj`.
pub(super) fn parse_openstep(text: &str) -> Option<Node> {
    let mut p = OpenStep {
        text,
        at: 0,
        line: 1,
    };
    let node = p.node(0)?;
    p.space();
    (p.at == text.len()).then_some(node)
}

struct OpenStep<'a> {
    text: &'a str,
    at: usize,
    line: u32,
}

impl OpenStep<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    fn advance(&mut self, to: usize) {
        let passed = &self.text.as_bytes()[self.at..to];
        self.line += u32::try_from(passed.iter().filter(|b| **b == b'\n').count()).unwrap_or(0);
        self.at = to;
    }

    /// Skips white space and comments.
    fn space(&mut self) {
        loop {
            let rest = &self.text[self.at..];
            let skip = rest.len() - rest.trim_start().len();
            let rest = &rest[skip..];
            let comment = if rest.starts_with("//") {
                rest.find('\n').unwrap_or(rest.len())
            } else if rest.starts_with("/*") {
                rest.find("*/").map_or(rest.len(), |i| i + 2)
            } else {
                0
            };
            self.advance(self.at + skip + comment);
            if comment == 0 {
                return;
            }
        }
    }

    fn eat(&mut self, byte: u8) -> bool {
        self.space();
        let hit = self.peek() == Some(byte);
        if hit {
            self.advance(self.at + 1);
        }
        hit
    }

    fn node(&mut self, depth: usize) -> Option<Node> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.space();
        let line = self.line;
        let value = if self.eat(b'{') {
            let mut dict = BTreeMap::new();
            while !self.eat(b'}') {
                let line = self.line;
                let key = self.string()?;
                if !self.eat(b'=') {
                    return None;
                }
                let mut node = self.node(depth + 1)?;
                node.line = line;
                if !self.eat(b';') {
                    return None;
                }
                dict.insert(key, node);
            }
            Value::Dict(dict)
        } else if self.eat(b'(') {
            let mut items = Vec::new();
            while !self.eat(b')') {
                items.push(self.node(depth + 1)?);
                if !self.eat(b',') {
                    if self.eat(b')') {
                        break;
                    }
                    return None;
                }
            }
            Value::Array(items)
        } else {
            Value::String(self.string()?)
        };
        Some(Node { value, line })
    }

    fn string(&mut self) -> Option<String> {
        self.space();
        let rest = &self.text[self.at..];
        let quote = rest.chars().next().filter(|c| "\"'".contains(*c));
        let Some(quote) = quote else {
            let end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || "_$/:.-+@".contains(c)))
                .unwrap_or(rest.len());
            self.advance(self.at + end);
            return (end > 0).then(|| rest[..end].to_owned());
        };
        let mut out = String::new();
        let mut chars = rest.char_indices().skip(1);
        while let Some((i, c)) = chars.next() {
            if c == quote {
                self.advance(self.at + i + 1);
                return Some(out);
            }
            if c != '\\' {
                out.push(c);
                continue;
            }
            match chars.next()?.1 {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                c => out.push(c),
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml_values_carry_their_keys_line() {
        let plist = parse_xml(
            "<?xml version=\"1.0\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD\" \"x\">\n<plist version=\"1.0\">\n<dict>\n<key>A</key>\n<string>x &amp; y</string>\n<key>B</key><true/>\n<key>C</key><array><string>1</string></array>\n</dict>\n</plist>\n",
        )
        .unwrap();
        assert_eq!(plist.text("A"), Some("x & y"));
        assert_eq!(plist.get("A").unwrap().line, 5);
        assert_eq!(plist.get("B").unwrap().value, Value::Bool(true));
        assert_eq!(plist.list("C"), ["1"]);
        assert_eq!(parse_xml("<dict/>"), None);
        assert_eq!(parse_xml("<plist><dict><key>A</key></dict></plist>"), None);
    }

    #[test]
    fn openstep_as_xcode_writes_it() {
        let node = parse_openstep(
            "// !$*UTF8*$!\n{\n\ta /* c */ = { isa = X; };\n\t\"k[sdk=*]\" = \"say \\\"hi\\\"\";\n\tl = (\n\t\t1,\n\t\t\"a b\",\n\t);\n}\n",
        )
        .unwrap();
        assert_eq!(node.get("a").unwrap().text("isa"), Some("X"));
        assert_eq!(node.text("k[sdk=*]"), Some("say \"hi\""));
        assert_eq!(node.get("l").unwrap().line, 5);
        assert_eq!(node.list("l"), ["1", "a b"]);
        for text in ["", "{", "{a}", "{a=1}", "(1 2)", "{a=1;} x", "\"a"] {
            assert_eq!(parse_openstep(text), None, "{text}");
        }
        assert_eq!(parse_openstep(&"(".repeat(100_000)), None);
    }
}
