use serde::Serialize;
use std::collections::{HashMap, HashSet};

use jasper_core::link_resolver::LinkIndex;

/// 0-based position in a file (matches Obsidian's `Loc`).
#[derive(Debug, Clone, Copy, Default, Serialize, PartialEq, Eq)]
pub struct PosLoc {
    pub line: usize,
    pub col: usize,
    pub offset: usize,
}

/// Start/end position span (matches Obsidian's `Pos`).
#[derive(Debug, Clone, Copy, Default, Serialize, PartialEq, Eq)]
pub struct PosSpan {
    pub start: PosLoc,
    pub end: PosLoc,
}

/// Markdown heading entry (matches Obsidian's `HeadingCache`).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct HeadingCache {
    pub heading: String,
    pub level: u8,
    pub position: PosSpan,
}

/// Inline `#tag` occurrence (matches Obsidian's `TagCache`, `tag` includes `#`).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct TagCache {
    pub tag: String,
    pub position: PosSpan,
}

/// Link or embed occurrence (matches Obsidian's `LinkCache`/`EmbedCache`).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RichLinkCache {
    pub link: String,
    pub original: String,
    pub display_text: String,
    pub position: PosSpan,
}

/// Top-level block section (matches Obsidian's `SectionCache`).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SectionCache {
    #[serde(rename = "type")]
    pub kind: String,
    pub position: PosSpan,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

/// List item metadata (matches Obsidian's `ListItemCache`).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ListItemCache {
    pub position: PosSpan,
    pub parent: isize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
}

/// Block ID entry (`^block-id`, matches Obsidian's `BlockCache`).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct BlockCache {
    pub id: String,
    pub position: PosSpan,
}

/// File fingerprint: enough to detect a content change without re-parsing.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FileMeta {
    pub mtime: u128,
    pub ctime: u128,
    pub size: u64,
    /// Hex SHA-256 of the file contents (dedup key for [`FileMetadata`]).
    pub hash: String,
}

/// One `[[wikilink]]` or `[text](file)` occurrence with its source line.
#[derive(Debug, Clone, PartialEq)]
pub struct LinkRef {
    /// Raw target text between `[[` and `]]` (alias stripped, not resolved), or
    /// the decoded destination of a Markdown link.
    pub link: String,
    /// Path part of a Markdown link's destination, `None` for a wikilink. The
    /// two resolve differently (see [`LinkRef::resolve`]).
    pub md_path: Option<String>,
    /// Display text (the alias side, or the target if none).
    pub display: String,
    /// 1-based source line number.
    pub line: usize,
}

impl LinkRef {
    /// The file this link opens when it stands in the note `source`.
    pub fn resolve(&self, index: &LinkIndex, source: &str) -> Option<String> {
        match &self.md_path {
            Some(path) => index.resolve_path_from(path, source),
            None => index.resolve_from(&self.link, source),
        }
    }
}

/// Parsed metadata for a single file's content (deduplicated by hash).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FileMetadata {
    pub links: Vec<LinkRef>,
    pub tags: Vec<String>,
    pub frontmatter: Option<HashMap<String, String>>,
    pub headings: Vec<HeadingCache>,
    pub rich_links: Vec<RichLinkCache>,
    pub embeds: Vec<RichLinkCache>,
    pub rich_tags: Vec<TagCache>,
    pub sections: Vec<SectionCache>,
    pub list_items: Vec<ListItemCache>,
    pub blocks: HashMap<String, BlockCache>,
    pub frontmatter_raw: Option<String>,
    pub frontmatter_position: Option<PosSpan>,
}

/// A single backlink hit returned to the frontend.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct BacklinkHit {
    pub source_path: String,
    pub line_no: usize,
    pub link_text: String,
    pub snippet: String,
}

/// The in-memory metadata cache.
///
/// `files` maps every `.md` path to its fingerprint; `meta` deduplicates the
/// parsed metadata by content hash. `resolved`/`unresolved` are the link maps
/// (source path -> target path / link text -> count). Backlinks are derived
/// on demand from these maps rather than stored as an inverse index.
#[derive(Debug, Default, Clone)]
pub struct MetadataCache {
    pub files: HashMap<String, FileMeta>,
    pub meta: HashMap<String, FileMetadata>,
    pub resolved: HashMap<String, HashMap<String, usize>>,
    pub unresolved: HashMap<String, HashMap<String, usize>>,
    /// Reverse link index: lowercased resolved-target path -> every backlink
    /// hit pointing at it. Maintained by `recompute_links`/`recompute_source`
    /// (which already resolve every link) so `backlinks()` is O(hits) instead
    /// of re-resolving the whole vault's links on every note open.
    pub backlink_index: HashMap<String, Vec<BacklinkHit>>,
    /// Sources currently carrying a draft overlay (an unsaved buffer whose links
    /// are layered on top of on-disk truth at the backlinks READ path). Tracked
    /// so the merge in [`backlinks`](Self::backlinks) /
    /// [`backlink_count`](Self::backlink_count) can EXCLUDE each overlaid
    /// source's on-disk backlink hits — the unsaved buffer supersedes what's on
    /// disk — and replace them with the draft's own hits in `draft_backlinks`.
    pub draft_overlaid: HashSet<String>,
    /// Draft-overlay backlink hits, keyed by lowercased resolved target (mirrors
    /// `backlink_index` but kept SEPARATE). `overlay_draft` writes ONLY here,
    /// never into `resolved`/`backlink_index`, so the graph view (which reads
    /// solely on-disk truth via [`graph_edges`](Self::graph_edges)) never sees
    /// phantom draft edges (#A). Merged into the backlinks read path on demand.
    pub draft_backlinks: HashMap<String, Vec<BacklinkHit>>,
}
