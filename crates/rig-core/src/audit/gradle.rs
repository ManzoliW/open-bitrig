//! Android build scripts (Kotlin and Groovy) as nested blocks. Only plain
//! values are read; anything computed is left as an expression.

use super::source::{Lang, Source, line_at};

/// Deeper than any real script; stops hostile input from overflowing the
/// stack when the blocks are dropped.
const MAX_DEPTH: usize = 128;

/// A `name { ... }` block.
#[derive(Debug, Default)]
pub(super) struct Block {
    /// What is before the brace, such as `getByName("release")`.
    pub head: String,
    /// The statements, and their lines.
    pub statements: Vec<(String, u32)>,
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Assigned {
    /// A literal, without quotes.
    Literal(String, u32),
    /// Computed: the expression.
    Expression(String, u32),
    Missing,
}

/// Parses a build script. Unbalanced braces end blocks early rather than
/// fail: the caller only trusts literals it finds.
pub(super) fn parse(text: &str) -> Block {
    let source = Source::parse(text, Lang::Gradle);
    let shown = &source.uncommented;
    let mut stack = vec![Block::default()];
    let mut start = 0;
    let mut parens = 0usize;
    for (i, b) in source.code.bytes().enumerate() {
        match b {
            b'(' | b'[' => parens += 1,
            b')' | b']' => parens = parens.saturating_sub(1),
            _ if parens > 0 => {}
            b'\n' | b';' | b'}' | b'{' => {
                let raw = &shown[start..i];
                let statement = raw.trim();
                let at = start + (raw.len() - raw.trim_start().len());
                start = i + 1;
                if b == b'{' {
                    if stack.len() > MAX_DEPTH {
                        return Block::default();
                    }
                    stack.push(Block {
                        head: statement.to_owned(),
                        ..Block::default()
                    });
                    continue;
                }
                if let Some(top) = stack.last_mut().filter(|_| !statement.is_empty()) {
                    top.statements
                        .push((statement.to_owned(), line_at(shown, at)));
                }
                if b == b'}' && stack.len() > 1 {
                    close(&mut stack);
                }
            }
            _ => {}
        }
    }
    let rest = shown[start.min(shown.len())..].trim();
    if let Some(top) = stack.last_mut().filter(|_| !rest.is_empty()) {
        top.statements
            .push((rest.to_owned(), line_at(shown, start)));
    }
    while stack.len() > 1 {
        close(&mut stack);
    }
    stack.pop().unwrap_or_default()
}

fn close(stack: &mut Vec<Block>) {
    if let Some(done) = stack.pop()
        && let Some(parent) = stack.last_mut()
    {
        parent.blocks.push(done);
    }
}

impl Block {
    /// Blocks called `name`, also as `getByName("name")` and the like.
    pub(super) fn named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Block> {
        self.blocks.iter().filter(move |b| b.is_named(name))
    }

    fn is_named(&self, name: &str) -> bool {
        self.head == name
            || self.head.contains(&format!("\"{name}\""))
            || self.head.contains(&format!("'{name}'"))
    }

    /// The value last assigned to one of `names` in this block itself.
    pub(super) fn assigned(&self, names: &[&str]) -> Assigned {
        let mut found = Assigned::Missing;
        for (statement, line) in &self.statements {
            for name in names {
                let Some(rest) = statement.strip_prefix(name) else {
                    continue;
                };
                // `x = 1`, `x 1` and `x(1)`, but not `xs`, `x.y` or `x == 1`.
                let value = match rest.chars().next() {
                    Some('(') => rest[1..].strip_suffix(')'),
                    Some('=' | ' ' | '\t') => {
                        let rest = rest.trim_start();
                        Some(rest.strip_prefix('=').unwrap_or(rest))
                    }
                    _ => None,
                };
                if let Some(value) = value {
                    found = match literal(value.trim()) {
                        Some(text) => Assigned::Literal(text, *line),
                        None => Assigned::Expression(value.trim().to_owned(), *line),
                    };
                }
            }
        }
        // `targetSdk { version = release(36) }`
        for block in names.iter().flat_map(|name| self.named(name)) {
            if let Assigned::Expression(value, line) = block.assigned(&["version"]) {
                let api = value
                    .strip_prefix("release(")
                    .and_then(|v| v.strip_suffix(')'))
                    .and_then(|v| literal(v.trim()));
                found = match api {
                    Some(api) => Assigned::Literal(api, line),
                    None => Assigned::Expression(value, line),
                };
            }
        }
        found
    }
}

/// A plain string, number or boolean.
fn literal(value: &str) -> Option<String> {
    if let Some(quote) = value.chars().next().filter(|c| "\"'".contains(*c)) {
        let inner = value[1..].strip_suffix(quote)?;
        return (!inner.contains([quote, '$', '\\'])).then(|| inner.to_owned());
    }
    let number: String = value.chars().filter(|c| *c != '_').collect();
    (value == "true"
        || value == "false"
        || (!number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())))
    .then_some(number)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(value: &str, line: u32) -> Assigned {
        Assigned::Literal(value.into(), line)
    }

    #[test]
    fn kotlin_and_groovy_read_the_same() {
        for text in [
            "android {\n  defaultConfig {\n    applicationId = \"a.b\" // no \"x\"\n    versionCode = 1_000\n    targetSdk = 36\n  }\n}\n",
            "android {\n  defaultConfig {\n    applicationId 'a.b' /* { */\n    versionCode 1000\n    targetSdkVersion(36)\n  }\n}\n",
        ] {
            let root = parse(text);
            let config = root.named("android").next().unwrap();
            let config = config.named("defaultConfig").next().unwrap();
            assert_eq!(config.assigned(&["applicationId"]), set("a.b", 3));
            assert_eq!(config.assigned(&["versionCode"]), set("1000", 4));
            assert_eq!(
                config.assigned(&["targetSdk", "targetSdkVersion"]),
                set("36", 5)
            );
            assert_eq!(config.assigned(&["minSdk"]), Assigned::Missing);
        }
    }

    #[test]
    fn computed_values_stay_expressions() {
        let root = parse(
            "a = libs.versions.a.get().toInt()\nb = \"x.$y\"\nc = \"x\" + y\nab = 1\ntargetSdk { version = release(36) }\nbuildTypes { getByName(\"release\") { isMinifyEnabled = true } }\n",
        );
        assert_eq!(
            root.assigned(&["a"]),
            Assigned::Expression("libs.versions.a.get().toInt()".into(), 1)
        );
        assert!(matches!(root.assigned(&["b"]), Assigned::Expression(..)));
        assert!(matches!(root.assigned(&["c"]), Assigned::Expression(..)));
        assert_eq!(root.assigned(&["targetSdk"]), set("36", 5));
        let types = root.named("buildTypes").next().unwrap();
        let release = types.named("release").next().unwrap();
        assert_eq!(release.assigned(&["isMinifyEnabled"]), set("true", 6));
    }

    #[test]
    fn broken_scripts_do_not_panic() {
        for text in ["", "}", "{", "a {", "a = (", "}}}{", "\"", "a = '", "é {"] {
            parse(text);
        }
        parse(&"{".repeat(100_000));
    }
}
