//! Reading a WebDAV `multistatus` document without an XML library. The
//! document comes from a server the user does not control, so there is no
//! recursion, the nesting is bounded and the scan is a single pass. A
//! document type is skipped rather than followed, so no entity a DTD defines
//! is ever expanded.

/// One `<response>`: a resource and the properties that were asked of it.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    pub href: String,
    pub etag: Option<String>,
    pub size: Option<u64>,
    /// The resource is a folder.
    pub collection: bool,
}

const MAX_DEPTH: usize = 24;
const MAX_NAME: usize = 64;
/// Far more elements than any listing needs. A body within the byte cap can
/// still be nothing but markup.
const MAX_ELEMENTS: usize = 400_000;

pub(crate) fn parse(body: &[u8]) -> Result<Vec<Entry>, String> {
    let mut parser = Parser {
        body,
        at: 0,
        open: Vec::new(),
        entries: Vec::new(),
        entry: None,
        text: String::new(),
        elements: 0,
    };
    parser.run()?;
    if !parser.open.is_empty() || parser.entry.is_some() {
        return Err("the listing ended early".into());
    }
    Ok(parser.entries)
}

struct Parser<'a> {
    body: &'a [u8],
    at: usize,
    /// The elements open at this point, by local name.
    open: Vec<String>,
    entries: Vec<Entry>,
    /// The response being filled in.
    entry: Option<Entry>,
    /// Text collected for the element that is open now.
    text: String,
    elements: usize,
}

impl Parser<'_> {
    fn run(&mut self) -> Result<(), String> {
        while self.at < self.body.len() {
            if self.body[self.at] == b'<' {
                self.markup()?;
            } else {
                self.text_run();
            }
        }
        Ok(())
    }

    fn text_run(&mut self) {
        let rest = &self.body[self.at..];
        let end = rest.iter().position(|b| *b == b'<').unwrap_or(rest.len());
        let text = unescape(&rest[..end]);
        self.text.push_str(&text);
        self.at += end;
    }

    /// Everything from one `<` to the end of whatever it starts.
    fn markup(&mut self) -> Result<(), String> {
        let rest = &self.body[self.at..];
        let upto = |marker: &[u8]| {
            rest.windows(marker.len())
                .position(|w| w == marker)
                .map(|found| found + marker.len())
        };
        // A comment that never ends is the end of the document.
        if rest.starts_with(b"<!--") {
            self.at += upto(b"-->").unwrap_or(rest.len());
            return Ok(());
        }
        if rest.starts_with(b"<![CDATA[") {
            let end = upto(b"]]>").ok_or("a text section is not closed")?;
            let text = String::from_utf8_lossy(&rest[9..end - 3]).into_owned();
            self.text.push_str(&text);
            self.at += end;
            return Ok(());
        }
        // A document type or a processing instruction: not structure.
        if rest.starts_with(b"<!") || rest.starts_with(b"<?") {
            self.at += upto(b">").ok_or("the listing ended early")?;
            return Ok(());
        }
        if let Some(after) = rest.strip_prefix(b"</") {
            let end = after
                .iter()
                .position(|b| *b == b'>')
                .ok_or("the listing ended early")?;
            let name = local(&after[..end])?;
            self.close(&name)?;
            self.at += 2 + end + 1;
            return Ok(());
        }
        let (name, self_closing, end) = tag(rest)?;
        self.element(&name, self_closing)?;
        self.at += end;
        Ok(())
    }

    fn element(&mut self, name: &str, self_closing: bool) -> Result<(), String> {
        self.elements += 1;
        if self.elements > MAX_ELEMENTS || self.open.len() >= MAX_DEPTH {
            return Err("the listing is nested or long beyond anything a folder holds".into());
        }
        self.text.clear();
        if name == "response" {
            if self.entry.is_some() {
                return Err("a response inside a response".into());
            }
            self.entry = Some(Entry::default());
        }
        if let Some(entry) = self.entry.as_mut() {
            if name == "collection"
                && self
                    .open
                    .last()
                    .is_some_and(|parent| parent == "resourcetype")
            {
                entry.collection = true;
            }
        }
        if !self_closing {
            self.open.push(name.to_owned());
        }
        Ok(())
    }

    fn close(&mut self, name: &str) -> Result<(), String> {
        let open = self
            .open
            .pop()
            .ok_or("an element closes that never opened")?;
        if open != name {
            return Err("the listing is not well formed".into());
        }
        let text = std::mem::take(&mut self.text);
        if let Some(entry) = self.entry.as_mut() {
            match name {
                "href" => entry.href = text.trim().to_owned(),
                "getetag" => entry.etag = Some(text.trim().to_owned()),
                "getcontentlength" => entry.size = text.trim().parse().ok(),
                _ => {}
            }
        }
        if name == "response" {
            let entry = self
                .entry
                .take()
                .ok_or("a response closes that never opened")?;
            self.entries.push(entry);
        }
        Ok(())
    }
}

/// An opening tag: its name, whether it closes itself, and where it ends.
fn tag(markup: &[u8]) -> Result<(String, bool, usize), String> {
    let mut at = 1;
    while at < markup.len()
        && !markup[at].is_ascii_whitespace()
        && !matches!(markup[at], b'/' | b'>')
    {
        at += 1;
    }
    let name = local(&markup[1..at])?;
    // Attributes run to the `>`; a quoted value may hold one.
    let mut quote = 0u8;
    while at < markup.len() {
        let byte = markup[at];
        if quote != 0 {
            if byte == quote {
                quote = 0;
            }
        } else if matches!(byte, b'"' | b'\'') {
            quote = byte;
        } else if byte == b'>' {
            break;
        }
        at += 1;
    }
    if at == markup.len() {
        return Err("the listing ended early".into());
    }
    Ok((name, markup[at - 1] == b'/', at + 1))
}

/// The name without its namespace prefix, as every server spells these
/// differently: `D:`, `d:`, `lp1:`, or nothing at all.
fn local(name: &[u8]) -> Result<String, String> {
    let start = name.iter().rposition(|b| *b == b':').map_or(0, |at| at + 1);
    let name = std::str::from_utf8(&name[start..]).map_err(|_| "an element name is not text")?;
    let valid = !name.is_empty()
        && name.len() <= MAX_NAME
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
    if valid {
        Ok(name.to_ascii_lowercase())
    } else {
        Err("an element name is missing or malformed".into())
    }
}

/// The five entities XML defines, plus numeric character references. Any
/// other reference is left as it was written.
fn unescape(bytes: &[u8]) -> String {
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let rest = &bytes[at..];
        let end = (bytes[at] == b'&')
            .then(|| rest.iter().take(12).position(|b| *b == b';'))
            .flatten();
        if let Some(end) = end {
            let name = &rest[1..end];
            let character = match name {
                b"amp" => Some('&'),
                b"lt" => Some('<'),
                b"gt" => Some('>'),
                b"quot" => Some('"'),
                b"apos" => Some('\''),
                _ => reference(name),
            };
            if let Some(character) = character {
                let mut buffer = [0u8; 4];
                out.extend_from_slice(character.encode_utf8(&mut buffer).as_bytes());
                at += end + 1;
                continue;
            }
        }
        out.push(bytes[at]);
        at += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `#48` or `#x30`: only a real character, never a surrogate or a code point
/// beyond what Unicode holds.
fn reference(name: &[u8]) -> Option<char> {
    let hex = name
        .strip_prefix(b"#x")
        .or_else(|| name.strip_prefix(b"#X"));
    let digits = hex.or_else(|| name.strip_prefix(b"#"))?;
    if digits.is_empty() || digits.len() > 8 {
        return None;
    }
    let digits = std::str::from_utf8(digits).ok()?;
    let value = match hex {
        Some(_) => u32::from_str_radix(digits, 16).ok()?,
        None => digits.parse().ok()?,
    };
    char::from_u32(value)
}

#[cfg(test)]
#[path = "webdav_xml_tests.rs"]
mod tests;
