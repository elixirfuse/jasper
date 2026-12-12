//! A bounded, hand-rolled XML pull parser for Tomboy `.note` files.
//!
//! No XML crate is available, and the `.note` shape is small (one root
//! element, text with inline formatting children), so a pull parser covers
//! exactly what the conversion reads: element names, entity-decoded text,
//! and enough attribute/PI/comment/CDATA handling to skip everything it
//! does not need. Every loop advances through the input, and depth plus
//! event budgets turn a hostile file into an error rather than a hang or
//! a stack overflow.

/// Hard cap on parse events, so an input that decomposes into a huge
/// number of tokens fails cleanly instead of grinding. Each event consumes
/// input, so this only matters for absurd files.
const MAX_EVENTS: usize = 1_000_000;

/// One lexical XML event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum XmlEvent {
    /// An opening tag; `self_closing` when written `<name/>`.
    Start { name: String, self_closing: bool },
    /// A closing tag. A mismatched name is reported, not an error: the
    /// conversion tolerates sloppy exports.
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
                // take_through keeps the markup opener in the body; strip it.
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
            let (name, self_closing) = self.read_open_tag()?;
            if name.is_empty() {
                return Err(XmlError::new("element without a name"));
            }
            return Ok(Some(XmlEvent::Start { name, self_closing }));
        }
    }

    /// Consume characters up to (and past) the next literal `needle`.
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
    /// level, which is more than any Tomboy file ever uses.
    fn skip_doctype(&mut self) -> Result<(), XmlError> {
        let body = self.take_through(">", "unterminated declaration")?;
        if body.contains('[') {
            self.skip_through("]]>", "unterminated declaration internal subset")?;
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
        let name = rest[..gt].trim().to_string();
        self.pos += gt + 1;
        Ok(name)
    }

    /// `(name, self_closing)` of an opening tag; attributes are parsed
    /// only to find the tag's end.
    fn read_open_tag(&mut self) -> Result<(String, bool), XmlError> {
        self.pos += 1; // "<"
        let rest = &self.input[self.pos..];
        let bytes = rest.as_bytes();

        // Element name: everything up to whitespace or a tag terminator.
        let mut name_end = 0usize;
        while name_end < bytes.len()
            && !bytes[name_end].is_ascii_whitespace()
            && bytes[name_end] != b'>'
            && bytes[name_end] != b'/'
        {
            name_end += 1;
        }
        let name = rest[..name_end].to_string();
        self.pos += name_end;

        // Attributes, until the tag closes.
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
                return Ok((name, false));
            }
            if byte == b'/' {
                // "/>" ends the tag; a lone "/" followed by something else
                // is malformed, which the attribute scan below surfaces.
                self.pos += 1;
                if self.pos < self.input.len() && self.input.as_bytes()[self.pos] == b'>' {
                    self.pos += 1;
                    return Ok((name, true));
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
            self.pos += at;
            let rest = &self.input[self.pos..];
            if rest.starts_with('=') {
                self.pos += 1;
                let rest = &self.input[self.pos..];
                let bytes = rest.as_bytes();
                if bytes.first() == Some(&b'"') || bytes.first() == Some(&b'\'') {
                    let quote = bytes[0];
                    let body = &rest[1..];
                    match body.find(quote as char) {
                        Some(end) => self.pos += 1 + end + 1,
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
                    self.pos += at;
                }
            }
            // Attributes without values (bare names) are accepted.
        }
    }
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
        // Look for the `;` only within the longest entity body accepted
        // below (10 bytes): searching the whole rest made a text of bare
        // `&`s quadratic.
        let semi = rest.as_bytes().iter().take(11).position(|b| *b == b';');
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

    fn events(input: &str) -> Vec<XmlEvent> {
        let mut parser = XmlParser::new(input);
        let mut out = Vec::new();
        while let Some(event) = parser.next_event().expect("parse") {
            out.push(event);
        }
        out
    }

    #[test]
    fn parses_a_basic_document() {
        assert_eq!(
            events("<note><title>Hi</title></note>"),
            vec![
                XmlEvent::Start {
                    name: "note".into(),
                    self_closing: false
                },
                XmlEvent::Start {
                    name: "title".into(),
                    self_closing: false
                },
                XmlEvent::Text("Hi".into()),
                XmlEvent::End {
                    name: "title".into()
                },
                XmlEvent::End {
                    name: "note".into()
                },
            ]
        );
    }

    #[test]
    fn skips_prolog_comments_and_decodes_entities() {
        let got =
            events("<?xml version=\"1.0\"?><!-- note --><a x=\"1\">a&gt;b &amp; &#65; &#x42;</a>");
        assert_eq!(
            got,
            vec![
                XmlEvent::Start {
                    name: "a".into(),
                    self_closing: false
                },
                XmlEvent::Text("a>b & A B".into()),
                XmlEvent::End { name: "a".into() },
            ]
        );
    }

    #[test]
    fn cdata_is_raw_text_and_self_closing_tags_report() {
        assert_eq!(
            events("<t><![CDATA[x < & y]]></t>"),
            vec![
                XmlEvent::Start {
                    name: "t".into(),
                    self_closing: false
                },
                XmlEvent::Text("x < & y".into()),
                XmlEvent::End { name: "t".into() },
            ]
        );
        assert_eq!(
            events("<br/>"),
            vec![XmlEvent::Start {
                name: "br".into(),
                self_closing: true
            }]
        );
    }

    #[test]
    fn many_unterminated_ampersands_decode_in_linear_time() {
        // Each `&` used to scan the whole remaining text for a `;`, so a
        // note of bare ampersands was quadratic (400k of them took
        // seconds; a 10 MB note, hours).
        let raw = "&".repeat(400_000) + ";";
        let started = std::time::Instant::now();
        let out = decode_entities(&raw);
        assert_eq!(out, raw);
        assert!(
            started.elapsed() < std::time::Duration::from_secs(1),
            "took {:?}",
            started.elapsed()
        );
        // A `;` past the entity-length window does not end an entity.
        assert_eq!(
            decode_entities("&amp_long_name_here;"),
            "&amp_long_name_here;"
        );
        assert_eq!(decode_entities("&#x1F600;&lt;"), "\u{1F600}<");
    }

    #[test]
    fn an_isolated_ampersand_stays_literal() {
        assert_eq!(decode_entities("a & b &nope; &"), "a & b &nope; &");
    }

    #[test]
    fn malformed_documents_error_instead_of_panicking() {
        for broken in [
            "<a",
            "<a href=\"x</a>",
            "</",
            "<a href='x>",
            "<!DOCTYPE",
            "<![CDATA[never ends",
            "<!-- never ends",
        ] {
            let mut parser = XmlParser::new(broken);
            loop {
                match parser.next_event() {
                    Ok(Some(_)) => continue,
                    Ok(None) => break,
                    Err(_) => break,
                }
            }
        }
    }

    #[test]
    fn deep_nesting_is_bounded_by_the_tree_builder_not_the_lexer() {
        // The lexer itself survives arbitrary depth; the consumer's depth
        // cap (core.rs) is what bounds recursion.
        let deep = format!("{}text{}", "<a>".repeat(200), "</a>".repeat(200));
        let mut parser = XmlParser::new(&deep);
        let mut count = 0usize;
        while let Some(event) = parser.next_event().expect("parse") {
            if matches!(event, XmlEvent::Start { .. }) {
                count += 1;
            }
        }
        assert_eq!(count, 200);
    }
}
