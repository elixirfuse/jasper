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
mod parser;
mod resolver;
mod rewriter;

#[cfg(test)]
mod tests;

// Re-export public types and functions
pub use cache::{BacklinkHit, FileMeta, FileMetadata, LinkRef, MetadataCache};
pub use resolver::resolve_target;
pub use rewriter::{rewrite_links, RewriteError, RewriteReport};
