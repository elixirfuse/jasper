//! A bounded, hand-rolled XML reader for ENEX exports.
//!
//! ENEX is a flat document — an `en-export` root holding `note` elements —
//! so a pull parser plus a small element tree for the captured subtrees
//! covers everything the conversion reads. Every loop advances through the
//! input, and depth, child, element, and event budgets turn a hostile file
//! into an error rather than a hang or a stack overflow. Element and
//! attribute names are lowercased (exporters mix cases, e.g. `taskStatus`);
//! text events have entities decoded, CDATA sections do not.

/// Hard cap on parse events per wanted element (reset when one is
/// emitted); input that decomposes into more fails cleanly instead of
/// grinding.
const MAX_EVENTS: usize = 1_000_000;

/// Maximum nesting depth of the built tree.
const MAX_DEPTH: usize = 128;

/// Maximum children captured under one element.
const MAX_CHILDREN: usize = 20_000;

/// Maximum elements closed per wanted element (reset when one is
/// emitted).
const MAX_ELEMENTS: usize = 200_000;

/// Maximum attributes on one opening tag. Real exports carry a handful;
/// without a cap two input bytes (` a`) become two heap strings each.
const MAX_ATTRIBUTES: usize = 1_024;

/// One XML element: lowercased name, decoded attributes, the text that
/// accumulated directly inside it (entities decoded, CDATA raw), and the
/// captured child elements in document order.
#[derive(Debug, Clone, Default)]
pub struct Element {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub text: String,
    pub children: Vec<Element>,
}

impl Element {
    /// An attribute value (names were lowercased at parse time).
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    /// The first child element with this name.
    pub fn child(&self, name: &str) -> Option<&Element> {
        self.children.iter().find(|child| child.name == name)
    }

    /// The trimmed text of the first child with this name.
    pub fn child_text(&self, name: &str) -> Option<String> {
        self.child(name).map(|child| child.text.trim().to_string())
    }

    /// Every child element with this name, in document order.
    pub fn children_named(&self, name: &str) -> Vec<&Element> {
        self.children
            .iter()
            .filter(|child| child.name == name)
            .collect()
    }

    /// Every descendant with this name, in document order (depth-first
    /// preorder, matching how the export reads).
    pub fn descendants_named(&self, name: &str) -> Vec<&Element> {
        fn walk<'a>(element: &'a Element, name: &str, out: &mut Vec<&'a Element>) {
            for child in &element.children {
                if child.name == name {
                    out.push(child);
                }
                walk(child, name, out);
            }
        }
        let mut out = Vec::new();
        walk(self, name, &mut out);
        out
    }
}

/// One lexical XML event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum XmlEvent {
    /// An opening tag; `self_closing` when written `<name/>`.
    Start {
        name: String,
        attrs: Vec<(String, String)>,
        self_closing: bool,
    },
    /// A closing tag. A mismatched name is reported by the tree builder,
    /// not here: the conversion tolerates sloppy exports.
    End { name: String },
    /// Character data with entities decoded (or raw inside CDATA).
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlError {
    pub message: String,
}

impl XmlError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl std::fmt::Display for XmlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// Attributes parsed off one opening tag (lowercased names, decoded
/// values).
pub type Attributes = Vec<(String, String)>;

/// Pull parser over an in-memory document.
pub struct XmlParser<'a> {
    input: &'a str,
    pos: usize,
    events: usize,
}

impl<'a> XmlParser<'a> {
    pub fn new(input: &'a str) -> Self {
        Self {
            input,
            pos: 0,
            events: 0,
        }
    }

    /// The next event, or `None` at end of document.
    pub fn next_event(&mut self) -> Result<Option<XmlEvent>, XmlError> {
        loop {
            if self.pos >= self.input.len() {
                return Ok(None);
            }
            self.events += 1;
            if self.events > MAX_EVENTS {
                return Err(XmlError::new("xml event budget exceeded"));
            }

            let byte = self.input.as_bytes()[self.pos];
            if byte != b'<' {
                return Ok(Some(XmlEvent::Text(self.read_text()?)));
            }

            // Markup dispatch.
            if self.input[self.pos..].starts_with("<!--") {
                self.skip_through("-->", "unterminated comment")?;
                continue;
            }
            if self.input[self.pos..].starts_with("<![CDATA[") {
                let body = self.take_through("]]>", "unterminated CDATA section")?;
                let raw = body.strip_prefix("<![CDATA[").unwrap_or(body);
                return Ok(Some(XmlEvent::Text(raw.to_string())));
            }
            if self.input[self.pos..].starts_with("<?") {
                self.skip_through("?>", "unterminated processing instruction")?;
                continue;
            }
            if self.input[self.pos..].starts_with("<!") {
                self.skip_doctype()?;
                continue;
            }
            if self.input[self.pos..].starts_with("</") {
                return Ok(Some(XmlEvent::End {
                    name: self.read_close_tag()?,
                }));
            }
            let (name, attrs, self_closing) = self.read_open_tag()?;
            if name.is_empty() {
                return Err(XmlError::new("element without a name"));
            }
            return Ok(Some(XmlEvent::Start {
                name,
                attrs,
                self_closing,
            }));
        }
    }

    fn skip_through(&mut self, needle: &str, error: &str) -> Result<(), XmlError> {
        self.take_through(needle, error)?;
        Ok(())
    }

    /// Consume up to (and past) `needle`, returning the consumed body.
    fn take_through<'b>(&'b mut self, needle: &str, error: &str) -> Result<&'a str, XmlError> {
        let rest = &self.input[self.pos..];
        match rest.find(needle) {
            Some(idx) => {
                let body = &rest[..idx];
                self.pos += idx + needle.len();
                Ok(body)
            }
            None => Err(XmlError::new(error)),
        }
    }

    /// `<!DOCTYPE ...>` and friends; tolerates one internal-subset bracket
    /// level, which is more than any export ever uses.
    fn skip_doctype(&mut self) -> Result<(), XmlError> {
        let body = self.take_through(">", "unterminated declaration")?;
        if body.contains('[') {
            // An internal subset closes with `]>` (not the CDATA `]]>`).
            self.skip_through("]>", "unterminated declaration internal subset")?;
        }
        Ok(())
    }

    /// Character data up to the next `<`, with entities decoded. An
    /// isolated `&` that starts nothing recognizable stays literal.
    fn read_text(&mut self) -> Result<String, XmlError> {
        let rest = &self.input[self.pos..];
        let end = rest.find('<').unwrap_or(rest.len());
        let raw = &rest[..end];
        self.pos += end;
        Ok(decode_entities(raw))
    }

    /// `name` of a closing tag; the `>` is consumed.
    fn read_close_tag(&mut self) -> Result<String, XmlError> {
        self.pos += 2; // "</"
        let rest = &self.input[self.pos..];
        let Some(gt) = rest.find('>') else {
            return Err(XmlError::new("unterminated closing tag"));
        };
        let name = rest[..gt].trim().to_ascii_lowercase();
        self.pos += gt + 1;
        Ok(name)
    }

    /// `(name, attrs, self_closing)` of an opening tag; attribute values
    /// are entity-decoded and names lowercased.
    fn read_open_tag(&mut self) -> Result<(String, Attributes, bool), XmlError> {
        self.pos += 1; // "<"
        let rest = &self.input[self.pos..];
        let bytes = rest.as_bytes();

        let mut name_end = 0usize;
        while name_end < bytes.len()
            && !bytes[name_end].is_ascii_whitespace()
            && bytes[name_end] != b'>'
            && bytes[name_end] != b'/'
        {
            name_end += 1;
        }
        let name = rest[..name_end].to_ascii_lowercase();
        self.pos += name_end;

        let mut attrs: Attributes = Vec::new();
        loop {
            let rest = &self.input[self.pos..];
            let bytes = rest.as_bytes();
            let mut at = 0usize;
            while at < bytes.len() && bytes[at].is_ascii_whitespace() {
                at += 1;
            }
            self.pos += at;
            if self.pos >= self.input.len() {
                return Err(XmlError::new("unterminated opening tag"));
            }
            let byte = self.input.as_bytes()[self.pos];
            if byte == b'>' {
                self.pos += 1;
                return Ok((name, attrs, false));
            }
            if byte == b'/' {
                self.pos += 1;
                if self.pos < self.input.len() && self.input.as_bytes()[self.pos] == b'>' {
                    self.pos += 1;
                    return Ok((name, attrs, true));
                }
                return Err(XmlError::new("stray '/' in opening tag"));
            }

            // Attribute name.
            let rest = &self.input[self.pos..];
            let bytes = rest.as_bytes();
            let mut at = 0usize;
            while at < bytes.len()
                && !bytes[at].is_ascii_whitespace()
                && bytes[at] != b'='
                && bytes[at] != b'>'
                && bytes[at] != b'/'
            {
                at += 1;
            }
            if at == 0 {
                return Err(XmlError::new("malformed attribute"));
            }
            let attr_name = rest[..at].to_ascii_lowercase();
            self.pos += at;
            let mut value = String::new();
            let rest = &self.input[self.pos..];
            if rest.starts_with('=') {
                self.pos += 1;
                let rest = &self.input[self.pos..];
                let bytes = rest.as_bytes();
                if bytes.first() == Some(&b'"') || bytes.first() == Some(&b'\'') {
                    let quote = bytes[0];
                    let body = &rest[1..];
                    match body.find(quote as char) {
                        Some(end) => {
                            value = decode_entities(&body[..end]);
                            self.pos += 1 + end + 1;
                        }
                        None => return Err(XmlError::new("unterminated attribute value")),
                    }
                } else {
                    // Unquoted value.
                    let bytes = &self.input.as_bytes()[self.pos..];
                    let mut at = 0usize;
                    while at < bytes.len() && !bytes[at].is_ascii_whitespace() && bytes[at] != b'>'
                    {
                        at += 1;
                    }
                    value = decode_entities(&self.input[self.pos..self.pos + at]);
                    self.pos += at;
                }
            }
            // Attributes without values (bare names) are accepted.
            if attrs.len() >= MAX_ATTRIBUTES {
                return Err(XmlError::new("xml attribute budget exceeded"));
            }
            attrs.push((attr_name, value));
        }
    }
}

/// Parse a document into the captured subtree of every element whose
/// (lowercased) name is in `wanted`. Elements marked wanted are emitted on
/// their closing tag in document order. Test-only: the importer streams
/// through `for_each_wanted` instead of collecting.
#[cfg(test)]
pub fn parse_wanted(input: &str, wanted: &[&str]) -> Result<Vec<Element>, XmlError> {
    let mut emitted = Vec::new();
    for_each_wanted(input, wanted, |element| {
        emitted.push(element);
        true
    })?;
    Ok(emitted)
}

/// Stream every wanted element to `on_element` as its closing tag is
/// read, so a caller converts one note at a time instead of holding the
/// whole file's notes (with their base64 resources) at once. Returning
/// `false` stops parsing early with `Ok`.
///
/// The element and event budgets bound ONE wanted element: both reset
/// when one is emitted. A file-wide count rejected a real export of tens
/// of thousands of ordinary notes outright, while a hostile single note
/// is still cut off. Elements outside every wanted element are counted
/// but not retained, so the reset cannot let memory grow with the file.
pub fn for_each_wanted(
    input: &str,
    wanted: &[&str],
    mut on_element: impl FnMut(Element) -> bool,
) -> Result<(), XmlError> {
    let mut parser = XmlParser::new(input);
    let mut stack: Vec<Element> = Vec::new();
    let mut captured = 0usize;

    while let Some(event) = parser.next_event()? {
        let finished = match event {
            XmlEvent::Start {
                name,
                attrs,
                self_closing,
            } => {
                if stack.len() >= MAX_DEPTH {
                    return Err(XmlError::new("xml nesting depth budget exceeded"));
                }
                stack.push(Element {
                    name,
                    attrs,
                    text: String::new(),
                    children: Vec::new(),
                });
                if self_closing {
                    finish_element(&mut stack, &mut captured, wanted)?
                } else {
                    None
                }
            }
            XmlEvent::End { .. } => finish_element(&mut stack, &mut captured, wanted)?,
            XmlEvent::Text(text) => {
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(&text);
                }
                None
            }
        };
        if let Some(element) = finished {
            // Reset only once no wanted ancestor is still open: a `note`
            // nested in a note must not refresh the outer one's budget,
            // or the outer subtree could grow without bound.
            if !stack
                .iter()
                .any(|open| wanted.contains(&open.name.as_str()))
            {
                captured = 0;
                parser.events = 0;
            }
            if !on_element(element) {
                return Ok(());
            }
        }
    }
    if !stack.is_empty() {
        return Err(XmlError::new("xml document ended inside an element"));
    }
    Ok(())
}

/// Close the top element: return it when wanted, else attach it to its
/// parent's children when some open ancestor is wanted (only those
/// subtrees are ever emitted), else drop it.
fn finish_element(
    stack: &mut Vec<Element>,
    captured: &mut usize,
    wanted: &[&str],
) -> Result<Option<Element>, XmlError> {
    let Some(closed) = stack.pop() else {
        // A stray closing tag with nothing open: tolerated, like the
        // reference's streaming parser.
        return Ok(None);
    };
    *captured += 1;
    if *captured > MAX_ELEMENTS {
        return Err(XmlError::new("xml element budget exceeded"));
    }
    if wanted.contains(&closed.name.as_str()) {
        return Ok(Some(closed));
    }
    if !stack
        .iter()
        .any(|open| wanted.contains(&open.name.as_str()))
    {
        // Outside every wanted element: unreachable from any emitted
        // subtree, so keeping it would only cost memory.
        return Ok(None);
    }
    if let Some(parent) = stack.last_mut() {
        if parent.children.len() >= MAX_CHILDREN {
            return Err(XmlError::new("xml child budget exceeded"));
        }
        parent.children.push(closed);
    }
    Ok(None)
}

/// Decode the five named entities plus decimal/hex character references.
/// Anything that does not parse as an entity is left verbatim.
pub fn decode_entities(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    while i < raw.len() {
        if bytes[i] != b'&' {
            let ch = raw[i..].chars().next().unwrap_or('\u{fffd}');
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        let rest = &raw[i + 1..];
        // Only look as far as the longest accepted reference body (10
        // bytes) plus its `;`: scanning the whole rest for every `&` made
        // a run of bare ampersands quadratic. `;` is ASCII, so the byte
        // index is a char boundary.
        let window = &rest.as_bytes()[..rest.len().min(11)];
        let semi = window.iter().position(|&b| b == b';');
        let resolved = semi.and_then(|semi| {
            let body = &rest[..semi];
            if body.is_empty() || body.len() > 10 {
                return None;
            }
            match body {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ => {
                    let digits = body.strip_prefix('#').unwrap_or(body);
                    let code = if let Some(hex) = digits
                        .strip_prefix('x')
                        .or_else(|| digits.strip_prefix('X'))
                    {
                        u32::from_str_radix(hex, 16).ok()
                    } else if digits.chars().all(|c| c.is_ascii_digit()) {
                        digits.parse::<u32>().ok()
                    } else {
                        None
                    }?;
                    char::from_u32(code)
                }
            }
            .map(|ch| (semi + 1, ch))
        });
        match resolved {
            Some((consumed, ch)) => {
                out.push(ch);
                i += 1 + consumed;
            }
            None => {
                out.push('&');
                i += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notes(input: &str) -> Vec<Element> {
        parse_wanted(input, &["note"]).expect("parse")
    }

    #[test]
    fn captures_wanted_subtrees_with_attrs_and_text() {
        let doc = r#"<?xml version="1.0"?>
            <!DOCTYPE en-export SYSTEM "x.dtd">
            <en-export application="App">
              <note><title> Hi &amp; bye </title><created>20240101T000000Z</created></note>
            </en-export>"#;
        let got = notes(doc);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].child_text("title").as_deref(), Some("Hi & bye"));
        assert_eq!(
            got[0].child_text("created").as_deref(),
            Some("20240101T000000Z")
        );
    }

    #[test]
    fn cdata_is_raw_and_repeated_children_are_kept() {
        let doc = concat!(
            "<en-export><note><content><![CDATA[<a href=\"x?a&amp;b\">t</a>]]>",
            "</content><tag>one</tag><tag>two</tag></note></en-export>"
        );
        let got = notes(doc);
        let content = got[0].child("content").unwrap();
        assert_eq!(content.text, "<a href=\"x?a&amp;b\">t</a>");
        let tags: Vec<String> = got[0]
            .children_named("tag")
            .into_iter()
            .map(|t| t.text.clone())
            .collect();
        assert_eq!(tags, vec!["one".to_string(), "two".to_string()]);
    }

    #[test]
    fn names_are_lowercased_and_self_closing_elements_finish() {
        let doc = concat!(
            "<en-export><note><task><taskStatus>open</taskStatus>",
            "<reminder><reminderdate>20261002T215959Z</reminderdate></reminder>",
            "<br/></task></note></en-export>"
        );
        let got = notes(doc);
        let task = got[0].child("task").unwrap();
        assert_eq!(task.child_text("taskstatus").as_deref(), Some("open"));
        assert_eq!(
            task.child("reminder")
                .and_then(|r| r.child_text("reminderdate"))
                .as_deref(),
            Some("20261002T215959Z")
        );
    }

    #[test]
    fn attribute_values_are_entity_decoded() {
        let doc = "<en-export><note><content><![CDATA[x]]></content></note></en-export>";
        let _ = notes(doc);
        let mut parser = XmlParser::new("<a href=\"http://x.test/?a=1&amp;b=2\" data-empty>");
        match parser.next_event().expect("event") {
            Some(XmlEvent::Start { attrs, .. }) => {
                assert_eq!(attrs[0].1, "http://x.test/?a=1&b=2");
                assert_eq!(attrs[1].1, "");
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn descendants_walk_in_document_order() {
        let doc = concat!(
            "<note><task><sortWeight>A</sortWeight></task><div><task>",
            "<sortWeight>B</sortWeight></task></div>",
            "<task><sortWeight>C</sortWeight></task></note>"
        );
        let got = notes(doc);
        let weights: Vec<String> = got[0]
            .descendants_named("task")
            .into_iter()
            .map(|t| t.child_text("sortweight").unwrap())
            .collect();
        assert_eq!(weights, vec!["A", "B", "C"]);
    }

    #[test]
    fn budgets_turn_hostile_files_into_errors() {
        let deep = format!("{}x{}", "<a>".repeat(200), "</a>".repeat(200));
        assert!(parse_wanted(&deep, &["note"]).is_err());

        let unclosed = "<note><div>".repeat(10);
        assert!(parse_wanted(&unclosed, &["note"]).is_err());
    }

    #[test]
    fn an_isolated_ampersand_stays_literal() {
        assert_eq!(decode_entities("a & b &nope; &"), "a & b &nope; &");
    }
}

#[cfg(test)]
#[path = "xml_hostile_tests.rs"]
mod hostile_tests;
