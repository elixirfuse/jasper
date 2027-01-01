//! Inline Markdown links and images (`[text](dest)`, `![alt](dest)`) by byte range.

use pulldown_cmark::{Event, LinkType, Parser, Tag, TagEnd};
use std::ops::Range;

/// An inline link or image, with the parts a rewrite may touch.
#[derive(Debug, Clone)]
pub struct MdLink {
    pub range: Range<usize>,
    /// What stands between the brackets.
    pub text: Range<usize>,
    /// The destination as written, `<` and `>` included.
    pub dest: Range<usize>,
    /// The destination with backslash escapes and entities resolved.
    pub url: String,
    pub is_image: bool,
}

struct Open {
    range: Range<usize>,
    url: String,
    is_image: bool,
    inline: bool,
    text_end: usize,
}

/// Every inline link and image in `body`, code excluded. Reference-style links
/// and autolinks are left out: their destination is not at the link.
pub fn inline_links(body: &str) -> Vec<MdLink> {
    let mut out = Vec::new();
    let mut open: Vec<Open> = Vec::new();
    let parser = Parser::new_ext(body, crate::html_render::markdown_options());
    for (event, range) in parser.into_offset_iter() {
        match event {
            Event::Start(
                ref tag @ (Tag::Link {
                    link_type,
                    ref dest_url,
                    ..
                }
                | Tag::Image {
                    link_type,
                    ref dest_url,
                    ..
                }),
            ) => {
                let is_image = matches!(tag, Tag::Image { .. });
                open.push(Open {
                    text_end: range.start + if is_image { 2 } else { 1 },
                    range,
                    url: dest_url.to_string(),
                    is_image,
                    inline: link_type == LinkType::Inline,
                });
                continue;
            }
            Event::End(TagEnd::Link | TagEnd::Image) => {
                if let Some(link) = open.pop() {
                    out.extend(locate(body, link));
                }
            }
            _ => {}
        }
        if let Some(outer) = open.last_mut() {
            outer.text_end = outer.text_end.max(range.end);
        }
    }
    out
}

/// Find the raw destination. `None` when the source does not read as expected,
/// so a link this cannot place exactly stays as it was written.
fn locate(body: &str, link: Open) -> Option<MdLink> {
    if !link.inline {
        return None;
    }
    let end = link.range.end;
    let bytes = body.as_bytes().get(..end)?;
    let skip_space = |mut i: usize| {
        while bytes.get(i).is_some_and(u8::is_ascii_whitespace) {
            i += 1;
        }
        i
    };
    let close = skip_space(link.text_end);
    if !bytes.get(close..)?.starts_with(b"](") {
        return None;
    }
    let start = skip_space(close + 2);
    let angled = bytes.get(start) == Some(&b'<');
    let mut i = start + usize::from(angled);
    let mut depth = 0usize;
    while let Some(&b) = bytes.get(i) {
        match b {
            b'\\' if bytes.get(i + 1).is_some_and(u8::is_ascii_punctuation) => i += 1,
            b'>' if angled => break,
            _ if angled => {}
            b'(' => depth += 1,
            b')' if depth == 0 => break,
            b')' => depth -= 1,
            _ if b <= b' ' => break,
            _ => {}
        }
        i += 1;
    }
    let raw = body.get(start + usize::from(angled)..i)?;
    if raw != link.url && !raw.contains(['\\', '&']) {
        return None;
    }
    Some(MdLink {
        text: link.range.start + if link.is_image { 2 } else { 1 }..close,
        dest: start..i + usize::from(angled),
        range: link.range,
        url: link.url,
        is_image: link.is_image,
    })
}
