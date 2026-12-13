//! Batched & single-file Obsidian-compatible metadata cache snapshot IPC.

use std::collections::HashMap;

use serde::Serialize;

use super::helpers::with_cache_read;
use crate::metadata::{
    BlockCache, FileMetadata, HeadingCache, ListItemCache, MetadataCache, PosSpan, RichLinkCache,
    SectionCache, TagCache,
};
use crate::session::Session;
use crate::VaultError;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CachedMetadataDto {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub headings: Vec<HeadingCache>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<RichLinkCache>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub embeds: Vec<RichLinkCache>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<TagCache>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<SectionCache>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub list_items: Vec<ListItemCache>,
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    pub blocks: HashMap<String, BlockCache>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frontmatter_raw: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frontmatter_position: Option<PosSpan>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frontmatter_fallback: Option<HashMap<String, String>>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct FileStatDto {
    pub ctime: u128,
    pub mtime: u128,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct VaultMetadataSnapshot {
    pub files: HashMap<String, CachedMetadataDto>,
    pub resolved_links: HashMap<String, HashMap<String, usize>>,
    pub unresolved_links: HashMap<String, HashMap<String, usize>>,
    pub file_stats: HashMap<String, FileStatDto>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FileMetadataUpdateDto {
    pub cache: Option<CachedMetadataDto>,
    pub stat: Option<FileStatDto>,
    pub resolved: HashMap<String, usize>,
    pub unresolved: HashMap<String, usize>,
}

fn dto_from_meta(md: &FileMetadata) -> CachedMetadataDto {
    CachedMetadataDto {
        headings: md.headings.clone(),
        links: md.rich_links.clone(),
        embeds: md.embeds.clone(),
        tags: md.rich_tags.clone(),
        sections: md.sections.clone(),
        list_items: md.list_items.clone(),
        blocks: md.blocks.clone(),
        frontmatter_raw: md.frontmatter_raw.clone(),
        frontmatter_position: md.frontmatter_position,
        frontmatter_fallback: md.frontmatter.clone(),
    }
}

pub(crate) fn build_snapshot(cache: &MetadataCache) -> VaultMetadataSnapshot {
    let mut files = HashMap::with_capacity(cache.files.len());
    let mut file_stats = HashMap::with_capacity(cache.files.len());
    for (path, fm) in &cache.files {
        file_stats.insert(
            path.clone(),
            FileStatDto {
                ctime: fm.ctime,
                mtime: fm.mtime,
                size: fm.size,
            },
        );
        if let Some(md) = cache.meta.get(&fm.hash) {
            files.insert(path.clone(), dto_from_meta(md));
        }
    }
    VaultMetadataSnapshot {
        files,
        resolved_links: cache.resolved.clone(),
        unresolved_links: cache.unresolved.clone(),
        file_stats,
    }
}

pub(crate) fn build_file_update(cache: &MetadataCache, rel: &str) -> FileMetadataUpdateDto {
    let Some(fm) = cache.files.get(rel) else {
        return FileMetadataUpdateDto {
            cache: None,
            stat: None,
            resolved: HashMap::new(),
            unresolved: HashMap::new(),
        };
    };
    FileMetadataUpdateDto {
        cache: cache.meta.get(&fm.hash).map(dto_from_meta),
        stat: Some(FileStatDto {
            ctime: fm.ctime,
            mtime: fm.mtime,
            size: fm.size,
        }),
        resolved: cache.resolved.get(rel).cloned().unwrap_or_default(),
        unresolved: cache.unresolved.get(rel).cloned().unwrap_or_default(),
    }
}

#[tauri::command]
pub async fn get_vault_metadata_snapshot(
    state: Session,
) -> Result<VaultMetadataSnapshot, VaultError> {
    crate::commands::helpers::blocking(move || with_cache_read(&state, |c| Ok(build_snapshot(c))))
        .await
}

#[tauri::command]
pub async fn get_file_cached_metadata(
    rel: String,
    state: Session,
) -> Result<FileMetadataUpdateDto, VaultError> {
    crate::commands::helpers::blocking(move || {
        with_cache_read(&state, |c| Ok(build_file_update(c, &rel)))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_and_file_update_reflect_cached_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::write(root.join("A.md"), "---\ntitle: A\n---\n# H1\n[[B]]\n").unwrap();
        std::fs::write(root.join("B.md"), "target\n").unwrap();
        let cache = MetadataCache::build(&root).unwrap();

        let snap = build_snapshot(&cache);
        assert!(snap.files.contains_key("A.md"));
        assert!(snap.file_stats.contains_key("A.md"));
        assert_eq!(
            snap.resolved_links.get("A.md").and_then(|m| m.get("B.md")),
            Some(&1)
        );
        let a_dto = &snap.files["A.md"];
        assert_eq!(a_dto.headings.len(), 1);
        assert_eq!(a_dto.headings[0].heading, "H1");
        assert_eq!(a_dto.frontmatter_raw.as_deref(), Some("title: A"));

        let upd = build_file_update(&cache, "A.md");
        assert!(upd.cache.is_some());
        assert!(upd.stat.is_some());
        assert_eq!(upd.resolved.get("B.md"), Some(&1));

        let missing = build_file_update(&cache, "Missing.md");
        assert!(missing.cache.is_none());
        assert!(missing.stat.is_none());
    }
}
