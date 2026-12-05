//! Typed Markdown-to-GPU intermediate representation (`DocumentIr`).
//!
//! Parses buffer lines directly into GPU layout blocks and inline spans with zero
//! HTML string serialization, avoiding HTML parsing, DOM allocation, and XSS sinks.

mod blocks;
mod inlines;

#[cfg(test)]
mod tests;

use std::ops::Range;

use crate::security::LinkDisposition;

pub use blocks::parse_document;
pub use inlines::parse_inlines;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DocumentIr {
    pub frontmatter_lines: usize,
    pub blocks: Vec<DocumentBlock>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentBlock {
    pub line_range: Range<usize>,
    pub kind: BlockKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockKind {
    Heading {
        level: u8,
        spans: Vec<InlineSpan>,
    },
    Paragraph {
        spans: Vec<InlineSpan>,
    },
    Callout {
        callout_type: String,
        title: String,
        lines: Vec<Vec<InlineSpan>>,
    },
    Blockquote {
        spans: Vec<InlineSpan>,
    },
    CodeFence {
        language: String,
        code: String,
    },
    TaskItem {
        checked: bool,
        indent: u8,
        spans: Vec<InlineSpan>,
    },
    ListItem {
        ordered: bool,
        number: Option<u32>,
        indent: u8,
        spans: Vec<InlineSpan>,
    },
    HorizontalRule,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InlineSpan {
    Text(String),
    Code(String),
    Strong(String),
    Emphasis(String),
    Strikethrough(String),
    Highlight {
        color: Option<String>,
        text: String,
    },
    Embed {
        target: String,
        alias: Option<String>,
    },
    Wikilink {
        target: String,
        alias: Option<String>,
    },
    Image {
        alt: String,
        url: String,
        disposition: LinkDisposition,
    },
    Link {
        label: String,
        url: String,
        disposition: LinkDisposition,
    },
    Tag(String),
}
