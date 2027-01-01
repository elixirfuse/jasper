//! Content-hash metadata cache (EH-0019).
//!
//! Per-file metadata (links, tags, frontmatter) keyed by content hash, plus
//! resolved/unresolved link maps and on-demand backlink derivation. This is
//! the keystone subsystem: it lets rename rewrite `[[wikilinks]]`, makes
//! backlinks real, and will later feed the graph and bases cards.
//!
//! All of this is pure, unit-testable, and free of the Tauri runtime. The
//! [`crate`] shell wires it into commands.

mod cache;
mod link_text;
mod parser;
mod resolver;
mod rewriter;
mod rich_parser;
mod tag_rename;
mod tag_rename_fm;

#[cfg(test)]
mod link_forms_tests;
#[cfg(test)]
mod rewrite_forms_tests;
#[cfg(test)]
mod tests;

// Re-export public types and functions
pub(crate) use cache::scan_files;
pub use cache::types::{
    BlockCache, HeadingCache, ListItemCache, PosLoc, PosSpan, RichLinkCache, SectionCache, TagCache,
};
pub use cache::{BacklinkHit, FileMeta, FileMetadata, LinkRef, MetadataCache};
pub(crate) use link_text::{rebase_links, rebased, rewrite_targets, LinkTarget};
pub use resolver::resolve_target;
pub(crate) use rewriter::{retarget_links, rewrite_links_matcher};
pub use rewriter::{rewrite_links, RewriteError, RewriteReport};
pub(crate) use rich_parser::{fence_opener, is_fence_closer};
pub use tag_rename::{
    rename_tag_in_vault, validate_tag_name, TagRenameFileError, TagRenameOptions, TagRenameReport,
    MAX_TAG_RENAME_FILES,
};
