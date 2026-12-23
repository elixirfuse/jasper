//! Incremental static site generator for Jasper Publish.
//!
//! Applies selected publish/delete actions, maintains `.jasper-publish-sources`
//! snapshots and `.jasper-publish-manifest.json`, and builds a self-contained
//! static website (`index.html`, note `.html` pages, `assets/site-data.json`,
//! `assets/search-index.json`, `assets/jasper-publish.{css,js}`, `robots.txt`,
//! and `sitemap.xml`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::config::{PublishSite, SiteOptions};
use super::diff::{sha256_hex, MAX_PUBLISH_FILE_SIZE};
use super::manifest::{
    load_manifest, read_snapshot, remove_snapshot, save_manifest, write_snapshot, PublishManifest,
    PublishedEntry,
};
use super::site_assets::{PUBLISH_SITE_CSS, PUBLISH_SITE_JS};
use crate::metadata::resolve_target;
use crate::parse::{extract, extract_frontmatter, render_for_publish, PublishHeading};
use crate::security::{ensure_parent_dirs, resolve_in_vault};
use crate::{atomic_write, atomic_write_bytes, MetadataCache, VaultError};

#[cfg(test)]
#[path = "generator_tests.rs"]
mod tests;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChangeAction {
    pub path: String,
    /// `"publish"` or `"delete"`.
    pub action: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PublishProgressEvent {
    pub path: String,
    /// `"uploading"`, `"published"`, `"deleted"`, `"failed"`, `"cancelled"`, or `"complete"`.
    pub status: String,
    pub message: Option<String>,
    pub completed: usize,
    pub total: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PublishApplySummary {
    pub published: usize,
    pub deleted: usize,
    pub failed: Vec<String>,
    pub cancelled: bool,
}

/// Apply incremental publish/delete actions and rebuild the static site.
pub fn apply_publish_changes(
    vault_root: &Path,
    output_dir: &Path,
    site: &PublishSite,
    cache: &MetadataCache,
    actions: &[ChangeAction],
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(PublishProgressEvent),
) -> Result<PublishApplySummary, VaultError> {
    let vault_canon = vault_root.canonicalize()?;
    let out_canon = output_dir.canonicalize()?;
    let mut manifest = load_manifest(&out_canon, &site.id)?;
    manifest.site_id = site.id.clone();

    let total = actions.len();
    let mut published = 0usize;
    let mut deleted = 0usize;
    let mut failed = Vec::new();
    let mut cancelled = false;

    for (idx, item) in actions.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            cancelled = true;
            on_progress(PublishProgressEvent {
                path: item.path.clone(),
                status: "cancelled".into(),
                message: None,
                completed: idx,
                total,
            });
            continue;
        }
        on_progress(PublishProgressEvent {
            path: item.path.clone(),
            status: "uploading".into(),
            message: None,
            completed: idx,
            total,
        });

        let res = match item.action.as_str() {
            "delete" => unpublish_single(&out_canon, &mut manifest, &item.path).map(|_| {
                deleted += 1;
                "deleted"
            }),
            _ => publish_single(&vault_canon, &out_canon, &mut manifest, &item.path).map(|_| {
                published += 1;
                "published"
            }),
        };

        match res {
            Ok(status) => on_progress(PublishProgressEvent {
                path: item.path.clone(),
                status: status.into(),
                message: None,
                completed: idx + 1,
                total,
            }),
            Err(err) => {
                failed.push(item.path.clone());
                on_progress(PublishProgressEvent {
                    path: item.path.clone(),
                    status: "failed".into(),
                    message: Some(err.to_string()),
                    completed: idx + 1,
                    total,
                });
            }
        }
    }

    if published > 0 || deleted > 0 || !manifest.files.is_empty() {
        rebuild_site_with_manifest(&vault_canon, &out_canon, site, cache, &mut manifest)?;
    }

    on_progress(PublishProgressEvent {
        path: String::new(),
        status: "complete".into(),
        message: None,
        completed: total,
        total,
    });

    Ok(PublishApplySummary {
        published,
        deleted,
        failed,
        cancelled,
    })
}

/// Regenerate HTML pages, indexes, and assets for all currently published files.
pub fn rebuild_site(
    vault_root: &Path,
    output_dir: &Path,
    site: &PublishSite,
    cache: &MetadataCache,
) -> Result<(), VaultError> {
    let mut manifest = load_manifest(output_dir, &site.id)?;
    if manifest.files.is_empty() {
        return Ok(());
    }
    rebuild_site_with_manifest(vault_root, output_dir, site, cache, &mut manifest)
}

fn publish_single(
    vault_root: &Path,
    output_dir: &Path,
    manifest: &mut PublishManifest,
    rel: &str,
) -> Result<(), VaultError> {
    let abs = resolve_in_vault(vault_root, rel)?;
    let meta = std::fs::metadata(&abs).map_err(|_| VaultError::NotFound)?;
    if !meta.is_file() {
        return Err(VaultError::NotFound);
    }
    if meta.len() > MAX_PUBLISH_FILE_SIZE {
        return Err(VaultError::InvalidPath("file exceeds 50 MB limit".into()));
    }
    let bytes = std::fs::read(&abs)?;
    let sha256 = sha256_hex(&bytes);
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .unwrap_or(0);
    let is_note = rel.to_ascii_lowercase().ends_with(".md");
    let permalink = if is_note {
        std::str::from_utf8(&bytes)
            .ok()
            .and_then(extract_frontmatter)
            .and_then(|fm| {
                fm.iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case("permalink"))
                    .and_then(|(_, v)| sanitize_permalink(v))
            })
    } else {
        None
    };

    write_snapshot(output_dir, rel, &bytes)?;
    let output_rel = compute_output_rel(rel, is_note, permalink.as_deref());
    if !is_note {
        let out_canon = output_dir.canonicalize()?;
        ensure_parent_dirs(&out_canon, &output_rel)?;
        let out_file = resolve_in_vault(&out_canon, &output_rel)?;
        atomic_write_bytes(&out_file, &bytes)?;
    }

    manifest.files.insert(
        rel.to_owned(),
        PublishedEntry {
            path: rel.to_owned(),
            sha256,
            size: meta.len(),
            mtime_ms,
            output_rel,
            is_note,
            permalink,
        },
    );
    Ok(())
}

fn unpublish_single(
    output_dir: &Path,
    manifest: &mut PublishManifest,
    rel: &str,
) -> Result<(), VaultError> {
    if let Some(prev) = manifest.files.remove(rel) {
        if let Ok(target) = resolve_in_vault(output_dir, &prev.output_rel) {
            if target.exists() {
                let _ = std::fs::remove_file(&target);
            }
        }
    }
    let _ = remove_snapshot(output_dir, rel);
    Ok(())
}

fn sanitize_permalink(raw: &str) -> Option<String> {
    let cleaned = raw.trim().replace('\\', "/");
    let cleaned = cleaned.trim_matches('/');
    if cleaned.is_empty()
        || cleaned.contains('\0')
        || cleaned
            .split('/')
            .any(|s| s.is_empty() || s == ".." || s.starts_with('.'))
    {
        return None;
    }
    let without_ext = cleaned.strip_suffix(".html").unwrap_or(cleaned);
    Some(format!("{without_ext}.html"))
}

fn compute_output_rel(rel: &str, is_note: bool, permalink: Option<&str>) -> String {
    if !is_note {
        return rel.to_owned();
    }
    if let Some(p) = permalink {
        return p.to_owned();
    }
    let stem = rel.strip_suffix(".md").unwrap_or(rel);
    format!("{stem}.html")
}

/// The text of a note as it was last published, NOT as it is in the vault: the
/// user picks what to publish, and a rebuild must not leak the drafts of notes
/// they left out. A site without a usable snapshot (its folder was cleaned up)
/// falls back to the live note only while that is still the published version.
fn published_text(vault_root: &Path, output_dir: &Path, entry: &PublishedEntry) -> Option<String> {
    if let Ok(bytes) = read_snapshot(output_dir, &entry.path, crate::fsio::MAX_TEXT_FILE_SIZE) {
        return String::from_utf8(bytes).ok();
    }
    jasper_core::vault_io::read_file_at(vault_root, &entry.path)
        .ok()
        .filter(|text| sha256_hex(text.as_bytes()) == entry.sha256)
}

fn rebuild_site_with_manifest(
    vault_root: &Path,
    output_dir: &Path,
    site: &PublishSite,
    _cache: &MetadataCache,
    manifest: &mut PublishManifest,
) -> Result<(), VaultError> {
    let out_canon = output_dir.canonicalize()?;
    let all_paths: Vec<String> = manifest.files.keys().cloned().collect();
    let note_paths: Vec<String> = manifest
        .files
        .iter()
        .filter(|(_, e)| e.is_note)
        .map(|(p, _)| p.clone())
        .collect();

    // Recompute output paths (avoid collisions with reserved assets/)
    let mut url_map: HashMap<String, String> = HashMap::new();
    for entry in manifest.files.values_mut() {
        entry.output_rel =
            compute_output_rel(&entry.path, entry.is_note, entry.permalink.as_deref());
        url_map.insert(entry.path.clone(), entry.output_rel.clone());
    }

    let has_publish_css = manifest.files.contains_key("publish.css");
    let has_obsidian_css = manifest.files.contains_key("obsidian.css");
    let has_publish_js = manifest.files.contains_key("publish.js");
    let has_favicon = manifest.files.contains_key("favicon.ico");
    let logo_url =
        if !site.options.logo.is_empty() && manifest.files.contains_key(&site.options.logo) {
            Some(site.options.logo.clone())
        } else {
            None
        };

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct SearchRecord {
        title: String,
        url: String,
        path: String,
        tags: Vec<String>,
        headings: Vec<String>,
        excerpt: String,
        body: String,
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct PageMetaJson {
        title: String,
        url: String,
        excerpt: String,
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct GraphNodeJson {
        id: String,
        title: String,
        url: String,
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct GraphEdgeJson {
        source: String,
        target: String,
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct BacklinkJson {
        title: String,
        url: String,
        excerpt: String,
    }

    let mut search_records = Vec::new();
    let mut pages_meta: BTreeMap<String, PageMetaJson> = BTreeMap::new();
    let mut backlinks: BTreeMap<String, Vec<BacklinkJson>> = BTreeMap::new();
    let mut edges: Vec<GraphEdgeJson> = Vec::new();
    let mut seen_edges: HashSet<(String, String)> = HashSet::new();
    let mut rendered_pages: Vec<(String, String, String, String, Vec<PublishHeading>)> = Vec::new();

    for path in &note_paths {
        let entry = &manifest.files[path];
        let Some(markdown) = published_text(vault_root, &out_canon, entry) else {
            continue;
        };
        let fm = extract_frontmatter(&markdown);
        let title = fm
            .as_ref()
            .and_then(|m| m.get("title").cloned())
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| note_display_title(path));

        let doc_meta = extract(&markdown);
        let mut tags = doc_meta.tags;
        if let Some(ref f) = fm {
            if let Some(t) = f.get("tags") {
                for tag in t.split(',').map(|s| s.trim()).filter(|s| !s.is_empty()) {
                    tags.push(tag.to_owned());
                }
            }
        }

        let from_rel = &entry.output_rel;
        let rendered = render_for_publish(
            &markdown,
            site.options.strict_line_breaks,
            |raw_target| {
                let (base, frag) = split_target_fragment(raw_target);
                let resolved = resolve_target(base, &note_paths)?;
                let target_rel = url_map.get(&resolved)?;
                let mut href = relative_url(from_rel, target_rel);
                if let Some(anchor) = frag {
                    href.push('#');
                    href.push_str(&format!("user-content-h-{}", slugify_anchor(anchor)));
                }
                Some(href)
            },
            |raw_target| {
                let (base, _) = split_target_fragment(raw_target);
                let resolved = resolve_target(base, &all_paths)?;
                let target_rel = url_map.get(&resolved)?;
                Some(relative_url(from_rel, target_rel))
            },
        );

        for raw_link in &doc_meta.wikilinks {
            let (base, _) = split_target_fragment(raw_link);
            if let Some(target_path) = resolve_target(base, &note_paths) {
                if target_path != *path {
                    if let Some(target_url) = url_map.get(&target_path) {
                        if seen_edges.insert((entry.output_rel.clone(), target_url.clone())) {
                            edges.push(GraphEdgeJson {
                                source: entry.output_rel.clone(),
                                target: target_url.clone(),
                            });
                        }
                        backlinks
                            .entry(target_url.clone())
                            .or_default()
                            .push(BacklinkJson {
                                title: title.clone(),
                                url: entry.output_rel.clone(),
                                excerpt: rendered.plain_excerpt.clone(),
                            });
                    }
                }
            }
        }

        pages_meta.insert(
            entry.output_rel.clone(),
            PageMetaJson {
                title: title.clone(),
                url: entry.output_rel.clone(),
                excerpt: rendered.plain_excerpt.clone(),
            },
        );

        search_records.push(SearchRecord {
            title: title.clone(),
            url: entry.output_rel.clone(),
            path: path.clone(),
            tags,
            headings: rendered.headings.iter().map(|h| h.text.clone()).collect(),
            excerpt: rendered.plain_excerpt.clone(),
            body: rendered.plain_excerpt.clone(),
        });

        rendered_pages.push((
            path.clone(),
            entry.output_rel.clone(),
            title,
            rendered.html,
            rendered.headings,
        ));
    }

    for list in backlinks.values_mut() {
        list.sort_by(|a, b| a.title.cmp(&b.title));
        list.dedup_by(|a, b| a.url == b.url);
    }

    let site_title = if site.options.site_name.trim().is_empty() {
        site.name.clone()
    } else {
        site.options.site_name.clone()
    };

    let render_ctx = HtmlPageCtx {
        site_title: &site_title,
        options: &site.options,
        has_publish_css,
        has_obsidian_css,
        has_publish_js,
        has_favicon,
        logo_url: logo_url.as_deref(),
    };

    for (_, output_rel, title, body_html, headings) in &rendered_pages {
        let html = build_html_page(&render_ctx, output_rel, title, body_html, headings);
        ensure_parent_dirs(&out_canon, output_rel)?;
        let dest = resolve_in_vault(&out_canon, output_rel)?;
        atomic_write(&dest, &html)?;
    }

    // Generate root index.html (homepage or auto-index)
    let index_html = if !site.options.index_file.is_empty() {
        if let Some((_, _, title, body_html, headings)) = rendered_pages
            .iter()
            .find(|(p, _, _, _, _)| p == &site.options.index_file)
        {
            build_html_page(&render_ctx, "index.html", title, body_html, headings)
        } else {
            build_auto_index(&render_ctx, &rendered_pages)
        }
    } else if !url_map.values().any(|u| u == "index.html") {
        build_auto_index(&render_ctx, &rendered_pages)
    } else {
        String::new()
    };
    if !index_html.is_empty() {
        atomic_write(&out_canon.join("index.html"), &index_html)?;
    }

    // Write static assets & indexes
    let assets_dir = out_canon.join("assets");
    std::fs::create_dir_all(&assets_dir)?;
    atomic_write(&assets_dir.join("jasper-publish.css"), PUBLISH_SITE_CSS)?;
    atomic_write(&assets_dir.join("jasper-publish.js"), PUBLISH_SITE_JS)?;

    let nav_tree = build_nav_tree(&rendered_pages, &site.options);
    let graph_nodes: Vec<GraphNodeJson> = pages_meta
        .values()
        .map(|p| GraphNodeJson {
            id: p.url.clone(),
            title: p.title.clone(),
            url: p.url.clone(),
        })
        .collect();

    let site_data = serde_json::json!({
        "siteName": site_title,
        "nav": nav_tree,
        "pages": pages_meta,
        "backlinks": backlinks,
        "graph": { "nodes": graph_nodes, "edges": edges },
    });
    atomic_write(
        &assets_dir.join("site-data.json"),
        &serde_json::to_string(&site_data).map_err(|e| VaultError::Io(e.to_string()))?,
    )?;
    atomic_write(
        &assets_dir.join("search-index.json"),
        &serde_json::to_string(&search_records).map_err(|e| VaultError::Io(e.to_string()))?,
    )?;

    write_robots_and_sitemap(&out_canon, site, &rendered_pages)?;

    manifest.generated_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    save_manifest(&out_canon, manifest)?;
    Ok(())
}

struct HtmlPageCtx<'a> {
    site_title: &'a str,
    options: &'a SiteOptions,
    has_publish_css: bool,
    has_obsidian_css: bool,
    has_publish_js: bool,
    has_favicon: bool,
    logo_url: Option<&'a str>,
}

fn build_html_page(
    ctx: &HtmlPageCtx<'_>,
    output_rel: &str,
    page_title: &str,
    body_html: &str,
    headings: &[PublishHeading],
) -> String {
    let base_root = root_prefix_for(output_rel);
    let opts = ctx.options;
    let shell_classes = format!(
        "jp-shell{}{}{}",
        if !opts.show_navigation { " no-nav" } else { "" },
        if !opts.show_graph && !opts.show_outline && !opts.show_theme_toggle {
            " no-aside"
        } else {
            ""
        },
        if opts.sliding_window_mode {
            " is-stacked"
        } else {
            ""
        }
    );
    let pane_class = if opts.readable_line_length {
        "jp-article-pane jp-readable"
    } else {
        "jp-article-pane"
    };

    let mut head_extra = String::new();
    if opts.noindex {
        head_extra.push_str("<meta name=\"robots\" content=\"noindex, nofollow\">\n");
    }
    if ctx.has_favicon {
        head_extra.push_str(&format!(
            "<link rel=\"icon\" href=\"{}favicon.ico\">\n",
            html_escape(&base_root)
        ));
    }
    if ctx.has_obsidian_css {
        head_extra.push_str(&format!(
            "<link rel=\"stylesheet\" href=\"{}obsidian.css\">\n",
            html_escape(&base_root)
        ));
    }
    if ctx.has_publish_css {
        head_extra.push_str(&format!(
            "<link rel=\"stylesheet\" href=\"{}publish.css\">\n",
            html_escape(&base_root)
        ));
    }

    let logo_html = ctx
        .logo_url
        .map(|l| {
            format!(
                "<img src=\"{}\" alt=\"\">",
                html_escape(&format!("{base_root}{l}"))
            )
        })
        .unwrap_or_default();

    let nav_html = if opts.show_navigation {
        let search_btn = if opts.show_search {
            "<button type=\"button\" class=\"jp-search-btn\" data-jp-open-search><span>Search...</span><kbd>Ctrl+K</kbd></button>"
        } else {
            ""
        };
        format!(
            "<aside class=\"jp-nav\"><a class=\"jp-brand\" href=\"{root}index.html\">{logo}<span>{site}</span></a>{search_btn}<ul class=\"jp-nav-tree\" id=\"jp-nav-tree\"></ul></aside>",
            root = html_escape(&base_root),
            logo = logo_html,
            site = html_escape(ctx.site_title),
        )
    } else {
        String::new()
    };

    let title_html = if opts.hide_title {
        String::new()
    } else {
        format!(
            "<h1 class=\"jp-page-title\">{}</h1>",
            html_escape(page_title)
        )
    };

    let backlinks_html = if opts.show_backlinks {
        "<section class=\"jp-backlinks\"><h2>Linked to this page</h2><div id=\"jp-backlinks-list\"></div></section>"
    } else {
        ""
    };

    let mut aside_inner = String::new();
    if opts.show_theme_toggle || (!opts.show_navigation && opts.show_search) {
        aside_inner.push_str("<div class=\"jp-aside-toolbar\">");
        if !opts.show_navigation && opts.show_search {
            aside_inner.push_str(
                "<button type=\"button\" class=\"jp-icon-btn\" data-jp-open-search>Search</button>",
            );
        }
        if opts.show_theme_toggle {
            aside_inner.push_str(
                "<button type=\"button\" class=\"jp-icon-btn\" data-jp-theme-toggle>Theme</button>",
            );
        }
        aside_inner.push_str("</div>");
    }
    if opts.show_graph {
        aside_inner.push_str("<div><div class=\"jp-section-label\"><span>Interactive graph</span><button type=\"button\" class=\"jp-icon-btn\" id=\"jp-graph-mode\">Local</button></div><canvas class=\"jp-graph-canvas\" id=\"jp-graph-canvas\"></canvas></div>");
    }
    if opts.show_outline && !headings.is_empty() {
        aside_inner.push_str("<div><div class=\"jp-section-label\"><span>On this page</span></div><ul class=\"jp-toc-list\">");
        for h in headings {
            aside_inner.push_str(&format!(
                "<li><a class=\"jp-toc-link jp-toc-lvl-{lvl}\" href=\"#{id}\">{txt}</a></li>",
                lvl = h.level,
                id = html_escape(&h.id),
                txt = html_escape(&h.text)
            ));
        }
        aside_inner.push_str("</ul></div>");
    }
    let aside_html = if aside_inner.is_empty() {
        String::new()
    } else {
        format!("<aside class=\"jp-aside\">{aside_inner}</aside>")
    };

    let custom_js = if ctx.has_publish_js {
        format!(
            "<script defer src=\"{}publish.js\"></script>\n",
            html_escape(&base_root)
        )
    } else {
        String::new()
    };

    format!(
        "<!DOCTYPE html>\n<html lang=\"en\" data-theme=\"dark\">\n<head>\n<meta charset=\"UTF-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1.0\">\n<title>{title} — {site}</title>\n<link rel=\"stylesheet\" href=\"{root}assets/jasper-publish.css\">\n{head_extra}</head>\n<body data-base-root=\"{root}\" data-page-url=\"{page_url}\" data-default-theme=\"{theme}\" data-stacked=\"{stacked}\" data-hover=\"{hover}\">\n<header class=\"jp-topbar\"><button type=\"button\" class=\"jp-icon-btn\" data-jp-nav-toggle>Menu</button><span>{site}</span><div><button type=\"button\" class=\"jp-icon-btn\" data-jp-open-search>Search</button></div></header>\n<div class=\"{shell_classes}\">\n{nav_html}\n<main class=\"jp-main\"><div class=\"jp-panes-container\" id=\"jp-panes-container\"><article class=\"{pane_class}\"><div class=\"jp-article-inner\">{title_html}<div class=\"jp-content\">{body_html}</div>{backlinks_html}</div></article></div></main>\n{aside_html}\n</div>\n<div class=\"jp-search-modal\" id=\"jp-search-modal\" hidden><div class=\"jp-search-dialog\"><input class=\"jp-search-input\" id=\"jp-search-input\" type=\"search\" placeholder=\"Search notes...\" autocomplete=\"off\"><div class=\"jp-search-results\" id=\"jp-search-results\"></div></div></div>\n<div class=\"jp-hover-popover\" id=\"jp-hover-popover\" hidden></div>\n<script defer src=\"{root}assets/jasper-publish.js\"></script>\n{custom_js}</body>\n</html>\n",
        title = html_escape(page_title),
        site = html_escape(ctx.site_title),
        root = html_escape(&base_root),
        page_url = html_escape(output_rel),
        theme = html_escape(&opts.default_theme),
        stacked = opts.sliding_window_mode,
        hover = opts.show_hover_preview,
    )
}

fn build_auto_index(
    ctx: &HtmlPageCtx<'_>,
    pages: &[(String, String, String, String, Vec<PublishHeading>)],
) -> String {
    let mut items = String::from("<ul class=\"jp-auto-index-list\">");
    for (_, output_rel, title, _, _) in pages {
        items.push_str(&format!(
            "<li><a href=\"{}\">{}</a></li>",
            html_escape(output_rel),
            html_escape(title)
        ));
    }
    items.push_str("</ul>");
    build_html_page(ctx, "index.html", ctx.site_title, &items, &[])
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct NavNode {
    kind: String,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    path: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    children: Vec<NavNode>,
}

fn build_nav_tree(
    pages: &[(String, String, String, String, Vec<PublishHeading>)],
    options: &SiteOptions,
) -> Vec<NavNode> {
    let hidden: HashSet<&str> = options
        .navigation_hidden_items
        .iter()
        .map(String::as_str)
        .collect();
    let order_map: HashMap<&str, usize> = options
        .navigation_order
        .iter()
        .enumerate()
        .map(|(i, p)| (p.as_str(), i))
        .collect();

    #[derive(Default)]
    struct DirBuilder {
        folders: BTreeMap<String, DirBuilder>,
        files: Vec<(String, String, String)>,
    }

    let mut root = DirBuilder::default();
    for (vault_path, output_rel, title, _, _) in pages {
        if hidden.contains(vault_path.as_str()) {
            continue;
        }
        let parts: Vec<&str> = vault_path.split('/').collect();
        if parts
            .iter()
            .take(parts.len().saturating_sub(1))
            .enumerate()
            .any(|(i, _)| {
                let prefix = parts[..=i].join("/");
                hidden.contains(prefix.as_str())
            })
        {
            continue;
        }
        let mut cur = &mut root;
        for seg in &parts[..parts.len().saturating_sub(1)] {
            cur = cur.folders.entry((*seg).to_owned()).or_default();
        }
        cur.files
            .push((vault_path.clone(), output_rel.clone(), title.clone()));
    }

    fn finish_dir(dir: DirBuilder, prefix: &str, order_map: &HashMap<&str, usize>) -> Vec<NavNode> {
        let mut nodes = Vec::new();
        for (name, sub) in dir.folders {
            let folder_path = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            let children = finish_dir(sub, &folder_path, order_map);
            if !children.is_empty() {
                nodes.push(NavNode {
                    kind: "folder".into(),
                    name,
                    title: None,
                    url: None,
                    path: folder_path,
                    children,
                });
            }
        }
        for (path, url, title) in dir.files {
            nodes.push(NavNode {
                kind: "file".into(),
                name: path.rsplit('/').next().unwrap_or(&path).to_owned(),
                title: Some(title),
                url: Some(url),
                path,
                children: Vec::new(),
            });
        }
        nodes.sort_by(|a, b| {
            let oa = order_map
                .get(a.path.as_str())
                .copied()
                .unwrap_or(usize::MAX);
            let ob = order_map
                .get(b.path.as_str())
                .copied()
                .unwrap_or(usize::MAX);
            oa.cmp(&ob)
                .then_with(|| (a.kind != "folder").cmp(&(b.kind != "folder")))
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        nodes
    }

    finish_dir(root, "", &order_map)
}

fn write_robots_and_sitemap(
    out_canon: &Path,
    site: &PublishSite,
    pages: &[(String, String, String, String, Vec<PublishHeading>)],
) -> Result<(), VaultError> {
    let mut robots = if site.options.noindex {
        "User-agent: *\nDisallow: /\n".to_owned()
    } else {
        "User-agent: *\nAllow: /\n".to_owned()
    };
    if !site.options.noindex && !site.base_url.is_empty() {
        robots.push_str(&format!("Sitemap: {}/sitemap.xml\n", site.base_url));
        let mut sitemap = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n");
        for (_, output_rel, _, _, _) in pages {
            sitemap.push_str(&format!(
                "  <url><loc>{}/{}</loc></url>\n",
                html_escape(&site.base_url),
                html_escape(output_rel)
            ));
        }
        sitemap.push_str("</urlset>\n");
        atomic_write(&out_canon.join("sitemap.xml"), &sitemap)?;
    }
    atomic_write(&out_canon.join("robots.txt"), &robots)?;
    Ok(())
}

fn note_display_title(rel: &str) -> String {
    let file = rel.rsplit('/').next().unwrap_or(rel);
    file.strip_suffix(".md").unwrap_or(file).to_owned()
}

fn split_target_fragment(raw: &str) -> (&str, Option<&str>) {
    let raw = crate::parse::scanner::split_alias(raw).0.trim();
    match raw.split_once('#') {
        Some((base, frag)) if !frag.trim().is_empty() => (base.trim(), Some(frag.trim())),
        _ => (raw.split('#').next().unwrap_or(raw).trim(), None),
    }
}

fn slugify_anchor(text: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "section".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn root_prefix_for(from_rel: &str) -> String {
    let depth = from_rel.matches('/').count();
    "../".repeat(depth)
}

pub fn relative_url(from_rel: &str, to_rel: &str) -> String {
    let from_parts: Vec<&str> = from_rel.split('/').collect();
    let to_parts: Vec<&str> = to_rel.split('/').collect();
    let from_dirs = &from_parts[..from_parts.len().saturating_sub(1)];
    let mut common = 0usize;
    while common < from_dirs.len()
        && common < to_parts.len().saturating_sub(1)
        && from_dirs[common] == to_parts[common]
    {
        common += 1;
    }
    let mut out = "../".repeat(from_dirs.len() - common);
    out.push_str(&to_parts[common..].join("/"));
    out
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
