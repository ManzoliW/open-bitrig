//! Just enough of Swift, Objective-C, Kotlin, Java and Gradle to tell code
//! from comments and strings, and release code from debug code.

use std::net::{IpAddr, Ipv4Addr};
use std::ops::Range;
use std::path::Path;

/// Files larger than this are not read: no hand-written source is.
const MAX_TEXT: u64 = 4 * 1024 * 1024;

/// A text file as UTF-8 (`.strings` files may be UTF-16); `None` if it is
/// missing, too large or binary.
pub(super) fn read_text(path: &Path) -> Option<String> {
    // A link in the project may lead to a device or a pipe, without an end.
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_TEXT {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let utf16 = |big: bool| {
        let units = bytes[2..].as_chunks::<2>().0.iter().map(|pair| {
            if big {
                u16::from_be_bytes(*pair)
            } else {
                u16::from_le_bytes(*pair)
            }
        });
        char::decode_utf16(units)
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect::<String>()
    };
    match bytes.as_slice() {
        [0xff, 0xfe, ..] => Some(utf16(false)),
        [0xfe, 0xff, ..] => Some(utf16(true)),
        [0xef, 0xbb, 0xbf, rest @ ..] => Some(String::from_utf8_lossy(rest).into_owned()),
        _ if bytes.contains(&0) || bytes.starts_with(b"bplist") => None,
        _ => Some(match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
        }),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Lang {
    Swift,
    ObjC,
    /// Kotlin and Java.
    Jvm,
    /// Groovy and Kotlin build scripts.
    Gradle,
}

impl Lang {
    /// The language of an app's source file, by extension.
    pub(super) fn of(path: &Path) -> Option<Self> {
        match path.extension()?.to_str()? {
            "swift" => Some(Self::Swift),
            "m" | "mm" | "h" => Some(Self::ObjC),
            "kt" | "java" => Some(Self::Jvm),
            _ => None,
        }
    }
}

/// A string literal: where it starts, and its text as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Literal {
    pub start: usize,
    pub text: String,
}

/// A source file taken apart.
#[derive(Debug)]
pub(super) struct Source {
    /// The file with comments, string contents and debug-only code blanked;
    /// offsets are the file's.
    pub code: String,
    /// The strings in the code that is left.
    pub strings: Vec<Literal>,
    /// The file with only comments blanked.
    pub uncommented: String,
    /// `code` without white space, except one space between two words.
    compact: String,
    /// For each byte of `compact`, its offset in the file.
    offsets: Vec<usize>,
    /// Where each line ends.
    newlines: Vec<usize>,
}

impl Source {
    pub(super) fn parse(text: &str, lang: Lang) -> Self {
        let (code, uncommented, mut strings) = lex(text, lang);
        let skipped = match lang {
            Lang::Swift | Lang::ObjC => {
                let mut skipped = debug_only(&code);
                skipped.extend(blocks_after(&code, "#Preview", None));
                skipped.extend(blocks_after(&code, "PreviewProvider", None));
                skipped
            }
            Lang::Jvm => blocks_after(&code, "@Preview", Some("fun ")),
            Lang::Gradle => Vec::new(),
        };
        let mut code = code.into_bytes();
        for range in &skipped {
            blank(&mut code, range.clone());
        }
        strings.retain(|s| !skipped.iter().any(|r| r.contains(&s.start)));
        let code = into_string(code);
        let (compact, offsets) = compact(&code);
        let newlines = code.match_indices('\n').map(|(i, _)| i).collect();
        Self {
            code,
            strings,
            uncommented,
            compact,
            offsets,
            newlines,
        }
    }

    /// The line of the first use of `pattern`, which is written without
    /// white space; whole words only.
    pub(super) fn find(&self, pattern: &str) -> Option<u32> {
        let text = self.compact.as_bytes();
        let first = pattern.as_bytes().first().copied().is_some_and(is_word);
        let last = pattern.as_bytes().last().copied().is_some_and(is_word);
        self.compact
            .match_indices(pattern)
            .find(|(at, _)| {
                let end = at + pattern.len();
                !(first && *at > 0 && is_word(text[at - 1]))
                    && !(last && text.get(end).copied().is_some_and(is_word))
            })
            .map(|(at, _)| self.line(self.offsets[at]))
    }

    pub(super) fn line(&self, offset: usize) -> u32 {
        let line = self.newlines.partition_point(|&n| n < offset) + 1;
        u32::try_from(line).unwrap_or(u32::MAX)
    }

    /// The code just before a literal, without white space.
    pub(super) fn before(&self, literal: &Literal) -> &str {
        let end = self.offsets.partition_point(|&o| o < literal.start);
        let from = (0..=end.saturating_sub(40))
            .rev()
            .find(|&i| self.compact.is_char_boundary(i))
            .unwrap_or(0);
        &self.compact[from..end]
    }

    /// Whether the literal's line, or the one above, mentions a debug flag
    /// (`if (BuildConfig.DEBUG) ...`).
    fn near_debug(&self, literal: &Literal) -> bool {
        let line = self.line(literal.start) as usize;
        self.code
            .lines()
            .skip(line.saturating_sub(2))
            .take(if line < 2 { 1 } else { 2 })
            .any(|l| l.contains("DEBUG") || l.contains("isDebug"))
    }

    /// Literals that point at this machine or a private network, and are
    /// used as an address rather than compared with one.
    pub(super) fn local_urls(&self) -> Vec<(u32, String)> {
        self.strings
            .iter()
            .filter_map(|s| {
                let url = local_url(&s.text)?;
                let before = self.before(s);
                let compared = ["hasPrefix(", "startsWith(", "contains(", "equals(", "=="]
                    .iter()
                    .any(|c| before.ends_with(c));
                (!compared && !self.near_debug(s)).then(|| (self.line(s.start), url))
            })
            .collect()
    }

    /// Placeholder text a user would see.
    pub(super) fn placeholders(&self) -> Vec<(u32, String)> {
        /// Code that shows the string after it. `TODO` in a log message or
        /// an assertion is no one's problem.
        const SHOWN: [&str; 12] = [
            "Text(",
            "Label(",
            "Button(",
            "TextField(",
            "navigationTitle(",
            "LocalizedStringKey(",
            "NSLocalizedString(",
            "String(localized:",
            "title:",
            "setText(",
            "setTitle(",
            "text=",
        ];
        self.strings
            .iter()
            .filter(|s| {
                is_lorem(&s.text)
                    || (is_placeholder(&s.text)
                        && SHOWN
                            .iter()
                            .any(|c| self.before(s).trim_end_matches('@').ends_with(c)))
            })
            .map(|s| (self.line(s.start), shorten(&s.text)))
            .collect()
    }
}

fn is_lorem(text: &str) -> bool {
    text.to_ascii_lowercase().contains("lorem ipsum")
}

/// Filler nobody means to ship: Lorem ipsum, or a leading `TODO:`.
pub(super) fn is_placeholder(text: &str) -> bool {
    let text = text.trim();
    is_lorem(text) || text == "FIXME" || text.starts_with("TODO:") || text.starts_with("FIXME:")
}

/// A string to quote in a message: one line, not too long.
pub(super) fn shorten(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= 60 {
        return line;
    }
    line.chars().take(57).chain("...".chars()).collect()
}

/// The first URL in `text` whose host is this machine or on a private
/// network.
pub(super) fn local_url(text: &str) -> Option<String> {
    for (at, _) in text.match_indices("://") {
        let scheme = text[..at]
            .rsplit(|c: char| !c.is_ascii_alphanumeric())
            .next()
            .unwrap_or("");
        if !["http", "https", "ws", "wss"].contains(&scheme.to_ascii_lowercase().as_str()) {
            continue;
        }
        let rest = &text[at + 3..];
        let end = rest
            .find(|c: char| c.is_whitespace() || "/?#\"'\\<>)".contains(c))
            .unwrap_or(rest.len());
        let authority = &rest[..end];
        let host = if let Some(v6) = authority.strip_prefix('[') {
            v6.split(']').next().unwrap_or("")
        } else {
            authority.split(':').next().unwrap_or("")
        };
        let local = match host.parse::<IpAddr>() {
            Ok(IpAddr::V4(ip)) => {
                ip.is_private() || ip.is_loopback() || ip == Ipv4Addr::UNSPECIFIED
            }
            Ok(IpAddr::V6(ip)) => ip.is_loopback(),
            Err(_) => host.eq_ignore_ascii_case("localhost"),
        };
        if local {
            return Some(format!("{scheme}://{authority}"));
        }
    }
    None
}

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

fn blank(bytes: &mut [u8], range: Range<usize>) {
    let end = range.end.min(bytes.len());
    for b in &mut bytes[range.start.min(end)..end] {
        if *b != b'\n' {
            *b = b' ';
        }
    }
}

/// Ranges are blanked at ASCII delimiters, so this is always UTF-8.
fn into_string(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

fn compact(code: &str) -> (String, Vec<usize>) {
    let mut out = Vec::with_capacity(code.len() / 2);
    let mut offsets = Vec::with_capacity(code.len() / 2);
    let mut gap = false;
    for (i, b) in code.bytes().enumerate() {
        if b.is_ascii_whitespace() {
            gap = true;
            continue;
        }
        if gap && is_word(b) && out.last().copied().is_some_and(is_word) {
            out.push(b' ');
            offsets.push(i);
        }
        gap = false;
        out.push(b);
        offsets.push(i);
    }
    (into_string(out), offsets)
}

/// Splits a file into code, code with strings, and the strings.
fn lex(text: &str, lang: Lang) -> (String, String, Vec<Literal>) {
    let bytes = text.as_bytes();
    let mut code = bytes.to_vec();
    let mut uncommented = bytes.to_vec();
    let mut strings = Vec::new();
    let nested = matches!(lang, Lang::Swift | Lang::Jvm);
    let mut i = 0;
    while i < bytes.len() {
        let rest = &bytes[i..];
        if rest.starts_with(b"//") {
            let end = i + rest.iter().position(|b| *b == b'\n').unwrap_or(rest.len());
            blank(&mut code, i..end);
            blank(&mut uncommented, i..end);
            i = end;
        } else if rest.starts_with(b"/*") {
            let end = comment_end(bytes, i, nested);
            blank(&mut code, i..end);
            blank(&mut uncommented, i..end);
            i = end;
        } else if let Some((open, close, end)) = string_at(bytes, i, lang) {
            let content = i + open..end - close;
            strings.push(Literal {
                start: i,
                text: text[content.clone()].to_owned(),
            });
            blank(&mut code, content);
            i = end;
        } else if bytes[i] == b'\'' && matches!(lang, Lang::ObjC | Lang::Jvm) {
            // A character, which may be a quote.
            let from = i + if bytes.get(i + 1) == Some(&b'\\') {
                3
            } else {
                2
            };
            let close = (from..(i + 12).min(bytes.len())).find(|&j| bytes[j] == b'\'');
            let end = close.map_or(i + 1, |j| j + 1);
            if end > i + 1 {
                blank(&mut code, i + 1..end - 1);
            }
            i = end;
        } else {
            i += 1;
        }
    }
    (into_string(code), into_string(uncommented), strings)
}

fn comment_end(bytes: &[u8], start: usize, nested: bool) -> usize {
    let mut depth = 1;
    let mut i = start + 2;
    while i < bytes.len() {
        if bytes[i..].starts_with(b"*/") {
            depth -= 1;
            i += 2;
            if depth == 0 {
                return i;
            }
        } else if nested && bytes[i..].starts_with(b"/*") {
            depth += 1;
            i += 2;
        } else {
            i += 1;
        }
    }
    bytes.len()
}

/// The string starting at `start`: the lengths of its delimiters and its
/// end.
fn string_at(bytes: &[u8], start: usize, lang: Lang) -> Option<(usize, usize, usize)> {
    let hashes = if lang == Lang::Swift {
        bytes[start..].iter().take_while(|b| **b == b'#').count()
    } else {
        0
    };
    let at = start + hashes;
    let quote = *bytes.get(at)?;
    if quote != b'"' && !(quote == b'\'' && lang == Lang::Gradle) {
        return None;
    }
    let long = bytes[at..].starts_with(&[quote; 3]) && lang != Lang::ObjC;
    let quotes = if long { 3 } else { 1 };
    let open = hashes + quotes;
    let mut i = at + quotes;
    while i < bytes.len() {
        let rest = &bytes[i..];
        if rest[0] == b'\\' && hashes == 0 {
            // `\(...)`: Swift interpolation, which may hold strings.
            i = if lang == Lang::Swift && rest.get(1) == Some(&b'(') {
                interpolation_end(bytes, i + 2, b'(', b')')
            } else {
                i + 2
            };
        } else if rest.starts_with(b"${") && matches!(lang, Lang::Jvm | Lang::Gradle) {
            i = interpolation_end(bytes, i + 2, b'{', b'}');
        } else if rest[0] == b'\n' && !long {
            // Not closed on its line: broken code, or not a string.
            return Some((open, 0, i));
        } else if rest.iter().take(quotes).filter(|b| **b == quote).count() == quotes
            && rest[quotes..].iter().take_while(|b| **b == b'#').count() >= hashes
        {
            return Some((open, open, i + open));
        } else {
            i += 1;
        }
    }
    Some((open, 0, bytes.len()))
}

fn interpolation_end(bytes: &[u8], from: usize, open: u8, close: u8) -> usize {
    let mut depth = 1;
    let mut quoted = false;
    let mut i = from;
    while i < bytes.len() {
        match bytes[i] {
            b'\n' => return i,
            b'\\' if quoted => i += 1,
            b'"' => quoted = !quoted,
            b if b == open && !quoted => depth += 1,
            b if b == close && !quoted => {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    bytes.len()
}

/// `{ ... }` blocks opened after each `marker` (and then `also`).
fn blocks_after(code: &str, marker: &str, also: Option<&str>) -> Vec<Range<usize>> {
    code.match_indices(marker)
        .filter_map(|(at, _)| {
            // `@PreviewParameter` marks an argument, not a preview.
            if code[at + marker.len()..].starts_with("Parameter") {
                return None;
            }
            let from = match also {
                Some(also) => at + code[at..].find(also)?,
                None => at,
            };
            let open = from + code[from..].find('{')?;
            Some(at..block_end(code.as_bytes(), open))
        })
        .collect()
}

fn block_end(code: &[u8], open: usize) -> usize {
    let mut depth = 0usize;
    for (i, b) in code.iter().enumerate().skip(open) {
        match b {
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
    }
    code.len()
}

/// Whether an `#if` condition holds in an App Store build for iOS, when
/// that is certain.
fn in_release(condition: &str) -> Option<bool> {
    let condition: String = condition.split_whitespace().collect();
    let any: Vec<&str> = condition.split("||").collect();
    if any.len() > 1 {
        // Parentheses around several terms are not taken apart.
        let grouped = any
            .iter()
            .any(|t| t.matches('(').count() != t.matches(')').count());
        let known: Vec<_> = any.iter().map(|t| in_release(t)).collect();
        return if grouped {
            None
        } else if known.contains(&Some(true)) {
            Some(true)
        } else if known.iter().all(|k| *k == Some(false)) {
            Some(false)
        } else {
            None
        };
    }
    let term = |t: &str| match t {
        "DEBUG" | "defined(DEBUG)" => Some(false),
        "targetEnvironment(simulator)" | "TARGET_OS_SIMULATOR" => Some(false),
        "os(macOS)" | "os(watchOS)" | "os(tvOS)" | "os(visionOS)" => Some(false),
        "os(iOS)" => Some(true),
        _ => None,
    };
    let mut all = Some(true);
    for t in condition.split("&&") {
        let value = match t.strip_prefix('!') {
            Some(t) => term(t).map(|v| !v),
            None => term(t),
        };
        match value {
            Some(false) => return Some(false),
            Some(true) => {}
            None => all = None,
        }
    }
    all
}

/// Code that `#if` leaves out of an App Store build.
fn debug_only(code: &str) -> Vec<Range<usize>> {
    struct Branch {
        /// This branch is certainly left out.
        skip: bool,
        /// An earlier branch, or this one, is certainly taken.
        taken: bool,
    }
    let mut out = Vec::new();
    let mut stack: Vec<Branch> = Vec::new();
    let mut offset = 0;
    for line in code.split_inclusive('\n') {
        let text = line.trim();
        let branch = |condition: Option<bool>, taken: bool| Branch {
            skip: taken || condition == Some(false),
            taken: taken || condition == Some(true),
        };
        if let Some(name) = text.strip_prefix("#ifdef ") {
            stack.push(branch(in_release(name), false));
        } else if let Some(name) = text.strip_prefix("#ifndef ") {
            stack.push(branch(in_release(name).map(|v| !v), false));
        } else if let Some(condition) = text
            .strip_prefix("#elseif")
            .or_else(|| text.strip_prefix("#elif"))
        {
            if let Some(last) = stack.pop() {
                stack.push(branch(in_release(condition), last.taken));
            }
        } else if text.starts_with("#else") {
            if let Some(last) = stack.pop() {
                stack.push(branch(None, last.taken));
            }
        } else if text.starts_with("#endif") {
            stack.pop();
        } else if let Some(condition) = text.strip_prefix("#if") {
            stack.push(branch(in_release(condition), false));
        } else if stack.iter().any(|b| b.skip) {
            out.push(offset..offset + line.len());
        }
        offset += line.len();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_is_told_from_comments_and_strings() {
        let s = Source::parse(
            "// CNContactStore()\n/* a /* b */ CNContactStore() */\nlet a = \"CNContactStore()\"\n\
             let b = \"x \\(f(\"y\")) z\"; foo . bar(\n  .video )\nlet c = #\"a\"b\"#\n",
            Lang::Swift,
        );
        assert_eq!(s.find("CNContactStore("), None);
        assert_eq!(s.find("foo.bar(.video"), Some(4));
        assert_eq!(s.find("oo.bar("), None, "whole words only");
        let texts: Vec<_> = s.strings.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(texts, ["CNContactStore()", "x \\(f(\"y\")) z", "a\"b"]);
    }

    #[test]
    fn quotes_in_characters_do_not_open_strings() {
        let s = Source::parse("val q = '\"'\nval e = '\\''\nfoo()\n", Lang::Jvm);
        assert!(s.strings.is_empty());
        assert_eq!(s.find("foo("), Some(3));
    }

    #[test]
    fn debug_code_and_previews_are_left_out() {
        let s = Source::parse(
            "#if DEBUG\nlet u = \"http://localhost:1\"\n#else\nlet u = \"http://10.0.0.1\"\n#endif\n\
             #if !DEBUG\nrelease()\n#else\ndebug()\n#endif\n#if FOO\nmaybe()\n#endif\n\
             #Preview {\n  Text(\"Lorem ipsum\")\n}\n\
             #if DEBUG || targetEnvironment(simulator)\nlocal()\n#endif\n",
            Lang::Swift,
        );
        assert_eq!(s.find("local("), None);
        assert_eq!(in_release("DEBUG || BETA"), None);
        assert_eq!(in_release("BETA || os(iOS)"), Some(true));
        assert_eq!(in_release("!(A || os(iOS) || B)"), None);
        assert_eq!(s.local_urls(), [(4, "http://10.0.0.1".to_owned())]);
        assert_eq!(s.find("release("), Some(7));
        assert_eq!(s.find("debug("), None);
        assert_eq!(s.find("maybe("), Some(12));
        assert!(s.placeholders().is_empty());
    }

    #[test]
    fn placeholders_are_only_reported_where_users_see_them() {
        let s = Source::parse(
            "fatalError(\"TODO: later\")\nText(\"TODO: title\")\nText(\"Todo\")\nlet x = \"Lorem ipsum dolor\"\n",
            Lang::Swift,
        );
        let lines: Vec<u32> = s.placeholders().into_iter().map(|p| p.0).collect();
        assert_eq!(lines, [2, 4]);
    }

    #[test]
    fn local_addresses() {
        for url in [
            "http://localhost:8080/api",
            "ws://127.0.0.1",
            "see https://192.168.1.4/x",
            "http://10.0.2.2:3000",
            "http://172.16.0.1",
            "http://[::1]:80/",
        ] {
            assert!(local_url(url).is_some(), "{url}");
        }
        for url in [
            "https://example.com",
            "https://localhost.example.com",
            "http://172.32.0.1",
            "http://1.10.0.1",
            "localhost",
            "app://localhost",
        ] {
            assert_eq!(local_url(url), None, "{url}");
        }
        let s = Source::parse(
            "if url.hasPrefix(\"http://localhost\") {}\nval u = if (BuildConfig.DEBUG) \"http://10.0.2.2\" else p\n",
            Lang::Jvm,
        );
        assert!(s.local_urls().is_empty());
    }

    #[test]
    fn unfinished_files_do_not_panic() {
        for text in [
            "\"", "\"\"\"", "/*", "'", "#\"", "\"\\", "\"\\(", "'\\", "#if", "é\"é", "#Preview",
            "/",
        ] {
            for lang in [Lang::Swift, Lang::ObjC, Lang::Jvm, Lang::Gradle] {
                Source::parse(text, lang);
            }
        }
    }
}
