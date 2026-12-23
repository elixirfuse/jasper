//! Pure-Rust Obsidian-dialect Live Preview parser emitting exact UTF-16 offsets.
//!
//! Designed for CodeMirror 6: every span (`from`, `to`) is a UTF-16 code-unit
//! offset so emoji and CJK characters align identically with JavaScript strings.

mod blocks;
mod finder;
mod inlines;

#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};

/// Hard safety limits so untrusted vault files cannot cause excessive work.
pub(crate) const MAX_DOC_BYTES: usize = 10 * 1024 * 1024;
pub(crate) const MAX_DOC_LINES: usize = 250_000;
pub(crate) const MAX_INLINE_STEPS: usize = 2_000_000;

/// Half-open UTF-16 code-unit span `[from, to)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span16 {
    pub from: usize,
    pub to: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TableAlign {
    None,
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableCell {
    pub from: usize,
    pub to: usize,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuoteLine {
    pub line_from: usize,
    pub line_to: usize,
    pub marker_from: usize,
    pub marker_to: usize,
    pub depth: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ListMarkerKind {
    Bullet,
    Ordered,
    Task {
        check_char: char,
        check_from: usize,
        check_to: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LpBlock {
    Heading {
        from: usize,
        to: usize,
        marker_from: usize,
        marker_to: usize,
        level: u8,
    },
    HorizontalRule {
        from: usize,
        to: usize,
    },
    CodeBlock {
        from: usize,
        to: usize,
        open_line_end: usize,
        close_line_start: usize,
        lang: String,
        code_from: usize,
        code_to: usize,
        is_mermaid: bool,
    },
    Blockquote {
        from: usize,
        to: usize,
        lines: Vec<QuoteLine>,
    },
    Callout {
        from: usize,
        to: usize,
        callout_type: String,
        fold: Option<char>,
        title: String,
        title_from: usize,
        title_to: usize,
        body_from: usize,
        body_to: usize,
    },
    Table {
        from: usize,
        to: usize,
        alignments: Vec<TableAlign>,
        headers: Vec<TableCell>,
        rows: Vec<Vec<TableCell>>,
    },
    MathBlock {
        from: usize,
        to: usize,
        tex_from: usize,
        tex_to: usize,
    },
    ListItem {
        line_from: usize,
        line_to: usize,
        marker_from: usize,
        marker_to: usize,
        indent: u8,
        marker: ListMarkerKind,
    },
    FootnoteDef {
        from: usize,
        to: usize,
        label: String,
        label_from: usize,
        label_to: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LpInline {
    Strong {
        from: usize,
        to: usize,
        open_len: usize,
        close_len: usize,
    },
    Emphasis {
        from: usize,
        to: usize,
        open_len: usize,
        close_len: usize,
    },
    StrongEmphasis {
        from: usize,
        to: usize,
        open_len: usize,
        close_len: usize,
    },
    Strikethrough {
        from: usize,
        to: usize,
        open_len: usize,
        close_len: usize,
    },
    Highlight {
        from: usize,
        to: usize,
        open_len: usize,
        close_len: usize,
        color: Option<String>,
        color_end: usize,
    },
    InlineCode {
        from: usize,
        to: usize,
        open_len: usize,
        close_len: usize,
    },
    Comment {
        from: usize,
        to: usize,
    },
    Escape {
        from: usize,
        to: usize,
    },
    Wikilink {
        from: usize,
        to: usize,
        target: String,
        display: String,
        display_from: usize,
        display_to: usize,
        is_embed: bool,
        heading_only: bool,
        width: Option<u32>,
        height: Option<u32>,
        invert: bool,
    },
    MdLink {
        from: usize,
        to: usize,
        label_from: usize,
        label_to: usize,
        url: String,
        is_external: bool,
        is_image: bool,
        alt: String,
        width: Option<u32>,
        height: Option<u32>,
    },
    BareUrl {
        from: usize,
        to: usize,
        url: String,
    },
    Tag {
        from: usize,
        to: usize,
        name: String,
    },
    InlineMath {
        from: usize,
        to: usize,
        tex_from: usize,
        tex_to: usize,
    },
    FootnoteRef {
        from: usize,
        to: usize,
        label: String,
    },
}

/// Complete Live Preview parse output for a Markdown document.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LivePreviewDoc {
    pub frontmatter: Option<Span16>,
    pub blocks: Vec<LpBlock>,
    pub inlines: Vec<LpInline>,
}

/// Maps UTF-8 byte offsets in `src` to UTF-16 code-unit offsets in O(1).
pub(crate) struct Utf16Mapper {
    ascii_only: bool,
    byte_to_u16: Vec<usize>,
}

impl Utf16Mapper {
    pub(crate) fn new(src: &str) -> Self {
        if src.is_ascii() {
            return Self {
                ascii_only: true,
                byte_to_u16: Vec::new(),
            };
        }
        let mut map = vec![0usize; src.len() + 1];
        let mut u16_pos = 0usize;
        for (byte_idx, ch) in src.char_indices() {
            map[byte_idx] = u16_pos;
            let next_byte = byte_idx + ch.len_utf8();
            let next_u16 = u16_pos + ch.len_utf16();
            for slot in &mut map[(byte_idx + 1)..next_byte] {
                *slot = u16_pos;
            }
            u16_pos = next_u16;
        }
        map[src.len()] = u16_pos;
        Self {
            ascii_only: false,
            byte_to_u16: map,
        }
    }

    #[inline]
    pub(crate) fn map(&self, byte_idx: usize) -> usize {
        if self.ascii_only {
            byte_idx
        } else {
            self.byte_to_u16[byte_idx.min(self.byte_to_u16.len().saturating_sub(1))]
        }
    }
}

/// Parse `src` into block and inline Live Preview metadata with UTF-16 offsets.
pub fn parse_document(src: &str) -> LivePreviewDoc {
    if src.is_empty() || src.len() > MAX_DOC_BYTES {
        return LivePreviewDoc::default();
    }
    let mapper = Utf16Mapper::new(src);
    let block_out = blocks::parse_blocks(src, &mapper);
    let inlines = inlines::parse_inlines(src, &mapper, &block_out.excluded_bytes);
    LivePreviewDoc {
        frontmatter: block_out.frontmatter,
        blocks: block_out.blocks,
        inlines,
    }
}
