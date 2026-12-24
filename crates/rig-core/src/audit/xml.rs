//! A small XML reader that keeps line numbers: enough for Android
//! manifests, `res/values` and XML property lists.

/// Deeper than any real file; stops hostile input from overflowing the
/// stack.
const MAX_DEPTH: usize = 128;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Attr {
    pub name: String,
    pub value: String,
    pub line: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Element {
    pub name: String,
    pub attrs: Vec<Attr>,
    pub children: Vec<Element>,
    /// The element's own text.
    pub text: String,
    pub line: u32,
}

impl Element {
    pub(super) fn attr(&self, name: &str) -> Option<&Attr> {
        self.attrs.iter().find(|a| a.name == name)
    }

    pub(super) fn value(&self, name: &str) -> Option<&str> {
        self.attr(name).map(|a| a.value.as_str())
    }

    pub(super) fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Element> {
        self.children.iter().filter(move |c| c.name == name)
    }

    pub(super) fn child(&self, name: &str) -> Option<&Element> {
        self.children.iter().find(|c| c.name == name)
    }
}

/// The document's root element; `None` if it is not well formed.
pub(super) fn parse(text: &str) -> Option<Element> {
    let mut stack: Vec<Element> = Vec::new();
    let mut at = 0;
    let mut line = 1;
    loop {
        let rest = &text[at..];
        let open = rest.find('<')?;
        if let Some(top) = stack.last_mut() {
            top.text.push_str(&unescape(&rest[..open]));
        }
        line += newlines(&rest[..open]);
        let tag = &rest[open..];
        let end = if let Some(comment) = tag.strip_prefix("<!--") {
            4 + comment.find("-->")? + 3
        } else if let Some(data) = tag.strip_prefix("<![CDATA[") {
            let len = data.find("]]>")?;
            stack.last_mut()?.text.push_str(&data[..len]);
            9 + len + 3
        } else if tag.starts_with("<?") {
            tag.find("?>")? + 2
        } else if tag.starts_with("<!") {
            tag.find('>')? + 1
        } else if tag.starts_with("</") {
            let end = tag.find('>')? + 1;
            let done = stack.pop()?;
            if done.name != tag[2..end - 1].trim() {
                return None;
            }
            match stack.last_mut() {
                Some(parent) => parent.children.push(done),
                None => return Some(done),
            }
            end
        } else {
            let end = tag_end(tag)?;
            let closed = tag[..end - 1].ends_with('/');
            let inner = &tag[1..end - if closed { 2 } else { 1 }];
            let element = element(inner, line)?;
            if !closed {
                stack.push(element);
                if stack.len() > MAX_DEPTH {
                    return None;
                }
            } else if let Some(parent) = stack.last_mut() {
                parent.children.push(element);
            } else {
                return Some(element);
            }
            end
        };
        line += newlines(&tag[..end]);
        at += open + end;
    }
}

fn newlines(text: &str) -> u32 {
    u32::try_from(text.matches('\n').count()).unwrap_or(u32::MAX)
}

/// Where a tag ends: `>` may appear inside quotes.
fn tag_end(tag: &str) -> Option<usize> {
    let mut quote = None;
    for (i, c) in tag.char_indices() {
        match quote {
            Some(q) if q == c => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '>' => return Some(i + 1),
            None => {}
        }
    }
    None
}

fn element(inner: &str, line: u32) -> Option<Element> {
    let name_end = inner
        .find(|c: char| c.is_whitespace())
        .unwrap_or(inner.len());
    let mut element = Element {
        name: inner[..name_end].to_owned(),
        line,
        ..Element::default()
    };
    if element.name.is_empty() {
        return None;
    }
    let mut at = name_end;
    while let Some(skip) = inner[at..].find(|c: char| !c.is_whitespace()) {
        let start = at + skip;
        let equals = start + inner[start..].find('=')?;
        let after = &inner[equals + 1..];
        let open = equals + 1 + (after.len() - after.trim_start().len());
        let quote = inner[open..]
            .chars()
            .next()
            .filter(|c| "\"'".contains(*c))?;
        let close = open + 1 + inner[open + 1..].find(quote)?;
        element.attrs.push(Attr {
            name: inner[start..equals].trim().to_owned(),
            value: unescape(&inner[open + 1..close]),
            line: line + newlines(&inner[..start]),
        });
        at = close + 1;
    }
    Some(element)
}

fn unescape(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    // `&amp;` last, so `&amp;lt;` stays `&lt;`.
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elements_attributes_and_lines() {
        let root = parse(
            "<?xml version=\"1.0\"?>\n<!-- <a> -->\n<m x='1'>\n  <a\n    n=\"a > b\"\n    v = \"&lt;&amp;\" />\n  <s>it&apos;s <![CDATA[<b>]]></s>\n</m>\n",
        )
        .unwrap();
        assert_eq!((root.name.as_str(), root.line), ("m", 3));
        let a = root.child("a").unwrap();
        assert_eq!(a.line, 4);
        assert_eq!(a.attr("n").unwrap().line, 5);
        assert_eq!(a.value("v"), Some("<&"));
        assert_eq!(root.child("s").unwrap().text, "it's <b>");
    }

    #[test]
    fn broken_files_are_refused() {
        for text in [
            "",
            "<",
            "<a>",
            "<a></b>",
            "<a b></a>",
            "<a b=c/>",
            "text",
            "<!--",
            "</a>",
            "<>",
        ] {
            assert_eq!(parse(text), None, "{text}");
        }
        assert_eq!(parse(&"<a>".repeat(100_000)), None);
    }
}
