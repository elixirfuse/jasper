//! Markdown parser (shared by render, graph, search).
//!
//! All markdown parsing lives here so link/tag extraction is a single
//! implementation shared by: [`render`](crate::parse::render) (reading view),
//! the graph card (link index), and the search card (tag/section operators).

mod extract;
mod inline;
pub(crate) mod md_links;
mod render;
/// Wikilink and tag scanner.
pub mod scanner;
mod subpath;
mod tasks_tags;

pub use extract::extract;
/// Frontmatter key/value parser and frontmatter skipper (shared by search, metadata, render).
pub(crate) use extract::{
    extract_frontmatter, frontmatter_key_kinds, frontmatter_key_order, frontmatter_tags,
    skip_frontmatter, strip_bom,
};
pub use render::{render, render_for_publish, render_note, PublishHeading, RenderedPublishPage};
pub use subpath::slice_subpath;

/// Links and tags extracted from a markdown document.
#[derive(Debug, PartialEq)]
pub struct DocMeta {
    /// Wikilink targets: the raw text between [[ and ]].
    /// E.g. `[[Welcome]]` yields `"Welcome"`.
    pub wikilinks: Vec<String>,
    /// Tag text without the leading `#`.
    /// E.g. `#tag` yields `"tag"`.
    pub tags: Vec<String>,
}
