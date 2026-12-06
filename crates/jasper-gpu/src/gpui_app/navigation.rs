//! Vault/note loading and link navigation for the native shell.
//!
//! Disk walks, file reads, and Markdown parsing run on GPUI's background
//! executor so a large vault or a 10 MiB note never stalls the UI thread.
//! Every request bumps `nav_generation`; a result that arrives after a newer
//! request is dropped, so a slow load can't overwrite a later click.

use std::path::PathBuf;
use std::rc::Rc;

use gpui::{prelude::*, Context, ListOffset, PathPromptOptions};

use crate::appearance::load_global;
use crate::links::{find_heading_block, resolve_relative_link, resolve_wikilink, LinkTarget};
use crate::theme::ThemeId;
use crate::DocumentSession;

use super::render_inlines::InlineClickAction;
use super::view::{JasperGpuView, StatusNotice};
use super::{load_vault_file, load_vault_notes, VaultListing, SAMPLES};

impl JasperGpuView {
    /// Opens a vault directory, or a single note plus its parent folder as the vault.
    pub fn open_path_on_disk(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let generation = self.next_generation();
        self.status_notice = Some(StatusNotice::Info(format!("Loading {}...", path.display())));
        cx.notify();
        let task = cx.background_spawn(async move {
            if path.is_file() {
                if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
                    if let Ok(listing) = load_vault_notes(parent) {
                        return Ok((listing, Some(name.to_string_lossy().into_owned())));
                    }
                }
            }
            load_vault_notes(&path).map(|listing| (listing, None))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |view, cx| {
                if view.nav_generation != generation {
                    return;
                }
                match result {
                    Ok((listing, explicit_rel)) => view.adopt_vault(listing, explicit_rel, cx),
                    Err(err) => view.status_notice = Some(StatusNotice::Warning(err)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn adopt_vault(
        &mut self,
        listing: VaultListing,
        explicit_rel: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let first_rel = explicit_rel.or_else(|| {
            listing
                .notes
                .iter()
                .find(|n| {
                    n.name.eq_ignore_ascii_case("home.md")
                        || n.name.eq_ignore_ascii_case("readme.md")
                })
                .or_else(|| listing.notes.first())
                .map(|n| n.rel_path.clone())
        });
        // Match the web app: an opened vault always applies its accent
        // (default terracotta) and editor font size.
        self.vault_accent = Some(listing.appearance.accent);
        self.session.typography = self
            .session
            .typography
            .with_editor_size(listing.appearance.font_size_px);
        self.vault_root = Some(listing.root);
        self.vault_files = Rc::from(listing.notes);
        self.vault_all_paths = Rc::from(listing.all_paths);
        match first_rel {
            Some(rel) => self.open_vault_rel(rel, None, cx),
            None => {
                self.status_notice = Some(StatusNotice::Info(
                    "Opened vault contains no .md notes.".to_string(),
                ));
            }
        }
    }

    /// Reads and parses `rel` off the UI thread, then scrolls to `heading` if given.
    pub(super) fn open_vault_rel(
        &mut self,
        rel: String,
        heading: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.vault_root.clone() else {
            return;
        };
        let generation = self.next_generation();
        let task = cx.background_spawn(async move {
            let content = load_vault_file(&root, &rel)?;
            DocumentSession::open(rel, &content).map_err(|e| e.to_string())
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |view, cx| {
                if view.nav_generation != generation {
                    return;
                }
                match result {
                    Ok(next) => {
                        view.replace_session(next);
                        if let Some(h) = heading {
                            view.scroll_to_heading(&h);
                        }
                    }
                    Err(err) => view.status_notice = Some(StatusNotice::Warning(err)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn select_sample(&mut self, index: usize, cx: &mut Context<Self>) {
        self.next_generation();
        if let Some(note) = SAMPLES.get(index) {
            if let Ok(next) = DocumentSession::open(note.path, note.body) {
                self.replace_session(next);
                self.active_sample = index;
                cx.notify();
            }
        }
    }

    pub(super) fn prompt_open_vault(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open Jasper Vault".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(mut paths))) = rx.await {
                if let Some(dir) = paths.pop() {
                    let _ = this.update(cx, |view, cx| view.open_path_on_disk(dir, cx));
                }
            }
        })
        .detach();
    }

    pub(super) fn handle_inline_action(
        &mut self,
        action: InlineClickAction,
        cx: &mut Context<Self>,
    ) {
        match action {
            InlineClickAction::OpenExternal(url) => cx.open_url(&url),
            InlineClickAction::ConfirmExternal { scheme, url } => {
                self.status_notice = Some(StatusNotice::ConfirmExternal { scheme, url });
            }
            InlineClickAction::BlockedLink { reason } => {
                self.status_notice = Some(StatusNotice::Warning(format!(
                    "Blocked unsafe link ({reason})"
                )));
            }
            InlineClickAction::OpenWikilink { target } => {
                let resolved = if self.vault_root.is_some() {
                    resolve_wikilink(&target, &self.vault_all_paths)
                } else {
                    resolve_wikilink(&target, &sample_paths())
                };
                self.open_link_target(resolved, cx);
            }
            InlineClickAction::OpenRelative { url } => {
                let current = self.session.path.clone();
                let resolved = if self.vault_root.is_some() {
                    resolve_relative_link(&url, &current, &self.vault_all_paths)
                } else {
                    resolve_relative_link(&url, &current, &sample_paths())
                };
                self.open_link_target(resolved, cx);
            }
        }
        cx.notify();
    }

    fn open_link_target(&mut self, target: LinkTarget, cx: &mut Context<Self>) {
        match target {
            LinkTarget::Note { rel, heading } if self.vault_root.is_some() => {
                self.open_vault_rel(rel, heading, cx);
            }
            LinkTarget::Note { rel, heading } => {
                if let Some(idx) = SAMPLES.iter().position(|s| s.path == rel) {
                    self.select_sample(idx, cx);
                    if let Some(h) = heading {
                        self.scroll_to_heading(&h);
                    }
                }
            }
            LinkTarget::CurrentHeading(h) => self.scroll_to_heading(&h),
            LinkTarget::Attachment(rel) => {
                self.status_notice = Some(StatusNotice::Info(format!(
                    "Attachment preview is not supported yet: {rel}"
                )));
            }
            LinkTarget::NotFound(name) => {
                self.status_notice = Some(StatusNotice::Info(format!(
                    "Note not found in current vault: {name}"
                )));
            }
        }
    }

    fn scroll_to_heading(&mut self, heading: &str) {
        match find_heading_block(&self.cached_ir, heading) {
            Some(ix) => self.blocks_list.scroll_to(ListOffset {
                item_ix: ix,
                offset_in_item: gpui::px(0.0),
            }),
            None => {
                self.status_notice = Some(StatusNotice::Info(format!(
                    "Heading not found in this note: {heading}"
                )));
            }
        }
    }

    /// Reads the Tauri app's global `jasper.json` on the background executor and
    /// applies its theme family + scheme. Until it lands, the window shows the
    /// Jasper family in the OS scheme. A theme the user picked from the toolbar
    /// in the meantime is not overwritten.
    pub fn load_global_appearance(&mut self, system_dark: bool, cx: &mut Context<Self>) {
        let provisional = ThemeId::from_family("jasper", system_dark);
        self.session.theme_id = provisional;
        let task = cx.background_spawn(async move { load_global() });
        cx.spawn(async move |this, cx| {
            let global = task.await;
            let _ = this.update(cx, |view, cx| {
                if view.session.theme_id == provisional {
                    view.session.theme_id = global.theme_id(system_dark);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn next_generation(&mut self) -> u64 {
        self.nav_generation += 1;
        self.nav_generation
    }
}

fn sample_paths() -> Vec<&'static str> {
    SAMPLES.iter().map(|s| s.path).collect()
}
