//! Vault scanning, frontmatter/folder filter evaluation, hash diffing,
//! linked-file discovery, and live-comparison helpers for Jasper Publish.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

use jasper_core::link_resolver::LinkIndex;

use super::config::PublishSite;
use super::manifest::{load_manifest, read_snapshot};
use crate::parse::extract_frontmatter;
use crate::security::resolve_in_vault;
use crate::{MetadataCache, VaultError};

#[cfg(test)]
#[path = "diff_tests.rs"]
mod tests;

pub const MAX_PUBLISH_FILE_SIZE: u64 = 50 * 1024 * 1024; // 50 MB
const MAX_TEXT_COMPARE_SIZE: u64 = 2 * 1024 * 1024; // 2 MB
const MAX_IMAGE_COMPARE_SIZE: u64 = 10 * 1024 * 1024; // 10 MB

pub const SPECIAL_PUBLISH_FILES: &[&str] =
    &["publish.css", "publish.js", "favicon.ico", "obsidian.css"];

const IMAGE_EXTS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "avif", "ico",
];
const AUDIO_EXTS: &[&str] = &["mp3", "wav", "ogg", "m4a", "flac", "webm"];
const VIDEO_EXTS: &[&str] = &["mp4", "webm", "ogv", "mov", "mkv"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PublishDiffItem {
    pub path: String,
    /// `"changed"`, `"deleted"`, `"to-delete"` (unchanged & published), or `"new"`.
    pub status: String,
    pub checked: bool,
    pub size: u64,
    pub mtime_ms: u64,
    pub is_note: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PublishScanResult {
    pub site_id: String,
    pub items: Vec<PublishDiffItem>,
    pub published_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiffLine {
    /// `"same"`, `"add"`, or `"del"`.
    pub kind: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CompareResult {
    Text {
        path: String,
        lines: Vec<DiffLine>,
    },
    Image {
        path: String,
        local_data_url: String,
        live_data_url: String,
        local_size: u64,
        live_size: u64,
    },
    Binary {
        path: String,
        local_size: u64,
        live_size: u64,
        local_hash: String,
        live_hash: String,
    },
}

/// True when `rel` is a supported publishable file (never dot-prefixed).
pub fn is_supported_publish_file(rel: &str) -> bool {
    if rel.is_empty() || rel.split('/').any(|s| s.is_empty() || s.starts_with('.')) {
        return false;
    }
    let filename = rel.rsplit('/').next().unwrap_or(rel);
    if SPECIAL_PUBLISH_FILES
        .iter()
        .any(|f| f.eq_ignore_ascii_case(filename))
    {
        return true;
    }
    let Some((_, ext)) = filename.rsplit_once('.') else {
        return false;
    };
    let ext = ext.to_ascii_lowercase();
    ext == "md"
        || ext == "pdf"
        || IMAGE_EXTS.contains(&ext.as_str())
        || AUDIO_EXTS.contains(&ext.as_str())
        || VIDEO_EXTS.contains(&ext.as_str())
}

pub fn is_image_ext(ext: &str) -> bool {
    IMAGE_EXTS.contains(&ext.to_ascii_lowercase().as_str())
}

pub fn is_text_compare_ext(ext: &str) -> bool {
    matches!(ext.to_ascii_lowercase().as_str(), "md" | "css" | "js")
}

/// Evaluate Obsidian Publish precedence:
/// 1. Frontmatter `publish` (see [`is_publish_value`]).
/// 2. `excluded_folders` -> `Some(false)`.
/// 3. `included_folders` -> `Some(true)`.
/// 4. Otherwise `None`.
pub fn evaluate_publish_flag(
    rel: &str,
    frontmatter: Option<&HashMap<String, String>>,
    included_folders: &[String],
    excluded_folders: &[String],
) -> Option<bool> {
    if let Some(fm) = frontmatter {
        let val = fm
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("publish"))
            .map(|(_, v)| is_publish_value(v));
        if val.is_some() {
            return val;
        }
    }
    for folder in excluded_folders {
        if path_in_folder(rel, folder) {
            return Some(false);
        }
    }
    for folder in included_folders {
        if path_in_folder(rel, folder) {
            return Some(true);
        }
    }
    None
}

/// A `publish:` value as `extract_frontmatter` returns it, which keeps a YAML
/// comment and, before one, the closing quote (`"false" # c` -> `false" # c`).
/// Empty and the YAML words for no mean "do not publish"; all else publishes.
fn is_publish_value(raw: &str) -> bool {
    let comment = raw
        .char_indices()
        .find(|&(i, c)| c == '#' && (i == 0 || raw[..i].ends_with(char::is_whitespace)));
    let value = comment.map_or(raw, |(i, _)| &raw[..i]);
    let value = value
        .trim_matches(|c: char| c.is_whitespace() || c == '"' || c == '\'')
        .to_ascii_lowercase();
    !matches!(
        value.as_str(),
        "" | "false" | "no" | "off" | "0" | "n" | "null" | "~"
    )
}

fn path_in_folder(rel: &str, folder: &str) -> bool {
    let f = folder.trim_matches('/');
    !f.is_empty() && (rel == f || rel.starts_with(&format!("{f}/")))
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        hex.push_str(&format!("{b:02x}"));
    }
    hex
}

fn mtime_ms_of(meta: &walkdir::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

/// Scan the vault against `<output_dir>/.jasper-publish-manifest.json` and
/// classify files into `"changed"`, `"deleted"`, `"to-delete"`, and `"new"`.
pub fn scan_changes(
    vault_root: &Path,
    output_dir: &Path,
    site: &PublishSite,
    cache: &MetadataCache,
) -> Result<PublishScanResult, VaultError> {
    let vault_canon = vault_root.canonicalize()?;
    let manifest = load_manifest(output_dir, &site.id)?;

    struct LocalFile {
        sha256: String,
        size: u64,
        mtime_ms: u64,
        is_note: bool,
        flag: Option<bool>,
    }

    let mut local_map: HashMap<String, LocalFile> = HashMap::new();
    let walker = WalkDir::new(&vault_canon)
        .follow_links(false)
        .max_open(10)
        .into_iter()
        .filter_entry(|e| {
            let name = e.file_name().to_string_lossy();
            e.depth() == 0 || !name.starts_with('.')
        });

    for entry in walker.flatten() {
        if !entry.file_type().is_file() {
            continue;
        }
        let Ok(rel_path) = entry.path().strip_prefix(&vault_canon) else {
            continue;
        };
        let rel = rel_path.to_string_lossy().replace('\\', "/");
        if !is_supported_publish_file(&rel) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.len() > MAX_PUBLISH_FILE_SIZE {
            continue;
        }
        let Ok(bytes) = std::fs::read(entry.path()) else {
            continue;
        };
        let sha256 = sha256_hex(&bytes);
        let is_note = rel.to_ascii_lowercase().ends_with(".md");
        let fm_owned = if is_note {
            cached_frontmatter(cache, &rel, &sha256).or_else(|| {
                std::str::from_utf8(&bytes)
                    .ok()
                    .and_then(extract_frontmatter)
            })
        } else {
            None
        };
        let flag = evaluate_publish_flag(
            &rel,
            fm_owned.as_ref(),
            &site.included_folders,
            &site.excluded_folders,
        );
        local_map.insert(
            rel,
            LocalFile {
                sha256,
                size: meta.len(),
                mtime_ms: mtime_ms_of(&meta),
                is_note,
                flag,
            },
        );
    }

    let mut items = Vec::new();
    for (path, entry) in &manifest.files {
        if let Some(local) = local_map.get(path) {
            if local.flag != Some(false) {
                let status = if local.sha256 != entry.sha256 {
                    "changed"
                } else {
                    "to-delete"
                };
                items.push(PublishDiffItem {
                    path: path.clone(),
                    status: status.to_owned(),
                    checked: status == "changed" && local.flag == Some(true),
                    size: local.size,
                    mtime_ms: local.mtime_ms,
                    is_note: local.is_note,
                });
                continue;
            }
        }
        items.push(PublishDiffItem {
            path: path.clone(),
            status: "deleted".to_owned(),
            checked: false,
            size: entry.size,
            mtime_ms: entry.mtime_ms,
            is_note: entry.is_note,
        });
    }

    for (path, local) in &local_map {
        if manifest.files.contains_key(path) || local.flag == Some(false) {
            continue;
        }
        // Never auto-check custom `publish.js` (untrusted synced JS executes
        // in every published HTML page and local preview).
        let is_custom_js = path.eq_ignore_ascii_case("publish.js");
        items.push(PublishDiffItem {
            path: path.clone(),
            status: "new".to_owned(),
            checked: local.flag == Some(true) && !is_custom_js,
            size: local.size,
            mtime_ms: local.mtime_ms,
            is_note: local.is_note,
        });
    }

    items.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(PublishScanResult {
        site_id: site.id.clone(),
        published_count: manifest.files.len(),
        items,
    })
}

fn cached_frontmatter(
    cache: &MetadataCache,
    rel: &str,
    sha256: &str,
) -> Option<HashMap<String, String>> {
    let fm = cache.files.get(rel)?;
    if fm.hash != sha256 {
        return None;
    }
    cache.meta.get(&fm.hash)?.frontmatter.clone()
}

/// Discover `new` linked notes and embedded media reachable from `selected_paths`.
pub fn find_linked_files(
    selected_paths: &[String],
    scan_items: &[PublishDiffItem],
    cache: &MetadataCache,
) -> Vec<String> {
    let all_candidates: Vec<&str> = scan_items
        .iter()
        .filter(|i| i.status != "deleted")
        .map(|i| i.path.as_str())
        .collect();
    let new_set: HashSet<&str> = scan_items
        .iter()
        .filter(|i| i.status == "new")
        .map(|i| i.path.as_str())
        .collect();
    let index = LinkIndex::new(&all_candidates);
    let mut visited: HashSet<String> = selected_paths.iter().cloned().collect();
    let mut queue: VecDeque<String> = selected_paths.iter().cloned().collect();
    let mut added = Vec::new();

    while let Some(src) = queue.pop_front() {
        if let Some(targets) = cache.resolved.get(&src) {
            for target in targets.keys() {
                if visited.insert(target.clone()) && new_set.contains(target.as_str()) {
                    added.push(target.clone());
                    queue.push_back(target.clone());
                }
            }
        }
        if let Some(fm) = cache.files.get(&src) {
            if let Some(meta) = cache.meta.get(&fm.hash) {
                for link in &meta.links {
                    if let Some(resolved) = link.resolve(&index, &src) {
                        if visited.insert(resolved.clone()) && new_set.contains(resolved.as_str()) {
                            added.push(resolved.clone());
                            queue.push_back(resolved);
                        }
                    }
                }
            }
        }
    }

    added.sort();
    added
}

/// Compare the local vault copy of `rel` against the last published snapshot.
pub fn compare_published_file(
    vault_root: &Path,
    output_dir: &Path,
    rel: &str,
) -> Result<CompareResult, VaultError> {
    let vault_canon = vault_root.canonicalize()?;
    let out_canon = output_dir.canonicalize()?;
    let live_bytes = read_snapshot(&out_canon, rel, MAX_PUBLISH_FILE_SIZE)?;
    let local_bytes = match resolve_in_vault(&vault_canon, rel) {
        Ok(abs) if abs.is_file() => {
            let meta = std::fs::metadata(&abs)?;
            if meta.len() > MAX_PUBLISH_FILE_SIZE {
                return Err(VaultError::InvalidPath("local file exceeds 50 MB".into()));
            }
            std::fs::read(&abs)?
        }
        _ => Vec::new(),
    };
    let ext = rel.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    if is_text_compare_ext(ext)
        && local_bytes.len() as u64 <= MAX_TEXT_COMPARE_SIZE
        && live_bytes.len() as u64 <= MAX_TEXT_COMPARE_SIZE
    {
        let live_str = String::from_utf8_lossy(&live_bytes);
        let local_str = String::from_utf8_lossy(&local_bytes);
        return Ok(CompareResult::Text {
            path: rel.to_owned(),
            lines: compute_line_diff(&live_str, &local_str),
        });
    }
    if is_image_ext(ext)
        && local_bytes.len() as u64 <= MAX_IMAGE_COMPARE_SIZE
        && live_bytes.len() as u64 <= MAX_IMAGE_COMPARE_SIZE
    {
        let mime = image_mime(ext);
        let local_data_url = if local_bytes.is_empty() {
            String::new()
        } else {
            format!("data:{mime};base64,{}", encode_base64(&local_bytes))
        };
        let live_data_url = format!("data:{mime};base64,{}", encode_base64(&live_bytes));
        return Ok(CompareResult::Image {
            path: rel.to_owned(),
            local_data_url,
            live_data_url,
            local_size: local_bytes.len() as u64,
            live_size: live_bytes.len() as u64,
        });
    }
    Ok(CompareResult::Binary {
        path: rel.to_owned(),
        local_size: local_bytes.len() as u64,
        live_size: live_bytes.len() as u64,
        local_hash: sha256_hex(&local_bytes),
        live_hash: sha256_hex(&live_bytes),
    })
}

fn image_mime(ext: &str) -> &'static str {
    match ext.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        _ => "application/octet-stream",
    }
}

/// Simple Myers/LCS line diff (capped at 4000 lines per side to stay O(1) ms).
pub(crate) fn compute_line_diff(old_text: &str, new_text: &str) -> Vec<DiffLine> {
    let old_lines: Vec<&str> = old_text.lines().take(4000).collect();
    let new_lines: Vec<&str> = new_text.lines().take(4000).collect();
    let n = old_lines.len();
    let m = new_lines.len();
    if n * m > 2_500_000 {
        let mut out = Vec::with_capacity(n + m);
        for l in old_lines {
            out.push(DiffLine {
                kind: "del".into(),
                text: l.to_owned(),
            });
        }
        for l in new_lines {
            out.push(DiffLine {
                kind: "add".into(),
                text: l.to_owned(),
            });
        }
        return out;
    }
    let mut dp = vec![0usize; (n + 1) * (m + 1)];
    let w = m + 1;
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i * w + j] = if old_lines[i] == new_lines[j] {
                dp[(i + 1) * w + (j + 1)] + 1
            } else {
                dp[(i + 1) * w + j].max(dp[i * w + (j + 1)])
            };
        }
    }
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if old_lines[i] == new_lines[j] {
            out.push(DiffLine {
                kind: "same".into(),
                text: old_lines[i].to_owned(),
            });
            i += 1;
            j += 1;
        } else if dp[(i + 1) * w + j] >= dp[i * w + (j + 1)] {
            out.push(DiffLine {
                kind: "del".into(),
                text: old_lines[i].to_owned(),
            });
            i += 1;
        } else {
            out.push(DiffLine {
                kind: "add".into(),
                text: new_lines[j].to_owned(),
            });
            j += 1;
        }
    }
    while i < n {
        out.push(DiffLine {
            kind: "del".into(),
            text: old_lines[i].to_owned(),
        });
        i += 1;
    }
    while j < m {
        out.push(DiffLine {
            kind: "add".into(),
            text: new_lines[j].to_owned(),
        });
        j += 1;
    }
    out
}

pub fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = chunk.get(1).copied().unwrap_or(0) as usize;
        let b2 = chunk.get(2).copied().unwrap_or(0) as usize;
        out.push(TABLE[b0 >> 2] as char);
        out.push(TABLE[((b0 & 0x03) << 4) | (b1 >> 4)] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((b1 & 0x0f) << 2) | (b2 >> 6)] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[b2 & 0x3f] as char
        } else {
            '='
        });
    }
    out
}
